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

//! P25 reflector link.
//!
//! P25 Phase 1 reflectors speak a simple UDP protocol, port 41000 by default:
//! - **Poll** `F0` + callsign (10 bytes, space padded), every 5 s. The
//!   reflector answers with a poll; the first answer means linked.
//! - **Unlink** `F1` + callsign.
//! - **Voice** travels as one datagram per IMBE frame. Each 180 ms voice
//!   superframe is an LDU1 (records `62`–`6A`) then an LDU2 (`6B`–`73`):
//!   eighteen records, each carrying one 11-byte IMBE frame (88 bits, no
//!   FEC: the plugin codec `imbe-p25`). The records follow the TIA-102 DFSI
//!   block layout. LDU1 records `64`–`66` carry the link control: `64` the
//!   format (group or unit-to-unit), manufacturer and service options, `65`
//!   the 24-bit destination (talkgroup) and `66` the 24-bit source ID. LDU2
//!   records `6D`–`70` carry the encryption sync (RedDV sends clear voice).
//! - **Terminator** `80`, 17 bytes, ends the call.
//!
//! Written from the public descriptions of the protocol and the TIA-102 frame
//! layouts. **Open:** the fixed bytes RedDV puts in the record headers (the
//! DFSI control fields of `62`/`6B` and the status bytes) are its best
//! reading and are confirmed against a test reflector before public use.
//! Receive only depends on the record type and the IMBE and link-control
//! positions.
//!
//! [`P25Client`] is sans-IO in the style of [`crate::nxdn::NxdnClient`].

use crate::reflector::{fixed, LinkStatus, Timers};

pub const DEFAULT_PORT: u16 = 41000;
pub const POLL_MS: u64 = 5_000;
/// An open receive stream with no records for this long is closed with `End`.
pub const RX_STREAM_TIMEOUT_MS: u64 = 1_000;

pub const POLL: u8 = 0xF0;
pub const UNLINK: u8 = 0xF1;
pub const TERMINATOR: u8 = 0x80;
pub const TERMINATOR_LEN: usize = 17;
pub const IMBE_BYTES: usize = 11;

/// First record type of LDU1 and LDU2; each LDU has nine.
pub const LDU1: u8 = 0x62;
pub const LDU2: u8 = 0x6B;

/// Link control format: group voice channel user.
pub const LCF_GROUP: u8 = 0x00;
/// Link control format: unit-to-unit voice channel user.
pub const LCF_PRIVATE: u8 = 0x03;
/// Algorithm ID for clear (unencrypted) voice.
pub const ALG_CLEAR: u8 = 0x80;

/// Record length and IMBE offset by type, or `None` for a non-voice record.
pub fn layout(kind: u8) -> Option<(usize, usize)> {
    Some(match kind {
        0x62 | 0x6B => (22, 10),
        0x63 | 0x6C => (14, 1),
        0x64..=0x69 | 0x6D..=0x72 => (17, 5),
        0x6A | 0x73 => (16, 4),
        _ => return None,
    })
}

/// Position of a record type within the superframe (0–17).
pub fn position(kind: u8) -> Option<usize> {
    layout(kind).map(|_| (kind - LDU1) as usize)
}

fn control(kind: u8, callsign: &str) -> Vec<u8> {
    let mut p = vec![kind];
    p.extend(fixed(callsign, 10, b' '));
    p
}

/// 11-byte poll: `F0` and the callsign.
pub fn poll(callsign: &str) -> Vec<u8> {
    control(POLL, callsign)
}

/// 11-byte unlink: `F1` and the callsign.
pub fn unlink(callsign: &str) -> Vec<u8> {
    control(UNLINK, callsign)
}

pub fn terminator() -> Vec<u8> {
    let mut t = vec![0u8; TERMINATOR_LEN];
    t[0] = TERMINATOR;
    t
}

fn id24(b: &[u8]) -> u32 {
    u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2])
}

/// One received voice record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub kind: u8,
    pub imbe: [u8; IMBE_BYTES],
}

impl Record {
    pub fn parse(d: &[u8]) -> Option<Record> {
        let kind = *d.first()?;
        let (len, at) = layout(kind)?;
        if d.len() < len {
            return None;
        }
        let mut imbe = [0u8; IMBE_BYTES];
        imbe.copy_from_slice(&d[at..at + IMBE_BYTES]);
        Some(Record { kind, imbe })
    }
}

