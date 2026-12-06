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

//! System Fusion reflector links (YSF on UDP 42000, FCS on UDP 62500) and
//! the Fusion radio-payload coding: frame information channel (FICH),
//! extended Golay (24,12), rate-1/2 convolutional code with a Viterbi
//! decoder, interleaving, the V/D voice and data channels and full-rate
//! header halves.
//!
//! [`YsfClient`] and [`FcsClient`] are sans-IO in the style of
//! [`crate::dmr::DmrClient`].

use std::sync::OnceLock;

use crate::reflector::{
    ambe49_reorder, ambe49_restore, field_text, fixed, from_bits, get_bit, min_width, set_bit, to_bits, LinkStatus,
    Timers, CLIENT_NAME,
};

pub const YSF_PORT: u16 = 42000;
pub const FCS_PORT: u16 = 62500;
/// Keepalive interval.
pub const POLL_MS: u64 = 5_000;
/// An open receive stream with no frames for this long is closed with `End`.
pub const RX_STREAM_TIMEOUT_MS: u64 = 1_000;

/// Radio payload length carried by YSFD and FCS datagrams.
pub const PAYLOAD_LEN: usize = 120;
/// Fusion frame synchronisation (payload bytes 0–4).
pub const SYNC: [u8; 5] = [0xD4, 0x71, 0xC9, 0x63, 0x4D];
/// Whitening sequence. The voice
/// path uses the first 13 bytes, the data channel the first 10.
pub const WHITENING: [u8; 20] = [
    0x93, 0xD7, 0x51, 0x21, 0x9C, 0x2F, 0x6C, 0xD0, 0xEF, 0x0F, 0xF8, 0x3D, 0xF1, 0x73, 0x20, 0x94, 0xED, 0x1E, 0x7C, 0xD8,
];
/// Offsets of the five 18-byte data/voice blocks in a payload.
pub const BLOCK_OFFSETS: [usize; 5] = [30, 48, 66, 84, 102];

// --------------------------------------------------------------------- CRC

/// CRC-16: polynomial `1021`, initial `0000`, no reflection, final XOR `FFFF`.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    !crc
}

// ------------------------------------------------------------------- Golay

const GOLAY_POLY: u32 = 0xC75;

/// Remainder of a 23-bit polynomial divided by [`GOLAY_POLY`].
fn golay_rem(mut x: u32) -> u32 {
    for bit in (11..23).rev() {
        if x & (1 << bit) != 0 {
            x ^= GOLAY_POLY << (bit - 11);
        }
    }
    x & 0x7FF
}

/// Extended Golay (24,12): 12 data bits, 11 check bits, even parity bit.
pub fn golay24_encode(data: u16) -> u32 {
    let d = (data & 0xFFF) as u32;
    let c23 = (d << 11) | golay_rem(d << 11);
    (c23 << 1) | (c23.count_ones() & 1)
}

/// Syndrome → lowest-weight error pattern, built once. The (23,12) code is
/// perfect, so the 2,048 patterns of weight 0–3 cover every syndrome.
fn golay_table() -> &'static [u32] {
    static T: OnceLock<Vec<u32>> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = vec![u32::MAX; 2048];
        let mut put = |e: u32| {
            let s = golay_rem(e) as usize;
            if t[s] == u32::MAX {
                t[s] = e;
            }
        };
        put(0);
        for a in 0..23 {
            put(1 << a);
            for b in a + 1..23 {
                put(1 << a | 1 << b);
                for c in b + 1..23 {
                    put(1 << a | 1 << b | 1 << c);
                }
            }
        }
        t
    })
}

/// Decode a 24-bit codeword, correcting up to three errors in the first 23
/// bits. Returns the data and the number of bits corrected (including a
/// parity-bit error). `None` when four errors are detected by parity.
pub fn golay24_decode(cw: u32) -> Option<(u16, u32)> {
    let c23 = (cw >> 1) & 0x7F_FFFF;
    let e = golay_table()[golay_rem(c23) as usize];
    let fixed23 = c23 ^ e;
    let parity_ok = (fixed23.count_ones() & 1) == (cw & 1);
    let errors = e.count_ones() + u32::from(!parity_ok);
    if errors > 3 {
        return None;
    }
    Some(((fixed23 >> 11) as u16, errors))
}

/// Decode a 23-bit Golay word (data in the top 12 bits), correcting up to
/// three errors. Returns the data and the number of bits corrected.
pub fn golay23_decode(c23: u32) -> (u16, u32) {
    let c23 = c23 & 0x7F_FFFF;
    let e = golay_table()[golay_rem(c23) as usize];
    (((c23 ^ e) >> 11) as u16, e.count_ones())
}

// ------------------------------------------------- convolution and Viterbi

/// Output pair for input `d` from state `s` (bit 0 = `d[i-1]` … bit 3 = `d[i-4]`).
fn conv_out(s: u8, d: bool) -> (bool, bool) {
    let h = |k: u8| (s >> k) & 1 == 1;
    (d ^ h(2) ^ h(3), d ^ h(0) ^ h(1) ^ h(3))
}

fn conv_next(s: u8, d: bool) -> u8 {
    ((s << 1) | u8::from(d)) & 0x0F
}

/// Rate-1/2 encoder starting from zero history.
pub fn conv_encode(bits: &[bool]) -> Vec<bool> {
    let mut s = 0u8;
    let mut out = Vec::with_capacity(bits.len() * 2);
    for &d in bits {
        let (a, b) = conv_out(s, d);
        out.push(a);
        out.push(b);
        s = conv_next(s, d);
    }
    out
}

/// Hard-decision 16-state Viterbi decoder for [`conv_encode`] output whose
/// input ended with four zero tail bits. Returns all decoded bits
/// (including the tail) and the path's bit-error count.
pub fn viterbi_decode(sym: &[bool]) -> (Vec<bool>, u32) {
    const INF: u32 = u32::MAX / 2;
    let n = sym.len() / 2;
    let mut metric = [INF; 16];
    metric[0] = 0;
    let mut from: Vec<[u8; 16]> = Vec::with_capacity(n);
    for i in 0..n {
        let mut next = [INF; 16];
        let mut prev = [0u8; 16];
        for s in 0..16u8 {
            if metric[s as usize] >= INF {
                continue;
            }
            for d in [false, true] {
                let (a, b) = conv_out(s, d);
                let m = metric[s as usize] + u32::from(a != sym[2 * i]) + u32::from(b != sym[2 * i + 1]);
                let ns = conv_next(s, d) as usize;
                if m < next[ns] {
                    next[ns] = m;
                    prev[ns] = s;
                }
            }
        }
        from.push(prev);
        metric = next;
    }
    let mut bits = vec![false; n];
    let mut s = 0u8;
    for i in (0..n).rev() {
        bits[i] = s & 1 == 1;
        s = from[i][s as usize];
    }
    (bits, metric[0])
}

