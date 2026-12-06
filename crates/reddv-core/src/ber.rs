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

//! Bit error rate of received calls.
//!
//! Two sources:
//!
//! * **The voice frames' own error-correcting codes.** A 72-bit AMBE frame
//!   (D-STAR 3600×2400, DMR AMBE+2 3600×2450) is three code words: `a`, an
//!   extended Golay (24,12) word; `b`, a Golay (23,12) word XORed with a
//!   pseudo-random mask seeded from `a`'s 12 data bits (`p(0) = 16·u0`,
//!   `p(n) = (173·p(n−1) + 13849) mod 65536`, mask bit `n` is the top bit
//!   of `p(n+1)`, as in [`crate::imbe_fec`]); and 25 unprotected bits. The
//!   72 code bits `a ‖ b ‖ c` are interleaved `depth` ways: code bit `k` is
//!   frame bit `depth·(k mod 72/depth) + k / (72/depth)` (bit 0 = the top bit
//!   of byte 0), six ways for D-STAR and four for DMR. Counting the bits
//!   the two Golay words correct, out of their 47, gives the errors that
//!   reached RedDV. Verified: every frame of the shipped D-STAR prompt
//!   file, and DMR and D-STAR frames from an AMBE encoder, decode with no
//!   errors in this layout (and with hundreds in the other).
//!   Fusion V/D mode 2 repeats its 27 most important bits three times
//!   ([`crate::ysf::decode_vd_voice_counted`]); Fusion VW uses the IMBE
//!   coding ([`crate::imbe_fec::decode`]). NXDN, P25 and M17 reach RedDV
//!   without error-correcting codes, so they have no figure.
//! * **What the sending hotspot measured (DMR).** MMDVM-style Homebrew
//!   masters may append two bytes to a `DMRD` packet: the sending
//!   hotspot's bit errors in that burst (out of its 141 protected voice
//!   bits) and its RSSI. When present, that figure describes the far end's
//!   radio path, which the frames themselves no longer show (hotspots
//!   correct the frames before sending them on).
//!
//! The figure shown is the hotspot's when present, else the frames'.

use crate::ysf::{golay23_decode, golay24_decode};

/// Protected bits in a 72-bit AMBE frame (`a` and `b`).
pub const AMBE72_PROTECTED: u32 = 47;
/// Protected voice bits in a DMR burst (three AMBE frames).
pub const DMR_BURST_PROTECTED: u32 = 3 * AMBE72_PROTECTED;
/// Interleave depth of D-STAR AMBE frames.
pub const DSTAR_DEPTH: usize = 6;
/// Interleave depth of DMR AMBE+2 frames.
pub const DMR_DEPTH: usize = 4;

fn bit(f: &[u8; 9], i: usize) -> u32 {
    u32::from((f[i / 8] >> (7 - i % 8)) & 1)
}

/// The 23-bit mask XORed onto `b`.
fn mask(u0: u16) -> u32 {
    let mut p: u32 = 16 * u0 as u32;
    let mut m = 0u32;
    for _ in 0..23 {
        p = (173 * p + 13849) % 65536;
        m = (m << 1) | u32::from(p >= 32768);
    }
    m
}

/// Bits corrected in one 72-bit AMBE frame (0–8; an uncorrectable `a` word
/// counts 4).
pub fn ambe72_errors(f: &[u8; 9], depth: usize) -> u32 {
    let rows = 72 / depth;
    let code = |k: usize| bit(f, depth * (k % rows) + k / rows);
    let a = (0..24).fold(0u32, |w, k| (w << 1) | code(k));
    let b = (24..47).fold(0u32, |w, k| (w << 1) | code(k));
    let (u0, ea) = match golay24_decode(a) {
        Some((d, e)) => (d, e),
        // Four errors: the data bits are unknown, take them as they came.
        None => (((a >> 12) & 0xFFF) as u16, 4),
    };
    let (_, eb) = golay23_decode(b ^ mask(u0));
    ea + eb
}

/// Errors and protected bits of a received call so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub errors: u32,
    pub bits: u32,
}

impl Count {
    fn add(&mut self, errors: u32, bits: u32) {
        self.errors = self.errors.saturating_add(errors);
        self.bits = self.bits.saturating_add(bits);
    }

