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

//! Deterministic in-process fixtures: an AMBE vocoder, a DVMEGA-style radio
//! modem, an ASCII DMR master and generic reflectors. They speak the real
//! wire formats so the session's codecs are exercised end to end.

use crate::ambe;
use crate::catalog::{fixtures, Directory};
use crate::config::Config;
use crate::dmr::{self, BurstKind, Dmrd};
use crate::model::{DeviceKind, Mode};
use crate::transport::{Backend, DatagramPort, DevicePort, LinkUpdate, ReflectorPort, SimEvent};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

/// Default reply latency for fixtures.
pub const REPLY_MS: u64 = 40;
pub const BURST_MS: u64 = 60;
pub const PARROT_ID: u32 = 9990;

#[derive(Default)]
struct Outbox {
    q: VecDeque<(u64, Vec<u8>)>,
}

impl Outbox {
    /// Queue `data` for time `at`, after anything already due at or before
    /// `at`, so overlapping calls interleave in time order.
    fn push(&mut self, at: u64, data: Vec<u8>) {
        let i = self.q.partition_point(|(t, _)| *t <= at);
        self.q.insert(i, (at, data));
    }
    fn due(&mut self, now: u64) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while self.q.front().is_some_and(|(t, _)| *t <= now) {
            out.push(self.q.pop_front().unwrap().1);
        }
        out
    }
}

/// AMBE-3000 vocoder fixture.
pub struct SimAmbe {
    parser: ambe::Parser,
    out: Outbox,
    pub product: String,
    pub version: String,
    /// Rate-parameter status returned per profile packet (0 = accepted).
    pub reject_fusion_nxdn: bool,
    endpoint: String,
    pub reply_ms: u64,
    /// The codec profile last set, and the profile each decoded frame arrived under.
    profile: Option<ambe::Profile>,
    pub decoded_under: Vec<Option<ambe::Profile>>,
}

impl SimAmbe {
    pub fn new(endpoint: &str) -> Self {
        SimAmbe {
            reply_ms: REPLY_MS,
            parser: ambe::Parser::default(),
            out: Outbox::default(),
            product: "AMBE3000R".into(),
            version: "V120.E100.RedDV.SIM".into(),
            reject_fusion_nxdn: false,
            endpoint: endpoint.into(),
            profile: None,
            decoded_under: Vec::new(),
        }
    }
}

