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

//! Drive a real Session headlessly and print every visible state change.
//! Usage: session_run DATA_DIR SECONDS [dmr]
use reddv_core::model::Mode;
use reddv_core::session::{Command, DataStore, Session, SystemClock};
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = a.get(1).expect("data dir");
    let secs: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let want_dmr = a.iter().any(|x| x == "dmr");
    let mut s = Session::new(DataStore::new(dir, None), Box::new(SystemClock));
    let t0 = Instant::now();
    let now = || t0.elapsed().as_millis() as u64;
    let mut last = String::new();
    let mut print = |s: &Session, now: u64| {
        let n = s.snapshot();
        let line = format!(
            "status=[{}] fw=[{} {}] codecs={:?} dmr=[{:?} {}] master=[{}] act={:?} st=[{} {} {} rxslot={:?}]",
            n.general_status, n.firmware, n.firmware_detail,
            n.codecs.iter().map(|c| (c.label, c.accepted)).collect::<Vec<_>>(),
            n.tiles[0].state, n.tiles[0].status, n.master, n.activity, n.station.call, n.station.destination, n.station.mode, n.rx_slot
        );
        if line != last { println!("{:>6} ms {line}", now); last = line; }
    };
    if let Err(e) = s.command(Command::SetSerial { on: true }, now()) { println!("serial: {e}"); }
    let mut dmr_sent = false;
    // --parrot: one private call to 9990 (1.2 s tone) once logged in, through the Session TX path.
    let parrot = a.iter().any(|x| x == "--parrot");
    let mut parrot_state = 0u8; // 0 wait, 1 transmitting, 2 done
    let mut parrot_start = 0u64;
    let wav = a.iter().position(|x| x == "--wav").and_then(|i| a.get(i + 1)).cloned();
    let mut pcm: Vec<i16> = Vec::new();
    while t0.elapsed() < Duration::from_secs(secs) {
        s.tick(now());
        if want_dmr && !dmr_sent && s.snapshot().device_detected {
            dmr_sent = true;
            if let Err(e) = s.command(Command::SetProtocol { mode: Mode::Dmr, on: true }, now()) { println!("dmr: {e}"); }
        }
        if parrot && parrot_state == 0 && s.snapshot().tiles[0].status == "Connected to master" && now() > 3000 {
            s.command(Command::SetDial { text: "9990".into() }, now()).unwrap();
            s.command(Command::SetCallType { call_type: reddv_core::model::CallType::Private }, now()).unwrap();
            s.command(Command::SetPtt { on: true }, now()).unwrap();
            parrot_state = 1;
            parrot_start = now();
            println!("{:>6} ms PTT on -> 9990", now());
        }
        if parrot_state == 1 {
            let n = (now() - parrot_start) / 20;
            let block: [i16; 160] = std::array::from_fn(|i| {
                let t = (n as usize * 160 + i) as f64 / 8000.0;
                ((t * std::f64::consts::TAU * if (n / 10).is_multiple_of(2) { 600.0 } else { 900.0 }).sin() * 6000.0) as i16
            });
            s.feed_mic(now(), &block);
            if now() - parrot_start >= 1200 {
                s.command(Command::SetPtt { on: false }, now()).unwrap();
                parrot_state = 2;
                println!("{:>6} ms PTT off", now());
            }
        }
        print(&s, now());
        for b in s.take_pcm() { pcm.extend_from_slice(&b); }
        std::thread::sleep(Duration::from_millis(20));
    }
    s.shutdown(now());
    print(&s, now());
    println!("shutdown sent; decoded {:.1} s of audio, peak {}", pcm.len() as f64 / 8000.0, pcm.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0));
    if let Some(path) = wav {
        let mut f = Vec::new();
        let data_len = (pcm.len() * 2) as u32;
        f.extend_from_slice(b"RIFF"); f.extend_from_slice(&(36 + data_len).to_le_bytes());
        f.extend_from_slice(b"WAVEfmt "); f.extend_from_slice(&16u32.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes()); f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&8000u32.to_le_bytes()); f.extend_from_slice(&16000u32.to_le_bytes());
        f.extend_from_slice(&2u16.to_le_bytes()); f.extend_from_slice(&16u16.to_le_bytes());
        f.extend_from_slice(b"data"); f.extend_from_slice(&data_len.to_le_bytes());
        for x in &pcm { f.extend_from_slice(&x.to_le_bytes()); }
        std::fs::write(&path, f).unwrap();
        println!("wrote {path}");
    }
}
