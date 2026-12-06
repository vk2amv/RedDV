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

//! Conformance check for a RedDV vocoder plugin (docs/PLUGIN-PROTOCOL.md §7).
//!
//!   plugin_check path/to/reddv-plugin.json [--hardware HOST:PORT | --hardware-serial PATH [BAUD]]
//!
//! Runs the plugin as RedDV would and reports PASS/FAIL per check. With a
//! hardware vocoder it also cross-checks the AMBE codecs both ways.
//! Exit status 0 when every check passes.
use reddv_core::ambe::{self, Parser, Profile};
use reddv_core::plugin::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

struct Check {
    link: ProcessLink,
    reader: FrameReader,
    seq: u32,
    failures: u32,
    logs: Vec<String>,
}

impl Check {
    fn result(&mut self, ok: bool, what: &str, detail: impl AsRef<str>) {
        let d = detail.as_ref();
        println!("{} {what}{}", if ok { "PASS" } else { "FAIL" }, if d.is_empty() { String::new() } else { format!(": {d}") });
        if !ok {
            self.failures += 1;
        }
    }

    fn send(&mut self, kind: u8, channel: u16, payload: Vec<u8>) -> u32 {
        self.seq += 1;
        let f = Frame::new(kind, channel, self.seq, payload);
        if let Err(e) = self.link.send(&f.to_bytes()) {
            println!("     (send failed: {e})");
        }
        self.seq
    }

