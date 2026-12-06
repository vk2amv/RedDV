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

//! M17 reflector link.
//!
//! M17 reflectors (mrefd, urfd) use UDP, port 17000 by default:
//! - **Connect** `CONN` + the client callsign (6 bytes, base 40) + the
//!   module letter; the reflector answers `ACKN`, or `NACK` (refused).
//! - **Keepalive** the reflector sends `PING` + its callsign about every
//!   3 s; the client answers `PONG` + its own callsign. Nothing heard for
//!   30 s means the link is gone.
//! - **Disconnect** `DISC` + callsign; the reflector confirms with `DISC`.
//! - **Voice** `M17 ` packets of 54 bytes, one per 40 ms: stream ID (2),
//!   LICH (destination 6, source 6, frame type 2, meta 14), frame number
//!   (2, top bit set on the last packet), payload (16: two Codec2 3200
//!   frames of 8 bytes, 20 ms each), CRC (2) over the preceding 52 bytes.
//!   The destination is `@ALL` (broadcast) for a call to the module,
//!   `#PARROT` for the reflector's echo test, or a callsign.
//!
//! Callsigns are base-40 numbers over the alphabet ` A–Z 0–9 - / .`, the
//! first character least significant. The CRC is the M17 CRC-16 (polynomial
//! 0x5935, initial value 0xFFFF).
//!
//! Written from the M17 specification and the public urfd/mrefd packet
//! descriptions. [`M17Client`] is sans-IO in the style of the other clients.

use crate::reflector::LinkStatus;

pub const DEFAULT_PORT: u16 = 17_000;
pub const PACKET_LEN: usize = 54;
/// Codec2 3200: 8 bytes per 20 ms.
pub const CODEC2_BYTES: usize = 8;
/// Plugin codec ids: voice-only streams carry two 3200 frames per packet,
/// voice+data streams one 1600 frame (40 ms) plus 8 bytes of data.
pub const CODEC_3200: &str = "codec2-3200";
pub const CODEC_1600: &str = "codec2-1600";
/// A gap of up to this many packets (1 s) is filled with erased frames.
pub const MAX_CONCEAL_PACKETS: u16 = 25;
/// Stream, voice only (Codec2 3200), no encryption.
pub const TYPE_VOICE_3200: u16 = 0x0005;
/// Silence for this long after linking (or since the last PING) drops the link.
pub const TIMEOUT_MS: u64 = 30_000;
/// Resend CONN while the reflector has not answered.
pub const CONNECT_RETRY_MS: u64 = 3_000;
pub const RX_STREAM_TIMEOUT_MS: u64 = 1_000;

const ALPHABET: &[u8; 40] = b" ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-/.";

/// The broadcast destination: every station (all address bits set).
pub const BROADCAST: &str = "@ALL";
/// The reflector's echo test (mrefd 1.x): the call comes back to the sender only.
pub const PARROT: &str = "#PARROT";
/// `#` addresses (libm17's hash space): 40^9 plus the base-40 value of up to
/// eight characters after the `#`, below 40^9 + 40^8.
const HASH_BASE: u64 = 40u64.pow(9);
const HASH_END: u64 = HASH_BASE + 40u64.pow(8);

fn base40(s: &str) -> u64 {
    s.to_ascii_uppercase().bytes().rev().fold(0u64, |v, c| v * 40 + ALPHABET.iter().position(|a| *a == c).unwrap_or(0) as u64)
}

/// Base-40 callsign, up to 9 characters (unknown characters count as space);
/// `@ALL` is the broadcast address, `#NAME` (up to 8 after the `#`) the hash space.
pub fn encode_callsign(call: &str) -> [u8; 6] {
    if call == BROADCAST {
        return [0xFF; 6];
    }
    let v = match call.strip_prefix('#') {
        Some(rest) => HASH_BASE + base40(&rest.chars().take(8).collect::<String>()),
        None => base40(&call.chars().take(9).collect::<String>()),
    };
    let b = v.to_be_bytes();
    let mut out = [0u8; 6];
    out.copy_from_slice(&b[2..]);
    out
}

