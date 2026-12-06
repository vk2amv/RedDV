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

//! DMR air-interface coding (ETSI TS 102 361-1) for voice calls carried in
//! `DMRD` envelopes: synchronisation patterns, slot type, BPTC(196,96),
//! Reed–Solomon (12,9), full and embedded link control, EMB and voice burst
//! assembly. All code tables are computed from the generator polynomials.
//!
//! A burst is 264 bits (33 bytes), most significant bit first:
//!
//! | Bits      | Data burst                | Voice burst                     |
//! |-----------|---------------------------|---------------------------------|
//! | 0–97      | info, first half          | AMBE frame 1, frame 2 bits 0–35 |
//! | 98–107    | slot type, first 10 bits  | (AMBE)                          |
//! | 108–155   | sync                      | sync, or EMB + embedded signalling |
//! | 156–165   | slot type, last 10 bits   | (AMBE)                          |
//! | 166–263   | info, second half         | frame 2 bits 36–71, frame 3     |
//!
//! Captured-traffic deviation: the header/terminator test vectors, taken
//! from captured traffic, carry a slot type of colour code 1 / data type 1 (voice LC
//! header) in every burst, including terminators, with one Golay parity bit
//! (slot-type bit 9) differing from the ETSI codeword. Decoders correct this,
//! so both forms interoperate. [`VoiceTx`] emits the ETSI codeword by default;
//! [`SlotTypeStyle::Captured`] reproduces the vectors exactly.

use crate::dmr::{ambe_blocks, BurstKind};

pub const BURST_LEN: usize = 33;
pub type Burst = [u8; BURST_LEN];

/// First bit of the 48-bit centre (sync or embedded signalling).
pub const CENTRE_START: usize = 108;
pub const CENTRE_BITS: usize = 48;

// ---------------------------------------------------------------------------
// Bit helpers

fn bit(buf: &[u8], i: usize) -> bool {
    (buf[i / 8] >> (7 - i % 8)) & 1 == 1
}

fn put_bit(buf: &mut [u8], i: usize, v: bool) {
    let m = 0x80u8 >> (i % 8);
    if v {
        buf[i / 8] |= m;
    } else {
        buf[i / 8] &= !m;
    }
}

fn read_bits(buf: &[u8], start: usize, n: usize) -> u64 {
    (0..n).fold(0u64, |a, k| (a << 1) | bit(buf, start + k) as u64)
}

fn write_bits(buf: &mut [u8], start: usize, n: usize, v: u64) {
    for k in 0..n {
        put_bit(buf, start + k, (v >> (n - 1 - k)) & 1 == 1);
    }
}

/// Remainder of `v` divided by `poly` (degree `deg`) over GF(2).
const fn gf2_rem(mut v: u32, poly: u32, deg: u32) -> u32 {
    let mut i = 31;
    while i >= deg {
        if (v >> i) & 1 == 1 {
            v ^= poly << (i - deg);
        }
        i -= 1;
    }
    v
}

// ---------------------------------------------------------------------------
// Synchronisation

/// 48-bit synchronisation patterns (ETSI TS 102 361-1 clause 9.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sync {
    BsVoice,
    BsData,
    MsVoice,
    MsData,
    MsRc,
    DirectVoiceTs1,
    DirectDataTs1,
    DirectVoiceTs2,
    DirectDataTs2,
}

impl Sync {
    pub const ALL: [Sync; 9] = [
        Sync::BsVoice,
        Sync::BsData,
        Sync::MsVoice,
        Sync::MsData,
        Sync::MsRc,
        Sync::DirectVoiceTs1,
        Sync::DirectDataTs1,
        Sync::DirectVoiceTs2,
        Sync::DirectDataTs2,
    ];

    pub const fn pattern(self) -> u64 {
        match self {
            Sync::BsVoice => 0x755F_D7DF_75F7,
            Sync::BsData => 0xDFF5_7D75_DF5D,
            Sync::MsVoice => 0x7F7D_5DD5_7DFD,
            Sync::MsData => 0xD5D7_F77F_D757,
            Sync::MsRc => 0x77D5_5F7D_FD77,
            Sync::DirectVoiceTs1 => 0x5D57_7F77_57FF,
            Sync::DirectDataTs1 => 0xF7FD_D5DD_FD55,
            Sync::DirectVoiceTs2 => 0x7DFF_D5F5_5D5F,
            Sync::DirectDataTs2 => 0xD755_7F5F_F7F5,
        }
    }

    pub fn is_voice(self) -> bool {
        matches!(
            self,
            Sync::BsVoice | Sync::MsVoice | Sync::DirectVoiceTs1 | Sync::DirectVoiceTs2
        )
    }
}

/// Which station type originates the bursts; selects the sync pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    /// Mobile-station sourced (as in the captured vectors).
    #[default]
    Ms,
    /// Base-station sourced.
    Bs,
}

impl Source {
    pub fn voice_sync(self) -> Sync {
        match self {
            Source::Ms => Sync::MsVoice,
            Source::Bs => Sync::BsVoice,
        }
    }
    pub fn data_sync(self) -> Sync {
        match self {
            Source::Ms => Sync::MsData,
            Source::Bs => Sync::BsData,
        }
    }
}

pub fn write_sync(burst: &mut Burst, sync: Sync) {
    write_bits(burst, CENTRE_START, CENTRE_BITS, sync.pattern());
}

/// The 48-bit centre field as an integer.
pub fn centre(burst: &Burst) -> u64 {
    read_bits(burst, CENTRE_START, CENTRE_BITS)
}