    /// Next non-LOG frame, or None after `ms`.
    fn reply(&mut self, ms: u64) -> Option<Frame> {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            for l in self.link.stderr_lines() {
                self.logs.push(format!("stderr: {l}"));
            }
            match self.reader.push(&self.link.recv()) {
                Ok(frames) => {
                    let mut iter = frames.into_iter();
                    while let Some(f) = iter.next() {
                        if f.kind == LOG {
                            self.logs.push(format!("LOG {}", String::from_utf8_lossy(&f.payload)));
                            continue;
                        }
                        // Keep the rest for the next call.
                        let rest: Vec<u8> = iter.flat_map(|r| r.to_bytes()).collect();
                        let _ = self.reader.push(&rest);
                        return Some(f);
                    }
                }
                Err(e) => {
                    println!("     (framing error: {e})");
                    return None;
                }
            }
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn request(&mut self, kind: u8, channel: u16, payload: Vec<u8>, ms: u64) -> (u32, Option<Frame>, Duration) {
        let t = Instant::now();
        let seq = self.send(kind, channel, payload);
        let r = self.reply(ms);
        (seq, r, t.elapsed())
    }
}

/// Test tone frequency. Not 1 kHz, so a stub that always outputs a 1 kHz
/// tone can't pass the audio checks.
const TONE_HZ: f64 = 600.0;

fn tone(start: usize, n: usize) -> Vec<i16> {
    (start..start + n).map(|i| ((i as f64 * 2.0 * std::f64::consts::PI * TONE_HZ / 8000.0).sin() * 8192.0) as i16).collect()
}

/// Accept the tone anywhere in this band: vocoders shift pitch slightly
/// (Codec2 returns 600 Hz at about 614 Hz).
const TONE_BAND_HZ: (f64, f64) = (550.0, 650.0);

/// Share of power at the test tone, 0..1: per 40 ms window the best Goertzel
/// share across [`TONE_BAND_HZ`] in 5 Hz steps (each bin is 25 Hz wide), averaged.
fn tone_share(x: &[i16]) -> f64 {
    let best = |c: &[i16]| {
        let steps = ((TONE_BAND_HZ.1 - TONE_BAND_HZ.0) / 5.0) as usize;
        (0..=steps).map(|i| share_at(c, TONE_BAND_HZ.0 + i as f64 * 5.0)).fold(0.0, f64::max)
    };
    let w: Vec<f64> = x.chunks_exact(320).map(best).collect();
    if w.is_empty() {
        0.0
    } else {
        w.iter().sum::<f64>() / w.len() as f64
    }
}

fn share_at(x: &[i16], hz: f64) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    let k = 2.0 * (2.0 * std::f64::consts::PI * hz / 8000.0).cos();
    let (mut s1, mut s2) = (0f64, 0f64);
    for &v in x {
        let s0 = v as f64 + k * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let p = s1 * s1 + s2 * s2 - k * s1 * s2;
    let total: f64 = x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() * x.len() as f64 / 2.0;
    if total <= 0.0 {
        0.0
    } else {
        (p / total).min(1.0)
    }
}

// ------------------------------------------------------------ hardware

enum Hw {
    Udp(reddv_core::net::Udp),
    Serial(reddv_core::serial::Serial),
}

impl Hw {
    fn send(&mut self, d: &[u8]) {
        use reddv_core::transport::DevicePort;
        match self {
            Hw::Udp(u) => u.send(d),
            Hw::Serial(s) => s.write(0, d),
        }
    }
    fn recv(&mut self) -> Vec<u8> {
        use reddv_core::transport::DevicePort;
        match self {
            Hw::Udp(u) => u.recv_all().concat(),
            Hw::Serial(s) => s.read(0),
        }
    }
    fn exchange(&mut self, p: &mut Parser, pkt: &[u8]) -> Vec<ambe::Frame> {
        self.send(pkt);
        let end = Instant::now() + Duration::from_millis(1000);
        let mut out = Vec::new();
        while Instant::now() < end && out.is_empty() {
            out.extend(p.push(&self.recv()));
            std::thread::sleep(Duration::from_millis(2));
        }
        out
    }
    fn encode(&mut self, p: &mut Parser, pcm: &[i16]) -> Option<Vec<u8>> {
        let mut payload = vec![0x00, 0xA0];
        pcm.iter().for_each(|s| payload.extend_from_slice(&s.to_be_bytes()));
        self.exchange(p, &ambe::packet(ambe::TYPE_PCM, &payload)).into_iter().find(|f| f.kind == ambe::TYPE_VOICE).map(|f| f.payload[2..].to_vec())
    }
    fn decode(&mut self, p: &mut Parser, frame: &[u8]) -> Option<Vec<i16>> {
        let bits = if frame.len() == 7 { 49 } else { (frame.len() * 8) as u8 };
        let mut payload = vec![0x01, bits];
        payload.extend_from_slice(frame);
        self.exchange(p, &ambe::packet(ambe::TYPE_VOICE, &payload))
            .into_iter()
            .find(|f| f.kind == ambe::TYPE_PCM && f.payload.len() >= 322)
            .map(|f| f.payload[2..322].chunks(2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect())
    }
}

fn profile_for(codec: &str) -> Option<Profile> {
    match codec {
        "ambe-dstar" => Some(Profile::DStar),
        "ambe2-dmr" => Some(Profile::Dmr),
        "ambe2-2450" => Some(Profile::FusionNxdn),
        _ => None,
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let Some(manifest_path) = a.get(1) else {
        eprintln!("usage: plugin_check path/to/reddv-plugin.json [--hardware HOST:PORT | --hardware-serial PATH [BAUD]]");
        std::process::exit(2);
    };
    let installed = match load_manifest(std::path::Path::new(manifest_path)) {
        Ok(i) => i,
        Err(e) => {
            println!("FAIL manifest: {e}");
            std::process::exit(1);
        }
    };
    println!("PASS manifest: id {} exec {}", installed.manifest.id, installed.exec_path().display());
    let link = match ProcessLink::spawn(&installed) {
        Ok(l) => l,
        Err(e) => {
            println!("FAIL start: {e}");
            std::process::exit(1);
        }
    };
    let mut c = Check { link, reader: FrameReader::default(), seq: 0, failures: 0, logs: Vec::new() };

    // 1. Handshake
    let hello = json!({ "protocol": [1, 1], "host": "RedDV plugin_check", "hostVersion": reddv_core::session::VERSION });
    let (seq, r, dt) = c.request(HELLO, 0, hello.to_string().into_bytes(), HANDSHAKE_TIMEOUT_MS);
    let ack: HelloAck = match r {
        Some(f) if f.kind == HELLO_ACK && f.seq == seq => match serde_json::from_slice(&f.payload) {
            Ok(a) => a,
            Err(e) => {
                c.result(false, "handshake", format!("HELLO_ACK is not valid JSON: {e}"));
                std::process::exit(1);
            }
        },
        other => {
            c.result(false, "handshake", format!("expected HELLO_ACK, got {:?}", other.map(|f| f.kind)));
            std::process::exit(1);
        }
    };
    c.result(ack.protocol == 1, "handshake", format!("{} {} in {} ms; protocol {}", ack.name, ack.version, dt.as_millis(), ack.protocol));
    c.result(!ack.name.is_empty() && !ack.version.is_empty(), "name and version present", "");
    c.result(ack.max_channels >= 2, "maxChannels >= 2", ack.max_channels.to_string());
    c.result(!ack.codecs.is_empty(), "offers at least one codec", ack.codecs.iter().map(|x| x.id.as_str()).collect::<Vec<_>>().join(", "));
    if ack.license.is_empty() || ack.source.is_empty() {
        println!("NOTE license/source not given (recommended, required in spirit for GPL plugins)");
    }

    // Optional hardware
    let mut hw: Option<(Hw, Parser)> = None;
    if let Some(i) = a.iter().position(|x| x == "--hardware") {
        let hp = a.get(i + 1).expect("HOST:PORT");
        let (h, p) = hp.rsplit_once(':').expect("HOST:PORT");
        hw = Some((Hw::Udp(reddv_core::net::Udp::open(h, p.parse().expect("port")).expect("socket")), Parser::default()));
    } else if let Some(i) = a.iter().position(|x| x == "--hardware-serial") {
        let path = a.get(i + 1).expect("PATH");
        let baud = a.get(i + 2).and_then(|b| b.parse().ok()).unwrap_or(460_800);
        let s = reddv_core::serial::Serial::open(path, baud, reddv_core::serial::LineSetup::Ambe).expect("serial port");
        hw = Some((Hw::Serial(s), Parser::default()));
    }

    // 2. Each codec
    let mut ch: u16 = 0;
    for cap in ack.codecs.clone() {
        let info = codec_info(&cap.id);
        let label = format!("[{}]", cap.id);
        if info.is_none() && !cap.id.starts_with("x-") {
            c.result(false, &format!("{label} id is registered"), "unknown ids must start with x-<vendor>-");
            continue;
        }
        ch += 1;
        let (enc_ch, dec_ch) = (ch, ch + 1);
        ch += 1;
        let mut frame_bytes = info.map(|i| i.frame_bytes).unwrap_or(0);
        // Samples per frame: 160 for 20 ms codecs, 320 for codec2-1600 (40 ms).
        let samples = info.map(|i| i.frame_ms as usize * 8).unwrap_or(160);
        for (n, dir, want) in [(enc_ch, "encode", cap.encode), (dec_ch, "decode", cap.decode)] {
            if !want {
                continue;
            }
            let open = json!({ "codec": cap.id, "direction": dir, "options": {} });
            let (seq, r, _) = c.request(OPEN, n, open.to_string().into_bytes(), REPLY_TIMEOUT_MS);
            let ok = r.as_ref().is_some_and(|f| f.kind == OPENED && f.seq == seq && f.channel == n);
            let fb = r.as_ref().and_then(|f| f.json_payload()).and_then(|v| v.get("frameBytes").and_then(Value::as_u64)).unwrap_or(0) as usize;
            if frame_bytes == 0 {
                frame_bytes = fb;
            }
            c.result(ok && fb == frame_bytes, &format!("{label} OPEN {dir}"), format!("frameBytes {fb}{}", if info.is_some() { format!(" (registry {frame_bytes})") } else { String::new() }));
            let (seq, r, _) = c.request(RESET, n, Vec::new(), REPLY_TIMEOUT_MS);
            c.result(r.is_some_and(|f| f.kind == RESET_DONE && f.seq == seq), &format!("{label} RESET {dir}"), "");
        }
        // Encode 50 frames of tone, pipelined 4 deep like the host.
        let mut frames: Vec<Vec<u8>> = Vec::new();
        if cap.encode {
            let mut lat = Vec::new();
            let mut bad = 0;
            for i in 0..50 {
                let pcm = tone(i * samples, samples);
                let (seq, r, dt) = c.request(ENCODE, enc_ch, pcm_to_bytes(&pcm), REPLY_TIMEOUT_MS);
                lat.push(dt);
                match r {
                    Some(f) if f.kind == ENCODED && f.seq == seq && f.payload.len() == frame_bytes => frames.push(f.payload),
                    _ => bad += 1,
                }
            }
            let avg = lat.iter().sum::<Duration>() / lat.len() as u32;
            c.result(bad == 0, &format!("{label} ENCODE 50 frames"), format!("{} good, average {:.2} ms", frames.len(), avg.as_secs_f64() * 1000.0));
            let ms = samples as u64 / 8;
            c.result(avg < Duration::from_millis(ms), &format!("{label} encode keeps up with real time"), format!("{:.2} ms per {ms} ms frame", avg.as_secs_f64() * 1000.0));
            if frame_bytes == 7 {
                let tail_ok = frames.iter().all(|f| f[6] & 0x7F == 0);
                c.result(tail_ok, &format!("{label} 49-bit frames leave the low 7 bits of byte 6 zero"), "");
            }
        }
        if cap.decode {
            let input: Vec<Vec<u8>> = if frames.len() == 50 { frames.clone() } else { vec![vec![0u8; frame_bytes]; 50] };
            let mut pcm: Vec<i16> = Vec::new();
            let mut lat = Vec::new();
            let mut bad = 0;
            for f in &input {
                let mut p = vec![0u8];
                p.extend_from_slice(f);
                let (seq, r, dt) = c.request(DECODE, dec_ch, p, REPLY_TIMEOUT_MS);
                lat.push(dt);
                match r.and_then(|r| (r.kind == DECODED && r.seq == seq && r.payload.len() == samples * 2).then(|| bytes_to_pcm_blocks(&r.payload)).flatten()) {
                    Some(b) => b.iter().for_each(|blk| pcm.extend_from_slice(blk)),
                    None => bad += 1,
                }
            }
            let avg = lat.iter().sum::<Duration>() / lat.len() as u32;
            c.result(bad == 0, &format!("{label} DECODE 50 frames"), format!("average {:.2} ms", avg.as_secs_f64() * 1000.0));
            if cap.encode && info.is_some() && pcm.len() > 640 {
                let share = tone_share(&pcm[320..]);
                let peak = pcm[320..].iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
                c.result(share > 0.6, &format!("{label} 600 Hz tone survives encode+decode (550–650 Hz)"), format!("tone share {share:.2}, peak {peak}"));
            }
            let mut p = vec![1u8];
            p.extend(std::iter::repeat_n(0u8, frame_bytes));
            let (seq, r, _) = c.request(DECODE, dec_ch, p, REPLY_TIMEOUT_MS);
            c.result(r.is_some_and(|f| f.kind == DECODED && f.seq == seq && f.payload.len() == samples * 2), &format!("{label} erased frame gives concealment audio"), "");
        }
        // Hardware cross-check
        if let (Some((hw, parser)), Some(profile)) = (hw.as_mut(), profile_for(&cap.id)) {
            let ack = hw.exchange(parser, &profile.packet());
            let accepted = ack.iter().any(|f| f.control() == Some(ambe::Control::RateAck(0)));
            c.result(accepted, &format!("{label} hardware accepts the profile"), "");
            if accepted && cap.encode && frames.len() == 50 {
                let mut out = Vec::new();
                for f in &frames {
                    if let Some(b) = hw.decode(parser, f) {
                        out.extend(b);
                    }
                }
                let share = tone_share(out.get(320..).unwrap_or(&[]));
                c.result(share > 0.6, &format!("{label} plugin encode -> hardware decode"), format!("tone share {share:.2}"));
            }
            if accepted && cap.decode {
                let mut out = Vec::new();
                for i in 0..50 {
                    if let Some(f) = hw.encode(parser, &tone(i * 160, 160)) {
                        let mut p = vec![0u8];
                        p.extend_from_slice(&f);
                        let (seq, r, _) = c.request(DECODE, dec_ch, p, REPLY_TIMEOUT_MS);
                        if let Some(b) = r.and_then(|r| (r.kind == DECODED && r.seq == seq).then(|| bytes_to_pcm(&r.payload)).flatten()) {
                            out.extend_from_slice(&b);
                        }
                    }
                }
                let share = tone_share(out.get(320..).unwrap_or(&[]));
                c.result(share > 0.6, &format!("{label} hardware encode -> plugin decode"), format!("tone share {share:.2}"));
            }
        }
        for n in [enc_ch, dec_ch] {
            let (seq, r, _) = c.request(CLOSE, n, Vec::new(), REPLY_TIMEOUT_MS);
            let ok = r.is_some_and(|f| (f.kind == CLOSED || f.kind == ERROR) && f.seq == seq);
            c.result(ok, &format!("{label} CLOSE channel {n}"), "");
        }
    }

    // 3. Error handling
    let (seq, r, _) = c.request(0x55, 0, Vec::new(), REPLY_TIMEOUT_MS);
    let code = r.as_ref().filter(|f| f.kind == ERROR && f.seq == seq).and_then(|f| f.json_payload()).and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_owned));
    c.result(code.as_deref() == Some("unsupported"), "unknown message type -> ERROR unsupported", code.unwrap_or_default());
    let (seq, r, _) = c.request(DECODE, 999, vec![0u8; 10], REPLY_TIMEOUT_MS);
    let code = r.as_ref().filter(|f| f.kind == ERROR && f.seq == seq).and_then(|f| f.json_payload()).and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_owned));
    c.result(code.as_deref() == Some("no_channel"), "request on an unopened channel -> ERROR no_channel", code.unwrap_or_default());
    let (seq, r, _) = c.request(PING, 0, b"{}".to_vec(), REPLY_TIMEOUT_MS);
    c.result(r.is_some_and(|f| f.kind == PONG && f.seq == seq), "PING -> PONG", "");

    // 4. Shutdown
    c.send(SHUTDOWN, 0, Vec::new());
    let end = Instant::now() + Duration::from_millis(1000);
    let mut exited = None;
    while Instant::now() < end {
        if let Some(e) = c.link.exited() {
            exited = Some(e);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    c.result(exited.is_some(), "exits within 1 s of SHUTDOWN", exited.unwrap_or_default());
    c.link.kill();

    if !c.logs.is_empty() {
        println!("--- plugin messages");
        for l in c.logs.iter().take(20) {
            println!("{l}");
        }
    }
    println!("--- {} failure(s)", c.failures);
    std::process::exit(if c.failures == 0 { 0 } else { 1 });
}
