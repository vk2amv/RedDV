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

//! Analogue links as [`ReflectorPort`]s: AllStarLink
//! nodes over IAX2 ([`crate::asl`], [`crate::iax2`]) and VAFM servers
//! ([`crate::vafm`]). Audio crosses this boundary as 8 kHz PCM in 20 ms
//! blocks ([`RefVoice::Pcm`], [`ReflectorPort::tx_pcm`]): AllStarLink
//! carries μ-law, VAFM carries Opus, and no vocoder is involved.

use crate::iax2::{IaxCall, IaxEvent};
use crate::net::Udp;
use crate::reflector::LinkStatus;
use crate::transport::{LinkUpdate, RefVoice, ReflectorPort};
use crate::vafm::{TcpDeframer, VafmClient, VafmEvent};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

fn status_update(s: LinkStatus, failure: &mut Option<String>) -> LinkUpdate {
    match s {
        LinkStatus::Linked(n) => {
            *failure = None;
            LinkUpdate::Linked(n)
        }
        LinkStatus::Linking(n) => LinkUpdate::Linking(n),
        LinkStatus::Reconnecting => LinkUpdate::Reconnecting,
        other => LinkUpdate::Failed(failure.take().unwrap_or_else(|| other.text())),
    }
}

// ------------------------------------------------------------ AllStarLink

/// How the AllStarLink call signs in.
pub enum AslAccess {
    /// AppAuth: fetch a one-time token with the portal password first.
    App { url: String, password: String, client_id: String },
    Direct { user: String, secret: String },
}

enum AslPhase {
    /// Waiting for the AppAuth token (fetched on a background thread).
    Token(Receiver<Result<String, String>>),
    Call { udp: Udp, call: Box<IaxCall> },
    Done,
}

pub struct AslLink {
    callsign: String,
    node: u32,
    host: String,
    port: u16,
    /// Shown with received calls, e.g. `WB6NIL AllStarLink Parrot`.
    info: String,
    access: AslAccess,
    phase: Option<AslPhase>,
    voice: Vec<RefVoice>,
    failure: Option<String>,
    announced: bool,
    now: u64,
    up_once: bool,
}

impl AslLink {
    pub fn new(callsign: &str, node: u32, host: &str, port: u16, info: &str, access: AslAccess) -> AslLink {
        AslLink {
            callsign: callsign.trim().to_ascii_uppercase(),
            node,
            host: host.to_owned(),
            port,
            info: info.to_owned(),
            access,
            phase: None,
            voice: Vec::new(),
            failure: None,
            announced: false,
            now: 0,
            up_once: false,
        }
    }

    fn start_call(&mut self, access: crate::asl::Access, now: u64) -> Result<AslPhase, String> {
        let params = crate::asl::call_params(self.node, &self.callsign, &access);
        let udp = Udp::open(&self.host, self.port)?;
        let b = crate::security::random_bytes(2);
        let mut call = IaxCall::new(params, (u16::from_le_bytes([b[0], b[1]]) & 0x7FFF).max(1));
        let ev = call.start(now);
        let mut phase = AslPhase::Call { udp, call: Box::new(call) };
        self.apply(&mut phase, ev);
        Ok(phase)
    }

    /// Carry out call events; returns the latest link update.
    fn apply(&mut self, phase: &mut AslPhase, events: Vec<IaxEvent>) -> Option<LinkUpdate> {
        let mut update = None;
        let mut ended = false;
        let mut out = Vec::new();
        for e in events {
            match e {
                IaxEvent::Send(p) => out.push(p),
                IaxEvent::Failed(why) => self.failure = Some(why),
                IaxEvent::Status(LinkStatus::Linking(_)) if self.announced => {}
                IaxEvent::Status(s) => {
                    if s.is_linked() {
                        self.up_once = true;
                    }
                    ended = s == LinkStatus::NotLinked;
                    update = Some(status_update(s, &mut self.failure));
                }
                IaxEvent::RxStart => self.voice.push(RefVoice::Header {
                    call: self.node.to_string(),
                    dest: self.node.to_string(),
                    info: self.info.clone(),
                }),
                IaxEvent::Voice(pcm) => self.voice.push(RefVoice::Pcm(pcm)),
                IaxEvent::RxEnd => self.voice.push(RefVoice::End),
                // Node status lines (`L`, `K`, `T`) are for node software; a
                // text message (`M <to> <from> <text>`) is shown with the call.
                IaxEvent::Text(t) => {
                    if let Some(body) = t.strip_prefix("M ").and_then(|r| r.splitn(3, ' ').nth(2)) {
                        self.voice.push(RefVoice::Text(body.trim().to_owned()));
                    }
                }
            }
        }
        if let AslPhase::Call { udp, .. } = &*phase {
            for p in &out {
                udp.send(p);
            }
        }
        if ended {
            *phase = AslPhase::Done;
        }
        update
    }
}