/// Closest sync pattern within `max_errors` bit errors, if any.
pub fn detect_sync(burst: &Burst, max_errors: u32) -> Option<Sync> {
    let c = centre(burst);
    Sync::ALL
        .iter()
        .map(|&s| (s, (s.pattern() ^ c).count_ones()))
        .filter(|&(_, d)| d <= max_errors)
        .min_by_key(|&(_, d)| d)
        .map(|(s, _)| s)
}

// ---------------------------------------------------------------------------
// Golay (20,8): the cyclic Golay (23,12) code, generator
// x^11 + x^10 + x^6 + x^5 + x^4 + x^2 + 1, shortened to 8 information bits,
// with an even overall parity bit appended (minimum distance 8).

const GOLAY_POLY: u32 = 0xC75;

/// 20-bit codeword: data in the top 8 bits, 12 check bits below.
pub fn golay2087_encode(data: u8) -> u32 {
    let d = data as u32;
    let rem = gf2_rem(d << 11, GOLAY_POLY, 11);
    let par = ((d << 11) | rem).count_ones() & 1;
    (d << 12) | (rem << 1) | par
}

/// Corrects up to three bit errors in a 20-bit codeword.
pub fn golay2087_decode(cw: u32) -> Option<u8> {
    let cw = cw & 0xF_FFFF;
    let (data, dist) = (0..=255u8)
        .map(|d| (d, (golay2087_encode(d) ^ cw).count_ones()))
        .min_by_key(|&(_, e)| e)?;
    (dist <= 3).then_some(data)
}

// ---------------------------------------------------------------------------
// Slot type

/// Data type values carried in the slot type (ETSI table 6.10).
pub mod data_type {
    pub const PI_HEADER: u8 = 0;
    pub const VOICE_LC_HEADER: u8 = 1;
    pub const TERMINATOR_WITH_LC: u8 = 2;
    pub const CSBK: u8 = 3;
    pub const MBC_HEADER: u8 = 4;
    pub const MBC_CONTINUATION: u8 = 5;
    pub const DATA_HEADER: u8 = 6;
    pub const RATE_1_2_DATA: u8 = 7;
    pub const RATE_3_4_DATA: u8 = 8;
    pub const IDLE: u8 = 9;
    pub const RATE_1_DATA: u8 = 10;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotType {
    pub color_code: u8,
    pub data_type: u8,
}

impl SlotType {
    pub fn encode(self) -> u32 {
        golay2087_encode(((self.color_code & 0x0F) << 4) | (self.data_type & 0x0F))
    }

    pub fn decode(cw: u32) -> Option<SlotType> {
        golay2087_decode(cw).map(|d| SlotType {
            color_code: d >> 4,
            data_type: d & 0x0F,
        })
    }

