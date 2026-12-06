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

//! Binary HomeBrew/MMDVM-style DMR master client: sign-in, keepalives and
//! the `DMRD` voice envelope.
//!
//! RedDV calls this its binary DMR adapter. It serves DMR+,
//! XLX, FreeDMR, SystemX, TGIF and ADN Systems. Control messages carry the
//! repeater ID as four raw big-endian bytes, unlike the ASCII path in
//! [`crate::dmr`].
//!
//! [`HomebrewClient`] is sans-IO and has the same shape as
//! [`crate::dmr::DmrClient`]: `start`, `stop`, `on_datagram` and `tick`
//! return [`DmrEvent`]s carrying [`DmrStatus`] values. The session can drive
//! either client the same way.
//!
//! # Talkgroup options (`RPTO`)
//!
//! When the client enters the running state it sends an `RPTO` options
//! packet, even if the string is empty. [`HomebrewClient::set_options`]
//! sends a new `RPTO` while connected. Use it to add or remove static
//! talkgroups without keying up. [`TalkgroupOptions`] builds and edits the
//! string in the dialect each network family understands. The full research
//! notes, with sources, are in `docs/HOMEBREW-OPTIONS.md`. In short:
//!
//! - **FreeDMR, SystemX and ADN Systems** (FreeDMR-based masters) read
//!   `TS1=a,b;TS2=c,d;` static lists plus `DIAL=`, `TIMER=`, `VOICE=`,
//!   `SINGLE=` and `LANG=`. A missing or empty `TSn` key means "no statics
//!   on that slot". The master stores every `RPTO` it receives from a known
//!   peer and acknowledges it with `RPTACK`. A periodic re-scan applies only
//!   the differences, so a new `RPTO` mid-session links and unlinks statics.
//!   An **empty** string is not applied at all, so to clear every static the
//!   builder always writes explicit `TS1=;TS2=;`. Simplex hotspots carry
//!   statics on TS2 only. The same TG cannot be static on both slots.
//!   FreeDMR also translates DMR+ keys (`StartRef`, `RelinkTime`, `TS1_1`…).
//!   Dynamic links are made by keying a private call to the TG and dropped by
//!   a private call to 4000. Both need a transmission.
//! - **DMR+ / IPSC2** reads `StartRef=4xxx;RelinkTime=<min>;UserLink=0|1;`
//!   and `TS1_1`…`TS1_9`, `TS2_1`…`TS2_9`. Unused slots are written as `0`.
//!   IPSC2 documentation says the options are read when the client logs on.
//!   A mid-session `RPTO` is therefore not guaranteed to take effect. Use
//!   [`HomebrewClient::reconnect`] after [`HomebrewClient::set_options`] for
//!   DMR+. `StartRef=4000` means no start reflector.
//! - **TGIF** documents no options keys. Static talkgroups live in TGIF
//!   Self Care (TS1/TS2 fields, `4000` disconnects a slot). Dynamic links
//!   follow key-up, and keying a new TG drops the previous one.
//! - **XLX** selects modules by a private call to 4001–4026 (A–Z) and
//!   unlinks with 4000. No options keys are documented, so linking needs a
//!   transmission.

use crate::dmr::{BurstKind, DmrEvent, DmrState, DmrStatus, Dmrd, StationConfig};
use sha2::{Digest, Sha256};
use std::fmt;

/// Default port for the binary adapter. A host entry overrides it.
pub const DEFAULT_PORT: u16 = 55_555;
pub const XLX_PORT: u16 = 62_030;
pub const TGIF_HOST: &str = "tgif.network";
pub const TGIF_PORT: u16 = 62_031;
pub const KEEPALIVE_MS: u64 = 5_000;
pub const LOGIN_TIMEOUT_MS: u64 = 5_000;
/// Same RedDV policy as the ASCII client: three missed keepalives.
pub const PONG_TIMEOUT_MS: u64 = 3 * KEEPALIVE_MS;
pub const CONFIG_LEN: usize = 302;
pub const OPTIONS_LEN: usize = 200;
/// Room for the options text in an `RPTO` packet.
pub const OPTIONS_MAX: usize = OPTIONS_LEN - 8;
pub const DMRD_LEN: usize = 55;

/// Network families served by the binary adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    DmrPlus,
    Xlx,
    FreeDmr,
    SystemX,
    Tgif,
    Adn,
    /// An operator-configured server (Setup › DMR › Custom servers).
    Custom,
}

