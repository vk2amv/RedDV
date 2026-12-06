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

//! ASCII DMR master control path and `DMRD` voice envelope
//! (BrandMeister-style masters).
//!
//! [`DmrClient`] is a sans-IO state machine: feed it datagrams and clock
//! ticks, and it returns datagrams to send plus status changes.

use serde::Serialize;
use sha2::{Digest, Sha256};

/// BrandMeister's port for the generic Homebrew repeater protocol (62031 is
/// its MMDVMHost variant; wiki.brandmeister.network Network_Ports). RedDV's
/// live parrot tests signed in here. The master list publishes no port, so
/// this is the one place it is set; the wizard uses it and Setup can override it.
pub const DEFAULT_PORT: u16 = 62030;
pub const KEEPALIVE_MS: u64 = 5_000;
pub const LOGIN_TIMEOUT_MS: u64 = 5_000;
/// RedDV treats three missed keepalive intervals as a lost master.
pub const PONG_TIMEOUT_MS: u64 = 3 * KEEPALIVE_MS;

pub fn format_id(id: u32) -> String {
    format!("{id:08X}")
}

pub fn login_packet(id: u32) -> Vec<u8> {
    format!("RPTL{}", format_id(id)).into_bytes()
}

pub fn auth_packet(id: u32, salt: &[u8], password: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(password.as_bytes());
    let digest: String = h.finalize().iter().map(|b| format!("{b:02X}")).collect();
    format!("RPTK{}{}", format_id(id), digest).into_bytes()
}

pub fn ping_packet(id: u32) -> Vec<u8> {
    format!("MSTPING{}", format_id(id)).into_bytes()
}

pub fn close_packet(id: u32) -> Vec<u8> {
    format!("RPTCL{}", format_id(id)).into_bytes()
}

/// Station configuration carried by `RPTC`.
#[derive(Debug, Clone, PartialEq)]
pub struct StationConfig {
    pub callsign: String,
    pub id: u32,
    pub frequency_hz: u64,
    pub latitude: String,
    pub longitude: String,
    pub height: u32,
    pub location: String,
    pub description: String,
    pub url: String,
    /// Software version and modem version, joined with `-`.
    pub software: String,
    pub client: String,
    /// Sign in as a duplex (two-slot) hotspot instead of simplex (DMO).
    pub duplex: bool,
}

/// Duplex sign-in: receive frequency offset from the transmit frequency.
/// BrandMeister treats equal frequencies as a simplex (DMO) hotspot.
pub const DUPLEX_RX_OFFSET_HZ: u64 = 5_000_000;

impl StationConfig {
    /// RX and TX frequency fields for `RPTC`.
    pub fn frequencies(&self) -> (String, String) {
        let tx = self.frequency_hz;
        let rx = if self.duplex { tx.saturating_sub(DUPLEX_RX_OFFSET_HZ) } else { tx };
        (rx.to_string(), tx.to_string())
    }
}

/// Left-aligned and space-padded to `width`; longer text is cut so it
/// cannot shift the fields after it.
fn pad(s: &str, width: usize) -> String {
    let s: String = s.chars().take(width).collect();
    format!("{s:<width$}")
}

/// The platform field of `RPTC`: the OS RedDV runs on, e.g. `Linux:RedDV`.
pub fn platform_client() -> String {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        o => o,
    };
    format!("{os}:RedDV")
}

fn clean_version(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
        .collect()
}

pub fn config_packet(c: &StationConfig) -> Vec<u8> {
    let (rx, tx) = c.frequencies();
    let mut s = String::from("RPTC");
    s += &pad(&c.callsign, 8);
    s += &pad(&format_id(c.id), 8);
    s += &pad(&rx, 9);
    s += &pad(&tx, 9);
    s += "01";
    s += "01";
    s += &pad(&c.latitude, 8);
    s += &pad(&c.longitude, 9);
    s += &format!("{:03}", c.height.min(999));
    s += &pad(&c.location, 20);
    // The description is padded to 20. In the standard layout the
    // 20th character is the slots field, so a duplex sign-in writes 19 + `3`.
    if c.duplex {
        s += &pad(&c.description.chars().take(19).collect::<String>(), 19);
        s.push('3');
    } else {
        s += &pad(&c.description, 20);
    }
    s += &pad(&c.url, 124);
    s += &pad(&clean_version(&c.software), 40);
    s += &pad(&c.client, 40);
    s.into_bytes()
}