    pub fn read(burst: &Burst) -> Option<SlotType> {
        SlotType::decode(read_slot_type_bits(burst))
    }
}

fn write_slot_type_bits(burst: &mut Burst, cw: u32) {
    write_bits(burst, 98, 10, (cw >> 10) as u64);
    write_bits(burst, 156, 10, (cw & 0x3FF) as u64);
}

fn read_slot_type_bits(burst: &Burst) -> u32 {
    ((read_bits(burst, 98, 10) << 10) | read_bits(burst, 156, 10)) as u32
}

// ---------------------------------------------------------------------------
// Hamming codes: the cyclic (15,11,3) code with generator x^4 + x + 1, its
// (13,9,3) shortening and the (16,11,4) extension with even parity.
// Codewords are systematic: data in the high bits, four check bits below.

const HAMMING_POLY: u32 = 0b1_0011;

fn hamming_check(data: u32) -> u32 {
    gf2_rem(data << 4, HAMMING_POLY, 4)
}

/// Corrects a single error in an `n`-bit codeword (`n` ≤ 15).
fn hamming_correct(cw: u32, n: u32) -> Option<u32> {
    let s = gf2_rem(cw, HAMMING_POLY, 4);
    if s == 0 {
        return Some(cw);
    }
    (0..n)
        .find(|&j| gf2_rem(1 << j, HAMMING_POLY, 4) == s)
        .map(|j| cw ^ (1 << j))
}

pub fn hamming15_11_encode(data: u16) -> u16 {
    let d = (data & 0x7FF) as u32;
    ((d << 4) | hamming_check(d)) as u16
}

pub fn hamming15_11_decode(cw: u16) -> Option<u16> {
    hamming_correct(cw as u32 & 0x7FFF, 15).map(|c| (c >> 4) as u16)
}

pub fn hamming13_9_encode(data: u16) -> u16 {
    let d = (data & 0x1FF) as u32;
    ((d << 4) | hamming_check(d)) as u16
}

pub fn hamming13_9_decode(cw: u16) -> Option<u16> {
    hamming_correct(cw as u32 & 0x1FFF, 13).map(|c| (c >> 4) as u16)
}

pub fn hamming16_11_encode(data: u16) -> u16 {
    let c = hamming15_11_encode(data) as u32;
    ((c << 1) | (c.count_ones() & 1)) as u16
}

/// Corrects one error; rejects detected double errors.
pub fn hamming16_11_decode(cw: u16) -> Option<u16> {
    let cw = cw as u32;
    let c15 = cw >> 1;
    let parity_ok = cw.count_ones() & 1 == 0;
    let syndrome = gf2_rem(c15, HAMMING_POLY, 4);
    match (syndrome == 0, parity_ok) {
        (true, _) => Some((c15 >> 4) as u16),
        (false, false) => hamming_correct(c15, 15).map(|c| (c >> 4) as u16),
        (false, true) => None,
    }
}

// ---------------------------------------------------------------------------
// BPTC (196,96): 13 rows x 15 columns at matrix positions 1..=195 (position 0
// and the first three cells of row 0 are reserved), rows 0–8 Hamming
// (15,11), columns Hamming (13,9), transmitted with position i at
// (i * 181) mod 196.

const BPTC_ROWS: usize = 13;
const BPTC_COLS: usize = 15;

fn bptc_cell(r: usize, c: usize) -> usize {
    1 + r * BPTC_COLS + c
}

fn bptc_data_cells() -> impl Iterator<Item = usize> {
    (0..9).flat_map(|r| (if r == 0 { 3 } else { 0 }..11).map(move |c| bptc_cell(r, c)))
}

fn bptc_row(m: &[bool; 196], r: usize) -> u32 {
    (0..BPTC_COLS).fold(0, |a, c| (a << 1) | m[bptc_cell(r, c)] as u32)
}

fn bptc_set_row(m: &mut [bool; 196], r: usize, v: u32) {
    for c in 0..BPTC_COLS {
        m[bptc_cell(r, c)] = (v >> (BPTC_COLS - 1 - c)) & 1 == 1;
    }
}

fn bptc_col(m: &[bool; 196], c: usize) -> u32 {
    (0..BPTC_ROWS).fold(0, |a, r| (a << 1) | m[bptc_cell(r, c)] as u32)
}

fn bptc_set_col(m: &mut [bool; 196], c: usize, v: u32) {
    for r in 0..BPTC_ROWS {
        m[bptc_cell(r, c)] = (v >> (BPTC_ROWS - 1 - r)) & 1 == 1;
    }
}

/// Burst bit carrying transmitted BPTC bit `t`.
fn bptc_burst_bit(t: usize) -> usize {
    if t < 98 {
        t
    } else {
        t + 68
    }
}

/// Encodes 96 bits into the info halves of `burst`.
pub fn bptc196_96_encode(data: &[u8; 12], burst: &mut Burst) {
    let mut m = [false; 196];
    for (k, pos) in bptc_data_cells().enumerate() {
        m[pos] = bit(data, k);
    }
    for r in 0..9 {
        let row = bptc_row(&m, r) >> 4;
        bptc_set_row(&mut m, r, hamming15_11_encode(row as u16) as u32);
    }
    for c in 0..BPTC_COLS {
        let col = bptc_col(&m, c) >> 4;
        bptc_set_col(&mut m, c, hamming13_9_encode(col as u16) as u32);
    }
    for (i, &v) in m.iter().enumerate() {
        put_bit(burst, bptc_burst_bit((i * 181) % 196), v);
    }
}

/// Decodes and repairs the info halves of `burst`. Returns `None` unless
/// every row and column is a valid codeword after repair.
pub fn bptc196_96_decode(burst: &Burst) -> Option<[u8; 12]> {
    let mut m = [false; 196];
    for (i, cell) in m.iter_mut().enumerate() {
        *cell = bit(burst, bptc_burst_bit((i * 181) % 196));
    }
    for _ in 0..4 {
        let mut changed = false;
        for r in 0..9 {
            let row = bptc_row(&m, r);
            if let Some(fixed) = hamming_correct(row, 15) {
                if fixed != row {
                    bptc_set_row(&mut m, r, fixed);
                    changed = true;
                }
            }
        }
        for c in 0..BPTC_COLS {
            let col = bptc_col(&m, c);
            if let Some(fixed) = hamming_correct(col, 13) {
                if fixed != col {
                    bptc_set_col(&mut m, c, fixed);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let rows_ok = (0..9).all(|r| gf2_rem(bptc_row(&m, r), HAMMING_POLY, 4) == 0);
    let cols_ok = (0..BPTC_COLS).all(|c| gf2_rem(bptc_col(&m, c), HAMMING_POLY, 4) == 0);
    if !rows_ok || !cols_ok {
        return None;
    }
    let mut out = [0u8; 12];
    for (k, pos) in bptc_data_cells().enumerate() {
        put_bit(&mut out, k, m[pos]);
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Reed–Solomon (12,9) over GF(256), field polynomial x^8+x^4+x^3+x^2+1,
// generator (x + α)(x + α²)(x + α³). Codeword byte 0 is the highest degree.

const GF_POLY: u16 = 0x11D;

struct Gf {
    exp: [u8; 512],
    log: [u8; 256],
}

const fn gf_tables() -> Gf {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x: u16 = 1;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= GF_POLY;
        }
        i += 1;
    }
    while i < 512 {
        exp[i] = exp[i - 255];
        i += 1;
    }
    Gf { exp, log }
}

const GF: Gf = gf_tables();

fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        GF.exp[GF.log[a as usize] as usize + GF.log[b as usize] as usize]
    }
}

fn gf_div(a: u8, b: u8) -> u8 {
    debug_assert!(b != 0);
    if a == 0 {
        0
    } else {
        GF.exp[GF.log[a as usize] as usize + 255 - GF.log[b as usize] as usize]
    }
}

/// Generator coefficients, highest degree first (leading 1 omitted).
fn rs_generator() -> [u8; 3] {
    let mut g = [1u8, 0, 0, 0];
    for k in 1..=3 {
        let root = GF.exp[k];
        let mut next = [0u8; 4];
        for i in 0..4 {
            if i + 1 < 4 {
                next[i + 1] ^= gf_mul(g[i], root);
            }
            next[i] ^= g[i];
        }
        g = next;
    }
    [g[1], g[2], g[3]]
}

pub const RS_MASK_VOICE_HEADER: u8 = 0x96;
pub const RS_MASK_TERMINATOR: u8 = 0x99;

/// The three (unmasked) parity bytes for nine message bytes.
pub fn rs12_9_parity(msg: &[u8; 9]) -> [u8; 3] {
    let g = rs_generator();
    let mut rem = [0u8; 3];
    for &b in msg {
        let f = b ^ rem[0];
        rem = [
            rem[1] ^ gf_mul(f, g[0]),
            rem[2] ^ gf_mul(f, g[1]),
            gf_mul(f, g[2]),
        ];
    }
    rem
}

/// Syndromes at α¹..α³; all zero for a valid codeword.
pub fn rs12_9_syndromes(cw: &[u8; 12]) -> [u8; 3] {
    let mut s = [0u8; 3];
    for (k, sk) in s.iter_mut().enumerate() {
        let x = GF.exp[k + 1];
        *sk = cw.iter().fold(0, |acc, &b| gf_mul(acc, x) ^ b);
    }
    s
}

/// Checks a codeword and repairs a single byte error. Returns `false` when
/// the codeword cannot be repaired.
pub fn rs12_9_correct(cw: &mut [u8; 12]) -> bool {
    let [s1, s2, s3] = rs12_9_syndromes(cw);
    if s1 == 0 && s2 == 0 && s3 == 0 {
        return true;
    }
    if s1 == 0 || s2 == 0 {
        return false;
    }
    let x = gf_div(s2, s1);
    if gf_mul(s2, x) != s3 {
        return false;
    }
    let degree = GF.log[x as usize] as usize;
    if degree > 11 {
        return false;
    }
    cw[11 - degree] ^= gf_div(s1, x);
    true
}

// ---------------------------------------------------------------------------
// Link control

pub const FLCO_GROUP_VOICE: u8 = 0x00;
pub const FLCO_UNIT_TO_UNIT: u8 = 0x03;

/// Voice link control: group voice or unit-to-unit voice channel user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lc {
    pub private: bool,
    /// Feature set ID; 0 is the ETSI standard feature set.
    pub fid: u8,
    pub service_options: u8,
    pub dst: u32,
    pub src: u32,
}

impl Lc {
    pub fn new(src: u32, dst: u32, private: bool) -> Lc {
        Lc {
            private,
            fid: 0,
            service_options: 0,
            dst: dst & 0xFF_FFFF,
            src: src & 0xFF_FFFF,
        }
    }

    pub fn to_bytes(&self) -> [u8; 9] {
        let d = self.dst.to_be_bytes();
        let s = self.src.to_be_bytes();
        [
            if self.private {
                FLCO_UNIT_TO_UNIT
            } else {
                FLCO_GROUP_VOICE
            },
            self.fid,
            self.service_options,
            d[1],
            d[2],
            d[3],
            s[1],
            s[2],
            s[3],
        ]
    }

    /// Accepts unprotected group-voice and unit-to-unit LC only.
    pub fn from_bytes(b: &[u8; 9]) -> Option<Lc> {
        if b[0] & 0x80 != 0 {
            return None;
        }
        let private = match b[0] & 0x3F {
            FLCO_GROUP_VOICE => false,
            FLCO_UNIT_TO_UNIT => true,
            _ => return None,
        };
        Some(Lc {
            private,
            fid: b[1],
            service_options: b[2],
            dst: u32::from_be_bytes([0, b[3], b[4], b[5]]),
            src: u32::from_be_bytes([0, b[6], b[7], b[8]]),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LcKind {
    Header,
    Terminator,
}

impl LcKind {
    pub fn rs_mask(self) -> u8 {
        match self {
            LcKind::Header => RS_MASK_VOICE_HEADER,
            LcKind::Terminator => RS_MASK_TERMINATOR,
        }
    }
    pub fn data_type(self) -> u8 {
        match self {
            LcKind::Header => data_type::VOICE_LC_HEADER,
            LcKind::Terminator => data_type::TERMINATOR_WITH_LC,
        }
    }
}

/// Nine LC bytes followed by the masked RS(12,9) parity.
pub fn full_lc_codeword(lc: &[u8; 9], kind: LcKind) -> [u8; 12] {
    let p = rs12_9_parity(lc);
    let mut cw = [0u8; 12];
    cw[..9].copy_from_slice(lc);
    for (i, v) in p.iter().enumerate() {
        cw[9 + i] = v ^ kind.rs_mask();
    }
    cw
}

fn assemble_lc_burst(lc: &Lc, kind: LcKind, slot_cw: u32, sync: Sync) -> Burst {
    let mut burst = [0u8; BURST_LEN];
    bptc196_96_encode(&full_lc_codeword(&lc.to_bytes(), kind), &mut burst);
    write_slot_type_bits(&mut burst, slot_cw);
    write_sync(&mut burst, sync);
    burst
}

/// ETSI voice LC header or terminator burst.
pub fn encode_lc_burst(lc: &Lc, kind: LcKind, color_code: u8, sync: Sync) -> Burst {
    let slot = SlotType {
        color_code,
        data_type: kind.data_type(),
    };
    assemble_lc_burst(lc, kind, slot.encode(), sync)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedLc {
    /// Determined by which RS mask validates.
    pub kind: LcKind,
    pub color_code: u8,
    /// Data type field as received (some senders use 1 for terminators).
    pub data_type: u8,
    pub lc: Lc,
}

/// Decodes a voice LC header or terminator: slot type (Golay), BPTC,
/// RS(12,9) with the header or terminator mask, then the LC fields.
pub fn decode_lc_burst(burst: &Burst) -> Option<DecodedLc> {
    let slot = SlotType::read(burst)?;
    if slot.data_type != data_type::VOICE_LC_HEADER
        && slot.data_type != data_type::TERMINATOR_WITH_LC
    {
        return None;
    }
    let data = bptc196_96_decode(burst)?;
    let preferred = if slot.data_type == data_type::TERMINATOR_WITH_LC {
        [LcKind::Terminator, LcKind::Header]
    } else {
        [LcKind::Header, LcKind::Terminator]
    };
    // Exact matches for either mask first, so that a one-byte repair can
    // never turn a terminator into a header or the reverse.
    for repair in [false, true] {
        for kind in preferred {
            let mut cw = data;
            for b in &mut cw[9..] {
                *b ^= kind.rs_mask();
            }
            let ok = if repair {
                rs12_9_correct(&mut cw)
            } else {
                rs12_9_syndromes(&cw) == [0; 3]
            };
            if !ok {
                continue;
            }
            let lc_bytes: [u8; 9] = cw[..9].try_into().ok()?;
            return Lc::from_bytes(&lc_bytes).map(|lc| DecodedLc {
                kind,
                color_code: slot.color_code,
                data_type: slot.data_type,
                lc,
            });
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Embedded LC: 72 LC bits plus a 5-bit checksum in an 8 x 16 matrix. Rows
// 0–6 are Hamming (16,11,4), row 7 holds even column parity. Rows 0–1 carry
// 11 LC bits, rows 2–6 carry 10 LC bits and one checksum bit in column 10.
// Transmission is column by column: wire bit k is matrix position
// (16k mod 127), with bit 127 at position 127.

pub fn embedded_checksum(lc: &[u8; 9]) -> u8 {
    (lc.iter().map(|&b| b as u32).sum::<u32>() % 31) as u8
}

fn emb_matrix_pos(k: usize) -> usize {
    if k == 127 {
        127
    } else {
        (k * 16) % 127
    }
}

/// Four 32-bit fragments for voice bursts B–E.
pub fn embedded_lc_encode(lc: &[u8; 9]) -> [[u8; 4]; 4] {
    let cs = embedded_checksum(lc);
    let mut rows = [0u16; 8];
    let mut k = 0;
    for (r, row) in rows.iter_mut().enumerate().take(7) {
        let n = if r < 2 { 11 } else { 10 };
        let mut d = 0u16;
        for _ in 0..n {
            d = (d << 1) | bit(lc, k) as u16;
            k += 1;
        }
        if r >= 2 {
            d = (d << 1) | ((cs >> (6 - r)) & 1) as u16;
        }
        *row = hamming16_11_encode(d);
    }
    rows[7] = rows[..7].iter().fold(0, |a, &r| a ^ r);
    let mut wire = [0u8; 16];
    for k in 0..128 {
        let pos = emb_matrix_pos(k);
        let v = (rows[pos / 16] >> (15 - pos % 16)) & 1 == 1;
        put_bit(&mut wire, k, v);
    }
    let mut out = [[0u8; 4]; 4];
    for (i, f) in out.iter_mut().enumerate() {
        f.copy_from_slice(&wire[i * 4..i * 4 + 4]);
    }
    out
}

/// Repairs rows, checks column parity and the checksum.
pub fn embedded_lc_decode(frags: &[[u8; 4]; 4]) -> Option<[u8; 9]> {
    let wire: Vec<u8> = frags.iter().flatten().copied().collect();
    let mut rows = [0u16; 8];
    for k in 0..128 {
        if bit(&wire, k) {
            let pos = emb_matrix_pos(k);
            rows[pos / 16] |= 1 << (15 - pos % 16);
        }
    }
    for row in rows.iter_mut().take(7) {
        let d = hamming16_11_decode(*row)?;
        *row = hamming16_11_encode(d);
    }
    if rows.iter().fold(0, |a, &r| a ^ r) != 0 {
        return None;
    }
    let mut lc = [0u8; 9];
    let mut cs = 0u8;
    let mut k = 0;
    for (r, &row) in rows.iter().enumerate().take(7) {
        let d = row >> 5;
        let n = if r < 2 { 11 } else { 10 };
        for j in 0..n {
            put_bit(&mut lc, k, (d >> (10 - j)) & 1 == 1);
            k += 1;
        }
        if r >= 2 {
            cs = (cs << 1) | (d & 1) as u8;
        }
    }
    (cs == embedded_checksum(&lc)).then_some(lc)
}

// ---------------------------------------------------------------------------
// EMB: colour code, PI and LCSS, protected by QR (16,7,6): the quadratic
// residue (17,9) code with generator x^8 + x^5 + x^4 + x^3 + 1, shortened
// to 7 information bits, plus even overall parity.

const QR_POLY: u32 = 0x139;

pub fn qr16_7_encode(data: u8) -> u16 {
    let d = (data & 0x7F) as u32;
    let rem = gf2_rem(d << 8, QR_POLY, 8);
    let par = ((d << 8) | rem).count_ones() & 1;
    ((d << 9) | (rem << 1) | par) as u16
}

/// Corrects up to two bit errors.
pub fn qr16_7_decode(cw: u16) -> Option<u8> {
    let (data, dist) = (0..128u8)
        .map(|d| (d, (qr16_7_encode(d) ^ cw).count_ones()))
        .min_by_key(|&(_, e)| e)?;
    (dist <= 2).then_some(data)
}

/// Link control start/stop (ETSI table 9.17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lcss {
    Single = 0,
    First = 1,
    Last = 2,
    Continuation = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Emb {
    pub color_code: u8,
    pub pi: bool,
    pub lcss: Lcss,
}

impl Emb {
    pub fn encode(self) -> u16 {
        qr16_7_encode(((self.color_code & 0x0F) << 3) | ((self.pi as u8) << 2) | self.lcss as u8)
    }

    pub fn decode(cw: u16) -> Option<Emb> {
        let d = qr16_7_decode(cw)?;
        Some(Emb {
            color_code: d >> 3,
            pi: d & 0x04 != 0,
            lcss: match d & 0x03 {
                0 => Lcss::Single,
                1 => Lcss::First,
                2 => Lcss::Last,
                _ => Lcss::Continuation,
            },
        })
    }
}

/// Writes EMB (bits 108–115 and 148–155) and a 32-bit fragment (116–147).
pub fn write_embedded(burst: &mut Burst, emb: Emb, fragment: [u8; 4]) {
    let cw = emb.encode() as u64;
    write_bits(burst, 108, 8, cw >> 8);
    write_bits(burst, 116, 32, u32::from_be_bytes(fragment) as u64);
    write_bits(burst, 148, 8, cw & 0xFF);
}

/// Raw EMB codeword and the fragment from a voice burst.
pub fn read_embedded(burst: &Burst) -> (u16, [u8; 4]) {
    let cw = ((read_bits(burst, 108, 8) << 8) | read_bits(burst, 148, 8)) as u16;
    let frag = (read_bits(burst, 116, 32) as u32).to_be_bytes();
    (cw, frag)
}

// ---------------------------------------------------------------------------
// Voice bursts

/// Places three 72-bit AMBE frames around the centre: the inverse of
/// [`crate::dmr::ambe_blocks`]. The centre is left zero.
pub fn assemble_voice(frames: &[[u8; 9]; 3]) -> Burst {
    let mut burst = [0u8; BURST_LEN];
    for k in 0..72 {
        put_bit(&mut burst, k, bit(&frames[0], k));
        let mid = if k < 36 { 72 + k } else { 120 + k };
        put_bit(&mut burst, mid, bit(&frames[1], k));
        put_bit(&mut burst, 192 + k, bit(&frames[2], k));
    }
    burst
}

/// The three AMBE frames of a voice burst.
pub fn disassemble_voice(burst: &Burst) -> [[u8; 9]; 3] {
    ambe_blocks(burst)
}

pub fn voice_sync_burst(frames: &[[u8; 9]; 3], sync: Sync) -> Burst {
    let mut b = assemble_voice(frames);
    write_sync(&mut b, sync);
    b
}

pub fn voice_embedded_burst(frames: &[[u8; 9]; 3], emb: Emb, fragment: [u8; 4]) -> Burst {
    let mut b = assemble_voice(frames);
    write_embedded(&mut b, emb, fragment);
    b
}

// ---------------------------------------------------------------------------
// Transmit

/// Slot-type form for header and terminator bursts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SlotTypeStyle {
    /// ETSI codeword with the matching data type.
    #[default]
    Etsi,
    /// As in the captured vectors: data type 1 for both header
    /// and terminator, with slot-type bit 9 set. Verified for colour code 1
    /// only.
    Captured,
}

/// Slot-type bit 9 (of 20) as a codeword mask.
const REFERENCE_SLOT_DEVIATION: u32 = 1 << 10;

/// Generates the bursts of one outgoing voice call.
#[derive(Debug, Clone)]
pub struct VoiceTx {
    pub src: u32,
    pub dst: u32,
    pub private: bool,
    pub color_code: u8,
    pub source: Source,
    pub slot_type_style: SlotTypeStyle,
    /// Next superframe position, 0 (A) to 5 (F).
    position: u8,
}

impl VoiceTx {
    pub fn new(src: u32, dst: u32, private: bool, color_code: u8) -> VoiceTx {
        VoiceTx {
            src,
            dst,
            private,
            color_code,
            source: Source::Ms,
            slot_type_style: SlotTypeStyle::Etsi,
            position: 0,
        }
    }

    pub fn lc(&self) -> Lc {
        Lc::new(self.src, self.dst, self.private)
    }

    /// Restarts the superframe at burst A.
    pub fn reset(&mut self) {
        self.position = 0;
    }

    fn lc_burst(&self, kind: LcKind) -> Burst {
        let slot_cw = match self.slot_type_style {
            SlotTypeStyle::Etsi => SlotType {
                color_code: self.color_code,
                data_type: kind.data_type(),
            }
            .encode(),
            SlotTypeStyle::Captured => {
                SlotType {
                    color_code: self.color_code,
                    data_type: data_type::VOICE_LC_HEADER,
                }
                .encode()
                    ^ REFERENCE_SLOT_DEVIATION
            }
        };
        assemble_lc_burst(&self.lc(), kind, slot_cw, self.source.data_sync())
    }

    pub fn header(&self) -> Burst {
        self.lc_burst(LcKind::Header)
    }

    pub fn terminator(&self) -> Burst {
        self.lc_burst(LcKind::Terminator)
    }

    /// The next voice burst: A carries voice sync, B–E the embedded LC and
    /// F a null embedded message.
    pub fn voice(&mut self, frames: [[u8; 9]; 3]) -> (BurstKind, Burst) {
        let pos = self.position;
        self.position = (pos + 1) % 6;
        if pos == 0 {
            return (
                BurstKind::VoiceSync,
                voice_sync_burst(&frames, self.source.voice_sync()),
            );
        }
        let (lcss, fragment) = match pos {
            1..=4 => {
                let frags = embedded_lc_encode(&self.lc().to_bytes());
                let lcss = match pos {
                    1 => Lcss::First,
                    4 => Lcss::Last,
                    _ => Lcss::Continuation,
                };
                (lcss, frags[pos as usize - 1])
            }
            _ => (Lcss::Single, [0u8; 4]),
        };
        let emb = Emb {
            color_code: self.color_code,
            pi: false,
            lcss,
        };
        (
            BurstKind::Voice(pos),
            voice_embedded_burst(&frames, emb, fragment),
        )
    }
}

// ---------------------------------------------------------------------------
// Receive

/// Collects embedded LC fragments within one superframe. Fragments are
/// stored by burst position (B=1 … E=4) with a presence bitmap, positions
/// must increase, and the store is cleared at each new superframe, after E
/// and on any sequence break, so stale fragments never complete an LC.
#[derive(Debug, Clone, Default)]
pub struct EmbeddedCollector {
    frags: [[u8; 4]; 4],
    present: u8,
    last_position: u8,
}

impl EmbeddedCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start of a superframe (voice sync) or loss of sequence.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Offers the centre of voice burst `position` (1–5 for B–F). `emb` is
    /// `None` when the EMB failed to decode. Returns the nine LC bytes when
    /// burst E completes a validated embedded LC.
    pub fn push(&mut self, position: u8, emb: Option<Emb>, fragment: [u8; 4]) -> Option<[u8; 9]> {
        if !(1..=5).contains(&position) || position <= self.last_position {
            self.reset();
        }
        if position == 1 {
            self.reset();
        }
        self.last_position = position;
        let expected = match position {
            1 => Lcss::First,
            2 | 3 => Lcss::Continuation,
            4 => Lcss::Last,
            _ => {
                self.reset();
                return None;
            }
        };
        if emb.map(|e| e.lcss) == Some(expected) {
            self.frags[position as usize - 1] = fragment;
            self.present |= 1 << (position - 1);
        }
        if position == 4 {
            let complete = self.present == 0x0F;
            let frags = self.frags;
            self.reset();
            self.last_position = 4;
            if complete {
                return embedded_lc_decode(&frags);
            }
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RxEvent {
    Header(DecodedLc),
    Terminator(DecodedLc),
    Voice {
        frames: [[u8; 9]; 3],
        /// Voice LC recovered at burst E of a complete superframe.
        embedded_lc: Option<Lc>,
    },
    /// The burst failed FEC or colour-code validation.
    Invalid,
}

/// Decodes the bursts of incoming voice calls.
#[derive(Debug, Clone, Default)]
pub struct VoiceRx {
    /// When set, header/terminator and EMB colour codes must match.
    pub color_code: Option<u8>,
    collector: EmbeddedCollector,
}

impl VoiceRx {
    pub fn new() -> Self {
        Self::default()
    }

    fn cc_ok(&self, cc: u8) -> bool {
        self.color_code.is_none_or(|want| want == cc)
    }

    pub fn push(&mut self, kind: BurstKind, burst: &Burst) -> RxEvent {
        match kind {
            BurstKind::Header | BurstKind::Terminator => {
                self.collector.reset();
                match decode_lc_burst(burst) {
                    Some(d) if self.cc_ok(d.color_code) => {
                        if d.kind == LcKind::Terminator {
                            RxEvent::Terminator(d)
                        } else {
                            RxEvent::Header(d)
                        }
                    }
                    _ => RxEvent::Invalid,
                }
            }
            BurstKind::VoiceSync => {
                self.collector.reset();
                RxEvent::Voice {
                    frames: ambe_blocks(burst),
                    embedded_lc: None,
                }
            }
            BurstKind::Voice(n) => {
                let (cw, frag) = read_embedded(burst);
                let emb = Emb::decode(cw).filter(|e| self.cc_ok(e.color_code));
                let lc = self
                    .collector
                    .push(n, emb, frag)
                    .and_then(|b| Lc::from_bytes(&b));
                RxEvent::Voice {
                    frames: ambe_blocks(burst),
                    embedded_lc: lc,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_voice_and_data_are_complements() {
        let pairs = [
            (Sync::BsVoice, Sync::BsData),
            (Sync::MsVoice, Sync::MsData),
            (Sync::DirectVoiceTs1, Sync::DirectDataTs1),
            (Sync::DirectVoiceTs2, Sync::DirectDataTs2),
        ];
        for (v, d) in pairs {
            assert_eq!(v.pattern() ^ d.pattern(), 0xAAAA_AAAA_AAAA);
            assert!(v.is_voice() && !d.is_voice());
        }
        let mut b = [0u8; 33];
        write_sync(&mut b, Sync::MsData);
        b[15] ^= 0x01;
        assert_eq!(detect_sync(&b, 2), Some(Sync::MsData));
        assert_eq!(detect_sync(&[0u8; 33], 4), None);
    }

    #[test]
    fn golay_known_codewords() {
        // Derived from g(x) = x^11+x^10+x^6+x^5+x^4+x^2+1 plus even parity.
        assert_eq!(golay2087_encode(0x00), 0x0_0000);
        assert_eq!(golay2087_encode(0x01), 0x0_18EB);
        assert_eq!(golay2087_encode(0x02), 0x0_293E);
        assert_eq!(golay2087_encode(0x11), 0x1_1B8C);
        assert_eq!(golay2087_encode(0x12), 0x1_2A59);
    }

    #[test]
    fn golay_minimum_distance_and_repair() {
        let min = (1..=255u8)
            .map(|d| golay2087_encode(d).count_ones())
            .min()
            .unwrap();
        assert_eq!(min, 8);
        for d in [0x00u8, 0x11, 0x12, 0xA5, 0xFF] {
            let cw = golay2087_encode(d);
            assert_eq!(golay2087_decode(cw), Some(d));
            assert_eq!(golay2087_decode(cw ^ 0x8_0000), Some(d));
            assert_eq!(golay2087_decode(cw ^ 0x8_0401), Some(d));
            assert_eq!(golay2087_decode(cw ^ 0x0_1101), Some(d));
        }
    }

    #[test]
    fn qr_known_codewords_and_repair() {
        // EMB values from the colour-code rewrite fixture (CC 1, PI 0).
        let emb = |lcss| {
            Emb {
                color_code: 1,
                pi: false,
                lcss,
            }
            .encode()
        };
        assert_eq!(emb(Lcss::First), 0x1391);
        assert_eq!(emb(Lcss::Continuation), 0x1774);
        assert_eq!(emb(Lcss::Last), 0x1507);
        assert_eq!(emb(Lcss::Single), 0x11E2);
        let min = (1..128u8)
            .map(|d| qr16_7_encode(d).count_ones())
            .min()
            .unwrap();
        assert_eq!(min, 6);
        for d in 0..128u8 {
            let cw = qr16_7_encode(d);
            assert_eq!(qr16_7_decode(cw ^ 0x0100), Some(d));
            assert_eq!(qr16_7_decode(cw ^ 0x8001), Some(d));
        }
        let e = Emb {
            color_code: 7,
            pi: true,
            lcss: Lcss::Last,
        };
        assert_eq!(Emb::decode(e.encode() ^ 0x0010), Some(e));
    }

    #[test]
    fn hamming_codes_repair_single_errors() {
        for d in [0u16, 1, 0x2AA, 0x555, 0x7FF] {
            let cw = hamming15_11_encode(d);
            for j in 0..15 {
                assert_eq!(hamming15_11_decode(cw ^ (1 << j)), Some(d));
            }
            let cw = hamming16_11_encode(d);
            assert_eq!(hamming16_11_decode(cw), Some(d));
            for j in 0..16 {
                assert_eq!(hamming16_11_decode(cw ^ (1 << j)), Some(d));
            }
            assert_eq!(hamming16_11_decode(cw ^ 0b11), None);
            assert_eq!(hamming16_11_decode(cw ^ 0x8100), None);
        }
        for d in [0u16, 1, 0x155, 0x1FF] {
            let cw = hamming13_9_encode(d);
            for j in 0..13 {
                assert_eq!(hamming13_9_decode(cw ^ (1 << j)), Some(d));
            }
        }
        let min = (1..2048u16)
            .map(|d| hamming16_11_encode(d).count_ones())
            .min()
            .unwrap();
        assert_eq!(min, 4);
    }

    #[test]
    fn rs_generator_and_repair() {
        // (x+α)(x+α²)(x+α³) over GF(2^8)/0x11D.
        assert_eq!(rs_generator(), [0x0E, 0x38, 0x40]);
        let msg = [0x00, 0x00, 0x00, 0x00, 0x00, 0x5B, 0x12, 0xD6, 0x87];
        assert_eq!(rs12_9_parity(&msg), [0xCF, 0xA5, 0xD8]);
        let mut cw = [0u8; 12];
        cw[..9].copy_from_slice(&msg);
        cw[9..].copy_from_slice(&rs12_9_parity(&msg));
        assert_eq!(rs12_9_syndromes(&cw), [0; 3]);
        for pos in 0..12 {
            let mut bad = cw;
            bad[pos] ^= 0x5A;
            assert!(rs12_9_correct(&mut bad));
            assert_eq!(bad, cw);
        }
        let mut two = cw;
        two[0] ^= 1;
        two[5] ^= 0x80;
        assert!(!rs12_9_correct(&mut two));
    }

    #[test]
    fn bptc_round_trip_and_repair() {
        let data: [u8; 12] = [
            0x03, 0x10, 0x20, 0xAB, 0xCD, 0xEF, 0x01, 0x23, 0x45, 0x67, 0x89, 0xFE,
        ];
        let mut b = [0u8; 33];
        bptc196_96_encode(&data, &mut b);
        assert_eq!(bptc196_96_decode(&b), Some(data));
        for t in [0usize, 50, 97, 166, 200, 263] {
            let mut bad = b;
            bad[t / 8] ^= 0x80 >> (t % 8);
            assert_eq!(bptc196_96_decode(&bad), Some(data), "bit {t}");
        }
        // Three scattered errors are still repaired by row/column iteration.
        let mut bad = b;
        for t in [3usize, 120 + 68, 250] {
            bad[t / 8] ^= 0x80 >> (t % 8);
        }
        assert_eq!(bptc196_96_decode(&bad), Some(data));
    }

    #[test]
    fn lc_round_trip() {
        for lc in [
            Lc::new(1234567, 91, false),
            Lc::new(0xFFFFFF, 3_100_000 & 0xFFFFFF, true),
        ] {
            assert_eq!(Lc::from_bytes(&lc.to_bytes()), Some(lc));
            for kind in [LcKind::Header, LcKind::Terminator] {
                let mut b = encode_lc_burst(&lc, kind, 3, Sync::BsData);
                let d = decode_lc_burst(&b).unwrap();
                assert_eq!((d.kind, d.color_code, d.lc), (kind, 3, lc));
                b[2] ^= 0x10;
                b[30] ^= 0x01;
                assert_eq!(decode_lc_burst(&b).unwrap().lc, lc);
            }
        }
        let mut bad = Lc::new(1, 2, false).to_bytes();
        bad[0] = 0x04;
        assert_eq!(Lc::from_bytes(&bad), None);
    }

    #[test]
    fn embedded_lc_round_trip_and_repair() {
        let lc = Lc::new(2_345_678, 9990, true).to_bytes();
        let frags = embedded_lc_encode(&lc);
        assert_eq!(embedded_lc_decode(&frags), Some(lc));
        let mut bad = frags;
        bad[2][1] ^= 0x04;
        assert_eq!(embedded_lc_decode(&bad), Some(lc));
    }

    #[test]
    fn voice_assembly_inverts_ambe_blocks() {
        let frames: [[u8; 9]; 3] = [
            [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99],
            [0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6, 0x07, 0x18, 0x29],
            [0xFF, 0x00, 0xFF, 0x00, 0x5A, 0xA5, 0x3C, 0xC3, 0x81],
        ];
        let b = voice_sync_burst(&frames, Sync::MsVoice);
        assert_eq!(ambe_blocks(&b), frames);
        assert_eq!(detect_sync(&b, 0), Some(Sync::MsVoice));
        let emb = Emb {
            color_code: 1,
            pi: false,
            lcss: Lcss::First,
        };
        let b = voice_embedded_burst(&frames, emb, [1, 2, 3, 4]);
        assert_eq!(disassemble_voice(&b), frames);
        assert_eq!(read_embedded(&b), (0x1391, [1, 2, 3, 4]));
    }
}