pub fn decode_callsign(b: &[u8]) -> String {
    let mut v = b.iter().take(6).fold(0u64, |a, &x| (a << 8) | x as u64);
    if v == 0xFFFF_FFFF_FFFF {
        return BROADCAST.to_owned();
    }
    let mut s = String::new();
    if (HASH_BASE..HASH_END).contains(&v) {
        s.push('#');
        v -= HASH_BASE;
    } else if v >= HASH_BASE {
        return String::new(); // reserved values
    }
    while v > 0 {
        s.push(ALPHABET[(v % 40) as usize] as char);
        v /= 40;
    }
    s.trim_end().to_owned()
}

/// M17 CRC-16: polynomial 0x5935, initial 0xFFFF, MSB first.
pub fn crc(data: &[u8]) -> u16 {
    let mut c: u16 = 0xFFFF;
    for &b in data {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x5935 } else { c << 1 };
        }
    }
    c
}

fn control(tag: &[u8; 4], call: &str) -> Vec<u8> {
    let mut p = tag.to_vec();
    p.extend_from_slice(&encode_callsign(call));
    p
}

pub fn connect(call: &str, module: char) -> Vec<u8> {
    let mut p = control(b"CONN", call);
    p.push(module.to_ascii_uppercase() as u8);
    p
}

pub fn pong(call: &str) -> Vec<u8> {
    control(b"PONG", call)
}

pub fn disconnect(call: &str) -> Vec<u8> {
    control(b"DISC", call)
}

/// A destination as typed: `@ALL`, a `#` name of up to 8 characters, or a
/// callsign of up to 9, from the M17 alphabet (A–Z, 0–9, `-`, `/`, `.`).
/// Blank means `@ALL`; letters are upper-cased.
pub fn normalise_destination(to: &str) -> Result<String, String> {
    let t = to.trim().to_ascii_uppercase();
    if t.is_empty() || t == BROADCAST {
        return Ok(BROADCAST.into());
    }
    let (body, max) = match t.strip_prefix('#') {
        Some(rest) => (rest, 8),
        None => (t.as_str(), 9),
    };
    if body.is_empty() || body.len() > max || !body.bytes().all(|c| c != b' ' && ALPHABET.contains(&c)) {
        return Err(format!(
            "{} is not an M17 destination: use @ALL, #PARROT or a callsign of up to 9 letters, digits, - / or .",
            to.trim()
        ));
    }
    Ok(t)
}

/// The reflector and module as an M17 destination (`M17-002 C`): the name
/// padded to eight characters, then the module.
pub fn destination(reflector: &str, module: char) -> String {
    format!("{:<8}{}", reflector.trim().to_ascii_uppercase(), module.to_ascii_uppercase())
}

/// One voice packet.
pub fn voice_packet(stream: u16, dst: &str, src: &str, frame: u16, last: bool, payload: &[u8; 16]) -> Vec<u8> {
    let mut p = Vec::with_capacity(PACKET_LEN);
    p.extend_from_slice(b"M17 ");
    p.extend_from_slice(&stream.to_be_bytes());
    p.extend_from_slice(&encode_callsign(dst));
    p.extend_from_slice(&encode_callsign(src));
    p.extend_from_slice(&TYPE_VOICE_3200.to_be_bytes());
    p.extend_from_slice(&[0u8; 14]);
    let fn_ = (frame & 0x7FFF) | if last { 0x8000 } else { 0 };
    p.extend_from_slice(&fn_.to_be_bytes());
    p.extend_from_slice(payload);
    let c = crc(&p);
    p.extend_from_slice(&c.to_be_bytes());
    p
}

/// A received voice packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voice {
    pub stream: u16,
    pub src: String,
    pub dst: String,
    pub frame_type: u16,
    pub frame_number: u16,
    pub last: bool,
    /// `codec2-3200` (two frames) or `codec2-1600` (one frame).
    pub codec: &'static str,
    pub frames: Vec<[u8; CODEC2_BYTES]>,
}

impl Voice {
    /// Codec2 frames per packet for this stream type.
    pub fn frames_per_packet(&self) -> usize {
        self.frames.len()
    }
}

