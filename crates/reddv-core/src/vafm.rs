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

//! VAFM client: Vexillum's analog FM linking protocol, version 0x01
//! (beta), written from the public specification at
//! <https://vexdv.io/reference/vafm>.
//!
//! Every packet has a 32-byte big-endian header: magic `VAFM`, version,
//! type, flags, codec, stream ID (u32), sequence (u32), timestamp in ms
//! (u32), callsign (10 bytes, upper case, space padded) and the payload
//! length (u16, at most 4096). Over UDP one packet is one datagram; over
//! TCP each packet is preceded by its length as a big-endian u16.
//!
//! Session: HELLO → WELCOME. With a passphrase, AUTH (the raw passphrase
//! bytes) → WELCOME again; a wrong one gets ERROR `auth_failed`, and voice
//! before signing in gets ERROR `auth_required`. KEEPALIVE every 20–30 s
//! (the server echoes it); the server drops a session after about 120 s of
//! silence. Voice: one Opus packet (48 kHz mono, 20 ms) per VOICE, a random
//! stream ID per transmission and a sequence from 0; END (or EOT on the
//! last VOICE) closes it. The server forwards voice to everyone but the
//! sender, one talker at a time.
//!
//! The specification does not say how a client learns that a passphrase
//! is required, so RedDV sends AUTH straight after the first WELCOME when
//! one is configured, and reports `auth_required` otherwise.
//!
//! [`VafmClient`] is sans-IO; Opus coding stays outside it.

use crate::reflector::LinkStatus;

pub const DEFAULT_PORT: u16 = 43_000;
pub const HEADER_LEN: usize = 32;
pub const MAX_PAYLOAD: usize = 4096;
pub const VERSION: u8 = 0x01;

pub const T_HELLO: u8 = 0x01;
pub const T_WELCOME: u8 = 0x02;
pub const T_AUTH: u8 = 0x03;
pub const T_KEEPALIVE: u8 = 0x04;
pub const T_VOICE: u8 = 0x05;
pub const T_END: u8 = 0x06;
pub const T_ERROR: u8 = 0x07;
pub const T_NAT_HINT: u8 = 0x08;
pub const T_DISCONNECT: u8 = 0x09;

pub const FLAG_EOT: u8 = 0x01;
pub const CODEC_NONE: u8 = 0x00;
pub const CODEC_OPUS: u8 = 0x01;

/// RedDV sends a keepalive this often (the specification asks for 20–30 s).
const KEEPALIVE_MS: u64 = 25_000;
/// HELLO is repeated this often until WELCOME arrives.
const HELLO_RETRY_MS: u64 = 2_000;
/// No reply to HELLO after this long: report it, keep trying.
const HELLO_GIVE_UP_MS: u64 = 10_000;
/// Nothing from the server for this long: reconnect (the server's own limit is ~120 s).
const DEAD_MS: u64 = 75_000;
/// A received transmission with no voice for this long has ended (the
/// server's own idle limit is ~3 s; END or EOT normally comes first).
const RX_IDLE_MS: u64 = 1_500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub kind: u8,
    pub flags: u8,
    pub codec: u8,
    pub stream: u32,
    pub seq: u32,
    pub timestamp: u32,
    pub callsign: String,
    pub payload: Vec<u8>,
}

/// The callsign field: trimmed, upper case, cut or space-padded to 10 bytes.
pub fn callsign_field(call: &str) -> [u8; 10] {
    let mut out = [b' '; 10];
    for (o, b) in out.iter_mut().zip(call.trim().to_ascii_uppercase().bytes()) {
        *o = b;
    }
    out
}

