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

//! Pieces shared by the sans-IO reflector clients in [`crate::dstar`],
//! [`crate::ysf`] and [`crate::nxdn`]: the link status every tile shows,
//! fixed-width field helpers and MSB-first bit access.

use serde::Serialize;

/// Name RedDV gives itself wherever a protocol has a free client-name field.
pub const CLIENT_NAME: &str = "RedDV";

/// Reflector liveness limit: 20 s without a pong.
pub const PONG_TIMEOUT_MS: u64 = 20_000;

/// Link state reported to a D-STAR, Fusion or NXDN tile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "name", rename_all = "camelCase")]
pub enum LinkStatus {
    /// A link request is outstanding for the named target.
    Linking(String),
    /// The reflector accepted the link; the payload is the displayed name.
    Linked(String),
    NotLinked,
    /// The reflector refused the link because it is busy. A `NotLinked`
    /// status follows: RedDV does not retry a busy reflector by itself.
    Busy,
    /// Liveness expired. The client reopens the socket and links again.
    Reconnecting,
}

impl LinkStatus {
    /// RedDV wording for the tile.
    pub fn text(&self) -> String {
        match self {
            LinkStatus::Linking(n) => format!("Linking to {n}"),
            LinkStatus::Linked(n) => format!("Linked to {n}"),
            LinkStatus::NotLinked => "Not linked".into(),
            LinkStatus::Busy => "Reflector busy".into(),
            LinkStatus::Reconnecting => "Reconnecting".into(),
        }
    }

    pub fn is_linked(&self) -> bool {
        matches!(self, LinkStatus::Linked(_))
    }
}

/// `s` as exactly `width` bytes: truncated, then right-padded with `fill`.
pub fn fixed(s: &str, width: usize, fill: u8) -> Vec<u8> {
    let mut v: Vec<u8> = s.bytes().take(width).collect();
    v.resize(width, fill);
    v
}

/// `s` right-padded with spaces to at least `width` bytes (never truncated).
pub fn min_width(s: &str, width: usize) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    if v.len() < width {
        v.resize(width, b' ');
    }
    v
}

/// ASCII field with trailing spaces and NULs removed.
pub fn field_text(b: &[u8]) -> String {
    let end = b.iter().rposition(|&c| c != b' ' && c != 0).map_or(0, |p| p + 1);
    b[..end].iter().map(|&c| if c.is_ascii_graphic() || c == b' ' { c as char } else { '?' }).collect()
}

/// Bit `i` of `b`, most significant bit of byte 0 first.
pub fn get_bit(b: &[u8], i: usize) -> bool {
    b[i / 8] & (0x80 >> (i % 8)) != 0
}

pub fn set_bit(b: &mut [u8], i: usize, v: bool) {
    let m = 0x80 >> (i % 8);
    if v {
        b[i / 8] |= m;
    } else {
        b[i / 8] &= !m;
    }
}

/// Unpack `n` bits, MSB first.
pub fn to_bits(b: &[u8], n: usize) -> Vec<bool> {
    (0..n).map(|i| get_bit(b, i)).collect()
}

/// Pack bits MSB first; a partial last byte is zero-filled.
pub fn from_bits(bits: &[bool]) -> Vec<u8> {
    let mut out = vec![0u8; bits.len().div_ceil(8)];
    for (i, &v) in bits.iter().enumerate() {
        set_bit(&mut out, i, v);
    }
    out
}

/// Column reorder of a 49-bit AMBE frame used by Fusion and NXDN: the bits
/// are dealt row by row into three columns of 18, 18 and 13, which are then
/// read out column after column. Entry `i` is the input bit for output `i`.
pub fn ambe49_column_order() -> [usize; 49] {
    let mut cols: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let sizes = [18, 18, 13];
    let mut next = 0;
    for row in 0..18 {
        for (c, col) in cols.iter_mut().enumerate() {
            if row < sizes[c] {
                col.push(next);
                next += 1;
            }
        }
    }
    let mut out = [0usize; 49];
    for (o, i) in out.iter_mut().zip(cols.iter().flatten()) {
        *o = *i;
    }
    out
}

/// Apply [`ambe49_column_order`] to a packed 49-bit frame (7 bytes, unused
/// low bits of the last byte zero).
pub fn ambe49_reorder(input: &[u8; 7]) -> [u8; 7] {
    let mut out = [0u8; 7];
    for (i, &src) in ambe49_column_order().iter().enumerate() {
        set_bit(&mut out, i, get_bit(input, src));
    }
    out
}

/// Inverse of [`ambe49_reorder`].
pub fn ambe49_restore(input: &[u8; 7]) -> [u8; 7] {
    let mut out = [0u8; 7];
    for (i, &dst) in ambe49_column_order().iter().enumerate() {
        set_bit(&mut out, dst, get_bit(input, i));
    }
    out
}

/// Liveness bookkeeping shared by the clients.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Timers {
    pub last_send: u64,
    pub last_heard: u64,
}

impl Timers {
    pub fn reset(&mut self, now: u64) {
        self.last_send = now;
        self.last_heard = now;
    }

    pub fn expired(&self, now: u64) -> bool {
        now.saturating_sub(self.last_heard) >= PONG_TIMEOUT_MS
    }

    pub fn due(&mut self, now: u64, every: u64) -> bool {
        if now.saturating_sub(self.last_send) >= every {
            self.last_send = now;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
pub(crate) fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_and_bits() {
        assert_eq!(fixed("N0CALL", 8, b' '), b"N0CALL  ");
        assert_eq!(fixed("TOOLONGCALL", 4, 0), b"TOOL");
        assert_eq!(min_width("ABCDEFGHIJK", 10), b"ABCDEFGHIJK");
        assert_eq!(field_text(b"ROOM  \0\0"), "ROOM");
        let b = from_bits(&to_bits(&[0xA5, 0x80], 9));
        assert_eq!(b, vec![0xA5, 0x80]);
        assert_eq!(LinkStatus::Linked("DCS001 A".into()).text(), "Linked to DCS001 A");
    }

    #[test]
    fn ambe49_order_matches_spec_rows() {
        let o = ambe49_column_order();
        assert_eq!(&o[..18], &[0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 33, 36, 39, 41, 43, 45, 47]);
        assert_eq!(&o[18..36], &[1, 4, 7, 10, 13, 16, 19, 22, 25, 28, 31, 34, 37, 40, 42, 44, 46, 48]);
        assert_eq!(&o[36..], &[2, 5, 8, 11, 14, 17, 20, 23, 26, 29, 32, 35, 38]);
        let x = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0x80];
        assert_eq!(ambe49_restore(&ambe49_reorder(&x)), x);
    }
}
