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

//! IAX2 client (Inter-Asterisk eXchange version 2, RFC 5456) for
//! AllStarLink, written from the RFC and AllStarLink's published
//! documentation only.
//!
//! [`IaxCall`] is sans-IO like the reflector clients: feed it datagrams and
//! clock ticks; it returns datagrams to send and call events. One call
//! carries one AllStarLink connection: RedDV calls a node, the node
//! answers, and voice flows both ways as G.711 μ-law, 160 samples (20 ms)
//! per frame.
//!
//! Wire layout (RFC 5456):
//! - **Full frame** (12-byte header): `F|source call` (15 bits), `R|destination
//!   call` (R marks a retransmission), timestamp (u32 ms since the call
//!   started), outbound and inbound sequence numbers, frame type, `C|subclass`.
//!   Every full frame except ACK is acknowledged; it is retransmitted until
//!   the peer's inbound sequence passes it.
//! - **Mini frame** (4 bytes): source call (F = 0), low 16 bits of the
//!   timestamp, then voice in the negotiated format.
//! - **Information elements** in IAX control frames: type, length, data.
//!
//! Call set-up: NEW → (CALLTOKEN → NEW with the token) → (AUTHREQ → AUTHREP)
//! → ACCEPT → ANSWER. Call tokens are the IAX2 anti-spoofing extension
//! AllStarLink documents ("IAX2 now requires IAX2 Call Tokens"): the server
//! answers a NEW carrying an empty CALLTOKEN element with a token, and the
//! client sends the NEW again with it.
//!
//! Keying: RFC 5456 control frames *Key Radio* (`0x0C`) and *Unkey Radio*
//! (`0x0D`) bracket each transmission. Received ones mark when the node
//! transmits to us. AllStarLink's text messages (`!NEWKEY!` handshakes,
//! `K`/`L`/`T` status lines, documented on its developer pages) arrive as
//! text frames.

use crate::reflector::LinkStatus;

pub const DEFAULT_PORT: u16 = 4569;
/// μ-law samples per voice frame (20 ms at 8 kHz).
pub const FRAME_SAMPLES: usize = 160;

// Frame types (RFC 5456 §8.2).
const FT_DTMF_END: u8 = 0x01;
const FT_VOICE: u8 = 0x02;
const FT_CONTROL: u8 = 0x04;
const FT_IAX: u8 = 0x06;
const FT_TEXT: u8 = 0x07;

// Control frame subclasses (§8.3).
const CTL_HANGUP: u8 = 0x01;
const CTL_RINGING: u8 = 0x03;
const CTL_ANSWER: u8 = 0x04;
const CTL_BUSY: u8 = 0x05;
const CTL_CONGESTION: u8 = 0x08;
const CTL_KEY: u8 = 0x0C;
const CTL_UNKEY: u8 = 0x0D;

// IAX frame subclasses (§8.4).
const IAX_NEW: u8 = 0x01;
const IAX_PING: u8 = 0x02;
const IAX_PONG: u8 = 0x03;
const IAX_ACK: u8 = 0x04;
const IAX_HANGUP: u8 = 0x05;
const IAX_REJECT: u8 = 0x06;
const IAX_ACCEPT: u8 = 0x07;
const IAX_AUTHREQ: u8 = 0x08;
const IAX_AUTHREP: u8 = 0x09;
const IAX_INVAL: u8 = 0x0A;
const IAX_LAGRQ: u8 = 0x0B;
const IAX_LAGRP: u8 = 0x0C;
const IAX_VNAK: u8 = 0x12;
const IAX_UNSUPPORT: u8 = 0x21;
/// The call-token extension's subclass.
const IAX_CALLTOKEN: u8 = 0x28;

// Information elements (§8.6).
const IE_CALLED_NUMBER: u8 = 0x01;
const IE_CALLING_NUMBER: u8 = 0x02;
const IE_CALLING_NAME: u8 = 0x04;
const IE_CALLED_CONTEXT: u8 = 0x05;
const IE_USERNAME: u8 = 0x06;
const IE_CAPABILITY: u8 = 0x08;
const IE_FORMAT: u8 = 0x09;
const IE_VERSION: u8 = 0x0B;
const IE_AUTHMETHODS: u8 = 0x0E;
const IE_CHALLENGE: u8 = 0x0F;
const IE_MD5_RESULT: u8 = 0x10;
const IE_CAUSE: u8 = 0x16;
const IE_CALLTOKEN: u8 = 0x36;

/// Media format bit for G.711 μ-law (§8.7).
pub const FORMAT_ULAW: u32 = 0x0000_0004;
/// AUTHMETHODS bit for MD5 challenge/response.
const AUTH_MD5: u16 = 0x0002;

/// Full frames are sent again after this long without being acknowledged.
const RETRANSMIT_MS: u64 = 1_000;
/// Give up on a full frame after this many sends.
const MAX_SENDS: u32 = 5;
/// RedDV pings the node this often while the call is up.
const PING_MS: u64 = 20_000;
/// The call is dead when nothing at all arrives for this long.
const DEAD_MS: u64 = 60_000;
/// A received transmission ends when no voice arrives for this long
/// (nodes do not always send Unkey).
const RX_GAP_MS: u64 = 600;

