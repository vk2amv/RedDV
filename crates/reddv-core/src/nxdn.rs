// SPDX-License-Identifier: CPAL-1.0
// Copyright (c) 2026 Lindsay Harvey VK2AMV
//
// The contents of this file are subject to the Common Public Attribution
// License Version 1.0 (the "License"); you may not use this file except in
// compliance with the License. You may obtain a copy of the License at
// https://opensource.org/license/cpal-1-0 or in the LICENSE file distributed
// with RedDV. The License is based on the Mozilla Public License Version 1.1
// but Sections 14 and 15 have been added to cover use of software over a
// computer network and provide for limited attribution for the Original
// Developer. In addition, Exhibit A has been modified to be consistent with
// Exhibit B.
//
// Software distributed under the License is distributed on an "AS IS" basis,
// WITHOUT WARRANTY OF ANY KIND, either express or implied. See the License
// for the specific language governing rights and limitations under the
// License.
//
// The Original Code is RedDV. The Original Developer is the Initial
// Developer. The Initial Developer of the Original Code is Lindsay Harvey
// VK2AMV. All portions of the code written by Lindsay Harvey VK2AMV are
// Copyright (c) 2026. All Rights Reserved.
// Contributor(s): none.
//
// Attribution (Exhibit B): Based on RedDV by Lindsay Harvey VK2AMV,
// https://reddv.harveylabs.net. It must be shown as the License requires.

//! NXDN reflector link: `NXDNP` poll / `NXDNU` unlink, 43-byte `NXDND`
//! header and voice frames, AMBE block packing and the SACCH CRC-6
//! and the NXDN voice ordering.
//!
//! [`NxdnClient`] is sans-IO in the style of [`crate::dmr::DmrClient`].
//!
//! **Decision (liveness):** when the 20 s pong limit expires, RedDV marks the
//! tile `Reconnecting` and reconnects NXDN the same way it reconnects YSF
//! (reopen, poll, `Linked` on the next reply), so the operator never has to
//! press Link again. Set
//! [`NxdnClient::reconnect`] to `false` to drop to `NotLinked` instead.

use crate::reflector::{ambe49_reorder, ambe49_restore, fixed, get_bit, LinkStatus, Timers};

/// Common NXDN reflector port; the catalog entry supplies the real one.
pub const DEFAULT_PORT: u16 = 41400;
/// Poll interval.
pub const POLL_MS: u64 = 5_000;
/// An open receive stream with no frames for this long is closed with `End`.
pub const RX_STREAM_TIMEOUT_MS: u64 = 1_000;

pub const LICH_HEADER: u8 = 0x81;
pub const LICH_VOICE: u8 = 0xAC;
pub const DEFAULT_RAN: u8 = 1;

/// Transport flags in byte 9.
pub const FLAG_GROUP: u8 = 0x01;
pub const FLAG_HEADER: u8 = 0x04;
pub const FLAG_RELEASE: u8 = 0x08;

/// Layer 3 message types.
pub const MSG_VCALL: u8 = 0x01;
pub const MSG_TX_REL: u8 = 0x08;

/// SACCH data bits carried with call headers, as seen in captured traffic.
const HEADER_SACCH_DATA: u32 = 0x0_4000;

// ------------------------------------------------------------- poll/unlink

fn control(kind: &[u8; 5], callsign: &str, dst: u16) -> Vec<u8> {
    let mut p = kind.to_vec();
    p.extend(fixed(callsign, 10, b' '));
    p.extend_from_slice(&dst.to_be_bytes());
    p
}

/// 17-byte poll: `NXDNP`, callsign (10, space padded), destination ID (BE).
pub fn poll(callsign: &str, dst: u16) -> Vec<u8> {
    control(b"NXDNP", callsign, dst)
}

/// 17-byte unlink: `NXDNU`, callsign, destination ID.
pub fn unlink(callsign: &str, dst: u16) -> Vec<u8> {
    control(b"NXDNU", callsign, dst)
}