impl ReflectorPort for AslLink {
    fn poll(&mut self, now: u64) -> Option<LinkUpdate> {
        self.now = now;
        let mut phase = match self.phase.take() {
            Some(p) => p,
            None => {
                // First poll: start the sign-in.
                let p = match &self.access {
                    AslAccess::App { url, password, client_id } => {
                        let (tx, rx) = std::sync::mpsc::channel();
                        let (url, call, pw, id) = (url.clone(), self.callsign.clone(), password.clone(), client_id.clone());
                        let spawned = std::thread::Builder::new()
                            .name("reddv-asl-token".into())
                            .spawn(move || {
                                let _ = tx.send(crate::asl::request_token(&url, &call, &pw, &id));
                            });
                        if let Err(e) = spawned {
                            self.phase = Some(AslPhase::Done);
                            return Some(LinkUpdate::Failed(e.to_string()));
                        }
                        AslPhase::Token(rx)
                    }
                    AslAccess::Direct { user, secret } => {
                        let access = crate::asl::Access::Direct { user: user.clone(), secret: secret.clone() };
                        match self.start_call(access, now) {
                            Ok(p) => p,
                            Err(e) => {
                                self.phase = Some(AslPhase::Done);
                                return Some(LinkUpdate::Failed(e));
                            }
                        }
                    }
                };
                self.announced = true;
                self.phase = Some(p);
                return Some(LinkUpdate::Linking(self.node.to_string()));
            }
        };
        let mut call_events = None;
        let update = match &mut phase {
            AslPhase::Token(rx) => match rx.try_recv() {
                Ok(Ok(token)) => match self.start_call(crate::asl::Access::App { token }, now) {
                    Ok(p) => {
                        phase = p;
                        None
                    }
                    Err(e) => {
                        phase = AslPhase::Done;
                        Some(LinkUpdate::Failed(e))
                    }
                },
                Ok(Err(e)) => {
                    phase = AslPhase::Done;
                    Some(LinkUpdate::Failed(e))
                }
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    phase = AslPhase::Done;
                    Some(LinkUpdate::Failed("The AllStarLink sign-in stopped unexpectedly.".into()))
                }
            },
            AslPhase::Call { udp, call } => {
                let mut ev = Vec::new();
                for d in udp.recv_all() {
                    ev.extend(call.on_datagram(now, &d));
                }
                ev.extend(call.tick(now));
                if let Some(e) = udp.error() {
                    if !call.is_up() {
                        self.failure = Some(format!("Node {} could not be reached: {e}", self.node));
                    }
                }
                call_events = Some(ev);
                None
            }
            AslPhase::Done => None,
        };
        let update = match call_events {
            Some(ev) => self.apply(&mut phase, ev),
            None => update,
        };
        self.phase = Some(phase);
        update
    }

    fn close(&mut self) {
        if let Some(AslPhase::Call { udp, mut call }) = self.phase.take() {
            for e in call.hangup(self.now) {
                if let IaxEvent::Send(p) = e {
                    udp.send(&p);
                }
            }
        }
        self.phase = Some(AslPhase::Done);
    }

    fn take_voice(&mut self) -> Vec<RefVoice> {
        std::mem::take(&mut self.voice)
    }

    fn tx_begin(&mut self, _gateway: &str, _callsign: &str, _text: &str) -> Result<(), String> {
        let now = self.now;
        match self.phase.as_mut() {
            Some(AslPhase::Call { udp, call }) if call.is_up() => {
                for e in call.key(now) {
                    if let IaxEvent::Send(p) = e {
                        udp.send(&p);
                    }
                }
                Ok(())
            }
            _ => Err(format!("Not connected to node {} yet.", self.node)),
        }
    }

    fn tx_pcm(&mut self, pcm: &[i16]) {
        let now = self.now;
        if let Some(AslPhase::Call { udp, call }) = self.phase.as_mut() {
            for e in call.voice(now, pcm) {
                if let IaxEvent::Send(p) = e {
                    udp.send(&p);
                }
            }
        }
    }

    fn tx_end(&mut self) {
        let now = self.now;
        if let Some(AslPhase::Call { udp, call }) = self.phase.as_mut() {
            for e in call.unkey(now) {
                if let IaxEvent::Send(p) = e {
                    udp.send(&p);
                }
            }
        }
    }
}

