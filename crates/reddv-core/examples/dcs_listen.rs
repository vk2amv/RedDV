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

//! Link to a DCS reflector and log everything it sends: each datagram's
//! length and leading bytes, and each received stream's header and frame
//! count. Receive only: it sends the login, poll replies and the final
//! unlink, never voice. Use it to see what a reflector sends right after
//! linking (for example a "linked" announcement).
//!
//! Usage: cargo run -p reddv-core --example dcs_listen -- HOST CALLSIGN LOCAL_MODULE REFLECTOR MODULE [SECONDS]
//! e.g.   dcs_listen dcs001.xreflector.net VK2AMV D DCS001 B 30
use reddv_core::dstar::{DStarClient, DStarEvent, Protocol, DCS_PORT};
use reddv_core::net::Udp;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize, what: &str| a.get(i).unwrap_or_else(|| panic!("missing {what}")).clone();
    let (host, call, local, refl, module) = (arg(1, "HOST"), arg(2, "CALLSIGN"), arg(3, "LOCAL_MODULE"), arg(4, "REFLECTOR"), arg(5, "MODULE"));
    let secs: u64 = a.get(6).and_then(|s| s.parse().ok()).unwrap_or(30);
    let ch = |s: &str| s.chars().next().unwrap().to_ascii_uppercase();
    let mut udp = Udp::open(&host, DCS_PORT).expect("socket");
    let mut c = DStarClient::new(Protocol::Dcs, &call, ch(&local), &refl.to_ascii_uppercase(), ch(&module));
    let t0 = Instant::now();
    let now = || t0.elapsed().as_millis() as u64;
    let mut evs = c.start(now());
    let mut shapes = BTreeMap::<(String, usize), u32>::new();
    let mut frames = 0;
    let mut logged = 0;
    while t0.elapsed() < Duration::from_secs(secs) {
        for d in udp.recv_all() {
            let tag: String = d.iter().take(4).map(|&b| if b.is_ascii_graphic() { b as char } else { '.' }).collect();
            *shapes.entry((tag, d.len())).or_default() += 1;
            // Print the first datagrams in full, then only unusual ones.
            if logged < 12 || (d.len() != 100 && d.len() != 22) {
                logged += 1;
                let text: String = d.iter().take(64).map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' }).collect();
                println!("{:>6} ms  rx {:>3} bytes  {text}", now(), d.len());
            }
            evs.extend(c.on_datagram(now(), &d));
        }
        evs.extend(c.tick(now()));
        for e in evs.drain(..) {
            match e {
                DStarEvent::Send(p) => udp.send(&p),
                DStarEvent::Reopen => udp.reopen(),
                DStarEvent::Status(s) => println!("{:>6} ms  {s:?}", now()),
                DStarEvent::Header { header: h, .. } => {
                    frames = 0;
                    println!("{:>6} ms  stream MY {:?}/{:?} UR {:?} RPT1 {:?} RPT2 {:?}", now(), h.my, h.my_suffix, h.your, h.rpt1, h.rpt2);
                }
                DStarEvent::Voice { .. } => frames += 1,
                DStarEvent::Text(t) => println!("{:>6} ms  text {t:?}", now()),
                DStarEvent::End { .. } => println!("{:>6} ms  end, {frames} frames", now()),
                #[allow(unreachable_patterns)]
                other => println!("{:>6} ms  {other:?}", now()),
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for e in c.stop() {
        if let DStarEvent::Send(p) = e {
            udp.send(&p);
        }
    }
    println!("datagrams by (first 4 bytes, length):");
    for ((k, n), count) in shapes {
        println!("  {k:<4} len {n:>3}: {count}");
    }
}