// -------------------------------------------------------------- SACCH CRC

/// SACCH CRC-6: register `3F`; per input bit shift left and XOR `27` when
/// the bit shifted out of position 5 differs from the input bit.
pub fn sacch_crc6(bits: &[bool]) -> u8 {
    let mut r: u8 = 0x3F;
    for &b in bits {
        let out = r & 0x20 != 0;
        r = (r << 1) & 0x3F;
        if out != b {
            r ^= 0x27;
        }
    }
    r & 0x3F
}

/// Four SACCH bytes: structure (2 bits), RAN (6), 18 data bits, CRC-6 over
/// the preceding 26 bits.
pub fn sacch(structure: u8, ran: u8, data18: u32) -> [u8; 4] {
    let v: u32 = (u32::from(structure & 3) << 30) | (u32::from(ran & 0x3F) << 24) | ((data18 & 0x3_FFFF) << 6);
    let bytes = v.to_be_bytes();
    let bits: Vec<bool> = (0..26).map(|i| get_bit(&bytes, i)).collect();
    (v | u32::from(sacch_crc6(&bits))).to_be_bytes()
}

/// Check the CRC of four SACCH bytes.
pub fn sacch_ok(s: &[u8; 4]) -> bool {
    let bits: Vec<bool> = (0..26).map(|i| get_bit(s, i)).collect();
    sacch_crc6(&bits) == s[3] & 0x3F
}

// ----------------------------------------------------------------- layer 3

/// 14-byte Layer 3 call message (`VCALL` or `TX_REL`): type, CC option,
/// call type (group 1, individual 4) in the top three bits, source, destination.
pub fn layer3(msg: u8, src: u16, dst: u16, group: bool) -> [u8; 14] {
    let mut l3 = [0u8; 14];
    l3[0] = msg;
    l3[2] = if group { 0x20 } else { 0x80 };
    l3[3..5].copy_from_slice(&src.to_be_bytes());
    l3[5..7].copy_from_slice(&dst.to_be_bytes());
    l3
}

// ------------------------------------------------------------- AMBE blocks

const ALIGNED: [usize; 2] = [15, 29];
const UNALIGNED: [usize; 2] = [21, 35];
/// Bytes where captured traffic also ORs the last source byte shifted right
/// two. Those bits are padding; the quirk is kept so RedDV stays
/// byte-identical with existing senders.
const QUIRK: [usize; 2] = [28, 41];

/// Place four 49-bit AMBE frames (after the column reorder) into a frame.
pub fn pack_voice(frame: &mut [u8; 43], ambe: &[[u8; 7]; 4]) {
    for (k, s) in ALIGNED.iter().enumerate() {
        let p = ambe49_reorder(&ambe[2 * k]);
        for j in 0..7 {
            frame[s + j] |= p[j];
        }
    }
    for (k, s) in UNALIGNED.iter().enumerate() {
        let p = ambe49_reorder(&ambe[2 * k + 1]);
        for j in 0..7 {
            frame[s + j] |= p[j] >> 1;
            frame[s + j + 1] |= (p[j] & 1) << 7;
        }
        frame[QUIRK[k]] |= p[6] >> 2;
    }
}

/// Recover the four AMBE frames (in vocoder order) from a voice frame.
pub fn unpack_voice(frame: &[u8; 43]) -> [[u8; 7]; 4] {
    let mut out = [[0u8; 7]; 4];
    for (k, s) in ALIGNED.iter().enumerate() {
        let mut p = [0u8; 7];
        p.copy_from_slice(&frame[*s..s + 7]);
        out[2 * k] = ambe49_restore(&p);
    }
    for (k, s) in UNALIGNED.iter().enumerate() {
        let mut p = [0u8; 7];
        for j in 0..6 {
            p[j] = frame[s + j] << 1 | frame[s + j + 1] >> 7;
        }
        p[6] = frame[s + 6] << 1;
        out[2 * k + 1] = ambe49_restore(&p);
    }
    out
}