// ------------------------------------------------------------------ TCP

enum TcpState {
    Connecting(Vec<Vec<u8>>),
    Ready(TcpStream),
    Failed(String),
}

/// A TCP connection opened in the background, read without blocking.
pub struct Tcp {
    state: Arc<Mutex<TcpState>>,
    host: String,
    port: u16,
}

impl Tcp {
    pub fn open(host: &str, port: u16) -> Tcp {
        let state = Arc::new(Mutex::new(TcpState::Connecting(Vec::new())));
        let shared = state.clone();
        let (h, p) = (host.to_owned(), port);
        let _ = std::thread::Builder::new().name("reddv-tcp".into()).spawn(move || {
            let next = match crate::net::resolve(&h, p).and_then(|addr| {
                TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(10)).map_err(|e| e.to_string())
            }) {
                Ok(s) => {
                    let _ = s.set_nodelay(true);
                    let _ = s.set_nonblocking(true);
                    TcpState::Ready(s)
                }
                Err(e) => TcpState::Failed(e),
            };
            let mut st = shared.lock().unwrap();
            if let (TcpState::Connecting(queue), TcpState::Ready(s)) = (&*st, &next) {
                let mut s = s;
                for q in queue {
                    let _ = s.write_all(q);
                }
            }
            *st = next;
        });
        Tcp { state, host: host.to_owned(), port }
    }

    pub fn send(&self, data: &[u8]) {
        match &mut *self.state.lock().unwrap() {
            TcpState::Ready(s) => {
                // Small writes on a fresh socket; a full buffer means the link is
                // stalled, which the protocol's keepalive notices.
                let _ = s.write_all(data);
            }
            TcpState::Connecting(q) if q.len() < 64 => q.push(data.to_vec()),
            _ => {}
        }
    }

    /// Bytes received, or the reason the connection is gone.
    pub fn recv(&self) -> Result<Vec<u8>, String> {
        let mut st = self.state.lock().unwrap();
        let mut out = Vec::new();
        let mut closed = None;
        match &mut *st {
            TcpState::Ready(s) => {
                let mut buf = [0u8; 4096];
                loop {
                    match s.read(&mut buf) {
                        Ok(0) => {
                            closed = Some("The server closed the connection.".to_owned());
                            break;
                        }
                        Ok(n) => out.extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) => {
                            closed = Some(e.to_string());
                            break;
                        }
                    }
                }
            }
            TcpState::Failed(e) => return Err(e.clone()),
            TcpState::Connecting(_) => {}
        }
        if let Some(e) = closed {
            *st = TcpState::Failed(e.clone());
            if out.is_empty() {
                return Err(e);
            }
        }
        Ok(out)
    }

    pub fn reopen(&mut self) {
        *self = Tcp::open(&self.host.clone(), self.port);
    }
}

// ------------------------------------------------------------------ VAFM

enum VafmTransport {
    Udp(Udp),
    Tcp(Tcp, TcpDeframer),
}

