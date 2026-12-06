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

//! IMBE voice-frame channel coding, as carried in Fusion VW (voice full
//! rate, FICH DT 3) payloads: 88 IMBE bits become 144 coded bits.
//!
//! Layout before interleaving (the P25 full-rate vector structure):
//! `u0..u3` (12 bits each) are Golay (23,12) coded, `u4..u6` (11 bits each)
//! Hamming (15,11) coded and `u7` (7 bits) sent as is. Bits 23–136 (the
//! code words of `u1..u6`) are XORed with a pseudo-random sequence seeded
//! from `u0`: `p(0) = 16·u0`, `p(n) = (173·p(n−1) + 13849) mod 65536`, bit
//! `n` is the top bit of `p(n+1)`. The 144 bits are then interleaved six
//! rows deep: coded bit `24r + 2m` goes to wire bit `12m + r`, and `24r +
//! 2m + 1` to `12m + [7, 6, 9, 8, 11, 10][r]`.
//!
//! Sources: the P25 full-rate vocoder frame structure; the Fusion layout and
//! the Hamming parity equations follow the public MMDVMHost / MMDVM_CM
//! descriptions (facts only; this is an independent implementation).

use crate::ysf::{golay24_decode, golay24_encode};

const PAIR: [usize; 6] = [7, 6, 9, 8, 11, 10];
const SIZES: [usize; 8] = [12, 12, 12, 12, 11, 11, 11, 7];

/// Wire bit position of coded bit `i`.
fn wire_pos(i: usize) -> usize {
    let (r, k) = (i / 24, i % 24);
    let m = k / 2;
    if k.is_multiple_of(2) {
        12 * m + r
    } else {
        12 * m + PAIR[r]
    }
}

fn get(b: &[u8], i: usize) -> bool {
    b[i / 8] & (0x80 >> (i % 8)) != 0
}

fn put(b: &mut [u8], i: usize, v: bool) {
    if v {
        b[i / 8] |= 0x80 >> (i % 8);
    } else {
        b[i / 8] &= !(0x80 >> (i % 8));
    }
}

/// The eight IMBE parameter vectors `u0..u7` from an 11-byte frame (MSB first).
fn split(imbe: &[u8; 11]) -> [u16; 8] {
    let mut out = [0u16; 8];
    let mut pos = 0;
    for (o, &n) in out.iter_mut().zip(SIZES.iter()) {
        for _ in 0..n {
            *o = (*o << 1) | get(imbe, pos) as u16;
            pos += 1;
        }
    }
    out
}

fn join(u: &[u16; 8]) -> [u8; 11] {
    let mut out = [0u8; 11];
    let mut pos = 0;
    for (&v, &n) in u.iter().zip(SIZES.iter()) {
        for b in (0..n).rev() {
            put(&mut out, pos, v & (1 << b) != 0);
            pos += 1;
        }
    }
    out
}

/// Hamming (15,11) parity of the 11 data bits `d[0..11]` (d[0] first).
fn hamming_parity(d: &[bool; 11]) -> [bool; 4] {
    let x = |idx: &[usize]| idx.iter().fold(false, |a, &i| a ^ d[i]);
    [x(&[0, 1, 2, 3, 4, 5, 6]), x(&[0, 1, 2, 3, 7, 8, 9]), x(&[0, 1, 4, 5, 7, 8, 10]), x(&[0, 2, 4, 6, 7, 9, 10])]
}

/// Correct up to one error in a 15-bit Hamming word; returns data and errors.
fn hamming_decode(w: &[bool; 15]) -> ([bool; 11], u32) {
    let mut d = [false; 11];
    d.copy_from_slice(&w[..11]);
    let p = hamming_parity(&d);
    let syn: Vec<bool> = (0..4).map(|i| p[i] != w[11 + i]).collect();
    if syn.iter().all(|s| !s) {
        return (d, 0);
    }
    // Find the data bit whose parity pattern matches the syndrome.
    for i in 0..11 {
        let mut e = [false; 11];
        e[i] = true;
        if hamming_parity(&e).iter().zip(&syn).all(|(a, b)| a == b) {
            d[i] = !d[i];
            return (d, 1);
        }
    }
    (d, 1) // a parity bit was wrong
}

fn prn(u0: u16) -> [bool; 114] {
    let mut out = [false; 114];
    let mut p: u32 = 16 * u0 as u32;
    for o in out.iter_mut() {
        p = (173 * p + 13849) % 65536;
        *o = p >= 32768;
    }
    out
}

/// 23-bit Golay code word (data in the top 12 bits).
fn golay23(data: u16) -> u32 {
    golay24_encode(data) >> 1
}