    /// Percent, one decimal place's worth; `None` before any bits.
    pub fn percent(&self) -> Option<f32> {
        (self.bits > 0).then(|| (self.errors as f64 * 100.0 / self.bits as f64) as f32)
    }
}

/// The BER of the call on the speaker.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BerMeter {
    /// From the voice frames' own codes.
    pub frames: Count,
    /// Reported by the sending hotspot (DMR).
    pub hotspot: Count,
}

impl BerMeter {
    pub fn reset(&mut self) {
        *self = BerMeter::default();
    }

    pub fn add_frames(&mut self, errors: u32, bits: u32) {
        self.frames.add(errors, bits);
    }

    pub fn add_hotspot(&mut self, errors: u32, bits: u32) {
        self.hotspot.add(errors, bits);
    }

    /// The figure shown: the hotspot's when it reported one, else the frames'.
    pub fn percent(&self) -> Option<f32> {
        self.hotspot.percent().or(self.frames.percent())
    }

    /// `BER 1.4%`, or empty when this call carries nothing to measure.
    pub fn text(&self) -> String {
        self.percent().map(|p| format!("BER {p:.1}%")).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-STAR frames from the shipped prompt file (`assets/voice/en_gb.ambe`).
    const DSTAR: [&str; 4] = ["f36e322a620b6ca557", "d34fac7ba39b6dbca1", "80090ed9018501f6dc", "5bbbffdcdd7ef8172a"];
    /// DMR AMBE+2 frames of a test tone from an AMBE encoder (DMR profile).
    const DMR: [&str; 4] = ["664ee567ad1550c914", "0a8f8516d1e3c14dfd", "4380e7768c65809acf", "42f88656f8822e7b1d"];

    fn frame(hex: &str) -> [u8; 9] {
        let mut f = [0u8; 9];
        for (i, b) in f.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
        }
        f
    }

    fn flip(f: &mut [u8; 9], depth: usize, k: usize) {
        let rows = 72 / depth;
        let i = depth * (k % rows) + k / rows;
        f[i / 8] ^= 0x80 >> (i % 8);
    }

    #[test]
    fn whole_prompt_file_is_clean() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/voice/en_gb.ambe");
        let data = std::fs::read(path).unwrap();
        let mut n = 0;
        for c in data[4..].chunks_exact(9) {
            assert_eq!(ambe72_errors(c.try_into().unwrap(), DSTAR_DEPTH), 0);
            n += 1;
        }
        assert_eq!(n, 2444);
    }

    #[test]
    fn counts_errors_in_each_code_word_and_not_in_c() {
        for hex in DSTAR {
            let clean = frame(hex);
            assert_eq!(ambe72_errors(&clean, DSTAR_DEPTH), 0);
            // Wrong layout: a clean frame shows errors.
            assert!(ambe72_errors(&clean, DMR_DEPTH) > 0);
            let mut f = clean;
            flip(&mut f, DSTAR_DEPTH, 3); // a
            flip(&mut f, DSTAR_DEPTH, 30); // b
            flip(&mut f, DSTAR_DEPTH, 40); // b
            flip(&mut f, DSTAR_DEPTH, 60); // c: unprotected, not counted
            assert_eq!(ambe72_errors(&f, DSTAR_DEPTH), 3);
        }
    }

    #[test]
    fn dmr_layout() {
        for hex in DMR {
            let clean = frame(hex);
            assert_eq!(ambe72_errors(&clean, DMR_DEPTH), 0);
            assert!(ambe72_errors(&clean, DSTAR_DEPTH) > 0);
            let mut f = clean;
            flip(&mut f, DMR_DEPTH, 0);
            flip(&mut f, DMR_DEPTH, 23);
            flip(&mut f, DMR_DEPTH, 46);
            flip(&mut f, DMR_DEPTH, 71);
            assert_eq!(ambe72_errors(&f, DMR_DEPTH), 3);
        }
    }

    #[test]
    fn meter_prefers_the_hotspot_figure() {
        let mut m = BerMeter::default();
        assert_eq!(m.text(), "");
        m.add_frames(0, 141);
        assert_eq!(m.text(), "BER 0.0%");
        m.add_hotspot(3, 141);
        assert_eq!(m.text(), "BER 2.1%");
        assert_eq!(m.frames.percent(), Some(0.0));
        m.reset();
        assert_eq!(m.percent(), None);
    }
}
