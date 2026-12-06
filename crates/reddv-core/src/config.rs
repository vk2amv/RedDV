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

//! Station and hardware configuration (Setup), stored in `settings.db`
//! ([`crate::settings_db`]). Field names (camelCase) are the stored keys.

use crate::model::{DeviceKind, DmrNetwork};
use serde::{Deserialize, Serialize};

/// Which implementation the session uses for device and network I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Backend {
    /// Deterministic in-process fixtures (a built-in test station).
    Simulated,
    /// Real serial / UDP transports (later milestones).
    Hardware,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    // GENERAL
    pub my_call: String,
    /// Plain digits in Hz; Setup requires at least nine characters.
    pub frequency: String,
    pub comport: String,
    pub invert_dtr: bool,
    pub device: DeviceKind,
    pub power: u32,
    pub mode_timer_rf: String,
    pub mode_timer_net: String,
    pub rxtx_colors: bool,
    pub invert_rxtx_colors: bool,
    pub always_on_top: bool,
    pub language: String,
    pub latitude: String,
    pub longitude: String,
    pub location: String,
    pub description: String,
    pub url: String,
    pub height: u32,
    // DMR
    pub dmr_id: u32,
    pub dmr_id_simple: u32,
    pub dmr_network: DmrNetwork,
    pub dmr_master: String,
    /// UDP port of the BrandMeister master (HomeBrew protocol).
    pub dmr_port: u16,
    pub dmr_password: String,
    /// Network passwords: empty uses the server's published password, else
    /// `PASSWORD` (DMR+ style) or `passw0rd`.
    pub dmrplus_password: String,
    pub tgif_password: String,
    pub adn_password: String,
    pub vkdmr_password: String,
    /// The `other` networks of `dmr-networks.json`.
    pub other_dmr_password: String,
    /// VK-DMR (IPSC3) hotspot options sent at sign-in, e.g. `TalkerAlias=N;ForceDMO=Y`.
    pub vkdmr_options: String,
    /// FreeDMR and SystemX passwords; empty uses the server list's.
    pub freedmr_password: String,
    pub systemx_password: String,
    /// Options strings sent at sign-in (`RPTO`), e.g. FreeDMR's
    /// `TS1=;TS2=235;DIAL=0;TIMER=10;` or DMR+'s `StartRef=4000;TS2_1=262;`.
    /// The Talkgroups tab rewrites the static lists in them.
    pub freedmr_options: String,
    pub systemx_options: String,
    pub adn_options: String,
    pub dmrplus_options: String,
    /// DMR servers the operator added (Setup › DMR › Custom servers).
    pub dmr_custom: Vec<CustomDmrServer>,
    /// Vexillum DMR: the server's shared password (one per server, from its operator).
    pub vex_dmr_password: String,
    /// DMR networks offered in the main-screen network list. Out of the box
    /// only BrandMeister; the operator turns others on in Setup.
    pub dmr_use_bm: bool,
    pub dmr_use_tgif: bool,
    pub dmr_use_freedmr: bool,
    pub dmr_use_dmrplus: bool,
    pub dmr_use_vkdmr: bool,
    pub dmr_use_systemx: bool,
    pub dmr_use_adn: bool,
    pub dmr_use_xlx: bool,
    pub dmr_use_urf: bool,
    pub dmr_use_custom: bool,
    pub dmr_use_vex: bool,
    pub dmr_use_other: bool,
    pub dmr_no_inband: bool,
    pub dmr_qrg: i32,
    // DSTAR
    pub dstar_module: String,
    pub dstar_aprs: bool,
    /// Speak "Linked to …" on the local speaker after a D-STAR link.
    pub dstar_announce: bool,
    /// Same for NXDN, P25, Fusion, M17 and analogue links.
    pub nxdn_announce: bool,
    pub p25_announce: bool,
    pub fusion_announce: bool,
    pub m17_announce: bool,
    pub analog_announce: bool,
    // FUSION
    pub fusion_qth: String,
    /// Status text sent to YSF reflectors in the station-info packet (20).
    pub fusion_status_text: String,
    /// Fusion transmit voice: `DN` (AMBE+2 half rate, the default) or `VW`
    /// (IMBE full rate, needs the IMBE plugin).
    pub fusion_voice: String,
    /// Fusion DG-ID (0–99) stamped on transmitted calls. Received calls are
    /// not filtered by it.
    pub fusion_dg_id: u8,
    // NXDN
    pub nxdn_id: u32,
    /// P25 ID (24 bits). Zero: use the DMR ID (caller).
    pub p25_id: u32,
    // M17 (RedDV addition)
    // ANALOGUE (RedDV addition)
    /// AllStarLink: `app` (AppAuth with the portal account) or `direct`
    /// (IAX user name and secret from the node's owner).
    pub asl_access: String,
    /// AllStarLink portal password, for AppAuth (secret).
    pub asl_password: String,
    /// AppAuth install ID: a UUIDv4 made once (ASL002 `client-id`).
    pub asl_client_id: String,
    /// IAX Direct: user name and secret the node's owner set up.
    pub asl_user: String,
    pub asl_secret: String,
    /// VAFM servers the operator added (Setup › Analogue › VAFM servers).
    pub vafm_servers: Vec<VafmServer>,
    // AMBE
    pub ambe_type: String,
    pub ambe_speed: u32,
    pub ambe_comport: String,
    pub ambe_dmr_id: u32,
    pub ambe_server_host: String,
    pub ambe_server_port: u16,
    pub enable_roger: bool,
    pub dstar_slow_text: String,
    pub ptt_limit_minutes: u32,
    pub ptt_keying: bool,
    pub ptt_comport: String,
    pub ptt_indicator: String,
    pub rx_indicator_enabled: bool,
    pub rx_indicator: String,
    pub enable_web: bool,
    /// Remote access port (listen now, control later; one port for both).
    pub web_port: u16,
    /// Connection security: `own` (RedDV's certificate), `mine` (an
    /// installed certificate) or `http` (plain, behind a TLS proxy only).
    pub web_tls: String,
    /// Who may connect: `local` (this PC only), `subnet` (the networks this
    /// PC is on), `private` (any private network), `any` or `list` (`web_allow`).
    pub web_access: String,
    /// Addresses and networks allowed with `list`, comma-separated.
    pub web_allow: String,
    /// Reverse proxies whose forwarding headers are believed, comma-separated.
    pub web_trusted_proxies: String,
    /// The address the station is reached at from outside, e.g.
    /// `https://radio.example.com` or `https://example.com/reddv`.
    pub web_public_url: String,
    /// Listeners also hear what we transmit.
    pub web_include_tx: bool,
    /// Smoothing buffer for remote audio, ms (60–300).
    pub web_buffer_ms: u32,
    /// Listen sign-in: `open`, `pin`, `password` or `devices`.
    pub listen_auth: String,
    /// Listen PIN and password, stored hashed (see `security::hash_secret`).
    pub listen_pin: String,
    pub listen_password: String,
    /// Listen authenticator secret (base32); empty: off.
    pub listen_totp: String,
    /// Allow open listening from outside private networks.
    pub listen_open_anywhere: bool,
    /// Listener idle timeout in minutes; 0: off.
    pub listen_idle_minutes: u32,
    /// The station's Instance ID: remote control's username, 8 digits
    /// (10000000–99999999). Made on first start; changeable in Setup.
    pub instance_id: String,
    /// Remote control allowed (off until set up).
    pub control_enabled: bool,
    /// Control sign-in: `pin`, `password`, `device`, `device+pin` or `device+password`.
    pub control_auth: String,
    /// Control PIN and password, stored hashed.
    pub control_pin: String,
    pub control_password: String,
    /// Control authenticator secret (base32), with a password; empty: off.
    pub control_totp: String,
    /// Allow control by PIN alone from outside private networks.
    pub control_pin_anywhere: bool,
    /// Controller idle timeout in minutes; 0: off.
    pub control_idle_minutes: u32,
    /// App devices (Android) must be attested and need the phone unlocked
    /// (fingerprint, face or screen lock) to control.
    pub control_app_unlock: bool,
    /// BrandMeister SelfCare API key for talkgroup management (secret).
    pub bm_api_key: String,
    /// TGIF Static TG API token (secret). Not the Hotspot
    /// Security Key, which is `tgif_password`.
    pub tgif_api_token: String,
    // REDDV
    pub backend: Backend,
    /// Reply delay of the simulated device and network, in milliseconds.
    pub sim_reply_ms: u32,
    /// Look up unknown DMR callers on RadioID.
    pub radioid_lookup: bool,
    /// Overlapping calls on different paths: `first` (the first call holds
    /// the speaker) or `selected` (a call on the selected mode cuts in).
    pub overlap_priority: String,
    /// After transmitting, mute the other paths for the QSO hold time.
    pub qso_hold_after_tx: bool,
    /// QSO hold: seconds after the last activity on the QSO's path.
    pub qso_hold_secs: u32,
    /// Microphone noise reduction (RNNoise in RedDV, before any vocoder):
    /// `off`, `low`, `medium` or `high`.
    pub noise_reduction: String,
    /// Call log limit: `size` (keep under `call_log_max_mib`) or `age`
    /// (drop calls older than `call_log_max_days`).
    pub call_log_limit: String,
    pub call_log_max_mib: u32,
    pub call_log_max_days: u32,
    /// Sign in to the DMR network as a duplex (two-slot) hotspot. Off: simplex
    /// (DMO), which BrandMeister serves on one slot.
    pub dmr_duplex: bool,
    /// Development only: folder holding cached copies of the Update sources.
    /// Empty: a `download-cache` folder beside the executable, else online.
    pub update_source: String,
}