impl Family {
    /// Port used when the host entry has none.
    pub fn default_port(self) -> u16 {
        match self {
            Family::Xlx => XLX_PORT,
            Family::Tgif | Family::Custom => TGIF_PORT,
            Family::DmrPlus | Family::FreeDmr | Family::SystemX | Family::Adn => DEFAULT_PORT,
        }
    }

    /// Options dialect the master understands, if it documents one.
    pub fn dialect(self) -> Option<Dialect> {
        match self {
            Family::FreeDmr | Family::SystemX | Family::Adn => Some(Dialect::FreeDmr),
            Family::DmrPlus => Some(Dialect::DmrPlus),
            Family::Xlx | Family::Tgif | Family::Custom => None,
        }
    }

    /// Whether a mid-session `RPTO` is known to be applied. If not, the
    /// caller should reconnect after changing the options.
    pub fn applies_live_options(self) -> bool {
        self.dialect() == Some(Dialect::FreeDmr)
    }
}

// ---------------------------------------------------------------- packets

fn with_id(prefix: &[u8], id: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(prefix.len() + 4);
    p.extend_from_slice(prefix);
    p.extend_from_slice(&id.to_be_bytes());
    p
}

pub fn login_packet(id: u32) -> Vec<u8> {
    with_id(b"RPTL", id)
}

/// `RPTK`, ID, raw SHA-256 of the salt bytes followed by the password.
pub fn auth_packet(id: u32, salt: &[u8], password: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(password.as_bytes());
    let mut p = with_id(b"RPTK", id);
    p.extend_from_slice(&h.finalize());
    p
}

pub fn ping_packet(id: u32) -> Vec<u8> {
    with_id(b"RPTPING", id)
}

pub fn close_packet(id: u32) -> Vec<u8> {
    with_id(b"RPTCL", id)
}

/// Left-align and space-pad to `width`, cutting longer text so the fixed
/// layout holds. (The ASCII path treats widths as minimums. Masters parse
/// this packet at fixed offsets, so here they are exact.)
fn field(out: &mut Vec<u8>, s: &str, width: usize) {
    let mut b: Vec<u8> = s.bytes().take(width).collect();
    b.resize(width, b' ');
    out.extend_from_slice(&b);
}

fn clean_version(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
        .collect()
}

/// `RPTC`, 302 bytes, the usual MMDVM field set: callsign 8, RX and TX frequency 9 each, power
/// `01`, colour code `01`, latitude 8, longitude 9, height 3, location 20,
/// description 19, slots 1 (`4` simplex hotspot, `3` duplex), URL 124, software 40 and
/// package 40. RedDV sends the configured height (0–999).
pub fn config_packet(c: &StationConfig) -> Vec<u8> {
    let (rx, tx) = c.frequencies();
    let mut p = with_id(b"RPTC", c.id);
    field(&mut p, &c.callsign, 8);
    field(&mut p, &rx, 9);
    field(&mut p, &tx, 9);
    p.extend_from_slice(b"0101");
    field(&mut p, &c.latitude, 8);
    field(&mut p, &c.longitude, 9);
    field(&mut p, &format!("{:03}", c.height.min(999)), 3);
    field(&mut p, &c.location, 20);
    field(&mut p, &c.description, 19);
    p.push(if c.duplex { b'3' } else { b'4' });
    field(&mut p, &c.url, 124);
    field(&mut p, &clean_version(&c.software), 40);
    field(&mut p, &c.client, 40);
    debug_assert_eq!(p.len(), CONFIG_LEN);
    p
}

/// `RPTO`, 200 bytes, zero filled: prefix, ID, then the options text with
/// any surrounding double quotes removed. Text past [`OPTIONS_MAX`] bytes
/// is cut.
pub fn options_packet(id: u32, options: &str) -> Vec<u8> {
    let mut p = with_id(b"RPTO", id);
    let text = options.trim().trim_matches('"');
    p.extend(text.bytes().take(OPTIONS_MAX));
    p.resize(OPTIONS_LEN, 0);
    p
}

// ------------------------------------------------------------ voice frames

/// Byte-15 bits in the binary envelope (the standard HomeBrew layout).
pub const FLAG_SLOT2: u8 = 0x80;
pub const FLAG_PRIVATE: u8 = 0x40;

/// Transmit flags on TS2 (the default slot on these networks): `A1` header, `90`
/// voice sync, `81`–`85` voice B–F, `A2` terminator, then bit `40` for a
/// private call. Use [`tx_flags_on`] for another slot.
pub fn tx_flags(kind: BurstKind, private: bool) -> u8 {
    let base = match kind {
        BurstKind::Header => 0xA1,
        BurstKind::VoiceSync => 0x90,
        BurstKind::Voice(n) => 0x80 | n.clamp(1, 5),
        BurstKind::Terminator => 0xA2,
    };
    if private {
        base | FLAG_PRIVATE
    } else {
        base
    }
}