pub fn encode(p: &Packet) -> Vec<u8> {
    let payload = &p.payload[..p.payload.len().min(MAX_PAYLOAD)];
    let mut v = Vec::with_capacity(HEADER_LEN + payload.len());
    v.extend_from_slice(b"VAFM");
    v.push(VERSION);
    v.push(p.kind);
    v.push(p.flags);
    v.push(p.codec);
    v.extend_from_slice(&p.stream.to_be_bytes());
    v.extend_from_slice(&p.seq.to_be_bytes());
    v.extend_from_slice(&p.timestamp.to_be_bytes());
    v.extend_from_slice(&callsign_field(&p.callsign));
    v.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

/// Strict parse, as the specification asks: wrong magic or version, a
/// short packet, a length that does not match or voice that is not Opus
/// is dropped.
pub fn parse(d: &[u8]) -> Option<Packet> {
    if d.len() < HEADER_LEN || &d[..4] != b"VAFM" || d[4] != VERSION {
        return None;
    }
    let len = u16::from_be_bytes([d[30], d[31]]) as usize;
    if len > MAX_PAYLOAD || d.len() != HEADER_LEN + len {
        return None;
    }
    let u32_at = |i: usize| u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
    let p = Packet {
        kind: d[5],
        flags: d[6],
        codec: d[7],
        stream: u32_at(8),
        seq: u32_at(12),
        timestamp: u32_at(16),
        callsign: String::from_utf8_lossy(&d[20..30]).trim().to_owned(),
        payload: d[HEADER_LEN..].to_vec(),
    };
    if p.kind == T_VOICE && p.codec != CODEC_OPUS {
        return None;
    }
    Some(p)
}

/// TCP framing: a big-endian u16 length, then the packet.
pub fn frame_tcp(packet: &[u8]) -> Vec<u8> {
    let mut v = (packet.len() as u16).to_be_bytes().to_vec();
    v.extend_from_slice(packet);
    v
}

/// Reassembles TCP-framed packets from a byte stream.
#[derive(Default)]
pub struct TcpDeframer {
    buf: Vec<u8>,
}

impl TcpDeframer {
    /// Add received bytes; returns the complete packets. `Err` on a frame
    /// length the specification does not allow (the stream is then unusable).
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            if self.buf.len() < 2 {
                break;
            }
            let n = u16::from_be_bytes([self.buf[0], self.buf[1]]) as usize;
            if n == 0 || n > HEADER_LEN + MAX_PAYLOAD {
                return Err(format!("bad VAFM frame length {n}"));
            }
            if self.buf.len() < 2 + n {
                break;
            }
            out.push(self.buf[2..2 + n].to_vec());
            self.buf.drain(..2 + n);
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VafmState {
    Idle,
    WaitWelcome,
    Authenticating,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VafmEvent {
    /// A packet to send (unframed; the transport adds TCP framing).
    Send(Vec<u8>),
    Status(LinkStatus),
    /// A problem to show on the tile (wrong passphrase and the like).
    Failed(String),
    /// Reopen the transport (after the server went quiet or closed).
    Reopen,
    /// A transmission from `call` started.
    RxStart { call: String },
    /// One received Opus packet.
    Voice(Vec<u8>),
    RxEnd,
}

pub struct VafmClient {
    callsign: String,
    passphrase: String,
    /// What the tile shows, e.g. `VAFM-DEV`.
    display: String,
    state: VafmState,
    since: u64,
    last_hello: u64,
    last_heard: u64,
    last_keepalive: u64,
    reported_silence: bool,
    rx: Option<(u32, u64)>,
    tx: Option<(u32, u32)>,
    clock0: u64,
    rng: u64,
}

impl VafmClient {
    pub fn new(callsign: &str, passphrase: &str, display: &str, seed: u64) -> VafmClient {
        VafmClient {
            callsign: callsign.trim().to_ascii_uppercase(),
            passphrase: passphrase.to_owned(),
            display: display.to_owned(),
            state: VafmState::Idle,
            since: 0,
            last_hello: 0,
            last_heard: 0,
            last_keepalive: 0,
            reported_silence: false,
            rx: None,
            tx: None,
            clock0: 0,
            rng: seed | 1,
        }
    }

    pub fn state(&self) -> VafmState {
        self.state
    }

    fn packet(&self, now: u64, kind: u8) -> Packet {
        Packet {
            kind,
            flags: 0,
            codec: CODEC_NONE,
            stream: 0,
            seq: 0,
            timestamp: now.saturating_sub(self.clock0) as u32,
            callsign: self.callsign.clone(),
            payload: Vec::new(),
        }
    }

    fn send(&self, p: Packet) -> VafmEvent {
        VafmEvent::Send(encode(&p))
    }

    fn next_random(&mut self) -> u32 {
        // xorshift64*: only stream IDs, which need to differ, not be secret.
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }

    pub fn start(&mut self, now: u64) -> Vec<VafmEvent> {
        self.state = VafmState::WaitWelcome;
        self.since = now;
        self.clock0 = if self.clock0 == 0 { now } else { self.clock0 };
        self.last_hello = now;
        self.last_heard = now;
        self.reported_silence = false;
        vec![VafmEvent::Status(LinkStatus::Linking(self.display.clone())), self.send(self.packet(now, T_HELLO))]
    }

    pub fn stop(&mut self, now: u64) -> Vec<VafmEvent> {
        let mut ev = Vec::new();
        if self.state != VafmState::Idle {
            let mut p = self.packet(now, T_DISCONNECT);
            p.payload = b"client_shutdown".to_vec();
            ev.push(self.send(p));
        }
        ev.extend(self.end_rx());
        self.state = VafmState::Idle;
        self.tx = None;
        ev.push(VafmEvent::Status(LinkStatus::NotLinked));
        ev
    }

    fn end_rx(&mut self) -> Vec<VafmEvent> {
        match self.rx.take() {
            Some(_) => vec![VafmEvent::RxEnd],
            None => Vec::new(),
        }
    }

    fn ready(&mut self, now: u64) -> Vec<VafmEvent> {
        self.state = VafmState::Ready;
        self.last_keepalive = now;
        vec![VafmEvent::Status(LinkStatus::Linked(self.display.clone()))]
    }

    pub fn tick(&mut self, now: u64) -> Vec<VafmEvent> {
        let mut ev = Vec::new();
        match self.state {
            VafmState::Idle => return ev,
            VafmState::WaitWelcome => {
                if now.saturating_sub(self.last_hello) >= HELLO_RETRY_MS {
                    self.last_hello = now;
                    ev.push(self.send(self.packet(now, T_HELLO)));
                }
                if !self.reported_silence && now.saturating_sub(self.since) >= HELLO_GIVE_UP_MS {
                    self.reported_silence = true;
                    ev.push(VafmEvent::Failed("The VAFM server does not answer. Check the host, port and transport (UDP or TCP).".into()));
                }
            }
            VafmState::Authenticating | VafmState::Ready => {
                if now.saturating_sub(self.last_heard) >= DEAD_MS {
                    ev.extend(self.end_rx());
                    ev.push(VafmEvent::Status(LinkStatus::Reconnecting));
                    ev.push(VafmEvent::Reopen);
                    ev.extend(self.start(now));
                    return ev;
                }
                if now.saturating_sub(self.last_keepalive) >= KEEPALIVE_MS {
                    self.last_keepalive = now;
                    ev.push(self.send(self.packet(now, T_KEEPALIVE)));
                }
            }
        }
        if let Some((_, last)) = self.rx {
            if now.saturating_sub(last) >= RX_IDLE_MS {
                ev.extend(self.end_rx());
            }
        }
        ev
    }

    pub fn on_packet(&mut self, now: u64, d: &[u8]) -> Vec<VafmEvent> {
        if self.state == VafmState::Idle {
            return Vec::new();
        }
        let Some(p) = parse(d) else { return Vec::new() };
        self.last_heard = now;
        let mut ev = Vec::new();
        match p.kind {
            T_WELCOME => match self.state {
                VafmState::WaitWelcome if !self.passphrase.is_empty() => {
                    self.state = VafmState::Authenticating;
                    let mut a = self.packet(now, T_AUTH);
                    a.payload = self.passphrase.as_bytes().to_vec();
                    ev.push(self.send(a));
                }
                VafmState::WaitWelcome | VafmState::Authenticating => ev.extend(self.ready(now)),
                _ => {}
            },
            T_ERROR => {
                let reason = String::from_utf8_lossy(&p.payload).trim().to_owned();
                let text = match reason.as_str() {
                    "auth_failed" => "The VAFM server refused the passphrase (Setup › Analogue › VAFM servers).".to_owned(),
                    "auth_required" => "This VAFM server needs a passphrase. Add it in Setup › Analogue › VAFM servers.".to_owned(),
                    "" => "The VAFM server reported an error.".to_owned(),
                    r => format!("The VAFM server reported: {r}"),
                };
                if matches!(reason.as_str(), "auth_failed" | "auth_required") {
                    // Do not keep retrying a passphrase the server refuses.
                    ev.extend(self.end_rx());
                    self.state = VafmState::Idle;
                    self.tx = None;
                    ev.push(VafmEvent::Failed(text));
                    ev.push(VafmEvent::Status(LinkStatus::NotLinked));
                } else {
                    ev.push(VafmEvent::Failed(text));
                }
            }
            T_DISCONNECT => {
                ev.extend(self.end_rx());
                self.state = VafmState::Idle;
                self.tx = None;
                let reason = String::from_utf8_lossy(&p.payload).trim().to_owned();
                ev.push(VafmEvent::Failed(if reason.is_empty() {
                    "The VAFM server closed the session.".into()
                } else {
                    format!("The VAFM server closed the session ({reason}).")
                }));
                ev.push(VafmEvent::Status(LinkStatus::NotLinked));
            }
            T_KEEPALIVE | T_NAT_HINT | T_HELLO | T_AUTH => {}
            T_VOICE if self.state == VafmState::Ready => {
                match self.rx {
                    Some((s, _)) if s == p.stream => {}
                    _ => {
                        ev.extend(self.end_rx());
                        ev.push(VafmEvent::RxStart { call: p.callsign.clone() });
                    }
                }
                self.rx = Some((p.stream, now));
                if !p.payload.is_empty() {
                    ev.push(VafmEvent::Voice(p.payload));
                }
                if p.flags & FLAG_EOT != 0 {
                    ev.extend(self.end_rx());
                }
            }
            T_END if self.rx.is_some_and(|(s, _)| s == p.stream || p.stream == 0) => {
                ev.extend(self.end_rx());
            }
            _ => {}
        }
        ev
    }

    // -------------------------------------------------------------- transmit

    pub fn can_transmit(&self) -> bool {
        self.state == VafmState::Ready
    }

    /// Start a transmission: a new stream ID, sequence from 0.
    pub fn tx_begin(&mut self) -> Result<(), String> {
        if self.state != VafmState::Ready {
            return Err("Not connected to the VAFM server.".into());
        }
        let stream = self.next_random().max(1);
        self.tx = Some((stream, 0));
        Ok(())
    }

    /// One Opus packet (20 ms).
    pub fn tx_voice(&mut self, now: u64, opus: &[u8]) -> Vec<VafmEvent> {
        let Some((stream, seq)) = self.tx else { return Vec::new() };
        self.tx = Some((stream, seq.wrapping_add(1)));
        let mut p = self.packet(now, T_VOICE);
        p.codec = CODEC_OPUS;
        p.stream = stream;
        p.seq = seq;
        p.payload = opus.to_vec();
        vec![self.send(p)]
    }

    pub fn tx_end(&mut self, now: u64) -> Vec<VafmEvent> {
        let Some((stream, seq)) = self.tx.take() else { return Vec::new() };
        let mut p = self.packet(now, T_END);
        p.stream = stream;
        p.seq = seq.saturating_sub(1);
        vec![self.send(p)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(kind: u8, call: &str, payload: &[u8]) -> Vec<u8> {
        encode(&Packet { kind, flags: 0, codec: CODEC_NONE, stream: 0, seq: 0, timestamp: 0, callsign: call.into(), payload: payload.to_vec() })
    }

    fn voice(stream: u32, seq: u32, call: &str, eot: bool) -> Vec<u8> {
        encode(&Packet { kind: T_VOICE, flags: if eot { FLAG_EOT } else { 0 }, codec: CODEC_OPUS, stream, seq, timestamp: seq * 20, callsign: call.into(), payload: vec![0xAB; 40] })
    }

    fn sent_kinds(ev: &[VafmEvent]) -> Vec<u8> {
        ev.iter().filter_map(|e| if let VafmEvent::Send(b) = e { parse(b).map(|p| p.kind) } else { None }).collect()
    }

    #[test]
    fn hello_matches_the_specification_layout() {
        let mut c = VafmClient::new("kc1awv", "", "VAFM-DEV", 1);
        let ev = c.start(0);
        let VafmEvent::Send(b) = &ev[1] else { panic!() };
        let mut want = b"VAFM".to_vec();
        want.extend_from_slice(&[0x01, 0x01, 0x00, 0x00]);
        want.extend_from_slice(&[0; 12]);
        want.extend_from_slice(b"KC1AWV    ");
        want.extend_from_slice(&[0, 0]);
        assert_eq!(b, &want);
    }

    #[test]
    fn callsign_is_trimmed_upper_cased_and_cut() {
        assert_eq!(&callsign_field(" n0call "), b"N0CALL    ");
        assert_eq!(&callsign_field("LONGCALL123"), b"LONGCALL12");
    }

    #[test]
    fn strict_parsing() {
        let good = server(T_WELCOME, "VEX", b"");
        assert!(parse(&good).is_some());
        let mut bad = good.clone();
        bad[4] = 2;
        assert!(parse(&bad).is_none(), "other versions are rejected");
        let mut bad = good.clone();
        bad.push(0);
        assert!(parse(&bad).is_none(), "length must match");
        let mut v = voice(1, 0, "X", false);
        v[7] = CODEC_NONE;
        assert!(parse(&v).is_none(), "voice must be Opus");
    }

    #[test]
    fn tcp_deframer_handles_split_and_joined_frames() {
        let a = frame_tcp(&server(T_WELCOME, "A", b""));
        let b = frame_tcp(&server(T_KEEPALIVE, "A", b""));
        let mut all = a.clone();
        all.extend_from_slice(&b);
        let mut d = TcpDeframer::default();
        assert!(d.push(&all[..5]).unwrap().is_empty());
        let got = d.push(&all[5..]).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(parse(&got[1]).unwrap().kind, T_KEEPALIVE);
        assert!(TcpDeframer::default().push(&[0, 0]).is_err());
    }

    #[test]
    fn open_server_links_after_welcome() {
        let mut c = VafmClient::new("N0CALL", "", "VAFM-DEV", 1);
        c.start(0);
        let ev = c.on_packet(10, &server(T_WELCOME, "VEX", b""));
        assert_eq!(ev, vec![VafmEvent::Status(LinkStatus::Linked("VAFM-DEV".into()))]);
        assert_eq!(sent_kinds(&c.tick(KEEPALIVE_MS + 10)), vec![T_KEEPALIVE]);
    }

    #[test]
    fn passphrase_is_sent_after_the_first_welcome() {
        let mut c = VafmClient::new("N0CALL", "s3cret", "VAFM-DEV", 1);
        c.start(0);
        let ev = c.on_packet(10, &server(T_WELCOME, "VEX", b""));
        let VafmEvent::Send(b) = &ev[0] else { panic!() };
        let p = parse(b).unwrap();
        assert_eq!((p.kind, p.payload.as_slice()), (T_AUTH, &b"s3cret"[..]));
        assert_eq!(c.on_packet(20, &server(T_WELCOME, "VEX", b"")), vec![VafmEvent::Status(LinkStatus::Linked("VAFM-DEV".into()))]);
    }

    #[test]
    fn refused_passphrase_stops() {
        let mut c = VafmClient::new("N0CALL", "wrong", "VAFM-DEV", 1);
        c.start(0);
        c.on_packet(10, &server(T_WELCOME, "VEX", b""));
        let ev = c.on_packet(20, &server(T_ERROR, "VEX", b"auth_failed"));
        assert!(ev.iter().any(|e| matches!(e, VafmEvent::Failed(t) if t.contains("refused the passphrase"))));
        assert_eq!(c.state(), VafmState::Idle);
        assert!(c.tick(100_000).is_empty(), "no retry loop");
    }

    #[test]
    fn receives_a_transmission() {
        let mut c = VafmClient::new("N0CALL", "", "VAFM-DEV", 1);
        c.start(0);
        c.on_packet(10, &server(T_WELCOME, "VEX", b""));
        let ev = c.on_packet(100, &voice(77, 0, "VK2XYZ", false));
        assert_eq!(ev[0], VafmEvent::RxStart { call: "VK2XYZ".into() });
        assert_eq!(ev[1], VafmEvent::Voice(vec![0xAB; 40]));
        assert_eq!(c.on_packet(120, &voice(77, 1, "VK2XYZ", false)).len(), 1);
        assert_eq!(c.on_packet(140, &voice(77, 2, "VK2XYZ", true)).last(), Some(&VafmEvent::RxEnd));
        // END without EOT, and the idle fallback.
        c.on_packet(200, &voice(78, 0, "VK2ABC", false));
        let mut end = Packet { kind: T_END, flags: 0, codec: CODEC_NONE, stream: 78, seq: 0, timestamp: 0, callsign: "VK2ABC".into(), payload: vec![] };
        assert_eq!(c.on_packet(220, &encode(&end)), vec![VafmEvent::RxEnd]);
        c.on_packet(300, &voice(79, 0, "VK2ABC", false));
        assert_eq!(c.tick(300 + RX_IDLE_MS), vec![VafmEvent::RxEnd]);
        end.stream = 1;
        assert!(c.on_packet(5_000, &encode(&end)).is_empty());
    }

    #[test]
    fn transmits_a_stream_and_ends_it() {
        let mut c = VafmClient::new("N0CALL", "", "VAFM-DEV", 42);
        assert!(c.tx_begin().is_err(), "not before WELCOME");
        c.start(0);
        c.on_packet(10, &server(T_WELCOME, "VEX", b""));
        c.tx_begin().unwrap();
        let a = c.tx_voice(100, &[1, 2, 3]);
        let b = c.tx_voice(120, &[4, 5, 6]);
        let e = c.tx_end(140);
        let (VafmEvent::Send(a), VafmEvent::Send(b), VafmEvent::Send(e)) = (&a[0], &b[0], &e[0]) else { panic!() };
        let (a, b, e) = (parse(a).unwrap(), parse(b).unwrap(), parse(e).unwrap());
        assert_eq!((a.kind, a.codec, a.seq, a.payload.as_slice()), (T_VOICE, CODEC_OPUS, 0, &[1u8, 2, 3][..]));
        assert_eq!((b.seq, b.stream), (1, a.stream));
        assert_eq!((e.kind, e.stream, e.seq), (T_END, a.stream, 1));
        assert_ne!(a.stream, 0);
    }

    #[test]
    fn silent_server_reconnects() {
        let mut c = VafmClient::new("N0CALL", "", "VAFM-DEV", 1);
        c.start(0);
        c.on_packet(10, &server(T_WELCOME, "VEX", b""));
        let ev = c.tick(10 + DEAD_MS);
        assert!(ev.contains(&VafmEvent::Reopen));
        assert_eq!(sent_kinds(&ev), vec![T_HELLO]);
    }
}