/// One operator-configured VAFM server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VafmServer {
    pub name: String,
    pub host: String,
    pub port: u16,
    /// `udp` or `tcp`.
    pub transport: String,
    /// Sent once after connecting; empty when the server is open.
    pub passphrase: String,
}

/// One operator-configured DMR server (MMDVM HomeBrew protocol).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomDmrServer {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub password: String,
    /// Sent to the server in the `RPTO` options packet; may be empty.
    pub options: String,
}


impl Default for Config {
    fn default() -> Self {
        Config {
            my_call: "NOCALL".into(),
            frequency: "434300000".into(),
            comport: "COM1".into(),
            invert_dtr: false,
            device: DeviceKind::AmbeSerial,
            power: 128,
            mode_timer_rf: "15".into(),
            mode_timer_net: "5".into(),
            rxtx_colors: false,
            invert_rxtx_colors: false,
            always_on_top: false,
            language: "English".into(),
            // Sent to DMR networks at sign-in (BrandMeister's map and device page).
            latitude: "-33.8688".into(),
            longitude: "+151.2093".into(),
            location: "Sydney".into(),
            description: "RedDV".into(),
            url: "reddv.harveylabs.net".into(),
            height: 1,
            dmr_id: 2_040_000,
            dmr_id_simple: 2_040_000,
            dmr_network: DmrNetwork::BM,
            dmr_master: "213.222.29.197".into(),
            dmr_port: crate::dmr::DEFAULT_PORT,
            dmr_password: "passw0rd".into(),
            dmrplus_password: String::new(),
            tgif_password: "passw0rd".into(),
            adn_password: String::new(),
            vkdmr_password: String::new(),
            other_dmr_password: String::new(),
            vkdmr_options: String::new(),
            freedmr_password: String::new(),
            systemx_password: String::new(),
            freedmr_options: String::new(),
            systemx_options: String::new(),
            adn_options: String::new(),
            dmrplus_options: String::new(),
            dmr_custom: Vec::new(),
            vex_dmr_password: String::new(),
            dmr_use_bm: true,
            dmr_use_tgif: false,
            dmr_use_freedmr: false,
            dmr_use_dmrplus: false,
            dmr_use_vkdmr: false,
            dmr_use_systemx: false,
            dmr_use_adn: false,
            dmr_use_xlx: false,
            dmr_use_urf: false,
            dmr_use_custom: false,
            dmr_use_vex: false,
            dmr_use_other: false,
            dmr_no_inband: false,
            dmr_qrg: 0,
            dstar_module: "D".into(),
            dstar_aprs: false,
            dstar_announce: true,
            nxdn_announce: true,
            p25_announce: true,
            fusion_announce: true,
            m17_announce: true,
            analog_announce: true,
            fusion_qth: "QF56od".into(),
            fusion_status_text: "RedDV by VK2AMV".into(),
            fusion_voice: "DN".into(),
            fusion_dg_id: 0,
            nxdn_id: 9999,
            p25_id: 0,
            asl_access: "app".into(),
            asl_password: String::new(),
            asl_client_id: String::new(),
            asl_user: String::new(),
            asl_secret: String::new(),
            vafm_servers: Vec::new(),
            ambe_type: "AMBE3000".into(),
            ambe_speed: 460_800,
            ambe_comport: "COM1".into(),
            ambe_dmr_id: 2_043_000,
            ambe_server_host: "192.168.1.10".into(),
            ambe_server_port: 2460,
            enable_roger: true,
            dstar_slow_text: "RedDV by VK2AMV".into(),
            ptt_limit_minutes: 5,
            ptt_keying: false,
            ptt_comport: "COM1".into(),
            ptt_indicator: "CTS".into(),
            rx_indicator_enabled: true,
            rx_indicator: "DTR".into(),
            enable_web: false,
            web_port: 8080,
            web_tls: "own".into(),
            web_access: "local".into(),
            web_allow: String::new(),
            web_trusted_proxies: String::new(),
            web_public_url: String::new(),
            web_include_tx: true,
            web_buffer_ms: 150,
            listen_auth: "open".into(),
            listen_pin: String::new(),
            listen_password: String::new(),
            listen_totp: String::new(),
            listen_open_anywhere: false,
            listen_idle_minutes: 30,
            instance_id: String::new(),
            control_enabled: false,
            control_auth: "device+pin".into(),
            control_pin: String::new(),
            control_password: String::new(),
            control_totp: String::new(),
            control_pin_anywhere: false,
            control_idle_minutes: 30,
            control_app_unlock: true,
            bm_api_key: String::new(),
            tgif_api_token: String::new(),
            backend: Backend::Simulated,
            sim_reply_ms: 350,
            radioid_lookup: true,
            overlap_priority: "first".into(),
            qso_hold_after_tx: true,
            qso_hold_secs: 30,
            noise_reduction: "medium".into(),
            call_log_limit: "size".into(),
            call_log_max_mib: 1024,
            call_log_max_days: 365,
            dmr_duplex: false,
            update_source: String::new(),
        }
    }
}