/// Transmit flags on slot 1 or 2.
pub fn tx_flags_on(kind: BurstKind, private: bool, slot: u8) -> u8 {
    let f = tx_flags(kind, private);
    if slot == 1 {
        f & !FLAG_SLOT2
    } else {
        f
    }
}

/// Receive mapping, using the standard bit fields (frame type in bits 4–5,
/// data type or voice sequence in bits 0–3). Slot and call type bits are
/// ignored here. Use [`is_private`] and [`slot`].
pub fn burst_kind(flags: u8) -> Option<BurstKind> {
    let low = flags & 0x0F;
    match (flags >> 4) & 0x03 {
        0 if (1..=5).contains(&low) => Some(BurstKind::Voice(low)),
        1 => Some(BurstKind::VoiceSync),
        2 if low == 1 => Some(BurstKind::Header),
        2 if low == 2 => Some(BurstKind::Terminator),
        _ => None,
    }
}

pub fn is_private(flags: u8) -> bool {
    flags & FLAG_PRIVATE != 0
}

pub fn slot(flags: u8) -> u8 {
    if flags & FLAG_SLOT2 != 0 {
        2
    } else {
        1
    }
}

/// Stream ID written by the binary path: the session's low byte repeated
/// four times.
pub fn stream_id(session: u32) -> u32 {
    u32::from_be_bytes([session as u8; 4])
}

/// The 55-byte envelope: the 53-byte `DMRD` layout plus two zero bytes.
/// [`Dmrd::parse`] reads both lengths.
pub fn dmrd_packet(frame: &Dmrd) -> Vec<u8> {
    let mut p = frame.to_bytes();
    p.resize(DMRD_LEN, 0);
    p
}

// ------------------------------------------------------------------ client

#[derive(Debug)]
pub struct HomebrewClient {
    pub station: StationConfig,
    password: String,
    options: String,
    state: DmrState,
    last_progress: u64,
    last_ping: u64,
    last_pong: u64,
    retry_at: Option<u64>,
    recovering: bool,
}

impl HomebrewClient {
    pub fn new(station: StationConfig, password: impl Into<String>, options: impl Into<String>) -> Self {
        HomebrewClient {
            station,
            password: password.into(),
            options: options.into(),
            state: DmrState::Idle,
            last_progress: 0,
            last_ping: 0,
            last_pong: 0,
            retry_at: None,
            recovering: false,
        }
    }

    pub fn state(&self) -> DmrState {
        self.state
    }

    pub fn options(&self) -> &str {
        &self.options
    }

    fn progress(&self, status: DmrStatus) -> Vec<DmrEvent> {
        if self.recovering {
            Vec::new()
        } else {
            vec![DmrEvent::Status(status)]
        }
    }

    pub fn start(&mut self, now: u64) -> Vec<DmrEvent> {
        self.state = DmrState::Login;
        self.last_progress = now;
        self.retry_at = None;
        let mut ev = self.progress(DmrStatus::SendingLogin);
        ev.push(DmrEvent::Send(login_packet(self.station.id)));
        ev
    }

    pub fn stop(&mut self) -> Vec<DmrEvent> {
        let was = self.state;
        self.state = DmrState::Idle;
        self.retry_at = None;
        self.recovering = false;
        let mut ev = Vec::new();
        if was != DmrState::Idle {
            ev.push(DmrEvent::Send(close_packet(self.station.id)));
        }
        ev.push(DmrEvent::Status(DmrStatus::LoggedOut));
        ev
    }

    /// Store new options. While running, send them at once as `RPTO`. This
    /// links or unlinks static talkgroups without transmitting on masters
    /// that apply live options (see [`Family::applies_live_options`]).
    pub fn set_options(&mut self, options: impl Into<String>) -> Vec<DmrEvent> {
        self.options = options.into();
        if self.state == DmrState::LoggedIn {
            vec![DmrEvent::Send(options_packet(self.station.id, &self.options))]
        } else {
            Vec::new()
        }
    }

    /// Clean logout and fresh sign-in, so the master reads the options at
    /// logon (DMR+ / IPSC2).
    pub fn reconnect(&mut self, now: u64) -> Vec<DmrEvent> {
        let mut ev = Vec::new();
        if self.state != DmrState::Idle {
            ev.push(DmrEvent::Send(close_packet(self.station.id)));
        }
        ev.push(DmrEvent::Reopen);
        ev.extend(self.start(now));
        ev
    }

