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

//! WebSocket (RFC 6455): handshake key, frame encoding, and an incremental
//! frame parser that works with reads that may stop anywhere.

use crate::sha1::{base64, sha1};

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub(crate) const OP_CONTINUATION: u8 = 0x0;
pub(crate) const OP_TEXT: u8 = 0x1;
pub(crate) const OP_BINARY: u8 = 0x2;
pub(crate) const OP_CLOSE: u8 = 0x8;
pub(crate) const OP_PING: u8 = 0x9;
pub(crate) const OP_PONG: u8 = 0xA;

/// Largest inbound message accepted.
pub(crate) const MAX_MESSAGE: usize = 256 * 1024;

/// The `Sec-WebSocket-Accept` value for a client key.
pub(crate) fn accept_key(key: &str) -> String {
    let mut input = key.trim().as_bytes().to_vec();
    input.extend_from_slice(GUID.as_bytes());
    base64(&sha1(&input))
}

/// Encodes an unmasked server frame with FIN set.
pub(crate) fn encode_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | (opcode & 0x0f));
    match payload.len() {
        n if n < 126 => out.push(n as u8),
        n if n <= 0xffff => {
            out.push(126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    out
}

/// A close frame with a code and reason.
pub(crate) fn close_frame(code: u16, reason: &str) -> Vec<u8> {
    let mut p = code.to_be_bytes().to_vec();
    p.extend_from_slice(&reason.as_bytes()[..reason.len().min(120)]);
    encode_frame(OP_CLOSE, &p)
}

/// A complete inbound message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Msg {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Close,
    /// Protocol broken: close with this code.
    Bad(u16),
}

/// Collects bytes and yields whole messages (reassembling fragments).
#[derive(Default)]
pub(crate) struct Parser {
    buf: Vec<u8>,
    partial: Option<(u8, Vec<u8>)>,
}

impl Parser {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// The next complete message, if one is buffered.
    pub fn next(&mut self) -> Option<Msg> {
        loop {
            let b = &self.buf;
            if b.len() < 2 {
                return None;
            }
            let fin = b[0] & 0x80 != 0;
            let op = b[0] & 0x0f;
            if b[0] & 0x70 != 0 || b[1] & 0x80 == 0 {
                return Some(Msg::Bad(1002)); // reserved bits, or a client frame not masked
            }
            let (len, mut at) = match b[1] & 0x7f {
                126 if b.len() >= 4 => (u16::from_be_bytes([b[2], b[3]]) as usize, 4),
                127 if b.len() >= 10 => (u64::from_be_bytes(b[2..10].try_into().unwrap()) as usize, 10),
                126 | 127 => return None,
                n => (n as usize, 2),
            };
            if len > MAX_MESSAGE {
                return Some(Msg::Bad(1009));
            }
            if b.len() < at + 4 + len {
                return None;
            }
            let mask = [b[at], b[at + 1], b[at + 2], b[at + 3]];
            at += 4;
            let payload: Vec<u8> = b[at..at + len].iter().enumerate().map(|(i, x)| x ^ mask[i % 4]).collect();
            self.buf.drain(..at + len);
            match op {
                OP_PING => return Some(Msg::Ping(payload)),
                OP_PONG => continue,
                OP_CLOSE => return Some(Msg::Close),
                OP_TEXT | OP_BINARY if self.partial.is_none() => {
                    if fin {
                        return Some(finish(op, payload));
                    }
                    self.partial = Some((op, payload));
                }
                OP_CONTINUATION => {
                    let Some((first, mut data)) = self.partial.take() else { return Some(Msg::Bad(1002)) };
                    data.extend_from_slice(&payload);
                    if data.len() > MAX_MESSAGE {
                        return Some(Msg::Bad(1009));
                    }
                    if fin {
                        return Some(finish(first, data));
                    }
                    self.partial = Some((first, data));
                }
                _ => return Some(Msg::Bad(1002)),
            }
        }
    }
}

fn finish(op: u8, data: Vec<u8>) -> Msg {
    if op == OP_TEXT {
        match String::from_utf8(data) {
            Ok(s) => Msg::Text(s),
            Err(_) => Msg::Bad(1007),
        }
    } else {
        Msg::Binary(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(fin: bool, op: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [0x11, 0x22, 0x33, 0x44];
        let mut out = vec![if fin { 0x80 } else { 0 } | op, 0x80 | payload.len() as u8];
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        out
    }

    #[test]
    fn accept_key_and_lengths() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        assert_eq!(encode_frame(OP_PONG, b"hi"), [0x8A, 2, b'h', b'i']);
        assert_eq!(&encode_frame(OP_BINARY, &[0u8; 324])[..4], &[0x82, 126, 0x01, 0x44]);
    }

    #[test]
    fn parser_handles_split_reads_fragments_and_control_frames() {
        let mut all = masked(false, OP_TEXT, b"hel");
        all.extend(masked(true, OP_PING, b"p"));
        all.extend(masked(true, OP_CONTINUATION, b"lo"));
        all.extend(masked(true, OP_BINARY, &[1, 2, 3]));
        all.extend(masked(true, OP_CLOSE, &[0x03, 0xe8]));
        let mut p = Parser::default();
        let mut got = Vec::new();
        for byte in all {
            p.push(&[byte]);
            while let Some(m) = p.next() {
                got.push(m);
            }
        }
        assert_eq!(got, vec![Msg::Ping(b"p".to_vec()), Msg::Text("hello".into()), Msg::Binary(vec![1, 2, 3]), Msg::Close]);
        let mut p = Parser::default();
        p.push(&[0x81, 0x02, b'h', b'i']);
        assert_eq!(p.next(), Some(Msg::Bad(1002)), "unmasked");
    }
}