/// Write convolved pair `i` of `n` at `2·(n/rows)·(i mod rows) + 2·⌊i/rows⌋`.
fn interleave(sym: &[bool], rows: usize) -> Vec<bool> {
    let n = sym.len() / 2;
    let stride = 2 * (n / rows);
    let mut out = vec![false; sym.len()];
    for i in 0..n {
        let p = stride * (i % rows) + 2 * (i / rows);
        out[p] = sym[2 * i];
        out[p + 1] = sym[2 * i + 1];
    }
    out
}

fn deinterleave(wire: &[bool], rows: usize) -> Vec<bool> {
    let n = wire.len() / 2;
    let stride = 2 * (n / rows);
    let mut out = vec![false; wire.len()];
    for i in 0..n {
        let p = stride * (i % rows) + 2 * (i / rows);
        out[2 * i] = wire[p];
        out[2 * i + 1] = wire[p + 1];
    }
    out
}

/// Append four zero tail bits, convolve and interleave.
fn protect(mut bits: Vec<bool>, rows: usize) -> Vec<u8> {
    bits.extend([false; 4]);
    from_bits(&interleave(&conv_encode(&bits), rows))
}

/// Reverse [`protect`]: returns the bits before the tail.
fn unprotect(wire: &[u8], data_bits: usize, rows: usize) -> Vec<bool> {
    let sym = to_bits(wire, (data_bits + 4) * 2);
    let (mut bits, _) = viterbi_decode(&deinterleave(&sym, rows));
    bits.truncate(data_bits);
    bits
}

/// Bytes followed by their big-endian [`crc16`].
fn with_crc(data: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    v.extend_from_slice(&crc16(data).to_be_bytes());
    v
}

fn check_crc(v: &[u8]) -> bool {
    let (d, c) = v.split_at(v.len() - 2);
    crc16(d).to_be_bytes() == [c[0], c[1]]
}

// -------------------------------------------------------------------- FICH

/// The four decoded FICH bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fich(pub [u8; 4]);

impl Fich {
    /// Frame information: 0 header, 1 communications, 2 terminator.
    pub fn fi(&self) -> u8 {
        self.0[0] >> 6
    }
    /// Frame number within the data-channel cycle (Yaesu FICH layout).
    pub fn frame_number(&self) -> u8 {
        (self.0[1] >> 3) & 0x07
    }
    /// Frame total: the last frame number of the cycle.
    pub fn frame_total(&self) -> u8 {
        self.0[1] & 0x07
    }
    /// Data type, the low two bits of byte 2. DT 3 is wide voice (`WV`).
    pub fn dt(&self) -> u8 {
        self.0[2] & 0x03
    }
    pub fn dg_id(&self) -> u8 {
        self.0[3] & 0x7F
    }
    /// Change DG-ID, keeping the high bit of byte 3.
    pub fn with_dg_id(self, dg: u8) -> Fich {
        let mut b = self.0;
        b[3] = (b[3] & 0x80) | (dg & 0x7F);
        Fich(b)
    }
}

/// Encode a FICH into its 25 wire bytes (payload bytes 5–29).
pub fn encode_fich(f: &Fich) -> [u8; 25] {
    let v = with_crc(&f.0);
    let mut bits = Vec::with_capacity(96);
    for w in 0..4 {
        let word = if w % 2 == 0 {
            (v[w / 2 * 3] as u16) << 4 | (v[w / 2 * 3 + 1] as u16) >> 4
        } else {
            ((v[w / 2 * 3 + 1] as u16) & 0x0F) << 8 | v[w / 2 * 3 + 2] as u16
        };
        let cw = golay24_encode(word);
        bits.extend((0..24).rev().map(|k| (cw >> k) & 1 == 1));
    }
    protect(bits, 5).try_into().expect("25 bytes")
}

/// Decode 25 FICH wire bytes, repairing channel errors, and verify the CRC.
pub fn decode_fich(wire: &[u8]) -> Option<Fich> {
    if wire.len() < 25 {
        return None;
    }
    let bits = unprotect(&wire[..25], 96, 5);
    let mut words = [0u16; 4];
    for (w, word) in words.iter_mut().enumerate() {
        let cw = bits[w * 24..w * 24 + 24].iter().fold(0u32, |a, &b| a << 1 | u32::from(b));
        *word = golay24_decode(cw)?.0;
    }
    let v = [
        (words[0] >> 4) as u8,
        ((words[0] & 0x0F) << 4 | words[1] >> 8) as u8,
        words[1] as u8,
        (words[2] >> 4) as u8,
        ((words[2] & 0x0F) << 4 | words[3] >> 8) as u8,
        words[3] as u8,
    ];
    check_crc(&v).then_some(Fich([v[0], v[1], v[2], v[3]]))
}

// ----------------------------------------------------- V/D voice and data

/// Encode one 49-bit AMBE frame (7 bytes) into the 13 voice bytes of a block.
pub fn encode_vd_voice(ambe: &[u8; 7]) -> [u8; 13] {
    let r = to_bits(&ambe49_reorder(ambe), 49);
    let mut bits = Vec::with_capacity(104);
    for &b in &r[..27] {
        bits.extend([b, b, b]);
    }
    bits.extend_from_slice(&r[27..]);
    bits.push(false);
    let mut packed = from_bits(&bits);
    for (b, w) in packed.iter_mut().zip(WHITENING) {
        *b ^= w;
    }
    let mut out = [0u8; 13];
    for i in 0..104 {
        set_bit(&mut out, 4 * (i % 26) + i / 26, get_bit(&packed, i));
    }
    out
}

/// Decode 13 voice bytes into a 49-bit AMBE frame, taking the majority of
/// each repeated triplet.
pub fn decode_vd_voice(wire: &[u8; 13]) -> [u8; 7] {
    decode_vd_voice_counted(wire).0
}

/// Protected bits in a V/D mode 2 voice frame (27 bits sent three times).
pub const VD_VOICE_PROTECTED: u32 = 81;

