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

//! Link to a P25 reflector and log what arrives: every datagram's first byte
//! and length, and each call's source, destination and frame count. Receive
//! only: it sends polls and the final unlink, never voice. Use it to confirm
//! the record layouts in `p25.rs` against a real reflector.
//!
//! Usage: cargo run -p reddv-core --example p25_listen -- HOST PORT CALLSIGN [SECONDS]
use reddv_core::net::Udp;
use reddv_core::p25::{P25Client, P25Event};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (host, port, call) = (a.get(1).expect("HOST"), a.get(2).and_then(|p| p.parse().ok()).expect("PORT"), a.get(3).expect("CALLSIGN"));
    let secs: u64 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(60);
    let mut udp = Udp::open(host, port).expect("socket");
    // The local ID only gates linking; nothing is transmitted with it.
    let mut c = P25Client::new(call, 1, 0);
    let t0 = Instant::now();
    let now = || t0.elapsed().as_millis() as u64;
    let mut evs = c.start(now());
    let mut shapes = BTreeMap::<(u8, usize), u32>::new();
    let mut frames = 0;
    while t0.elapsed() < Duration::from_secs(secs) {
        for d in udp.recv_all() {
            *shapes.entry((d[0], d.len())).or_default() += 1;
            if matches!(d[0], 0x64..=0x66) {
                println!("  {:02X}: {}", d[0], d.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "));
            }
            evs.extend(c.on_datagram(now(), &d));
        }
        evs.extend(c.tick(now()));
        for e in evs.drain(..) {
            match e {
                P25Event::Send(p) => udp.send(&p),
                P25Event::Reopen => udp.reopen(),
                P25Event::Status(s) => println!("{:>6} ms  {}", now(), s.text()),
                P25Event::Header { src, dst, group } => {
                    frames = 0;
                    println!("{:>6} ms  call from {src} to {} {dst}", now(), if group { "TG" } else { "ID" });
                }
                P25Event::Voice { .. } => frames += 1,
                P25Event::End => println!("{:>6} ms  end, {frames} IMBE frames", now()),
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for e in c.stop() {
        if let P25Event::Send(p) = e {
            udp.send(&p);
        }
    }
    println!("datagrams by (first byte, length):");
    for ((k, n), count) in shapes {
        println!("  {k:02X} len {n:>3}: {count}");
    }
}
