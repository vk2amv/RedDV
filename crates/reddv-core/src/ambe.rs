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

//! AMBE-3000/3003 packet framing.
//!
//! Packet: `61`, 16-bit big-endian payload size, type byte, payload.
//! Type 0 is control, 1 encoded voice, 2 PCM. Serial and AMBEserver UDP input
//! feed the same stream parser.

pub const START: u8 = 0x61;
pub const TYPE_CONTROL: u8 = 0;
pub const TYPE_VOICE: u8 = 1;
pub const TYPE_PCM: u8 = 2;

pub const FIELD_PRODUCT_ID: u8 = 0x30;
pub const FIELD_VERSION: u8 = 0x31;
pub const FIELD_RESET: u8 = 0x33;
pub const FIELD_CONFIG_STATUS: u8 = 0x36;
pub const FIELD_READ_PINS: u8 = 0x37;
pub const FIELD_RATE_PARAMS: u8 = 0x0A;
pub const FIELD_RATE_T: u8 = 0x09;

/// Largest payload accepted by the parser (331 bytes); longer packets are
/// rejected.
pub const MAX_PAYLOAD: usize = 331 - 4;

pub fn packet(kind: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u16;
    let mut out = Vec::with_capacity(4 + payload.len());
    out.push(START);
    out.extend_from_slice(&len.to_be_bytes());
    out.push(kind);
    out.extend_from_slice(payload);
    out
}

pub fn control(payload: &[u8]) -> Vec<u8> {
    packet(TYPE_CONTROL, payload)
}

pub fn product_id_request() -> Vec<u8> {
    control(&[FIELD_PRODUCT_ID])
}
pub fn version_request() -> Vec<u8> {
    control(&[FIELD_VERSION])
}
pub fn reset_request() -> Vec<u8> {
    control(&[FIELD_RESET])
}
/// Configuration status query; used as the keepalive ("PIN1").
pub fn keepalive_request() -> Vec<u8> {
    control(&[FIELD_CONFIG_STATUS])
}
pub fn read_pins_request() -> Vec<u8> {
    control(&[FIELD_READ_PINS])
}
pub fn disable_parity() -> Vec<u8> {
    control(&[0x3F, 0x00, 0x2F, 0x14])
}
pub fn packet_mode() -> Vec<u8> {
    control(&[0x34, 0x05, 0x00, 0x00, 0x07, 0x00, 0x10])
}
pub fn noise_cancellation(on: bool) -> Vec<u8> {
    control(if on { &[0x05, 0x10, 0x40] } else { &[0x05, 0x00, 0x00] })
}
pub fn gains(mic: i8, spk: i8) -> Vec<u8> {
    control(&[0x4B, mic as u8, spk as u8])
}

/// Codec profiles. NXDN shares the Fusion profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Profile {
    DStar,
    Dmr,
    FusionNxdn,
}

impl Profile {
    pub fn packet(self) -> Vec<u8> {
        let tail: [u8; 12] = match self {
            Profile::DStar => [0x01, 0x30, 0x07, 0x63, 0x40, 0, 0, 0, 0, 0, 0, 0x48],
            Profile::Dmr => [0x04, 0x31, 0x07, 0x54, 0x24, 0, 0, 0, 0, 0, 0x6F, 0x48],
            Profile::FusionNxdn => [0x04, 0x31, 0x07, 0x54, 0, 0, 0, 0, 0, 0, 0x70, 0x31],
        };
        let mut p = vec![FIELD_RATE_PARAMS];
        p.extend_from_slice(&tail);
        control(&p)
    }