/// Code one IMBE frame (11 bytes, 88 bits) into a VW voice channel (18 bytes).
pub fn encode(imbe: &[u8; 11]) -> [u8; 18] {
    let u = split(imbe);
    let mut bits = [false; 144];
    let mut at = 0;
    for &v in &u[..4] {
        let c = golay23(v);
        for b in (0..23).rev() {
            bits[at] = c & (1 << b) != 0;
            at += 1;
        }
    }
    for &v in &u[4..7] {
        let mut d = [false; 11];
        for (i, x) in d.iter_mut().enumerate() {
            *x = v & (1 << (10 - i)) != 0;
        }
        bits[at..at + 11].copy_from_slice(&d);
        bits[at + 11..at + 15].copy_from_slice(&hamming_parity(&d));
        at += 15;
    }
    for i in 0..7 {
        bits[at + i] = u[7] & (1 << (6 - i)) != 0;
    }
    for (b, p) in bits[23..137].iter_mut().zip(prn(u[0])) {
        *b ^= p;
    }
    let mut out = [0u8; 18];
    for (i, &b) in bits.iter().enumerate() {
        put(&mut out, wire_pos(i), b);
    }
    out
}

/// Protected bits in a VW voice channel: four Golay (23,12) and three
/// Hamming (15,11) words.
pub const PROTECTED: u32 = 4 * 23 + 3 * 15;

/// Decode a VW voice channel; returns the IMBE frame and the bit errors corrected.
pub fn decode(wire: &[u8; 18]) -> ([u8; 11], u32) {
    let mut bits = [false; 144];
    for (i, b) in bits.iter_mut().enumerate() {
        *b = get(wire, wire_pos(i));
    }
    let mut u = [0u16; 8];
    let mut errors = 0;
    let golay = |bits: &[bool]| -> (u16, u32) {
        let c23 = bits.iter().fold(0u32, |a, &b| (a << 1) | b as u32);
        let c24 = (c23 << 1) | (c23.count_ones() & 1);
        match golay24_decode(c24) {
            // Count the errors against the 23-bit word actually received.
            Some((d, _)) => (d, (golay23(d) ^ c23).count_ones()),
            None => ((c23 >> 11) as u16, 4),
        }
    };
    let (u0, e) = golay(&bits[0..23]);
    u[0] = u0;
    errors += e;
    for (b, p) in bits[23..137].iter_mut().zip(prn(u0)) {
        *b ^= p;
    }
    for k in 1..4 {
        let (v, e) = golay(&bits[23 * k..23 * k + 23]);
        u[k] = v;
        errors += e;
    }
    for k in 0..3 {
        let at = 92 + 15 * k;
        let mut w = [false; 15];
        w.copy_from_slice(&bits[at..at + 15]);
        let (d, e) = hamming_decode(&w);
        u[4 + k] = d.iter().fold(0, |a, &b| (a << 1) | b as u16);
        errors += e;
    }
    u[7] = bits[137..144].iter().fold(0, |a, &b| (a << 1) | b as u16);
    (join(&u), errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleave_is_a_permutation_with_the_documented_rows() {
        let mut seen = [false; 144];
        for i in 0..144 {
            seen[wire_pos(i)] = true;
        }
        assert!(seen.iter().all(|s| *s));
        let row0: Vec<usize> = (0..6).map(wire_pos).collect();
        assert_eq!(row0, [0, 7, 12, 19, 24, 31]);
        let row5: Vec<usize> = (120..126).map(wire_pos).collect();
        assert_eq!(row5, [5, 10, 17, 22, 29, 34]);
    }

    #[test]
    fn frames_round_trip_and_survive_errors() {
        let frames: [[u8; 11]; 3] = [
            [0x04, 0x0C, 0xFD, 0x7B, 0xFB, 0x7D, 0xF2, 0x7B, 0x3D, 0x9E, 0x44],
            [0xFF; 11],
            [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0, 0x11, 0x22, 0x00],
        ];
        for f in frames {
            // The last byte holds only 0 bits of u7 past bit 88: keep it clean.
            let w = encode(&f);
            assert_eq!(decode(&w), (f, 0));
            // One error in each Golay word and each Hamming word is corrected.
            let mut bad = w;
            for coded in [3usize, 30, 50, 75, 95, 110, 125] {
                let p = wire_pos(coded);
                bad[p / 8] ^= 0x80 >> (p % 8);
            }
            let (back, errs) = decode(&bad);
            assert_eq!(back, f);
            assert_eq!(errs, 7);
        }
    }
}