// ----------------------------------------------------------------- transmit

/// Builds the eighteen records of each superframe for one outgoing call.
#[derive(Debug, Clone)]
pub struct P25Tx {
    pub src: u32,
    pub dst: u32,
    pub group: bool,
    n: usize,
}

impl P25Tx {
    pub fn new(src: u32, dst: u32, group: bool) -> Self {
        P25Tx { src: src & 0xFF_FFFF, dst: dst & 0xFF_FFFF, group, n: 0 }
    }

    /// The record carrying the next IMBE frame.
    pub fn voice(&mut self, imbe: &[u8; IMBE_BYTES]) -> Vec<u8> {
        let kind = LDU1 + self.n as u8;
        self.n = (self.n + 1) % 18;
        let (len, at) = layout(kind).unwrap();
        let mut r = vec![0u8; len];
        r[0] = kind;
        match kind {
            // DFSI control fields of the first record of each LDU.
            0x62 | 0x6B => r[1..10].copy_from_slice(&[0x02, 0x02, 0x0C, 0x0B, 0x12, 0x64, 0x00, 0x00, 0x80]),
            0x64 => r[1..4].copy_from_slice(&[if self.group { LCF_GROUP } else { LCF_PRIVATE }, 0x00, 0x00]),
            0x65 => r[1..4].copy_from_slice(&self.dst.to_be_bytes()[1..]),
            0x66 => r[1..4].copy_from_slice(&self.src.to_be_bytes()[1..]),
            0x70 => r[1] = ALG_CLEAR,
            _ => {}
        }
        r[at..at + IMBE_BYTES].copy_from_slice(imbe);
        // Status byte before the IMBE frame on the 17-byte records, after it on 63/6C.
        if at == 5 {
            r[4] = 0x02;
        }
        if kind == 0x63 || kind == 0x6C {
            r[13] = 0x02;
        }
        r
    }

    /// The call terminator; the next call starts a new superframe.
    pub fn end(&mut self) -> Vec<u8> {
        self.n = 0;
        terminator()
    }
}