// ------------------------------------------------------------------ frames

/// A 43-byte `NXDND` datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nxdnd {
    pub src: u16,
    pub dst: u16,
    pub flags: u8,
    pub lich: u8,
    pub sacch: [u8; 4],
    pub payload: [u8; 28],
}

impl Nxdnd {
    pub const LEN: usize = 43;

    pub fn to_bytes(&self) -> [u8; 43] {
        let mut f = [0u8; 43];
        f[..5].copy_from_slice(b"NXDND");
        f[5..7].copy_from_slice(&self.src.to_be_bytes());
        f[7..9].copy_from_slice(&self.dst.to_be_bytes());
        f[9] = self.flags;
        f[10] = self.lich;
        f[11..15].copy_from_slice(&self.sacch);
        f[15..].copy_from_slice(&self.payload);
        f
    }

    pub fn parse(d: &[u8]) -> Option<Nxdnd> {
        if d.len() != Self::LEN || !d.starts_with(b"NXDND") {
            return None;
        }
        let mut payload = [0u8; 28];
        payload.copy_from_slice(&d[15..]);
        Some(Nxdnd {
            src: u16::from_be_bytes([d[5], d[6]]),
            dst: u16::from_be_bytes([d[7], d[8]]),
            flags: d[9],
            lich: d[10],
            sacch: [d[11], d[12], d[13], d[14]],
            payload,
        })
    }

    pub fn group(&self) -> bool {
        self.flags & FLAG_GROUP != 0
    }

    /// The four AMBE frames of a voice datagram.
    pub fn ambe(&self) -> [[u8; 7]; 4] {
        let mut f = [0u8; 43];
        f[15..].copy_from_slice(&self.payload);
        unpack_voice(&f)
    }
}

/// Builds the outbound frames of one transmission.
#[derive(Debug, Clone)]
pub struct NxdnTx {
    pub src: u16,
    pub dst: u16,
    pub group: bool,
    pub ran: u8,
    counter: u8,
}

impl NxdnTx {
    pub fn new(src: u16, dst: u16, group: bool) -> Self {
        NxdnTx { src, dst, group, ran: DEFAULT_RAN, counter: 0 }
    }

    fn header_like(&self, msg: u8, flag: u8) -> [u8; 43] {
        let l3 = layer3(msg, self.src, self.dst, self.group);
        let mut payload = [0u8; 28];
        payload[..14].copy_from_slice(&l3);
        payload[14..].copy_from_slice(&l3);
        Nxdnd {
            src: self.src,
            dst: self.dst,
            flags: flag | if self.group { FLAG_GROUP } else { 0 },
            lich: LICH_HEADER,
            sacch: sacch(0, self.ran, HEADER_SACCH_DATA),
            payload,
        }
        .to_bytes()
    }

    /// Call header; the next voice frame uses counter one.
    pub fn header(&mut self) -> [u8; 43] {
        self.counter = 1;
        self.header_like(MSG_VCALL, FLAG_HEADER)
    }

    /// Voice frame carrying four AMBE frames and the next 18-bit section of
    /// the call's Layer 3 message in SACCH.
    pub fn voice(&mut self, ambe: &[[u8; 7]; 4]) -> [u8; 43] {
        let l3 = layer3(MSG_VCALL, self.src, self.dst, self.group);
        let n = self.counter % 4;
        let offset = 18 * n as usize;
        let data = (0..18).fold(0u32, |a, i| a << 1 | u32::from(get_bit(&l3, offset + i)));
        let mut f = Nxdnd {
            src: self.src,
            dst: self.dst,
            flags: if self.group { FLAG_GROUP } else { 0 },
            lich: LICH_VOICE,
            sacch: sacch(3 - n, self.ran, data),
            payload: [0; 28],
        }
        .to_bytes();
        pack_voice(&mut f, ambe);
        self.counter = self.counter.wrapping_add(1);
        f
    }