    fn restart(&mut self, now: u64, why: DmrStatus) -> Vec<DmrEvent> {
        let mut ev = vec![DmrEvent::Status(why), DmrEvent::Reopen];
        self.recovering = true;
        ev.extend(self.start(now));
        ev
    }

    pub fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<DmrEvent> {
        if self.state == DmrState::Idle {
            return Vec::new();
        }
        if d.starts_with(b"DMRD") {
            return Dmrd::parse(d).map(DmrEvent::Burst).into_iter().collect();
        }
        if d.starts_with(b"MSTNAK") {
            return if self.state == DmrState::LoggedIn {
                self.restart(now, DmrStatus::MasterNak)
            } else {
                self.state = DmrState::Login;
                self.retry_at = Some(now + LOGIN_TIMEOUT_MS);
                self.recovering = true;
                vec![DmrEvent::Status(DmrStatus::LoginRejected)]
            };
        }
        // `MSTCO` is treated like `MSTCL`, as connection loss.
        if d.starts_with(b"MSTCL") || d.starts_with(b"MSTCO") {
            return self.restart(now, DmrStatus::MasterClosed);
        }
        if d.starts_with(b"MSTPONG") {
            self.last_pong = now;
            return Vec::new();
        }
        // Only `RPTACK` advances sign-in. `MSTACK` carries no salt, so
        // RedDV ignores it here.
        if !d.starts_with(b"RPTACK") {
            return Vec::new();
        }
        let id = self.station.id;
        match self.state {
            DmrState::Login => {
                let Some(salt) = d.get(6..10) else {
                    return Vec::new();
                };
                self.last_progress = now;
                self.state = DmrState::Auth;
                let mut ev = self.progress(DmrStatus::AwaitingAuth);
                ev.push(DmrEvent::Send(auth_packet(id, salt, &self.password)));
                ev
            }
            DmrState::Auth => {
                self.last_progress = now;
                self.state = DmrState::Config;
                let mut ev = self.progress(DmrStatus::SendingConfig);
                ev.push(DmrEvent::Send(config_packet(&self.station)));
                ev
            }
            DmrState::Config => {
                self.state = DmrState::LoggedIn;
                self.recovering = false;
                self.last_ping = now;
                self.last_pong = now;
                vec![DmrEvent::Status(DmrStatus::LoggedIn), DmrEvent::Send(options_packet(id, &self.options))]
            }
            // Acknowledgement of an `RPTO` while running.
            DmrState::LoggedIn | DmrState::Idle => Vec::new(),
        }
    }

    pub fn tick(&mut self, now: u64) -> Vec<DmrEvent> {
        match self.state {
            DmrState::Idle => Vec::new(),
            DmrState::LoggedIn => {
                if now.saturating_sub(self.last_pong) >= PONG_TIMEOUT_MS {
                    return self.restart(now, DmrStatus::MasterLost);
                }
                if now.saturating_sub(self.last_ping) >= KEEPALIVE_MS {
                    self.last_ping = now;
                    return vec![DmrEvent::Send(ping_packet(self.station.id))];
                }
                Vec::new()
            }
            _ => {
                if let Some(at) = self.retry_at {
                    return if now >= at { self.start(now) } else { Vec::new() };
                }
                if now.saturating_sub(self.last_progress) >= LOGIN_TIMEOUT_MS {
                    return self.restart(now, DmrStatus::NoReply);
                }
                Vec::new()
            }
        }
    }
}

// ----------------------------------------------------------------- options

/// How a master family spells static talkgroups in the options string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// `TS1=1,2;TS2=91,92;` (FreeDMR, SystemX, ADN Systems).
    FreeDmr,
    /// `TS1_1=…;TS2_1=…;`, up to nine per slot (DMR+ / IPSC2).
    DmrPlus,
}

pub const DMRPLUS_MAX_PER_SLOT: usize = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionsError {
    TooManyTalkgroups { slot: u8 },
    TooLong(usize),
}

impl fmt::Display for OptionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OptionsError::TooManyTalkgroups { slot } => {
                write!(f, "more than {DMRPLUS_MAX_PER_SLOT} static talkgroups on TS{slot}")
            }
            OptionsError::TooLong(n) => write!(f, "options are {n} bytes, limit is {OPTIONS_MAX}"),
        }
    }
}

impl std::error::Error for OptionsError {}

