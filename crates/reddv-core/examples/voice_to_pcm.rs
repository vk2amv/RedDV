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

//! Development tool: decode the D-STAR AMBE prompt bank (`assets/voice/en_gb.ambe`)
//! once through a hardware vocoder and write the clips RedDV announces with
//! as PCM (`assets/voice/en_gb.pcm`), so announcements play in
//! every mode without a vocoder.
//! Usage: cargo run -p reddv-core --example voice_to_pcm -- --serial PATH [BAUD] IN.ambe OUT.pcm
//!        cargo run -p reddv-core --example voice_to_pcm -- HOST PORT IN.ambe OUT.pcm
//! The whole bank is decoded in order (the codec carries state from frame to
//! frame), then only the clips are kept (or everything, for an OUT ending in `.raw`).
use reddv_core::ambe::{self, Parser, Profile};
use reddv_core::announce;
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

/// Send a packet and wait for the first reply of `kind`.
fn exchange(u: &mut Link, p: &mut Parser, pkt: &[u8], kind: u8) -> Option<ambe::Frame> {
    u.send(pkt);
    let end = Instant::now() + Duration::from_millis(2_000);
    while Instant::now() < end {
        if let Some(f) = p.push(&u.recv()).into_iter().find(|f| f.kind == kind) {
            return Some(f);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    None
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let serial = a.get(1).map(String::as_str) == Some("--serial");
    let (mut u, rest) = if serial {
        let (baud, rest) = match a.get(3).and_then(|b| b.parse().ok()) {
            Some(b) => (b, 4),
            None => (460_800, 3),
        };
        (Link::Serial(Serial::open(&a[2], baud, LineSetup::Ambe).expect("serial port")), rest)
    } else {
        (Link::Udp(Udp::open(&a[1], a[2].parse().expect("port")).expect("socket")), 3)
    };
    let (input, output) = (&a[rest], &a[rest + 1]);
    let bank = std::fs::read(input).expect("read bank");
    let frames: Vec<&[u8]> = bank.strip_prefix(b"AMBE").expect("AMBE marker").chunks_exact(9).collect();
    let mut p = Parser::default();
    if serial {
        exchange(&mut u, &mut p, &ambe::reset_request(), ambe::TYPE_CONTROL).expect("reset");
    }
    let ack = exchange(&mut u, &mut p, &Profile::DStar.packet(), ambe::TYPE_CONTROL).expect("profile");
    assert_eq!(ack.control(), Some(ambe::Control::RateAck(0)), "D-STAR profile refused");
    let mut pcm: Vec<i16> = Vec::with_capacity(frames.len() * 160);
    for (i, f) in frames.iter().enumerate() {
        let mut payload = vec![0x01, 72];
        payload.extend_from_slice(f);
        let r = exchange(&mut u, &mut p, &ambe::packet(ambe::TYPE_VOICE, &payload), ambe::TYPE_PCM).unwrap_or_else(|| panic!("no PCM for frame {i}"));
        let samples: Vec<i16> = r.payload[2..].chunks_exact(2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect();
        assert_eq!(samples.len(), 160, "frame {i}");
        pcm.extend(samples);
    }
    // OUT ending in `.raw`: the whole decoded bank as s16le, for a bank whose
    // clip ranges differ from `CLIPS` (trying another voice).
    let out = if output.ends_with(".raw") {
        pcm.iter().flat_map(|x| x.to_le_bytes()).collect()
    } else {
        announce::pcm_bank_from_decoded(&pcm)
    };
    std::fs::write(output, &out).expect("write");
    let peak = pcm.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
    println!("decoded {} frames (peak {peak}); wrote {} bytes to {output}", frames.len(), out.len());
}
