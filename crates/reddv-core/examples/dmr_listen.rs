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

//! Sign in to the configured DMR master and log each received call's
//! header and terminator with its flags byte and slot. Receive only: this
//! example never sends voice.
//! Usage: cargo run -p reddv-core --example dmr_listen -- DATA_DIR SECONDS
use reddv_core::dmr::{BurstKind, DmrClient, DmrEvent, StationConfig};
use reddv_core::session::DataStore;
use reddv_core::net::Udp;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = a.get(1).expect("data dir");
    let secs: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(30);
    let cfg = DataStore::new(dir, None).load_config();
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
        software: "0.1.0-probe".into(),
        client: reddv_core::dmr::platform_client(),
        duplex: false,
    };
    let udp = Udp::open(&cfg.dmr_master, cfg.dmr_port).expect("socket");
    let mut c = DmrClient::new(station, cfg.dmr_password.clone());
    let t0 = Instant::now();
    let now = || t0.elapsed().as_millis() as u64;
    let mut evs = c.start(now());
    let mut counts = std::collections::BTreeMap::<u8, u32>::new();
    while t0.elapsed() < Duration::from_secs(secs) {
        for d in udp.recv_all() {
            evs.extend(c.on_datagram(now(), &d));
        }
        evs.extend(c.tick(now()));
        for e in evs.drain(..) {
            match e {
                DmrEvent::Send(p) => udp.send(&p),
                DmrEvent::Status(s) => println!("{:>6} ms status {s:?}", now()),
                DmrEvent::Burst(b) => {
                    *counts.entry(b.flags).or_default() += 1;
                    if matches!(b.kind(), Some(BurstKind::Header) | Some(BurstKind::Terminator)) || b.kind().is_none() {
                        println!(
                            "{:>6} ms {:?} flags={:02X} slot={} {} src={} dst={} stream={:08X}",
                            now(), b.kind(), b.flags, if b.flags & 0x80 != 0 { 2 } else { 1 },
                            if b.flags & 0x40 != 0 { "private" } else { "group" }, b.src, b.dst, b.stream
                        );
                    }
                }
                DmrEvent::Reopen => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for e in c.stop() {
        if let DmrEvent::Send(p) = e {
            udp.send(&p);
        }
    }
    println!("flag counts: {:02X?}", counts);
}