impl DevicePort for SimAmbe {
    fn write(&mut self, now: u64, data: &[u8]) {
        for f in self.parser.push(data) {
            if f.kind == ambe::TYPE_VOICE {
                self.decoded_under.push(self.profile);
                // Decode: answer with a 20 ms block of a quiet 500 Hz tone.
                let mut p = vec![0x00, 0xA0];
                for i in 0..160 {
                    let v = ((i as f64 * std::f64::consts::TAU * 500.0 / 8000.0).sin() * 2000.0) as i16;
                    p.extend_from_slice(&v.to_be_bytes());
                }
                self.out.push(now + 2, ambe::packet(ambe::TYPE_PCM, &p));
                continue;
            }
            if f.kind == ambe::TYPE_PCM {
                // Encode: answer with the DMR fixture's encoded frame.
                let p = [0x01, 0x48, 0x00, 0x00, 0x02, 0x26, 0x41, 0x70, 0x14, 0x04, 0x05];
                self.out.push(now + 2, ambe::packet(ambe::TYPE_VOICE, &p));
                continue;
            }
            if f.kind != ambe::TYPE_CONTROL || f.payload.is_empty() {
                continue;
            }
            let field = f.payload[0];
            let reply = match field {
                ambe::FIELD_PRODUCT_ID => ambe::control(&[&[field][..], self.product.as_bytes(), &[0]].concat()),
                ambe::FIELD_VERSION => ambe::control(&[&[field][..], self.version.as_bytes(), &[0]].concat()),
                ambe::FIELD_CONFIG_STATUS => ambe::control(&[0x36, 0x05, 0x00, 0xEC]),
                ambe::FIELD_RATE_PARAMS => {
                    self.profile = [ambe::Profile::DStar, ambe::Profile::Dmr, ambe::Profile::FusionNxdn].into_iter().find(|p| f.payload == p.packet()[4..]);
                    let fusion = f.payload == ambe::Profile::FusionNxdn.packet()[4..];
                    ambe::control(&[field, u8::from(fusion && self.reject_fusion_nxdn)])
                }
                other => ambe::control(&[other, 0]),
            };
            self.out.push(now + self.reply_ms, reply);
        }
    }
    fn read(&mut self, now: u64) -> Vec<u8> {
        self.out.due(now).concat()
    }
    fn endpoint(&self) -> String {
        self.endpoint.clone()
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

/// DVMEGA / MMDVM radio modem fixture (version and status only).
pub struct SimRadio {
    buf: Vec<u8>,
    out: Outbox,
    pub version: String,
    pub frames: Vec<Vec<u8>>,
    pub reply_ms: u64,
}

impl SimRadio {
    pub fn new() -> Self {
        SimRadio {
            buf: Vec::new(),
            out: Outbox::default(),
            version: "RedDV SIM HR1.0".into(),
            frames: Vec::new(),
            reply_ms: REPLY_MS,
        }
    }
}

impl Default for SimRadio {
    fn default() -> Self {
        Self::new()
    }
}

impl DevicePort for SimRadio {
    fn write(&mut self, now: u64, data: &[u8]) {
        self.buf.extend_from_slice(data);
        loop {
            match self.buf.iter().position(|&b| b == 0xE0) {
                Some(i) => drop(self.buf.drain(..i)),
                None => {
                    self.buf.clear();
                    break;
                }
            }
            if self.buf.len() < 3 || self.buf.len() < self.buf[1] as usize {
                break;
            }
            let n = (self.buf[1] as usize).max(3);
            let frame: Vec<u8> = self.buf.drain(..n).collect();
            match frame[2] {
                0x00 => {
                    let mut r = vec![0xE0, 0, 0x00, 0x01];
                    r.extend_from_slice(self.version.as_bytes());
                    r[1] = r.len() as u8;
                    self.out.push(now + self.reply_ms, r);
                }
                0x01 => self.out.push(now + self.reply_ms, vec![0xE0, 0x0A, 0x01, 0x03, 0x01, 0x00, 0x46, 0, 0, 0]),
                _ => {}
            }
            self.frames.push(frame);
        }
    }
    fn read(&mut self, now: u64) -> Vec<u8> {
        self.out.due(now).concat()
    }
    fn endpoint(&self) -> String {
        "sim://radio".into()
    }
    fn inject(&mut self, now: u64, event: &SimEvent) -> bool {
        if let SimEvent::RfDStarCall { call, frames } = event {
            let header = crate::dstar::DStarHeader {
                flags: [0; 3],
                rpt2: "DIRECT".into(),
                rpt1: "DIRECT".into(),
                your: "CQCQCQ".into(),
                my: call.clone(),
                my_suffix: "SIM".into(),
            };
            let mut f = vec![0xE0, 44, 0x10];
            f.extend_from_slice(&header.to_bytes());
            self.out.push(now, f);
            for i in 0..*frames as u64 {
                let mut v = vec![0xE0, 15, 0x11];
                v.extend_from_slice(&crate::dstar::AMBE_SILENCE);
                v.extend_from_slice(&[0x16, 0x29, 0xF5]);
                self.out.push(now + 20 * (i + 1), v);
            }
            self.out.push(now + 20 * (*frames as u64 + 1), vec![0xE0, 0x03, 0x13]);
            return true;
        }
        let SimEvent::RfDmrCall { src, dst, private, bursts } = *event else { return false };
        let mut tx = crate::dmr_coding::VoiceTx::new(src, dst, private, 1);
        let frame = |status: u8, burst: [u8; 33]| {
            let mut f = vec![0xE0, 0x25, 0x1A, status];
            f.extend_from_slice(&burst);
            f
        };
        let mut at = now;
        self.out.push(at, frame(0x41, tx.header()));
        for _ in 0..bursts {
            at += BURST_MS;
            let (kind, burst) = tx.voice([[0x00, 0x00, 0x02, 0x26, 0x41, 0x70, 0x14, 0x04, 0x05]; 3]);
            let status = match kind {
                BurstKind::VoiceSync => 0x20,
                BurstKind::Voice(n) => n,
                _ => 0,
            };
            self.out.push(at, frame(status, burst));
        }
        self.out.push(at + BURST_MS, frame(0x42, tx.terminator()));
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MasterState {
    Idle,
    AwaitAuth,
    AwaitConfig,
    LoggedIn,
}

/// ASCII DMR master fixture (server side of [`dmr::DmrClient`]).
pub struct SimMaster {
    pub password: String,
    salt: [u8; 8],
    state: MasterState,
    peer: u32,
    out: Outbox,
    stream: u32,
    nak_next: bool,
    pub received: Vec<Vec<u8>>,
    pub reply_ms: u64,
    parrot: Vec<Dmrd>,
    /// Speak the binary HomeBrew dialect (FreeDMR, DMR+, …).
    pub binary: bool,
    /// Last options string received (`RPTO`).
    pub options: String,
    /// The hotspot signed in as duplex (two slots).
    pub duplex: bool,
    /// Slots of TG 4000 unlink calls received.
    pub unlinked: Vec<u8>,
    /// Binary dialect: every call header received, as (destination, slot, private).
    pub calls: Vec<(u32, u8, bool)>,
}

impl SimMaster {
    pub fn new(password: &str) -> Self {
        SimMaster {
            password: password.into(),
            salt: *b"5EED1234",
            state: MasterState::Idle,
            peer: 0,
            out: Outbox::default(),
            stream: 0x5EED_0000,
            duplex: false,
            unlinked: Vec::new(),
            calls: Vec::new(),
            nak_next: false,
            received: Vec::new(),
            reply_ms: REPLY_MS,
            parrot: Vec::new(),
            binary: false,
            options: String::new(),
        }
    }

    fn reply(&mut self, now: u64, prefix: &str) {
        let pkt = format!("{prefix}{}", dmr::format_id(self.peer)).into_bytes();
        self.out.push(now + self.reply_ms, pkt);
    }

    fn handle_binary(&mut self, now: u64, d: &[u8]) {
        let ack = |m: &mut Self, extra: &[u8]| {
            let mut p = b"RPTACK".to_vec();
            p.extend_from_slice(&m.peer.to_be_bytes());
            p.extend_from_slice(extra);
            let _ = extra;
            m.out.push(now + m.reply_ms, p);
        };
        if d.starts_with(b"RPTL") && d.len() >= 8 {
            self.peer = u32::from_be_bytes([d[4], d[5], d[6], d[7]]);
            self.state = MasterState::AwaitAuth;
            // RPTACK + 4-byte salt.
            let mut p = b"RPTACK".to_vec();
            p.extend_from_slice(&self.salt[..4]);
            self.out.push(now + self.reply_ms, p);
        } else if d.starts_with(b"RPTK") && self.state == MasterState::AwaitAuth {
            let mut h = Sha256::new();
            h.update(&self.salt[..4]);
            h.update(self.password.as_bytes());
            if d.get(8..40) == Some(&h.finalize()[..]) {
                self.state = MasterState::AwaitConfig;
                ack(self, &[]);
            } else {
                self.state = MasterState::Idle;
                self.out.push(now + self.reply_ms, b"MSTNAK".to_vec());
            }
        } else if d.starts_with(b"RPTCL") {
            self.state = MasterState::Idle;
        } else if d.starts_with(b"RPTC") && self.state == MasterState::AwaitConfig {
            self.state = MasterState::LoggedIn;
            ack(self, &[]);
        } else if d.starts_with(b"RPTO") && self.state == MasterState::LoggedIn {
            self.options = String::from_utf8_lossy(&d[8..]).trim_end_matches('\0').trim().to_owned();
            ack(self, &[]);
        } else if d.starts_with(b"RPTPING") && self.state == MasterState::LoggedIn {
            let mut p = b"MSTPONG".to_vec();
            p.extend_from_slice(&self.peer.to_be_bytes());
            self.out.push(now + self.reply_ms, p);
        }
    }

    fn handle(&mut self, now: u64, d: &[u8]) {
        self.received.push(d.to_vec());
        if self.binary && !d.starts_with(b"DMRD") && !d.is_empty() {
            self.handle_binary(now, d);
            return;
        }
        if self.nak_next && self.state == MasterState::LoggedIn {
            self.nak_next = false;
            self.state = MasterState::Idle;
            self.reply(now, "MSTNAK");
            return;
        }
        if let Some(id) = d.strip_prefix(b"RPTL") {
            self.peer = std::str::from_utf8(id).ok().and_then(|s| u32::from_str_radix(s, 16).ok()).unwrap_or(0);
            self.state = MasterState::AwaitAuth;
            let mut pkt = format!("MSTACK{}", dmr::format_id(self.peer)).into_bytes();
            pkt.extend_from_slice(&self.salt);
            self.out.push(now + self.reply_ms, pkt);
        } else if d.starts_with(b"RPTK") && self.state == MasterState::AwaitAuth {
            let mut h = Sha256::new();
            h.update(self.salt);
            h.update(self.password.as_bytes());
            let want: String = h.finalize().iter().map(|b| format!("{b:02X}")).collect();
            if d.get(12..).is_some_and(|got| got == want.as_bytes()) {
                self.state = MasterState::AwaitConfig;
                self.reply(now, "MSTACK");
            } else {
                self.state = MasterState::Idle;
                self.reply(now, "MSTNAK");
            }
        } else if d.starts_with(b"RPTCL") {
            self.state = MasterState::Idle;
        } else if d.starts_with(b"RPTC") && self.state == MasterState::AwaitConfig {
            if d.len() == 306 {
                // Equal RX and TX frequencies: a simplex (DMO) hotspot.
                self.duplex = d.get(20..29) != d.get(29..38);
                self.state = MasterState::LoggedIn;
                self.reply(now, "MSTACK");
            } else {
                self.state = MasterState::Idle;
                self.reply(now, "MSTNAK");
            }
        } else if d.starts_with(b"MSTPING") && self.state == MasterState::LoggedIn {
            self.reply(now, "RPTPONG");
        } else if self.state == MasterState::LoggedIn {
            // Like BrandMeister, a simplex hotspot has one slot: TS2 traffic is ignored.
            if self.binary {
                if let Some(f) = Dmrd::parse(d).filter(|f| crate::homebrew::burst_kind(f.flags) == Some(BurstKind::Header)) {
                    let call = (f.dst, crate::homebrew::slot(f.flags), f.flags & crate::homebrew::FLAG_PRIVATE != 0);
                    if self.calls.last() != Some(&call) {
                        self.calls.push(call);
                    }
                }
            }
            let Some(f) = Dmrd::parse(d).filter(|f| self.duplex || dmr::slot_of(f.flags) == 1) else { return };
            if f.dst == crate::session::BM_UNLINK_TG && f.kind() == Some(BurstKind::Header) {
                self.unlinked.push(dmr::slot_of(f.flags));
            }
            if f.dst == PARROT_ID {
                self.parrot_record(now, f);
            }
        }
    }

    /// Parrot: echo a private call to 9990 back to the caller one second after it ends.
    fn parrot_record(&mut self, now: u64, f: Dmrd) {
        let kind = if self.binary { crate::homebrew::burst_kind(f.flags) } else { f.kind() };
        let end = kind == Some(BurstKind::Terminator);
        self.parrot.push(f);
        if !end {
            return;
        }
        self.stream = self.stream.wrapping_add(1);
        let calls = std::mem::take(&mut self.parrot);
        let mut at = now + 1000;
        for (i, mut p) in calls.into_iter().enumerate() {
            p.dst = p.src;
            p.src = PARROT_ID;
            p.repeater = self.peer;
            if !self.binary {
                p.flags |= 0x02; // the parrot's reply form
            }
            p.stream = self.stream;
            p.seq = i as u8;
            self.out.push(at, p.to_bytes());
            at += BURST_MS;
        }
    }

    fn schedule_call(&mut self, now: u64, src: u32, dst: u32, bursts: u32, slot: u8) {
        self.stream = self.stream.wrapping_add(1);
        let mut seq = 0u8;
        let mut at = now;
        let binary = self.binary;
        let mut frame = |kind: BurstKind, at: u64, out: &mut Outbox| {
            let mut burst = [0u8; 33];
            // Three AMBE blocks of the DMR fixture's encoded silence...
            const SILENCE: [u8; 9] = [0x00, 0x00, 0x02, 0x26, 0x41, 0x70, 0x14, 0x04, 0x05];
            burst[..9].copy_from_slice(&SILENCE);
            burst[9..13].copy_from_slice(&SILENCE[..4]);
            burst[13] = (burst[13] & 0x0F) | (SILENCE[4] & 0xF0);
            burst[19] = (burst[19] & 0xF0) | (SILENCE[4] & 0x0F);
            burst[20..24].copy_from_slice(&SILENCE[5..]);
            burst[24..].copy_from_slice(&SILENCE);
            // ...with two protected bits wrong, so the call shows BER 1.4%
            // (2 of 141): bit 0 is in the first Golay word, bit 25 in the second.
            burst[0] ^= 0x80;
            burst[3] ^= 0x40;
            let flags = if binary { crate::homebrew::tx_flags_on(kind, false, slot) } else { kind.tx_flags_on(slot) };
            let d = Dmrd { seq, src, dst, repeater: self.peer, flags, stream: self.stream, burst, hotspot_ber: None };
            seq = seq.wrapping_add(1);
            out.push(at, d.to_bytes());
        };
        frame(BurstKind::Header, at, &mut self.out);
        for i in 0..bursts {
            at += BURST_MS;
            let kind = if i % 6 == 0 { BurstKind::VoiceSync } else { BurstKind::Voice((i % 6) as u8) };
            frame(kind, at, &mut self.out);
        }
        frame(BurstKind::Terminator, at + BURST_MS, &mut self.out);
    }
}

pub struct SimMasterPort {
    pub master: SimMaster,
    endpoint: String,
}

impl DatagramPort for SimMasterPort {
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn send(&mut self, now: u64, data: &[u8]) {
        self.master.handle(now, data);
    }
    fn recv(&mut self, now: u64) -> Vec<Vec<u8>> {
        self.master.out.due(now)
    }
    fn reopen(&mut self, _now: u64) {
        self.master.out.q.clear();
    }
    fn endpoint(&self) -> String {
        self.endpoint.clone()
    }
    fn inject(&mut self, now: u64, event: &SimEvent) -> bool {
        let m = &mut self.master;
        if m.state != MasterState::LoggedIn {
            return false;
        }
        match *event {
            SimEvent::IncomingDmrCall { src, dst, bursts, slot } => m.schedule_call(now, src, dst, bursts, slot),
            SimEvent::MasterNak => {
                // Answer immediately rather than waiting for the next keepalive.
                m.nak_next = true;
                m.handle(now, b"");
            }
            SimEvent::MasterClose => {
                m.state = MasterState::Idle;
                m.reply(now, "MSTCL");
            }
            SimEvent::RfDmrCall { .. } | SimEvent::RfDStarCall { .. } | SimEvent::IncomingRefCall { .. } => return false,
        }
        true
    }
}

/// Reflector fixture: reports linked after four reply delays.
pub struct SimReflector {
    target: String,
    linked_at: u64,
    done: bool,
    tx_frames: usize,
    mode: Mode,
    now: u64,
    /// Scripted incoming call: (time, event).
    script: std::collections::VecDeque<(u64, crate::transport::RefVoice)>,
    /// M17 destination and caller of the call being sent: a call to
    /// `#PARROT` comes back, except from `URF` names (legacy, no parrot).
    to: String,
    caller: String,
}

impl ReflectorPort for SimReflector {
    fn poll(&mut self, now: u64) -> Option<LinkUpdate> {
        self.now = now;
        if !self.done && now >= self.linked_at {
            self.done = true;
            return Some(LinkUpdate::Linked(self.target.clone()));
        }
        None
    }
    fn close(&mut self) {}
    fn tx_begin(&mut self, _gateway: &str, callsign: &str, _text: &str) -> Result<(), String> {
        self.tx_frames = 0;
        self.caller = callsign.to_owned();
        Ok(())
    }
    fn set_destination(&mut self, to: &str) {
        self.to = to.to_owned();
    }
    fn tx_end(&mut self) {
        use crate::transport::RefVoice;
        if self.mode != Mode::M17 || self.to != crate::m17::PARROT || self.target.to_ascii_uppercase().starts_with("URF") {
            return;
        }
        // The echo: our own call, addressed to the module, half a second later.
        let start = self.now + 500;
        self.script.push_back((start, RefVoice::Header { call: self.caller.clone(), dest: self.target.clone(), info: String::new() }));
        for i in 0..self.tx_frames as u64 {
            self.script.push_back((start + 20 * (i + 1), RefVoice::Coded { codec: "codec2-3200", frame: vec![0; 8], erased: false }));
        }
        self.script.push_back((start + 20 * (self.tx_frames as u64 + 1), RefVoice::End));
    }
    fn tx_frame(&mut self, _frame: &[u8]) {
        self.tx_frames += 1;
    }
    fn tx_pcm(&mut self, _pcm: &[i16]) {
        self.tx_frames += 1;
    }
    fn take_voice(&mut self) -> Vec<crate::transport::RefVoice> {
        let mut out = Vec::new();
        while self.script.front().is_some_and(|(t, _)| *t <= self.now) {
            out.push(self.script.pop_front().unwrap().1);
        }
        out
    }
    fn inject(&mut self, now: u64, event: &SimEvent) -> bool {
        use crate::transport::RefVoice;
        let SimEvent::IncomingRefCall { mode, call, frames } = event else { return false };
        if *mode != self.mode || !self.done {
            return false;
        }
        let start = self.script.back().map_or(now, |(t, _)| *t + 100).max(now);
        self.script.push_back((start, RefVoice::Header { call: call.clone(), dest: self.target.clone(), info: String::new() }));
        let len = match mode {
            Mode::DStar | Mode::Dmr => 9,
            Mode::Fusion | Mode::Nxdn => 7,
            Mode::P25 => 11,
            Mode::M17 => 8,
            Mode::Analog => 160,
        };
        // D-STAR: the standard silence frame, every other one with a bit of
        // its first Golay word wrong (BER 1.1%: 1 of 94 protected bits).
        const DSTAR_SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
        for i in 0..*frames as u64 {
            let at = start + 20 * (i + 1);
            let v = match mode {
                Mode::M17 => RefVoice::Coded { codec: "codec2-3200", frame: vec![0; 8], erased: false },
                // Analogue: a quiet 440 Hz tone, as PCM.
                Mode::Analog => RefVoice::Pcm(
                    (0..len).map(|n| ((((i as usize * len + n) as f32) * 440.0 * std::f32::consts::TAU / 8_000.0).sin() * 2_000.0) as i16).collect(),
                ),
                Mode::DStar => {
                    let mut f = DSTAR_SILENCE;
                    if i % 2 == 1 {
                        f[0] ^= 0x80;
                    }
                    RefVoice::Frame(f.to_vec())
                }
                _ => RefVoice::Frame(vec![0x55; len]),
            };
            // Fusion: what the link's coding corrected (1 bit in 405, BER 0.2%), as a real link reports.
            if *mode == Mode::Fusion && i % 5 == 0 {
                self.script.push_back((at, RefVoice::Errors { errors: 1, bits: 5 * crate::ysf::VD_VOICE_PROTECTED }));
            }
            self.script.push_back((at, v));
        }
        self.script.push_back((start + 20 * (*frames as u64 + 1), RefVoice::End));
        true
    }
}

/// Backend that wires the session to the fixtures above.
pub struct SimBackend {
    /// Make the vocoder reject the shared Fusion/NXDN profile.
    pub reject_fusion_nxdn: bool,
    pub reply_ms: u64,
}

impl Default for SimBackend {
    fn default() -> Self {
        SimBackend { reject_fusion_nxdn: false, reply_ms: REPLY_MS }
    }
}

impl Backend for SimBackend {
    fn is_simulated(&self) -> bool {
        true
    }
    fn open_device(&mut self, cfg: &Config) -> Result<Box<dyn DevicePort>, String> {
        Ok(match cfg.device {
            DeviceKind::Radio => {
                let mut r = SimRadio::new();
                r.reply_ms = self.reply_ms;
                Box::new(r)
            }
            DeviceKind::AmbeSerial | DeviceKind::AmbeServer => {
                let ep = if cfg.device == DeviceKind::AmbeServer { "sim://ambeserver" } else { "sim://ambe-serial" };
                let mut a = SimAmbe::new(ep);
                a.reject_fusion_nxdn = self.reject_fusion_nxdn;
                a.reply_ms = self.reply_ms;
                Box::new(a)
            }
            DeviceKind::Plugins => Box::new(crate::transport::NullPort),
        })
    }
    fn open_dmr(&mut self, host: &str, port: u16, binary: bool, password: &str) -> Result<Box<dyn DatagramPort>, String> {
        let mut master = SimMaster::new(password);
        master.reply_ms = self.reply_ms;
        master.binary = binary;
        Ok(Box::new(SimMasterPort { master, endpoint: format!("sim://{host}:{port}") }))
    }
    fn dmr_hosts(&self, net: crate::model::DmrNetwork) -> Vec<crate::catalog::HostEntry> {
        use crate::model::DmrNetwork::*;
        let names: &[&str] = match net {
            FREEDMR => &["EU", "UK", "US"],
            SYSTEMX => &["Europe", "America"],
            ADNSYSTEMS => &["ADN_2141_Spain", "ADN_3100_US"],
            XLXDMR => &["XLX001", "XLX307"],
            DMRPLUS => &["IPSC2-DL-Sim", "IPSC2-VK-Sim"],
            VKDMR => &["IPSC2-Australia", "IPSC3-VKDMR-HAMNET"],
            URF => return crate::catalog::urf_dmr_hosts(&crate::urf::placeholder()),
            _ => &[],
        };
        names
            .iter()
            .map(|n| crate::catalog::HostEntry {
                name: n.to_string(),
                host: format!("{}.sim", n.to_lowercase()),
                port: Some(62031),
                password: Some("passw0rd".into()),
                default_module: n.starts_with("XLX").then_some('B'),
                modules: String::new(),
                ipv4: None,
            })
            .collect()
    }
    fn dmr_networks(&self) -> Vec<crate::reflist::Network> {
        let net = |id: &str, name: &str, tier: &str, protocol: &str| crate::reflist::Network {
            id: id.into(),
            name: name.into(),
            tier: tier.into(),
            protocol: protocol.into(),
            ..Default::default()
        };
        vec![net("ipsc3", "IPSC3", "other", "DMRPLUS"), net("hamnet", "HamNet Sim", "other", "HOMEBREW")]
    }
    fn dmr_network_hosts(&self, id: &str) -> Vec<crate::catalog::HostEntry> {
        let names: &[&str] = match id {
            "ipsc3" => &["IPSC3-UK", "IPSC3-US"],
            "hamnet" => &["HamNet-1"],
            _ => &[],
        };
        names
            .iter()
            .map(|n| crate::catalog::HostEntry { name: n.to_string(), host: format!("{}.sim", n.to_lowercase()), port: Some(62031), ..Default::default() })
            .collect()
    }
    fn open_reflector(&mut self, _: &Config, mode: Mode, _family: &str, target: &str, now: u64) -> Result<Box<dyn ReflectorPort>, String> {
        Ok(Box::new(SimReflector { target: target.into(), linked_at: now + 4 * self.reply_ms, done: false, tx_frames: 0, mode, now, script: Default::default(), to: String::new(), caller: String::new() }))
    }
    fn directory(&self) -> Directory {
        fixtures::directory()
    }
    fn aprs_server(&self) -> Option<(String, u16)> {
        None
    }
    fn reflectors(&self, family: &str) -> Vec<String> {
        fixtures::reflectors(family)
    }
}