/// [`decode_vd_voice`], also returning the bits the majority vote corrected.
pub fn decode_vd_voice_counted(wire: &[u8; 13]) -> ([u8; 7], u32) {
    let mut packed = [0u8; 13];
    for i in 0..104 {
        set_bit(&mut packed, i, get_bit(wire, 4 * (i % 26) + i / 26));
    }
    for (b, w) in packed.iter_mut().zip(WHITENING) {
        *b ^= w;
    }
    let bits = to_bits(&packed, 103);
    let mut r = Vec::with_capacity(49);
    let mut errors = 0;
    for t in 0..27 {
        let ones = bits[3 * t..3 * t + 3].iter().filter(|&&b| b).count();
        r.push(ones >= 2);
        errors += u32::from(ones == 1 || ones == 2);
    }
    r.extend_from_slice(&bits[81..103]);
    let mut frame = [0u8; 7];
    frame.copy_from_slice(&from_bits(&r));
    (ambe49_restore(&frame), errors)
}

/// Encode up to 10 data-channel bytes (space padded) into 25 bytes.
pub fn encode_data_channel(data: &[u8]) -> [u8; 25] {
    let mut d = [b' '; 10];
    let n = data.len().min(10);
    d[..n].copy_from_slice(&data[..n]);
    for (b, w) in d.iter_mut().zip(WHITENING) {
        *b ^= w;
    }
    protect(to_bits(&with_crc(&d), 96), 5).try_into().expect("25 bytes")
}

/// Decode 25 data-channel bytes; `None` when the CRC fails.
pub fn decode_data_channel(wire: &[u8; 25]) -> Option<[u8; 10]> {
    let v = from_bits(&unprotect(wire, 96, 5));
    if !check_crc(&v) {
        return None;
    }
    let mut d = [0u8; 10];
    for i in 0..10 {
        d[i] = v[i] ^ WHITENING[i];
    }
    Some(d)
}

/// Radio model from a decoded data-channel frame 6 or 7.
pub fn radio_model(frame_number: u8, data: &[u8; 10]) -> Option<u8> {
    (matches!(frame_number, 6 | 7) && matches!(data[5], 0x55 | 0x54 | 0x53 | 0x03)).then_some(data[4])
}

/// Encode one 20-byte full-rate header half into 45 bytes.
pub fn encode_full_rate_half(half: &[u8; 20]) -> [u8; 45] {
    let mut d = *half;
    for (b, w) in d.iter_mut().zip(WHITENING) {
        *b ^= w;
    }
    protect(to_bits(&with_crc(&d), 176), 9).try_into().expect("45 bytes")
}

/// Decode a 45-byte full-rate half; `None` when its CRC fails.
pub fn decode_full_rate_half(wire: &[u8; 45]) -> Option<[u8; 20]> {
    let v = from_bits(&unprotect(wire, 176, 9));
    if !check_crc(&v) {
        return None;
    }
    let mut d = [0u8; 20];
    for i in 0..20 {
        d[i] = v[i] ^ WHITENING[i];
    }
    Some(d)
}

/// Outbound header halves: ten asterisks and the source callsign, then the
/// local callsign twice.
pub fn tx_header_halves(source: &str, local: &str) -> ([u8; 20], [u8; 20]) {
    let mut a = [b'*'; 20];
    a[10..].copy_from_slice(&fixed(source, 10, b' '));
    let mut b = [0u8; 20];
    b[..10].copy_from_slice(&fixed(local, 10, b' '));
    b[10..].copy_from_slice(&fixed(local, 10, b' '));
    (a, b)
}

// ----------------------------------------------------------------- payload

/// Assemble a payload from a FICH and five 18-byte blocks.
pub fn build_payload(fich: &Fich, blocks: &[[u8; 18]; 5]) -> [u8; PAYLOAD_LEN] {
    let mut p = [0u8; PAYLOAD_LEN];
    p[..5].copy_from_slice(&SYNC);
    p[5..30].copy_from_slice(&encode_fich(fich));
    for (o, b) in BLOCK_OFFSETS.iter().zip(blocks) {
        p[*o..*o + 18].copy_from_slice(b);
    }
    p
}

pub fn payload_fich(p: &[u8]) -> Option<Fich> {
    decode_fich(p.get(5..30)?)
}

/// V/D payload: 25 coded data-channel bytes spread over the five blocks,
/// each followed by one coded AMBE frame.
pub fn vd_payload(fich: &Fich, data: &[u8; 25], voice: &[[u8; 7]; 5]) -> [u8; PAYLOAD_LEN] {
    let mut blocks = [[0u8; 18]; 5];
    for (k, b) in blocks.iter_mut().enumerate() {
        b[..5].copy_from_slice(&data[k * 5..k * 5 + 5]);
        b[5..].copy_from_slice(&encode_vd_voice(&voice[k]));
    }
    build_payload(fich, &blocks)
}

/// The five AMBE frames of a V/D payload.
pub fn vd_voice(p: &[u8; PAYLOAD_LEN]) -> [[u8; 7]; 5] {
    vd_voice_counted(p).0
}

/// [`vd_voice`], also returning the bits corrected in the five frames.
pub fn vd_voice_counted(p: &[u8; PAYLOAD_LEN]) -> ([[u8; 7]; 5], u32) {
    let mut errors = 0;
    let frames = BLOCK_OFFSETS.map(|o| {
        let mut w = [0u8; 13];
        w.copy_from_slice(&p[o + 5..o + 18]);
        let (f, e) = decode_vd_voice_counted(&w);
        errors += e;
        f
    });
    (frames, errors)
}

/// The decoded data channel of a V/D payload.
pub fn vd_data(p: &[u8; PAYLOAD_LEN]) -> Option<[u8; 10]> {
    let mut w = [0u8; 25];
    for (k, o) in BLOCK_OFFSETS.iter().enumerate() {
        w[k * 5..k * 5 + 5].copy_from_slice(&p[*o..*o + 5]);
    }
    decode_data_channel(&w)
}

/// Header/terminator payload carrying two full-rate halves: nine bytes of
/// half one then nine of half two in each block.
/// VW (voice full rate, DT 3) payload: five IMBE frames, each channel coded
/// into an 18-byte voice channel at the five block positions.
pub fn vw_payload(fich: &Fich, voices: &[[u8; 11]; 5]) -> [u8; PAYLOAD_LEN] {
    build_payload(fich, &voices.map(|v| crate::imbe_fec::encode(&v)))
}

