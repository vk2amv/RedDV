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

//! D-STAR reflector links: DPlus (REF/XRF, UDP 20001), DCS (DCS/XLX/JPN,
//! UDP 30051) and DExtra (Vexillum, UDP 30001 by default), the radio header
//! check and slow-data text
//!
//! [`DStarClient`] is sans-IO in the style of [`crate::dmr::DmrClient`]:
//! feed it datagrams and clock ticks; it returns datagrams to send, link
//! status changes and received stream frames.
//!
//! Wire layout notes are taken from the public behaviour of
//! the DPlus and DCS protocols and are marked where they matter.

use crate::reflector::{field_text, fixed, LinkStatus, Timers, CLIENT_NAME};

pub const DPLUS_PORT: u16 = 20001;
pub const DCS_PORT: u16 = 30051;
pub const DEXTRA_PORT: u16 = 30001;
/// DExtra: RedDV answers the reflector's keepalive and sends its own this often.
pub const DEXTRA_KEEPALIVE_MS: u64 = 3_000;
/// Both adapters run a 1,500 ms state timer; RedDV retries link requests on it.
pub const STATE_TIMER_MS: u64 = 1_500;
/// An open receive stream with no frames for this long is closed with `End`.
pub const RX_STREAM_TIMEOUT_MS: u64 = 1_000;

// ---------------------------------------------------------------- header CRC

/// D-STAR header check: reflected CCITT polynomial (`8408`), initial `FFFF`,
/// complemented result. On the wire the low byte goes first.
pub fn header_crc(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
        }
    }
    !crc
}

/// The 41-byte radio header (JARL layout): three flag bytes, RPT2, RPT1,
/// YOUR, MY (8 bytes each), MY suffix (4) and the CRC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DStarHeader {
    pub flags: [u8; 3],
    /// Destination repeater (RPT2), e.g. `REF001 C` or `DCS001 A`.
    pub rpt2: String,
    /// Departure repeater (RPT1).
    pub rpt1: String,
    pub your: String,
    pub my: String,
    pub my_suffix: String,
}

impl DStarHeader {
    pub const LEN: usize = 41;

    /// Fields without the CRC (39 bytes).
    fn body(&self) -> Vec<u8> {
        let mut v = self.flags.to_vec();
        v.extend(fixed(&self.rpt2, 8, b' '));
        v.extend(fixed(&self.rpt1, 8, b' '));
        v.extend(fixed(&self.your, 8, b' '));
        v.extend(fixed(&self.my, 8, b' '));
        v.extend(fixed(&self.my_suffix, 4, b' '));
        v
    }

    pub fn to_bytes(&self) -> [u8; 41] {
        let body = self.body();
        let crc = header_crc(&body);
        let mut out = [0u8; 41];
        out[..39].copy_from_slice(&body);
        out[39..].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// Parse the 39 field bytes (CRC not required).
    pub fn from_fields(d: &[u8]) -> Option<DStarHeader> {
        if d.len() < 39 {
            return None;
        }
        Some(DStarHeader {
            flags: [d[0], d[1], d[2]],
            rpt2: field_text(&d[3..11]),
            rpt1: field_text(&d[11..19]),
            your: field_text(&d[19..27]),
            my: field_text(&d[27..35]),
            my_suffix: field_text(&d[35..39]),
        })
    }

    /// Parse a 41-byte header and report whether its CRC matched.
    pub fn parse(d: &[u8]) -> Option<(DStarHeader, bool)> {
        if d.len() < Self::LEN {
            return None;
        }
        let ok = header_crc(&d[..39]) == u16::from_le_bytes([d[39], d[40]]);
        Some((Self::from_fields(d)?, ok))
    }
}

// ----------------------------------------------------------------- slow data

/// Slow-data scrambler applied to each three-byte block.
pub const SLOW_SCRAMBLE: [u8; 3] = [0x70, 0x4F, 0x93];
/// Slow data carried by voice frame 0 of each superframe (sync).
pub const SLOW_SYNC: [u8; 3] = [0x55, 0x2D, 0x16];
/// Scrambled filler (`66 66 66`) sent after the eight text blocks.
pub const SLOW_FILLER: [u8; 3] = [0x16, 0x29, 0xF5];

fn scramble(b: [u8; 3]) -> [u8; 3] {
    [b[0] ^ SLOW_SCRAMBLE[0], b[1] ^ SLOW_SCRAMBLE[1], b[2] ^ SLOW_SCRAMBLE[2]]
}

/// The eight scrambled text blocks for a 20-character message, followed by
/// one filler block.
pub fn slow_text_blocks(text: &str) -> [[u8; 3]; 9] {
    let t = fixed(text, 20, b' ');
    let mut raw = Vec::with_capacity(24);
    for g in 0..4 {
        raw.push(0x40 + g as u8);
        raw.extend_from_slice(&t[g * 5..g * 5 + 5]);
    }
    let mut out = [[0u8; 3]; 9];
    for (i, block) in out.iter_mut().take(8).enumerate() {
        *block = scramble([raw[i * 3], raw[i * 3 + 1], raw[i * 3 + 2]]);
    }
    out[8] = SLOW_FILLER;
    out
}

/// Supplies the slow-data bytes for each transmitted voice frame: sync on
/// frame 0, then the text blocks and filler, restarting every superframe.
#[derive(Debug, Clone)]
pub struct SlowDataEncoder {
    blocks: [[u8; 3]; 9],
    next: usize,
}

impl SlowDataEncoder {
    pub fn new(text: &str) -> Self {
        SlowDataEncoder { blocks: slow_text_blocks(text), next: 0 }
    }

    /// Slow data for voice frame `seq` (0–20).
    pub fn block(&mut self, seq: u8) -> [u8; 3] {
        if seq == 0 {
            self.next = 0;
            return SLOW_SYNC;
        }
        let b = self.blocks[self.next.min(8)];
        self.next += 1;
        b
    }
}

/// Reassembles slow-data text from received voice frames.
#[derive(Debug, Clone, Default)]
pub struct SlowDataDecoder {
    first_half: Option<[u8; 3]>,
    text: [u8; 20],
    have: u8,
}

impl SlowDataDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Feed the slow data of voice frame `seq`. Returns the message once all
    /// four text groups have arrived.
    pub fn push(&mut self, seq: u8, block: [u8; 3]) -> Option<String> {
        if seq.is_multiple_of(21) {
            // Sync frame: re-align the half-block pairing.
            self.first_half = None;
            return None;
        }
        let b = scramble(block);
        if seq % 2 == 1 {
            self.first_half = Some(b);
            return None;
        }
        let a = self.first_half.take()?;
        if a[0] & 0xF0 != 0x40 {
            return None;
        }
        let g = (a[0] & 0x03) as usize;
        self.text[g * 5..g * 5 + 5].copy_from_slice(&[a[1], a[2], b[0], b[1], b[2]]);
        self.have |= 1 << g;
        if self.have == 0x0F {
            self.have = 0;
            return Some(field_text(&self.text));
        }
        None
    }
}

