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

//! `--proxy HOST:PORT`: a real vocoder behind the plugin protocol, forwarding
//! to an AMBEserver (or anything speaking AMBE-3000 packets over UDP). Used to
//! check `plugin_check` against real audio and as an example of a plugin
//! offering several codecs.
use reddv_core::ambe::{self, Control, Parser, Profile};
use reddv_core::plugin::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub struct Proxy {
    udp: reddv_core::net::Udp,
    parser: Parser,
    current: Option<Profile>,
    codecs: Vec<&'static str>,
    channels: BTreeMap<u16, &'static str>,
}

fn profile(codec: &str) -> Option<(Profile, &'static str)> {
    Some(match codec {
        "ambe-dstar" => (Profile::DStar, "ambe-dstar"),
        "ambe2-dmr" => (Profile::Dmr, "ambe2-dmr"),
        "ambe2-2450" => (Profile::FusionNxdn, "ambe2-2450"),
        _ => return None,
    })
}

impl Proxy {
    /// Connect and keep the codecs whose profile the server accepts.
    pub fn connect(target: &str) -> Result<Proxy, String> {
        let (h, p) = target.rsplit_once(':').ok_or("expected HOST:PORT")?;
        let udp = reddv_core::net::Udp::open(h, p.parse().map_err(|_| "bad port")?)?;
        let mut px = Proxy { udp, parser: Parser::default(), current: None, codecs: Vec::new(), channels: BTreeMap::new() };
        for id in ["ambe-dstar", "ambe2-dmr", "ambe2-2450"] {
            let (prof, id) = profile(id).unwrap();
            if px.select(prof) {
                px.codecs.push(id);
            }
        }
        if px.codecs.is_empty() {
            return Err(format!("{target} accepted no codec profile"));
        }
        Ok(px)
    }

    fn exchange(&mut self, pkt: &[u8]) -> Vec<ambe::Frame> {
        self.udp.send(pkt);
        let end = Instant::now() + Duration::from_millis(500);
        let mut out = Vec::new();
        while out.is_empty() && Instant::now() < end {
            for d in self.udp.recv_all() {
                out.extend(self.parser.push(&d));
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        out
    }

    fn select(&mut self, p: Profile) -> bool {
        if self.current == Some(p) {
            return true;
        }
        let ok = self.exchange(&p.packet()).iter().any(|f| f.control() == Some(Control::RateAck(0)));
        self.current = ok.then_some(p);
        ok
    }

    fn err(f: &Frame, code: &str, msg: &str) -> Frame {
        Frame::json(ERROR, f.channel, f.seq, &json!({ "code": code, "message": msg }))
    }

    pub fn handle(&mut self, f: &Frame) -> Option<Vec<Frame>> {
        let reply = |kind: u8, payload: Vec<u8>| Frame::new(kind, f.channel, f.seq, payload);
        let out = match f.kind {
            HELLO => {
                let codecs: Vec<Value> = self.codecs.iter().map(|c| json!({ "id": c, "encode": true, "decode": true })).collect();
                Frame::json(HELLO_ACK, 0, f.seq, &json!({
                    "protocol": PROTOCOL_VERSION, "name": "AMBEserver proxy (RedDV test plugin)",
                    "version": reddv_core::session::VERSION, "vendor": "RedDV", "license": "RedDV",
                    "source": "", "maxChannels": 8, "codecs": codecs,
                }))
            }
            OPEN => {
                let v = f.json_payload().unwrap_or_default();
                let codec = v.get("codec").and_then(Value::as_str).unwrap_or("");
                match self.codecs.iter().find(|c| **c == codec) {
                    Some(c) => {
                        self.channels.insert(f.channel, c);
                        let n = codec_info(c).map(|i| i.frame_bytes).unwrap_or(9);
                        Frame::json(OPENED, f.channel, f.seq, &json!({ "codec": c, "frameBytes": n, "frameMs": 20 }))
                    }
                    None => Self::err(f, "unsupported_codec", "not offered"),
                }
            }
            CLOSE => match self.channels.remove(&f.channel) {
                Some(_) => reply(CLOSED, Vec::new()),
                None => Self::err(f, "no_channel", "channel not open"),
            },
            RESET => match self.channels.get(&f.channel) {
                Some(_) => reply(RESET_DONE, Vec::new()),
                None => Self::err(f, "no_channel", "channel not open"),
            },
            ENCODE | DECODE => {
                let Some(codec) = self.channels.get(&f.channel).copied() else {
                    return Some(vec![Self::err(f, "no_channel", "channel not open")]);
                };
                let (prof, _) = profile(codec).unwrap();
                if !self.select(prof) {
                    return Some(vec![Self::err(f, "internal", "vocoder refused the profile")]);
                }
                let bytes = codec_info(codec).map(|i| i.frame_bytes).unwrap_or(9);
                if f.kind == ENCODE {
                    let Some(pcm) = bytes_to_pcm(&f.payload) else { return Some(vec![Self::err(f, "bad_payload", "expected 320 bytes")]) };
                    let mut p = vec![0x00, 0xA0];
                    pcm.iter().for_each(|s| p.extend_from_slice(&s.to_be_bytes()));
                    match self.exchange(&ambe::packet(ambe::TYPE_PCM, &p)).into_iter().find(|x| x.kind == ambe::TYPE_VOICE) {
                        Some(v) if v.payload.len() >= 2 + bytes => reply(ENCODED, v.payload[2..2 + bytes].to_vec()),
                        _ => Self::err(f, "internal", "no reply from the vocoder"),
                    }
                } else {
                    if f.payload.len() != 1 + bytes {
                        return Some(vec![Self::err(f, "bad_payload", "wrong frame size")]);
                    }
                    let frame = if f.payload[0] & 1 != 0 { vec![0u8; bytes] } else { f.payload[1..].to_vec() };
                    let bits = if bytes == 7 { 49 } else { (bytes * 8) as u8 };
                    let mut p = vec![0x01, bits];
                    p.extend_from_slice(&frame);
                    match self.exchange(&ambe::packet(ambe::TYPE_VOICE, &p)).into_iter().find(|x| x.kind == ambe::TYPE_PCM && x.payload.len() >= 322) {
                        Some(v) => {
                            let pcm: Vec<i16> = v.payload[2..322].chunks(2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect();
                            reply(DECODED, pcm_to_bytes(&pcm))
                        }
                        None => Self::err(f, "internal", "no reply from the vocoder"),
                    }
                }
            }
            PING => Frame::json(PONG, 0, f.seq, &json!({ "channels": self.channels.len() })),
            SHUTDOWN => return None,
            _ => Self::err(f, "unsupported", "unknown message type"),
        };
        Some(vec![out])
    }
}