/// Static talkgroups per slot plus any other `KEY=value` settings, in the
/// order they were given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkgroupOptions {
    pub dialect: Dialect,
    pub ts1: Vec<u32>,
    pub ts2: Vec<u32>,
    pub settings: Vec<(String, String)>,
}

fn tg_list(v: &str) -> Vec<u32> {
    v.split(',').filter_map(|t| t.trim().parse().ok()).filter(|&t| t != 0).collect()
}

/// Matches `TS1_3` style keys, returning the slot.
fn dmrplus_slot_key(k: &str) -> Option<u8> {
    let rest = k.strip_prefix("TS")?;
    let (s, n) = rest.split_once('_')?;
    let slot = match s {
        "1" => 1,
        "2" => 2,
        _ => return None,
    };
    n.parse::<u8>().ok().filter(|n| (1..=9).contains(n)).map(|_| slot)
}

impl TalkgroupOptions {
    pub fn new(dialect: Dialect) -> Self {
        TalkgroupOptions { dialect, ts1: Vec::new(), ts2: Vec::new(), settings: Vec::new() }
    }

    /// Read an existing options string. Static lists in either spelling are
    /// recognised. Other pairs are kept as settings.
    pub fn parse(dialect: Dialect, s: &str) -> Self {
        let mut o = TalkgroupOptions::new(dialect);
        for part in s.trim().trim_matches(|c| c == '"' || c == '\'').split(';') {
            let Some((k, v)) = part.split_once('=') else { continue };
            let k = k.trim();
            match (k, dmrplus_slot_key(k)) {
                ("TS1", _) => o.ts1 = tg_list(v),
                ("TS2", _) => o.ts2 = tg_list(v),
                (_, Some(slot)) => o.slot_mut(slot).extend(tg_list(v)),
                _ => o.set(k, v.trim()),
            }
        }
        o
    }

    fn slot_mut(&mut self, slot: u8) -> &mut Vec<u32> {
        if slot == 1 {
            &mut self.ts1
        } else {
            &mut self.ts2
        }
    }