// ------------------------------------------------------- link command / route

/// A D-STAR link command: six-character identifier, module in the seventh
/// position and `L` (link) or `U` (unlink) in the eighth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkCommand {
    Link { reflector: String, module: char },
    Unlink,
}

pub fn format_link_command(reflector: &str, module: char) -> String {
    format!("{:<6.6}{module}L", reflector)
}

pub fn parse_link_command(cmd: &str) -> Option<LinkCommand> {
    let c: Vec<char> = cmd.chars().collect();
    if c.len() != 8 {
        return None;
    }
    match c[7].to_ascii_uppercase() {
        'U' => Some(LinkCommand::Unlink),
        'L' => {
            let reflector: String = c[..6].iter().collect::<String>().trim().to_string();
            let module = c[6].to_ascii_uppercase();
            if reflector.is_empty() || !module.is_ascii_alphabetic() {
                return None;
            }
            Some(LinkCommand::Link { reflector, module })
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    DPlus,
    Dcs,
    /// Raw DSVT frames, linked with an 11-byte request (Vexillum's D-STAR).
    DExtra,
}

impl Protocol {
    pub fn port(self) -> u16 {
        match self {
            Protocol::DPlus => DPLUS_PORT,
            Protocol::Dcs => DCS_PORT,
            Protocol::DExtra => DEXTRA_PORT,
        }
    }
}

/// Catalog search order for a link command.
pub const LOOKUP_ORDER: [&str; 5] = ["JPN", "REF", "DCS", "XRF", "XLX"];

/// Where a link command goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkTarget {
    /// Catalog family the identifier was found in.
    pub family: &'static str,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    /// Reflector name given to the adapter (`XLX` becomes `DCS`).
    pub reflector: String,
    pub module: char,
}

/// Resolve `<id><module>L` through the catalogs. `lookup(family, id)`
/// returns the host of a trimmed identifier in one catalog. The first
/// family in [`LOOKUP_ORDER`] that has the identifier wins.
pub fn resolve_link(cmd: &str, lookup: impl Fn(&str, &str) -> Option<String>) -> Result<LinkTarget, String> {
    let Some(LinkCommand::Link { reflector, module }) = parse_link_command(cmd) else {
        return Err(format!("Not a link command: {cmd:?}"));
    };
    for family in LOOKUP_ORDER {
        if let Some(host) = lookup(family, &reflector) {
            let protocol = if matches!(family, "REF" | "XRF") { Protocol::DPlus } else { Protocol::Dcs };
            let name = match reflector.strip_prefix("XLX") {
                Some(rest) if family == "XLX" => format!("DCS{rest}"),
                _ => reflector.clone(),
            };
            return Ok(LinkTarget { family, protocol, host, port: protocol.port(), reflector: name, module });
        }
    }
    Err(format!("No host for {reflector}"))
}

// ------------------------------------------------------------- stream frames

/// A received D-STAR stream frame, after the network envelope is removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Header { stream: u16, header: DStarHeader, crc_ok: bool },
    /// Nine AMBE bytes followed by three slow-data bytes.
    Voice { stream: u16, seq: u8, voice: [u8; 12] },
    End { stream: u16, seq: u8 },
}

/// AMBE silence and the end-of-stream pattern used in the last frame.
pub const AMBE_SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
pub const END_PATTERN: [u8; 6] = [0x55, 0x55, 0x55, 0x55, 0xC8, 0x7A];

// --------------------------------------------------------------------- DPlus

pub const DPLUS_CONNECT: [u8; 5] = [0x05, 0x00, 0x18, 0x00, 0x01];
pub const DPLUS_DISCONNECT: [u8; 5] = [0x05, 0x00, 0x18, 0x00, 0x00];
pub const DPLUS_KEEPALIVE: [u8; 3] = [0x03, 0x60, 0x00];
/// Client identifier in the DPlus authorization packet (bytes 20–27).
/// Interoperability: this is the standard DPlus value REF reflectors accept
/// from unregistered dongle-type clients, so RedDV sends it unchanged
/// instead of its own name.
pub const DPLUS_CLIENT_ID: &[u8; 8] = b"DV019999";

/// 28-byte DPlus authorization: `1C C0 04 00`, the callsign NUL-padded from
/// byte 4, and [`DPLUS_CLIENT_ID`] at 20–27.
pub fn dplus_login(callsign: &str) -> Vec<u8> {
    let mut p = vec![0x1C, 0xC0, 0x04, 0x00];
    p.extend(fixed(callsign.trim(), 16, 0));
    p.extend_from_slice(DPLUS_CLIENT_ID);
    p
}

/// DSVT envelope: `DSVT`, frame type, fixed routing bytes, stream ID, sequence.
fn dsvt(kind: u8, stream: u16, seq: u8) -> Vec<u8> {
    let mut v = b"DSVT".to_vec();
    v.extend_from_slice(&[kind, 0x00, 0x00, 0x00, 0x20, 0x00, 0x01, 0x02]);
    v.extend_from_slice(&stream.to_le_bytes());
    v.push(seq);
    v
}

fn dplus_wrap(dsvt: Vec<u8>) -> Vec<u8> {
    let mut v = vec![(dsvt.len() + 2) as u8, 0x80];
    v.extend(dsvt);
    v
}

/// 58-byte DPlus header frame.
pub fn dplus_header(stream: u16, header: &DStarHeader) -> Vec<u8> {
    let mut d = dsvt(0x10, stream, 0x80);
    d.extend_from_slice(&header.to_bytes());
    dplus_wrap(d)
}

/// 29-byte DPlus voice frame; `seq` is 0–20.
pub fn dplus_voice(stream: u16, seq: u8, voice: &[u8; 12]) -> Vec<u8> {
    let mut d = dsvt(0x20, stream, seq % 21);
    d.extend_from_slice(voice);
    dplus_wrap(d)
}

/// 32-byte DPlus end frame (sequence with bit `40`).
pub fn dplus_end(stream: u16, seq: u8) -> Vec<u8> {
    let mut d = dsvt(0x20, stream, (seq % 21) | 0x40);
    d.extend_from_slice(&AMBE_SILENCE);
    d.extend_from_slice(&END_PATTERN);
    dplus_wrap(d)
}