/// Settings used when the device, a network or a reflector connects. Changing
/// one while connected takes effect only after a reconnect.
/// Everything else is read when it is used and applies at once.
macro_rules! connection_fields {
    ($m:ident) => {
        $m!(
            my_call: "Callsign",
            frequency: "Frequency",
            comport: "Radio COM port",
            invert_dtr: "Invert DTR",
            device: "Hardware",
            power: "TX power",
            latitude: "Latitude",
            longitude: "Longitude",
            location: "Location",
            description: "Description",
            url: "URL",
            height: "Height",
            dmr_id: "DMR hotspot ID",
            dmr_network: "DMR network",
            dmr_master: "Master address",
            dmr_port: "Master port",
            dmr_password: "Hotspot password",
            dmrplus_password: "DMR+ password",
            tgif_password: "TGIF password",
            adn_password: "ADN Systems password",
            vkdmr_password: "VK-DMR password",
            other_dmr_password: "Other networks password",
            vkdmr_options: "VK-DMR options",
            freedmr_password: "FreeDMR password",
            systemx_password: "SystemX password",
            dmr_custom: "Custom DMR servers",
            vex_dmr_password: "Vexillum DMR password",
            dmr_qrg: "QRG correction",
            dmr_duplex: "Duplex sign-in",
            dstar_module: "D-STAR local module",
            fusion_qth: "Fusion QTH locator",
            fusion_status_text: "Fusion status text",
            nxdn_id: "NXDN ID",
            p25_id: "P25 ID",
            ambe_type: "AMBE model",
            ambe_speed: "Vocoder serial speed",
            ambe_comport: "Vocoder COM port",
            ambe_server_host: "AMBEserver host",
            ambe_server_port: "AMBEserver port",
            ptt_keying: "Hardware PTT",
            ptt_comport: "PTT COM port",
            ptt_indicator: "PTT input",
            rx_indicator_enabled: "RX indication",
            rx_indicator: "RX indicator line",
            backend: "Backend",
            sim_reply_ms: "Simulated reply delay"
        )
    };
}

