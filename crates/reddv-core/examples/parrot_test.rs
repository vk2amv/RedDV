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

//! One short private call to the BrandMeister parrot (9990) and back.
//!
//! Usage: parrot_test DATA_DIR [--dry] [--ts2] [--duplex] [--wav OUT.wav]
//!
//! - Encodes ~1.2 s of a synthetic test signal with the configured AMBEserver.
//! - Builds header, 20 voice bursts and a terminator with dmr_coding (ETSI).
//! - --dry: validates every burst locally and stops (no network traffic to BM).
//! - --ts2: send on time slot 2 instead of 1.
//! - --duplex: sign in as a duplex hotspot.
//! - Otherwise: signs in, sends the call once, collects the echo from 9990,
//!   compares AMBE frames, decodes the echo to PCM, logs out.
//!
//! The destination is fixed to the parrot and cannot be changed.

use reddv_core::ambe::{self, Parser, Profile};
use reddv_core::dmr::{self, BurstKind, DmrClient, DmrEvent, DmrStatus, Dmrd, StationConfig};
use reddv_core::dmr_coding::{RxEvent, VoiceRx, VoiceTx};
use reddv_core::session::DataStore;
use reddv_core::net::Udp;
use std::time::{Duration, Instant};

const PARROT: u32 = 9990;
const VOICE_BURSTS: usize = 20;

