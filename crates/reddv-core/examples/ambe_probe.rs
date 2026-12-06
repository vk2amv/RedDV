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

//! Probe an AMBEserver: identity, keepalive, each codec profile, and a
//! PCM -> AMBE -> PCM round trip with a 1 kHz tone.
//! Usage: cargo run -p reddv-core --example ambe_probe -- HOST PORT
//!        cargo run -p reddv-core --example ambe_probe -- --serial PATH [BAUD]
//! With --serial the chip is reset first (as on device-on) and one extra
//! profile is tried: rate index 34 (2450 bps, no FEC).
use reddv_core::ambe::{self, Control, Frame, Parser, Profile};
use reddv_core::net::Udp;
use reddv_core::serial::{LineSetup, Serial};
use reddv_core::transport::DevicePort;
use std::time::{Duration, Instant};

enum Link {
    Udp(Udp),
    Serial(Serial),
}

impl Link {
    fn send(&mut self, d: &[u8]) {
        match self {
            Link::Udp(u) => u.send(d),
            Link::Serial(s) => s.write(0, d),
        }
    }
    fn recv(&mut self) -> Vec<u8> {
        match self {
            Link::Udp(u) => u.recv_all().concat(),
            Link::Serial(s) => s.read(0),
        }
    }
}

fn exchange(u: &mut Link, p: &mut Parser, pkt: &[u8], wait_ms: u64) -> Vec<Frame> {
    u.send(pkt);
    let end = Instant::now() + Duration::from_millis(wait_ms);
    let mut out = Vec::new();
    while Instant::now() < end {
        out.extend(p.push(&u.recv()));
        if !out.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    out
}

fn pcm_packet(samples: &[i16]) -> Vec<u8> {
    let mut payload = vec![0x00, 0xA0];
    for s in samples {
        payload.extend_from_slice(&s.to_be_bytes());
    }
    ambe::packet(ambe::TYPE_PCM, &payload)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let serial = a.get(1).map(String::as_str) == Some("--serial");
    let mut u = if serial {
        let baud = a.get(3).and_then(|b| b.parse().ok()).unwrap_or(460_800);
        Link::Serial(Serial::open(&a[2], baud, LineSetup::Ambe).expect("serial port"))
    } else {
        let host = a.get(1).map(String::as_str).unwrap_or("127.0.0.1");
        let port: u16 = a.get(2).and_then(|p| p.parse().ok()).unwrap_or(2460);
        Link::Udp(Udp::open(host, port).expect("socket"))
    };
    let u = &mut u;
    let mut p = Parser::default();
    if serial {
        let r = exchange(u, &mut p, &ambe::packet(ambe::TYPE_CONTROL, &[0x33]), 1500);
        println!("reset      {:?}", r.iter().map(|f| (f.kind, f.payload.clone())).collect::<Vec<_>>());
    }
    for (name, pkt) in [("product", ambe::product_id_request()), ("version", ambe::version_request()), ("keepalive", ambe::keepalive_request())] {
        let t = Instant::now();
        let r = exchange(u, &mut p, &pkt, 1000);
        println!("{name:10} {:>4} ms  {:?}", t.elapsed().as_millis(), r.iter().map(|f| f.control()).collect::<Vec<_>>());
    }
    let tone: Vec<i16> = (0..160 * 10).map(|i| ((i as f64 * 2.0 * std::f64::consts::PI * 1000.0 / 8000.0).sin() * 8000.0) as i16).collect();
    let extra = [
        ("RateT34", ambe::packet(ambe::TYPE_CONTROL, &[ambe::FIELD_RATE_T, 34])),
    ];
    let mut profiles: Vec<(String, Vec<u8>)> =
        [Profile::Dmr, Profile::FusionNxdn, Profile::DStar].iter().map(|p| (format!("{p:?}"), p.packet())).collect();
    profiles.extend(extra.iter().map(|(n, p)| (n.to_string(), p.clone())));
    for (prof, pkt) in profiles {
        let r = exchange(u, &mut p, &pkt, 1000);
        let ack = r.iter().find_map(|f| match f.control() { Some(Control::RateAck(s)) => Some(s), _ => None });
        print!("{prof:10} ack={ack:?}");
        if ack != Some(0) { println!(); continue; }
        let mut encoded = Vec::new();
        for blk in tone.chunks(160) {
            for f in exchange(u, &mut p, &pcm_packet(blk), 1000) {
                if f.kind == ambe::TYPE_VOICE { encoded.push(f.payload); }
            }
        }
        let mut decoded: Vec<i16> = Vec::new();
        for e in &encoded {
            for f in exchange(u, &mut p, &ambe::packet(ambe::TYPE_VOICE, e), 1000) {
                if f.kind == ambe::TYPE_PCM {
                    decoded.extend(f.payload[2..].chunks(2).map(|c| i16::from_be_bytes([c[0], c[1]])));
                }
            }
        }
        // Energy at 1 kHz vs total (Goertzel) on the second half (codec warm-up).
        let half = &decoded[decoded.len() / 2..];
        let (mut s1, mut s2) = (0f64, 0f64);
        let k = 2.0 * (2.0 * std::f64::consts::PI * 1000.0 / 8000.0).cos();
        for &x in half { let s0 = x as f64 + k * s1 - s2; s2 = s1; s1 = s0; }
        let tone_pow = s1 * s1 + s2 * s2 - k * s1 * s2;
        let total: f64 = half.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() * half.len() as f64 / 2.0;
        let peak = decoded.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
        println!("  encoded {} frames (payload {} bytes, first {:02X?}), decoded {} samples, peak {peak}, 1kHz share {:.2}",
            encoded.len(), encoded.first().map(|e| e.len()).unwrap_or(0), encoded.first().map(|e| e[..e.len().min(11)].to_vec()), decoded.len(), tone_pow / total.max(1.0));
    }
}