impl VafmTransport {
    fn send(&self, packet: &[u8]) {
        match self {
            VafmTransport::Udp(u) => u.send(packet),
            VafmTransport::Tcp(t, _) => t.send(&crate::vafm::frame_tcp(packet)),
        }
    }

    fn reopen(&mut self) {
        match self {
            VafmTransport::Udp(u) => u.reopen(),
            VafmTransport::Tcp(t, d) => {
                t.reopen();
                *d = TcpDeframer::default();
            }
        }
    }
}

pub struct VafmLink {
    client: VafmClient,
    transport: VafmTransport,
    started: bool,
    voice: Vec<RefVoice>,
    failure: Option<String>,
    /// Shown as the destination of received calls.
    name: String,
    enc: Option<opus::Encoder>,
    dec: Option<opus::Decoder>,
    now: u64,
    tcp_failed_at: Option<u64>,
}

impl VafmLink {
    pub fn open(callsign: &str, name: &str, host: &str, port: u16, tcp: bool, passphrase: &str) -> Result<VafmLink, String> {
        let transport = if tcp { VafmTransport::Tcp(Tcp::open(host, port), TcpDeframer::default()) } else { VafmTransport::Udp(Udp::open(host, port)?) };
        let seed = u64::from_le_bytes(crate::security::random_bytes(8).try_into().unwrap_or([7; 8]));
        Ok(VafmLink {
            client: VafmClient::new(callsign, passphrase, name, seed),
            transport,
            started: false,
            voice: Vec::new(),
            failure: None,
            name: name.to_owned(),
            enc: None,
            dec: None,
            now: 0,
            tcp_failed_at: None,
        })
    }

    fn apply(&mut self, events: Vec<VafmEvent>) -> Option<LinkUpdate> {
        let mut update = None;
        for e in events {
            match e {
                VafmEvent::Send(p) => self.transport.send(&p),
                VafmEvent::Reopen => self.transport.reopen(),
                VafmEvent::Failed(why) => {
                    // Shown on the tile at once, even while the client keeps trying.
                    self.failure = Some(why.clone());
                    if self.client.state() == crate::vafm::VafmState::WaitWelcome {
                        update = Some(LinkUpdate::Failed(why));
                    }
                }
                VafmEvent::Status(s) => update = Some(status_update(s, &mut self.failure)),
                VafmEvent::RxStart { call } => {
                    // A fresh decoder per transmission: no state carried over between talkers.
                    self.dec = opus::Decoder::new(8_000, opus::Channels::Mono).ok();
                    self.voice.push(RefVoice::Header { call, dest: self.name.clone(), info: String::new() });
                }
                VafmEvent::Voice(packet) => {
                    let mut pcm = vec![0i16; crate::iax2::FRAME_SAMPLES * 6];
                    let n = self.dec.as_mut().and_then(|d| d.decode(&packet, &mut pcm, false).ok()).unwrap_or(0);
                    for block in pcm[..n].chunks(crate::iax2::FRAME_SAMPLES) {
                        let mut b = block.to_vec();
                        b.resize(crate::iax2::FRAME_SAMPLES, 0);
                        self.voice.push(RefVoice::Pcm(b));
                    }
                }
                VafmEvent::RxEnd => self.voice.push(RefVoice::End),
            }
        }
        update
    }
}

impl ReflectorPort for VafmLink {
    fn poll(&mut self, now: u64) -> Option<LinkUpdate> {
        self.now = now;
        let mut ev = Vec::new();
        if !self.started {
            self.started = true;
            ev.extend(self.client.start(now));
        }
        let packets = match &mut self.transport {
            VafmTransport::Udp(u) => u.recv_all(),
            VafmTransport::Tcp(t, d) => match t.recv().and_then(|b| d.push(&b)) {
                Ok(p) => {
                    self.tcp_failed_at = None;
                    p
                }
                Err(e) => {
                    // Connection refused or closed: say so, and try again every 5 s.
                    if self.tcp_failed_at.is_none_or(|t| now.saturating_sub(t) >= 5_000) {
                        self.tcp_failed_at = Some(now);
                        self.failure = Some(format!("VAFM server: {e}"));
                        self.transport.reopen();
                        ev.extend(self.client.start(now));
                        ev.push(VafmEvent::Failed(format!("VAFM server: {e}")));
                    }
                    Vec::new()
                }
            },
        };
        for p in packets {
            ev.extend(self.client.on_packet(now, &p));
        }
        ev.extend(self.client.tick(now));
        self.apply(ev)
    }