pub fn parse_voice(d: &[u8]) -> Option<Voice> {
    if d.len() != PACKET_LEN || !d.starts_with(b"M17 ") || crc(&d[..52]) != u16::from_be_bytes([d[52], d[53]]) {
        return None;
    }
    let frame_type = u16::from_be_bytes([d[18], d[19]]);
    // Voice (or voice+data) and not encrypted.
    if frame_type & 0x0004 == 0 || frame_type & 0x0018 != 0 {
        return None;
    }
    let frame = |at: usize| {
        let mut f = [0u8; CODEC2_BYTES];
        f.copy_from_slice(&d[at..at + CODEC2_BYTES]);
        f
    };
    // Data type bits 1–2: 10 voice only (3200), 11 voice+data (1600 + 8 data bytes).
    let (codec, frames) = if frame_type & 0x0006 == 0x0006 { (CODEC_1600, vec![frame(36)]) } else { (CODEC_3200, vec![frame(36), frame(44)]) };
    let fn_raw = u16::from_be_bytes([d[34], d[35]]);
    Some(Voice {
        stream: u16::from_be_bytes([d[4], d[5]]),
        dst: decode_callsign(&d[6..12]),
        src: decode_callsign(&d[12..18]),
        frame_type,
        frame_number: fn_raw & 0x7FFF,
        last: fn_raw & 0x8000 != 0,
        codec,
        frames,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum M17Event {
    Send(Vec<u8>),
    Reopen,
    Status(LinkStatus),
    Header { src: String, dst: String },
    /// One Codec2 frame: 3200 (20 ms) or 1600 (40 ms). `erased`: the packet
    /// was lost; the decoder should conceal rather than decode `frame`.
    Voice { codec: &'static str, frame: [u8; CODEC2_BYTES], erased: bool },
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M17State {
    Idle,
    Linking,
    Linked,
}

#[derive(Debug)]
pub struct M17Client {
    pub callsign: String,
    pub reflector: String,
    pub module: char,
    pub reconnect: bool,
    state: M17State,
    last_heard: u64,
    last_conn: u64,
    reconnecting: bool,
    /// Stream being received: ID, time of its last packet, last frame number.
    rx: Option<(u16, u64, u16)>,
}

impl M17Client {
    pub fn new(callsign: &str, reflector: &str, module: char) -> Self {
        M17Client {
            callsign: callsign.trim().to_ascii_uppercase(),
            reflector: reflector.trim().to_ascii_uppercase(),
            module: module.to_ascii_uppercase(),
            reconnect: true,
            state: M17State::Idle,
            last_heard: 0,
            last_conn: 0,
            reconnecting: false,
            rx: None,
        }
    }

    pub fn name(&self) -> String {
        format!("{} {}", self.reflector, self.module)
    }

    pub fn state(&self) -> M17State {
        self.state
    }

    pub fn start(&mut self, now: u64) -> Vec<M17Event> {
        self.state = M17State::Linking;
        self.last_heard = now;
        self.last_conn = now;
        let mut ev = Vec::new();
        if !self.reconnecting {
            ev.push(M17Event::Status(LinkStatus::Linking(self.name())));
        }
        ev.push(M17Event::Send(connect(&self.callsign, self.module)));
        ev
    }

    pub fn stop(&mut self) -> Vec<M17Event> {
        let was = self.state;
        self.state = M17State::Idle;
        self.reconnecting = false;
        let mut ev = self.end_rx();
        if was != M17State::Idle {
            ev.push(M17Event::Send(disconnect(&self.callsign)));
        }
        ev.push(M17Event::Status(LinkStatus::NotLinked));
        ev
    }

    fn end_rx(&mut self) -> Vec<M17Event> {
        match self.rx.take() {
            Some(_) => vec![M17Event::End],
            None => Vec::new(),
        }
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<M17Event> {
        if self.state == M17State::Idle || d.len() < 4 {
            return Vec::new();
        }
        match &d[..4] {
            b"ACKN" if self.state == M17State::Linking => {
                self.state = M17State::Linked;
                self.last_heard = now;
                self.reconnecting = false;
                vec![M17Event::Status(LinkStatus::Linked(self.name()))]
            }
            b"NACK" => {
                self.state = M17State::Idle;
                vec![M17Event::Status(LinkStatus::Busy), M17Event::Status(LinkStatus::NotLinked)]
            }
            b"PING" => {
                self.last_heard = now;
                vec![M17Event::Send(pong(&self.callsign))]
            }
            b"DISC" if self.state == M17State::Linked => {
                // The reflector dropped us: link again.
                self.last_heard = 0;
                Vec::new()
            }
            b"M17 " if self.state == M17State::Linked => {
                let Some(v) = parse_voice(d) else { return Vec::new() };
                self.last_heard = now;
                let mut ev = Vec::new();
                let new_stream = self.rx.map(|(s, _, _)| s) != Some(v.stream);
                if new_stream {
                    ev.extend(self.end_rx());
                    // A broadcast (or empty) destination is the linked module: show that.
                    let dst = if v.dst.is_empty() || v.dst == BROADCAST { destination(&self.reflector, self.module) } else { v.dst.clone() };
                    ev.push(M17Event::Header { src: v.src.clone(), dst });
                } else if let Some((_, _, last)) = self.rx {
                    // Packets missing between the last and this one: tell the
                    // decoder to conceal them instead of leaving a hole.
                    let missing = v.frame_number.wrapping_sub(last).wrapping_sub(1) & 0x7FFF;
                    if (1..=MAX_CONCEAL_PACKETS).contains(&missing) {
                        let n = missing as usize * v.frames_per_packet();
                        ev.extend((0..n).map(|_| M17Event::Voice { codec: v.codec, frame: [0; CODEC2_BYTES], erased: true }));
                    }
                }
                self.rx = Some((v.stream, now, v.frame_number));
                ev.extend(v.frames.iter().map(|f| M17Event::Voice { codec: v.codec, frame: *f, erased: false }));
                if v.last {
                    ev.extend(self.end_rx());
                }
                ev
            }
            _ => Vec::new(),
        }
    }

    pub fn tick(&mut self, now: u64) -> Vec<M17Event> {
        let mut ev = Vec::new();
        if self.rx.is_some_and(|(_, t, _)| now.saturating_sub(t) >= RX_STREAM_TIMEOUT_MS) {
            ev.extend(self.end_rx());
        }
        match self.state {
            M17State::Idle => {}
            M17State::Linking if now.saturating_sub(self.last_conn) >= CONNECT_RETRY_MS => {
                self.last_conn = now;
                ev.push(M17Event::Send(connect(&self.callsign, self.module)));
            }
            M17State::Linked if now.saturating_sub(self.last_heard) >= TIMEOUT_MS => {
                ev.extend(self.end_rx());
                if !self.reconnect {
                    self.state = M17State::Idle;
                    ev.push(M17Event::Status(LinkStatus::NotLinked));
                    return ev;
                }
                ev.push(M17Event::Status(LinkStatus::Reconnecting));
                ev.push(M17Event::Reopen);
                self.reconnecting = true;
                ev.extend(self.start(now));
            }
            _ => {}
        }
        ev
    }

    /// Transmit builder for a call through the linked module. `dst` is
    /// normally `@ALL`, as hotspots and radios send (the
    /// reflector routes by module), or `#PARROT` / a callsign.
    pub fn tx(&self, stream: u16, dst: &str) -> M17Tx {
        M17Tx { stream, dst: dst.into(), src: self.callsign.clone(), frame: 0, pending: None }
    }
}

/// Pairs 20 ms Codec2 frames into 40 ms voice packets for one call.
#[derive(Debug, Clone)]
pub struct M17Tx {
    stream: u16,
    dst: String,
    src: String,
    frame: u16,
    pending: Option<[u8; CODEC2_BYTES]>,
}

impl M17Tx {
    /// Add one Codec2 frame; returns a packet every second frame.
    pub fn voice(&mut self, f: &[u8; CODEC2_BYTES]) -> Option<Vec<u8>> {
        match self.pending.take() {
            None => {
                self.pending = Some(*f);
                None
            }
            Some(first) => Some(self.packet(&first, f, false)),
        }
    }

    /// The last packet (a held frame plus silence, or two silent frames).
    pub fn end(&mut self) -> Vec<u8> {
        let first = self.pending.take().unwrap_or(CODEC2_SILENCE);
        self.packet(&first, &CODEC2_SILENCE, true)
    }

    fn packet(&mut self, a: &[u8; CODEC2_BYTES], b: &[u8; CODEC2_BYTES], last: bool) -> Vec<u8> {
        let mut payload = [0u8; 16];
        payload[..8].copy_from_slice(a);
        payload[8..].copy_from_slice(b);
        let p = voice_packet(self.stream, &self.dst, &self.src, self.frame, last, &payload);
        self.frame = (self.frame + 1) & 0x7FFF;
        p
    }
}

/// A Codec2 3200 frame of near silence, used to pad the last packet.
pub const CODEC2_SILENCE: [u8; CODEC2_BYTES] = [0x01, 0x00, 0x09, 0x43, 0x9C, 0xE4, 0x21, 0x08];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callsigns_round_trip_in_base_40() {
        for c in ["VK2AMV", "M17-002 C", "URF307  D", "A", "N0CALL/P"] {
            assert_eq!(decode_callsign(&encode_callsign(c)), c);
        }
        // "A" is 1; the first character is the least significant digit.
        assert_eq!(encode_callsign("A"), [0, 0, 0, 0, 0, 1]);
        assert_eq!(encode_callsign("AB"), [0, 0, 0, 0, 0, 81]);
        assert_eq!(destination("m17-002", 'c'), "M17-002 C");
        assert_eq!(encode_callsign("@ALL"), [0xFF; 6]);
        assert_eq!(decode_callsign(&[0xFF; 6]), "@ALL");
    }

    #[test]
    fn hash_addresses_and_destinations() {
        // 40^9 + base40("PARROT"), libm17's hash space.
        let v = 40u64.pow(9) + base40("PARROT");
        assert_eq!(encode_callsign(PARROT), v.to_be_bytes()[2..]);
        assert_eq!(decode_callsign(&encode_callsign(PARROT)), PARROT);
        assert_eq!(decode_callsign(&encode_callsign("#")), "#");
        assert_eq!(decode_callsign(&encode_callsign("#ABCDEFGH")), "#ABCDEFGH");
        // Beyond the hash space: reserved, decodes to nothing.
        assert_eq!(decode_callsign(&(HASH_END).to_be_bytes()[2..]), "");
        assert_eq!(normalise_destination(" "), Ok("@ALL".into()));
        assert_eq!(normalise_destination("#parrot"), Ok("#PARROT".into()));
        assert_eq!(normalise_destination("vk2amv"), Ok("VK2AMV".into()));
        assert_eq!(normalise_destination("M17-002 C").map_err(|_| ()), Err(()));
        assert!(normalise_destination("#ABCDEFGHI").is_err(), "9 after #");
        assert!(normalise_destination("ABCDEFGHIJ").is_err(), "10 characters");
        assert!(normalise_destination("VK2*").is_err());
        assert!(normalise_destination("#").is_err());
    }

    #[test]
    fn transmissions_go_to_all_and_received_broadcasts_show_the_module() {
        let mut c = M17Client::new("VK2AMV", "M17-002", 'C');
        c.start(0);
        c.on_datagram(1, b"ACKN");
        let mut tx = c.tx(0x55, BROADCAST);
        tx.voice(&[1; 8]);
        let p = tx.voice(&[2; 8]).unwrap();
        assert_eq!(&p[6..12], &[0xFF; 6], "destination @ALL");
        assert_eq!(decode_callsign(&p[12..18]), "VK2AMV");
        let ev = c.on_datagram(10, &voice_packet(9, BROADCAST, "N0CALL", 0, false, &[1; 16]));
        assert_eq!(ev[0], M17Event::Header { src: "N0CALL".into(), dst: "M17-002 C".into() });
    }

    #[test]
    fn crc_matches_the_m17_check_value() {
        // M17 specification test vectors.
        assert_eq!(crc(b""), 0xFFFF);
        assert_eq!(crc(b"A"), 0x206E);
        assert_eq!(crc(b"123456789"), 0x772B);
    }

    #[test]
    fn links_keeps_alive_and_receives_a_call() {
        let mut c = M17Client::new("vk2amv", "M17-002", 'c');
        let ev = c.start(0);
        assert_eq!(ev[1], M17Event::Send(connect("VK2AMV", 'C')));
        assert_eq!(connect("VK2AMV", 'C').len(), 11);
        assert_eq!(c.on_datagram(10, b"ACKN"), vec![M17Event::Status(LinkStatus::Linked("M17-002 C".into()))]);
        let mut ping = b"PING".to_vec();
        ping.extend_from_slice(&encode_callsign("M17-002"));
        assert_eq!(c.on_datagram(3_000, &ping), vec![M17Event::Send(pong("VK2AMV"))]);

        let mut tx = M17Tx { stream: 0x1234, dst: destination("M17-002", 'C'), src: "N0CALL".into(), frame: 0, pending: None };
        assert!(tx.voice(&[1; 8]).is_none());
        let p1 = tx.voice(&[2; 8]).unwrap();
        assert_eq!(p1.len(), PACKET_LEN);
        let p2 = tx.end();
        let ev = c.on_datagram(3_040, &p1);
        assert_eq!(ev[0], M17Event::Header { src: "N0CALL".into(), dst: "M17-002 C".into() });
        let v = |f: [u8; 8]| M17Event::Voice { codec: CODEC_3200, frame: f, erased: false };
        assert_eq!(&ev[1..], &[v([1; 8]), v([2; 8])]);
        let ev = c.on_datagram(3_080, &p2);
        assert_eq!(ev, vec![v(CODEC2_SILENCE), v(CODEC2_SILENCE), M17Event::End]);
        // A corrupted packet is ignored.
        let mut bad = p1.clone();
        bad[40] ^= 1;
        assert!(c.on_datagram(3_100, &bad).is_empty());
        // Silence for 30 s: reconnect.
        let ev = c.tick(40_000);
        assert!(ev.contains(&M17Event::Status(LinkStatus::Reconnecting)));
    }

    #[test]
    fn voice_data_streams_carry_one_1600_frame_and_lost_packets_are_concealed() {
        let mut c = M17Client::new("VK2AMV", "M17-002", 'C');
        c.start(0);
        c.on_datagram(1, b"ACKN");
        let dst = destination("M17-002", 'C');
        // Voice+data (type 0x0007): codec2-1600 in the first 8 bytes, data after.
        let mut p = voice_packet(9, &dst, "N0CALL", 0, false, &[[3u8; 8], [0xEE; 8]].concat().try_into().unwrap());
        p[19] = 0x07;
        let crc_now = crc(&p[..52]);
        p[52..54].copy_from_slice(&crc_now.to_be_bytes());
        let ev = c.on_datagram(10, &p);
        assert_eq!(ev[1], M17Event::Voice { codec: CODEC_1600, frame: [3; 8], erased: false });
        assert_eq!(ev.len(), 2, "the data half is not voice");
        // Voice-only stream with packets 1 and 2 lost: four erased 3200 frames first.
        let mut c = M17Client::new("VK2AMV", "M17-002", 'C');
        c.start(0);
        c.on_datagram(1, b"ACKN");
        c.on_datagram(10, &voice_packet(5, &dst, "N0CALL", 0, false, &[1; 16]));
        let ev = c.on_datagram(130, &voice_packet(5, &dst, "N0CALL", 3, false, &[4; 16]));
        let erased = ev.iter().filter(|e| matches!(e, M17Event::Voice { erased: true, .. })).count();
        assert_eq!(erased, 4);
        assert_eq!(ev.last(), Some(&M17Event::Voice { codec: CODEC_3200, frame: [4; 8], erased: false }));
    }

    #[test]
    fn nack_means_refused() {
        let mut c = M17Client::new("VK2AMV", "M17-002", 'Z');
        c.start(0);
        assert_eq!(c.on_datagram(5, b"NACK").last(), Some(&M17Event::Status(LinkStatus::NotLinked)));
        assert_eq!(c.state(), M17State::Idle);
    }
}