impl Config {
    /// Labels of the connection settings that differ between `self` and `new`.
    pub fn connection_changes(&self, new: &Config) -> Vec<&'static str> {
        let mut out = Vec::new();
        macro_rules! diff {
            ($($f:ident: $label:expr),*) => { $( if self.$f != new.$f { out.push($label); } )* };
        }
        connection_fields!(diff);
        out
    }

    /// `new`, but with the connection settings of `self`: what applies while
    /// connected until the next reconnect.
    pub fn with_connection_of(&self, mut new: Config) -> Config {
        macro_rules! keep {
            ($($f:ident: $label:expr),*) => { $( new.$f = self.$f.clone(); )* };
        }
        connection_fields!(keep);
        new
    }
}

/// Control sign-in choices (see [`Config::control_auth`]).
pub const CONTROL_AUTH: [&str; 5] = ["pin", "password", "device", "device+pin", "device+password"];

/// A new random Instance ID (8 digits, never starting with 0).
pub fn new_instance_id() -> String {
    let b = crate::security::random_bytes(4);
    let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) % 90_000_000;
    (10_000_000 + n).to_string()
}

pub fn valid_instance_id(id: &str) -> bool {
    id.len() == 8 && id.parse::<u32>().is_ok_and(|n| (10_000_000..=99_999_999).contains(&n))
}

