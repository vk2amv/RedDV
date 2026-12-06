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

//! Decode frames of a D-STAR AMBE voice bank through an AMBEserver and print
//! each 20 ms frame's level, to find where the words in a clip start and end.
//! Usage: cargo run -p reddv-core --example voice_levels -- HOST PORT FILE START END [WAV]
//! or, for the announcement RedDV plays: ... HOST PORT FILE linked "DCS001 B" [WAV]
use reddv_core::ambe::{self, Parser, Profile};
use reddv_core::net::Udp;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (host, port, file) = (&a[1], a[2].parse().unwrap(), &a[3]);
    let data = std::fs::read(file).unwrap();
    let (frames, start, end): (Vec<Vec<u8>>, usize, usize) = if a[4] == "linked" {
        let bank = reddv_core::announce::VoiceBank::parse(&data).expect("voice bank");
        let p: Vec<Vec<u8>> = bank.phrase(&reddv_core::announce::linked_key(&a[5])).iter().map(|f| f.to_vec()).collect();
        let n = p.len();
        (p, 0, n)
    } else {
        (data[4..].chunks_exact(9).map(<[u8]>::to_vec).collect(), a[4].parse().unwrap(), a[5].parse().unwrap())
    };
    let mut u = Udp::open(host, port).unwrap();
    let mut p = Parser::default();
    let wait = |u: &mut Udp, p: &mut Parser, pkt: &[u8]| {
        u.send(pkt);
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(500) {
            let f = p.push(&u.recv_all().concat());
            if !f.is_empty() {
                return f;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Vec::new()
    };
    wait(&mut u, &mut p, &Profile::DStar.packet());
    let mut pcm: Vec<i16> = Vec::new();
    for (i, frame) in frames.iter().enumerate().take(end).skip(start) {
        let mut payload = vec![0x01, 72];
        payload.extend_from_slice(frame);
        let got = wait(&mut u, &mut p, &ambe::packet(ambe::TYPE_VOICE, &payload));
        let s: Vec<i16> = got
            .iter()
            .filter(|f| f.kind == ambe::TYPE_PCM)
            .flat_map(|f| f.payload[2..].chunks(2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>())
            .collect();
        let rms = (s.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / s.len().max(1) as f64).sqrt();
        println!("{i:>5} {rms:>7.0} {}", "#".repeat((rms / 150.0) as usize));
        pcm.extend(s);
    }
    if let Some(w) = a.get(6) {
        let mut b = Vec::new();
        let n = (pcm.len() * 2) as u32;
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&[16, 0, 0, 0, 1, 0, 1, 0]);
        b.extend_from_slice(&8000u32.to_le_bytes());
        b.extend_from_slice(&16000u32.to_le_bytes());
        b.extend_from_slice(&[2, 0, 16, 0]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&n.to_le_bytes());
        pcm.iter().for_each(|x| b.extend_from_slice(&x.to_le_bytes()));
        std::fs::write(w, b).unwrap();
    }
}