    /// Set or replace a setting such as `TIMER`, `DIAL` or `StartRef`.
    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.settings.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.settings.push((key.to_owned(), value)),
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.settings.retain(|(k, _)| k != key);
    }

    /// Add a static talkgroup on slot 1 or 2. Returns `false` if it was
    /// already there. FreeDMR forbids one TG static on both slots, so it is
    /// moved off the other slot.
    pub fn link(&mut self, slot: u8, tg: u32) -> bool {
        let slot = if slot == 1 { 1 } else { 2 };
        if tg == 0 || self.slot_mut(slot).contains(&tg) {
            return false;
        }
        if self.dialect == Dialect::FreeDmr {
            self.slot_mut(3 - slot).retain(|&t| t != tg);
        }
        self.slot_mut(slot).push(tg);
        true
    }

    /// Remove a static talkgroup from a slot, or from both with `None`.
    /// Returns `true` if anything was removed.
    pub fn unlink(&mut self, slot: Option<u8>, tg: u32) -> bool {
        let before = self.ts1.len() + self.ts2.len();
        if slot != Some(2) {
            self.ts1.retain(|&t| t != tg);
        }
        if slot != Some(1) {
            self.ts2.retain(|&t| t != tg);
        }
        before != self.ts1.len() + self.ts2.len()
    }

    /// Drop every static on a slot, or on both with `None`.
    pub fn unlink_all(&mut self, slot: Option<u8>) {
        if slot != Some(2) {
            self.ts1.clear();
        }
        if slot != Some(1) {
            self.ts2.clear();
        }
    }

    /// Render the options string. FreeDMR always gets explicit `TS1=` and
    /// `TS2=` keys, because the master ignores an empty string. DMR+ writes
    /// `TSn_1=0` for an empty slot, as its documentation asks.
    pub fn render(&self) -> Result<String, OptionsError> {
        let mut s = String::new();
        let join = |v: &[u32]| v.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        match self.dialect {
            Dialect::FreeDmr => {
                s += &format!("TS1={};TS2={};", join(&self.ts1), join(&self.ts2));
                for (k, v) in &self.settings {
                    s += &format!("{k}={v};");
                }
            }
            Dialect::DmrPlus => {
                for (k, v) in &self.settings {
                    s += &format!("{k}={v};");
                }
                for (slot, list) in [(1u8, &self.ts1), (2, &self.ts2)] {
                    if list.len() > DMRPLUS_MAX_PER_SLOT {
                        return Err(OptionsError::TooManyTalkgroups { slot });
                    }
                    if list.is_empty() {
                        s += &format!("TS{slot}_1=0;");
                    }
                    for (i, tg) in list.iter().enumerate() {
                        s += &format!("TS{slot}_{}={tg};", i + 1);
                    }
                }
            }
        }
        if s.len() > OPTIONS_MAX {
            return Err(OptionsError::TooLong(s.len()));
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station() -> StationConfig {
        StationConfig {
            callsign: "N0CALL".into(),
            id: 1_234_567,
            frequency_hz: 434_300_000,
            latitude: "+50.0670".into(),
            longitude: "+005.0739".into(),
            height: 1,
            location: "Somewhere".into(),
            description: "RedDV".into(),
            url: String::new(),
            software: "RedDV 0.1.0".into(),
            client: "Windows:RedDV".into(),
            duplex: false,
        }
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02X}")).collect()
    }

    fn ack(extra: &[u8]) -> Vec<u8> {
        let mut p = b"RPTACK".to_vec();
        p.extend_from_slice(extra);
        p
    }

    #[test]
    fn loopback_fixtures() {
        assert_eq!(hex(&login_packet(1_234_567)), "5250544C0012D687");
        assert_eq!(
            hex(&auth_packet(1_234_567, &[0x12, 0x34, 0x56, 0x78], "example-pass")),
            "5250544B0012D68728F51276A8DE7C154B369CF21316A966A8B8281C49CB78D5373A2E040F1C9151"
        );
        assert_eq!(hex(&ping_packet(1_234_567)), hex(b"RPTPING\x00\x12\xD6\x87"));
        assert_eq!(close_packet(1_234_567), b"RPTCL\x00\x12\xD6\x87");
    }

    #[test]
    fn config_layout() {
        let p = config_packet(&station());
        assert_eq!(p.len(), CONFIG_LEN);
        assert_eq!(&p[..8], b"RPTC\x00\x12\xD6\x87");
        assert_eq!(&p[8..16], b"N0CALL  ");
        assert_eq!(&p[16..34], b"434300000434300000");
        assert_eq!(&p[34..38], b"0101");
        assert_eq!(&p[38..46], b"+50.0670");
        assert_eq!(&p[46..55], b"+005.0739");
        assert_eq!(&p[55..58], b"001");
        assert_eq!(&p[58..78], b"Somewhere           ");
        assert_eq!(&p[78..97], b"RedDV              ");
        assert_eq!(p[97], b'4');
        assert!(p[98..222].iter().all(|&b| b == b' '));
        assert!(p[222..262].starts_with(b"RedDV 0.1.0 "));
        assert!(p[262..302].starts_with(b"Windows:RedDV "));
        // Overlong text is cut, not allowed to shift later fields.
        let mut s = station();
        s.description = "x".repeat(40);
        assert_eq!(config_packet(&s).len(), CONFIG_LEN);
    }

    #[test]
    fn options_packet_layout() {
        let p = options_packet(1_234_567, "\"TS2=91,92;\"");
        assert_eq!(p.len(), OPTIONS_LEN);
        assert_eq!(&p[..8], b"RPTO\x00\x12\xD6\x87");
        assert_eq!(&p[8..19], b"TS2=91,92;\0");
        assert!(p[19..].iter().all(|&b| b == 0));
        assert_eq!(options_packet(1, "").len(), OPTIONS_LEN);
        assert_eq!(options_packet(1, &"A".repeat(500)).len(), OPTIONS_LEN);
    }

    #[test]
    fn flags_and_envelope() {
        assert_eq!(tx_flags(BurstKind::Header, false), 0xA1);
        assert_eq!(tx_flags(BurstKind::VoiceSync, false), 0x90);
        assert_eq!(tx_flags(BurstKind::Voice(1), false), 0x81);
        assert_eq!(tx_flags(BurstKind::Voice(5), false), 0x85);
        assert_eq!(tx_flags(BurstKind::Terminator, false), 0xA2);
        assert_eq!(tx_flags(BurstKind::Header, true), 0xE1);
        for kind in [BurstKind::Header, BurstKind::VoiceSync, BurstKind::Voice(3), BurstKind::Terminator] {
            for private in [false, true] {
                let f = tx_flags(kind, private);
                assert_eq!(burst_kind(f), Some(kind));
                assert_eq!(is_private(f), private);
                assert_eq!(slot(f), 2);
            }
        }
        assert_eq!(burst_kind(0x23), None);
        assert_eq!(slot(0x21), 1);
        assert_eq!(stream_id(0x1234_56AB), 0xABAB_ABAB);
        let frame = Dmrd { seq: 1, src: 1_234_567, dst: 91, repeater: 1_234_567, flags: 0x90, stream: stream_id(7), burst: [5; 33], hotspot_ber: None };
        let p = dmrd_packet(&frame);
        assert_eq!(p.len(), DMRD_LEN);
        assert_eq!(&p[16..20], &[7, 7, 7, 7]);
        assert_eq!(&p[53..], &[0, 0]);
        assert_eq!(Dmrd::parse(&p), Some(Dmrd { hotspot_ber: Some(0), ..frame }));
    }

    #[test]
    fn sign_in_sends_options_and_live_update() {
        let mut c = HomebrewClient::new(station(), "example-pass", "TS2=91;");
        let ev = c.start(0);
        assert_eq!(ev, vec![DmrEvent::Status(DmrStatus::SendingLogin), DmrEvent::Send(login_packet(1_234_567))]);
        // Options set before login are only stored.
        assert!(c.set_options("TS2=91;").is_empty());
        let ev = c.on_datagram(10, &ack(&[0x12, 0x34, 0x56, 0x78]));
        assert!(ev.contains(&DmrEvent::Send(auth_packet(1_234_567, &[0x12, 0x34, 0x56, 0x78], "example-pass"))));
        let ev = c.on_datagram(20, &ack(&1_234_567u32.to_be_bytes()));
        assert!(matches!(&ev[1], DmrEvent::Send(p) if p.len() == CONFIG_LEN));
        let ev = c.on_datagram(30, &ack(&1_234_567u32.to_be_bytes()));
        assert_eq!(
            ev,
            vec![DmrEvent::Status(DmrStatus::LoggedIn), DmrEvent::Send(options_packet(1_234_567, "TS2=91;"))]
        );
        assert_eq!(c.state(), DmrState::LoggedIn);
        // The master's RPTACK for the options changes nothing.
        assert!(c.on_datagram(40, &ack(&1_234_567u32.to_be_bytes())).is_empty());
        // Unlink everything without keying up.
        let mut o = TalkgroupOptions::parse(Dialect::FreeDmr, c.options());
        assert!(o.unlink(None, 91));
        let ev = c.set_options(o.render().unwrap());
        assert_eq!(ev, vec![DmrEvent::Send(options_packet(1_234_567, "TS1=;TS2=;"))]);
        // Keepalive, pong and timeout.
        assert_eq!(c.tick(5_030), vec![DmrEvent::Send(ping_packet(1_234_567))]);
        assert!(c.on_datagram(5_040, b"MSTPONG\x00\x12\xD6\x87").is_empty());
        let ev = c.tick(5_040 + PONG_TIMEOUT_MS);
        assert_eq!(ev[0], DmrEvent::Status(DmrStatus::MasterLost));
        assert!(ev.contains(&DmrEvent::Reopen));
    }

    #[test]
    fn empty_options_still_sent() {
        let mut c = HomebrewClient::new(station(), "pw", "");
        c.start(0);
        c.on_datagram(1, &ack(b"SALT"));
        c.on_datagram(2, &ack(b""));
        let ev = c.on_datagram(3, &ack(b""));
        assert!(ev.contains(&DmrEvent::Send(options_packet(1_234_567, ""))));
    }

    #[test]
    fn nak_close_and_mstack() {
        let mut c = HomebrewClient::new(station(), "pw", "");
        c.start(0);
        // MSTACK does not advance the binary path, and the login times out.
        assert!(c.on_datagram(1, b"MSTACK\x00\x12\xD6\x87SALT").is_empty());
        let ev = c.tick(LOGIN_TIMEOUT_MS);
        assert_eq!(ev[0], DmrEvent::Status(DmrStatus::NoReply));
        // Rejected sign-in retries after the login timeout.
        let mut c = HomebrewClient::new(station(), "pw", "");
        c.start(0);
        assert_eq!(c.on_datagram(5, b"MSTNAK\x00\x12\xD6\x87"), vec![DmrEvent::Status(DmrStatus::LoginRejected)]);
        assert!(c.tick(100).is_empty());
        assert!(c.tick(LOGIN_TIMEOUT_MS + 5).contains(&DmrEvent::Send(login_packet(1_234_567))));
        // Running: MSTCL, MSTCO and MSTNAK reconnect.
        for (msg, why) in [(&b"MSTCL"[..], DmrStatus::MasterClosed), (&b"MSTCO"[..], DmrStatus::MasterClosed), (&b"MSTNAK"[..], DmrStatus::MasterNak)] {
            let mut c = HomebrewClient::new(station(), "pw", "");
            c.start(0);
            c.on_datagram(1, &ack(b"SALT"));
            c.on_datagram(2, &ack(b""));
            c.on_datagram(3, &ack(b""));
            let ev = c.on_datagram(4, msg);
            assert_eq!(ev[0], DmrEvent::Status(why));
            assert!(ev.contains(&DmrEvent::Reopen));
            assert!(ev.contains(&DmrEvent::Send(login_packet(1_234_567))));
        }
    }

    #[test]
    fn stop_reconnect_and_bursts() {
        let mut c = HomebrewClient::new(station(), "pw", "");
        assert_eq!(c.stop(), vec![DmrEvent::Status(DmrStatus::LoggedOut)]);
        c.start(0);
        let ev = c.reconnect(10);
        assert_eq!(ev[0], DmrEvent::Send(close_packet(1_234_567)));
        assert_eq!(ev[1], DmrEvent::Reopen);
        let frame = Dmrd { seq: 0, src: 1, dst: 2, repeater: 3, flags: 0xA1, stream: 4, burst: [0; 33], hotspot_ber: None };
        assert_eq!(c.on_datagram(11, &dmrd_packet(&frame)), vec![DmrEvent::Burst(Dmrd { hotspot_ber: Some(0), ..frame })]);
        let ev = c.stop();
        assert_eq!(ev[0], DmrEvent::Send(close_packet(1_234_567)));
        assert!(c.on_datagram(12, b"MSTNAK\x00\x12\xD6\x87").is_empty());
    }

    #[test]
    fn freedmr_options_builder() {
        let mut o = TalkgroupOptions::new(Dialect::FreeDmr);
        assert_eq!(o.render().unwrap(), "TS1=;TS2=;");
        assert!(o.link(2, 91));
        assert!(o.link(2, 92));
        assert!(!o.link(2, 92));
        o.set("DIAL", "0");
        o.set("TIMER", "10");
        o.set("TIMER", "15");
        assert_eq!(o.render().unwrap(), "TS1=;TS2=91,92;DIAL=0;TIMER=15;");
        // One TG cannot be static on both slots.
        assert!(o.link(1, 92));
        assert_eq!(o.render().unwrap(), "TS1=92;TS2=91;DIAL=0;TIMER=15;");
        let back = TalkgroupOptions::parse(Dialect::FreeDmr, "\"TS1=92;TS2=91;DIAL=0;TIMER=15;\"");
        assert_eq!(back, o);
        o.unlink_all(None);
        assert_eq!(o.render().unwrap(), "TS1=;TS2=;DIAL=0;TIMER=15;");
    }

    #[test]
    fn dmrplus_options_builder() {
        let mut o = TalkgroupOptions::new(Dialect::DmrPlus);
        o.set("StartRef", "4000");
        o.set("RelinkTime", "15");
        o.set("UserLink", "1");
        o.link(1, 226);
        o.link(2, 2263);
        o.link(2, 262);
        assert_eq!(o.render().unwrap(), "StartRef=4000;RelinkTime=15;UserLink=1;TS1_1=226;TS2_1=2263;TS2_2=262;");
        // Read back, ignoring `0` placeholders.
        let back = TalkgroupOptions::parse(Dialect::DmrPlus, "StartRef=4000;RelinkTime=15;UserLink=1;TS1_1=226;TS2_1=2263;TS2_2=262;TS2_3=0;");
        assert_eq!(back, o);
        o.unlink(Some(1), 226);
        assert!(o.render().unwrap().contains("TS1_1=0;"));
        for tg in 1..=10 {
            o.link(2, tg);
        }
        assert_eq!(o.render(), Err(OptionsError::TooManyTalkgroups { slot: 2 }));
    }

    #[test]
    fn options_length_limit() {
        let mut o = TalkgroupOptions::new(Dialect::FreeDmr);
        for tg in 1_000_000..1_000_030 {
            o.link(2, tg);
        }
        assert!(matches!(o.render(), Err(OptionsError::TooLong(_))));
    }

    #[test]
    fn families() {
        assert_eq!(Family::Xlx.default_port(), 62_030);
        assert_eq!(Family::Tgif.default_port(), 62_031);
        assert_eq!(Family::DmrPlus.default_port(), 55_555);
        assert_eq!(Family::Adn.dialect(), Some(Dialect::FreeDmr));
        assert!(Family::FreeDmr.applies_live_options());
        assert!(!Family::DmrPlus.applies_live_options());
        assert_eq!(Family::Tgif.dialect(), None);
    }
}