/// BrandMeister's ASCII dialect packs the standard HomeBrew fields in
/// reverse bit order: bit 0 slot (set = TS2), bit 1 private call, bits 2–3
/// frame type, bits 4–7 data type or voice sequence. The parrot fixture shows
/// it: a private echo adds `02` to every base value (`18` → `1A`).
pub const SLOT2: u8 = 0x01;
pub const PRIVATE: u8 = 0x02;

/// Time slot (1 or 2) carried in a flags byte.
pub fn slot_of(flags: u8) -> u8 {
    if flags & SLOT2 != 0 {
        2
    } else {
        1
    }
}

/// Whether a flags byte marks a private call.
pub fn is_private(flags: u8) -> bool {
    flags & PRIVATE != 0
}

/// Burst position derived from the `DMRD` flags byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BurstKind {
    Header,
    VoiceSync,
    /// Voice frames B–F (1–5).
    Voice(u8),
    Terminator,
}

impl BurstKind {
    /// Flags written by the ASCII adapter on transmit.
    pub fn tx_flags(self) -> u8 {
        match self {
            BurstKind::Header => 0x18,
            BurstKind::VoiceSync => 0x04,
            BurstKind::Voice(n) => 0x10 * n.clamp(1, 5),
            BurstKind::Terminator => 0x28,
        }
    }

    /// Transmit flags on a given slot. The private bit is left clear; the master
    /// takes the call type from the link control.
    pub fn tx_flags_on(self, slot: u8) -> u8 {
        self.tx_flags() | if slot == 2 { SLOT2 } else { 0 }
    }