// ------------------------------------------------------------------ G.711

/// G.711 μ-law byte to linear 16-bit PCM.
pub fn ulaw_decode(u: u8) -> i16 {
    let u = !u;
    let sign = u & 0x80;
    let exponent = (u >> 4) & 0x07;
    let mantissa = (u & 0x0F) as i32;
    let magnitude = (((mantissa << 3) + 0x84) << exponent) - 0x84;
    (if sign != 0 { -magnitude } else { magnitude }) as i16
}

/// Linear 16-bit PCM to a G.711 μ-law byte.
pub fn ulaw_encode(sample: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32_635;
    let mut s = sample as i32;
    let sign = if s < 0 {
        s = -s;
        0x80
    } else {
        0
    };
    let s = s.min(CLIP) + BIAS;
    let exponent = (7 - (s.leading_zeros() as i32 - 17)).clamp(0, 7);
    let mantissa = (s >> (exponent + 3)) & 0x0F;
    !(sign | (exponent << 4) as u8 | mantissa as u8)
}

// ------------------------------------------------------------ frame codec

/// A parsed full frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullFrame {
    pub src_call: u16,
    pub dst_call: u16,
    pub retransmitted: bool,
    pub timestamp: u32,
    pub oseq: u8,
    pub iseq: u8,
    pub frame_type: u8,
    pub subclass: u32,
    pub data: Vec<u8>,
}

/// Any datagram RedDV understands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Full(FullFrame),
    /// Voice mini frame: source call, low 16 bits of the timestamp, payload.
    Mini { src_call: u16, timestamp: u16, data: Vec<u8> },
}

/// Subclass byte: literal below `0x80`, else `C` set and the value is a
/// power of two (§8.1.1).
fn encode_subclass(v: u32) -> u8 {
    if v < 0x80 {
        v as u8
    } else {
        0x80 | v.trailing_zeros() as u8
    }
}

fn decode_subclass(b: u8) -> u32 {
    if b & 0x80 != 0 {
        1u32.checked_shl((b & 0x7F) as u32).unwrap_or(0)
    } else {
        b as u32
    }
}

pub fn encode_full(f: &FullFrame) -> Vec<u8> {
    let mut v = Vec::with_capacity(12 + f.data.len());
    v.extend_from_slice(&(0x8000 | (f.src_call & 0x7FFF)).to_be_bytes());
    let r = if f.retransmitted { 0x8000 } else { 0 };
    v.extend_from_slice(&(r | (f.dst_call & 0x7FFF)).to_be_bytes());
    v.extend_from_slice(&f.timestamp.to_be_bytes());
    v.push(f.oseq);
    v.push(f.iseq);
    v.push(f.frame_type);
    v.push(encode_subclass(f.subclass));
    v.extend_from_slice(&f.data);
    v
}

pub fn encode_mini(src_call: u16, timestamp: u16, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + data.len());
    v.extend_from_slice(&(src_call & 0x7FFF).to_be_bytes());
    v.extend_from_slice(&timestamp.to_be_bytes());
    v.extend_from_slice(data);
    v
}

pub fn parse(d: &[u8]) -> Option<Packet> {
    if d.len() < 4 {
        return None;
    }
    let first = u16::from_be_bytes([d[0], d[1]]);
    if first & 0x8000 == 0 {
        // Mini frame; a zero source call marks meta frames, which RedDV ignores.
        if first == 0 {
            return None;
        }
        return Some(Packet::Mini { src_call: first, timestamp: u16::from_be_bytes([d[2], d[3]]), data: d[4..].to_vec() });
    }
    if d.len() < 12 {
        return None;
    }
    let second = u16::from_be_bytes([d[2], d[3]]);
    Some(Packet::Full(FullFrame {
        src_call: first & 0x7FFF,
        dst_call: second & 0x7FFF,
        retransmitted: second & 0x8000 != 0,
        timestamp: u32::from_be_bytes([d[4], d[5], d[6], d[7]]),
        oseq: d[8],
        iseq: d[9],
        frame_type: d[10],
        subclass: decode_subclass(d[11]),
        data: d[12..].to_vec(),
    }))
}

/// Information elements, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ies(pub Vec<(u8, Vec<u8>)>);

impl Ies {
    pub fn parse(d: &[u8]) -> Ies {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 2 <= d.len() {
            let (t, n) = (d[i], d[i + 1] as usize);
            if i + 2 + n > d.len() {
                break;
            }
            out.push((t, d[i + 2..i + 2 + n].to_vec()));
            i += 2 + n;
        }
        Ies(out)
    }

    pub fn get(&self, t: u8) -> Option<&[u8]> {
        self.0.iter().find(|(k, _)| *k == t).map(|(_, v)| v.as_slice())
    }

    pub fn text(&self, t: u8) -> Option<String> {
        self.get(t).map(|v| String::from_utf8_lossy(v).into_owned())
    }

    pub fn u16(&self, t: u8) -> Option<u16> {
        self.get(t).filter(|v| v.len() == 2).map(|v| u16::from_be_bytes([v[0], v[1]]))
    }