/// Parse a DPlus header (58), voice (29) or end (32) frame.
pub fn parse_dplus(d: &[u8]) -> Option<Frame> {
    if d.len() < 17 || d[1] != 0x80 || &d[2..6] != b"DSVT" || d[0] as usize != d.len() {
        return None;
    }
    let stream = u16::from_le_bytes([d[14], d[15]]);
    let seq = d[16];
    match (d.len(), d[6]) {
        (58, 0x10) => {
            let (header, crc_ok) = DStarHeader::parse(&d[17..58])?;
            Some(Frame::Header { stream, header, crc_ok })
        }
        (32, 0x20) => Some(Frame::End { stream, seq: seq & 0x1F }),
        (29, 0x20) if seq & 0x40 != 0 => Some(Frame::End { stream, seq: seq & 0x1F }),
        (29, 0x20) => {
            let mut voice = [0u8; 12];
            voice.copy_from_slice(&d[17..29]);
            Some(Frame::Voice { stream, seq, voice })
        }
        _ => None,
    }
}

// ----------------------------------------------------------------------- DCS

/// Free-form metadata shown by DCS reflector dashboards.
pub fn dcs_client_html() -> String {
    format!("<b>{CLIENT_NAME}</b> digital voice client")
}

fn dcs_station(callsign: &str) -> Vec<u8> {
    fixed(&callsign.trim().chars().take(7).collect::<String>(), 8, b' ')
}

/// `DCS001 A`: seven-character reflector name and the module.
fn dcs_target(reflector: &str, module: char) -> Vec<u8> {
    let mut v = fixed(reflector.trim(), 7, b' ');
    v.push(module as u8);
    v
}

/// 519-byte DCS login: callsign (8), local module, destination module, NUL,
/// destination name with module (8), client HTML, NUL padding.
pub fn dcs_login(callsign: &str, local_module: char, reflector: &str, module: char) -> Vec<u8> {
    let mut p = dcs_station(callsign);
    p.push(local_module as u8);
    p.push(module as u8);
    p.push(0);
    p.extend(dcs_target(reflector, module));
    p.extend_from_slice(dcs_client_html().as_bytes());
    p.resize(519, 0);
    p
}

/// 19-byte DCS unlink: the login layout with a space as destination module.
/// Layout from public DCS behaviour.
pub fn dcs_logout(callsign: &str, local_module: char, reflector: &str) -> Vec<u8> {
    let mut p = dcs_station(callsign);
    p.push(local_module as u8);
    p.push(b' ');
    p.push(0);
    p.extend(dcs_target(reflector, ' '));
    p
}

/// 17-byte reply to a 22-byte reflector poll: callsign padded to seven,
/// local module, NUL, destination (`DCS001 A`).
pub fn dcs_poll_reply(callsign: &str, local_module: char, reflector: &str, module: char) -> Vec<u8> {
    let mut p = fixed(callsign.trim(), 7, b' ');
    p.push(local_module as u8);
    p.push(0);
    p.extend(dcs_target(reflector, module));
    p
}

/// A 100-byte DCS voice datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DcsVoice {
    pub header: DStarHeader,
    pub stream: u16,
    /// Frame sequence 0–20 (without the end bit).
    pub seq: u8,
    pub end: bool,
    pub voice: [u8; 12],
    /// 24-bit frame counter for the whole transmission.
    pub counter: u32,
}

impl DcsVoice {
    pub const LEN: usize = 100;

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut p = b"0001".to_vec();
        p.extend(self.header.body());
        p.extend_from_slice(&self.stream.to_le_bytes());
        p.push((self.seq % 21) | if self.end { 0x40 } else { 0 });
        p.extend_from_slice(&self.voice);
        p.extend_from_slice(&self.counter.to_le_bytes()[..3]);
        // Bytes 61–99 are left zero.
        p.resize(Self::LEN, 0);
        p
    }

    pub fn parse(d: &[u8]) -> Option<DcsVoice> {
        // At least 100 bytes: some servers append data (xlxd also accepts longer packets).
        if d.len() < Self::LEN || &d[..4] != b"0001" {
            return None;
        }
        let mut voice = [0u8; 12];
        voice.copy_from_slice(&d[46..58]);
        Some(DcsVoice {
            header: DStarHeader::from_fields(&d[4..43])?,
            stream: u16::from_le_bytes([d[43], d[44]]),
            seq: d[45] & 0x1F,
            end: d[45] & 0x40 != 0,
            voice,
            counter: u32::from_le_bytes([d[58], d[59], d[60], 0]),
        })
    }
}

// -------------------------------------------------------------------- DExtra
//
// From Vexillum's DExtra reference page: an 11-byte link request (callsign,
// local module, reflector module, revision 0); the reflector answers with
// 14 bytes ending `ACK\0` (or `NAK\0`). A space as the reflector module
// unlinks. Both ends send a 9-byte keepalive (callsign and a NUL) and the
// reflector drops a client it has not heard from for 30 s. Voice travels
// as raw DSVT frames: 56-byte header, 27-byte voice, the sequence's `40`
// bit marking the last frame.

/// 11-byte DExtra link (or, with module `' '`, unlink) request.
pub fn dextra_link(callsign: &str, local_module: char, module: char) -> Vec<u8> {
    let mut p = fixed(callsign.trim(), 8, b' ');
    p.push(local_module as u8);
    p.push(module as u8);
    p.push(0);
    p
}

/// 9-byte DExtra keepalive.
pub fn dextra_keepalive(callsign: &str) -> Vec<u8> {
    let mut p = fixed(callsign.trim(), 8, b' ');
    p.push(0);
    p
}

pub fn dextra_header(stream: u16, header: &DStarHeader) -> Vec<u8> {
    let mut d = dsvt(0x10, stream, 0x80);
    d.extend_from_slice(&header.to_bytes());
    d
}

pub fn dextra_voice(stream: u16, seq: u8, voice: &[u8; 12]) -> Vec<u8> {
    let mut d = dsvt(0x20, stream, seq % 21);
    d.extend_from_slice(voice);
    d
}

/// The last frame: silence, the end pattern's first bytes, sequence bit `40`.
pub fn dextra_end(stream: u16, seq: u8) -> Vec<u8> {
    let mut d = dsvt(0x20, stream, (seq % 21) | 0x40);
    d.extend_from_slice(&AMBE_SILENCE);
    d.extend_from_slice(&END_PATTERN[..3]);
    d
}