/// Browser monitor access choices (see [`Config::web_access`]).
pub const WEB_ACCESS: [&str; 5] = ["local", "subnet", "private", "any", "list"];

/// Check one allowed-address entry: an IPv4/IPv6 address, optionally `/prefix`.
fn valid_net(s: &str) -> bool {
    let (a, p) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    let Ok(addr) = a.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>() else { return false };
    let max = if addr.is_ipv4() { 32 } else { 128 };
    p.is_none_or(|p| p.parse::<u8>().is_ok_and(|p| p <= max))
}

/// Speeds accepted for the vocoder port.
pub const AMBE_SPEEDS: [u32; 3] = [230_400, 460_800, 921_600];

impl Config {
    /// Normalise fields the way Setup's Save does: trim and cap the callsign
    /// at eight characters, fit the D-STAR slow text to 20 characters.
    /// The call log trim rule.
    pub fn call_log_limit(&self) -> crate::calllog::Limit {
        if self.call_log_limit == "age" {
            crate::calllog::Limit::Days(self.call_log_max_days)
        } else {
            crate::calllog::Limit::Bytes(self.call_log_max_mib as u64 * 1024 * 1024)
        }
    }

    pub fn normalise(&mut self) {
        self.my_call = self.my_call.trim().to_uppercase().chars().take(8).collect();
        self.frequency = self.frequency.trim().to_owned();
        if self.fusion_voice != "VW" {
            self.fusion_voice = "DN".into();
        }
        self.fusion_dg_id = self.fusion_dg_id.min(99);
        for o in [&mut self.freedmr_options, &mut self.systemx_options, &mut self.adn_options, &mut self.dmrplus_options, &mut self.vkdmr_options] {
            *o = o.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_owned();
        }
        if self.overlap_priority != "selected" {
            self.overlap_priority = "first".into();
        }
        self.qso_hold_secs = self.qso_hold_secs.clamp(5, 600);
        self.noise_reduction = crate::denoise::NoiseLevel::parse(&self.noise_reduction).as_str().into();
        if self.call_log_limit != "age" {
            self.call_log_limit = "size".into();
        }
        self.call_log_max_mib = self.call_log_max_mib.clamp(1, 1_048_576);
        self.call_log_max_days = self.call_log_max_days.clamp(1, 36_500);
        // The selected network must be one that is offered.
        if !self.dmr_enabled(self.dmr_network) {
            if let Some(n) = DmrNetwork::ALL.into_iter().find(|n| self.dmr_enabled(*n)) {
                self.dmr_network = n;
            }
        }
        for c in &mut self.dmr_custom {
            c.name = c.name.trim().to_owned();
            c.host = c.host.trim().to_owned();
            c.options = c.options.trim().to_owned();
        }
        let text: String = self.dstar_slow_text.chars().take(20).collect();
        self.dstar_slow_text = format!("{text:<20}");
        self.fusion_status_text = self.fusion_status_text.trim().chars().take(20).collect();
        self.power = self.power.clamp(10, 255);
        // The RX indicator drives DTR or RTS.
        if !matches!(self.rx_indicator.as_str(), "DTR" | "RTS") {
            self.rx_indicator = "DTR".into();
        }
        if !WEB_ACCESS.contains(&self.web_access.as_str()) {
            self.web_access = "local".into();
        }
        let tidy = |s: &str| s.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        self.web_allow = tidy(&self.web_allow);
        self.web_trusted_proxies = tidy(&self.web_trusted_proxies);
        self.web_public_url = self.web_public_url.trim().trim_end_matches('/').to_owned();
        if !["own", "mine", "http"].contains(&self.web_tls.as_str()) {
            self.web_tls = "own".into();
        }
        self.web_buffer_ms = self.web_buffer_ms.clamp(60, 300);
        if !["open", "pin", "password", "devices"].contains(&self.listen_auth.as_str()) {
            self.listen_auth = "open".into();
        }
        self.listen_idle_minutes = self.listen_idle_minutes.min(7 * 24 * 60);
        if !matches!(self.asl_access.as_str(), "app" | "direct") {
            self.asl_access = "app".into();
        }
        self.asl_user = self.asl_user.trim().to_owned();
        if !crate::asl::is_uuid_v4(&self.asl_client_id) {
            self.asl_client_id = crate::asl::new_client_id();
        }
        for v in &mut self.vafm_servers {
            v.name = v.name.trim().to_owned();
            v.host = v.host.trim().to_owned();
            v.transport = if v.transport.trim().eq_ignore_ascii_case("tcp") { "tcp".into() } else { "udp".into() };
            if v.port == 0 {
                v.port = crate::vafm::DEFAULT_PORT;
            }
        }
        self.instance_id = self.instance_id.trim().to_owned();
        if self.instance_id.is_empty() {
            self.instance_id = new_instance_id();
        }
        if !CONTROL_AUTH.contains(&self.control_auth.as_str()) {
            self.control_auth = "device+pin".into();
        }
        self.control_idle_minutes = self.control_idle_minutes.min(7 * 24 * 60);
        if !AMBE_SPEEDS.contains(&self.ambe_speed) {
            self.ambe_speed = 460_800;
        }
        self.sim_reply_ms = self.sim_reply_ms.clamp(1, 5_000);
        self.p25_id = self.p25_id.min(0xFF_FFFF);
    }