    /// Receive mapping on either slot, private or group.
    pub fn from_rx_flags(flags: u8) -> Option<BurstKind> {
        Some(match flags & !(SLOT2 | PRIVATE) {
            0x18 => BurstKind::Header,
            0x04 => BurstKind::VoiceSync,
            0x10 => BurstKind::Voice(1),
            0x20 => BurstKind::Voice(2),
            0x30 => BurstKind::Voice(3),
            0x40 => BurstKind::Voice(4),
            0x50 => BurstKind::Voice(5),
            0x28 => BurstKind::Terminator,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dmrd {
    pub seq: u8,
    pub src: u32,
    pub dst: u32,
    pub repeater: u32,
    pub flags: u8,
    pub stream: u32,
    pub burst: [u8; 33],
    /// The sending hotspot's bit errors in this burst (out of
    /// [`crate::ber::DMR_BURST_PROTECTED`]), from the byte after the burst
    /// in a 55-byte packet (MMDVM-style masters). Not sent by RedDV
    /// (it writes zero there).
    pub hotspot_ber: Option<u8>,
}

fn be24(b: &[u8]) -> u32 {
    (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32
}

impl Dmrd {
    pub const LEN: usize = 53;

    pub fn parse(d: &[u8]) -> Option<Dmrd> {
        if d.len() < Self::LEN || &d[..4] != b"DMRD" {
            return None;
        }
        let mut burst = [0u8; 33];
        burst.copy_from_slice(&d[20..53]);
        Some(Dmrd {
            seq: d[4],
            src: be24(&d[5..8]),
            dst: be24(&d[8..11]),
            repeater: u32::from_be_bytes([d[11], d[12], d[13], d[14]]),
            flags: d[15],
            stream: u32::from_be_bytes([d[16], d[17], d[18], d[19]]),
            burst,
            hotspot_ber: d.get(53).copied(),
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::LEN);
        out.extend_from_slice(b"DMRD");
        out.push(self.seq);
        out.extend_from_slice(&self.src.to_be_bytes()[1..]);
        out.extend_from_slice(&self.dst.to_be_bytes()[1..]);
        out.extend_from_slice(&self.repeater.to_be_bytes());
        out.push(self.flags);
        out.extend_from_slice(&self.stream.to_be_bytes());
        out.extend_from_slice(&self.burst);
        out
    }

    pub fn kind(&self) -> Option<BurstKind> {
        BurstKind::from_rx_flags(self.flags)
    }
}

/// The 9-byte AMBE blocks carried in a 33-byte burst.
pub fn ambe_blocks(burst: &[u8; 33]) -> [[u8; 9]; 3] {
    let mut a = [0u8; 9];
    let mut b = [0u8; 9];
    let mut c = [0u8; 9];
    a.copy_from_slice(&burst[0..9]);
    b[..4].copy_from_slice(&burst[9..13]);
    b[4] = (burst[13] & 0xF0) | (burst[19] & 0x0F);
    b[5..].copy_from_slice(&burst[20..24]);
    c.copy_from_slice(&burst[24..33]);
    [a, b, c]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DmrState {
    Idle,
    Login,
    Auth,
    Config,
    LoggedIn,
}

/// Status changes surfaced to the DMR tile. RedDV wording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DmrStatus {
    SendingLogin,
    AwaitingAuth,
    SendingConfig,
    LoggedIn,
    LoginRejected,
    NoReply,
    MasterClosed,
    MasterNak,
    MasterLost,
    LoggedOut,
}

impl DmrStatus {
    pub fn text(&self) -> &'static str {
        match self {
            DmrStatus::SendingLogin => "Signing in to master…",
            DmrStatus::AwaitingAuth => "Authorising…",
            DmrStatus::SendingConfig => "Sending station configuration…",
            DmrStatus::LoggedIn => "Connected to master",
            DmrStatus::LoginRejected => "Master rejected sign-in, retrying",
            DmrStatus::NoReply => "No reply from master, retrying",
            DmrStatus::MasterClosed => "Master closed the link, reconnecting",
            DmrStatus::MasterNak => "Master asked us to re-register, reconnecting",
            DmrStatus::MasterLost => "Master stopped answering, reconnecting",
            DmrStatus::LoggedOut => "Not connected",
        }
    }

    pub fn is_linked(&self) -> bool {
        matches!(self, DmrStatus::LoggedIn)
    }

    pub fn is_fault(&self) -> bool {
        matches!(
            self,
            DmrStatus::LoginRejected | DmrStatus::NoReply | DmrStatus::MasterClosed | DmrStatus::MasterNak | DmrStatus::MasterLost
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DmrEvent {
    Send(Vec<u8>),
    /// Close and reopen the socket before the next send.
    Reopen,
    Status(DmrStatus),
    Burst(Dmrd),
}

#[derive(Debug)]
pub struct DmrClient {
    pub station: StationConfig,
    password: String,
    state: DmrState,
    last_progress: u64,
    last_ping: u64,
    last_pong: u64,
    /// Delay a fresh login until this time (after a rejection).
    retry_at: Option<u64>,
    /// Reconnecting after a fault: keep the fault visible until logged in.
    recovering: bool,
}

impl DmrClient {
    pub fn new(station: StationConfig, password: impl Into<String>) -> Self {
        DmrClient {
            station,
            password: password.into(),
            state: DmrState::Idle,
            last_progress: 0,
            last_ping: 0,
            last_pong: 0,
            retry_at: None,
            recovering: false,
        }
    }

    fn progress(&self, status: DmrStatus) -> Vec<DmrEvent> {
        if self.recovering {
            Vec::new()
        } else {
            vec![DmrEvent::Status(status)]
        }
    }

    pub fn state(&self) -> DmrState {
        self.state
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
                // RedDV reports the rejection and retries after the login timeout.
                self.state = DmrState::Login;
                self.retry_at = Some(now + LOGIN_TIMEOUT_MS);
                self.recovering = true;
                vec![DmrEvent::Status(DmrStatus::LoginRejected)]
            };
        }
        if d.starts_with(b"MSTCL") {
            return self.restart(now, DmrStatus::MasterClosed);
        }
        if d.starts_with(b"RPTPONG") || d.starts_with(b"MSTPONG") {
            self.last_pong = now;
            return Vec::new();
        }
        let (is_ack, salt) = if d.starts_with(b"MSTACK") {
            (true, d.get(14..22).map(<[u8]>::to_vec))
        } else if d.starts_with(b"RPTACK") {
            let salt = if d.len() >= 14 { d[6..14].to_vec() } else { b"BOGO".to_vec() };
            (true, Some(salt))
        } else {
            (false, None)
        };
        if !is_ack {
            return Vec::new();
        }
        self.last_progress = now;
        let id = self.station.id;
        match self.state {
            DmrState::Login => {
                let salt = salt.unwrap_or_else(|| b"BOGO".to_vec());
                self.state = DmrState::Auth;
                let mut ev = self.progress(DmrStatus::AwaitingAuth);
                ev.push(DmrEvent::Send(auth_packet(id, &salt, &self.password)));
                ev
            }
            DmrState::Auth => {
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
                vec![DmrEvent::Status(DmrStatus::LoggedIn)]
            }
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
                    if now >= at {
                        return self.start(now);
                    }
                    return Vec::new();
                }
                if now.saturating_sub(self.last_progress) >= LOGIN_TIMEOUT_MS {
                    return self.restart(now, DmrStatus::NoReply);
                }
                Vec::new()
            }
        }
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
            software: "RedDV 0.1.0-SIM".into(),
            client: "Windows:RedDV".into(),
            duplex: false,
        }
    }

    #[test]
    fn loopback_fixtures() {
        assert_eq!(login_packet(1_234_567), b"RPTL0012D687");
        assert_eq!(
            String::from_utf8(auth_packet(1_234_567, b"12345678", "example-pass")).unwrap(),
            "RPTK0012D6873FE68A68417A80F625017C749ACBD5FCC83658E723FE2EDCC8CFDF3C51208AC2"
        );
        assert_eq!(ping_packet(1_234_567), b"MSTPING0012D687");
        assert_eq!(close_packet(1_234_567), b"RPTCL0012D687");
        let cfg = config_packet(&station());
        assert_eq!(cfg.len(), 306);
        // Overlong text is cut, never shifting the fields after it.
        let mut long = station();
        long.location = "x".repeat(40);
        long.url = "u".repeat(200);
        assert_eq!(config_packet(&long).len(), 306);
        assert!(platform_client().ends_with(":RedDV") && !platform_client().starts_with(':'));
        #[cfg(target_os = "linux")]
        assert_eq!(platform_client(), "Linux:RedDV");
        assert!(cfg.starts_with(b"RPTCN0CALL  0012D687434300000434300000"));
    }

    #[test]
    fn dmrd_round_trip_and_flags() {
        let f = Dmrd { seq: 3, src: 9990, dst: 3_101_234, repeater: 3_101_234, flags: 0x1A, stream: 0xDEADBEEF, burst: [7; 33], hotspot_ber: None };
        let bytes = f.to_bytes();
        assert_eq!(bytes.len(), 53);
        assert_eq!(Dmrd::parse(&bytes), Some(f.clone()));
        assert_eq!(f.kind(), Some(BurstKind::Header));
        for (flag, kind) in [(0x06, BurstKind::VoiceSync), (0x32, BurstKind::Voice(3)), (0x2A, BurstKind::Terminator)] {
            assert_eq!(BurstKind::from_rx_flags(flag), Some(kind));
        }
        assert_eq!(BurstKind::from_rx_flags(0xFF), None);
        assert_eq!(BurstKind::Voice(5).tx_flags(), 0x50);
    }

    #[test]
    fn login_sequence_and_recovery() {
        let mut c = DmrClient::new(station(), "example-pass");
        let ev = c.start(0);
        assert!(ev.contains(&DmrEvent::Send(login_packet(1_234_567))));
        let mut ack = b"MSTACK0012D687".to_vec();
        ack.extend_from_slice(b"12345678");
        let ev = c.on_datagram(10, &ack);
        assert!(ev.contains(&DmrEvent::Send(auth_packet(1_234_567, b"12345678", "example-pass"))));
        let ev = c.on_datagram(20, b"MSTACK0012D687");
        assert!(matches!(&ev[1], DmrEvent::Send(p) if p.len() == 306));
        assert_eq!(ev[0], DmrEvent::Status(DmrStatus::SendingConfig));
        let ev = c.on_datagram(30, b"MSTACK0012D687");
        assert_eq!(ev, vec![DmrEvent::Status(DmrStatus::LoggedIn)]);
        assert_eq!(c.tick(5_030), vec![DmrEvent::Send(ping_packet(1_234_567))]);
        let ev = c.on_datagram(6_000, b"MSTNAK0012D687");
        assert_eq!(ev[0], DmrEvent::Status(DmrStatus::MasterNak));
        assert!(ev.contains(&DmrEvent::Reopen));
        assert_eq!(c.state(), DmrState::Login);
    }

    #[test]
    fn rejection_during_login_retries_later() {
        let mut c = DmrClient::new(station(), "pw");
        c.start(0);
        assert_eq!(c.on_datagram(5, b"MSTNAK"), vec![DmrEvent::Status(DmrStatus::LoginRejected)]);
        assert!(c.tick(1_000).is_empty());
        assert!(c.tick(LOGIN_TIMEOUT_MS + 5).contains(&DmrEvent::Send(login_packet(1_234_567))));
    }

    #[test]
    fn short_rptack_uses_literal_salt() {
        let mut c = DmrClient::new(station(), "pw");
        c.start(0);
        let ev = c.on_datagram(1, b"RPTACK");
        assert!(ev.contains(&DmrEvent::Send(auth_packet(1_234_567, b"BOGO", "pw"))));
    }
}
