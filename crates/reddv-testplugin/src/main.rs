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

//! RedDV test plugin: speaks the whole plugin protocol (docs/PLUGIN-PROTOCOL.md)
//! over stdin/stdout with a stand-in codec. It is NOT a vocoder: encoding
//! returns a frame counter and decoding returns a 1 kHz test tone.
//!
//!   reddv-testplugin --reddv-plugin [--codecs id,id] [--delay-ms N]
//!   reddv-testplugin --reddv-plugin --proxy HOST:PORT   (real audio via an AMBEserver)
//!
//! By default it offers only `x-reddv-test`, so it can never be picked for
//! real audio by accident. `--codecs` advertises other ids for development.
mod proxy;

use reddv_core::plugin::testing::FakeVocoder;
use reddv_core::plugin::{Frame, FrameReader, LOG};
use std::io::{Read, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--reddv-plugin") {
        eprintln!("This is a RedDV plugin. RedDV starts it; run it with --reddv-plugin to speak the protocol.");
        std::process::exit(2);
    }
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let codecs: Vec<String> = value("--codecs").map(|c| c.split(',').map(|s| s.trim().to_owned()).collect()).unwrap_or_else(|| vec!["x-reddv-test".into()]);
    let delay = value("--delay-ms").and_then(|d| d.parse::<u64>().ok()).unwrap_or(0);
    let refs: Vec<&str> = codecs.iter().map(String::as_str).collect();
    let mut fake = FakeVocoder::new(&refs);
    let mut proxy = match value("--proxy") {
        Some(t) => match proxy::Proxy::connect(&t) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("proxy: {e}");
                std::process::exit(1);
            }
        },
        None => None,
    };
    let mut reader = FrameReader::default();
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    eprintln!("reddv-testplugin started, codecs: {}", codecs.join(", "));
    let mut buf = [0u8; 8192];
    let mut greeted = false;
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) | Err(_) => return, // end of input: exit
            Ok(n) => n,
        };
        let frames = match reader.push(&buf[..n]) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("protocol error: {e}");
                std::process::exit(1);
            }
        };
        for f in frames {
            if delay > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            let handled = match proxy.as_mut() {
                Some(p) => p.handle(&f),
                None => fake.handle(&f),
            };
            let Some(replies) = handled else { return };
            for r in replies {
                let _ = out.write_all(&r.to_bytes());
            }
            if !greeted {
                greeted = true;
                let msg = if proxy.is_some() { "Proxying to an AMBEserver" } else { "Test plugin: not a real vocoder" };
                let note = Frame::json(LOG, 0, 0, &serde_json::json!({ "level": "info", "message": msg }));
                let _ = out.write_all(&note.to_bytes());
            }
            let _ = out.flush();
        }
    }
}