// ------------------------------------------------------------------ client

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum P25Event {
    Send(Vec<u8>),
    /// Close and reopen the socket before the next send.
    Reopen,
    Status(LinkStatus),
    /// Start of a received call, once its link control is known.
    Header { src: u32, dst: u32, group: bool },
    Voice { imbe: [u8; IMBE_BYTES] },
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P25State {
    Idle,
    Linking,
    Linked,
}

/// Receive state of one incoming call.
#[derive(Debug, Default)]
struct Rx {
    group: bool,
    dst: Option<u32>,
    announced: bool,
    /// IMBE frames held until the source ID arrives (at most one LDU).
    pending: Vec<[u8; IMBE_BYTES]>,
    last: u64,
}

#[derive(Debug)]
pub struct P25Client {
    pub callsign: String,
    /// Local P25 ID (24 bits); zero refuses to connect.
    pub local_id: u32,
    pub reflector_id: u32,
    pub name: String,
    pub reconnect: bool,
    state: P25State,
    timers: Timers,
    reconnecting: bool,
    rx: Option<Rx>,
}

impl P25Client {
    pub fn new(callsign: &str, local_id: u32, reflector_id: u32) -> Self {
        P25Client {
            callsign: callsign.trim().to_ascii_uppercase(),
            local_id,
            reflector_id,
            name: reflector_id.to_string(),
            reconnect: true,
            state: P25State::Idle,
            timers: Timers::default(),
            reconnecting: false,
            rx: None,
        }
    }

    pub fn state(&self) -> P25State {
        self.state
    }

    pub fn start(&mut self, now: u64) -> Vec<P25Event> {
        if self.local_id == 0 {
            return vec![P25Event::Status(LinkStatus::NotLinked)];
        }
        self.state = P25State::Linking;
        self.timers.reset(now);
        let mut ev = Vec::new();
        if !self.reconnecting {
            ev.push(P25Event::Status(LinkStatus::Linking(self.name.clone())));
        }
        ev.push(P25Event::Send(poll(&self.callsign)));
        ev
    }

    pub fn stop(&mut self) -> Vec<P25Event> {
        let was = self.state;
        self.state = P25State::Idle;
        self.reconnecting = false;
        let mut ev = self.end_rx();
        if was != P25State::Idle {
            ev.push(P25Event::Send(unlink(&self.callsign)));
        }
        ev.push(P25Event::Status(LinkStatus::NotLinked));
        ev
    }

    fn end_rx(&mut self) -> Vec<P25Event> {
        match self.rx.take() {
            Some(rx) if rx.announced => vec![P25Event::End],
            _ => Vec::new(),
        }
    }

    fn announce(&mut self, src: u32) -> Vec<P25Event> {
        let reflector = self.reflector_id;
        let Some(rx) = self.rx.as_mut() else { return Vec::new() };
        rx.announced = true;
        let mut ev = vec![P25Event::Header { src, dst: rx.dst.unwrap_or(reflector), group: rx.group }];
        ev.extend(rx.pending.drain(..).map(|imbe| P25Event::Voice { imbe }));
        ev
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<P25Event> {
        if self.state == P25State::Idle || d.is_empty() {
            return Vec::new();
        }
        if d[0] == POLL {
            self.timers.last_heard = now;
            if self.state == P25State::Linking {
                self.state = P25State::Linked;
                self.reconnecting = false;
                return vec![P25Event::Status(LinkStatus::Linked(self.name.clone()))];
            }
            return Vec::new();
        }
        if self.state != P25State::Linked {
            return Vec::new();
        }
        if d[0] == TERMINATOR {
            return self.end_rx();
        }
        let Some(rec) = Record::parse(d) else { return Vec::new() };
        let rx = self.rx.get_or_insert_with(|| Rx { group: true, ..Rx::default() });
        rx.last = now;
        let mut ev = Vec::new();
        match rec.kind {
            0x64 => rx.group = d[1] != LCF_PRIVATE,
            0x65 => rx.dst = Some(id24(&d[1..4])),
            _ => {}
        }
        if rec.kind == 0x66 && !rx.announced {
            ev.extend(self.announce(id24(&d[1..4])));
        }
        let rx = self.rx.as_mut().unwrap();
        if rx.announced {
            ev.push(P25Event::Voice { imbe: rec.imbe });
        } else {
            rx.pending.push(rec.imbe);
            // Late entry past LDU1: open the call without a source ID.
            if rx.pending.len() >= 9 {
                ev.extend(self.announce(0));
            }
        }
        ev
    }

    pub fn tick(&mut self, now: u64) -> Vec<P25Event> {
        match self.state {
            P25State::Idle => Vec::new(),
            P25State::Linked if self.timers.expired(now) => {
                let mut ev = self.end_rx();
                if !self.reconnect {
                    self.state = P25State::Idle;
                    ev.push(P25Event::Status(LinkStatus::NotLinked));
                    return ev;
                }
                ev.push(P25Event::Status(LinkStatus::Reconnecting));
                ev.push(P25Event::Reopen);
                self.reconnecting = true;
                ev.extend(self.start(now));
                ev
            }
            _ => {
                let mut ev = Vec::new();
                if self.rx.as_ref().is_some_and(|rx| now.saturating_sub(rx.last) >= RX_STREAM_TIMEOUT_MS) {
                    ev.extend(self.end_rx());
                }
                if self.timers.due(now, POLL_MS) {
                    ev.push(P25Event::Send(poll(&self.callsign)));
                }
                ev
            }
        }
    }

    /// Transmit builder for a group call to the linked reflector.
    pub fn tx(&self) -> P25Tx {
        P25Tx::new(self.local_id, self.reflector_id, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reflector::hex;

    fn imbe(n: u8) -> [u8; IMBE_BYTES] {
        [n; IMBE_BYTES]
    }

    #[test]
    fn poll_and_unlink() {
        assert_eq!(poll("VK2AMV"), hex("F0 564B32414D56 20202020"));
        assert_eq!(unlink("VK2AMV"), hex("F1 564B32414D56 20202020"));
        assert_eq!(terminator().len(), 17);
    }

    #[test]
    fn superframe_layout() {
        let mut tx = P25Tx::new(5_051_234, 10_200, true);
        let recs: Vec<Vec<u8>> = (0..18).map(|i| tx.voice(&imbe(i))).collect();
        let kinds: Vec<u8> = recs.iter().map(|r| r[0]).collect();
        assert_eq!(kinds, (0x62..=0x73).collect::<Vec<u8>>());
        let lens: Vec<usize> = recs.iter().map(Vec::len).collect();
        assert_eq!(lens, vec![22, 14, 17, 17, 17, 17, 17, 17, 16, 22, 14, 17, 17, 17, 17, 17, 17, 16]);
        for (i, r) in recs.iter().enumerate() {
            assert_eq!(Record::parse(r).unwrap().imbe, imbe(i as u8), "record {:02X}", r[0]);
        }
        // Link control: group call, destination 10200, source 5051234.
        assert_eq!(recs[2][1], LCF_GROUP);
        assert_eq!(&recs[3][1..4], &hex("0027D8")[..]);
        assert_eq!(&recs[4][1..4], &hex("4D1362")[..]);
        assert_eq!(recs[14][1], ALG_CLEAR);
        // The next superframe starts again at 62.
        assert_eq!(tx.voice(&imbe(0))[0], 0x62);
        assert_eq!(tx.end()[0], TERMINATOR);
        assert_eq!(tx.voice(&imbe(0))[0], 0x62);
    }

    fn linked() -> P25Client {
        let mut c = P25Client::new("VK2AMV", 5_051_234, 10_200);
        assert_eq!(
            c.start(0),
            vec![P25Event::Status(LinkStatus::Linking("10200".into())), P25Event::Send(poll("VK2AMV"))]
        );
        assert_eq!(c.on_datagram(5, &poll("P25REF")), vec![P25Event::Status(LinkStatus::Linked("10200".into()))]);
        c
    }

    #[test]
    fn receive_holds_voice_until_the_source_is_known() {
        let mut c = linked();
        let mut tx = P25Tx::new(3_109_901, 10_200, true);
        let mut ev = Vec::new();
        for i in 0..18 {
            ev.extend(c.on_datagram(10 + i as u64, &tx.voice(&imbe(i))));
        }
        assert_eq!(ev[0], P25Event::Header { src: 3_109_901, dst: 10_200, group: true });
        let frames: Vec<u8> = ev[1..].iter().map(|e| if let P25Event::Voice { imbe } = e { imbe[0] } else { 99 }).collect();
        assert_eq!(frames, (0..18).collect::<Vec<u8>>());
        assert_eq!(c.on_datagram(40, &tx.end()), vec![P25Event::End]);
    }

    #[test]
    fn late_entry_and_timeout() {
        let mut c = linked();
        let mut tx = P25Tx::new(1234, 10_200, false);
        for i in 0..9 {
            tx.voice(&imbe(i));
        }
        // Joining at LDU2: no source ID, the call opens after nine frames.
        let mut ev = Vec::new();
        for i in 9..18 {
            ev.extend(c.on_datagram(100, &tx.voice(&imbe(i))));
        }
        assert_eq!(ev[0], P25Event::Header { src: 0, dst: 10_200, group: true });
        assert_eq!(ev.len(), 10);
        assert_eq!(c.tick(1_200), vec![P25Event::End]);
        // A private call's LDU1 marks the call unit-to-unit.
        let mut ev = Vec::new();
        for i in 0..9 {
            ev.extend(c.on_datagram(2_000, &tx.voice(&imbe(i))));
        }
        assert_eq!(ev[0], P25Event::Header { src: 1234, dst: 10_200, group: false });
    }

    #[test]
    fn link_timeout_reconnects_and_stop_unlinks() {
        let mut c = linked();
        assert_eq!(c.tick(5_000), vec![P25Event::Send(poll("VK2AMV"))]);
        let ev = c.tick(20_010);
        assert_eq!(ev, vec![P25Event::Status(LinkStatus::Reconnecting), P25Event::Reopen, P25Event::Send(poll("VK2AMV"))]);
        assert_eq!(c.on_datagram(20_100, &poll("X")), vec![P25Event::Status(LinkStatus::Linked("10200".into()))]);
        assert_eq!(c.stop(), vec![P25Event::Send(unlink("VK2AMV")), P25Event::Status(LinkStatus::NotLinked)]);
    }

    #[test]
    fn zero_id_refuses() {
        let mut c = P25Client::new("VK2AMV", 0, 10_200);
        assert_eq!(c.start(0), vec![P25Event::Status(LinkStatus::NotLinked)]);
    }
}