    fn close(&mut self) {
        let ev = self.client.stop(self.now);
        self.apply(ev);
    }

    fn take_voice(&mut self) -> Vec<RefVoice> {
        std::mem::take(&mut self.voice)
    }

    fn tx_begin(&mut self, _gateway: &str, _callsign: &str, _text: &str) -> Result<(), String> {
        self.client.tx_begin()?;
        if self.enc.is_none() {
            let mut e = opus::Encoder::new(8_000, opus::Channels::Mono, opus::Application::Voip).map_err(|e| e.to_string())?;
            let _ = e.set_bitrate(opus::Bitrate::Bits(16_000));
            self.enc = Some(e);
        }
        Ok(())
    }

    fn tx_pcm(&mut self, pcm: &[i16]) {
        let Some(enc) = self.enc.as_mut() else { return };
        let mut out = [0u8; 400];
        let Ok(n) = enc.encode(pcm, &mut out) else { return };
        let ev = self.client.tx_voice(self.now, &out[..n]);
        self.apply(ev);
    }

    fn tx_end(&mut self) {
        let ev = self.client.tx_end(self.now);
        self.apply(ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::time::Duration;

    fn poll_until(r: &mut dyn ReflectorPort, mut now: u64, want: impl Fn(&LinkUpdate) -> bool) -> u64 {
        for _ in 0..200 {
            if let Some(u) = r.poll(now) {
                if want(&u) {
                    return now;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
            now += 20;
        }
        panic!("no matching update");
    }

    /// A VAFM server stand-in on loopback: HELLO → WELCOME, voice both ways through Opus.
    #[test]
    fn vafm_over_udp_links_and_carries_audio() {
        use crate::vafm::{encode, parse, Packet, CODEC_NONE, CODEC_OPUS, T_HELLO, T_VOICE, T_WELCOME};
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let mut r = VafmLink::open("n0call", "VAFM-TEST", "127.0.0.1", port, false, "").unwrap();
        assert!(matches!(r.poll(0), Some(LinkUpdate::Linking(ref n)) if n == "VAFM-TEST"));
        let mut buf = [0u8; 5000];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        let hello = parse(&buf[..n]).unwrap();
        assert_eq!((hello.kind, hello.callsign.as_str()), (T_HELLO, "N0CALL"));
        let welcome = Packet { kind: T_WELCOME, flags: 0, codec: CODEC_NONE, stream: 0, seq: 0, timestamp: 0, callsign: "VEX".into(), payload: vec![] };
        server.send_to(&encode(&welcome), from).unwrap();
        let now = poll_until(&mut r, 20, |u| matches!(u, LinkUpdate::Linked(_)));
        // Receive: an Opus packet from another station decodes to 160-sample blocks.
        let mut enc = opus::Encoder::new(48_000, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let mut op = [0u8; 400];
        let n = enc.encode(&[0i16; 960], &mut op).unwrap();
        let v = Packet { kind: T_VOICE, flags: 0, codec: CODEC_OPUS, stream: 5, seq: 0, timestamp: 0, callsign: "VK2XYZ".into(), payload: op[..n].to_vec() };
        server.send_to(&encode(&v), from).unwrap();
        let mut got = Vec::new();
        for i in 0..100 {
            r.poll(now + i);
            got.extend(r.take_voice());
            if got.len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(&got[0], RefVoice::Header { call, .. } if call == "VK2XYZ"), "{got:?}");
        assert!(matches!(&got[1], RefVoice::Pcm(p) if p.len() == 160));
        // Transmit: Opus voice packets, then END.
        r.tx_begin("", "", "").unwrap();
        r.tx_pcm(&[0i16; 160]);
        r.tx_end();
        let mut kinds = Vec::new();
        while let Ok((n, _)) = server.recv_from(&mut buf) {
            let p = parse(&buf[..n]).unwrap();
            kinds.push(p.kind);
            if p.kind == crate::vafm::T_END {
                break;
            }
        }
        assert_eq!(kinds, vec![T_VOICE, crate::vafm::T_END]);
    }

    /// The same over TCP, framed with the 2-byte length.
    #[test]
    fn vafm_over_tcp_frames_packets() {
        use crate::vafm::{encode, frame_tcp, parse, Packet, CODEC_NONE, T_HELLO, T_WELCOME};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut r = VafmLink::open("N0CALL", "VAFM-TCP", "127.0.0.1", port, true, "").unwrap();
        r.poll(0);
        let (mut s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut len = [0u8; 2];
        s.read_exact(&mut len).unwrap();
        let mut body = vec![0u8; u16::from_be_bytes(len) as usize];
        s.read_exact(&mut body).unwrap();
        assert_eq!(parse(&body).unwrap().kind, T_HELLO);
        let welcome = Packet { kind: T_WELCOME, flags: 0, codec: CODEC_NONE, stream: 0, seq: 0, timestamp: 0, callsign: "VEX".into(), payload: vec![] };
        s.write_all(&frame_tcp(&encode(&welcome))).unwrap();
        poll_until(&mut r, 20, |u| matches!(u, LinkUpdate::Linked(_)));
    }

    /// IAX Direct to a node stand-in: NEW arrives with the owner's user name; the
    /// node accepts and answers; RedDV keys and sends μ-law voice.
    #[test]
    fn asl_direct_call_over_udp() {
        use crate::iax2::{encode_full, parse, FullFrame, Ies, Packet, FORMAT_ULAW};
        let node = UdpSocket::bind("127.0.0.1:0").unwrap();
        node.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let port = node.local_addr().unwrap().port();
        let mut r = AslLink::new("n0call", 41234, "127.0.0.1", port, "N0CALL Test node", AslAccess::Direct { user: "N0CALL".into(), secret: "pw".into() });
        assert!(matches!(r.poll(0), Some(LinkUpdate::Linking(ref n)) if n == "41234"));
        let mut buf = [0u8; 2048];
        let (n, from) = node.recv_from(&mut buf).unwrap();
        let Some(Packet::Full(new)) = parse(&buf[..n]) else { panic!() };
        let ies = Ies::parse(&new.data);
        assert_eq!(ies.text(0x06).as_deref(), Some("N0CALL"));
        assert_eq!(ies.text(0x01).as_deref(), Some("41234"));
        let reply = |oseq: u8, ft: u8, sub: u32, data: Vec<u8>| {
            encode_full(&FullFrame { src_call: 77, dst_call: new.src_call, retransmitted: false, timestamp: 10, oseq, iseq: 1, frame_type: ft, subclass: sub, data })
        };
        let mut acc = Vec::new();
        acc.extend_from_slice(&[0x09, 4]);
        acc.extend_from_slice(&FORMAT_ULAW.to_be_bytes());
        node.send_to(&reply(0, 0x06, 0x07, acc), from).unwrap();
        node.send_to(&reply(1, 0x04, 0x04, vec![]), from).unwrap();
        let now = poll_until(&mut r, 20, |u| matches!(u, LinkUpdate::Linked(_)));
        r.poll(now + 20);
        r.tx_begin("", "", "").unwrap();
        r.tx_pcm(&[1000i16; 160]);
        r.tx_end();
        let mut seen = Vec::new();
        while let Ok((n, _)) = node.recv_from(&mut buf) {
            if let Some(Packet::Full(f)) = parse(&buf[..n]) {
                seen.push((f.frame_type, f.subclass));
                if (f.frame_type, f.subclass) == (0x04, 0x0D) {
                    break;
                }
            }
        }
        assert!(seen.contains(&(0x04, 0x0C)), "key: {seen:?}");
        assert!(seen.contains(&(0x02, FORMAT_ULAW)), "voice: {seen:?}");
    }
}