    /// Release header; resets the counter.
    pub fn release(&mut self) -> [u8; 43] {
        self.counter = 0;
        self.header_like(MSG_TX_REL, FLAG_RELEASE)
    }
}

// ------------------------------------------------------------------ client

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NxdnEvent {
    Send(Vec<u8>),
    /// Close and reopen the socket before the next send.
    Reopen,
    Status(LinkStatus),
    /// Start of a received call (header, or first voice frame on late entry).
    Header { src: u16, dst: u16, group: bool },
    Voice { src: u16, dst: u16, ambe: [[u8; 7]; 4] },
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NxdnState {
    Idle,
    Linking,
    Linked,
}

#[derive(Debug)]
pub struct NxdnClient {
    pub callsign: String,
    /// Local NXDN ID; zero refuses to connect.
    pub local_id: u16,
    pub reflector_id: u16,
    /// Displayed name; defaults to the reflector ID.
    pub name: String,
    /// See the module note on liveness. Default `true`.
    pub reconnect: bool,
    state: NxdnState,
    timers: Timers,
    reconnecting: bool,
    rx: Option<(u16, u16)>,
    rx_last: u64,
}

impl NxdnClient {
    pub fn new(callsign: &str, local_id: u16, reflector_id: u16) -> Self {
        NxdnClient {
            callsign: callsign.trim().to_string(),
            local_id,
            reflector_id,
            name: reflector_id.to_string(),
            reconnect: true,
            state: NxdnState::Idle,
            timers: Timers::default(),
            reconnecting: false,
            rx: None,
            rx_last: 0,
        }
    }

    pub fn state(&self) -> NxdnState {
        self.state
    }

    fn poll(&self) -> NxdnEvent {
        NxdnEvent::Send(poll(&self.callsign, self.reflector_id))
    }

    pub fn start(&mut self, now: u64) -> Vec<NxdnEvent> {
        if self.local_id == 0 {
            // Check the local NXDN ID before connecting.
            return vec![NxdnEvent::Status(LinkStatus::NotLinked)];
        }
        self.state = NxdnState::Linking;
        self.timers.reset(now);
        let mut ev = Vec::new();
        if !self.reconnecting {
            ev.push(NxdnEvent::Status(LinkStatus::Linking(self.name.clone())));
        }
        ev.push(self.poll());
        ev
    }

    pub fn stop(&mut self) -> Vec<NxdnEvent> {
        let was = self.state;
        self.state = NxdnState::Idle;
        self.reconnecting = false;
        let mut ev = self.end_rx();
        if was != NxdnState::Idle {
            ev.push(NxdnEvent::Send(unlink(&self.callsign, self.reflector_id)));
        }
        ev.push(NxdnEvent::Status(LinkStatus::NotLinked));
        ev
    }

    fn end_rx(&mut self) -> Vec<NxdnEvent> {
        self.rx.take().map(|_| NxdnEvent::End).into_iter().collect()
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<NxdnEvent> {
        if self.state == NxdnState::Idle {
            return Vec::new();
        }
        if d.starts_with(b"NXDNP") {
            self.timers.last_heard = now;
            if self.state == NxdnState::Linking {
                self.state = NxdnState::Linked;
                self.reconnecting = false;
                return vec![NxdnEvent::Status(LinkStatus::Linked(self.name.clone()))];
            }
            return Vec::new();
        }
        if self.state != NxdnState::Linked {
            return Vec::new();
        }
        let Some(f) = Nxdnd::parse(d) else { return Vec::new() };
        self.rx_last = now;
        let key = (f.src, f.dst);
        let mut ev = Vec::new();
        if f.flags & FLAG_RELEASE != 0 {
            return self.end_rx();
        }
        if self.rx != Some(key) {
            ev.extend(self.end_rx());
            self.rx = Some(key);
            ev.push(NxdnEvent::Header { src: f.src, dst: f.dst, group: f.group() });
        }
        if f.flags & FLAG_HEADER == 0 {
            ev.push(NxdnEvent::Voice { src: f.src, dst: f.dst, ambe: f.ambe() });
        }
        ev
    }

    pub fn tick(&mut self, now: u64) -> Vec<NxdnEvent> {
        match self.state {
            NxdnState::Idle => Vec::new(),
            NxdnState::Linked if self.timers.expired(now) => {
                let mut ev = self.end_rx();
                if !self.reconnect {
                    self.state = NxdnState::Idle;
                    ev.push(NxdnEvent::Status(LinkStatus::NotLinked));
                    return ev;
                }
                ev.push(NxdnEvent::Status(LinkStatus::Reconnecting));
                ev.push(NxdnEvent::Reopen);
                self.reconnecting = true;
                ev.extend(self.start(now));
                ev
            }
            _ => {
                let mut ev = Vec::new();
                if self.rx.is_some() && now.saturating_sub(self.rx_last) >= RX_STREAM_TIMEOUT_MS {
                    ev.extend(self.end_rx());
                }
                if self.timers.due(now, POLL_MS) {
                    ev.push(self.poll());
                }
                ev
            }
        }
    }

    /// Transmit builder for a call from the local ID.
    pub fn tx(&self, dst: u16, group: bool) -> NxdnTx {
        NxdnTx::new(self.local_id, dst, group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reflector::{hex, to_bits};

    const HEADER: &str = "4E58444E440123045605810110000F01002001230456000000000000000100200123045600000000000000";
    const VOICE: &str = "4E58444E440123045601AC818004BD052C4C29F0DE684820D20D25800042168CE2A095345754CAAF1DE000";
    const RELEASE: &str = "4E58444E440123045609810110000F08002001230456000000000000000800200123045600000000000000";

    fn ambe_input() -> [[u8; 7]; 4] {
        let v = hex("0123456789AB80B0C0D0E0F0018011223344556600778899AABBCC80");
        let mut out = [[0u8; 7]; 4];
        for (k, o) in out.iter_mut().enumerate() {
            o.copy_from_slice(&v[k * 7..k * 7 + 7]);
        }
        out
    }

    #[test]
    fn poll_and_disconnect_fixtures() {
        assert_eq!(poll("N0CALL", 0x0456), hex("4E58444E504E3043414C4C202020200456"));
        assert_eq!(unlink("N0CALL", 0x0456), hex("4E58444E554E3043414C4C202020200456"));
    }

    #[test]
    fn ambe_permutation_vectors() {
        let a: [u8; 7] = hex("0123456789AB80").try_into().unwrap();
        assert_eq!(ambe49_reorder(&a).to_vec(), hex("052C4C29F0DE00"));
        assert_eq!(ambe49_reorder(&[0xFF; 7]).to_vec(), hex("FFFFFFFFFFFF80"));
    }

    #[test]
    fn sacch_crc_vectors() {
        // 24 input bits 123456, CRC, two zero fill bits.
        let crc = sacch_crc6(&to_bits(&[0x12, 0x34, 0x56], 24));
        assert_eq!([0x12, 0x34, 0x56, crc << 2], [0x12, 0x34, 0x56, 0x18]);
        // The SACCH fields of the captured header and voice frames.
        assert_eq!(sacch(0, 1, HEADER_SACCH_DATA), [0x01, 0x10, 0x00, 0x0F]);
        assert!(sacch_ok(&[0x81, 0x80, 0x04, 0xBD]));
        assert!(!sacch_ok(&[0x81, 0x80, 0x05, 0xBD]));
    }

    #[test]
    fn transmit_fixtures() {
        let mut tx = NxdnTx::new(0x0123, 0x0456, true);
        assert_eq!(tx.header().to_vec(), hex(HEADER));
        assert_eq!(tx.voice(&ambe_input()).to_vec(), hex(VOICE));
        assert_eq!(tx.release().to_vec(), hex(RELEASE));
        // After a release the next header restarts the fragment cycle.
        tx.header();
        let v = Nxdnd::parse(&tx.voice(&ambe_input())).unwrap();
        assert_eq!(v.sacch[0] >> 6, 2);
    }

    #[test]
    fn sacch_cycles_through_layer3() {
        let mut tx = NxdnTx::new(0x0123, 0x0456, true);
        tx.header();
        let structures: Vec<u8> = (0..4).map(|_| Nxdnd::parse(&tx.voice(&[[0; 7]; 4])).unwrap().sacch[0] >> 6).collect();
        assert_eq!(structures, vec![2, 1, 0, 3]);
    }

    #[test]
    fn receive_extracts_ambe_blocks() {
        let f: [u8; 43] = hex(VOICE).try_into().unwrap();
        assert_eq!(unpack_voice(&f), ambe_input());
        let mut c = NxdnClient::new("N0CALL", 0x0789, 0x0456);
        c.start(0);
        assert_eq!(c.on_datagram(1, &poll("N0CALL", 0x0456)), vec![NxdnEvent::Status(LinkStatus::Linked("1110".into()))]);
        assert_eq!(c.on_datagram(2, &hex(HEADER)), vec![NxdnEvent::Header { src: 0x0123, dst: 0x0456, group: true }]);
        assert_eq!(c.on_datagram(3, &hex(VOICE)), vec![NxdnEvent::Voice { src: 0x0123, dst: 0x0456, ambe: ambe_input() }]);
        assert_eq!(c.on_datagram(4, &hex(RELEASE)), vec![NxdnEvent::End]);
        // Late entry: voice without a header still opens the call.
        let ev = c.on_datagram(5, &hex(VOICE));
        assert!(matches!(ev[0], NxdnEvent::Header { .. }));
        assert_eq!(c.tick(1_100), vec![NxdnEvent::End]);
    }

    #[test]
    fn link_timeout_reconnects_by_decision() {
        let mut c = NxdnClient::new("N0CALL", 0x0789, 0x0456);
        let ev = c.start(0);
        assert_eq!(ev, vec![NxdnEvent::Status(LinkStatus::Linking("1110".into())), NxdnEvent::Send(poll("N0CALL", 0x0456))]);
        c.on_datagram(10, b"NXDNPREFLECTOR  \x04\x56");
        assert_eq!(c.tick(5_000), vec![NxdnEvent::Send(poll("N0CALL", 0x0456))]);
        let ev = c.tick(20_010);
        assert_eq!(ev, vec![NxdnEvent::Status(LinkStatus::Reconnecting), NxdnEvent::Reopen, NxdnEvent::Send(poll("N0CALL", 0x0456))]);
        assert_eq!(c.on_datagram(20_100, &poll("X", 0x456)), vec![NxdnEvent::Status(LinkStatus::Linked("1110".into()))]);
        assert_eq!(c.stop(), vec![NxdnEvent::Send(unlink("N0CALL", 0x0456)), NxdnEvent::Status(LinkStatus::NotLinked)]);

        let mut legacy = NxdnClient::new("N0CALL", 0x0789, 0x0456);
        legacy.reconnect = false;
        legacy.start(0);
        legacy.on_datagram(1, &poll("X", 0x456));
        assert_eq!(legacy.tick(20_001), vec![NxdnEvent::Status(LinkStatus::NotLinked)]);
        assert_eq!(legacy.state(), NxdnState::Idle);
    }

    #[test]
    fn zero_local_id_refuses() {
        let mut c = NxdnClient::new("N0CALL", 0, 0x0456);
        assert_eq!(c.start(0), vec![NxdnEvent::Status(LinkStatus::NotLinked)]);
        assert_eq!(c.state(), NxdnState::Idle);
    }
}