/// The IMBE frames of a VW payload. The first frame after the header (frame
/// number 0 of a 2-frame cycle) carries data plus two voice channels, in
/// the last two positions; every other frame carries five.
pub fn vw_voice(fich: &Fich, p: &[u8; PAYLOAD_LEN]) -> Vec<[u8; 11]> {
    vw_voice_counted(fich, p).0
}

/// [`vw_voice`], also returning the bits corrected (out of
/// [`crate::imbe_fec::PROTECTED`] per frame).
pub fn vw_voice_counted(fich: &Fich, p: &[u8; PAYLOAD_LEN]) -> (Vec<[u8; 11]>, u32) {
    let first = if fich.frame_number() == 0 && fich.frame_total() == 1 { 3 } else { 0 };
    let mut errors = 0;
    let frames = BLOCK_OFFSETS[first..]
        .iter()
        .map(|&o| {
            let mut w = [0u8; 18];
            w.copy_from_slice(&p[o..o + 18]);
            let (f, e) = crate::imbe_fec::decode(&w);
            errors += e;
            f
        })
        .collect();
    (frames, errors)
}

pub fn full_rate_payload(fich: &Fich, h1: &[u8; 20], h2: &[u8; 20]) -> [u8; PAYLOAD_LEN] {
    let (a, b) = (encode_full_rate_half(h1), encode_full_rate_half(h2));
    let mut blocks = [[0u8; 18]; 5];
    for (k, blk) in blocks.iter_mut().enumerate() {
        blk[..9].copy_from_slice(&a[k * 9..k * 9 + 9]);
        blk[9..].copy_from_slice(&b[k * 9..k * 9 + 9]);
    }
    build_payload(fich, &blocks)
}

/// Both halves of a full-rate payload, each independently checked.
pub fn full_rate_halves(p: &[u8; PAYLOAD_LEN]) -> (Option<[u8; 20]>, Option<[u8; 20]>) {
    let mut a = [0u8; 45];
    let mut b = [0u8; 45];
    for (k, o) in BLOCK_OFFSETS.iter().enumerate() {
        a[k * 9..k * 9 + 9].copy_from_slice(&p[*o..*o + 9]);
        b[k * 9..k * 9 + 9].copy_from_slice(&p[*o + 9..*o + 18]);
    }
    (decode_full_rate_half(&a), decode_full_rate_half(&b))
}

// ------------------------------------------------------------ YSF network

/// `YSFP` keepalive: callsign right-padded with spaces to at least 10.
pub fn ysf_poll(callsign: &str) -> Vec<u8> {
    let mut p = b"YSFP".to_vec();
    p.extend(min_width(callsign, 10));
    p
}

pub const YSF_LOGOUT: &[u8; 4] = b"YSFU";
pub const YSF_STATUS_REQUEST: &[u8; 4] = b"YSFS";

/// Room name from a `YSFS` reply (offset 9, 15 bytes).
pub fn ysf_room_name(d: &[u8]) -> Option<String> {
    if !d.starts_with(b"YSFS") || d.len() < 10 {
        return None;
    }
    let end = d.len().min(24);
    Some(field_text(&d[9..end]))
}

/// `YSFO`: 10-character callsign and 36-character options, space padded.
pub fn ysf_options(callsign: &str, options: &str) -> Vec<u8> {
    let mut p = b"YSFO".to_vec();
    p.extend(fixed(callsign, 10, b' '));
    p.extend(fixed(options, 36, b' '));
    p
}

/// Station details sent in `YSFI`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationInfo {
    pub callsign: String,
    pub rx_hz: u64,
    pub tx_hz: u64,
    pub locator: String,
    pub status: String,
    pub dmr_id: u32,
}

/// 80-byte `YSFI`. The client-name field carries `RedDV`.
pub fn ysf_info(s: &StationInfo) -> Vec<u8> {
    let mut p = b"YSFI".to_vec();
    p.extend(fixed(&s.callsign, 10, b' '));
    p.extend(fixed(&s.rx_hz.to_string(), 9, b' '));
    p.extend(fixed(&s.tx_hz.to_string(), 9, b' '));
    p.extend(fixed(&s.locator, 6, b' '));
    p.extend(fixed(&s.status, 20, b' '));
    p.extend(fixed(CLIENT_NAME, 12, b' '));
    p.extend(fixed(&s.dmr_id.to_string(), 10, b' '));
    p
}

/// A 155-byte `YSFD` datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ysfd {
    pub gateway: String,
    pub source: String,
    pub dest: String,
    /// Seven-bit frame counter.
    pub seq: u8,
    /// End of transmission, bit 0 of byte 34 (public YSF behaviour).
    pub eot: bool,
    pub payload: [u8; PAYLOAD_LEN],
}

impl Ysfd {
    pub const LEN: usize = 155;

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut p = b"YSFD".to_vec();
        p.extend(fixed(&self.gateway, 10, b' '));
        p.extend(fixed(&self.source, 10, b' '));
        p.extend(fixed(&self.dest, 10, b' '));
        p.push((self.seq & 0x7F) << 1 | u8::from(self.eot));
        p.extend_from_slice(&self.payload);
        p
    }

    pub fn parse(d: &[u8]) -> Option<Ysfd> {
        if d.len() < Self::LEN || !d.starts_with(b"YSFD") {
            return None;
        }
        let mut payload = [0u8; PAYLOAD_LEN];
        payload.copy_from_slice(&d[35..155]);
        Some(Ysfd {
            gateway: field_text(&d[4..14]),
            source: field_text(&d[14..24]),
            dest: field_text(&d[24..34]),
            seq: d[34] >> 1,
            eot: d[34] & 1 != 0,
            payload,
        })
    }
}

// ------------------------------------------------------------ FCS network

/// `<host-key>.xreflector.net` from a reflector ID such as `FCS00401`.
pub fn fcs_host(reflector: &str) -> String {
    let key: String = reflector.chars().take(6).collect();
    format!("{}.xreflector.net", key.to_ascii_lowercase())
}

/// Reflector identifier: host key and two-digit module (`00`–`99`).
pub fn fcs_reflector_id(host_key: &str, module: u8) -> String {
    format!("{host_key}{:02}", module.min(99))
}