    pub fn u32(&self, t: u8) -> Option<u32> {
        self.get(t).filter(|v| v.len() == 4).map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
    }

    fn put(&mut self, t: u8, v: &[u8]) {
        self.0.push((t, v[..v.len().min(255)].to_vec()));
    }

    fn put_text(&mut self, t: u8, s: &str) {
        self.put(t, s.as_bytes());
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (t, v) in &self.0 {
            out.push(*t);
            out.push(v.len() as u8);
            out.extend_from_slice(v);
        }
        out
    }
}

/// MD5 challenge response: the lower-case hex digest of challenge + secret.
pub fn md5_response(challenge: &str, secret: &str) -> String {
    use md5::{Digest, Md5};
    let mut h = Md5::new();
    h.update(challenge.as_bytes());
    h.update(secret.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------ call

/// What RedDV puts in the NEW request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallParams {
    /// IAX user name the node's `iax.conf` expects.
    pub username: String,
    /// Answered to an MD5 challenge; empty: no secret.
    pub secret: String,
    /// The extension called; empty leaves the element out (the node's `s`).
    pub called_number: String,
    pub called_context: String,
    pub calling_number: String,
    pub calling_name: String,
    /// What the tile shows when linked, e.g. `2002`.
    pub display: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Idle,
    /// NEW sent; waiting for ACCEPT, AUTHREQ or a call token.
    Calling,
    /// ACCEPT received; waiting for ANSWER.
    Accepted,
    Up,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IaxEvent {
    Send(Vec<u8>),
    Status(LinkStatus),
    /// Why the call failed or ended, for the tile.
    Failed(String),
    /// The node started transmitting to us.
    RxStart,
    /// 160 samples of received audio.
    Voice(Vec<i16>),
    RxEnd,
    /// A text message from the node (status lines and the like).
    Text(String),
}

struct Pending {
    bytes: Vec<u8>,
    oseq: u8,
    last_sent: u64,
    sends: u32,
}

pub struct IaxCall {
    params: CallParams,
    state: CallState,
    src_call: u16,
    dst_call: u16,
    oseq: u8,
    iseq: u8,
    /// Clock value when the call started (timestamps count from here).
    started: u64,
    last_ts: u32,
    pending: Vec<Pending>,
    call_token: Option<Vec<u8>>,
    last_heard: u64,
    last_ping: u64,
    // receive
    rx_active: bool,
    rx_last: u64,
    // transmit
    tx_keyed: bool,
    /// The next voice timestamp; voice runs on its own 20 ms grid.
    tx_ts: u32,
    tx_full_sent: bool,
}

impl IaxCall {
    /// `src_call` is this end's call number (1–32767); pick it at random.
    pub fn new(params: CallParams, src_call: u16) -> IaxCall {
        IaxCall {
            params,
            state: CallState::Idle,
            src_call: src_call.clamp(1, 0x7FFF),
            dst_call: 0,
            oseq: 0,
            iseq: 0,
            started: 0,
            last_ts: 0,
            pending: Vec::new(),
            call_token: None,
            last_heard: 0,
            last_ping: 0,
            rx_active: false,
            rx_last: 0,
            tx_keyed: false,
            tx_ts: 0,
            tx_full_sent: false,
        }
    }

    pub fn state(&self) -> CallState {
        self.state
    }

    pub fn is_up(&self) -> bool {
        self.state == CallState::Up
    }

    /// Milliseconds since the call started; full frames never repeat or go back.
    fn timestamp(&mut self, now: u64) -> u32 {
        let ts = (now.saturating_sub(self.started) as u32).max(self.last_ts + 1);
        self.last_ts = ts;
        ts
    }

    fn frame(&mut self, now: u64, frame_type: u8, subclass: u32, data: Vec<u8>) -> FullFrame {
        let timestamp = self.timestamp(now);
        FullFrame {
            src_call: self.src_call,
            dst_call: self.dst_call,
            retransmitted: false,
            timestamp,
            oseq: self.oseq,
            iseq: self.iseq,
            frame_type,
            subclass,
            data,
        }
    }

    /// Send a full frame that must be acknowledged.
    fn send_reliable(&mut self, now: u64, f: FullFrame) -> IaxEvent {
        let bytes = encode_full(&f);
        self.pending.push(Pending { bytes: bytes.clone(), oseq: f.oseq, last_sent: now, sends: 1 });
        self.oseq = self.oseq.wrapping_add(1);
        IaxEvent::Send(bytes)
    }

    fn ack(&self, f: &FullFrame) -> IaxEvent {
        let a = FullFrame {
            src_call: self.src_call,
            dst_call: f.src_call,
            retransmitted: false,
            timestamp: f.timestamp,
            oseq: self.oseq,
            iseq: self.iseq,
            frame_type: FT_IAX,
            subclass: IAX_ACK as u32,
            data: Vec::new(),
        };
        IaxEvent::Send(encode_full(&a))
    }

    fn new_request(&mut self, now: u64) -> IaxEvent {
        let p = &self.params;
        let mut ies = Ies::default();
        ies.put(IE_VERSION, &2u16.to_be_bytes());
        if !p.called_number.is_empty() {
            ies.put_text(IE_CALLED_NUMBER, &p.called_number);
        }
        if !p.called_context.is_empty() {
            ies.put_text(IE_CALLED_CONTEXT, &p.called_context);
        }
        if !p.calling_number.is_empty() {
            ies.put_text(IE_CALLING_NUMBER, &p.calling_number);
        }
        if !p.calling_name.is_empty() {
            ies.put_text(IE_CALLING_NAME, &p.calling_name);
        }
        if !p.username.is_empty() {
            ies.put_text(IE_USERNAME, &p.username);
        }
        ies.put(IE_CAPABILITY, &FORMAT_ULAW.to_be_bytes());
        ies.put(IE_FORMAT, &FORMAT_ULAW.to_be_bytes());
        let token = self.call_token.clone().unwrap_or_default();
        ies.put(IE_CALLTOKEN, &token);
        let f = self.frame(now, FT_IAX, IAX_NEW as u32, ies.encode());
        self.send_reliable(now, f)
    }

    /// Start the call.
    pub fn start(&mut self, now: u64) -> Vec<IaxEvent> {
        self.state = CallState::Calling;
        self.started = now;
        self.last_ts = 0;
        self.oseq = 0;
        self.iseq = 0;
        self.dst_call = 0;
        self.pending.clear();
        self.last_heard = now;
        self.last_ping = now;
        vec![IaxEvent::Status(LinkStatus::Linking(self.params.display.clone())), self.new_request(now)]
    }

    /// Hang up (when the operator unlinks).
    pub fn hangup(&mut self, now: u64) -> Vec<IaxEvent> {
        let mut ev = Vec::new();
        if self.state != CallState::Idle {
            let mut ies = Ies::default();
            ies.put_text(IE_CAUSE, "Unlinked");
            let f = self.frame(now, FT_IAX, IAX_HANGUP as u32, ies.encode());
            ev.push(IaxEvent::Send(encode_full(&f)));
        }
        ev.extend(self.end(LinkStatus::NotLinked));
        ev
    }

    fn end(&mut self, status: LinkStatus) -> Vec<IaxEvent> {
        self.state = CallState::Idle;
        self.pending.clear();
        self.tx_keyed = false;
        let mut ev = Vec::new();
        if self.rx_active {
            self.rx_active = false;
            ev.push(IaxEvent::RxEnd);
        }
        ev.push(IaxEvent::Status(status));
        ev
    }

    fn fail(&mut self, why: String) -> Vec<IaxEvent> {
        let mut ev = vec![IaxEvent::Failed(why)];
        ev.extend(self.end(LinkStatus::NotLinked));
        ev
    }

    pub fn tick(&mut self, now: u64) -> Vec<IaxEvent> {
        let mut ev = Vec::new();
        if self.state == CallState::Idle {
            return ev;
        }
        if self.rx_active && now.saturating_sub(self.rx_last) > RX_GAP_MS {
            self.rx_active = false;
            ev.push(IaxEvent::RxEnd);
        }
        let mut give_up = false;
        for p in &mut self.pending {
            if now.saturating_sub(p.last_sent) >= RETRANSMIT_MS {
                if p.sends >= MAX_SENDS {
                    give_up = true;
                    break;
                }
                // Mark the retransmission (the R bit) and send it again.
                p.bytes[2] |= 0x80;
                p.last_sent = now;
                p.sends += 1;
                ev.push(IaxEvent::Send(p.bytes.clone()));
            }
        }
        if give_up {
            let why = match self.state {
                CallState::Calling => "The node did not answer.".to_owned(),
                _ => "The connection to the node was lost.".to_owned(),
            };
            ev.extend(self.fail(why));
            return ev;
        }
        if now.saturating_sub(self.last_heard) > DEAD_MS {
            ev.extend(self.fail("The connection to the node was lost.".into()));
            return ev;
        }
        if self.state == CallState::Up && now.saturating_sub(self.last_ping) >= PING_MS {
            self.last_ping = now;
            let f = self.frame(now, FT_IAX, IAX_PING as u32, Vec::new());
            ev.push(self.send_reliable(now, f));
        }
        ev
    }

    /// Drop pending frames the peer has received (its inbound sequence passed them).
    fn acknowledge_up_to(&mut self, iseq: u8) {
        self.pending.retain(|p| {
            // Sequence numbers wrap; "before iseq" within half the space.
            let behind = iseq.wrapping_sub(p.oseq);
            !(1..=128).contains(&behind)
        });
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<IaxEvent> {
        if self.state == CallState::Idle {
            return Vec::new();
        }
        match parse(d) {
            Some(Packet::Full(f)) => self.on_full(now, f),
            Some(Packet::Mini { src_call, data, .. }) => {
                if self.state == CallState::Idle || src_call != self.dst_call {
                    return Vec::new();
                }
                self.last_heard = now;
                self.on_voice(now, &data)
            }
            None => Vec::new(),
        }
    }

    fn on_voice(&mut self, now: u64, data: &[u8]) -> Vec<IaxEvent> {
        let mut ev = Vec::new();
        if !self.rx_active {
            self.rx_active = true;
            ev.push(IaxEvent::RxStart);
        }
        self.rx_last = now;
        for chunk in data.chunks(FRAME_SAMPLES) {
            let mut pcm: Vec<i16> = chunk.iter().map(|&b| ulaw_decode(b)).collect();
            pcm.resize(FRAME_SAMPLES, 0);
            ev.push(IaxEvent::Voice(pcm));
        }
        ev
    }

    fn on_full(&mut self, now: u64, f: FullFrame) -> Vec<IaxEvent> {
        if f.dst_call != 0 && f.dst_call != self.src_call {
            return Vec::new();
        }
        if self.dst_call == 0 && f.src_call != 0 {
            self.dst_call = f.src_call;
        }
        self.last_heard = now;
        let is_ack = f.frame_type == FT_IAX && f.subclass == IAX_ACK as u32;
        // Track the peer's sequence; a repeat of something already seen is
        // only acknowledged again.
        let duplicate = !is_ack && f.oseq != self.iseq && self.iseq.wrapping_sub(f.oseq) <= 128;
        if !is_ack && f.oseq == self.iseq {
            self.iseq = self.iseq.wrapping_add(1);
        }
        self.acknowledge_up_to(f.iseq);
        let mut ev = Vec::new();
        let silent = is_ack || (f.frame_type == FT_IAX && matches!(f.subclass as u8, IAX_INVAL | IAX_CALLTOKEN));
        if !silent {
            ev.push(self.ack(&f));
        }
        if duplicate {
            return ev;
        }
        match (f.frame_type, f.subclass as u8) {
            (FT_IAX, IAX_ACK) => {}
            (FT_IAX, IAX_CALLTOKEN) if self.state == CallState::Calling => {
                let ies = Ies::parse(&f.data);
                match ies.get(IE_CALLTOKEN) {
                    Some(t) if !t.is_empty() && self.call_token.is_none() => {
                        // The server keeps no state for the first NEW: start again with the token.
                        self.call_token = Some(t.to_vec());
                        self.pending.clear();
                        self.oseq = 0;
                        self.iseq = 0;
                        self.dst_call = 0;
                        ev.clear();
                        ev.push(self.new_request(now));
                    }
                    _ => ev.extend(self.fail("The node refused the call token.".into())),
                }
            }
            (FT_IAX, IAX_AUTHREQ) => {
                let ies = Ies::parse(&f.data);
                let methods = ies.u16(IE_AUTHMETHODS).unwrap_or(0);
                if methods & AUTH_MD5 == 0 {
                    ev.extend(self.fail("The node asks for a sign-in method RedDV does not support.".into()));
                    return ev;
                }
                let challenge = ies.text(IE_CHALLENGE).unwrap_or_default();
                let mut rep = Ies::default();
                rep.put_text(IE_MD5_RESULT, &md5_response(&challenge, &self.params.secret));
                let r = self.frame(now, FT_IAX, IAX_AUTHREP as u32, rep.encode());
                ev.push(self.send_reliable(now, r));
            }
            (FT_IAX, IAX_ACCEPT) if self.state == CallState::Calling => {
                self.state = CallState::Accepted;
                let ies = Ies::parse(&f.data);
                if ies.u32(IE_FORMAT).is_some_and(|fmt| fmt != FORMAT_ULAW) {
                    ev.extend(self.fail("The node chose an audio format other than μ-law.".into()));
                }
            }
            (FT_IAX, IAX_ACCEPT) => {}
            (FT_IAX, IAX_REJECT) | (FT_IAX, IAX_HANGUP) => {
                let ies = Ies::parse(&f.data);
                let cause = ies.text(IE_CAUSE).filter(|c| !c.trim().is_empty());
                let why = match (f.subclass as u8, self.state, cause) {
                    (IAX_REJECT, _, Some(c)) => format!("The node refused the call: {c}"),
                    (IAX_REJECT, _, None) => "The node refused the call.".into(),
                    (_, CallState::Up, Some(c)) => format!("The node hung up: {c}"),
                    (_, CallState::Up, None) => "The node hung up.".into(),
                    (_, _, Some(c)) => format!("The node ended the call: {c}"),
                    (_, _, None) => "The node ended the call (sign-in refused, or no such node).".into(),
                };
                ev.extend(self.fail(why));
            }
            (FT_IAX, IAX_PING) => {
                let p = self.frame(now, FT_IAX, IAX_PONG as u32, Vec::new());
                ev.push(self.send_reliable(now, p));
            }
            (FT_IAX, IAX_LAGRQ) => {
                // LAGRP echoes the request's timestamp.
                let mut p = self.frame(now, FT_IAX, IAX_LAGRP as u32, Vec::new());
                p.timestamp = f.timestamp;
                ev.push(self.send_reliable(now, p));
            }
            (FT_IAX, IAX_PONG | IAX_LAGRP | IAX_VNAK | IAX_UNSUPPORT) => {}
            (FT_IAX, IAX_INVAL) if self.state != CallState::Calling => {
                ev.extend(self.fail("The node no longer knows this call.".into()));
            }
            (FT_CONTROL, CTL_ANSWER) if self.state != CallState::Up => {
                self.state = CallState::Up;
                self.last_ping = now;
                ev.push(IaxEvent::Status(LinkStatus::Linked(self.params.display.clone())));
            }
            (FT_CONTROL, CTL_RINGING) => {}
            (FT_CONTROL, CTL_BUSY | CTL_CONGESTION) => ev.extend(self.fail("The node is busy.".into())),
            (FT_CONTROL, CTL_HANGUP) => ev.extend(self.fail("The node hung up.".into())),
            (FT_CONTROL, CTL_KEY) if !self.rx_active => {
                self.rx_active = true;
                self.rx_last = now;
                ev.push(IaxEvent::RxStart);
            }
            (FT_CONTROL, CTL_UNKEY) if self.rx_active => {
                self.rx_active = false;
                ev.push(IaxEvent::RxEnd);
            }
            (FT_VOICE, _) if f.subclass == FORMAT_ULAW && self.state != CallState::Calling => {
                ev.extend(self.on_voice(now, &f.data));
            }
            (FT_TEXT, _) => {
                let text = String::from_utf8_lossy(&f.data).trim_end_matches('\0').trim().to_owned();
                // A handshake the node expects echoed back (AllStarLink developer docs).
                if text == "!NEWKEY!" || text == "!NEWKEY1!" {
                    let t = self.frame(now, FT_TEXT, 0, format!("{text}\0").into_bytes());
                    ev.push(self.send_reliable(now, t));
                } else if text.starts_with("!IAXKEY!") {
                    let t = self.frame(now, FT_TEXT, 0, b"!IAXKEY! 1 1 0 0\0".to_vec());
                    ev.push(self.send_reliable(now, t));
                } else if !text.is_empty() {
                    ev.push(IaxEvent::Text(text));
                }
            }
            (FT_DTMF_END, _) => {}
            _ => {}
        }
        ev
    }

    // -------------------------------------------------------------- transmit

    /// Key the node's transmitter (Key Radio).
    pub fn key(&mut self, now: u64) -> Vec<IaxEvent> {
        if !self.is_up() || self.tx_keyed {
            return Vec::new();
        }
        self.tx_keyed = true;
        self.tx_full_sent = false;
        // Voice timestamps continue from "now" on a 20 ms grid.
        self.tx_ts = (now.saturating_sub(self.started) as u32).max(self.last_ts + 1) / 20 * 20 + 20;
        let f = self.frame(now, FT_CONTROL, CTL_KEY as u32, Vec::new());
        vec![self.send_reliable(now, f)]
    }

    /// One 160-sample block of microphone audio.
    pub fn voice(&mut self, now: u64, pcm: &[i16]) -> Vec<IaxEvent> {
        if !self.is_up() || !self.tx_keyed {
            return Vec::new();
        }
        let data: Vec<u8> = pcm.iter().take(FRAME_SAMPLES).map(|&s| ulaw_encode(s)).collect();
        let ts = self.tx_ts;
        self.tx_ts = self.tx_ts.wrapping_add(20);
        // A full voice frame starts the stream and whenever the 16-bit mini
        // timestamp wraps, so the peer can rebuild the full timestamp.
        if !self.tx_full_sent || (ts & 0xFFFF) < 20 {
            self.tx_full_sent = true;
            self.last_ts = self.last_ts.max(ts);
            let f = FullFrame {
                src_call: self.src_call,
                dst_call: self.dst_call,
                retransmitted: false,
                timestamp: ts,
                oseq: self.oseq,
                iseq: self.iseq,
                frame_type: FT_VOICE,
                subclass: FORMAT_ULAW,
                data,
            };
            return vec![self.send_reliable(now, f)];
        }
        vec![IaxEvent::Send(encode_mini(self.src_call, ts as u16, &data))]
    }

    /// End a transmission (Unkey Radio).
    pub fn unkey(&mut self, now: u64) -> Vec<IaxEvent> {
        if !self.tx_keyed {
            return Vec::new();
        }
        self.tx_keyed = false;
        if !self.is_up() {
            return Vec::new();
        }
        let f = self.frame(now, FT_CONTROL, CTL_UNKEY as u32, Vec::new());
        vec![self.send_reliable(now, f)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> CallParams {
        CallParams {
            username: "allstar-public".into(),
            secret: "allstar".into(),
            called_number: String::new(),
            called_context: String::new(),
            calling_number: "2002".into(),
            calling_name: "abc123/N0CALL".into(),
            display: "2002".into(),
        }
    }

    fn sent(ev: &[IaxEvent]) -> Vec<FullFrame> {
        ev.iter()
            .filter_map(|e| match e {
                IaxEvent::Send(b) => match parse(b) {
                    Some(Packet::Full(f)) => Some(f),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// A server-side full frame to the client.
    #[allow(clippy::too_many_arguments)]
    fn server(src: u16, dst: u16, ts: u32, oseq: u8, iseq: u8, ft: u8, sub: u32, data: Vec<u8>) -> Vec<u8> {
        encode_full(&FullFrame { src_call: src, dst_call: dst, retransmitted: false, timestamp: ts, oseq, iseq, frame_type: ft, subclass: sub, data })
    }

    #[test]
    fn ulaw_round_trips_and_matches_g711_points() {
        assert_eq!(ulaw_encode(0), 0xFF);
        assert_eq!(ulaw_decode(0xFF), 0);
        assert_eq!(ulaw_decode(0x7F), 0);
        assert_eq!(ulaw_decode(0x00), -32124);
        assert_eq!(ulaw_decode(0x80), 32124);
        for s in [-32768i16, -10000, -1000, -100, -1, 1, 100, 1000, 10000, 32767] {
            let back = ulaw_decode(ulaw_encode(s)) as i32;
            let err = (back - s as i32).abs();
            // μ-law keeps about 1 part in 32 of the magnitude.
            assert!(err <= (s as i32).abs() / 16 + 8, "{s} -> {back}");
        }
    }

    #[test]
    fn frames_round_trip() {
        let f = FullFrame { src_call: 0x1234, dst_call: 0x0055, retransmitted: true, timestamp: 0xDEAD_BEEF, oseq: 3, iseq: 7, frame_type: FT_IAX, subclass: 0x28, data: vec![1, 2] };
        let b = encode_full(&f);
        assert_eq!(&b[..4], &[0x92, 0x34, 0x80, 0x55]);
        assert_eq!(parse(&b), Some(Packet::Full(f)));
        // A voice format above 0x7F travels as a power of two.
        assert_eq!(encode_subclass(0x0100), 0x88);
        assert_eq!(decode_subclass(0x88), 0x0100);
        assert_eq!(parse(&encode_mini(9, 0x1234, &[1, 2, 3])), Some(Packet::Mini { src_call: 9, timestamp: 0x1234, data: vec![1, 2, 3] }));
    }

    #[test]
    fn md5_response_is_lower_hex() {
        // MD5("") reference value, then a challenge + secret.
        assert_eq!(md5_response("", ""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_response("1234", "allstar").len(), 32);
    }

    #[test]
    fn new_carries_the_appauth_fields() {
        let mut c = IaxCall::new(params(), 100);
        let ev = c.start(1_000);
        assert_eq!(ev[0], IaxEvent::Status(LinkStatus::Linking("2002".into())));
        let f = &sent(&ev)[0];
        assert_eq!((f.src_call, f.dst_call, f.oseq, f.iseq, f.frame_type, f.subclass), (100, 0, 0, 0, FT_IAX, IAX_NEW as u32));
        let ies = Ies::parse(&f.data);
        assert_eq!(ies.text(IE_USERNAME).as_deref(), Some("allstar-public"));
        assert_eq!(ies.text(IE_CALLING_NUMBER).as_deref(), Some("2002"));
        assert_eq!(ies.text(IE_CALLING_NAME).as_deref(), Some("abc123/N0CALL"));
        assert_eq!(ies.get(IE_CALLED_NUMBER), None);
        assert_eq!(ies.u32(IE_FORMAT), Some(FORMAT_ULAW));
        assert_eq!(ies.u16(IE_VERSION), Some(2));
        assert_eq!(ies.get(IE_CALLTOKEN), Some(&[][..]));
    }

    /// Token, MD5 challenge, accept, answer, voice both ways, keying, hangup.
    #[test]
    fn full_call() {
        let mut c = IaxCall::new(params(), 100);
        c.start(0);
        // Call token: the client starts over with the token.
        let mut t = Ies::default();
        t.put(IE_CALLTOKEN, b"tok-1");
        let ev = c.on_datagram(10, &server(0, 100, 5, 0, 1, FT_IAX, IAX_CALLTOKEN as u32, t.encode()));
        let f = sent(&ev);
        assert_eq!(f.len(), 1, "no ACK to a call token, just the new NEW");
        assert_eq!((f[0].subclass, f[0].oseq), (IAX_NEW as u32, 0));
        assert_eq!(Ies::parse(&f[0].data).get(IE_CALLTOKEN), Some(&b"tok-1"[..]));
        // MD5 challenge.
        let mut a = Ies::default();
        a.put(IE_AUTHMETHODS, &AUTH_MD5.to_be_bytes());
        a.put_text(IE_CHALLENGE, "987654");
        let ev = c.on_datagram(20, &server(500, 100, 7, 0, 1, FT_IAX, IAX_AUTHREQ as u32, a.encode()));
        let f = sent(&ev);
        assert_eq!(f[0].subclass, IAX_ACK as u32);
        assert_eq!((f[1].subclass, f[1].dst_call, f[1].oseq, f[1].iseq), (IAX_AUTHREP as u32, 500, 1, 1));
        assert_eq!(Ies::parse(&f[1].data).text(IE_MD5_RESULT), Some(md5_response("987654", "allstar")));
        // Accept, then answer: linked.
        let mut acc = Ies::default();
        acc.put(IE_FORMAT, &FORMAT_ULAW.to_be_bytes());
        c.on_datagram(30, &server(500, 100, 9, 1, 2, FT_IAX, IAX_ACCEPT as u32, acc.encode()));
        assert_eq!(c.state(), CallState::Accepted);
        let ev = c.on_datagram(40, &server(500, 100, 11, 2, 2, FT_CONTROL, CTL_ANSWER as u32, vec![]));
        assert!(ev.contains(&IaxEvent::Status(LinkStatus::Linked("2002".into()))));
        assert!(c.is_up());
        // Nothing left to retransmit: the server's iseq 2 covers NEW(0) and AUTHREP(1).
        assert!(sent(&c.tick(5_000)).is_empty());
        // Received voice: a full frame, then a mini frame.
        let ev = c.on_datagram(100, &server(500, 100, 60, 3, 2, FT_VOICE, FORMAT_ULAW, vec![0xFF; 160]));
        assert!(ev.contains(&IaxEvent::RxStart));
        assert!(ev.iter().any(|e| matches!(e, IaxEvent::Voice(v) if v.len() == 160 && v[0] == 0)));
        let ev = c.on_datagram(120, &encode_mini(500, 80, &[0x80; 160]));
        assert!(matches!(&ev[0], IaxEvent::Voice(v) if v[0] == 32124));
        // A mini frame from another call is ignored.
        assert!(c.on_datagram(121, &encode_mini(501, 80, &[0x80; 160])).is_empty());
        assert!(c.tick(800).contains(&IaxEvent::RxEnd));
        // Transmit: key, a full voice frame, a mini frame, unkey.
        let k = sent(&c.key(1_000));
        assert_eq!((k[0].frame_type, k[0].subclass), (FT_CONTROL, CTL_KEY as u32));
        let v1 = sent(&c.voice(1_020, &[0; 160]));
        assert_eq!((v1[0].frame_type, v1[0].subclass, v1[0].data.len()), (FT_VOICE, FORMAT_ULAW, 160));
        let v2 = c.voice(1_040, &[0; 160]);
        let IaxEvent::Send(b) = &v2[0] else { panic!() };
        assert!(matches!(parse(b), Some(Packet::Mini { src_call: 100, data, .. }) if data.len() == 160));
        let u = sent(&c.unkey(1_060));
        assert_eq!(u[0].subclass, CTL_UNKEY as u32);
        // Node text: a handshake is echoed, a status line is reported.
        let ev = c.on_datagram(1_100, &server(500, 100, 70, 4, 2, FT_TEXT, 0, b"!NEWKEY!\0".to_vec()));
        assert!(sent(&ev).iter().any(|f| f.frame_type == FT_TEXT && f.data == b"!NEWKEY!\0"));
        let ev = c.on_datagram(1_120, &server(500, 100, 72, 5, 2, FT_TEXT, 0, b"L T2000\0".to_vec()));
        assert!(ev.contains(&IaxEvent::Text("L T2000".into())));
        // Hangup from the node.
        let ev = c.on_datagram(1_200, &server(500, 100, 80, 6, 2, FT_IAX, IAX_HANGUP as u32, vec![]));
        assert!(ev.contains(&IaxEvent::Status(LinkStatus::NotLinked)));
        assert!(ev.iter().any(|e| matches!(e, IaxEvent::Failed(w) if w.contains("hung up"))));
    }

    #[test]
    fn unanswered_new_is_retried_then_fails() {
        let mut c = IaxCall::new(params(), 7);
        c.start(0);
        let mut sends = 0;
        let mut failed = false;
        for t in (100..10_000).step_by(100) {
            for e in c.tick(t) {
                match e {
                    IaxEvent::Send(b) => {
                        sends += 1;
                        assert!(b[2] & 0x80 != 0, "retransmissions carry the R bit");
                    }
                    IaxEvent::Failed(w) => {
                        failed = true;
                        assert!(w.contains("did not answer"));
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(sends, (MAX_SENDS - 1) as usize);
        assert!(failed);
        assert_eq!(c.state(), CallState::Idle);
    }

    #[test]
    fn reject_reports_the_cause() {
        let mut c = IaxCall::new(params(), 7);
        c.start(0);
        let mut ies = Ies::default();
        ies.put_text(IE_CAUSE, "No authority found");
        let ev = c.on_datagram(5, &server(9, 7, 3, 0, 1, FT_IAX, IAX_REJECT as u32, ies.encode()));
        assert!(ev.iter().any(|e| matches!(e, IaxEvent::Failed(w) if w == "The node refused the call: No authority found")));
    }

    #[test]
    fn answers_ping_and_lag_requests() {
        let mut c = IaxCall::new(params(), 7);
        c.start(0);
        c.on_datagram(1, &server(9, 7, 1, 0, 1, FT_CONTROL, CTL_ANSWER as u32, vec![]));
        let f = sent(&c.on_datagram(2, &server(9, 7, 2, 1, 1, FT_IAX, IAX_PING as u32, vec![])));
        assert_eq!(f.iter().map(|f| f.subclass).collect::<Vec<_>>(), vec![IAX_ACK as u32, IAX_PONG as u32]);
        let f = sent(&c.on_datagram(3, &server(9, 7, 1234, 2, 1, FT_IAX, IAX_LAGRQ as u32, vec![])));
        assert_eq!((f[1].subclass, f[1].timestamp), (IAX_LAGRP as u32, 1234));
        // A repeated frame is acknowledged but not acted on twice.
        let f = sent(&c.on_datagram(4, &server(9, 7, 1234, 2, 1, FT_IAX, IAX_LAGRQ as u32, vec![])));
        assert_eq!(f.iter().map(|f| f.subclass).collect::<Vec<_>>(), vec![IAX_ACK as u32]);
    }
}