    /// Blocking validation errors for Save.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (name, o) in [
            ("FreeDMR", &self.freedmr_options),
            ("SystemX", &self.systemx_options),
            ("ADN Systems", &self.adn_options),
            ("DMR+", &self.dmrplus_options),
            ("VK-DMR", &self.vkdmr_options),
        ] {
            if !o.is_ascii() || o.chars().any(|c| c.is_control()) {
                errors.push(format!("{name} options: use plain text (letters, digits, = , ;)."));
            } else if o.len() > crate::homebrew::OPTIONS_MAX {
                errors.push(format!("{name} options are {} characters; the limit is {}.", o.len(), crate::homebrew::OPTIONS_MAX));
            }
        }
        if self.enable_web {
            for p in self.web_trusted_proxies.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|s| !s.is_empty()) {
                if !valid_net(p) {
                    errors.push(format!("Remote control: trusted proxy {p} is not an IP address or network."));
                }
            }
            let u = self.web_public_url.trim();
            if !(u.is_empty() || u.starts_with("https://") || u.starts_with("http://")) {
                errors.push("Remote control: the public address must start with https:// (or http://).".into());
            }
            let set = |s: &str| !s.trim().is_empty();
            match self.listen_auth.as_str() {
                "pin" if !set(&self.listen_pin) => errors.push("Remote control: set a listen PIN.".into()),
                "password" if !set(&self.listen_password) => errors.push("Remote control: set a listen password.".into()),
                _ => {}
            }
            if self.listen_auth == "pin" && !self.listen_pin.starts_with(crate::security::HASH_PREFIX) && !self.listen_pin.chars().all(|c| c.is_ascii_digit()) {
                errors.push("Remote control: the listen PIN must be digits only.".into());
            }
            if self.control_enabled {
                let (pin, password) = (self.control_auth.ends_with("pin"), self.control_auth.ends_with("password"));
                if pin && !set(&self.control_pin) {
                    errors.push("Remote control: set a control PIN.".into());
                }
                if password && !set(&self.control_password) {
                    errors.push("Remote control: set a control password.".into());
                }
                if pin && !self.control_pin.starts_with(crate::security::HASH_PREFIX) && !self.control_pin.trim().chars().all(|c| c.is_ascii_digit()) {
                    errors.push("Remote control: the control PIN must be digits only.".into());
                }
            }
        }
        // Empty: made when the settings are normalised.
        if !self.instance_id.is_empty() && !valid_instance_id(&self.instance_id) {
            errors.push("Remote control: the Instance ID must be 8 digits, 10000000 to 99999999.".into());
        }
        if self.enable_web && self.web_access == "list" {
            let entries: Vec<&str> = self.web_allow.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
            if entries.is_empty() {
                errors.push("Remote control: list at least one allowed address or network.".into());
            }
            for e in entries.iter().filter(|e| !valid_net(e)) {
                errors.push(format!("Remote control: {e} is not an IP address or network (e.g. 192.168.1.20, 192.168.1.0/24 or fd00::/8)."));
            }
        }
        let degrees = |v: &str, max: f64| v.trim().is_empty() || v.trim().parse::<f64>().is_ok_and(|d| d.is_finite() && d.abs() <= max);
        if !degrees(&self.latitude, 90.0) {
            errors.push("General: latitude must be signed degrees between -90 and +90, e.g. -33.8688.".into());
        }
        if !degrees(&self.longitude, 180.0) {
            errors.push("General: longitude must be signed degrees between -180 and +180, e.g. +151.2093.".into());
        }
        if self.my_call.trim().chars().count() < 2 {
            errors.push("Callsign needs at least two characters.".into());
        }
        if self.frequency.trim().len() < 9 {
            errors.push("Frequency needs at least nine digits (Hz).".into());
        } else if self.frequency.trim().parse::<u64>().is_err() {
            errors.push("Frequency must be digits only (Hz).".into());
        }
        if self.mode_timer_rf.trim().is_empty() || self.mode_timer_net.trim().is_empty() {
            errors.push("RF and network mode timers must not be empty.".into());
        }
        if !["AMBE3000", "AMBE3003"].contains(&self.ambe_type.as_str()) {
            errors.push("AMBE model must be AMBE3000 or AMBE3003.".into());
        }
        if !(3..=5).contains(&self.ptt_limit_minutes) {
            errors.push("PTT limit must be 3, 4 or 5 minutes.".into());
        }
        if !DmrNetwork::ALL.into_iter().any(|n| self.dmr_enabled(n)) {
            errors.push("Turn on at least one DMR network (Setup › DMR).".into());
        }
        let mut vafm = std::collections::BTreeSet::new();
        for v in &self.vafm_servers {
            let label = if v.name.trim().is_empty() { "A VAFM server" } else { v.name.trim() };
            if v.name.trim().is_empty() || v.host.trim().is_empty() {
                errors.push(format!("{label} needs a name and host."));
            }
            if !vafm.insert(v.name.trim().to_ascii_uppercase()) {
                errors.push(format!("Two VAFM servers are called {label}."));
            }
        }
        if self.asl_access == "direct" && (self.asl_user.trim().is_empty() || self.asl_secret.is_empty()) {
            errors.push("AllStarLink IAX Direct needs the user name and secret from the node's owner (Setup › Analogue).".into());
        }
        if self.dmr_use_custom && self.dmr_custom.is_empty() {
            errors.push("Custom DMR servers are turned on but none is configured (Setup › DMR › Custom servers).".into());
        }
        let mut names = std::collections::BTreeSet::new();
        for c in &self.dmr_custom {
            let label = if c.name.trim().is_empty() { "A custom DMR server" } else { c.name.trim() };
            if c.name.trim().is_empty() || c.host.trim().is_empty() || c.port == 0 {
                errors.push(format!("{label} needs a name, host and port."));
            }
            if [&c.name, &c.host, &c.password].iter().any(|v| v.contains('|')) {
                errors.push(format!("{label}: the | character is not allowed."));
            }
            if !names.insert(c.name.trim().to_ascii_uppercase()) {
                errors.push(format!("Two custom DMR servers are called {label}."));
            }
        }
        errors
    }

    /// Non-blocking frequency editor feedback (satellite sub-bands).
    pub fn frequency_warning(&self) -> Option<String> {
        let hz: u64 = self.frequency.trim().parse().ok()?;
        let warn = (145_800_000..=146_000_000).contains(&hz) || (435_000_000..=438_000_000).contains(&hz);
        warn.then(|| "This frequency is inside a satellite sub-band.".to_owned())
    }

    /// Whether a DMR network is offered in the main-screen list.
    pub fn dmr_enabled(&self, n: DmrNetwork) -> bool {
        match n {
            DmrNetwork::BM => self.dmr_use_bm,
            DmrNetwork::TGIF => self.dmr_use_tgif,
            DmrNetwork::FREEDMR => self.dmr_use_freedmr,
            DmrNetwork::DMRPLUS => self.dmr_use_dmrplus,
            DmrNetwork::VKDMR => self.dmr_use_vkdmr,
            DmrNetwork::SYSTEMX => self.dmr_use_systemx,
            DmrNetwork::ADNSYSTEMS => self.dmr_use_adn,
            DmrNetwork::XLXDMR => self.dmr_use_xlx,
            DmrNetwork::URF => self.dmr_use_urf,
            DmrNetwork::CUSTOM => self.dmr_use_custom,
            DmrNetwork::VEX => self.dmr_use_vex,
            DmrNetwork::OTHER => self.dmr_use_other,
        }
    }

    pub fn frequency_hz(&self) -> u64 {
        self.frequency.trim().parse().unwrap_or(0)
    }

    /// The ID sent on P25: the P25 ID, else the DMR ID (caller).
    pub fn p25_local_id(&self) -> u32 {
        if self.p25_id != 0 {
            self.p25_id
        } else {
            self.ambe_dmr_id & 0xFF_FFFF
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_json_round_trip() {
        let c = Config::default();
        assert_eq!(c.my_call, "NOCALL");
        assert_eq!(c.frequency, "434300000");
        assert_eq!(c.device, DeviceKind::AmbeSerial);
        assert_eq!(c.backend, Backend::Simulated);
        assert_eq!(c.ambe_speed, 460_800);
        let mut c2 = c.clone();
        c2.device = DeviceKind::AmbeServer;
        c2.my_call = "VK0XYZ".into();
        let back: Config = serde_json::from_str(&serde_json::to_string(&c2).unwrap()).unwrap();
        assert_eq!(back, c2);
        // Missing fields take their defaults.
        let partial: Config = serde_json::from_str(r#"{"myCall":"VK0ABC"}"#).unwrap();
        assert_eq!((partial.my_call.as_str(), partial.dmr_port), ("VK0ABC", c.dmr_port));
    }

    #[test]
    fn remote_control_allowed_list_is_checked() {
        let mut c = Config { enable_web: true, web_access: "list".into(), ..Config::default() };
        assert!(c.validate().iter().any(|e| e.contains("at least one")));
        c.web_allow = "192.168.1.20 , 10.0.0.0/8;fd00::/8\n[fe80::1]".into();
        c.normalise();
        assert_eq!(c.web_allow, "192.168.1.20, 10.0.0.0/8, fd00::/8, [fe80::1]");
        assert!(c.validate().is_empty(), "{:?}", c.validate());
        c.web_allow = "10.0.0.0/33, nonsense".into();
        assert_eq!(c.validate().len(), 2);
        let mut c = Config { web_access: "lan".into(), ..Config::default() };
        c.normalise();
        assert_eq!(c.web_access, "local", "unknown choices fall back to this PC only");
    }

    #[test]
    fn normalise_fixes_out_of_range_values() {
        let mut c = Config { ambe_speed: 1234, rx_indicator: "CTS".into(), ..Config::default() };
        c.normalise();
        assert_eq!((c.ambe_speed, c.rx_indicator.as_str()), (460_800, "DTR"));
    }

    #[test]
    fn hotspot_details_default_to_sydney_and_check_degrees() {
        let c = Config::default();
        assert_eq!((c.latitude.as_str(), c.longitude.as_str(), c.location.as_str()), ("-33.8688", "+151.2093", "Sydney"));
        assert_eq!((c.description.as_str(), c.url.as_str()), ("RedDV", "reddv.harveylabs.net"));
        assert_eq!(c.fusion_qth, "QF56od");
        assert!(!c.validate().iter().any(|e| e.contains("itude")), "{:?}", c.validate());
        let mut bad = c.clone();
        bad.latitude = "-133.8".into();
        bad.longitude = "east".into();
        let e = bad.validate();
        assert!(e.iter().any(|e| e.contains("latitude")) && e.iter().any(|e| e.contains("longitude")), "{e:?}");
    }

    #[test]
    fn instance_id_and_control_sign_in() {
        let mut c = Config::default();
        c.normalise();
        assert!(valid_instance_id(&c.instance_id), "made on normalise: {}", c.instance_id);
        let id = c.instance_id.clone();
        c.normalise();
        assert_eq!(c.instance_id, id, "kept once made");
        assert!(!valid_instance_id("01234567") && !valid_instance_id("1234567") && valid_instance_id("99999999"));
        c.instance_id = "1234".into();
        assert!(c.validate().iter().any(|e| e.contains("Instance ID")));
        let mut c = Config { enable_web: true, control_enabled: true, ..Config::default() };
        c.normalise();
        assert_eq!(c.control_auth, "device+pin");
        assert!(c.validate().iter().any(|e| e.contains("control PIN")));
        c.control_pin = "12ab56".into();
        assert!(c.validate().iter().any(|e| e.contains("digits only")));
        c.control_pin = "246810".into();
        assert!(c.validate().is_empty(), "{:?}", c.validate());
        c.control_auth = "nonsense".into();
        c.normalise();
        assert_eq!(c.control_auth, "device+pin", "unknown choices fall back to the default");
    }

    #[test]
    fn validation() {
        let mut c = Config::default();
        assert!(c.validate().is_empty());
        c.my_call = " x ".into();
        c.frequency = "4343".into();
        c.mode_timer_rf = "".into();
        assert_eq!(c.validate().len(), 3);
        c.my_call = "  vk0abcdefgh ".into();
        c.normalise();
        assert_eq!(c.my_call, "VK0ABCDE");
        c.frequency = "435500000".into();
        assert!(c.frequency_warning().is_some());
    }
}