fn vocoder_round(u: &Udp, p: &mut Parser, pkt: &[u8], want: u8) -> Option<Vec<u8>> {
    u.send(pkt);
    let end = Instant::now() + Duration::from_millis(1000);
    while Instant::now() < end {
        for d in u.recv_all() {
            for f in p.push(&d) {
                if f.kind == want {
                    return Some(f.payload);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

fn test_signal(n: usize) -> Vec<i16> {
    // Two-tone warble (600/900 Hz alternating every 200 ms), speech-like level.
    (0..n)
        .map(|i| {
            let f = if (i / 1600) % 2 == 0 { 600.0 } else { 900.0 };
            ((i as f64 * std::f64::consts::TAU * f / 8000.0).sin() * 6000.0) as i16
        })
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(a.get(1).expect("data dir"));
    let dry = a.iter().any(|x| x == "--dry");
    let slot: u8 = if a.iter().any(|x| x == "--ts2") { 2 } else { 1 };
    let wav = a.iter().position(|x| x == "--wav").and_then(|i| a.get(i + 1)).cloned();
    let cfg = DataStore::new(&dir, None).load_config();
    // Radio (subscriber) ID is the hotspot ID without its two-digit suffix when 9 digits long.
    let radio_id = if cfg.dmr_id > 99_999_999 { cfg.dmr_id / 100 } else { cfg.dmr_id };
    println!("callsign {} hotspot {} radio id {radio_id} -> private {PARROT}", cfg.my_call, cfg.dmr_id);

    // 1. Encode the test signal on the AMBEserver.
    let voc = Udp::open(&cfg.ambe_server_host, cfg.ambe_server_port).expect("vocoder socket");
    let mut vp = Parser::default();
    let ack = vocoder_round(&voc, &mut vp, &Profile::Dmr.packet(), ambe::TYPE_CONTROL).expect("profile ack");
    assert_eq!(ack.get(1), Some(&0), "vocoder rejected DMR profile");
    let pcm = test_signal(VOICE_BURSTS * 3 * 160);
    let mut frames: Vec<[u8; 9]> = Vec::new();
    for blk in pcm.chunks(160) {
        let mut payload = vec![0x00, 0xA0];
        for s in blk {
            payload.extend_from_slice(&s.to_be_bytes());
        }
        let enc = vocoder_round(&voc, &mut vp, &ambe::packet(ambe::TYPE_PCM, &payload), ambe::TYPE_VOICE).expect("encode");
        let mut f = [0u8; 9];
        f.copy_from_slice(&enc[2..11]);
        frames.push(f);
    }
    println!("encoded {} AMBE frames", frames.len());

    // 2. Build the call and validate locally.
    let mut tx = VoiceTx::new(radio_id, PARROT, true, 1);
    let stream: u32 = 0x5245_0000 | (std::process::id() & 0xFFFF);
    let mut seq = 0u8;
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut mk = |kind: BurstKind, burst: [u8; 33]| {
        let d = Dmrd { seq, src: radio_id, dst: PARROT, repeater: cfg.dmr_id, flags: kind.tx_flags_on(slot), stream, burst, hotspot_ber: None };
        seq = seq.wrapping_add(1);
        d.to_bytes()
    };
    for _ in 0..3 {
        packets.push(mk(BurstKind::Header, tx.header()));
    }
    for chunk in frames.chunks(3) {
        let (kind, burst) = tx.voice([chunk[0], chunk[1], chunk[2]]);
        packets.push(mk(kind, burst));
    }
    packets.push(mk(BurstKind::Terminator, tx.terminator()));
    let mut rx = VoiceRx::new();
    let mut ok = 0;
    for p in &packets {
        let d = Dmrd::parse(p).unwrap();
        let ev = rx.push(d.kind().unwrap(), &d.burst);
        let good = match &ev {
            RxEvent::Header(l) | RxEvent::Terminator(l) => l.lc.src == radio_id && l.lc.dst == PARROT && l.lc.private,
            RxEvent::Voice { embedded_lc, .. } => embedded_lc.as_ref().is_none_or(|l| l.dst == PARROT && l.private),
            RxEvent::Invalid => false,
        };
        ok += usize::from(good);
    }
    println!("local validation: {ok}/{} packets decode with src {radio_id} dst {PARROT} private", packets.len());
    println!("first header DMRD: {}", packets[0].iter().map(|b| format!("{b:02X}")).collect::<String>());
    assert_eq!(ok, packets.len(), "local validation failed; not transmitting");
    if dry {
        println!("dry run: nothing sent to BrandMeister");
        return;
    }

    // 3. Sign in.
    let net = Udp::open(&cfg.dmr_master, cfg.dmr_port).expect("master socket");
    let station = StationConfig {
        callsign: cfg.my_call.clone(),
        id: cfg.dmr_id,
        frequency_hz: cfg.frequency_hz(),
        latitude: cfg.latitude.clone(),
        longitude: cfg.longitude.clone(),
        height: cfg.height,
        location: cfg.location.clone(),
        description: cfg.description.clone(),
        url: cfg.url.clone(),
        software: format!("{}-AMBE3000R", env!("CARGO_PKG_VERSION")),
        client: reddv_core::dmr::platform_client(),
        duplex: a.iter().any(|x| x == "--duplex"),
    };
    let mut c = DmrClient::new(station, cfg.dmr_password.clone());
    let t0 = Instant::now();
    let now = || t0.elapsed().as_millis() as u64;
    let mut echo: Vec<Dmrd> = Vec::new();
    let mut logged_in = false;
    let pump = |c: &mut DmrClient, events: Vec<DmrEvent>, echo: &mut Vec<Dmrd>, logged_in: &mut bool| {
        for e in events {
            match e {
                DmrEvent::Send(p) => net.send(&p),
                DmrEvent::Status(s) => {
                    println!("{:>6} ms status: {}", now(), s.text());
                    *logged_in = s == DmrStatus::LoggedIn;
                }
                DmrEvent::Burst(d) if d.src == PARROT => echo.push(d),
                _ => {}
            }
        }
        let _ = c;
    };
    let ev = c.start(now());
    pump(&mut c, ev, &mut echo, &mut logged_in);
    let service = |c: &mut DmrClient, echo: &mut Vec<Dmrd>, logged_in: &mut bool| {
        let mut ev = Vec::new();
        for d in net.recv_all() {
            ev.extend(c.on_datagram(now(), &d));
        }
        ev.extend(c.tick(now()));
        pump(c, ev, echo, logged_in);
    };
    while !logged_in && now() < 10_000 {
        service(&mut c, &mut echo, &mut logged_in);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(logged_in, "sign-in failed");
    // Settle so the master has our configuration before the call.
    let settle = now() + 1500;
    while now() < settle {
        service(&mut c, &mut echo, &mut logged_in);
        std::thread::sleep(Duration::from_millis(10));
    }

    // 4. One call, paced at 60 ms per burst.
    println!("{:>6} ms sending {} packets to {PARROT}", now(), packets.len());
    let start = Instant::now();
    for (i, p) in packets.iter().enumerate() {
        let due = start + Duration::from_millis(60 * i as u64);
        while Instant::now() < due {
            service(&mut c, &mut echo, &mut logged_in);
            std::thread::sleep(Duration::from_millis(2));
        }
        net.send(p);
    }
    println!("{:>6} ms call sent; waiting for the echo", now());
    let end = now() + 8000;
    while now() < end {
        service(&mut c, &mut echo, &mut logged_in);
        if echo.iter().any(|d| d.kind() == Some(BurstKind::Terminator)) && now() + 500 < end {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    for e in c.stop() {
        if let DmrEvent::Send(p) = e {
            net.send(&p);
        }
    }
    println!("{:>6} ms logged out", now());

    // 5. Report.
    let mut flags: Vec<String> = echo.iter().map(|d| format!("{:02X}", d.flags)).collect();
    flags.dedup();
    println!("echo: {} packets from {PARROT} to {}; flags {}", echo.len(), echo.first().map(|d| d.dst).unwrap_or(0), flags.join(" "));
    let mut rx = VoiceRx::new();
    let mut got: Vec<[u8; 9]> = Vec::new();
    let mut lcs = Vec::new();
    for d in &echo {
        match d.kind().map(|k| rx.push(k, &d.burst)) {
            Some(RxEvent::Voice { frames, .. }) => got.extend(frames),
            Some(RxEvent::Header(l)) | Some(RxEvent::Terminator(l)) => lcs.push(format!("{:?} {}->{} private={}", l.kind, l.lc.src, l.lc.dst, l.lc.private)),
            Some(RxEvent::Invalid) => lcs.push("invalid".into()),
            None => lcs.push(format!("unknown flags {:02X}", d.flags)),
        }
    }
    println!("echo LC: {lcs:?}");
    let matched = got.iter().zip(&frames).filter(|(a, b)| a == b).count();
    println!("AMBE frames: sent {} received {} identical {}", frames.len(), got.len(), matched);
    if let Some(path) = wav {
        let mut pcm: Vec<i16> = Vec::new();
        for f in &got {
            let mut payload = vec![0x01, 0x48];
            payload.extend_from_slice(f);
            if let Some(p) = vocoder_round(&voc, &mut vp, &ambe::packet(ambe::TYPE_VOICE, &payload), ambe::TYPE_PCM) {
                pcm.extend(p[2..].chunks(2).map(|c| i16::from_be_bytes([c[0], c[1]])));
            }
        }
        let mut w = Vec::new();
        let len = (pcm.len() * 2) as u32;
        for part in [&b"RIFF"[..], &(36 + len).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes(), &8000u32.to_le_bytes(), &16000u32.to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &len.to_le_bytes()] {
            w.extend_from_slice(part);
        }
        for s in &pcm {
            w.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(&path, w).unwrap();
        println!("echo audio: {:.2} s -> {path}", pcm.len() as f64 / 8000.0);
    }
    let _ = dmr::DEFAULT_PORT;
}