/// Trailing bytes of the FCS keepalive. Interoperability: a fixed value
/// as seen in captured traffic; its meaning is not documented.
pub const FCS_PING_TRAILER: [u8; 2] = [0x74, 0x9C];

/// 25-byte FCS keepalive: `PING`, callsign (6), reflector (8), NUL,
/// session bytes twice, [`FCS_PING_TRAILER`].
pub fn fcs_ping(callsign: &str, reflector: &str, session: [u8; 2]) -> Vec<u8> {
    let mut p = b"PING".to_vec();
    p.extend(fixed(callsign, 6, b' '));
    p.extend(fixed(reflector, 8, b' '));
    p.push(0);
    p.extend_from_slice(&session);
    p.extend_from_slice(&session);
    p.extend_from_slice(&FCS_PING_TRAILER);
    p
}

pub const FCS_CLOSE: &[u8; 11] = b"CLOSE      ";

/// A 130-byte FCS data datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FcsData {
    pub payload: [u8; PAYLOAD_LEN],
    pub seq: u8,
    pub reflector: String,
}

impl FcsData {
    pub const LEN: usize = 130;

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut p = self.payload.to_vec();
        p.push((self.seq & 0x7F) << 1);
        p.extend(fixed(&self.reflector, 8, b' '));
        p.push(0);
        p
    }

    pub fn parse(d: &[u8]) -> Option<FcsData> {
        if d.len() != Self::LEN {
            return None;
        }
        let mut payload = [0u8; PAYLOAD_LEN];
        payload.copy_from_slice(&d[..120]);
        Some(FcsData { payload, seq: d[120] >> 1, reflector: field_text(&d[121..129]) })
    }
}

// ----------------------------------------------------------------- events

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YsfEvent {
    Send(Vec<u8>),
    /// Close and reopen the socket before the next send.
    Reopen,
    Status(LinkStatus),
    /// Start of a received transmission (header frame, or the first
    /// communications frame on late entry). Callsigns may be empty when
    /// FCS late entry gives no header.
    Header { source: String, dest: String, fich: Fich },
    /// A communications frame with a valid FICH. Use [`vd_voice`] and
    /// [`vd_data`] for DT 1/2 frames.
    Voice { fich: Fich, seq: u8, payload: [u8; PAYLOAD_LEN] },
    End,
}

#[derive(Debug, Default)]
struct Rx {
    active: bool,
    last: u64,
}

impl Rx {
    fn end(&mut self) -> Vec<YsfEvent> {
        if std::mem::take(&mut self.active) {
            vec![YsfEvent::End]
        } else {
            Vec::new()
        }
    }

    /// `names` gives (source, dest) from the network envelope, if any.
    fn on_payload(&mut self, now: u64, names: Option<(String, String)>, seq: u8, eot: bool, p: &[u8; PAYLOAD_LEN]) -> Vec<YsfEvent> {
        self.last = now;
        let Some(fich) = payload_fich(p) else {
            // Invalid FICH: no voice, but honour the envelope's end flag.
            return if eot { self.end() } else { Vec::new() };
        };
        let mut ev = Vec::new();
        match fich.fi() {
            0 | 1 => {
                if !self.active {
                    self.active = true;
                    let (source, dest) = names.unwrap_or_else(|| {
                        if fich.fi() != 0 {
                            return (String::new(), String::new());
                        }
                        match full_rate_halves(p).0 {
                            Some(h) => (field_text(&h[10..20]), field_text(&h[..10])),
                            None => (String::new(), String::new()),
                        }
                    });
                    ev.push(YsfEvent::Header { source, dest, fich });
                }
                if fich.fi() == 1 {
                    ev.push(YsfEvent::Voice { fich, seq, payload: *p });
                }
                if eot {
                    ev.extend(self.end());
                }
            }
            _ => ev.extend(self.end()),
        }
        ev
    }