/// Parse a raw DSVT header (56) or voice (27, or 30 with the full end pattern) frame.
pub fn parse_dsvt(d: &[u8]) -> Option<Frame> {
    if d.len() < 15 || &d[..4] != b"DSVT" {
        return None;
    }
    let stream = u16::from_le_bytes([d[12], d[13]]);
    let seq = d[14];
    match (d.len(), d[4]) {
        (56, 0x10) => {
            let (header, crc_ok) = DStarHeader::parse(&d[15..56])?;
            Some(Frame::Header { stream, header, crc_ok })
        }
        (27 | 30, 0x20) if seq & 0x40 != 0 => Some(Frame::End { stream, seq: seq & 0x1F }),
        (27, 0x20) => {
            let mut voice = [0u8; 12];
            voice.copy_from_slice(&d[15..27]);
            Some(Frame::Voice { stream, seq, voice })
        }
        _ => None,
    }
}

// -------------------------------------------------------------------- client

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DStarEvent {
    Send(Vec<u8>),
    /// Close and reopen the socket before the next send.
    Reopen,
    Status(LinkStatus),
    /// Start of a received stream. `crc_ok` is `None` for DCS, which
    /// carries no header CRC.
    Header { stream: u16, header: DStarHeader, crc_ok: Option<bool> },
    /// Nine AMBE bytes and three slow-data bytes.
    Voice { stream: u16, seq: u8, ambe: [u8; 9], slow: [u8; 3] },
    /// Slow-data text decoded from the current stream.
    Text(String),
    End { stream: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DStarState {
    Idle,
    /// DPlus: connect sent, waiting for the echo.
    Connecting,
    /// DPlus: authorization sent. DCS: login sent.
    Authorising,
    Linked,
}

#[derive(Debug)]
pub struct DStarClient {
    pub protocol: Protocol,
    pub callsign: String,
    pub local_module: char,
    /// Reflector name (`REF001`, `DCS001`) without module.
    pub reflector: String,
    pub module: char,
    state: DStarState,
    timers: Timers,
    reconnecting: bool,
    rx_stream: Option<u16>,
    rx_last: u64,
    /// Streams dropped because they belong to another module (DPlus).
    other_modules: std::collections::VecDeque<u16>,
    slow: SlowDataDecoder,
    last_text: Option<String>,
    tx: Option<TxStream>,
}

#[derive(Debug, Clone)]
struct TxStream {
    header: DStarHeader,
    stream: u16,
    seq: u8,
    counter: u32,
}

impl DStarClient {
    pub fn new(protocol: Protocol, callsign: &str, local_module: char, reflector: &str, module: char) -> Self {
        DStarClient {
            protocol,
            callsign: callsign.trim().to_string(),
            local_module,
            reflector: reflector.trim().to_string(),
            module,
            state: DStarState::Idle,
            timers: Timers::default(),
            reconnecting: false,
            rx_stream: None,
            other_modules: std::collections::VecDeque::new(),
            rx_last: 0,
            slow: SlowDataDecoder::new(),
            last_text: None,
            tx: None,
        }
    }

    /// Build a client from a resolved link command.
    pub fn for_target(t: &LinkTarget, callsign: &str, local_module: char) -> Self {
        Self::new(t.protocol, callsign, local_module, &t.reflector, t.module)
    }

    pub fn state(&self) -> DStarState {
        self.state
    }

    /// Displayed name, e.g. `DCS001 A`.
    pub fn target_name(&self) -> String {
        format!("{:<7}{}", self.reflector, self.module)
    }

    fn request(&self) -> Vec<u8> {
        match (self.protocol, self.state) {
            (Protocol::DPlus, DStarState::Connecting) => DPLUS_CONNECT.to_vec(),
            (Protocol::DPlus, _) => dplus_login(&self.callsign),
            (Protocol::Dcs, _) => dcs_login(&self.callsign, self.local_module, &self.reflector, self.module),
            (Protocol::DExtra, _) => dextra_link(&self.callsign, self.local_module, self.module),
        }
    }

    pub fn start(&mut self, now: u64) -> Vec<DStarEvent> {
        self.state = match self.protocol {
            Protocol::DPlus => DStarState::Connecting,
            Protocol::Dcs | Protocol::DExtra => DStarState::Authorising,
        };
        self.timers.reset(now);
        let mut ev = Vec::new();
        if !self.reconnecting {
            ev.push(DStarEvent::Status(LinkStatus::Linking(self.target_name())));
        }
        ev.push(DStarEvent::Send(self.request()));
        ev
    }

    pub fn stop(&mut self) -> Vec<DStarEvent> {
        let was = self.state;
        self.state = DStarState::Idle;
        self.reconnecting = false;
        self.tx = None;
        let mut ev = self.close_rx();
        if was != DStarState::Idle {
            ev.push(DStarEvent::Send(match self.protocol {
                Protocol::DPlus => DPLUS_DISCONNECT.to_vec(),
                Protocol::Dcs => dcs_logout(&self.callsign, self.local_module, &self.reflector),
                Protocol::DExtra => dextra_link(&self.callsign, self.local_module, ' '),
            }));
        }
        ev.push(DStarEvent::Status(LinkStatus::NotLinked));
        ev
    }

    fn close_rx(&mut self) -> Vec<DStarEvent> {
        self.rx_stream.take().map(|stream| DStarEvent::End { stream }).into_iter().collect()
    }

    fn linked(&mut self, now: u64) -> Vec<DStarEvent> {
        self.state = DStarState::Linked;
        self.reconnecting = false;
        self.timers.reset(now);
        vec![DStarEvent::Status(LinkStatus::Linked(self.target_name()))]
    }

    fn reconnect(&mut self, now: u64) -> Vec<DStarEvent> {
        let mut ev = self.close_rx();
        ev.push(DStarEvent::Status(LinkStatus::Reconnecting));
        ev.push(DStarEvent::Reopen);
        self.reconnecting = true;
        ev.extend(self.start(now));
        ev
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<DStarEvent> {
        if self.state == DStarState::Idle {
            return Vec::new();
        }
        match self.protocol {
            Protocol::DPlus => self.on_dplus(now, d),
            Protocol::Dcs => self.on_dcs(now, d),
            Protocol::DExtra => self.on_dextra(now, d),
        }
    }

    fn on_dextra(&mut self, now: u64, d: &[u8]) -> Vec<DStarEvent> {
        match d.len() {
            14 if self.state == DStarState::Authorising => match &d[10..13] {
                b"ACK" => self.linked(now),
                // NAK: refused.
                _ => {
                    self.state = DStarState::Idle;
                    self.reconnecting = false;
                    vec![DStarEvent::Status(LinkStatus::NotLinked)]
                }
            },
            // Revision-2 style acknowledgement: the request echoed with the modules swapped.
            11 if self.state == DStarState::Authorising && d[9] != b' ' && d[10] == 0 => self.linked(now),
            9 => {
                self.timers.last_heard = now;
                Vec::new()
            }
            _ if self.state == DStarState::Linked => match parse_dsvt(d) {
                Some(f) => {
                    self.timers.last_heard = now;
                    self.on_frame(now, f, true)
                }
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn on_dplus(&mut self, now: u64, d: &[u8]) -> Vec<DStarEvent> {
        match d.len() {
            5 if d[..4] == DPLUS_CONNECT[..4] => {
                if d[4] == 0x01 && self.state == DStarState::Connecting {
                    self.state = DStarState::Authorising;
                    self.timers.reset(now);
                    return vec![DStarEvent::Send(self.request())];
                }
                if d[4] == 0x00 && self.state == DStarState::Linked {
                    // The reflector dropped the link.
                    self.state = DStarState::Idle;
                    let mut ev = self.close_rx();
                    ev.push(DStarEvent::Status(LinkStatus::NotLinked));
                    return ev;
                }
                Vec::new()
            }
            8 if self.state == DStarState::Authorising => {
                if &d[4..8] == b"BUSY" {
                    // A direct BUSY reply closes the session.
                    self.state = DStarState::Idle;
                    self.reconnecting = false;
                    return vec![DStarEvent::Status(LinkStatus::Busy), DStarEvent::Status(LinkStatus::NotLinked)];
                }
                if d[4..6] == *b"OK" {
                    return self.linked(now);
                }
                // Any other reply (e.g. `FAIL`) is a refusal.
                self.state = DStarState::Idle;
                self.reconnecting = false;
                vec![DStarEvent::Status(LinkStatus::NotLinked)]
            }
            3 if d == DPLUS_KEEPALIVE => {
                self.timers.last_heard = now;
                if self.state == DStarState::Linked {
                    vec![DStarEvent::Send(DPLUS_KEEPALIVE.to_vec())]
                } else {
                    Vec::new()
                }
            }
            _ if self.state == DStarState::Linked => match parse_dplus(d) {
                Some(f) => {
                    self.timers.last_heard = now;
                    self.on_frame(now, f, true)
                }
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn on_dcs(&mut self, now: u64, d: &[u8]) -> Vec<DStarEvent> {
        match d.len() {
            14 => match &d[10..13] {
                b"ACK" if self.state == DStarState::Authorising => self.linked(now),
                // NAK: stay linking; the state timer sends another login.
                _ => Vec::new(),
            },
            22 => {
                self.timers.last_heard = now;
                vec![DStarEvent::Send(dcs_poll_reply(&self.callsign, self.local_module, &self.reflector, self.module))]
            }
            n if n >= DcsVoice::LEN && self.state == DStarState::Linked => {
                let Some(v) = DcsVoice::parse(d) else { return Vec::new() };
                self.timers.last_heard = now;
                let mut ev = Vec::new();
                if self.rx_stream != Some(v.stream) {
                    ev.extend(self.close_rx());
                    ev.extend(self.on_frame(now, Frame::Header { stream: v.stream, header: v.header, crc_ok: true }, false));
                }
                let f = if v.end { Frame::End { stream: v.stream, seq: v.seq } } else { Frame::Voice { stream: v.stream, seq: v.seq, voice: v.voice } };
                ev.extend(self.on_frame(now, f, false));
                ev
            }
            _ => Vec::new(),
        }
    }

    /// The module a header is for, when it names the linked reflector in RPT2
    /// or RPT1 (`REF001 C` → `C`).
    fn header_module(&self, h: &DStarHeader) -> Option<char> {
        [&h.rpt2, &h.rpt1].into_iter().find_map(|r| {
            let c: Vec<char> = r.chars().collect();
            let name: String = c.iter().take(7).collect();
            (c.len() >= 8 && name.trim().eq_ignore_ascii_case(&self.reflector)).then(|| c[7].to_ascii_uppercase())
        })
    }

    fn skip_stream(&mut self, stream: u16) {
        if !self.other_modules.contains(&stream) {
            if self.other_modules.len() >= 16 {
                self.other_modules.pop_front();
            }
            self.other_modules.push_back(stream);
        }
    }

    fn on_frame(&mut self, now: u64, f: Frame, has_crc: bool) -> Vec<DStarEvent> {
        // A DPlus link does not tell the reflector the module, so REF
        // reflectors send every module's traffic; keep only ours.
        let dplus = self.protocol == Protocol::DPlus;
        match &f {
            Frame::Header { stream, header, .. } if dplus => {
                if self.header_module(header).is_some_and(|m| m != self.module.to_ascii_uppercase()) {
                    self.skip_stream(*stream);
                    return Vec::new();
                }
                self.other_modules.retain(|s| s != stream);
            }
            Frame::Voice { stream, .. } | Frame::End { stream, .. } if dplus => {
                if self.other_modules.contains(stream) {
                    return Vec::new();
                }
                // Voice whose header we missed: its module is unknown, so wait for a header.
                if self.rx_stream.is_none() {
                    return Vec::new();
                }
            }
            _ => {}
        }
        self.rx_last = now;
        match f {
            Frame::Header { stream, header, crc_ok } => {
                if self.rx_stream == Some(stream) {
                    return Vec::new(); // repeated header
                }
                let mut ev = self.close_rx();
                self.rx_stream = Some(stream);
                self.slow.reset();
                self.last_text = None;
                ev.push(DStarEvent::Header { stream, header, crc_ok: has_crc.then_some(crc_ok) });
                ev
            }
            Frame::Voice { stream, seq, voice } => {
                if self.rx_stream.is_some_and(|s| s != stream) {
                    return Vec::new(); // a second stream while one is open
                }
                self.rx_stream = Some(stream);
                let mut ambe = [0u8; 9];
                ambe.copy_from_slice(&voice[..9]);
                let slow = [voice[9], voice[10], voice[11]];
                let mut ev = vec![DStarEvent::Voice { stream, seq, ambe, slow }];
                if let Some(t) = self.slow.push(seq, slow) {
                    if self.last_text.as_deref() != Some(t.as_str()) {
                        self.last_text = Some(t.clone());
                        ev.push(DStarEvent::Text(t));
                    }
                }
                ev
            }
            Frame::End { stream, .. } => {
                if self.rx_stream == Some(stream) {
                    self.close_rx()
                } else {
                    Vec::new()
                }
            }
        }
    }

    pub fn tick(&mut self, now: u64) -> Vec<DStarEvent> {
        match self.state {
            DStarState::Idle => Vec::new(),
            DStarState::Linked => {
                if self.timers.expired(now) {
                    return self.reconnect(now);
                }
                // DExtra: the reflector drops a client it has not heard from in 30 s.
                if self.protocol == Protocol::DExtra && self.timers.due(now, DEXTRA_KEEPALIVE_MS) {
                    return vec![DStarEvent::Send(dextra_keepalive(&self.callsign))];
                }
                if self.rx_stream.is_some() && now.saturating_sub(self.rx_last) >= RX_STREAM_TIMEOUT_MS {
                    return self.close_rx();
                }
                Vec::new()
            }
            _ => {
                // Retry the outstanding request (DCS NAK keeps retrying).
                if self.timers.due(now, STATE_TIMER_MS) {
                    vec![DStarEvent::Send(self.request())]
                } else {
                    Vec::new()
                }
            }
        }
    }

    // ---- transmit

    /// Begin a transmission. Returns the datagrams to send now (the DPlus
    /// header; DCS repeats the header in every voice datagram instead).
    pub fn begin_tx(&mut self, stream: u16, header: DStarHeader) -> Vec<Vec<u8>> {
        let out = match self.protocol {
            Protocol::DPlus => vec![dplus_header(stream, &header)],
            Protocol::DExtra => vec![dextra_header(stream, &header)],
            Protocol::Dcs => Vec::new(),
        };
        self.tx = Some(TxStream { header, stream, seq: 0, counter: 0 });
        out
    }

    fn dcs_frame(tx: &TxStream, voice: [u8; 12], end: bool) -> Vec<u8> {
        DcsVoice { header: tx.header.clone(), stream: tx.stream, seq: tx.seq, end, voice, counter: tx.counter }.to_bytes()
    }

    /// One voice frame: nine AMBE bytes plus three slow-data bytes. Use
    /// [`SlowDataEncoder::block`] with [`DStarClient::tx_seq`] for the latter.
    pub fn tx_voice(&mut self, ambe: [u8; 9], slow: [u8; 3]) -> Vec<Vec<u8>> {
        let protocol = self.protocol;
        let Some(tx) = self.tx.as_mut() else { return Vec::new() };
        let mut voice = [0u8; 12];
        voice[..9].copy_from_slice(&ambe);
        voice[9..].copy_from_slice(&slow);
        let out = match protocol {
            Protocol::DPlus => dplus_voice(tx.stream, tx.seq, &voice),
            Protocol::DExtra => dextra_voice(tx.stream, tx.seq, &voice),
            Protocol::Dcs => Self::dcs_frame(tx, voice, false),
        };
        tx.seq = (tx.seq + 1) % 21;
        tx.counter = (tx.counter + 1) & 0xFF_FFFF;
        vec![out]
    }

    /// Sequence number the next [`DStarClient::tx_voice`] call will use.
    pub fn tx_seq(&self) -> u8 {
        self.tx.as_ref().map_or(0, |t| t.seq)
    }

    pub fn end_tx(&mut self) -> Vec<Vec<u8>> {
        let Some(tx) = self.tx.take() else { return Vec::new() };
        let out = match self.protocol {
            Protocol::DPlus => dplus_end(tx.stream, tx.seq),
            Protocol::DExtra => dextra_end(tx.stream, tx.seq),
            Protocol::Dcs => {
                let mut voice = [0u8; 12];
                voice[..9].copy_from_slice(&AMBE_SILENCE);
                voice[9..].copy_from_slice(&END_PATTERN[..3]);
                Self::dcs_frame(&tx, voice, true)
            }
        };
        vec![out]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reflector::hex;

    fn header() -> DStarHeader {
        DStarHeader {
            flags: [0, 0, 0],
            rpt2: "DCS001 A".into(),
            rpt1: "N0CALL D".into(),
            your: "CQCQCQ".into(),
            my: "N0CALL".into(),
            my_suffix: "RDV".into(),
        }
    }

    #[test]
    fn dextra_links_keeps_alive_and_carries_voice() {
        let mut c = DStarClient::new(Protocol::DExtra, "N0CALL", 'D', "XRF757", 'C');
        let ev = c.start(0);
        assert_eq!(ev[1], DStarEvent::Send(b"N0CALL  DC\0".to_vec()));
        let mut ack = b"N0CALL  DC".to_vec();
        ack.extend_from_slice(b"ACK\0");
        assert!(c.on_datagram(10, &ack).contains(&DStarEvent::Status(LinkStatus::Linked("XRF757 C".into()))));
        // Keepalives both ways keep the link.
        assert!(c.on_datagram(2_000, b"XRF757  \0").is_empty());
        assert_eq!(c.tick(3_100), vec![DStarEvent::Send(b"N0CALL  \0".to_vec())]);
        // Received stream.
        let h = header();
        let ev = c.on_datagram(3_200, &dextra_header(0x1234, &h));
        assert!(matches!(&ev[0], DStarEvent::Header { stream: 0x1234, crc_ok: Some(true), .. }));
        let ev = c.on_datagram(3_220, &dextra_voice(0x1234, 0, &[7; 12]));
        assert!(matches!(&ev[0], DStarEvent::Voice { stream: 0x1234, seq: 0, ambe, .. } if ambe == &[7; 9]));
        assert_eq!(c.on_datagram(3_240, &dextra_end(0x1234, 1)), vec![DStarEvent::End { stream: 0x1234 }]);
        // Transmit frames are raw DSVT.
        assert_eq!(c.begin_tx(9, h)[0].len(), 56);
        assert_eq!(c.tx_voice([1; 9], [2; 3])[0].len(), 27);
        let end = c.end_tx();
        assert!(matches!(parse_dsvt(&end[0]), Some(Frame::End { stream: 9, .. })));
        // Unlink request: a space as the reflector module.
        assert_eq!(c.stop()[0], DStarEvent::Send(b"N0CALL  D \0".to_vec()));
    }

    #[test]
    fn dextra_nak_stops() {
        let mut c = DStarClient::new(Protocol::DExtra, "N0CALL", 'D', "XRF757", 'C');
        c.start(0);
        let mut nak = b"N0CALL  DC".to_vec();
        nak.extend_from_slice(b"NAK\0");
        assert_eq!(c.on_datagram(10, &nak), vec![DStarEvent::Status(LinkStatus::NotLinked)]);
    }

    #[test]
    fn header_crc_vectors() {
        assert_eq!(header_crc(b"123456789"), 0x906E);
        assert_eq!(header_crc(b""), 0x0000);
        let b = header().to_bytes();
        let (h, ok) = DStarHeader::parse(&b).unwrap();
        assert!(ok);
        assert_eq!(h, header());
        let mut bad = b;
        bad[30] ^= 1;
        assert!(!DStarHeader::parse(&bad).unwrap().1);
    }

    #[test]
    fn slow_text_hello_fixture() {
        let want = ["3007D6", "3C03DC", "316FB3", "506FB3", "326FB3", "506FB3", "336FB3", "506FB3", "1629F5"];
        let got = slow_text_blocks("HELLO");
        for (g, w) in got.iter().zip(want) {
            assert_eq!(g.to_vec(), hex(w));
        }
    }

    #[test]
    fn slow_text_round_trip() {
        let mut enc = SlowDataEncoder::new("RedDV test message");
        let mut dec = SlowDataDecoder::new();
        let mut text = None;
        for seq in 0..21u8 {
            let b = enc.block(seq);
            if seq == 0 {
                assert_eq!(b, SLOW_SYNC);
            }
            if let Some(t) = dec.push(seq, b) {
                text = Some(t);
            }
        }
        assert_eq!(text.as_deref(), Some("RedDV test message"));
    }

    #[test]
    fn link_command_and_resolution() {
        assert_eq!(format_link_command("DCS001", 'A'), "DCS001AL");
        assert_eq!(format_link_command("XRF02", 'B'), "XRF02 BL");
        assert_eq!(parse_link_command("XRF02 BL"), Some(LinkCommand::Link { reflector: "XRF02".into(), module: 'B' }));
        assert_eq!(parse_link_command("       U"), Some(LinkCommand::Unlink));
        assert_eq!(parse_link_command("REF001A"), None);
        let lookup = |fam: &str, id: &str| match (fam, id) {
            ("REF", "REF001") => Some("ref001.example".to_string()),
            ("XLX", "XLX123") => Some("xlx123.example".to_string()),
            ("DCS", "DUP001") | ("JPN", "DUP001") => Some(format!("{fam}.dup")),
            _ => None,
        };
        let t = resolve_link("REF001CL", lookup).unwrap();
        assert_eq!((t.protocol, t.port, t.reflector.as_str(), t.module), (Protocol::DPlus, 20001, "REF001", 'C'));
        let t = resolve_link("XLX123BL", lookup).unwrap();
        assert_eq!((t.protocol, t.port, t.reflector.as_str()), (Protocol::Dcs, 30051, "DCS123"));
        let t = resolve_link("DUP001AL", lookup).unwrap();
        assert_eq!((t.family, t.host.as_str()), ("JPN", "JPN.dup"));
        assert!(resolve_link("NOPE01AL", lookup).is_err());
    }

    #[test]
    fn dplus_loopback_fixture() {
        let mut c = DStarClient::new(Protocol::DPlus, "N0CALL", 'D', "REF001", 'C');
        let ev = c.start(0);
        assert_eq!(ev[0], DStarEvent::Status(LinkStatus::Linking("REF001 C".into())));
        assert_eq!(ev[1], DStarEvent::Send(hex("0500180001")));
        let ev = c.on_datagram(10, &hex("0500180001"));
        assert_eq!(ev, vec![DStarEvent::Send(hex("1CC004004E3043414C4C000000000000000000004456303139393939"))]);
        let ev = c.on_datagram(20, b"\x08\xC0\x04\x00OKRW");
        assert_eq!(ev, vec![DStarEvent::Status(LinkStatus::Linked("REF001 C".into()))]);
        assert_eq!(c.on_datagram(30, &DPLUS_KEEPALIVE), vec![DStarEvent::Send(hex("036000"))]);
        let ev = c.stop();
        assert_eq!(ev, vec![DStarEvent::Send(hex("0500180000")), DStarEvent::Status(LinkStatus::NotLinked)]);
    }

    #[test]
    fn dplus_busy_is_not_linked() {
        let mut c = DStarClient::new(Protocol::DPlus, "N0CALL", 'D', "REF001", 'C');
        c.start(0);
        c.on_datagram(1, &DPLUS_CONNECT);
        let ev = c.on_datagram(2, b"\x08\xC0\x04\x00BUSY");
        assert_eq!(ev.last(), Some(&DStarEvent::Status(LinkStatus::NotLinked)));
        assert_eq!(c.state(), DStarState::Idle);
        assert!(c.tick(10_000).is_empty());
    }

    #[test]
    fn dplus_frames_round_trip() {
        let h = dplus_header(0x1234, &header());
        assert_eq!((h.len(), h[0]), (58, 0x3A));
        assert_eq!(parse_dplus(&h), Some(Frame::Header { stream: 0x1234, header: header(), crc_ok: true }));
        let v = dplus_voice(0x1234, 5, &[7; 12]);
        assert_eq!(v.len(), 29);
        assert_eq!(&v[17..29], &[7; 12]);
        assert_eq!(parse_dplus(&v), Some(Frame::Voice { stream: 0x1234, seq: 5, voice: [7; 12] }));
        let e = dplus_end(0x1234, 6);
        assert_eq!(e.len(), 32);
        assert_eq!(parse_dplus(&e), Some(Frame::End { stream: 0x1234, seq: 6 }));
    }

    #[test]
    fn dplus_receive_stream_with_text() {
        let mut c = DStarClient::new(Protocol::DPlus, "N0CALL", 'D', "REF001", 'C');
        c.start(0);
        c.on_datagram(1, &DPLUS_CONNECT);
        c.on_datagram(2, b"\x08\xC0\x04\x00OKRW");
        let ev = c.on_datagram(3, &dplus_header(9, &header()));
        assert!(matches!(&ev[0], DStarEvent::Header { stream: 9, crc_ok: Some(true), .. }));
        let mut enc = SlowDataEncoder::new("HELLO");
        let mut texts = Vec::new();
        for seq in 0..21u8 {
            let mut v = [0u8; 12];
            v[9..].copy_from_slice(&enc.block(seq));
            for e in c.on_datagram(4 + seq as u64, &dplus_voice(9, seq, &v)) {
                if let DStarEvent::Text(t) = e {
                    texts.push(t);
                }
            }
        }
        assert_eq!(texts, vec!["HELLO".to_string()]);
        assert_eq!(c.on_datagram(40, &dplus_end(9, 0)), vec![DStarEvent::End { stream: 9 }]);
    }

    #[test]
    fn dplus_keeps_only_the_linked_module() {
        // Linked to REF001 E; the reflector sends module C and module E traffic.
        let mut c = DStarClient::new(Protocol::DPlus, "N0CALL", 'D', "REF001", 'E');
        c.start(0);
        c.on_datagram(1, &DPLUS_CONNECT);
        c.on_datagram(2, b"\x08\xC0\x04\x00OKRW");
        let on = |m: char| DStarHeader { rpt2: format!("REF001 {m}"), rpt1: "REF001 G".into(), ..header() };
        let v = [0u8; 12];
        // Module C: header, voice and end are all dropped.
        assert!(c.on_datagram(3, &dplus_header(7, &on('C'))).is_empty());
        assert!(c.on_datagram(4, &dplus_voice(7, 0, &v)).is_empty());
        assert!(c.on_datagram(5, &dplus_end(7, 1)).is_empty());
        // Module E plays.
        let ev = c.on_datagram(6, &dplus_header(8, &on('E')));
        assert!(matches!(&ev[0], DStarEvent::Header { stream: 8, .. }), "{ev:?}");
        assert!(matches!(c.on_datagram(7, &dplus_voice(8, 0, &v))[0], DStarEvent::Voice { stream: 8, .. }));
        // Module C starting meanwhile does not interrupt module E.
        assert!(c.on_datagram(8, &dplus_header(9, &on('C'))).is_empty());
        assert!(c.on_datagram(9, &dplus_voice(9, 0, &v)).is_empty());
        assert_eq!(c.on_datagram(10, &dplus_end(8, 1)), vec![DStarEvent::End { stream: 8 }]);
        // Voice with no header seen: module unknown, so it waits for a header.
        assert!(c.on_datagram(11, &dplus_voice(10, 5, &v)).is_empty());
        // A header naming no reflector module is not dropped.
        let other = DStarHeader { rpt2: "VK2AMV G".into(), rpt1: "VK2AMV B".into(), ..header() };
        assert!(matches!(c.on_datagram(12, &dplus_header(11, &other))[0], DStarEvent::Header { stream: 11, .. }));
    }

    #[test]
    fn dcs_poll_reply_fixture() {
        assert_eq!(dcs_poll_reply("N0CALL", 'D', "DCS001", 'A'), hex("4E3043414C4C2044004443533030312041"));
        let mut c = DStarClient::new(Protocol::Dcs, "N0CALL", 'D', "DCS001", 'A');
        c.start(0);
        let ev = c.on_datagram(5, &[0u8; 22]);
        assert_eq!(ev, vec![DStarEvent::Send(hex("4E3043414C4C2044004443533030312041"))]);
    }

    #[test]
    fn dcs_login_layout_and_nak_retry() {
        let p = dcs_login("N0CALL", 'D', "DCS001", 'A');
        assert_eq!(p.len(), 519);
        assert_eq!(&p[..19], b"N0CALL  DA\0DCS001 A");
        assert!(String::from_utf8_lossy(&p[19..]).contains("RedDV"));
        assert_eq!(dcs_logout("N0CALL", 'D', "DCS001"), b"N0CALL  D \0DCS001  ");

        let mut c = DStarClient::new(Protocol::Dcs, "N0CALL", 'D', "DCS001", 'A');
        let ev = c.start(0);
        assert_eq!(ev[0], DStarEvent::Status(LinkStatus::Linking("DCS001 A".into())));
        let mut nak = b"N0CALL  DA".to_vec();
        nak.extend_from_slice(b"NAK\0");
        assert!(c.on_datagram(100, &nak).is_empty());
        assert_eq!(c.state(), DStarState::Authorising);
        assert!(c.tick(1_000).is_empty());
        assert_eq!(c.tick(1_500), vec![DStarEvent::Send(p.clone())]);
        let mut ack = b"N0CALL  DA".to_vec();
        ack.extend_from_slice(b"ACK\0");
        assert_eq!(c.on_datagram(1_600, &ack), vec![DStarEvent::Status(LinkStatus::Linked("DCS001 A".into()))]);
        let ev = c.stop();
        assert_eq!(ev.last(), Some(&DStarEvent::Status(LinkStatus::NotLinked)));
    }

    #[test]
    fn dcs_voice_round_trip_and_receive() {
        let v = DcsVoice { header: header(), stream: 0xBEEF, seq: 3, end: false, voice: [1; 12], counter: 0x012345 };
        let b = v.to_bytes();
        assert_eq!(b.len(), 100);
        assert_eq!(&b[7..15], b"DCS001 A");
        assert_eq!(&b[58..61], &[0x45, 0x23, 0x01]);
        assert_eq!(DcsVoice::parse(&b), Some(v.clone()));

        let mut c = DStarClient::new(Protocol::Dcs, "N0CALL", 'D', "DCS001", 'A');
        c.start(0);
        c.on_datagram(1, b"N0CALL  DAACK\0");
        let ev = c.on_datagram(2, &b);
        assert!(matches!(&ev[0], DStarEvent::Header { stream: 0xBEEF, crc_ok: None, .. }));
        assert!(matches!(&ev[1], DStarEvent::Voice { seq: 3, .. }));
        let end = DcsVoice { end: true, seq: 4, ..v }.to_bytes();
        assert_eq!(end[45] & 0x40, 0x40);
        assert_eq!(c.on_datagram(3, &end), vec![DStarEvent::End { stream: 0xBEEF }]);
    }

    #[test]
    fn transmit_frames() {
        let mut c = DStarClient::new(Protocol::Dcs, "N0CALL", 'D', "DCS001", 'A');
        assert!(c.begin_tx(7, header()).is_empty());
        let f = c.tx_voice([2; 9], SLOW_SYNC);
        assert_eq!(DcsVoice::parse(&f[0]).unwrap().seq, 0);
        assert_eq!(c.tx_seq(), 1);
        let e = c.end_tx();
        let e = DcsVoice::parse(&e[0]).unwrap();
        assert!(e.end && e.seq == 1 && e.counter == 1);

        let mut c = DStarClient::new(Protocol::DPlus, "N0CALL", 'D', "REF001", 'C');
        assert_eq!(c.begin_tx(7, header())[0].len(), 58);
        assert_eq!(c.tx_voice([2; 9], SLOW_SYNC)[0].len(), 29);
        assert_eq!(c.end_tx()[0].len(), 32);
    }

    #[test]
    fn liveness_expiry_reconnects() {
        let mut c = DStarClient::new(Protocol::Dcs, "N0CALL", 'D', "DCS001", 'A');
        c.start(0);
        c.on_datagram(1, b"N0CALL  DAACK\0");
        assert!(c.tick(19_000).is_empty());
        let ev = c.tick(20_001);
        assert_eq!(ev[0], DStarEvent::Status(LinkStatus::Reconnecting));
        assert_eq!(ev[1], DStarEvent::Reopen);
        assert!(matches!(&ev[2], DStarEvent::Send(p) if p.len() == 519));
        assert_eq!(c.on_datagram(20_100, b"N0CALL  DAACK\0"), vec![DStarEvent::Status(LinkStatus::Linked("DCS001 A".into()))]);
    }
}