    /// The chip profile for a mode; P25 (IMBE) has none.
    pub fn for_mode(mode: crate::model::Mode) -> Option<Profile> {
        use crate::model::Mode::*;
        match mode {
            Dmr => Some(Profile::Dmr),
            DStar => Some(Profile::DStar),
            Fusion | Nxdn => Some(Profile::FusionNxdn),
            P25 | M17 | Analog => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub payload: Vec<u8>,
}

/// Decoded control responses the session cares about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    ProductId(String),
    Version(String),
    ConfigStatus,
    Pins,
    /// Rate-parameter acknowledgement; status 0 is success.
    RateAck(u8),
    Other(u8),
}

impl Frame {
    pub fn control(&self) -> Option<Control> {
        if self.kind != TYPE_CONTROL || self.payload.is_empty() {
            return None;
        }
        let field = self.payload[0];
        Some(match field {
            FIELD_PRODUCT_ID => Control::ProductId(text_field(&self.payload)),
            FIELD_VERSION => Control::Version(text_field(&self.payload)),
            FIELD_CONFIG_STATUS => Control::ConfigStatus,
            FIELD_READ_PINS => Control::Pins,
            FIELD_RATE_PARAMS | FIELD_RATE_T if self.payload.len() >= 2 => Control::RateAck(self.payload[1]),
            other => Control::Other(other),
        })
    }
}

/// Text after the field byte, dropping the final (terminator) byte.
fn text_field(payload: &[u8]) -> String {
    if payload.len() < 2 {
        return String::new();
    }
    let body = &payload[1..payload.len() - 1];
    String::from_utf8_lossy(body).trim_end_matches('\0').trim().to_owned()
}

/// Persistent stream accumulator. Skips bytes before the start marker and
/// keeps partial packets across reads and datagrams.
#[derive(Debug, Default)]
pub struct Parser {
    buf: Vec<u8>,
}

impl Parser {
    pub fn push(&mut self, data: &[u8]) -> Vec<Frame> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            match self.buf.iter().position(|&b| b == START) {
                None => {
                    self.buf.clear();
                    break;
                }
                Some(i) => {
                    self.buf.drain(..i);
                }
            }
            if self.buf.len() < 4 {
                break;
            }
            let size = u16::from_be_bytes([self.buf[1], self.buf[2]]) as usize;
            if size > MAX_PAYLOAD || self.buf[3] > TYPE_PCM {
                // Not a plausible header: drop the marker and resynchronise.
                self.buf.drain(..1);
                continue;
            }
            if self.buf.len() < 4 + size {
                break;
            }
            let payload = self.buf[4..4 + size].to_vec();
            out.push(Frame { kind: self.buf[3], payload });
            self.buf.drain(..4 + size);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    #[test]
    fn control_packets_match_fixtures() {
        assert_eq!(product_id_request(), hex("61 00 01 00 30"));
        assert_eq!(version_request(), hex("61 00 01 00 31"));
        assert_eq!(keepalive_request(), hex("61 00 01 00 36"));
        assert_eq!(read_pins_request(), hex("61 00 01 00 37"));
        assert_eq!(disable_parity(), hex("61 00 04 00 3F 00 2F 14"));
        assert_eq!(packet_mode(), hex("61 00 07 00 34 05 00 00 07 00 10"));
        assert_eq!(noise_cancellation(true), hex("61 00 03 00 05 10 40"));
        assert_eq!(noise_cancellation(false), hex("61 00 03 00 05 00 00"));
        assert_eq!(gains(-5, 3), hex("61 00 03 00 4B FB 03"));
        assert_eq!(Profile::DStar.packet(), hex("61 00 0D 00 0A 01 30 07 63 40 00 00 00 00 00 00 48"));
        assert_eq!(Profile::Dmr.packet(), hex("61 00 0D 00 0A 04 31 07 54 24 00 00 00 00 00 6F 48"));
        assert_eq!(Profile::FusionNxdn.packet(), hex("61 00 0D 00 0A 04 31 07 54 00 00 00 00 00 00 70 31"));
    }

    #[test]
    fn parser_handles_split_noise_and_replies() {
        let mut p = Parser::default();
        let mut product = control(b"\x30AMBE3000R\0");
        let status = hex("61 00 04 00 36 05 00 EC");
        let mut stream = vec![0x00, 0xFF];
        stream.append(&mut product);
        stream.extend_from_slice(&status);
        let (a, b) = stream.split_at(7);
        assert!(p.push(a).is_empty());
        let frames = p.push(b);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].control(), Some(Control::ProductId("AMBE3000R".into())));
        assert_eq!(frames[1].control(), Some(Control::ConfigStatus));
        let ack = p.push(&hex("61 00 02 00 0A 01"));
        assert_eq!(ack[0].control(), Some(Control::RateAck(1)));
    }

    #[test]
    fn voice_fixture_frames() {
        let mut p = Parser::default();
        let f = p.push(&hex("61 00 0B 01 01 48 00 00 02 26 41 70 14 04 05"));
        assert_eq!(f[0].kind, TYPE_VOICE);
        assert_eq!(f[0].payload.len(), 11);
        let f = p.push(&hex("61 00 09 01 01 31 F7 4A C1 43 2E A1 00"));
        assert_eq!(f[0].payload.len(), 9);
    }
}