    fn tick(&mut self, now: u64) -> Vec<YsfEvent> {
        if self.active && now.saturating_sub(self.last) >= RX_STREAM_TIMEOUT_MS {
            self.end()
        } else {
            Vec::new()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FusionState {
    Idle,
    Linking,
    Linked,
}

// -------------------------------------------------------------- YSF client

/// YSF reflector session. Liveness: a `YSFP` reply refreshes it; after
/// [`crate::reflector::PONG_TIMEOUT_MS`] the client reports `Reconnecting`,
/// reopens the socket and links again.
#[derive(Debug)]
pub struct YsfClient {
    pub callsign: String,
    /// Displayed room name: the catalog name until `YSFS` supplies one.
    pub room: String,
    /// Sent as `YSFI` after each link when set.
    pub info: Option<StationInfo>,
    state: FusionState,
    timers: Timers,
    reconnecting: bool,
    rx: Rx,
    tx_seq: u8,
}

impl YsfClient {
    pub fn new(callsign: &str, room: &str) -> Self {
        YsfClient {
            callsign: callsign.trim().to_string(),
            room: room.trim().to_string(),
            info: None,
            state: FusionState::Idle,
            timers: Timers::default(),
            reconnecting: false,
            rx: Rx::default(),
            tx_seq: 0,
        }
    }

    pub fn state(&self) -> FusionState {
        self.state
    }

    pub fn start(&mut self, now: u64) -> Vec<YsfEvent> {
        self.state = FusionState::Linking;
        self.timers.reset(now);
        let mut ev = Vec::new();
        if !self.reconnecting {
            ev.push(YsfEvent::Status(LinkStatus::Linking(self.room.clone())));
        }
        ev.push(YsfEvent::Send(ysf_poll(&self.callsign)));
        ev
    }

    pub fn stop(&mut self) -> Vec<YsfEvent> {
        let was = self.state;
        self.state = FusionState::Idle;
        self.reconnecting = false;
        let mut ev = self.rx.end();
        if was != FusionState::Idle {
            ev.push(YsfEvent::Send(YSF_LOGOUT.to_vec()));
        }
        ev.push(YsfEvent::Status(LinkStatus::NotLinked));
        ev
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<YsfEvent> {
        if self.state == FusionState::Idle {
            return Vec::new();
        }
        if d.starts_with(b"YSFP") {
            self.timers.last_heard = now;
            if self.state == FusionState::Linking {
                self.state = FusionState::Linked;
                self.reconnecting = false;
                let mut ev = vec![YsfEvent::Status(LinkStatus::Linked(self.room.clone()))];
                ev.push(YsfEvent::Send(YSF_STATUS_REQUEST.to_vec()));
                if let Some(info) = &self.info {
                    ev.push(YsfEvent::Send(ysf_info(info)));
                }
                return ev;
            }
            return Vec::new();
        }
        if d.starts_with(b"YSFS") {
            if let Some(name) = ysf_room_name(d).filter(|n| !n.is_empty() && *n != self.room) {
                self.room = name;
                if self.state == FusionState::Linked {
                    return vec![YsfEvent::Status(LinkStatus::Linked(self.room.clone()))];
                }
            }
            return Vec::new();
        }
        if self.state == FusionState::Linked {
            if let Some(f) = Ysfd::parse(d) {
                return self.rx.on_payload(now, Some((f.source, f.dest)), f.seq, f.eot, &f.payload);
            }
        }
        // `YSFQ` and anything else: nothing to do.
        Vec::new()
    }

    pub fn tick(&mut self, now: u64) -> Vec<YsfEvent> {
        match self.state {
            FusionState::Idle => Vec::new(),
            FusionState::Linked if self.timers.expired(now) => {
                let mut ev = self.rx.end();
                ev.push(YsfEvent::Status(LinkStatus::Reconnecting));
                ev.push(YsfEvent::Reopen);
                self.reconnecting = true;
                ev.extend(self.start(now));
                ev
            }
            _ => {
                let mut ev = self.rx.tick(now);
                if self.timers.due(now, POLL_MS) {
                    ev.push(YsfEvent::Send(ysf_poll(&self.callsign)));
                }
                ev
            }
        }
    }

    /// Wrap an outbound radio payload. The local callsign fills both source
    /// fields and the destination is `ALL`.
    pub fn tx_frame(&mut self, payload: &[u8; PAYLOAD_LEN], eot: bool) -> Vec<u8> {
        let f = Ysfd {
            gateway: self.callsign.clone(),
            source: self.callsign.clone(),
            dest: "ALL".into(),
            seq: self.tx_seq,
            eot,
            payload: *payload,
        };
        self.tx_seq = if eot { 0 } else { (self.tx_seq + 1) & 0x7F };
        f.to_bytes()
    }
}

// -------------------------------------------------------------- FCS client

/// FCS reflector session. `ONLINE` links; any recognised datagram
/// refreshes liveness. Expiry reconnects like YSF.
#[derive(Debug)]
pub struct FcsClient {
    pub callsign: String,
    /// Full reflector identifier, e.g. `FCS00401`.
    pub reflector: String,
    pub session: [u8; 2],
    state: FusionState,
    timers: Timers,
    reconnecting: bool,
    rx: Rx,
    tx_seq: u8,
}

impl FcsClient {
    pub fn new(callsign: &str, reflector: &str, session: [u8; 2]) -> Self {
        FcsClient {
            callsign: callsign.trim().to_string(),
            reflector: reflector.trim().to_string(),
            session,
            state: FusionState::Idle,
            timers: Timers::default(),
            reconnecting: false,
            rx: Rx::default(),
            tx_seq: 0,
        }
    }

    pub fn state(&self) -> FusionState {
        self.state
    }

    fn ping(&self) -> YsfEvent {
        YsfEvent::Send(fcs_ping(&self.callsign, &self.reflector, self.session))
    }

    pub fn start(&mut self, now: u64) -> Vec<YsfEvent> {
        self.state = FusionState::Linking;
        self.timers.reset(now);
        let mut ev = Vec::new();
        if !self.reconnecting {
            ev.push(YsfEvent::Status(LinkStatus::Linking(self.reflector.clone())));
        }
        ev.push(self.ping());
        ev
    }

    pub fn stop(&mut self) -> Vec<YsfEvent> {
        let was = self.state;
        self.state = FusionState::Idle;
        self.reconnecting = false;
        let mut ev = self.rx.end();
        if was != FusionState::Idle {
            ev.push(YsfEvent::Send(FCS_CLOSE.to_vec()));
        }
        ev.push(YsfEvent::Status(LinkStatus::NotLinked));
        ev
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<YsfEvent> {
        if self.state == FusionState::Idle {
            return Vec::new();
        }
        if d.starts_with(b"ONLINE") {
            self.timers.last_heard = now;
            if self.state == FusionState::Linking {
                self.state = FusionState::Linked;
                self.reconnecting = false;
                return vec![YsfEvent::Status(LinkStatus::Linked(self.reflector.clone()))];
            }
            return Vec::new();
        }
        if d.starts_with(b"PING") {
            self.timers.last_heard = now;
            return Vec::new();
        }
        if self.state == FusionState::Linked {
            if let Some(f) = FcsData::parse(d) {
                self.timers.last_heard = now;
                return self.rx.on_payload(now, None, f.seq, false, &f.payload);
            }
        }
        Vec::new()
    }

    pub fn tick(&mut self, now: u64) -> Vec<YsfEvent> {
        match self.state {
            FusionState::Idle => Vec::new(),
            FusionState::Linked if self.timers.expired(now) => {
                let mut ev = self.rx.end();
                ev.push(YsfEvent::Status(LinkStatus::Reconnecting));
                ev.push(YsfEvent::Reopen);
                self.reconnecting = true;
                ev.extend(self.start(now));
                ev
            }
            _ => {
                let mut ev = self.rx.tick(now);
                if self.timers.due(now, POLL_MS) {
                    ev.push(self.ping());
                }
                ev
            }
        }
    }

    pub fn tx_frame(&mut self, payload: &[u8; PAYLOAD_LEN], last: bool) -> Vec<u8> {
        let f = FcsData { payload: *payload, seq: self.tx_seq, reflector: self.reflector.clone() };
        self.tx_seq = if last { 0 } else { (self.tx_seq + 1) & 0x7F };
        f.to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reflector::hex;

    const FICH_A: &str = "116177E49322321ABF99D0606AC4B96020FCD2EE7D7D263CB3";
    const FICH_B: &str = "F599D69D656E3E20FC9D70B0BCF264AD10A705E1C5DE106B33";

    #[test]
    fn crc_vectors() {
        assert_eq!(crc16(&[0x24, 0x04, 0x02, 0x2A]), 0x3DCA);
        assert_eq!(crc16(&[0x87, 0x01, 0x02, 0x63]), 0x7E7D);
    }

    #[test]
    fn golay_vectors_and_repair() {
        for (w, c) in [(0x001, 0x0018EB), (0x002, 0x00293E), (0x123, 0x1230AC), (0xFFF, 0xFFFFFF)] {
            assert_eq!(golay24_encode(w), c, "word {w:03X}");
            assert_eq!(golay24_decode(c), Some((w, 0)));
        }
        let c = golay24_encode(0x5A5);
        assert_eq!(golay24_decode(c ^ 0x80_0000), Some((0x5A5, 1)));
        assert_eq!(golay24_decode(c ^ 0x80_0410), Some((0x5A5, 3)));
        assert_eq!(golay24_decode(c ^ 0x00_0001), Some((0x5A5, 1)));
        assert_eq!(golay24_decode(c ^ 0x80_0411), None, "four errors are detected");
    }

    #[test]
    fn fich_fixtures_both_directions() {
        for (data, wire) in [([0x24, 0x04, 0x02, 0x2A], FICH_A), ([0x87, 0x01, 0x02, 0x63], FICH_B)] {
            assert_eq!(encode_fich(&Fich(data)).to_vec(), hex(wire));
            assert_eq!(decode_fich(&hex(wire)), Some(Fich(data)));
        }
        let f = Fich([0x87, 0x01, 0x02, 0x63]);
        assert_eq!((f.fi(), f.dt(), f.dg_id()), (2, 2, 0x63));
        let g = Fich([0x24, 0x04, 0x02, 0xAA]).with_dg_id(5);
        assert_eq!(g.0[3], 0x85);
    }

    #[test]
    fn fich_repairs_corrupted_bits() {
        let wire = hex(FICH_A);
        // Scattered single-bit errors are corrected by the trellis decoder.
        for positions in [vec![0usize], vec![7, 77, 150], vec![3, 40, 90, 130, 180, 199]] {
            let mut w = wire.clone();
            for p in &positions {
                w[p / 8] ^= 0x80 >> (p % 8);
            }
            assert_eq!(decode_fich(&w), Some(Fich([0x24, 0x04, 0x02, 0x2A])), "flips at {positions:?}");
        }
        // Every single-bit error and every two-bit burst, at any position.
        for p in 0..200 {
            for len in [1, 2, 3] {
                let mut w = wire.clone();
                for q in p..(p + len).min(200) {
                    w[q / 8] ^= 0x80 >> (q % 8);
                }
                if len < 3 {
                    assert_eq!(decode_fich(&w), Some(Fich([0x24, 0x04, 0x02, 0x2A])), "burst {len} at {p}");
                } else {
                    // Never accept a wrong FICH, whatever the outcome.
                    assert!(matches!(decode_fich(&w), None | Some(Fich([0x24, 0x04, 0x02, 0x2A]))));
                }
            }
        }
        // Garbage fails the CRC instead of yielding a wrong FICH.
        let mut w = wire.clone();
        for b in w.iter_mut().take(12) {
            *b ^= 0x5A;
        }
        assert_ne!(decode_fich(&w), Some(Fich([0x24, 0x04, 0x02, 0x2A])));
    }

    #[test]
    fn data_channel_hello_fixture() {
        let w = encode_data_channel(b"HELLO");
        assert_eq!(w.to_vec(), hex("F29F236E4589C0FA06043ABE55744507C1D7E0FFE739F1D914"));
        assert_eq!(&decode_data_channel(&w).unwrap(), b"HELLO     ");
        let mut bad = w;
        bad[3] ^= 0x10;
        bad[20] ^= 0x01;
        assert_eq!(&decode_data_channel(&bad).unwrap(), b"HELLO     ");
    }

    #[test]
    fn full_rate_fixtures() {
        let mut a = [b' '; 20];
        a[..11].copy_from_slice(b"HELLO WORLD");
        let b: [u8; 20] = *b"12345678901234567890";
        let ea = encode_full_rate_half(&a);
        let eb = encode_full_rate_half(&b);
        assert_eq!(ea.to_vec(), hex("EF2E23C0168CBE7C88B72B51FA46972F5B8E75ACD803981116DFE8DDEF042055CE499DD6FD93F60F23E7F90190"));
        assert_eq!(eb.to_vec(), hex("C342E8A0C64DFC5D369AAEA20F9A9EC764ABC075A1A8EDBD8FA474550124279D994D627800AA2DB29CBB956037"));
        let f = Fich([0x00, 0x00, 0x00, 0x00]);
        let mut p = full_rate_payload(&f, &a, &b);
        assert_eq!(full_rate_halves(&p), (Some(a), Some(b)));
        // Invert the first nine-byte chunk of half one: it fails, half two survives.
        for x in &mut p[30..39] {
            *x = !*x;
        }
        assert_eq!(full_rate_halves(&p), (None, Some(b)));
    }

    #[test]
    fn voice_channel_round_trip_with_errors() {
        let frames = [
            [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0x80],
            [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x80],
            [0; 7],
            [0xB0, 0xC0, 0xD0, 0xE0, 0xF0, 0x01, 0x80],
            [0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0x00],
        ];
        for f in frames {
            let w = encode_vd_voice(&f);
            assert_eq!(decode_vd_voice(&w), f);
            // One error in a repeated triplet: majority vote restores it.
            let mut bad = w;
            bad[0] ^= 0x80; // wire bit 0 = coded bit 0, the first copy of bit 0
            assert_eq!(decode_vd_voice(&bad), f);
        }
        let fich = Fich([0x40, 0x00, 0x02, 0x00]);
        let data = encode_data_channel(b"N0CALL");
        let p = vd_payload(&fich, &data, &frames);
        assert_eq!(&p[..5], &SYNC);
        assert_eq!(payload_fich(&p), Some(fich));
        assert_eq!(vd_voice(&p), frames);
        assert_eq!(&vd_data(&p).unwrap(), b"N0CALL    ");
    }

    #[test]
    fn ysf_messages() {
        assert_eq!(ysf_poll("N0CALL"), b"YSFPN0CALL    ");
        assert_eq!(ysf_poll("N0CALL-ABCDE"), b"YSFPN0CALL-ABCDE");
        let info = StationInfo {
            callsign: "N0CALL".into(),
            rx_hz: 434_300_000,
            tx_hz: 434_300_000,
            locator: "AB12cd".into(),
            status: "A very long status text here".into(),
            dmr_id: 1_234_567,
        };
        let p = ysf_info(&info);
        assert_eq!(p.len(), 80);
        assert_eq!(&p[4..14], b"N0CALL    ");
        assert_eq!(&p[38..58], b"A very long status t");
        assert_eq!(&p[58..70], b"RedDV       ");
        assert_eq!(ysf_options("N0CALL", "opt").len(), 50);
        let f = Ysfd { gateway: "N0CALL".into(), source: "N0CALL".into(), dest: "ALL".into(), seq: 5, eot: false, payload: [3; 120] };
        let b = f.to_bytes();
        assert_eq!((b.len(), b[34]), (155, 10));
        assert_eq!(&b[24..34], b"ALL       ");
        assert_eq!(Ysfd::parse(&b), Some(f));
    }

    #[test]
    fn fcs_messages() {
        assert_eq!(fcs_ping("N0CALL", "FCS00401", [0x39, 0x30]), hex("50494E474E3043414C4C46435330303430310039303930749C"));
        assert_eq!(FCS_CLOSE.len(), 11);
        assert_eq!(fcs_host("FCS00401"), "fcs004.xreflector.net");
        assert_eq!(fcs_reflector_id("FCS004", 1), "FCS00401");
        let d = FcsData { payload: [9; 120], seq: 3, reflector: "FCS00401".into() };
        let b = d.to_bytes();
        assert_eq!((b.len(), b[120], b[129]), (130, 6, 0));
        assert_eq!(&b[121..129], b"FCS00401");
        assert_eq!(FcsData::parse(&b), Some(d));
    }

    fn room_reply(name: &str) -> Vec<u8> {
        let mut r = b"YSFS12345".to_vec();
        r.extend(fixed(name, 16, b' '));
        r.extend(fixed("Description", 14, b' '));
        r.extend_from_slice(b"003");
        r
    }

    #[test]
    fn ysf_link_room_and_reconnect() {
        let mut c = YsfClient::new("N0CALL", "Catalog Name");
        let ev = c.start(0);
        assert_eq!(ev, vec![YsfEvent::Status(LinkStatus::Linking("Catalog Name".into())), YsfEvent::Send(b"YSFPN0CALL    ".to_vec())]);
        let ev = c.on_datagram(10, b"YSFPREFLECTOR ");
        assert_eq!(ev[0], YsfEvent::Status(LinkStatus::Linked("Catalog Name".into())));
        assert_eq!(ev[1], YsfEvent::Send(b"YSFS".to_vec()));
        let ev = c.on_datagram(20, &room_reply("Test Room"));
        assert_eq!(ev, vec![YsfEvent::Status(LinkStatus::Linked("Test Room".into()))]);
        assert_eq!(c.tick(5_010), vec![YsfEvent::Send(ysf_poll("N0CALL"))]);
        c.on_datagram(5_020, b"YSFP");
        assert!(!c.tick(24_000).contains(&YsfEvent::Reopen));
        let ev = c.tick(25_020);
        assert_eq!(ev, vec![YsfEvent::Status(LinkStatus::Reconnecting), YsfEvent::Reopen, YsfEvent::Send(ysf_poll("N0CALL"))]);
        let ev = c.on_datagram(25_100, b"YSFP");
        assert_eq!(ev[0], YsfEvent::Status(LinkStatus::Linked("Test Room".into())));
        let ev = c.stop();
        assert_eq!(ev, vec![YsfEvent::Send(b"YSFU".to_vec()), YsfEvent::Status(LinkStatus::NotLinked)]);
    }

    #[test]
    fn ysf_receive_call() {
        let mut c = YsfClient::new("N0CALL", "Room");
        c.start(0);
        c.on_datagram(1, b"YSFP");
        let (h1, h2) = tx_header_halves("N1TEST", "N1TEST");
        let hdr = full_rate_payload(&Fich([0x00, 0x00, 0x00, 0x00]), &h1, &h2);
        let frame = |seq, eot, payload| Ysfd { gateway: "GW".into(), source: "N1TEST".into(), dest: "ALL".into(), seq, eot, payload }.to_bytes();
        let ev = c.on_datagram(2, &frame(0, false, hdr));
        assert!(matches!(&ev[..], [YsfEvent::Header { source, dest, .. }] if source == "N1TEST" && dest == "ALL"));
        let voice = vd_payload(&Fich([0x40, 0x00, 0x02, 0x00]), &encode_data_channel(b"N1TEST"), &[[0; 7]; 5]);
        let ev = c.on_datagram(3, &frame(1, false, voice));
        assert!(matches!(&ev[..], [YsfEvent::Voice { seq: 1, .. }]));
        let mut bad = voice;
        bad[5..30].fill(0xA5);
        assert!(c.on_datagram(4, &frame(2, false, bad)).is_empty(), "invalid FICH carries no voice");
        let term = full_rate_payload(&Fich([0x80, 0x00, 0x00, 0x00]), &h1, &h2);
        assert_eq!(c.on_datagram(5, &frame(3, true, term)), vec![YsfEvent::End]);
        let mut tx = c.tx_frame(&voice, false);
        assert_eq!(&tx[4..14], b"N0CALL    ");
        assert_eq!(&tx[14..24], b"N0CALL    ");
        tx = c.tx_frame(&voice, true);
        assert_eq!(tx[34], 1 << 1 | 1);
    }

    #[test]
    fn fcs_link_and_receive() {
        let mut c = FcsClient::new("N0CALL", "FCS00401", [0x39, 0x30]);
        let ev = c.start(0);
        assert_eq!(ev[1], YsfEvent::Send(hex("50494E474E3043414C4C46435330303430310039303930749C")));
        assert_eq!(c.on_datagram(5, b"ONLINE"), vec![YsfEvent::Status(LinkStatus::Linked("FCS00401".into()))]);
        let (h1, h2) = tx_header_halves("N1TEST", "N1TEST");
        let hdr = full_rate_payload(&Fich([0x00, 0x00, 0x00, 0x00]), &h1, &h2);
        let ev = c.on_datagram(6, &FcsData { payload: hdr, seq: 0, reflector: "FCS00401".into() }.to_bytes());
        assert!(matches!(&ev[..], [YsfEvent::Header { source, .. }] if source == "N1TEST"));
        assert_eq!(c.tick(1_100), vec![YsfEvent::End]);
        let ev = c.tick(30_000);
        assert_eq!(ev[0], YsfEvent::Status(LinkStatus::Reconnecting));
        assert_eq!(c.stop().first(), Some(&YsfEvent::Send(FCS_CLOSE.to_vec())));
    }
}
