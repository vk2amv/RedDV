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

//! UI-independent session: owns configuration, user settings, the device and
//! network sessions, and the display state. The shell sends [`Command`]s,
//! calls [`Session::tick`] on a timer (20 ms in the app) and renders
//! [`Snapshot`]s. Time is passed in, so tests drive a virtual clock.

use crate::ambe::{self, Control, Profile};
use crate::catalog::{Directory, Subscriber, Talkgroup};
use crate::config::{Backend as BackendKind, Config};
use crate::dmr::{BurstKind, DmrClient, DmrEvent, DmrStatus, Dmrd, StationConfig};
use crate::model::*;
use crate::sim::SimBackend;
use crate::transport::{Backend, DatagramPort, DevicePort, HardwareBackend, LinkUpdate, ReflectorPort, SimEvent};
use crate::user_settings::{ReflectorChoice, UserSettings};
use chrono::{NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const ACTIVITY_EXPIRY_MS: u64 = 600;
pub const LASTHEARD_ROWS: usize = 13;
const AMBE_KEEPALIVE_MS: u64 = 5_000;
/// After a call to M17 `#PARROT`, the echo should start within this long;
/// otherwise the reflector has no parrot.
const PARROT_REPLY_MS: u64 = 5_000;
/// A lasting fault stays in the status bar this long against background
/// messages, so remote clients see it too; the operator's next command
/// replaces it.
const FAULT_HOLD_MS: u64 = 15_000;
const AMBE_STALE_MS: u64 = 10_000;
const RADIO_PROBE_MS: u64 = 200;
const RADIO_PROBES: u32 = 20;
/// Call fields the Lastheard row handler suppresses.
const SUPPRESSED_CALLS: [&str; 3] = ["5057", "4000", "ANSAGE"];

// ---------------------------------------------------------------- storage

/// The data folder: `settings.db` (Setup and the operator's selections),
/// `lists.db` and `calllog.db`.
#[derive(Debug, Clone)]
pub struct DataStore {
    pub dir: PathBuf,
    /// The settings file's name (`settings.db` unless RedDV was started with another).
    pub settings_name: String,
}

impl DataStore {
    pub fn new(dir: impl Into<PathBuf>, settings_name: Option<&str>) -> Self {
        DataStore { dir: dir.into(), settings_name: settings_name.unwrap_or(crate::settings_db::FILE).to_owned() }
    }
    pub fn settings_path(&self) -> PathBuf {
        self.dir.join(&self.settings_name)
    }
    fn db(&self) -> Result<crate::settings_db::SettingsDb, String> {
        crate::settings_db::SettingsDb::open(&self.settings_path())
    }
    /// Whether Setup has been saved (no: the first start, which offers the wizard).
    pub fn has_settings(&self) -> bool {
        self.settings_path().exists() && self.db().is_ok_and(|d| d.has_config())
    }
    /// The saved settings. A station without an Instance ID gets one, kept
    /// at once when Setup has been saved before (otherwise with the first save).
    pub fn load_config(&self) -> Config {
        let mut c: Config = self.db().map(|d| d.load_config()).unwrap_or_default();
        if !crate::config::valid_instance_id(&c.instance_id) {
            c.instance_id = crate::config::new_instance_id();
            if self.has_settings() {
                let _ = self.save_config(&c);
            }
        }
        c
    }
    pub fn save_config(&self, cfg: &Config) -> Result<(), String> {
        self.db()?.save_config(cfg)
    }
    pub fn load_user(&self) -> UserSettings {
        self.db().map(|d| d.load_state()).unwrap_or_default()
    }
    pub fn save_user(&self, u: &UserSettings) -> Result<(), String> {
        self.db()?.save_state(u)
    }
}

/// Wall-clock time for Lastheard and the call log.
pub trait WallClock: Send {
    fn now_local(&self) -> NaiveDateTime;
    /// UTC, Unix milliseconds (the call log keeps it for exports).
    fn now_utc_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }
}

pub struct SystemClock;
impl WallClock for SystemClock {
    fn now_local(&self) -> NaiveDateTime {
        chrono::Local::now().naive_local()
    }
}

pub struct FixedClock(pub NaiveDateTime);
impl WallClock for FixedClock {
    fn now_local(&self) -> NaiveDateTime {
        self.0
    }
}

pub fn format_12h(t: &NaiveDateTime) -> String {
    let (pm, h) = t.hour12();
    format!("{}:{:02} {}", h, t.minute(), if pm { "PM" } else { "AM" })
}

// ---------------------------------------------------------------- commands

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command {
    SetSerial { on: bool },
    /// Disconnect and connect again with the saved Setup.
    Reconnect,
    #[serde(rename_all = "camelCase")]
    SetProtocol { mode: Mode, on: bool },
    SelectMode { mode: Mode },
    /// Re-send the modem mode (protocol tile double-click).
    SendModeToModem { mode: Mode },
    Link,
    Unlink,
    SelectDStarFamily { family: DStarFamily },
    SelectFusionFamily { family: FusionFamily },
    /// DMR network picked on the main screen.
    /// `other`: with `OTHER`, the `dmr-networks.json` network id.
    SelectDmrNetwork {
        network: DmrNetwork,
        #[serde(default)]
        other: Option<String>,
    },
    /// The server of a DMR network whose server is the connection (DMR+,
    /// VK-DMR, FreeDMR, SystemX, ADN, other networks, custom servers), picked
    /// in the DMR tile. While DMR is on, RedDV signs in to it.
    SelectDmrServer { name: String },
    /// NXDN, P25 or M17: the native reflectors or `URF`.
    SelectModeFamily { family: String },
    SelectReflector { name: String },
    SelectModule { module: String },
    SetDial { text: String },
    /// Put the last played DMR call's path in the dial: its talkgroup (group)
    /// or the caller's ID (private), and on a duplex hotspot its slot.
    DialLastHeard,
    #[serde(rename_all = "camelCase")]
    SetCallType { call_type: CallType },
    /// DMR transmit slot: 1, 2, or 0 for the network default.
    SetTxSlot { slot: u8 },
    SetRxSlots { slots: RxSlots },
    /// BrandMeister: drop the dynamic talkgroups on a slot with a TG 4000 call.
    UnlinkSlot { slot: u8 },
    /// BrandMeister: link a talkgroup dynamically with a short call (no API key).
    LinkTalkgroupByCall { talkgroup: u32, slot: u8 },
    /// Plugins tab.
    SetPluginEnabled { id: String, on: bool },
    RestartPlugin { id: String },
    RescanPlugins,
    /// `provider`: `auto`, `device` or a plugin id.
    SetCodecProvider { codec: String, provider: String },
    /// Switch one provider on or off for one codec (applies from the next frame).
    SetProviderEnabled { codec: String, provider: String, on: bool },
    AddPluginManifest { path: String },
    RemovePluginManifest { path: String },
    SetPtt { on: bool },
    /// Microphone noise reduction: `off`, `low`, `medium` or `high`.
    SetNoiseLevel { level: String },
    /// F2 (up) / F3 (down): one level along Off, Low, Medium, High.
    StepNoiseLevel { up: bool },
    SetGain { mode: Mode, mic: i8, spk: i8 },
    #[serde(rename_all = "camelCase")]
    SetVox { enabled: bool, threshold: u32, hang_ms: u32 },
    SetSpeakerMute { on: bool },
    SetModeMute { mode: Mode, on: bool },
    /// M17 destination for the next calls: `@ALL`, `#PARROT` or a callsign
    ///. Linking a reflector sets it back to `@ALL`.
    SetM17Destination { to: String },
    /// Transmit on the path the last played call came in on (like PTT, toggled).
    Reply { on: bool },
    /// Start a reply session on a path picked from Lastheard (no transmit).
    ReplyTo { route: Route },
    /// End the QSO hold now: every path plays again.
    ResetQso,
    /// Delete every call from the call log.
    ClearCallLog,
    Simulate { event: SimEvent },
    AprsSend { to: String, text: String },
    AprsMarkRead,
    /// Static talkgroup via the HomeBrew options string (FreeDMR, SystemX, ADN, DMR+).
    NetworkLinkTalkgroup { talkgroup: u32, slot: u8 },
    NetworkUnlinkTalkgroup { talkgroup: u32, slot: Option<u8> },
    NetworkUnlinkAll,
}

// ---------------------------------------------------------------- snapshot

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkState {
    Off,
    Linking,
    Linked,
    Fault,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tile {
    pub mode: Mode,
    pub label: &'static str,
    /// Switch position.
    pub on: bool,
    /// Switch can be operated (device detected and mode supported).
    pub available: bool,
    pub state: LinkState,
    pub status: String,
    pub last_call: String,
    /// A vocoder plugin this mode needs is not installed (P25 without IMBE).
    pub plugin_missing: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Station {
    pub call: String,
    pub name: String,
    pub city: String,
    pub country: String,
    pub info: String,
    pub mode: String,
    pub destination: String,
    /// The codec and where it runs, e.g. "AMBE+2 - Hardware" or "IMBE - Plugin":
    /// set from the frames actually vocoded in this call (receive or transmit).
    pub codec: String,
}

/// A path a call travels on: a mode, and for DMR the talkgroup (or, for a
/// private call, the other station's ID) and slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub mode: Mode,
    /// DMR: talkgroup, or the other station's ID when `private`. 0 otherwise.
    #[serde(default)]
    pub tg: u32,
    /// DMR slot the call used (0: any).
    #[serde(default)]
    pub slot: u8,
    #[serde(default)]
    pub private: bool,
}

impl Route {
    fn mode(mode: Mode) -> Route {
        Route { mode, tg: 0, slot: 0, private: false }
    }

    /// Same path: the mode, and for DMR the talkgroup or private partner.
    /// The slot is not compared (a simplex hotspot reports either).
    pub fn same_path(&self, o: &Route) -> bool {
        self.mode == o.mode && (self.mode != Mode::Dmr || (self.tg == o.tg && self.private == o.private))
    }
}

/// A QSO in progress: other paths stay muted until `hold` after `last`.
#[derive(Debug, Clone, PartialEq)]
struct Qso {
    route: Route,
    last: u64,
    /// Started with Reply: PTT transmits on `route` instead of the default.
    reply: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyView {
    /// Reply can transmit now (a call was heard on a path that is up).
    pub enabled: bool,
    /// Where Reply goes: the last played call's path.
    pub target: String,
    pub target_route: Option<Route>,
    /// A QSO hold is muting the other paths.
    pub holding: bool,
    pub hold_label: String,
    pub hold_route: Option<Route>,
    pub hold_remaining_s: u32,
    /// The hold came from Reply (PTT follows its path).
    pub reply_session: bool,
    /// What *Dial last heard* puts in the DMR dial ("TG 505", "ID 3112345");
    /// empty when there is nothing to dial (no DMR call yet, or a reflector).
    pub dial_last: String,
    /// The QSO hold setting, in seconds.
    pub hold_secs: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastheardRow {
    pub time: String,
    pub call: String,
    pub name: String,
    pub mode: String,
    pub destination: String,
    /// DMR time slot, 0 for other modes.
    pub slot: u8,
    /// False when the call was heard but not played (slot filtered or busy).
    pub played: bool,
    /// The path to answer this call on.
    pub route: Option<Route>,
    /// Its row in the call log.
    #[serde(skip)]
    pub log_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkPanel {
    pub visible: bool,
    pub families: Vec<String>,
    /// Display names for `families` (same order).
    pub family_labels: Vec<String>,
    /// A heading for each of `families` (same order); empty for none.
    /// DMR's *Other networks* are listed under one.
    pub family_groups: Vec<String>,
    pub family: String,
    /// The reflector/server picker and Link/Unlink apply to this family.
    pub show_reflector: bool,
    pub reflectors: Vec<String>,
    pub reflector: String,
    pub modules: Vec<String>,
    pub module: String,
    pub can_link: bool,
    /// The reflector box takes any text (an AllStarLink node number), with
    /// `reflectors` as suggestions only.
    pub free_text: bool,
    /// One line about the chosen reflector or node (AllStarLink's node database).
    pub reflector_info: String,
    /// M17 destination for outgoing calls (`@ALL`, `#PARROT`, a callsign);
    /// empty when the mode has none.
    pub to: String,
}

/// Which vocoder serves a mode now (Audio tab pills).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeVocoder {
    pub mode: Mode,
    /// `hardware`, `software`, `pending` (hardware chosen, profile not yet
    /// acknowledged) or `none`.
    pub source: &'static str,
    /// Hardware identity or plugin name; empty for `none`.
    pub provider: String,
    /// Why there is none, or extra detail (Fusion VW transmit).
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecSupport {
    pub profile: Profile,
    pub label: &'static str,
    /// `None` until the device acknowledges the profile.
    pub accepted: Option<bool>,
}

/// What the operating system reports for one of RedDV's sound devices
/// (the one in use: the chosen device, or the system default). Only
/// advice: RedDV warns, it does not block on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OsEndpoint {
    pub name: String,
    pub muted: bool,
    pub volume_zero: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub version: &'static str,
    pub simulated: bool,
    pub callsign: String,
    pub device_kind: DeviceKind,
    pub device_label: &'static str,
    pub device_endpoint: String,
    /// Set while RedDV runs on plugins because the chosen hardware vocoder is missing.
    pub hardware_problem: String,
    /// Saved Setup changes that wait for a reconnect.
    pub pending_reconnect: Vec<String>,
    pub serial_on: bool,
    pub device_detected: bool,
    pub firmware: String,
    pub firmware_detail: String,
    pub codecs: Vec<CodecSupport>,
    /// Per mode, the vocoder that serves it; empty while the device is off.
    pub vocoders: Vec<ModeVocoder>,
    pub general_status: String,
    pub general_fault: bool,
    pub tiles: Vec<Tile>,
    pub modes: Vec<Mode>,
    pub selected_mode: Option<Mode>,
    pub mode_select_enabled: bool,
    pub link: LinkPanel,
    pub activity: Activity,
    pub rx_level: u8,
    pub tx_level: u8,
    /// `BER 1.4%`, or empty when the call carries nothing to measure.
    pub ber: String,
    /// The same figure as a number.
    pub ber_percent: Option<f32>,
    /// Where it comes from: `hotspot` (reported by the sending DMR hotspot),
    /// `frames` (the voice frames' own codes), or empty.
    pub ber_source: &'static str,
    pub station: Station,
    pub frequency: String,
    pub master: String,
    /// The DMR tile's network and server pickers.
    pub dmr_picker: DmrPicker,
    pub dmr_network: DmrNetwork,
    pub dmr_network_label: &'static str,
    /// Why the selected mode cannot transmit with its settings (Fusion VW), or empty.
    pub tx_note: String,
    /// Before PTT: a private call or an unknown talkgroup, and for the
    /// PC operator what the OS reports for the speaker and microphone
    /// (#110), one per line. Empty when fine. Advice only.
    pub tx_warning: String,
    pub dial_text: String,
    pub dial_history: Vec<String>,
    pub dial_name: String,
    pub call_type: CallType,
    /// Effective DMR transmit slot.
    pub tx_slot: u8,
    /// Slot choice saved by the operator (0 = network default).
    pub tx_slot_choice: u8,
    /// Both slots usable (duplex sign-in).
    pub dual_slot: bool,
    pub rx_slots: RxSlots,
    /// Slot of the DMR call being received.
    pub rx_slot: Option<u8>,
    /// BrandMeister short link or unlink call in progress.
    pub unlinking: bool,
    /// Talkgroup last used on the link controls.
    pub bm_talkgroup: String,
    /// A BrandMeister API key is configured (unlink without transmitting).
    pub bm_api_key: bool,
    pub plugins: PluginsView,
    pub dial_enabled: bool,
    pub ptt: bool,
    pub ptt_enabled: bool,
    pub mic_level: u8,
    pub transmitting: bool,
    pub tx_timer: String,
    /// Seconds left before the PTT time limit while PTT is on.
    pub tx_remaining_s: Option<u32>,
    pub noise_cancellation: bool,
    /// `off`, `low`, `medium` or `high` (RedDV's RNNoise, not the chip's).
    pub noise_level: String,
    pub gains: Vec<GainRow>,
    pub reply: ReplyView,
    pub vox_enabled: bool,
    pub vox_threshold: u32,
    pub vox_hang_ms: u32,
    pub speaker_mute: bool,
    pub ambe_controls_enabled: bool,
    pub lastheard: Vec<LastheardRow>,
    pub menus_enabled: bool,
    pub aprs_enabled: bool,
    pub aprs_status: String,
    pub aprs_log: Vec<AprsEntry>,
    pub aprs_unread: u32,
    pub aprs_recipients: Vec<String>,
    pub rxtx_colors: bool,
    pub invert_rxtx_colors: bool,
    pub always_on_top: bool,
}

/// The DMR tile's pickers, there whichever mode is selected, so the network
/// (and, where the server is the connection, the server) can be chosen
/// before DMR is turned on.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmrPicker {
    /// Network keys; the *Other networks* as `OTHER:<id>`.
    pub networks: Vec<String>,
    pub labels: Vec<String>,
    /// A heading per network (empty for none): "Other networks".
    pub groups: Vec<String>,
    pub network: String,
    /// The network's server is the connection: pick it in the tile too.
    pub show_server: bool,
    pub servers: Vec<String>,
    pub server: String,
    /// DMR is on: changing either signs in again, so clients confirm first.
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GainRow {
    pub mode: Mode,
    pub label: &'static str,
    pub mic: i8,
    pub spk: i8,
    pub mute: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOutcome {
    pub saved: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// Saved settings that wait for a reconnect (labels). Empty: all applied.
    pub reconnect: Vec<String>,
}

/// What was running before a reconnect, put back once the device is found again.
#[derive(Debug, Clone, Default)]
struct Restore {
    modes: Vec<Mode>,
    selected: Option<Mode>,
    /// Reflector targets that were open, by mode.
    links: Vec<(Mode, String)>,
    /// A HomeBrew DMR network that uses Link was connected.
    dmr_linked: bool,
}

// ---------------------------------------------------------------- device

/// How long a hardware vocoder may stay silent before RedDV runs on plugins alone.
const HARDWARE_DETECT_MS: u64 = 5_000;

struct DeviceRuntime {
    port: Box<dyn DevicePort>,
    kind: DeviceKind,
    scheduled: VecDeque<(u64, Vec<u8>)>,
    ambe: ambe::Parser,
    radio_buf: Vec<u8>,
    identity: Option<String>,
    firmware: Option<String>,
    probes: u32,
    next_probe: u64,
    gave_up: bool,
    last_keepalive: u64,
    last_pong: u64,
    stale: bool,
    pending_profiles: VecDeque<Profile>,
    codecs: BTreeMap<u8, bool>,
    ambe3003: bool,
    /// Decoded 20 ms PCM blocks from the vocoder (RX audio).
    pcm_out: VecDeque<[i16; 160]>,
    /// Encoded AMBE frames returned by the vocoder (TX audio).
    ambe_out: VecDeque<Vec<u8>>,
    /// Codec profile and gains last sent to a hardware vocoder.
    profile: Option<Profile>,
    gains: Option<(i8, i8)>,
    /// DMR bursts received over RF by a radio modem: (modem status, burst).
    rf_dmr: VecDeque<(u8, [u8; 33])>,
    /// D-STAR frames received over RF: (frame kind 0x10/0x11/0x13, payload).
    rf_dstar: VecDeque<(u8, Vec<u8>)>,
}

fn profile_key(p: Profile) -> u8 {
    match p {
        Profile::DStar => 0,
        Profile::Dmr => 1,
        Profile::FusionNxdn => 2,
    }
}

fn radio_mode_byte(mode: Option<Mode>) -> u8 {
    match mode {
        None => 0x00,
        Some(Mode::DStar) => 0x01,
        Some(Mode::Dmr) => 0x02,
        Some(Mode::Fusion) => 0x03,
        Some(Mode::Nxdn) => 0x10,
        // Radio modems have no P25 mode; it is never enabled on one.
        Some(Mode::P25) | Some(Mode::M17) | Some(Mode::Analog) => 0x00,
    }
}

impl DeviceRuntime {
    fn new(port: Box<dyn DevicePort>, kind: DeviceKind) -> Self {
        DeviceRuntime {
            port,
            kind,
            scheduled: VecDeque::new(),
            ambe: ambe::Parser::default(),
            radio_buf: Vec::new(),
            identity: None,
            firmware: None,
            probes: 0,
            next_probe: 0,
            gave_up: false,
            last_keepalive: 0,
            last_pong: 0,
            stale: false,
            pending_profiles: VecDeque::new(),
            codecs: BTreeMap::new(),
            ambe3003: false,
            pcm_out: VecDeque::new(),
            ambe_out: VecDeque::new(),
            profile: None,
            gains: None,
            rf_dmr: VecDeque::new(),
            rf_dstar: VecDeque::new(),
        }
    }

    /// Send one encoded AMBE frame to the vocoder for decoding.
    fn decode_voice(&mut self, now: u64, frame: &[u8]) {
        // 9-byte frames carry 72 bits (D-STAR/DMR); 7-byte frames carry 49 (Fusion/NXDN).
        let bits = if frame.len() == 7 { 49 } else { (frame.len() * 8).min(255) as u8 };
        let mut payload = Vec::with_capacity(frame.len() + 3);
        if self.ambe3003 {
            payload.push(0x00); // channel 0
        }
        payload.extend_from_slice(&[0x01, bits]);
        payload.extend_from_slice(frame);
        self.write_after_scheduled(now, ambe::packet(ambe::TYPE_VOICE, &payload));
    }

    /// Write now, or after pending scheduled packets (a profile switch must
    /// reach the vocoder before the voice it applies to).
    fn write_after_scheduled(&mut self, now: u64, data: Vec<u8>) {
        if self.scheduled.is_empty() {
            self.port.write(now, &data);
        } else {
            self.scheduled.push_back((now, data));
        }
    }

    /// Put a hardware vocoder on `mode`'s codec profile and gains, if it is
    /// not already (listening on several modes switches it per call).
    fn ensure_mode(&mut self, now: u64, mode: Mode, user: &UserSettings) {
        let Some(p) = Profile::for_mode(mode).filter(|_| self.kind.is_ambe()) else { return };
        let g = user.gains[mode.index()];
        if self.profile != Some(p) {
            self.schedule(now, p.packet());
        }
        if self.gains != Some((g.mic, g.spk)) {
            self.schedule(now, ambe::gains(g.mic, g.spk));
            self.gains = Some((g.mic, g.spk));
        }
    }

    /// Send one 20 ms PCM block to the vocoder for encoding.
    pub fn encode_pcm(&mut self, now: u64, samples: &[i16; 160]) {
        let mut payload = Vec::with_capacity(323);
        if self.ambe3003 {
            payload.push(0x00);
        }
        payload.extend_from_slice(&[0x00, 0xA0]);
        for s in samples {
            payload.extend_from_slice(&s.to_be_bytes());
        }
        self.write_after_scheduled(now, ambe::packet(ambe::TYPE_PCM, &payload));
    }

    fn schedule(&mut self, at: u64, data: Vec<u8>) {
        if let Some(p) = profile_of(&data) {
            self.pending_profiles.push_back(p);
            self.profile = Some(p);
        }
        self.scheduled.push_back((at, data));
    }

    fn start(&mut self, now: u64, ambe_type: &str) {
        self.ambe3003 = ambe_type == "AMBE3003";
        if self.kind.is_ambe() {
            let mut t = now;
            if ambe_type == "AMBE3003" {
                self.schedule(t, ambe::disable_parity());
            }
            // Open item: AMBE3003 channel handling is unverified; RedDV drives channel 0 framing as a 3000.
            t += 10;
            self.schedule(t, ambe::packet_mode());
            t += 10;
            // RedDV reduces noise itself (RNNoise) before any vocoder, so the
            // chip's own suppressor stays off.
            self.schedule(t, ambe::noise_cancellation(false));
            // Probe every codec profile so capabilities come from the device's
            // acknowledgements, then leave it in D-STAR.
            for p in [Profile::Dmr, Profile::FusionNxdn, Profile::DStar] {
                t += 10;
                self.schedule(t, p.packet());
            }
            t += 10;
            self.schedule(t, ambe::product_id_request());
            t += 10;
            self.schedule(t, ambe::version_request());
            self.schedule(t, ambe::keepalive_request());
            self.last_keepalive = t;
            self.last_pong = t;
        } else {
            self.next_probe = now;
        }
    }

    fn detected(&self) -> bool {
        self.identity.is_some()
    }

    /// Drive scheduled writes, probes and keepalives; return decoded control replies.
    fn tick(&mut self, now: u64) -> Vec<DeviceReply> {
        if self.kind == DeviceKind::Plugins {
            // Nothing to probe: the software vocoder is "detected" at once.
            if self.identity.is_none() {
                self.identity = Some("Software vocoder".into());
                self.firmware = Some("plugins".into());
                return vec![DeviceReply::Detected];
            }
            return Vec::new();
        }
        while self.scheduled.front().is_some_and(|(t, _)| *t <= now) {
            let (_, d) = self.scheduled.pop_front().unwrap();
            self.port.write(now, &d);
        }
        if self.kind.is_ambe() {
            if now.saturating_sub(self.last_keepalive) >= AMBE_KEEPALIVE_MS {
                self.last_keepalive = now;
                self.port.write(now, &ambe::keepalive_request());
            }
        } else if !self.detected() && !self.gave_up && now >= self.next_probe {
            if self.probes >= RADIO_PROBES {
                self.gave_up = true;
            } else {
                self.probes += 1;
                self.port.write(now, &[0xE0, 0x03, 0x00]);
                self.scheduled.push_back((now + 20, vec![0xE0, 0x03, 0x01]));
                self.next_probe = now + RADIO_PROBE_MS;
            }
        }
        let bytes = self.port.read(now);
        let mut replies = Vec::new();
        if self.kind.is_ambe() {
            for f in self.ambe.push(&bytes) {
                let skip = usize::from(self.ambe3003);
                if f.kind == ambe::TYPE_PCM && f.payload.len() >= 2 + skip + 320 {
                    let mut block = [0i16; 160];
                    for (i, c) in f.payload[2 + skip..2 + skip + 320].chunks(2).enumerate() {
                        block[i] = i16::from_be_bytes([c[0], c[1]]);
                    }
                    self.pcm_out.push_back(block);
                    continue;
                }
                if f.kind == ambe::TYPE_VOICE && f.payload.len() > 2 + skip {
                    self.ambe_out.push_back(f.payload[2 + skip..].to_vec());
                    continue;
                }
                match f.control() {
                    Some(Control::ProductId(s)) => {
                        self.identity = Some(s);
                        replies.push(DeviceReply::Detected);
                    }
                    Some(Control::Version(s)) => self.firmware = Some(s),
                    Some(Control::ConfigStatus) => self.last_pong = now,
                    Some(Control::RateAck(status)) => {
                        if let Some(p) = self.pending_profiles.pop_front() {
                            self.codecs.insert(profile_key(p), status == 0);
                            if status != 0 {
                                replies.push(DeviceReply::ProfileRejected(p));
                            }
                        }
                    }
                    _ => {}
                }
            }
            let stale = now.saturating_sub(self.last_pong) > AMBE_STALE_MS;
            if stale != self.stale {
                self.stale = stale;
                replies.push(if stale { DeviceReply::Stale } else { DeviceReply::Fresh });
            }
        } else {
            self.radio_buf.extend_from_slice(&bytes);
            while let Some(i) = self.radio_buf.iter().position(|&b| b == 0xE0) {
                self.radio_buf.drain(..i);
                if self.radio_buf.len() < 3 || self.radio_buf.len() < self.radio_buf[1] as usize {
                    break;
                }
                let n = (self.radio_buf[1] as usize).max(3);
                let f: Vec<u8> = self.radio_buf.drain(..n).collect();
                if matches!(f[2], 0x10 | 0x11 | 0x13) && self.detected() {
                    self.rf_dstar.push_back((f[2], f[3..].to_vec()));
                    continue;
                }
                if f[2] == 0x1A && f.len() >= 37 {
                    let mut burst = [0u8; 33];
                    burst.copy_from_slice(&f[4..37]);
                    self.rf_dmr.push_back((f[3], burst));
                    continue;
                }
                if f[2] == 0x00 && f.len() > 4 && !self.detected() {
                    let text: String = String::from_utf8_lossy(&f[4..]).chars().take(16).collect();
                    self.identity = Some(text.trim().to_owned());
                    replies.push(DeviceReply::Detected);
                }
            }
            if !self.detected() && self.gave_up {
                self.gave_up = false;
                self.probes = u32::MAX; // report once
                replies.push(DeviceReply::NotDetected);
            }
        }
        replies
    }

    fn select_mode(&mut self, now: u64, mode: Option<Mode>, gains: &UserSettings) {
        if self.kind.is_ambe() {
            if let Some((m, p)) = mode.and_then(|m| Profile::for_mode(m).map(|p| (m, p))) {
                let g = gains.gains[m.index()];
                self.schedule(now, p.packet());
                self.schedule(now, ambe::gains(g.mic, g.spk));
                self.gains = Some((g.mic, g.spk));
            }
        } else {
            self.schedule(now, vec![0xE0, 0x04, 0x03, radio_mode_byte(mode)]);
        }
    }

    fn radio_setup(&mut self, now: u64, cfg: &Config) {
        let freq = cfg.frequency_hz() as u32;
        let rx = (cfg.frequency_hz() as i64 + cfg.dmr_qrg as i64) as u32;
        let mut f = vec![0xE0, 0x0C, 0x04, 0x00];
        f.extend_from_slice(&rx.to_le_bytes());
        f.extend_from_slice(&freq.to_le_bytes());
        self.schedule(now, f);
        let mut p = vec![0xE0, 0x0C, 0x04, 0x01, (cfg.power & 0x7F) as u8];
        p.resize(12, 0);
        self.schedule(now, p);
        self.schedule(now, vec![0xE0, 0x04, 0x03, 0x00]);
    }
}

fn profile_of(data: &[u8]) -> Option<Profile> {
    [Profile::DStar, Profile::Dmr, Profile::FusionNxdn].into_iter().find(|p| p.packet() == data)
}

enum DeviceReply {
    Detected,
    NotDetected,
    Stale,
    Fresh,
    ProfileRejected(Profile),
}

/// The DMR network client: BrandMeister's ASCII dialect or the binary HomeBrew one.
enum NetClient {
    Ascii(DmrClient),
    Homebrew(crate::homebrew::HomebrewClient),
}

impl NetClient {
    fn start(&mut self, now: u64) -> Vec<DmrEvent> {
        match self {
            NetClient::Ascii(c) => c.start(now),
            NetClient::Homebrew(c) => c.start(now),
        }
    }
    fn stop(&mut self) -> Vec<DmrEvent> {
        match self {
            NetClient::Ascii(c) => c.stop(),
            NetClient::Homebrew(c) => c.stop(),
        }
    }
    fn on_datagram(&mut self, now: u64, d: &[u8]) -> Vec<DmrEvent> {
        match self {
            NetClient::Ascii(c) => c.on_datagram(now, d),
            NetClient::Homebrew(c) => c.on_datagram(now, d),
        }
    }
    fn tick(&mut self, now: u64) -> Vec<DmrEvent> {
        match self {
            NetClient::Ascii(c) => c.tick(now),
            NetClient::Homebrew(c) => c.tick(now),
        }
    }
    fn burst_kind(&self, f: &Dmrd) -> Option<BurstKind> {
        match self {
            NetClient::Ascii(_) => f.kind(),
            NetClient::Homebrew(..) => crate::homebrew::burst_kind(f.flags),
        }
    }
    /// Time slot of a received burst.
    fn slot(&self, f: &Dmrd) -> u8 {
        match self {
            NetClient::Ascii(_) => crate::dmr::slot_of(f.flags),
            NetClient::Homebrew(..) => crate::homebrew::slot(f.flags),
        }
    }
    fn packet(&self, d: &Dmrd, kind: BurstKind, private: bool, slot: u8) -> Vec<u8> {
        match self {
            NetClient::Ascii(_) => Dmrd { flags: kind.tx_flags_on(slot), ..d.clone() }.to_bytes(),
            NetClient::Homebrew(..) => crate::homebrew::dmrd_packet(&Dmrd {
                flags: crate::homebrew::tx_flags_on(kind, private, slot),
                stream: crate::homebrew::stream_id(d.stream),
                ..d.clone()
            }),
        }
    }
}

struct DmrRuntime {
    client: NetClient,
    port: Box<dyn DatagramPort>,
    status: DmrStatus,
    /// Host or network name shown in the Master readout.
    label: String,
}

/// Where and how to sign in for the configured DMR network.
struct DmrTarget {
    host: String,
    port: u16,
    password: String,
    family: Option<crate::homebrew::Family>,
    label: String,
}

struct CallInfo {
    stream: u32,
    slot: u8,
    /// Station display for this call, restored if a pause cleared it.
    station: Station,
    /// Time of the last burst; a call with a lost terminator ends after [`CALL_HOLD_MS`].
    last: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    /// The hardware vocoder (ThumbDV, BAO3000, AMBEserver).
    Device,
    /// Index into the plugin list.
    Plugin(usize),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub vendor: String,
    pub license: String,
    pub source: String,
    pub path: String,
    pub state: crate::plugin::PluginState,
    pub detail: String,
    pub latency_ms: f32,
    pub codecs: Vec<String>,
    pub log: Vec<String>,
    pub enabled: bool,
    pub dropped: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCell {
    pub id: String,
    pub label: String,
    /// Running and offering the codec.
    pub available: bool,
    /// Not switched off by the operator.
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecRow {
    pub id: String,
    pub label: String,
    pub modes: String,
    /// A codec RedDV can use (false: advertised by a plugin but unknown).
    pub known: bool,
    /// `auto`, `device` or a plugin id.
    pub choice: String,
    /// Provider in use now.
    pub active: Option<String>,
    pub providers: Vec<ProviderCell>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginsView {
    /// Show the Plugins tab.
    pub visible: bool,
    /// No plugin offers IMBE, so P25 cannot be used.
    pub imbe_missing: bool,
    /// The user's plugins folder.
    pub dir: String,
    /// The system-wide plugins folder (empty if none).
    pub system_dir: String,
    pub problems: Vec<String>,
    pub plugins: Vec<PluginView>,
    pub codecs: Vec<CodecRow>,
    /// Manifests added from outside the plugins folder.
    pub manifests: Vec<String>,
}

/// A received call that sends nothing for this long has ended.
const CALL_HOLD_MS: u64 = 1_000;
/// A call with no frames for this long has ended (its call log row gets its duration).
const LOG_QUIET_MS: u64 = 1_500;
/// Call log keys of calls that last (see `Session::log_seen`).
const TX_LOG_KEY: &str = "tx";
const RF_DSTAR_LOG_KEY: &str = "rf:dstar";

fn ref_log_key(mode: Mode) -> String {
    format!("ref:{}", mode.key())
}

/// A call log row whose call is still going.
#[derive(Debug, Clone)]
struct OpenCall {
    key: String,
    id: i64,
    start: u64,
    last: u64,
}

/// BrandMeister: a group call to this talkgroup drops the dynamic talkgroups on its slot.
pub const BM_UNLINK_TG: u32 = 4000;

/// A short scripted call (the TG 4000 unlink): packets sent at 60 ms intervals.
struct ScriptedTx {
    packets: VecDeque<Vec<u8>>,
    next: u64,
}

struct RfCall {
    stream: u32,
    seq: u8,
    src: u32,
    dst: u32,
    private: bool,
}

/// AMBE+2 silence frame used to complete a final voice burst.
const DMR_SILENCE: [u8; 9] = [0xB9, 0xE8, 0x81, 0x52, 0x61, 0x73, 0x00, 0x2A, 0x6B];

/// An outgoing DMR call in progress.
struct TxCall {
    enc: crate::dmr_coding::VoiceTx,
    pending: Vec<[u8; 9]>,
    seq: u8,
    stream: u32,
    src: u32,
    dst: u32,
    slot: u8,
}

// ---------------------------------------------------------------- session

/// A local link prompt, played one 20 ms block per tick from `next_at`:
/// PCM on the speaker, or D-STAR AMBE to a modem's radio.
#[derive(Debug, Clone)]
struct Announcement {
    /// The prompt as PCM, for the speaker.
    audio: Vec<crate::announce::Block>,
    /// The prompt as D-STAR AMBE, for a D-STAR modem.
    frames: Vec<crate::announce::Frame>,
    /// Through the modem (decided when it starts).
    modem: Option<bool>,
    pos: usize,
    next_at: u64,
    /// Name shown on a modem radio's display while it plays.
    from: String,
    /// The mode whose link it announces.
    mode: Mode,
}

/// Modes whose links are announced: all but DMR, whose
/// networks do not link like a reflector.
fn announces(mode: Mode) -> bool {
    !matches!(mode, Mode::Dmr)
}

pub struct Session {
    store: DataStore,
    clock: Box<dyn WallClock>,
    /// The last talkgroup keyed on a key-up network, with the network and
    /// *Other network* id (the Talkgroups panel's "Last keyed" line).
    last_keyed: Option<(DmrNetwork, String, crate::talkgroups::LastKeyed)>,
    cfg: Config,
    user: UserSettings,
    backend: Box<dyn Backend>,
    directory: Directory,
    now: u64,

    general_status: String,
    general_fault: bool,
    device: Option<DeviceRuntime>,
    serial_on: bool,
    /// When the device came on (for the hardware detection timeout).
    device_started: u64,
    /// Why RedDV runs on plugins alone although a hardware vocoder is chosen.
    hardware_problem: Option<String>,
    /// The settings the current connection was made with, once Setup was
    /// saved while connected.
    connected_cfg: Option<Config>,
    /// Labels of saved settings that wait for a reconnect.
    pending_reconnect: Vec<String>,
    /// Put back after a reconnect.
    restore: Option<Restore>,
    /// Last reflector target opened per mode (for relinking after a reconnect).
    ref_targets: BTreeMap<Mode, String>,
    /// Prerecorded D-STAR prompts (`voice/en_gb.ambe`), if installed.
    voice_bank: Option<crate::announce::VoiceBank>,
    pcm_bank: Option<crate::announce::PcmBank>,
    /// A D-STAR link announcement waiting or playing.
    announce: Option<Announcement>,
    tiles: Vec<Tile>,
    modes: Vec<Mode>,
    selected_mode: Option<Mode>,
    dmr: Option<DmrRuntime>,
    reflectors: BTreeMap<Mode, Box<dyn ReflectorPort>>,

    last_rx: Option<u64>,
    last_tx: Option<u64>,
    activity: Activity,
    station: Station,
    /// The BER of the call on the speaker (see [`crate::ber`]).
    ber: crate::ber::BerMeter,
    call: Option<CallInfo>,
    lastheard: VecDeque<LastheardRow>,
    /// Every call heard and sent (`calllog.db`).
    calllog: crate::calllog::CallLog,
    /// Calls still going: their call log rows get a duration when they go quiet.
    log_open: Vec<OpenCall>,
    /// When the call log was last trimmed to its limit.
    log_trimmed: Option<u64>,

    ptt: bool,
    ptt_since: u64,
    tx: Option<TxCall>,
    scripted_tx: Option<ScriptedTx>,
    plugins: crate::plugin::PluginManager,
    /// Audio decoded by plugins, waiting for the speaker.
    plugin_pcm: VecDeque<[i16; 160]>,
    /// Analogue: microphone blocks waiting for the link (no vocoder).
    analog_tx: VecDeque<[i16; 160]>,
    /// Frames encoded by plugins, waiting for the transmitter.
    plugin_frames: VecDeque<Vec<u8>>,
    /// Last decode / encode time per (codec, plugin) to send RESET at call starts.
    plugin_last_use: BTreeMap<(String, String, bool), u64>,
    /// Streams of calls heard but not played (other slot busy, or filtered out).
    skipped_streams: VecDeque<u32>,
    /// Outgoing call on a D-STAR / Fusion / NXDN reflector.
    ref_tx: Option<Mode>,
    /// RF call from a radio modem being relayed to the DMR network.
    rf_call: Option<RfCall>,
    /// An RF D-STAR stream from the modem is being relayed.
    rf_dstar_active: bool,
    /// M17 destination for outgoing calls.
    m17_to: String,
    /// A call to M17 `#PARROT` ended: its echo is due by this time.
    parrot_wait: Option<u64>,
    /// The current fault holds against background status messages until then.
    fault_until: u64,
    /// A remote controls the station: the PC's Speaker mute and the PC's
    /// sound devices do not apply to its transmissions.
    remote_controlled: bool,
    /// What the OS reports for the speaker and microphone in use.
    os_speaker: Option<OsEndpoint>,
    os_mic: Option<OsEndpoint>,
    /// Last RF D-STAR / DMR frame time, for relay timeouts.
    rf_dstar_last: u64,
    rf_last: u64,
    tx_streams: u32,
    vox_until: Option<u64>,
    mic_level: u8,
    aprs: AprsRuntime,
    /// Unknown caller IDs waiting for a RadioID lookup.
    lookup_queue: Vec<u32>,
    lookup_seen: std::collections::HashSet<u32>,
    /// The path whose call holds the speaker, and when it was last heard.
    speaker: Option<(Route, u64)>,
    /// QSO hold: other paths are muted until it expires.
    qso: Option<Qso>,
    /// Path of the last call that played (where Reply answers).
    last_inbound: Option<Route>,
    /// Mode of the audio being decoded (plugin speaker gain).
    pcm_mode: Option<Mode>,
    /// Reflector calls heard but not played, by mode: shown if the speaker
    /// frees up while they are still going.
    ref_waiting: BTreeMap<Mode, Station>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AprsEntry {
    pub time: String,
    pub from: String,
    pub to: String,
    pub text: String,
    pub outgoing: bool,
    /// For numbered outgoing messages: acknowledged by the recipient.
    pub acked: Option<bool>,
    pub msgid: Option<String>,
}

#[derive(Default)]
struct AprsRuntime {
    conn: Option<crate::aprs::AprsConnection>,
    connecting: Option<std::sync::mpsc::Receiver<std::io::Result<crate::aprs::AprsConnection>>>,
    retry_at: u64,
    status: String,
    log: VecDeque<AprsEntry>,
    unread: u32,
}

/// Build the backend a configuration asks for.
pub fn backend_for(cfg: &Config, data_dir: &Path, settings: &Path) -> Box<dyn Backend> {
    match cfg.backend {
        BackendKind::Simulated => Box::new(SimBackend { reply_ms: cfg.sim_reply_ms as u64, ..SimBackend::default() }),
        BackendKind::Hardware => Box::new(HardwareBackend::new(data_dir, settings)),
    }
}

impl Session {
    /// Load settings from `store` and start disconnected.
    pub fn new(store: DataStore, clock: Box<dyn WallClock>) -> Self {
        let cfg = store.load_config();
        let backend = backend_for(&cfg, &store.dir, &store.settings_path());
        Self::with_backend(store, clock, backend)
    }

    pub fn with_backend(store: DataStore, clock: Box<dyn WallClock>, backend: Box<dyn Backend>) -> Self {
        let store_dir = store.dir.clone();
        let (calllog, calllog_error) = match crate::calllog::CallLog::open(&store.dir) {
            Ok(l) => (l, None),
            // Keep running; this session's calls are not kept.
            Err(e) => (crate::calllog::CallLog::memory(), Some(e)),
        };
        let cfg = store.load_config();
        let user = store.load_user();
        let directory = backend.directory();
        let tiles = Mode::ALL
            .into_iter()
            .map(|m| Tile {
                mode: m,
                label: m.label(),
                on: false,
                available: false,
                state: LinkState::Off,
                status: plugin_missing_text(m).unwrap_or(off_text(m)).into(),
                last_call: String::new(),
                plugin_missing: plugin_only(m),
            })
            .collect();
        let mut s = Session {
            store,
            clock,
            last_keyed: None,
            cfg,
            user,
            backend,
            directory,
            now: 0,
            general_status: "Device off".into(),
            general_fault: false,
            device: None,
            serial_on: false,
            device_started: 0,
            hardware_problem: None,
            connected_cfg: None,
            pending_reconnect: Vec::new(),
            restore: None,
            ref_targets: BTreeMap::new(),
            voice_bank: None,
            pcm_bank: None,
            announce: None,
            tiles,
            modes: Vec::new(),
            selected_mode: None,
            dmr: None,
            reflectors: BTreeMap::new(),
            last_rx: None,
            last_tx: None,
            activity: Activity::Listening,
            station: Station::default(),
            ber: crate::ber::BerMeter::default(),
            call: None,
            lastheard: VecDeque::new(),
            calllog,
            log_open: Vec::new(),
            log_trimmed: None,
            ptt: false,
            ptt_since: 0,
            tx: None,
            scripted_tx: None,
            plugins: crate::plugin::PluginManager::new(store_dir.join("plugins"), crate::plugin::process_spawner()),
            plugin_pcm: VecDeque::new(),
            analog_tx: VecDeque::new(),
            plugin_frames: VecDeque::new(),
            plugin_last_use: BTreeMap::new(),
            skipped_streams: VecDeque::new(),
            ref_tx: None,
            rf_call: None,
            rf_dstar_active: false,
            m17_to: crate::m17::BROADCAST.into(),
            parrot_wait: None,
            fault_until: 0,
            remote_controlled: false,
            os_speaker: None,
            os_mic: None,
            rf_dstar_last: 0,
            rf_last: 0,
            tx_streams: 0,
            vox_until: None,
            mic_level: 0,
            aprs: AprsRuntime::default(),
            lookup_queue: Vec::new(),
            lookup_seen: Default::default(),
            speaker: None,
            qso: None,
            last_inbound: None,
            pcm_mode: None,
            ref_waiting: BTreeMap::new(),
        };
        s.rescan_plugins(0);
        if let Some(e) = calllog_error {
            s.fault(format!("The call log is not available ({e}); calls are not kept this session."));
        }
        s
    }

    /// Test hook: slots of TG 4000 unlink calls the simulated master received.
    #[doc(hidden)]
    pub fn sim_master_unlinked(&self) -> Option<Vec<u8>> {
        let port = self.dmr.as_ref()?.port.as_any()?;
        Some(port.downcast_ref::<crate::sim::SimMasterPort>()?.master.unlinked.clone())
    }

    /// Test hook: the codec profile the simulated AMBE chip was on for each frame it decoded.
    #[doc(hidden)]
    pub fn sim_vocoder_decodes(&self) -> Option<Vec<Option<Profile>>> {
        let port = self.device.as_ref()?.port.as_any()?;
        Some(port.downcast_ref::<crate::sim::SimAmbe>()?.decoded_under.clone())
    }

    /// Test hook: call headers the simulated binary master received.
    #[doc(hidden)]
    pub fn sim_master_calls(&self) -> Option<Vec<(u32, u8, bool)>> {
        let port = self.dmr.as_ref()?.port.as_any()?;
        Some(port.downcast_ref::<crate::sim::SimMasterPort>()?.master.calls.clone())
    }

    // ------------------------------------------------------------ plugins

    /// Read the plugin manifests again and start new plugins.
    fn rescan_plugins(&mut self, now: u64) {
        self.plugins.extra = self.user.plugin_manifests.iter().map(std::path::PathBuf::from).collect();
        let disabled = self.user.disabled_plugins.clone();
        self.plugins.rescan(now, &disabled);
    }

    /// Also look for plugins in `dir` (the system-wide folder beside the
    /// executable, shared by every user of the PC), then rescan.
    /// Load the prompt banks (`en_gb.pcm` for the speaker, `en_gb.ambe` for a
    /// D-STAR modem), each from the first of these folders that has it (per
    /// user first, then beside reddv.exe).
    pub fn set_voice_dirs(&mut self, dirs: &[std::path::PathBuf]) {
        self.voice_bank = crate::announce::VoiceBank::load(dirs);
        self.pcm_bank = crate::announce::PcmBank::load(dirs);
    }

    /// Whether the speaker prompt bank is loaded.
    pub fn has_voice_bank(&self) -> bool {
        self.pcm_bank.is_some()
    }

    #[doc(hidden)]
    pub fn set_voice_bank(&mut self, bank: Option<crate::announce::VoiceBank>) {
        self.voice_bank = bank;
    }

    #[doc(hidden)]
    pub fn set_pcm_bank(&mut self, bank: Option<crate::announce::PcmBank>) {
        self.pcm_bank = bank;
    }

    /// Queue a prompt for `mode`'s link to start at `at`, replacing any pending one.
    fn queue_announcement(&mut self, mode: Mode, key: &str, from: &str, at: u64) {
        self.cancel_announcement(None, at);
        let on = match mode {
            Mode::DStar => self.cfg.dstar_announce,
            Mode::Fusion => self.cfg.fusion_announce,
            Mode::Nxdn => self.cfg.nxdn_announce,
            Mode::P25 => self.cfg.p25_announce,
            Mode::M17 => self.cfg.m17_announce,
            Mode::Analog => self.cfg.analog_announce,
            Mode::Dmr => false,
        };
        if !on {
            return;
        }
        let audio = self.pcm_bank.as_ref().map(|b| b.phrase(key)).unwrap_or_default();
        let frames = if mode == Mode::DStar { self.voice_bank.as_ref().map(|b| b.phrase(key)).unwrap_or_default() } else { Vec::new() };
        if !audio.is_empty() || !frames.is_empty() {
            self.announce = Some(Announcement { audio, frames, modem: None, pos: 0, next_at: at, from: from.to_owned(), mode });
        }
    }

    /// Drop the pending or playing prompt (only `mode`'s, when given).
    fn cancel_announcement(&mut self, mode: Option<Mode>, _now: u64) {
        if mode.is_none() || self.announce.as_ref().is_some_and(|a| Some(a.mode) == mode) {
            self.announce = None;
        }
    }

    /// Play the pending prompt: to the radio through a D-STAR modem, else as
    /// PCM on the speaker (no vocoder needed). Nothing is sent to a reflector.
    fn service_announcement(&mut self, now: u64) {
        let Some(a) = self.announce.as_ref() else { return };
        if now < a.next_at {
            return;
        }
        // Traffic, our own transmission or another mode takes over.
        if self.selected_mode != Some(a.mode) || self.ptt || self.ref_tx.is_some() || self.last_rx.is_some_and(|t| now.saturating_sub(t) < 300) {
            self.cancel_announcement(None, now);
            return;
        }
        // A D-STAR modem plays it on the radio; everything else on the speaker.
        let Some(mut a) = self.announce.take() else { return };
        let modem = *a.modem.get_or_insert_with(|| {
            a.mode == Mode::DStar && !a.frames.is_empty() && self.device.as_ref().is_some_and(|d| !d.kind.is_ambe() && d.detected())
        });
        let len = if modem { a.frames.len() } else { a.audio.len() };
        if len == 0 {
            return;
        }
        if modem && a.pos == 0 {
            let header = crate::dstar::DStarHeader {
                flags: [0; 3],
                rpt2: a.from.clone(),
                rpt1: a.from.clone(),
                your: format!("{:<8}", self.cfg.my_call.trim()),
                my: a.from.split_whitespace().next().unwrap_or("").to_owned(),
                my_suffix: String::new(),
            };
            self.modem_dstar(now, 0x10, &header.to_bytes());
        }
        while a.pos < len && a.next_at <= now {
            if modem {
                let f = a.frames[a.pos];
                // Slow data: the sync pattern every 21 frames, filler otherwise.
                let slow: [u8; 3] = if a.pos % 21 == 0 { [0x55, 0x2D, 0x16] } else { [0x16, 0x29, 0xF5] };
                self.modem_dstar(now, 0x11, &[&f[..], &slow[..]].concat());
            } else {
                // The mode's speaker gain applies, and its Mute (via `pcm_mode`).
                self.pcm_mode = Some(a.mode);
                let db = self.user.gains[a.mode.index()].spk;
                self.plugin_pcm.push_back(apply_gain_db(&a.audio[a.pos], db));
            }
            a.pos += 1;
            a.next_at += crate::announce::FRAME_MS;
        }
        if a.pos < len {
            self.announce = Some(a);
        } else if modem {
            self.modem_dstar(now, 0x13, &[]);
        }
    }

    /// Write one D-STAR frame (`E0 len kind …`) to a modem.
    fn modem_dstar(&mut self, now: u64, kind: u8, body: &[u8]) {
        if let Some(d) = self.device.as_mut().filter(|d| !d.kind.is_ambe() && d.detected()) {
            let mut f = vec![0xE0, (body.len() + 3) as u8, kind];
            f.extend_from_slice(body);
            d.port.write(now, &f);
        }
    }

    pub fn set_system_plugins_dir(&mut self, dir: Option<std::path::PathBuf>, now: u64) {
        self.plugins.system_dir = dir;
        self.rescan_plugins(now);
    }

    /// Test hook: replace how plugin processes are started, then rescan.
    #[doc(hidden)]
    pub fn set_plugin_spawner(&mut self, spawner: crate::plugin::Spawner, now: u64) {
        self.plugins.stop_all(now);
        self.plugins.plugins.clear();
        self.plugins.set_spawner(spawner);
        self.rescan_plugins(now);
    }

    fn plugin_codec_count(&self) -> usize {
        crate::plugin::CODECS.iter().filter(|c| self.plugins.plugins.iter().any(|p| p.offers(c.id, crate::plugin::Direction::Decode))).count()
    }

    fn provider_off(&self, provider: &str, codec: &str) -> bool {
        self.user.codec_off.iter().any(|x| x == &format!("{provider}:{codec}"))
    }

    /// Whether the hardware vocoder accepted the codec's profile.
    fn device_offers(&self, codec: &str) -> bool {
        let Some(d) = self.device.as_ref().filter(|d| d.kind.is_hardware_vocoder() && d.detected()) else { return false };
        let key = match codec {
            "ambe-dstar" => profile_key(Profile::DStar),
            "ambe2-dmr" => profile_key(Profile::Dmr),
            "ambe2-2450" => profile_key(Profile::FusionNxdn),
            _ => return false,
        };
        // Unknown (no acknowledgement yet) counts as offered, as before plugins.
        d.codecs.get(&key) != Some(&false)
    }

    /// Providers able to vocode `codec` now, in Auto order: hardware first,
    /// then plugins in list order. Providers switched off are left out.
    fn providers(&self, codec: &str, dir: crate::plugin::Direction) -> Vec<Provider> {
        let mut out = Vec::new();
        if self.device_offers(codec) && !self.provider_off("device", codec) {
            out.push(Provider::Device);
        }
        for (i, p) in self.plugins.plugins.iter().enumerate() {
            if p.offers(codec, dir) && !self.provider_off(p.id(), codec) {
                out.push(Provider::Plugin(i));
            }
        }
        out
    }

    /// The provider used for a codec: the operator's choice when it is
    /// available, otherwise the first in Auto order.
    fn provider_for(&self, codec: &str, dir: crate::plugin::Direction) -> Option<Provider> {
        let list = self.providers(codec, dir);
        let choice = self.user.codec_provider.get(codec).map(String::as_str).unwrap_or("auto");
        let chosen = list.iter().copied().find(|p| match p {
            Provider::Device => choice == "device",
            Provider::Plugin(i) => self.plugins.plugins[*i].id() == choice,
        });
        chosen.or_else(|| list.first().copied())
    }

    /// Set and save the noise-reduction level (applies at once, also while connected).
    fn set_noise_level(&mut self, level: crate::denoise::NoiseLevel) {
        let level = level.as_str();
        if level != self.cfg.noise_reduction {
            self.cfg.noise_reduction = level.to_owned();
            if let Some(c) = self.connected_cfg.as_mut() {
                c.noise_reduction = level.to_owned();
            }
            let mut saved = self.store.load_config();
            saved.noise_reduction = level.to_owned();
            if let Err(e) = self.store.save_config(&saved) {
                self.status(format!("Could not save noise reduction: {e}"));
                return;
            }
        }
        self.status(format!("Noise reduction: {}", crate::denoise::NoiseLevel::parse(level).label()));
    }

    fn provider_name(&self, p: Provider) -> String {
        match p {
            Provider::Device => self.device.as_ref().and_then(|d| d.identity.clone()).unwrap_or_else(|| "Hardware vocoder".into()),
            Provider::Plugin(i) => self.plugins.plugins[i].name().to_owned(),
        }
    }

    fn mode_vocoders(&self) -> Vec<ModeVocoder> {
        use crate::plugin::{codec_for_mode, Direction};
        if !self.serial_on {
            return vec![];
        }
        let dev = self.device.as_ref().filter(|d| d.kind.is_hardware_vocoder() && d.detected());
        Mode::ALL
            .into_iter()
            .map(|mode| {
                if mode.is_analog() {
                    return ModeVocoder { mode, source: "audio", provider: "No vocoder needed".into(), note: String::new() };
                }
                let codec = codec_for_mode(mode);
                let (source, provider, mut note) = match self.provider_for(codec, Direction::Decode) {
                    Some(Provider::Device) => {
                        let acked = Profile::for_mode(mode).and_then(|p| dev.and_then(|d| d.codecs.get(&profile_key(p)).copied()));
                        (if acked.is_some() { "hardware" } else { "pending" }, self.provider_name(Provider::Device), String::new())
                    }
                    Some(p) => ("software", self.provider_name(p), String::new()),
                    None => {
                        let rejected = Profile::for_mode(mode).is_some_and(|p| dev.is_some_and(|d| d.codecs.get(&profile_key(p)) == Some(&false)));
                        let why = if rejected {
                            "The hardware vocoder rejected this codec profile, and no plugin offers it.".to_owned()
                        } else {
                            match mode {
                                Mode::P25 => "Needs the IMBE plugin.".to_owned(),
                                Mode::M17 => "Needs the Codec2 plugin.".to_owned(),
                                _ => "No vocoder offers this codec.".to_owned(),
                            }
                        };
                        ("none", String::new(), why)
                    }
                };
                if mode == Mode::Fusion && self.cfg.fusion_voice == "VW" {
                    note = match self.provider_for("imbe-p25", Direction::Encode) {
                        Some(p) => format!("Transmit VW: {}", self.provider_name(p)),
                        None => "Transmit VW needs the IMBE plugin.".into(),
                    };
                }
                ModeVocoder { mode, source, provider, note }
            })
            .collect()
    }

    fn provider_id(&self, p: Provider) -> String {
        match p {
            Provider::Device => "device".into(),
            Provider::Plugin(i) => self.plugins.plugins[i].id().to_owned(),
        }
    }

    /// Send a received frame to whichever provider vocodes the mode's codec.
    fn vocode_decode(&mut self, mode: Mode, frame: &[u8], now: u64) {
        self.pcm_mode = Some(mode);
        self.vocode_decode_codec(crate::plugin::codec_for_mode(mode), frame, now);
    }

    fn vocode_decode_codec(&mut self, codec: &'static str, frame: &[u8], now: u64) {
        self.vocode_decode_frame(codec, frame, false, now);
    }

    /// Caller details for a callsign: the caller list, else only the country
    /// its prefix is allocated to.
    fn caller_by_call(&self, call: &str) -> Option<Subscriber> {
        let base = base_callsign(call);
        self.directory.subscriber_by_call(&base).or_else(|| {
            crate::prefix::country(&base).map(|c| Subscriber { id: 0, call: base.clone(), name: String::new(), city: String::new(), country: c.to_owned() })
        })
    }

    /// Show the codec and its source for the call on the station panel.
    fn note_codec(&mut self, codec: &str, provider: Option<Provider>) {
        if self.station.call.is_empty() {
            return;
        }
        let family = crate::plugin::codec_family(codec);
        let text = match provider {
            _ if family.is_empty() => String::new(),
            Some(Provider::Device) => format!("{family} - Hardware"),
            Some(Provider::Plugin(_)) => format!("{family} - Plugin"),
            None => format!("{family} - no vocoder"),
        };
        if self.station.codec != text {
            self.station.codec = text;
        }
    }

    /// `erased`: the frame was lost; a plugin conceals it (repeats and fades).
    fn vocode_decode_frame(&mut self, codec: &'static str, frame: &[u8], erased: bool, now: u64) {
        use crate::plugin::Direction;
        let provider = self.provider_for(codec, Direction::Decode);
        self.note_codec(codec, provider);
        match provider {
            Some(Provider::Device) => {
                let user = &self.user;
                let mode = self.pcm_mode;
                if let Some(d) = self.device.as_mut() {
                    if let Some(m) = mode.filter(|m| crate::plugin::codec_for_mode(*m) == codec) {
                        d.ensure_mode(now, m, user);
                    }
                    d.decode_voice(now, frame);
                }
            }
            Some(Provider::Plugin(i)) => {
                self.plugin_call_start(i, codec, Direction::Decode, now);
                self.plugins.plugins[i].decode(now, codec, frame, erased);
            }
            None => {}
        }
    }

    /// The codec a mode transmits with: Fusion VW sends IMBE (the P25 codec).
    fn tx_codec(&self, mode: Mode) -> &'static str {
        if mode == Mode::Fusion && self.cfg.fusion_voice == "VW" {
            crate::plugin::codec_for_mode(Mode::P25)
        } else {
            crate::plugin::codec_for_mode(mode)
        }
    }

    /// Why Fusion cannot transmit with the chosen voice mode, if it cannot.
    fn fusion_tx_problem(&self) -> Option<String> {
        if self.cfg.fusion_voice != "VW" {
            return None;
        }
        if matches!(self.user.fusion_family, FusionFamily::XLX | FusionFamily::URF) {
            return Some("VW is not passed by XLX and URF reflectors (they accept DN only). Choose DN in Setup › Fusion to transmit here.".into());
        }
        if self.provider_for(self.tx_codec(Mode::Fusion), crate::plugin::Direction::Encode).is_none() {
            return Some("VW needs the IMBE vocoder plugin (Setup › Plugins), or choose DN in Setup › Fusion.".into());
        }
        None
    }

    /// Send a microphone block to whichever provider encodes the mode's codec.
    fn vocode_encode(&mut self, mode: Mode, block: &[i16; 160], now: u64) {
        use crate::plugin::Direction;
        if mode.is_analog() {
            // No vocoder: the link takes the audio as it is, after the mode's mic gain.
            self.analog_tx.push_back(apply_gain_db(block, self.user.gains[mode.index()].mic));
            while self.analog_tx.len() > 50 {
                self.analog_tx.pop_front();
            }
            return;
        }
        let codec = self.tx_codec(mode);
        let provider = self.provider_for(codec, Direction::Encode);
        self.note_codec(codec, provider);
        match provider {
            Some(Provider::Device) => {
                let user = &self.user;
                if let Some(d) = self.device.as_mut() {
                    d.ensure_mode(now, mode, user);
                    d.encode_pcm(now, block);
                }
            }
            Some(Provider::Plugin(i)) => {
                // A plugin has no gain control: apply the mode's mic gain here.
                let block = apply_gain_db(block, self.user.gains[mode.index()].mic);
                self.plugin_call_start(i, codec, Direction::Encode, now);
                self.plugins.plugins[i].encode(now, codec, &block);
            }
            None => {}
        }
    }

    /// A gap of more than 300 ms starts a new call: reset the plugin channel first.
    fn plugin_call_start(&mut self, i: usize, codec: &str, dir: crate::plugin::Direction, now: u64) {
        let key = (self.plugins.plugins[i].id().to_owned(), codec.to_owned(), dir == crate::plugin::Direction::Encode);
        let last = self.plugin_last_use.insert(key, now);
        if last.is_some_and(|t| now.saturating_sub(t) > 300) {
            self.plugins.plugins[i].reset(now, codec, dir);
        }
    }

    /// Encoded frames from the hardware vocoder and plugins.
    fn drain_encoded(&mut self) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = self.device.as_mut().map(|d| d.ambe_out.drain(..).collect()).unwrap_or_default();
        out.extend(self.plugin_frames.drain(..));
        out
    }

    fn service_plugins(&mut self, now: u64) {
        self.plugins.tick(now);
        for o in self.plugins.take_outputs() {
            match o {
                crate::plugin::PluginOutput::Pcm { pcm, .. } => {
                    // The speaker gain of the mode being decoded.
                    let db = self.pcm_mode.or(self.selected_mode).map_or(0, |m| self.user.gains[m.index()].spk);
                    self.plugin_pcm.push_back(apply_gain_db(&pcm, db));
                }
                crate::plugin::PluginOutput::Frame { frame, .. } => {
                    // Only while transmitting; a late frame after PTT release is dropped.
                    if self.tx.is_some() || self.ref_tx.is_some() || self.tx_active(now) {
                        self.plugin_frames.push_back(frame);
                    }
                }
            }
        }
        // Bound the queues if nobody drains them.
        while self.plugin_pcm.len() > 200 {
            self.plugin_pcm.pop_front();
        }
        self.refresh_p25(now);
    }

    /// P25 needs a plugin offering IMBE, installed separately. Without one the
    /// tile stays on screen with a note to install it; if the plugin goes
    /// while P25 is on, P25 turns off.
    fn refresh_p25(&mut self, now: u64) {
        for m in [Mode::P25, Mode::M17] {
            self.refresh_plugin_mode(m, now);
        }
    }

    /// P25 and M17 exist only while a plugin vocodes their codec.
    fn refresh_plugin_mode(&mut self, mode: Mode, now: u64) {
        let avail = self.plugin_mode_available(mode);
        if !avail && self.tiles[mode.index()].on {
            self.disable_protocol(mode, now);
            let plugin = if mode == Mode::P25 { "IMBE" } else { "Codec2" };
            self.fault(format!("{} turned off: the {plugin} plugin stopped or was removed.", mode.label()));
        }
        // Plugins come and go while running without the hardware: follow them for every mode.
        if self.hardware_problem.is_some() && self.device_detected() {
            for m in [Mode::Dmr, Mode::DStar, Mode::Fusion, Mode::Nxdn] {
                let ok = self.mode_supported(m);
                self.tile(m).available = ok;
            }
        }
        let supported = self.device_detected() && self.mode_supported(mode);
        let t = self.tile(mode);
        t.available = supported;
        if t.plugin_missing == avail {
            t.plugin_missing = !avail;
            t.status = if avail { off_text(mode).into() } else { plugin_missing_text(mode).unwrap_or_default().into() };
        }
    }

    fn plugins_view(&self) -> PluginsView {
        use crate::plugin::{Direction, PluginState, CODECS};
        let plugins: Vec<PluginView> = self
            .plugins
            .plugins
            .iter()
            .map(|p| {
                let info = p.info.clone().unwrap_or_default();
                PluginView {
                    id: p.id().to_owned(),
                    name: p.name().to_owned(),
                    version: info.version,
                    vendor: info.vendor,
                    license: info.license,
                    source: info.source,
                    path: p.installed.exec_path().display().to_string(),
                    state: p.state,
                    detail: p.detail.clone(),
                    latency_ms: p.latency_ms(),
                    codecs: info.codecs.iter().map(|c| c.id.clone()).collect(),
                    log: p.log.iter().rev().take(20).rev().cloned().collect(),
                    enabled: p.state != PluginState::Disabled,
                    dropped: p.dropped,
                }
            })
            .collect();
        // Known codecs first, then any extra ids plugins advertise.
        let mut ids: Vec<String> = CODECS.iter().map(|c| c.id.to_owned()).collect();
        for p in &plugins {
            for c in &p.codecs {
                if !ids.contains(c) {
                    ids.push(c.clone());
                }
            }
        }
        let hw = self.device.as_ref().is_some_and(|d| d.kind.is_hardware_vocoder());
        let hw_label = self.device.as_ref().and_then(|d| d.identity.clone()).map(|i| format!("{i} (hardware)")).unwrap_or_else(|| "Hardware vocoder".into());
        let codecs = ids
            .into_iter()
            .map(|id| {
                let info = crate::plugin::codec_info(&id);
                let mut providers = Vec::new();
                if hw && info.is_some_and(|c| c.id != "imbe-p25") {
                    providers.push(ProviderCell { id: "device".into(), label: hw_label.clone(), available: self.device_offers(&id), on: !self.provider_off("device", &id) });
                }
                for p in &self.plugins.plugins {
                    if p.info.as_ref().is_some_and(|i| i.codecs.iter().any(|c| c.id == id)) {
                        providers.push(ProviderCell {
                            id: p.id().to_owned(),
                            label: p.name().to_owned(),
                            available: p.offers(&id, Direction::Decode) || p.offers(&id, Direction::Encode),
                            on: !self.provider_off(p.id(), &id),
                        });
                    }
                }
                let active = self.provider_for(&id, Direction::Decode).map(|p| self.provider_id(p));
                CodecRow {
                    label: info.map(|c| c.label.to_owned()).unwrap_or_else(|| id.clone()),
                    modes: info.map(|c| c.modes.to_owned()).unwrap_or_default(),
                    known: info.is_some(),
                    choice: self.user.codec_provider.get(&id).cloned().unwrap_or_else(|| "auto".into()),
                    active,
                    providers,
                    id,
                }
            })
            .collect();
        PluginsView {
            // Always shown: the IMBE plugin for P25 is a recommended separate install.
            visible: true,
            imbe_missing: !self.p25_available(),
            dir: self.plugins.dir.display().to_string(),
            system_dir: self.plugins.system_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default(),
            problems: self.plugins.problems.clone(),
            plugins,
            codecs,
            manifests: self.user.plugin_manifests.clone(),
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }
    pub fn user(&self) -> &UserSettings {
        &self.user
    }
    pub fn store(&self) -> &DataStore {
        &self.store
    }

    pub fn set_window_position(&mut self, x: i32, y: i32) {
        self.user.window_position = Some((x, y));
    }

    /// Choose sound devices by name (empty = system default) and persist.
    pub fn set_sound_devices(&mut self, input: Option<String>, output: Option<String>) {
        if let Some(i) = input {
            self.user.sound_in = i;
        }
        if let Some(o) = output {
            self.user.sound_out = o;
        }
        self.persist_user();
    }

    pub fn set_bm_talkgroup(&mut self, tg: &str) {
        self.user.bm_talkgroup = tg.trim().to_owned();
        self.persist_user();
    }

    /// Hand a captured 20 ms block to the session. It drives the mic meter and
    /// VOX, and goes to the vocoder for encoding while transmitting.
    pub fn feed_mic(&mut self, now: u64, block: &[i16; 160]) {
        let peak = block.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as u32;
        self.mic_level = (peak * 100 / 32768) as u8;
        if self.user.vox_enabled && peak > self.user.vox_threshold && self.ptt_allowed() {
            self.vox_until = Some(now + self.user.vox_hang_ms as u64);
        }
        if self.tx_active(now) && self.device.as_ref().is_some_and(|d| d.kind.is_ambe() && d.detected()) {
            if let Some(m) = self.tx_mode() {
                self.vocode_encode(m, block, now);
            }
        }
    }

    /// Transmitting: PTT held, or VOX detection within its hang time.
    /// A block of a remote controller's microphone (already through the
    /// noise reduction and at 8 kHz): transmitted while PTT is on. VOX never
    /// keys from it; the remote keys with PTT.
    pub fn feed_remote_mic(&mut self, now: u64, block: &[i16; 160]) {
        let peak = block.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as u32;
        self.mic_level = (peak * 100 / 32768) as u8;
        if self.ptt && self.device.as_ref().is_some_and(|d| d.kind.is_ambe() && d.detected()) {
            if let Some(m) = self.tx_mode() {
                self.vocode_encode(m, block, now);
            }
        }
    }

    fn tx_active(&self, now: u64) -> bool {
        self.ptt || self.vox_until.is_some_and(|t| now < t)
    }

    fn dmr_send(&mut self, now: u64, data: &[u8]) {
        if let Some(d) = self.dmr.as_mut() {
            d.port.send(now, data);
        }
    }

    fn tx_packet(&mut self, now: u64, kind: BurstKind, burst: [u8; 33]) {
        let repeater = self.cfg.dmr_id;
        let Some(t) = self.tx.as_mut() else { return };
        let d = Dmrd { seq: t.seq, src: t.src, dst: t.dst, repeater, flags: kind.tx_flags(), stream: t.stream, burst, hotspot_ber: None };
        t.seq = t.seq.wrapping_add(1);
        let private = t.enc.private;
        let slot = t.slot;
        let Some(bytes) = self.dmr.as_ref().map(|r| r.client.packet(&d, kind, private, slot)) else { return };
        self.dmr_send(now, &bytes);
    }

    /// Network default transmit slot: TS1 on BrandMeister, TS2 on the
    /// HomeBrew networks.
    fn default_tx_slot(&self) -> u8 {
        if self.cfg.dmr_network == DmrNetwork::BM {
            1
        } else {
            2
        }
    }

    /// Whether both slots are usable: a duplex sign-in. A simplex (DMO)
    /// hotspot has one slot; BrandMeister ignores TS2 from it.
    fn dual_slot(&self) -> bool {
        self.cfg.dmr_duplex
    }

    /// Slot used for transmitting.
    pub fn tx_slot(&self) -> u8 {
        if self.cfg.dmr_network.is_reflector() {
            return 2; // xlxd/urfd carry DMR on TS2 only
        }
        match self.user.tx_slot {
            1 | 2 if self.dual_slot() => self.user.tx_slot,
            _ => self.default_tx_slot(),
        }
    }

    /// Send a group call to TG 4000 on `slot` (header and terminator with
    /// one superframe of silence), which makes BrandMeister drop that slot's
    /// dynamic talkgroups.
    fn start_unlink_call(&mut self, slot: u8, now: u64) -> Result<(), String> {
        let tg = self.cfg.dmr_network.unlink_tg();
        let slot = self.short_call(tg, slot, now)?;
        self.last_keyed = None;
        self.status(format!("Unlinking dynamic talkgroups on TS{slot} (call to TG {tg})"));
        Ok(())
    }

    /// Link a talkgroup dynamically on BrandMeister with the shortest call
    /// that triggers it (used when no API key is set).
    fn start_link_call(&mut self, talkgroup: u32, slot: u8, now: u64) -> Result<(), String> {
        if talkgroup == 0 || talkgroup == BM_UNLINK_TG || talkgroup > 16_777_215 {
            return Err("Enter a talkgroup number to link.".into());
        }
        let slot = self.short_call(talkgroup, slot, now)?;
        self.note_keyed(talkgroup, slot);
        self.set_bm_talkgroup(&talkgroup.to_string());
        self.status(format!("Linking TG {talkgroup} on TS{slot} (short call)"));
        Ok(())
    }

    /// Queue a short call to `dst` on `slot`: three headers, one
    /// superframe of silence and a terminator, about 0.7 s on air. Used to
    /// link and drop talkgroups on the key-up networks (BrandMeister group
    /// call; TGIF and custom servers take a private call to 4000).
    /// Returns the slot used.
    fn short_call(&mut self, dst: u32, slot: u8, now: u64) -> Result<u8, String> {
        let net = self.cfg.dmr_network;
        if !net.keyup_talkgroups() {
            return Err(format!("{} does not link talkgroups by key-up.", net.label()));
        }
        if !self.dmr.as_ref().is_some_and(|d| d.status == DmrStatus::LoggedIn) {
            return Err(format!("Connect to {} first.", net.label()));
        }
        if self.tx.is_some() || self.ref_tx.is_some() || self.scripted_tx.is_some() || self.ptt {
            return Err("Wait for the current transmission to end.".into());
        }
        let slot = if self.dual_slot() { slot.clamp(1, 2) } else { self.default_tx_slot() };
        // TGIF and custom servers take a private call to 4000; BrandMeister a
        // group call to 4000, VK-DMR a group call to 400.
        let private = dst == BM_UNLINK_TG && matches!(net, DmrNetwork::TGIF | DmrNetwork::CUSTOM);
        let packets = self.call_packets(dst, private, slot, 6, now)?;
        self.scripted_tx = Some(ScriptedTx { packets: packets.into(), next: now });
        Ok(slot)
    }

    /// The packets of a scripted call: three headers, `voice` bursts of
    /// silence and a terminator.
    fn call_packets(&mut self, dst: u32, private: bool, slot: u8, voice: usize, now: u64) -> Result<Vec<Vec<u8>>, String> {
        let src = self.cfg.ambe_dmr_id;
        let repeater = self.cfg.dmr_id;
        self.tx_streams = self.tx_streams.wrapping_add(1);
        let stream = 0x5255_0000 ^ (self.tx_streams.wrapping_mul(0x9E37) & 0xFFFF) ^ (now as u32 & 0xFFFF_0000);
        let mut enc = crate::dmr_coding::VoiceTx::new(src, dst, private, 1);
        let mut bursts = vec![(BurstKind::Header, enc.header()); 3];
        for _ in 0..voice {
            bursts.push(enc.voice([DMR_SILENCE; 3]));
        }
        bursts.push((BurstKind::Terminator, enc.terminator()));
        let Some(client) = self.dmr.as_ref().map(|d| &d.client) else { return Err("Not connected.".into()) };
        Ok(bursts
            .into_iter()
            .enumerate()
            .map(|(i, (kind, burst))| {
                let d = Dmrd { seq: i as u8, src, dst, repeater, flags: 0, stream, burst, hotspot_ber: None };
                client.packet(&d, kind, private, slot)
            })
            .collect())
    }

    /// XLX/URF in DMR: unlink `from` (TG 4000) and link `to` (TG 4001–4026)
    /// with header-and-terminator private calls on TS2, as DMRGateway does.
    /// xlxd ignores a new module while one is linked, so the unlink comes first.
    fn relink_reflector_module(&mut self, from: Option<char>, to: Option<char>, now: u64) -> Result<(), String> {
        if !self.cfg.dmr_network.is_reflector() || !self.dmr.as_ref().is_some_and(|d| d.status.is_linked()) {
            return Ok(());
        }
        if self.tx.is_some() || self.ptt {
            return Err("Release PTT, then pick the module again.".into());
        }
        let mut packets = Vec::new();
        if from.is_some() {
            packets.extend(self.call_packets(self.cfg.dmr_network.reflector_module_tg(None), true, 2, 0, now)?);
        }
        if to.is_some() {
            packets.extend(self.call_packets(self.cfg.dmr_network.reflector_module_tg(to), true, 2, 0, now)?);
        }
        match self.scripted_tx.as_mut() {
            Some(st) => st.packets.extend(packets),
            None => self.scripted_tx = Some(ScriptedTx { packets: packets.into(), next: now }),
        }
        let name = self.dmr_selection();
        match to {
            Some(m) => self.set_tile(Mode::Dmr, LinkState::Linked, format!("Linked to {name} module {m}")),
            None => self.set_tile(Mode::Dmr, LinkState::Linked, format!("Signed in to {name}, no module")),
        }
        Ok(())
    }

    fn service_scripted_tx(&mut self, now: u64) {
        let Some(st) = self.scripted_tx.as_mut() else { return };
        if now < st.next {
            return;
        }
        st.next = now + 60;
        match st.packets.pop_front() {
            Some(p) => {
                self.dmr_send(now, &p);
                self.last_tx = Some(now);
            }
            None => {
                self.scripted_tx = None;
                self.status("Short call sent");
            }
        }
    }

    /// Relay D-STAR received over RF by a radio modem to the linked reflector.
    fn service_rf_dstar(&mut self, now: u64) {
        let frames: Vec<(u8, Vec<u8>)> = self.device.as_mut().map(|d| d.rf_dstar.drain(..).collect()).unwrap_or_default();
        for (kind, data) in frames {
            if kind == 0x13 {
                self.end_rf_dstar(now);
                continue;
            }
            let linked = self.tiles[Mode::DStar.index()].state == LinkState::Linked;
            if kind == 0x10 && self.rf_dstar_active {
                self.end_rf_dstar(now);
            }
            let gateway = self.cfg.my_call.clone();
            let Some(r) = self.reflectors.get_mut(&Mode::DStar).filter(|_| linked) else { continue };
            match kind {
                0x10 => {
                    let Some(h) = crate::dstar::DStarHeader::from_fields(&data) else { continue };
                    let call = h.my.trim().to_owned();
                    if r.tx_begin(&gateway, &call, "").is_ok() {
                        self.ref_tx = Some(Mode::DStar);
                        self.rf_dstar_active = true;
                        self.rf_dstar_last = now;
                        let sub = self.caller_by_call(&call);
                        self.station = Station {
                            name: sub.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
                            city: sub.as_ref().map(|s| s.city.clone()).unwrap_or_default(),
                            country: sub.as_ref().map(|s| s.country.clone()).unwrap_or_default(),
                            call: call.clone(),
                            info: format!("RF · to {}", h.your.trim()),
                            mode: "D-STAR".into(),
                            destination: h.rpt2.trim().to_owned(),
                            ..Station::default()
                        };
                        self.add_lastheard(&call, sub.as_ref(), "D-STAR", "", RF_DSTAR_LOG_KEY, None);
                    }
                }
                0x11 if data.len() >= 9 && self.rf_dstar_active => {
                    r.tx_frame(&data[..9]);
                    self.last_tx = Some(now);
                    self.rf_dstar_last = now;
                    self.log_seen(RF_DSTAR_LOG_KEY, now);
                }
                _ => {}
            }
        }
        // A lost end-of-transmission must not leave the relay keyed.
        if self.rf_dstar_active && now.saturating_sub(self.rf_dstar_last) > 1_000 {
            self.end_rf_dstar(now);
        }
    }

    /// Finish an RF D-STAR relay, closing the reflector stream if it is still open.
    fn end_rf_dstar(&mut self, now: u64) {
        if !self.rf_dstar_active {
            return;
        }
        self.rf_dstar_active = false;
        self.end_ref_tx(now);
    }

    /// Close any outgoing reflector stream (PTT or RF relay).
    fn end_ref_tx(&mut self, now: u64) {
        if let Some(m) = self.ref_tx.take() {
            if let Some(r) = self.reflectors.get_mut(&m) {
                r.tx_end();
            }
            self.last_tx = Some(now);
            self.await_parrot(m, now);
        }
        self.rf_dstar_active = false;
    }

    /// A call to M17 `#PARROT` just ended: expect the echo.
    fn await_parrot(&mut self, m: Mode, now: u64) {
        if m == Mode::M17 && self.m17_to == crate::m17::PARROT {
            self.parrot_wait = Some(now + PARROT_REPLY_MS);
        }
    }

    /// Send the terminator for an outgoing DMR call and clear it.
    fn end_dmr_tx(&mut self, now: u64) {
        let Some(t) = self.tx.as_ref() else { return };
        let term = t.enc.terminator();
        self.tx_packet(now, BurstKind::Terminator, term);
        self.tx = None;
        self.last_tx = Some(now);
    }

    /// Relay DMR bursts received over RF by a radio modem to the network
    /// (a call whose terminator is lost ends after one second of silence).
    /// (hotspot mode). The header's link control gives source, destination
    /// and call type.
    fn service_rf(&mut self, now: u64) {
        if self.rf_call.is_some() && now.saturating_sub(self.rf_last) > 1_000 {
            self.rf_call = None;
        }
        let bursts: Vec<(u8, [u8; 33])> = self.device.as_mut().map(|d| d.rf_dmr.drain(..).collect()).unwrap_or_default();
        for (status, burst) in bursts {
            let kind = match status {
                0x41 => BurstKind::Header,
                0x42 => BurstKind::Terminator,
                0x20 => BurstKind::VoiceSync,
                n @ 1..=5 => BurstKind::Voice(n),
                _ => continue,
            };
            if kind == BurstKind::Header {
                let Some(lc) = crate::dmr_coding::decode_lc_burst(&burst) else { continue };
                let stale = now.saturating_sub(self.rf_last) > 1_000;
                if self.rf_call.as_ref().is_some_and(|c| stale || c.src != lc.lc.src || c.dst != lc.lc.dst) {
                    self.rf_call = None;
                }
                if self.rf_call.is_none() {
                    self.tx_streams = self.tx_streams.wrapping_add(1);
                    let stream = 0x5246_0000 ^ (self.tx_streams.wrapping_mul(0x9E37) & 0xFFFF) ^ (now as u32 & 0xFFFF_0000);
                    let (src, dst, private) = (lc.lc.src, lc.lc.dst, lc.lc.private);
                    self.rf_call = Some(RfCall { stream, seq: 0, src, dst, private });
                    let sub = self.directory.subscriber(src);
                    let call = sub.as_ref().map(|s| s.call.clone()).unwrap_or_else(|| src.to_string());
                    self.station = Station {
                        call: call.clone(),
                        name: sub.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
                        city: sub.as_ref().map(|s| s.city.clone()).unwrap_or_default(),
                        country: sub.as_ref().map(|s| s.country.clone()).unwrap_or_default(),
                        info: format!("RF · ID {src}"),
                        mode: "DMR".into(),
                        destination: format!("{}{dst}", if private { "ID " } else { "TG " }),
                        ..Station::default()
                    };
                    self.add_lastheard(&call, sub.as_ref(), "DMR", &dst.to_string(), &format!("rf:dmr:{stream}"), Some(src));
                }
            }
            self.rf_last = now;
            if let Some(rf) = &self.rf_call {
                let key = format!("rf:dmr:{}", rf.stream);
                self.log_seen(&key, now);
            }
            let Some(rf) = self.rf_call.as_mut() else { continue };
            let d = Dmrd { seq: rf.seq, src: rf.src, dst: rf.dst, repeater: self.cfg.dmr_id, flags: kind.tx_flags(), stream: rf.stream, burst, hotspot_ber: None };
            rf.seq = rf.seq.wrapping_add(1);
            let private = rf.private;
            let slot = self.tx_slot();
            if let Some(bytes) = self.dmr.as_ref().filter(|r| r.status == DmrStatus::LoggedIn).map(|r| r.client.packet(&d, kind, private, slot)) {
                self.dmr_send(now, &bytes);
            }
            self.last_tx = Some(now);
            if kind == BurstKind::Terminator {
                self.rf_call = None;
            }
        }
    }

    /// Start, feed and end an outgoing reflector call.
    fn service_ref_tx(&mut self, now: u64) {
        if self.rf_dstar_active {
            return;
        }
        let active = self.tx_active(now);
        let mode = self.tx_mode();
        if active && self.ref_tx.is_none() {
            let Some(m) = mode.filter(|m| *m != Mode::Dmr && self.tiles[m.index()].state == LinkState::Linked) else { return };
            let call = self.cfg.my_call.clone();
            let text = self.cfg.dstar_slow_text.trim().to_owned();
            let dg = self.cfg.fusion_dg_id;
            if m == Mode::Fusion {
                if let Some(p) = self.fusion_tx_problem() {
                    self.ptt = false;
                    self.vox_until = None;
                    self.fault(p);
                    return;
                }
            }
            let wide = m == Mode::Fusion && self.cfg.fusion_voice == "VW";
            let to = (m == Mode::M17 && self.m17_to != crate::m17::BROADCAST).then(|| self.m17_to.clone());
            let Some(r) = self.reflectors.get_mut(&m) else { return };
            r.set_dg_id(dg);
            r.set_voice_wide(wide);
            if m == Mode::M17 {
                r.set_destination(&self.m17_to);
            }
            match r.tx_begin(&call, &call, &text) {
                Ok(()) => {
                    self.ref_tx = Some(m);
                    self.parrot_wait = None;
                    match to {
                        Some(to) => self.status(format!("Transmitting on {} to {to}", m.label())),
                        None => self.status(format!("Transmitting on {}", m.label())),
                    }
                    self.qso_on_tx(now);
                }
                Err(e) => {
                    self.ptt = false;
                    self.vox_until = None;
                    self.fault(e);
                }
            }
            return;
        }
        let Some(m) = self.ref_tx else {
            self.analog_tx.clear();
            return;
        };
        let frames: Vec<Vec<u8>> = if m.is_analog() { Vec::new() } else { self.drain_encoded() };
        let pcm: Vec<[i16; 160]> = self.analog_tx.drain(..).collect();
        let linked = self.tiles[m.index()].state == LinkState::Linked;
        if let Some(r) = self.reflectors.get_mut(&m) {
            for f in &frames {
                r.tx_frame(f);
            }
            if m.is_analog() {
                for b in &pcm {
                    r.tx_pcm(b);
                }
            }
            if !active || !linked || mode != Some(m) {
                r.tx_end();
            }
        }
        if !active || !linked || mode != Some(m) || !self.reflectors.contains_key(&m) {
            self.ref_tx = None;
            self.last_tx = Some(now);
            self.await_parrot(m, now);
            if self.general_status.starts_with("Transmitting") {
                self.status("Transmission ended");
            }
        }
    }

    /// Start, feed and end the outgoing DMR call.
    fn service_tx(&mut self, now: u64) {
        let tx_mode = self.tx_mode();
        if self.tx.is_some() && tx_mode != Some(Mode::Dmr) {
            self.end_dmr_tx(now);
        }
        if tx_mode != Some(Mode::Dmr) || self.ref_tx.is_some() {
            self.service_ref_tx(now);
            return;
        }
        let active = self.tx_active(now);
        let dmr_up = self.dmr.as_ref().is_some_and(|d| d.status == DmrStatus::LoggedIn);
        if active && self.tx.is_none() && self.scripted_tx.is_some() {
            return; // the unlink call finishes first
        }
        if active && self.tx.is_none() {
            if !dmr_up {
                return;
            }
            // XLX/URF: talk to the linked module on TG 9 (group call).
            let reflector = self.cfg.dmr_network.is_reflector();
            let reply = self.reply_route().filter(|r| r.mode == Mode::Dmr && r.tg != 0);
            let dial = match &reply {
                Some(r) => Ok(r.tg),
                None if reflector => Ok(self.cfg.dmr_network.reflector_talk_tg()),
                None => self.user.dial_text.trim().parse::<u32>(),
            };
            let Ok(dst) = dial else {
                self.ptt = false;
                self.vox_until = None;
                self.fault("Enter a destination ID on the Talkgroups tab (DMR dial) before transmitting.");
                return;
            };
            let private = match &reply {
                Some(r) => r.private,
                None => !reflector && self.user.call_type == CallType::Private,
            };
            // A reply goes out on the slot the call came in on, where both are usable.
            let slot = match &reply {
                Some(r) if !reflector && self.dual_slot() && matches!(r.slot, 1 | 2) => r.slot,
                _ => self.tx_slot(),
            };
            let src = self.cfg.ambe_dmr_id;
            self.tx_streams = self.tx_streams.wrapping_add(1);
            let stream = 0x5244_0000 ^ (self.tx_streams.wrapping_mul(0x9E37) & 0xFFFF) ^ (now as u32 & 0xFFFF_0000);
            let enc = crate::dmr_coding::VoiceTx::new(src, dst, private, 1);
            let header = enc.header();
            self.tx = Some(TxCall { enc, pending: Vec::new(), seq: 0, stream, src, dst, slot });
            if !private && !reflector {
                self.note_keyed(dst, slot);
            }
            for _ in 0..3 {
                self.tx_packet(now, BurstKind::Header, header);
            }
            if !reflector && reply.is_none() {
                self.user.remember_dial(&dst.to_string());
            }
            self.status(format!("Transmitting to {} {dst} on TS{slot}", if private { "ID" } else { "TG" }));
            self.qso_on_tx(now);
        }
        if self.tx.is_none() {
            return;
        }
        let frames: Vec<Vec<u8>> = self.drain_encoded();
        for f in frames {
            if f.len() >= 9 {
                let mut b = [0u8; 9];
                b.copy_from_slice(&f[..9]);
                self.tx.as_mut().unwrap().pending.push(b);
            }
        }
        let ending = !active || !dmr_up;
        loop {
            let t = self.tx.as_mut().unwrap();
            if t.pending.is_empty() || (t.pending.len() < 3 && !ending) {
                break;
            }
            while t.pending.len() < 3 {
                t.pending.push(DMR_SILENCE);
            }
            let three: Vec<[u8; 9]> = t.pending.drain(..3).collect();
            let (kind, burst) = t.enc.voice([three[0], three[1], three[2]]);
            self.tx_packet(now, kind, burst);
        }
        if ending {
            self.end_dmr_tx(now);
            if self.general_status.starts_with("Transmitting") {
                self.status("Transmission ended");
            }
        }
    }

    /// Drain encoded AMBE frames returned by the vocoder.
    pub fn take_encoded(&mut self) -> Vec<Vec<u8>> {
        self.drain_encoded()
    }

    fn persist_user(&mut self) {
        if let Err(e) = self.store.save_user(&self.user) {
            self.fault(format!("Could not save selections: {e}"));
        }
    }

    fn status(&mut self, text: impl Into<String>) {
        if self.general_fault && self.now < self.fault_until {
            return; // a fresh fault outranks background news
        }
        self.general_status = text.into();
        self.general_fault = false;
    }

    fn fault(&mut self, text: impl Into<String>) {
        self.general_status = text.into();
        self.general_fault = true;
        self.fault_until = 0;
    }

    /// A fault that nothing later resolves (no "restored" message follows):
    /// background messages don't replace it for [`FAULT_HOLD_MS`].
    fn lasting_fault(&mut self, text: impl Into<String>) {
        self.fault(text);
        self.fault_until = self.now + FAULT_HOLD_MS;
    }

    fn tile(&mut self, mode: Mode) -> &mut Tile {
        &mut self.tiles[mode.index()]
    }

    fn set_tile(&mut self, mode: Mode, state: LinkState, text: impl Into<String>) {
        let t = self.tile(mode);
        t.state = state;
        t.status = text.into();
    }

    fn device_detected(&self) -> bool {
        self.device.as_ref().is_some_and(DeviceRuntime::detected)
    }

    /// P25 exists only while a provider decodes IMBE (a vocoder plugin).
    fn p25_available(&self) -> bool {
        self.plugin_mode_available(Mode::P25)
    }

    /// Whether a plugin decodes the mode's codec (P25: IMBE, M17: Codec2).
    fn plugin_mode_available(&self, mode: Mode) -> bool {
        self.plugins.plugins.iter().any(|p| p.offers(crate::plugin::codec_for_mode(mode), crate::plugin::Direction::Decode))
    }

    fn mode_supported(&self, mode: Mode) -> bool {
        // Analogue needs no vocoder, only the station switched on.
        if mode.is_analog() {
            return self.device.as_ref().is_some_and(|d| d.kind.is_ambe());
        }
        if plugin_only(mode) {
            return self.device.as_ref().is_some_and(|d| d.kind.is_ambe()) && self.plugin_mode_available(mode);
        }
        match self.device.as_ref().map(|d| d.kind) {
            Some(DeviceKind::Radio) => mode != Mode::Nxdn,
            // Standing in for missing hardware: only modes a plugin can vocode.
            Some(DeviceKind::Plugins) if self.hardware_problem.is_some() => self
                .plugins
                .plugins
                .iter()
                .any(|p| p.offers(crate::plugin::codec_for_mode(mode), crate::plugin::Direction::Decode)),
            Some(_) => true,
            None => false,
        }
    }

    // ------------------------------------------------------------ commands

    pub fn command(&mut self, cmd: Command, now: u64) -> Result<(), String> {
        self.now = now;
        // The operator acted: what that does replaces a held fault.
        self.fault_until = 0;
        let r = self.apply(cmd, now);
        if let Err(e) = &r {
            self.fault(e.clone());
        }
        r
    }

    fn apply(&mut self, cmd: Command, now: u64) -> Result<(), String> {
        match cmd {
            Command::SetSerial { on } => {
                if on {
                    self.serial_on_(now)
                } else {
                    self.serial_off(now);
                    Ok(())
                }
            }
            Command::Reconnect => self.reconnect(now),
            Command::SetProtocol { mode, on } => {
                if on {
                    self.enable_protocol(mode, now)
                } else {
                    self.disable_protocol(mode, now);
                    Ok(())
                }
            }
            Command::SelectMode { mode } => {
                if !self.modes.contains(&mode) {
                    return Err(format!("Turn {} on before selecting it.", mode.label()));
                }
                self.select_mode(Some(mode), now);
                Ok(())
            }
            Command::SendModeToModem { mode } => {
                if !self.tiles[mode.index()].on {
                    return Err(format!("{} is off.", mode.label()));
                }
                self.select_mode(Some(mode), now);
                self.status(format!("Sent {} mode to the device", mode.label()));
                Ok(())
            }
            Command::Link => self.link(now),
            Command::Unlink => self.unlink(now),
            Command::SelectDStarFamily { family } => {
                if family == DStarFamily::JPN && self.cfg.language != "Japanese" {
                    return Err("JPN reflectors are offered with the Japanese interface.".into());
                }
                self.user.dstar_family = family;
                self.persist_user();
                Ok(())
            }
            Command::SelectFusionFamily { family } => {
                self.user.fusion_family = family;
                self.persist_user();
                Ok(())
            }
            Command::SelectDmrNetwork { network, other } => self.select_dmr_network(network, other, now),
            Command::SelectDmrServer { name } => self.select_dmr_server(name, now),
            Command::SelectModeFamily { family } => {
                let Some(m) = self.selected_mode.filter(|m| matches!(m, Mode::Nxdn | Mode::P25 | Mode::M17 | Mode::Analog)) else {
                    return Err("Reflector families apply to NXDN, P25, M17 and Analogue here.".into());
                };
                if m == Mode::Analog {
                    if !matches!(family.as_str(), "ASL" | "VAFM") {
                        return Err("Analogue networks are AllStarLink (ASL) and VAFM.".into());
                    }
                    self.user.analog_family = family;
                    self.persist_user();
                    return Ok(());
                }
                self.user.urf_family.retain(|k| k != m.key());
                self.user.vex_family.retain(|k| k != m.key());
                if family == "URF" {
                    self.user.urf_family.push(m.key().to_owned());
                }
                if family == "VEX" {
                    self.user.vex_family.push(m.key().to_owned());
                }
                self.persist_user();
                Ok(())
            }
            Command::SelectReflector { name } => {
                self.update_choice(|c| c.name = name);
                Ok(())
            }
            Command::SelectModule { module } => {
                self.update_choice(|c| c.module = module);
                Ok(())
            }
            Command::SetDial { text } => {
                let text = text.trim().to_owned();
                if !text.is_empty() && text.parse::<u32>().is_err() {
                    return Err("Destination must be a numeric DMR ID.".into());
                }
                self.user.dial_text = text.clone();
                self.user.remember_dial(&text);
                self.persist_user();
                Ok(())
            }
            Command::DialLastHeard => {
                let Some(r) = self.dial_last_route().cloned() else {
                    return Err(if self.cfg.dmr_network.is_reflector() {
                        "A DMR reflector has no dial: it talks to the linked module.".into()
                    } else {
                        "No DMR call heard yet.".into()
                    });
                };
                let text = r.tg.to_string();
                self.user.dial_text = text.clone();
                self.user.remember_dial(&text);
                self.user.call_type = if r.private { CallType::Private } else { CallType::Group };
                let slot = if self.dual_slot() && matches!(r.slot, 1 | 2) {
                    self.user.tx_slot = r.slot;
                    format!(" on TS{}", r.slot)
                } else {
                    String::new()
                };
                self.persist_user();
                self.status(format!("DMR dial: {} {text}{slot}", if r.private { "private call to ID" } else { "TG" }));
                Ok(())
            }
            Command::SetCallType { call_type } => {
                self.user.call_type = call_type;
                self.persist_user();
                Ok(())
            }
            Command::SetTxSlot { slot } => {
                if slot > 2 {
                    return Err("Time slot must be 1 or 2.".into());
                }
                if slot != 0 && !self.dual_slot() {
                    return Err("This hotspot signs in as simplex, which has one slot. Turn on duplex sign-in in Setup › DMR to choose TS1 or TS2.".into());
                }
                self.user.tx_slot = slot;
                self.persist_user();
                Ok(())
            }
            Command::SetRxSlots { slots } => {
                self.user.rx_slots = slots;
                self.persist_user();
                Ok(())
            }
            Command::UnlinkSlot { slot } => self.start_unlink_call(slot, now),
            Command::LinkTalkgroupByCall { talkgroup, slot } => self.start_link_call(talkgroup, slot, now),
            Command::SetPluginEnabled { id, on } => {
                self.plugins.set_enabled(&id, on, now)?;
                self.user.disabled_plugins.retain(|d| *d != id);
                if !on {
                    self.user.disabled_plugins.push(id);
                }
                self.persist_user();
                Ok(())
            }
            Command::RestartPlugin { id } => self.plugins.restart(&id, now),
            Command::RescanPlugins => {
                self.rescan_plugins(now);
                Ok(())
            }
            Command::SetCodecProvider { codec, provider } => {
                if provider == "auto" {
                    self.user.codec_provider.remove(&codec);
                } else {
                    self.user.codec_provider.insert(codec, provider);
                }
                self.persist_user();
                Ok(())
            }
            Command::SetProviderEnabled { codec, provider, on } => {
                let key = format!("{provider}:{codec}");
                self.user.codec_off.retain(|k| *k != key);
                if !on {
                    self.user.codec_off.push(key);
                }
                self.persist_user();
                Ok(())
            }
            Command::AddPluginManifest { path } => {
                let path = path.trim().to_owned();
                crate::plugin::load_manifest(std::path::Path::new(&path))?;
                if !self.user.plugin_manifests.contains(&path) {
                    self.user.plugin_manifests.push(path);
                }
                self.persist_user();
                self.rescan_plugins(now);
                Ok(())
            }
            Command::RemovePluginManifest { path } => {
                self.user.plugin_manifests.retain(|p| *p != path);
                self.persist_user();
                self.rescan_plugins(now);
                Ok(())
            }
            Command::SetPtt { on } => self.set_ptt(on, now),
            Command::SetNoiseLevel { level } => {
                self.set_noise_level(crate::denoise::NoiseLevel::parse(&level));
                Ok(())
            }
            Command::StepNoiseLevel { up } => {
                let cur = crate::denoise::NoiseLevel::parse(&self.cfg.noise_reduction);
                self.set_noise_level(if up { cur.up() } else { cur.down() });
                Ok(())
            }
            Command::SetGain { mode, mic, spk } => {
                let g = &mut self.user.gains[mode.index()];
                g.mic = mic.clamp(-30, 30);
                g.spk = spk.clamp(-30, 30);
                let g = *g;
                if self.selected_mode == Some(mode) {
                    if let Some(d) = self.device.as_mut().filter(|d| d.kind.is_ambe()) {
                        d.schedule(now, ambe::gains(g.mic, g.spk));
                    }
                }
                self.persist_user();
                Ok(())
            }
            Command::SetVox { enabled, threshold, hang_ms } => {
                self.user.vox_enabled = enabled;
                self.user.vox_threshold = threshold.clamp(10, 30_000);
                self.user.vox_hang_ms = hang_ms.clamp(500, 4_000);
                self.persist_user();
                Ok(())
            }
            Command::SetSpeakerMute { on } => {
                self.user.speaker_mute = on;
                // Muting the PC speaker ends the PC operator's over.
                if on && !self.remote_controlled {
                    self.ptt = false;
                    self.vox_until = None;
                }
                self.persist_user();
                Ok(())
            }
            Command::SetM17Destination { to } => {
                self.m17_to = crate::m17::normalise_destination(&to)?;
                Ok(())
            }
            Command::SetModeMute { mode, on } => {
                // A muted mode cannot transmit: you would not hear whether
                // the channel is in use (operator 2026-12-06).
                self.user.mode_mute[mode.index()] = on;
                if on && self.tx_mode() == Some(mode) {
                    self.ptt = false;
                    self.vox_until = None;
                }
                self.persist_user();
                Ok(())
            }
            Command::Reply { on } => {
                if !on {
                    return self.set_ptt(false, now);
                }
                let Some(route) = self.last_inbound.clone() else {
                    return Err("No call to reply to yet.".into());
                };
                self.check_route(&route)?;
                if !self.qso.as_ref().is_some_and(|q| q.reply && q.route.same_path(&route)) {
                    self.qso = Some(Qso { route, last: now, reply: true });
                }
                self.set_ptt(true, now)
            }
            Command::ReplyTo { route } => {
                self.check_route(&route)?;
                let label = self.route_label(&route);
                self.qso = Some(Qso { route, last: now, reply: true });
                self.status(format!("Reply to {label}: other paths muted"));
                Ok(())
            }
            Command::ClearCallLog => {
                self.log_open.clear();
                self.calllog.clear()?;
                for row in self.lastheard.iter_mut() {
                    row.log_id = None;
                }
                self.status("Call log cleared");
                Ok(())
            }
            Command::ResetQso => {
                if self.qso.take().is_some_and(|q| q.reply) && self.ptt {
                    self.ptt = false;
                    self.vox_until = None;
                }
                self.status("Every path plays again");
                Ok(())
            }
            Command::AprsSend { to, text } => self.aprs_send(&to, &text),
            Command::AprsMarkRead => {
                self.aprs.unread = 0;
                Ok(())
            }
            Command::NetworkLinkTalkgroup { talkgroup, slot } => {
                self.change_network_talkgroups(now, |o| {
                    o.link(slot, talkgroup);
                })?;
                self.status(format!("Linked TG {talkgroup} on slot {slot} (no transmission)"));
                Ok(())
            }
            Command::NetworkUnlinkTalkgroup { talkgroup, slot } => {
                self.change_network_talkgroups(now, |o| {
                    o.unlink(slot, talkgroup);
                })?;
                self.status(format!("Disconnected TG {talkgroup}"));
                Ok(())
            }
            Command::NetworkUnlinkAll => {
                self.change_network_talkgroups(now, |o| o.unlink_all(None))?;
                self.status("Disconnected all static talkgroups");
                Ok(())
            }
            Command::Simulate { event: event @ (SimEvent::RfDmrCall { .. } | SimEvent::RfDStarCall { .. }) } => {
                let Some(d) = self.device.as_mut() else { return Err("Turn the device on first.".into()) };
                if !d.port.inject(now, &event) {
                    return Err("RF calls need the simulated radio modem.".into());
                }
                Ok(())
            }
            Command::Simulate { event: event @ SimEvent::IncomingRefCall { .. } } => {
                let SimEvent::IncomingRefCall { mode, .. } = &event else { unreachable!() };
                let Some(r) = self.reflectors.get_mut(mode) else { return Err(format!("Link {} first.", mode.label())) };
                if !r.inject(now, &event) {
                    return Err(format!("{} is not linked yet.", mode.label()));
                }
                Ok(())
            }
            Command::Simulate { event } => {
                let Some(dmr) = self.dmr.as_mut() else {
                    return Err("Turn DMR on and wait for the master before simulating.".into());
                };
                if !dmr.port.inject(now, &event) {
                    return Err("The simulated master is not ready (sign-in still in progress).".into());
                }
                Ok(())
            }
        }
    }

    fn update_choice(&mut self, f: impl FnOnce(&mut ReflectorChoice)) {
        match self.selected_mode {
            Some(Mode::DStar) => {
                let key = format!("{:?}", self.user.dstar_family);
                let mut c = self.user.dstar_choice(self.user.dstar_family);
                f(&mut c);
                self.user.dstar_selection.insert(key, c);
            }
            Some(Mode::Fusion) => match self.user.fusion_family {
                FusionFamily::YSF => {
                    let mut c = ReflectorChoice { name: self.user.ysf.clone(), module: String::new() };
                    f(&mut c);
                    self.user.ysf = c.name;
                }
                FusionFamily::FCS => f(&mut self.user.fcs),
                FusionFamily::XLX => {
                    let mut c = ReflectorChoice { name: self.user.xlx_ysf.clone(), module: String::new() };
                    f(&mut c);
                    self.user.xlx_ysf = c.name;
                }
                FusionFamily::URF => self.update_urf_choice(Mode::Fusion, f),
                FusionFamily::VEX => self.update_vex_choice(Mode::Fusion, f),
            },
            Some(m @ (Mode::Nxdn | Mode::P25 | Mode::M17)) if self.uses_vex(m) => self.update_vex_choice(m, f),
            Some(m @ (Mode::Nxdn | Mode::P25 | Mode::M17)) if self.uses_urf(m) => self.update_urf_choice(m, f),
            Some(Mode::Analog) => {
                let vafm = self.user.analog_family == "VAFM";
                let mut c = ReflectorChoice { name: if vafm { self.user.vafm_server.clone() } else { self.user.asl_node.clone() }, module: String::new() };
                f(&mut c);
                if vafm {
                    self.user.vafm_server = c.name.trim().to_owned();
                } else {
                    // A node number, possibly picked with its description after it.
                    self.user.asl_node = crate::asl::parse_node(&c.name).map(|n| n.to_string()).unwrap_or_else(|| c.name.trim().to_owned());
                }
            }
            Some(Mode::Nxdn) => {
                let mut c = ReflectorChoice { name: self.user.nxdn.clone(), module: String::new() };
                f(&mut c);
                self.user.nxdn = c.name;
            }
            Some(Mode::P25) => {
                let mut c = ReflectorChoice { name: self.user.p25.clone(), module: String::new() };
                f(&mut c);
                self.user.p25 = c.name;
            }
            Some(Mode::M17) => f(&mut self.user.m17),
            Some(Mode::Dmr) => {
                let before = self.dmr_reflector_module();
                let name = self.dmr_selection();
                let mut c = ReflectorChoice { name: name.clone(), module: before.map(String::from).unwrap_or_default() };
                f(&mut c);
                if c.name == name && before.map(String::from).unwrap_or_default() != c.module {
                    self.user.dmr_modules.insert(name.clone(), c.module.clone());
                }
                let same = c.name == name;
                match self.cfg.dmr_network {
                    DmrNetwork::FREEDMR => self.user.freedmr = c.name,
                    DmrNetwork::SYSTEMX => self.user.systemx = c.name,
                    DmrNetwork::ADNSYSTEMS => self.user.adn = c.name,
                    DmrNetwork::XLXDMR => self.user.xlx_dmr = c.name,
                    DmrNetwork::URF => self.user.urf_dmr = c.name,
                    DmrNetwork::VEX => self.user.vex_dmr = c.name,
                    DmrNetwork::DMRPLUS => self.user.dmrplus = c.name,
                    DmrNetwork::VKDMR => self.user.vkdmr = c.name,
                    DmrNetwork::OTHER => self.user.dmr_other = c.name,
                    DmrNetwork::CUSTOM => self.user.custom_dmr = c.name,
                    _ => {}
                }
                // A new module while linked: unlink the old one and link the new.
                let after = self.dmr_reflector_module();
                let linked = self.dmr.as_ref().is_some_and(|d| d.status.is_linked());
                if linked && same && after != before {
                    let now = self.now;
                    if let Err(e) = self.relink_reflector_module(before, after, now) {
                        self.fault(e);
                    }
                }
            }
            _ => return,
        }
        self.persist_user();
    }

    fn serial_on_(&mut self, now: u64) -> Result<(), String> {
        if self.serial_on {
            return Ok(());
        }
        // The serial-on path reloads setup before choosing the transport.
        self.cfg = self.store.load_config();
        self.connected_cfg = None;
        self.pending_reconnect.clear();
        self.hardware_problem = None;
        self.restore = None;
        let port = match self.backend.open_device(&self.cfg) {
            Ok(p) => p,
            // A missing vocoder must not stop the codecs plugins provide (IMBE for P25).
            Err(e) if self.cfg.device.is_hardware_vocoder() && self.plugins_installed() => {
                self.serial_on = true;
                self.start_plugins_only(now, e);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let mut dev = DeviceRuntime::new(port, self.cfg.device);
        dev.start(now, &self.cfg.ambe_type);
        self.device = Some(dev);
        self.device_started = now;
        self.serial_on = true;
        self.status(format!("Looking for the device: {}…", self.cfg.device.label()));
        Ok(())
    }

    /// Any plugin that is on (running or starting).
    fn plugins_installed(&self) -> bool {
        self.plugins.plugins.iter().any(|p| p.state != crate::plugin::PluginState::Disabled)
    }

    /// Run on vocoder plugins alone because the hardware vocoder is missing.
    fn start_plugins_only(&mut self, now: u64, why: String) {
        if let Some(mut d) = self.device.take() {
            d.port.close();
        }
        let mut dev = DeviceRuntime::new(Box::new(crate::transport::NullPort), DeviceKind::Plugins);
        dev.start(now, &self.cfg.ambe_type);
        self.device = Some(dev);
        self.device_started = now;
        self.hardware_problem = Some(why);
    }

    fn serial_off(&mut self, now: u64) {
        for m in Mode::ALL {
            self.disable_protocol(m, now);
        }
        self.hardware_problem = None;
        self.end_ref_tx(now);
        self.tx = None;
        self.rf_call = None;
        self.vox_until = None;
        self.ptt = false;
        if let Some(mut d) = self.device.take() {
            d.port.close();
        }
        self.serial_on = false;
        for t in &mut self.tiles {
            t.available = false;
        }
        self.clear_station();
        self.status("Device off");
    }

    fn on_device_detected(&mut self, now: u64) {
        let (kind, ident) = {
            let d = self.device.as_ref().unwrap();
            (d.kind, d.identity.clone().unwrap_or_default())
        };
        for m in Mode::ALL {
            let ok = self.mode_supported(m);
            self.tile(m).available = ok;
        }
        if kind == DeviceKind::Radio {
            let cfg = self.cfg.clone();
            self.device.as_mut().unwrap().radio_setup(now, &cfg);
        }
        match (&self.hardware_problem, kind) {
            (Some(why), _) => {
                let why = why.trim_end_matches('.').to_owned();
                self.fault(format!("{why}. Running on vocoder plugins only: modes without a plugin stay off."));
            }
            (None, DeviceKind::AmbeServer) => self.status(format!("Vocoder {ident} connected through AMBEserver")),
            (None, DeviceKind::AmbeSerial) => self.status(format!("Vocoder {ident} connected")),
            (None, DeviceKind::Radio) => self.status(format!("Radio modem {ident} connected")),
            (None, DeviceKind::Plugins) => self.status(format!("{ident} ready ({} plugin codec(s) available)", self.plugin_codec_count())),
        }
        // No mode comes on by itself: the operator turns modes on.
        // After a reconnect for new settings, what was running comes back.
        self.apply_restore(now);
    }

    /// Turn a mode on. Nothing links until the operator presses Link
    ///.
    fn enable_protocol(&mut self, mode: Mode, now: u64) -> Result<(), String> {
        if !self.device_detected() {
            return Err("Turn the device on and wait for it to be detected first.".into());
        }
        if mode == Mode::P25 && !self.p25_available() {
            return Err("P25 needs the IMBE vocoder plugin. Install it into the RedDV plugins folder (see Setup › Plugins).".into());
        }
        if mode == Mode::M17 && !self.plugin_mode_available(Mode::M17) {
            return Err("M17 needs the Codec2 vocoder plugin. Install it into the RedDV plugins folder (see Setup › Plugins).".into());
        }
        if !self.mode_supported(mode) {
            return Err(format!("{} is not available on the {}.", mode.label(), self.cfg.device.label()));
        }
        if self.tiles[mode.index()].on {
            return Ok(());
        }
        self.tile(mode).on = true;
        if !self.modes.contains(&mode) {
            self.modes.push(mode);
        }
        self.select_mode(Some(mode), now);
        match mode {
            Mode::Dmr => self.start_dmr(now)?,
            _ => self.set_tile(mode, LinkState::Off, off_text(mode)),
        }
        Ok(())
    }

    fn family_of(net: DmrNetwork) -> Option<crate::homebrew::Family> {
        use crate::homebrew::Family;
        match net {
            DmrNetwork::BM => None,
            DmrNetwork::DMRPLUS => Some(Family::DmrPlus),
            DmrNetwork::XLXDMR => Some(Family::Xlx),
            DmrNetwork::FREEDMR => Some(Family::FreeDmr),
            DmrNetwork::SYSTEMX => Some(Family::SystemX),
            DmrNetwork::TGIF => Some(Family::Tgif),
            DmrNetwork::ADNSYSTEMS => Some(Family::Adn),
            // IPSC3: its own options keys, talkgroups by key-up.
            DmrNetwork::VKDMR => Some(Family::Custom),
            DmrNetwork::URF => Some(Family::Xlx),
            // HomeBrew sign-in with the server's shared password (vexdv.io DMR reference).
            DmrNetwork::VEX => Some(Family::Custom),
            // Small HBlink/FreeDMR-style networks and IPSC3: talkgroups by key-up.
            DmrNetwork::OTHER => Some(Family::Custom),
            DmrNetwork::CUSTOM => Some(Family::Custom),
        }
    }

    /// The host selected for a link-controlled network family.
    fn dmr_selection(&self) -> String {
        match self.cfg.dmr_network {
            DmrNetwork::FREEDMR => self.user.freedmr.clone(),
            DmrNetwork::SYSTEMX => self.user.systemx.clone(),
            DmrNetwork::TGIF => "TGIF".into(),
            DmrNetwork::ADNSYSTEMS => self.user.adn.clone(),
            DmrNetwork::XLXDMR => self.user.xlx_dmr.clone(),
            DmrNetwork::URF => self.user.urf_dmr.clone(),
            DmrNetwork::VEX => self.user.vex_dmr.clone(),
            DmrNetwork::DMRPLUS => self.user.dmrplus.clone(),
            DmrNetwork::VKDMR => self.user.vkdmr.clone(),
            DmrNetwork::OTHER => self.user.dmr_other.clone(),
            DmrNetwork::CUSTOM => self.user.custom_dmr.clone(),
            DmrNetwork::BM => String::new(),
        }
    }

    /// The servers (or reflectors) of a link-controlled DMR network.
    fn dmr_servers(&self, net: DmrNetwork) -> Vec<crate::catalog::HostEntry> {
        if net == DmrNetwork::OTHER {
            self.backend.dmr_network_hosts(&self.user.dmr_other_network)
        } else {
            self.backend.dmr_hosts(net)
        }
    }

    /// The `other` networks of `dmr-networks.json`, and the one picked.
    fn other_dmr_networks(&self) -> Vec<crate::reflist::Network> {
        let sim = self.backend.is_simulated();
        self.backend.dmr_networks().into_iter().filter(|n| !n.is_major() && (sim || !n.servers.is_empty())).collect()
    }

    fn other_dmr_network(&self) -> Option<crate::reflist::Network> {
        let list = self.other_dmr_networks();
        list.iter().find(|n| n.id == self.user.dmr_other_network).or(list.first()).cloned()
    }

    /// The custom server currently picked.
    fn custom_dmr_server(&self) -> Option<&crate::config::CustomDmrServer> {
        let list = &self.cfg.dmr_custom;
        list.iter().find(|c| c.name == self.user.custom_dmr).or(list.first())
    }

    /// XLX/URF in DMR: the module chosen for the selected reflector, else
    /// the list's default, else the first it serves.
    fn dmr_reflector_module(&self) -> Option<char> {
        let net = self.cfg.dmr_network;
        if !net.is_reflector() {
            return None;
        }
        let name = self.dmr_selection();
        let host = self.dmr_servers(net).into_iter().find(|h| h.name == name);
        let allowed = |m: char| host.as_ref().is_none_or(|h| h.modules.is_empty() || h.modules.contains(m));
        self.user
            .dmr_modules
            .get(&name)
            .and_then(|m| m.chars().next())
            .filter(|m| m.is_ascii_uppercase() && allowed(*m))
            .or_else(|| host.as_ref().and_then(|h| h.default_module))
            .or_else(|| host.as_ref().and_then(|h| h.modules.chars().next()))
            .or(Some('A'))
    }

    /// Whether NXDN, P25 or M17 is set to the URF family.
    fn uses_urf(&self, mode: Mode) -> bool {
        self.user.urf_family.iter().any(|k| k == mode.key())
    }

    /// URF reflectors that serve `mode`.
    fn urf_names(&self, mode: Mode) -> Vec<String> {
        crate::urf::for_mode(&self.backend.urf(), mode.key()).into_iter().map(|r| r.name).collect()
    }

    /// The modules a URF reflector serves (A–Z when unknown).
    fn urf_modules(&self, mode: Mode, name: &str) -> Vec<String> {
        let list = crate::urf::for_mode(&self.backend.urf(), mode.key());
        match list.iter().find(|r| r.name == name) {
            Some(r) => r.modules_for(mode.key()).into_iter().map(String::from).collect(),
            None => ('A'..='Z').map(String::from).collect(),
        }
    }

    fn urf_choice(&self, mode: Mode) -> ReflectorChoice {
        self.user.urf.get(mode.key()).cloned().unwrap_or(ReflectorChoice { name: String::new(), module: "A".into() })
    }

    fn update_urf_choice(&mut self, mode: Mode, f: impl FnOnce(&mut ReflectorChoice)) {
        let mut c = self.urf_choice(mode);
        f(&mut c);
        self.user.urf.insert(mode.key().to_owned(), c);
    }

    /// Whether NXDN, P25 or M17 is set to the Vexillum family.
    fn uses_vex(&self, mode: Mode) -> bool {
        self.user.vex_family.iter().any(|k| k == mode.key())
    }

    fn vex_choice(&self, mode: Mode) -> ReflectorChoice {
        self.user.vex.get(mode.key()).cloned().unwrap_or(ReflectorChoice { name: String::new(), module: "A".into() })
    }

    fn update_vex_choice(&mut self, mode: Mode, f: impl FnOnce(&mut ReflectorChoice)) {
        let mut c = self.vex_choice(mode);
        f(&mut c);
        self.user.vex.insert(mode.key().to_owned(), c);
    }

    /// Vexillum instances serving `mode`, by picker name.
    fn vex_names(&self, mode: Mode) -> Vec<String> {
        crate::vex::for_mode(&self.backend.vex(), mode.key()).into_iter().map(|c| c.name).collect()
    }

    /// The modules a Vexillum instance offers (A–Z when it lists none).
    fn vex_modules(&self, mode: Mode, name: &str) -> Vec<String> {
        let letters = crate::vex::find(&self.backend.vex(), mode.key(), name).map(|c| c.instance.module_letters()).unwrap_or_default();
        if letters.is_empty() {
            ('A'..='Z').map(String::from).collect()
        } else {
            letters.chars().map(String::from).collect()
        }
    }

    /// VAFM servers: the operator's own (Setup) and Vexillum's listed ones.
    fn vafm_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.cfg.vafm_servers.iter().map(|v| v.name.clone()).collect();
        for c in crate::vex::for_mode(&self.backend.vex(), "ANALOG") {
            if c.instance.protocol.eq_ignore_ascii_case("VAFM") && !names.iter().any(|n| n.eq_ignore_ascii_case(&c.name)) {
                names.push(c.name);
            }
        }
        names
    }

    /// The AllStarLink node a typed target names, with what the node database says.
    fn asl_node_info(&self, text: &str) -> String {
        crate::asl::parse_node(text).and_then(|n| self.backend.asl_info(n)).map(|i| i.summary()).unwrap_or_default()
    }

    /// Pick the DMR network on the main screen. Signs out of the current one;
    /// a network with one master signs in straight away.
    fn select_dmr_network(&mut self, network: DmrNetwork, other: Option<String>, now: u64) -> Result<(), String> {
        if !self.cfg.dmr_enabled(network) || (network == DmrNetwork::CUSTOM && self.cfg.dmr_custom.is_empty()) {
            return Err(format!("{} is not turned on. Turn it on in Setup › DMR › {}.", network.label(), network.label()));
        }
        // Another of the *Other networks*: its own servers, so sign out of the old one.
        let other = other.filter(|id| network == DmrNetwork::OTHER && *id != self.user.dmr_other_network);
        if let Some(id) = other {
            if !self.other_dmr_networks().iter().any(|n| n.id == id) {
                return Err(format!("{id} is not in the DMR network list. Use Update › Update RedDV lists."));
            }
            if self.tx.is_some() || self.scripted_tx.is_some() {
                return Err("Wait for the current transmission to end.".into());
            }
            if network == self.cfg.dmr_network {
                self.disconnect_dmr(now);
            }
            self.user.dmr_other_network = id;
            self.user.dmr_other.clear();
            self.persist_user();
            if network == self.cfg.dmr_network {
                if self.tiles[Mode::Dmr.index()].on {
                    self.set_tile(Mode::Dmr, LinkState::Off, "Choose a server in the DMR tile");
                }
                return Ok(());
            }
        }
        if network == self.cfg.dmr_network {
            return Ok(());
        }
        if self.tx.is_some() || self.scripted_tx.is_some() {
            return Err("Wait for the current transmission to end.".into());
        }
        let was_on = self.dmr.is_some();
        self.disconnect_dmr(now);
        self.cfg.dmr_network = network;
        if let Some(c) = self.connected_cfg.as_mut() {
            c.dmr_network = network;
        }
        // The choice is the startup network too: keep it in the settings.
        let mut saved = self.store.load_config();
        saved.dmr_network = network;
        if let Err(e) = self.store.save_config(&saved) {
            self.fault(format!("Could not save the DMR network: {e}"));
        }
        if self.tiles[Mode::Dmr.index()].on {
            if network.is_reflector() || (network.uses_link_controls() && self.dmr_target().is_err()) {
                let what = if network.is_reflector() { "Choose a reflector and press Link" } else { "Choose a server in the DMR tile" };
                self.set_tile(Mode::Dmr, LinkState::Off, what);
                if was_on {
                    self.status(format!("Signed out; {} selected", network.label()));
                }
            } else {
                self.connect_dmr(now)?;
            }
        }
        Ok(())
    }

    /// Networks whose server is the connection, picked in the DMR tile.
    fn server_is_connection(net: DmrNetwork) -> bool {
        net.uses_link_controls() && !net.is_reflector()
    }

    /// The server chosen for the current network (a custom server falls
    /// back to the first).
    fn dmr_server_name(&self) -> String {
        if self.cfg.dmr_network == DmrNetwork::CUSTOM {
            self.custom_dmr_server().map(|c| c.name.clone()).unwrap_or_default()
        } else {
            self.dmr_selection()
        }
    }

    /// Pick the server in the DMR tile. While DMR is on, RedDV signs in to
    /// it straight away (the clients confirm first).
    fn select_dmr_server(&mut self, name: String, now: u64) -> Result<(), String> {
        let net = self.cfg.dmr_network;
        if !Self::server_is_connection(net) {
            return Err(format!("{} has no server to choose.", net.label()));
        }
        let known = if net == DmrNetwork::CUSTOM {
            self.cfg.dmr_custom.iter().any(|c| c.name == name)
        } else {
            self.dmr_servers(net).iter().any(|h| h.name == name)
        };
        if !known {
            return Err(format!("{name} is not in the {} server list.", net.label()));
        }
        if name == self.dmr_server_name() && self.dmr.is_some() {
            return Ok(());
        }
        if self.tx.is_some() || self.scripted_tx.is_some() {
            return Err("Wait for the current transmission to end.".into());
        }
        match net {
            DmrNetwork::FREEDMR => self.user.freedmr = name,
            DmrNetwork::SYSTEMX => self.user.systemx = name,
            DmrNetwork::ADNSYSTEMS => self.user.adn = name,
            DmrNetwork::DMRPLUS => self.user.dmrplus = name,
            DmrNetwork::VKDMR => self.user.vkdmr = name,
            DmrNetwork::OTHER => self.user.dmr_other = name,
            DmrNetwork::CUSTOM => self.user.custom_dmr = name,
            _ => {}
        }
        self.persist_user();
        if self.tiles[Mode::Dmr.index()].on {
            self.connect_dmr(now)?;
        }
        Ok(())
    }

    /// The networks for the DMR picker: those turned on in Setup (Custom
    /// also needs a server), the *Other networks* one entry each.
    fn dmr_network_choices(&self) -> (Vec<String>, Vec<String>, Vec<String>, String) {
        let net = self.cfg.dmr_network;
        let nets: Vec<DmrNetwork> = DmrNetwork::ALL
            .into_iter()
            .filter(|n| *n == net || (self.cfg.dmr_enabled(*n) && (*n != DmrNetwork::CUSTOM || !self.cfg.dmr_custom.is_empty())))
            .collect();
        let others = if nets.contains(&DmrNetwork::OTHER) { self.other_dmr_networks() } else { vec![] };
        let other_key = |id: &str| format!("OTHER:{id}");
        let (mut keys, mut labels, mut groups) = (vec![], vec![], vec![]);
        for n in &nets {
            if *n == DmrNetwork::OTHER {
                for o in &others {
                    keys.push(other_key(&o.id));
                    labels.push(o.name.clone());
                    groups.push(DmrNetwork::OTHER.label().to_owned());
                }
            } else {
                keys.push(n.key().to_owned());
                labels.push(n.label().to_owned());
                groups.push(String::new());
            }
        }
        let current = match (net, self.other_dmr_network()) {
            (DmrNetwork::OTHER, Some(o)) => other_key(&o.id),
            _ => net.key().into(),
        };
        (keys, labels, groups, current)
    }

    fn dmr_picker(&self) -> DmrPicker {
        let net = self.cfg.dmr_network;
        let (networks, labels, groups, network) = self.dmr_network_choices();
        let show_server = Self::server_is_connection(net);
        let server = if show_server { self.dmr_server_name() } else { String::new() };
        let servers = match net {
            _ if !show_server => vec![],
            DmrNetwork::CUSTOM => self.cfg.dmr_custom.iter().map(|c| c.name.clone()).collect(),
            _ => with_current(self.dmr_servers(net).into_iter().map(|h| h.name).collect(), &server),
        };
        DmrPicker { networks, labels, groups, network, show_server, servers, server, on: self.tiles[Mode::Dmr.index()].on }
    }

    /// Remember a talkgroup keyed on a key-up network, for the Talkgroups
    /// panel (BrandMeister reports its dynamic links itself).
    fn note_keyed(&mut self, talkgroup: u32, slot: u8) {
        let net = self.cfg.dmr_network;
        if net == DmrNetwork::BM || !net.keyup_talkgroups() {
            return;
        }
        if talkgroup == net.unlink_tg() {
            self.last_keyed = None;
            return;
        }
        let at = format_12h(&self.clock.now_local());
        self.last_keyed = Some((net, self.user.dmr_other_network.clone(), crate::talkgroups::LastKeyed { talkgroup, slot, at }));
    }

    /// What the Talkgroups panel needs, captured so its web requests run
    /// without the session.
    pub fn talkgroup_context(&self) -> crate::talkgroups::Context {
        let net = self.cfg.dmr_network;
        let other = (net == DmrNetwork::OTHER).then(|| self.other_dmr_network()).flatten();
        crate::talkgroups::Context {
            network: Some(net),
            label: other.map(|n| n.name).unwrap_or_else(|| net.label().to_owned()),
            dmr_id: self.cfg.dmr_id as u64,
            duplex: self.dual_slot(),
            bm_key: self.cfg.bm_api_key.clone(),
            tgif_token: self.cfg.tgif_api_token.clone(),
            options: self.network_options().map(|o| crate::talkgroups::OptionStatics {
                ts1: o.ts1,
                ts2: o.ts2,
                live: Self::family_of(net).is_some_and(|f| f.applies_live_options()),
            }),
            last_keyed: self
                .last_keyed
                .as_ref()
                .filter(|(n, o, _)| *n == net && (net != DmrNetwork::OTHER || *o == self.user.dmr_other_network))
                .map(|(_, _, k)| k.clone()),
            unlink_tg: net.unlink_tg(),
            connected: self.dmr.as_ref().is_some_and(|d| d.status == DmrStatus::LoggedIn),
        }
    }

    fn dmr_target(&self) -> Result<DmrTarget, String> {
        let net = self.cfg.dmr_network;
        let family = Self::family_of(net);
        let t = |host: &str, port: u16, password: &str, label: String| DmrTarget {
            host: host.trim().to_owned(),
            port,
            password: password.to_owned(),
            family,
            label,
        };
        Ok(match net {
            DmrNetwork::BM => t(&self.cfg.dmr_master, self.cfg.dmr_port, &self.cfg.dmr_password, format!("BM master {}", self.cfg.dmr_master)),
            DmrNetwork::TGIF => t(crate::homebrew::TGIF_HOST, crate::homebrew::TGIF_PORT, &self.cfg.tgif_password, "TGIF".into()),
            DmrNetwork::CUSTOM => {
                let c = self.custom_dmr_server().ok_or("Add a custom DMR server in Setup › DMR › Custom servers.")?;
                t(&c.host, c.port, &c.password, format!("{} ({}:{})", c.name, c.host, c.port))
            }
            _ => {
                let name = self.dmr_selection();
                let hosts = self.dmr_servers(net);
                let other = (net == DmrNetwork::OTHER).then(|| self.other_dmr_network()).flatten();
                let net_label = other.as_ref().map(|n| n.name.clone()).unwrap_or_else(|| net.label().to_owned());
                if hosts.is_empty() {
                    let update = if net == DmrNetwork::FREEDMR { "Update › Update BrandMeister and FreeDMR masters" } else { "Update › Update RedDV lists" };
                    return Err(format!("No {net_label} servers known yet. Use {update}."));
                }
                let h = hosts
                    .iter()
                    .find(|h| h.name == name)
                    .ok_or_else(|| format!("Choose a {net_label} {} first.", if net.is_reflector() { "reflector" } else { "server" }))?;
                let fam = family.unwrap();
                let own = match net {
                    DmrNetwork::ADNSYSTEMS => self.cfg.adn_password.clone(),
                    DmrNetwork::FREEDMR => self.cfg.freedmr_password.clone(),
                    DmrNetwork::SYSTEMX => self.cfg.systemx_password.clone(),
                    DmrNetwork::VEX => self.cfg.vex_dmr_password.clone(),
                    DmrNetwork::DMRPLUS => self.cfg.dmrplus_password.clone(),
                    DmrNetwork::VKDMR => self.cfg.vkdmr_password.clone(),
                    DmrNetwork::OTHER => self.cfg.other_dmr_password.clone(),
                    _ => String::new(),
                };
                // Setup's password, else the server's published one, else the network's default.
                let default = other.as_ref().map(|n| n.default_password()).unwrap_or(net.default_password());
                let password = if own.is_empty() { h.password.clone().unwrap_or_else(|| default.into()) } else { own };
                t(&h.address(), h.port.unwrap_or(fam.default_port()), &password, format!("{net_label} {}", h.name))
            }
        })
    }

    fn station_config(&self) -> StationConfig {
        StationConfig {
            callsign: self.cfg.my_call.clone(),
            id: self.cfg.dmr_id,
            frequency_hz: self.cfg.frequency_hz(),
            latitude: self.cfg.latitude.clone(),
            longitude: self.cfg.longitude.clone(),
            height: self.cfg.height,
            location: self.cfg.location.clone(),
            description: self.cfg.description.clone(),
            url: self.cfg.url.clone(),
            software: format!("{VERSION}-{}", self.device.as_ref().and_then(|d| d.identity.clone()).unwrap_or_default()),
            client: crate::dmr::platform_client(),
            duplex: self.cfg.dmr_duplex,
        }
    }

    /// Turning DMR on signs in to the network (and server) in the DMR tile;
    /// XLX, URF and Vexillum wait for a reflector and Link.
    fn start_dmr(&mut self, now: u64) -> Result<(), String> {
        let net = self.cfg.dmr_network;
        if net.is_reflector() {
            self.set_tile(Mode::Dmr, LinkState::Off, "Choose a reflector and press Link");
            return Ok(());
        }
        // The server is the connection: sign in to the one in the tile.
        if net.uses_link_controls() && self.dmr_target().is_err() {
            self.set_tile(Mode::Dmr, LinkState::Off, "Choose a server in the DMR tile");
            return Ok(());
        }
        self.connect_dmr(now)
    }

    fn connect_dmr(&mut self, now: u64) -> Result<(), String> {
        self.disconnect_dmr(now);
        let target = self.dmr_target()?;
        let port = match self.backend.open_dmr(&target.host, target.port, target.family.is_some(), &target.password) {
            Ok(p) => p,
            Err(e) => {
                self.set_tile(Mode::Dmr, LinkState::Fault, "Could not reach the master");
                return Err(e);
            }
        };
        let station = self.station_config();
        let client = match target.family {
            None => NetClient::Ascii(DmrClient::new(station, target.password.clone())),
            Some(_) => {
                let options = if self.cfg.dmr_network == DmrNetwork::CUSTOM {
                    self.custom_dmr_server().map(|c| c.options.clone()).unwrap_or_default()
                } else if self.cfg.dmr_network == DmrNetwork::VKDMR {
                    self.cfg.vkdmr_options.trim().to_owned()
                } else {
                    self.options_text(self.cfg.dmr_network).unwrap_or_default().to_owned()
                };
                NetClient::Homebrew(crate::homebrew::HomebrewClient::new(station, target.password.clone(), options))
            }
        };
        let mut rt = DmrRuntime { client, port, status: DmrStatus::SendingLogin, label: target.label };
        let ev = rt.client.start(now);
        self.dmr = Some(rt);
        self.handle_dmr_events(ev, now);
        Ok(())
    }

    fn disconnect_dmr(&mut self, now: u64) {
        if let Some(mut d) = self.dmr.take() {
            for e in d.client.stop() {
                if let DmrEvent::Send(p) = e {
                    d.port.send(now, &p);
                }
            }
            d.port.close();
        }
        self.tx = None;
        self.rf_call = None;
    }

    /// Static talkgroups held in the options string of a HomeBrew network.
    fn network_options(&self) -> Option<crate::homebrew::TalkgroupOptions> {
        let dialect = Self::family_of(self.cfg.dmr_network)?.dialect()?;
        let s = self.options_text(self.cfg.dmr_network)?;
        Some(crate::homebrew::TalkgroupOptions::parse(dialect, s))
    }

    /// The Setup › DMR options string of a network that has one.
    fn options_text(&self, net: DmrNetwork) -> Option<&str> {
        let c = &self.cfg;
        Some(match net {
            DmrNetwork::FREEDMR => &c.freedmr_options,
            DmrNetwork::SYSTEMX => &c.systemx_options,
            DmrNetwork::ADNSYSTEMS => &c.adn_options,
            DmrNetwork::DMRPLUS => &c.dmrplus_options,
            _ => return None,
        })
    }

    fn options_field(c: &mut Config, net: DmrNetwork) -> Option<&mut String> {
        match net {
            DmrNetwork::FREEDMR => Some(&mut c.freedmr_options),
            DmrNetwork::SYSTEMX => Some(&mut c.systemx_options),
            DmrNetwork::ADNSYSTEMS => Some(&mut c.adn_options),
            DmrNetwork::DMRPLUS => Some(&mut c.dmrplus_options),
            _ => None,
        }
    }

    /// Send the network's options string again: live where the master applies
    /// it (FreeDMR family), else by signing in again (DMR+).
    fn resend_options(&mut self, now: u64) {
        let net = self.cfg.dmr_network;
        let Some(text) = self.options_text(net).map(str::to_owned) else { return };
        let live = Self::family_of(net).is_some_and(|f| f.applies_live_options());
        let mut ev = Vec::new();
        if let Some(DmrRuntime { client: NetClient::Homebrew(c), .. }) = self.dmr.as_mut() {
            ev = if live { c.set_options(text) } else { c.reconnect(now) };
        }
        self.handle_dmr_events(ev, now);
    }

    /// Link or unlink a static talkgroup through the options string (no transmission).
    fn change_network_talkgroups(&mut self, now: u64, f: impl FnOnce(&mut crate::homebrew::TalkgroupOptions)) -> Result<(), String> {
        let Some(mut opts) = self.network_options() else {
            return Err(format!(
                "{} has no documented way to link talkgroups without transmitting.",
                self.cfg.dmr_network.key()
            ));
        };
        f(&mut opts);
        let text = opts.render().map_err(|e| e.to_string())?;
        // The string is a Setup field: update the saved settings too, without
        // touching other saved changes still waiting for a reconnect.
        let net = self.cfg.dmr_network;
        let mut saved = self.store.load_config();
        if let Some(f) = Self::options_field(&mut saved, net) {
            *f = text.clone();
        }
        self.store.save_config(&saved)?;
        if let Some(f) = Self::options_field(&mut self.cfg, net) {
            *f = text;
        }
        self.resend_options(now);
        Ok(())
    }

    fn disable_protocol(&mut self, mode: Mode, now: u64) {
        if !self.tiles[mode.index()].on {
            return;
        }
        match mode {
            Mode::Dmr => self.disconnect_dmr(now),
            _ => {
                if self.ref_tx == Some(mode) {
                    self.end_ref_tx(now);
                }
                if let Some(mut r) = self.reflectors.remove(&mode) {
                    r.close();
                }
            }
        }
        if self.ptt && self.selected_mode == Some(mode) {
            self.ptt = false;
        }
        let t = self.tile(mode);
        t.on = false;
        t.state = LinkState::Off;
        t.status = off_text(mode).into();
        t.last_call.clear();
        self.modes.retain(|m| *m != mode);
        if self.selected_mode == Some(mode) {
            let next = self.modes.last().copied();
            self.select_mode(next, now);
        }
    }

    fn select_mode(&mut self, mode: Option<Mode>, now: u64) {
        self.selected_mode = mode;
        let user = self.user.clone();
        let Some(d) = self.device.as_mut() else { return };
        d.select_mode(now, mode, &user);
        let vocoder = d.kind.is_ambe();
        let rejected = mode.and_then(Profile::for_mode).is_some_and(|p| d.codecs.get(&profile_key(p)) == Some(&false));
        if let Some(m) = mode.filter(|m| vocoder && !m.is_analog()) {
            if self.provider_for(crate::plugin::codec_for_mode(m), crate::plugin::Direction::Decode).is_none() {
                if rejected {
                    self.fault(format!("The vocoder rejected the {} codec profile; {} audio will not work.", m.label(), m.label()));
                } else {
                    self.fault(format!("No vocoder for {}: enable a plugin or hardware provider in Setup › Plugins.", m.label()));
                }
            }
        }
    }

    fn link_target(&self) -> Option<(Mode, String)> {
        let mode = self.selected_mode?;
        let target = match mode {
            Mode::DStar => {
                let c = self.user.dstar_choice(self.user.dstar_family);
                if c.name.is_empty() {
                    return None;
                }
                format!("{} {}", c.name, c.module)
            }
            Mode::Fusion => match self.user.fusion_family {
                FusionFamily::YSF => self.user.ysf.clone(),
                FusionFamily::FCS => format!("{}{}", self.user.fcs.name, self.user.fcs.module),
                FusionFamily::XLX => self.user.xlx_ysf.clone(),
                FusionFamily::URF => self.urf_choice(Mode::Fusion).name,
                FusionFamily::VEX => self.vex_choice(Mode::Fusion).name,
            },
            m @ (Mode::Nxdn | Mode::P25 | Mode::M17) if self.uses_vex(m) => {
                let c = self.vex_choice(m);
                if c.name.is_empty() {
                    return None;
                }
                if m == Mode::M17 { format!("{} {}", c.name, c.module) } else { c.name }
            }
            Mode::Analog => {
                if self.user.analog_family == "VAFM" {
                    self.user.vafm_server.clone()
                } else {
                    self.user.asl_node.clone()
                }
            }
            m @ (Mode::Nxdn | Mode::P25 | Mode::M17) if self.uses_urf(m) => {
                let c = self.urf_choice(m);
                if c.name.is_empty() {
                    return None;
                }
                if m == Mode::M17 { format!("{} {}", c.name, c.module) } else { c.name }
            }
            Mode::Nxdn => self.user.nxdn.clone(),
            Mode::P25 => self.user.p25.clone(),
            Mode::M17 => {
                let c = &self.user.m17;
                if c.name.is_empty() {
                    return None;
                }
                format!("{} {}", c.name, c.module)
            }
            Mode::Dmr => return None,
        };
        (!target.trim().is_empty()).then_some((mode, target))
    }

    fn link(&mut self, now: u64) -> Result<(), String> {
        let Some(mode) = self.selected_mode else {
            return Err("Select a mode before linking.".into());
        };
        if mode == Mode::Dmr {
            if !self.cfg.dmr_network.uses_link_controls() {
                return Err("BrandMeister and DMR+ connect when DMR is turned on.".into());
            }
            return self.connect_dmr(now);
        }
        let Some((mode, target)) = self.link_target() else {
            return Err(match mode {
                Mode::Nxdn => "Choose an NXDN reflector first.".into(),
                Mode::P25 => "Choose a P25 reflector first.".into(),
                Mode::Analog if self.user.analog_family == "VAFM" => "Choose a VAFM server first (add one in Setup › Analogue).".into(),
                Mode::Analog => "Type the AllStarLink node number first.".into(),
                _ => "Choose a reflector first.".into(),
            });
        };
        if mode == Mode::Analog && self.user.analog_family != "VAFM" {
            if crate::asl::parse_node(&target).is_none() {
                return Err(format!("{} is not an AllStarLink node number.", target.trim()));
            }
            self.user.remember_node(&target);
            self.persist_user();
        }
        self.open_reflector(mode, &target, now)
    }

    fn open_reflector(&mut self, mode: Mode, target: &str, now: u64) -> Result<(), String> {
        if self.ref_tx == Some(mode) {
            self.end_ref_tx(now);
        }
        if let Some(mut r) = self.reflectors.remove(&mode) {
            r.close();
        }
        self.cancel_announcement(Some(mode), now);
        if mode == Mode::M17 {
            // Each link starts addressed to the module, not left on the parrot.
            self.m17_to = crate::m17::BROADCAST.into();
            self.parrot_wait = None;
        }
        let family = match mode {
            Mode::DStar => format!("{:?}", self.user.dstar_family),
            Mode::Fusion => format!("{:?}", self.user.fusion_family),
            Mode::Analog => self.user.analog_family.clone(),
            m if self.uses_vex(m) => "VEX".into(),
            // URF names (`URF307`) say which family they belong to.
            _ if target.trim().to_ascii_uppercase().starts_with("URF") => "URF".into(),
            _ => String::new(),
        };
        // Targets written with their family prefix (DCS600 A) keep it. Vexillum
        // names need not start with their family.
        let family = if mode == Mode::DStar && family != "VEX" && !target.to_ascii_uppercase().starts_with(&family) { String::new() } else { family };
        match self.backend.open_reflector(&self.cfg, mode, &family, target, now) {
            Ok(r) => {
                self.reflectors.insert(mode, r);
                self.ref_targets.insert(mode, target.to_owned());
                self.set_tile(mode, LinkState::Linking, format!("Linking to {target}…"));
                Ok(())
            }
            Err(e) => {
                self.set_tile(mode, LinkState::Off, off_text(mode));
                Err(e)
            }
        }
    }

    fn unlink(&mut self, now: u64) -> Result<(), String> {
        if self.selected_mode == Some(Mode::Dmr) && self.cfg.dmr_network.uses_link_controls() {
            self.disconnect_dmr(now);
            self.set_tile(Mode::Dmr, LinkState::Off, "Not connected");
            return Ok(());
        }
        let Some(mode) = self.selected_mode.filter(|m| *m != Mode::Dmr) else {
            return Err("Unlink applies to D-STAR, Fusion and NXDN reflectors.".into());
        };
        if self.ref_tx == Some(mode) {
            self.end_ref_tx(now);
        }
        if let Some(mut r) = self.reflectors.remove(&mode) {
            r.close();
        }
        if announces(mode) {
            // "Not linked" confirms every Unlink press, linked or not.
            let from = self.ref_targets.get(&mode).cloned().unwrap_or_default();
            self.queue_announcement(mode, crate::announce::UNLINKED_KEY, &from, now);
        }
        self.set_tile(mode, LinkState::Off, off_text(mode));
        Ok(())
    }

    // ------------------------------------------------------------ paths, QSO hold, reply

    fn qso_hold_ms(&self) -> u64 {
        self.cfg.qso_hold_secs as u64 * 1000
    }

    /// The path PTT transmits on without a reply session: the selected mode,
    /// and for DMR the dial.
    fn default_route(&self) -> Option<Route> {
        let mode = self.selected_mode?;
        if mode != Mode::Dmr {
            return Some(Route::mode(mode));
        }
        let reflector = self.cfg.dmr_network.is_reflector();
        let tg = if reflector { self.cfg.dmr_network.reflector_talk_tg() } else { self.user.dial_text.trim().parse().unwrap_or(0) };
        let private = !reflector && self.user.call_type == CallType::Private;
        Some(Route { mode, tg, slot: self.tx_slot(), private })
    }

    /// The last played call, when it can go in the DMR dial.
    fn dial_last_route(&self) -> Option<&Route> {
        self.last_inbound.as_ref().filter(|r| r.mode == Mode::Dmr && r.tg != 0 && !self.cfg.dmr_network.is_reflector())
    }

    /// The reply session's path, while one is on.
    fn reply_route(&self) -> Option<Route> {
        self.qso.as_ref().filter(|q| q.reply).map(|q| q.route.clone())
    }

    /// Where PTT transmits: the reply session's path, else the default.
    fn tx_route(&self) -> Option<Route> {
        self.reply_route().or_else(|| self.default_route())
    }

    fn tx_mode(&self) -> Option<Mode> {
        self.tx_route().map(|r| r.mode)
    }

    /// A transmission started: hold the QSO on its path (or refresh a reply session).
    fn qso_on_tx(&mut self, now: u64) {
        if let Some(q) = self.qso.as_mut().filter(|q| q.reply) {
            q.last = now;
            return;
        }
        if self.cfg.qso_hold_after_tx {
            if let Some(route) = self.default_route() {
                self.qso = Some(Qso { route, last: now, reply: false });
            }
        }
    }

    /// Keep the hold alive while transmitting; end it after the hold time.
    fn service_qso(&mut self, now: u64) {
        if self.speaker.as_ref().is_some_and(|(_, t)| now.saturating_sub(*t) > CALL_HOLD_MS) {
            self.speaker = None;
        }
        let transmitting = self.tx.is_some() || self.ref_tx.is_some() || self.tx_active(now);
        let hold = self.qso_hold_ms();
        let Some(q) = self.qso.as_mut() else { return };
        if transmitting {
            q.last = now;
        } else if now.saturating_sub(q.last) > hold {
            self.qso = None;
            self.status("QSO hold ended: every path plays again");
        }
    }

    /// Whether a call on `route` may play now. Takes the speaker if so.
    /// A muted mode still plays (the caller shows, Lastheard counts it as
    /// played): only its audio is dropped, in [`Session::take_pcm`].
    fn may_play(&mut self, route: &Route, now: u64) -> bool {
        // The QSO hold mutes every other path.
        if self.qso.as_ref().is_some_and(|q| !q.route.same_path(route)) {
            return false;
        }
        // While transmitting, only our own path is heard (the vocoder is busy).
        let transmitting = self.tx.is_some() || self.ref_tx.is_some() || self.tx_active(now);
        if transmitting && !self.tx_route().is_some_and(|r| r.same_path(route)) {
            return false;
        }
        if self.speaker.as_ref().is_some_and(|(_, t)| now.saturating_sub(*t) > CALL_HOLD_MS) {
            self.speaker = None;
        }
        if let Some((held, _)) = self.speaker.as_ref() {
            if held.same_path(route) {
                // A new call on the playing path (same talkgroup, other stream).
                if held.mode == Mode::Dmr && self.call.is_some() {
                    return false;
                }
            } else {
                let sel = self.selected_mode;
                let cut_in = self.cfg.overlap_priority == "selected" && Some(route.mode) == sel && Some(held.mode) != sel;
                if !cut_in {
                    return false;
                }
                if held.mode == Mode::Dmr {
                    self.call = None;
                }
            }
        }
        self.speaker = Some((route.clone(), now));
        self.last_inbound = Some(route.clone());
        if let Some(q) = self.qso.as_mut().filter(|q| q.route.same_path(route)) {
            q.last = now;
        }
        true
    }

    /// The playing call on `mode` is still going.
    fn speaker_heard(&mut self, mode: Mode, now: u64) {
        if let Some((r, t)) = self.speaker.as_mut().filter(|(r, _)| r.mode == mode) {
            *t = now;
            let r = r.clone();
            if let Some(q) = self.qso.as_mut().filter(|q| q.route.same_path(&r)) {
                q.last = now;
            }
        }
    }

    fn speaker_end(&mut self, mode: Mode) {
        if self.speaker.as_ref().is_some_and(|(r, _)| r.mode == mode) {
            self.speaker = None;
        }
    }

    /// A reflector voice frame on `mode`: play it if its call holds the
    /// speaker, or take the speaker (a stream joined without its header).
    fn ref_rx_playing(&mut self, mode: Mode, now: u64) -> bool {
        if !self.device.as_ref().is_some_and(|d| d.kind.is_ambe() && d.detected()) {
            return false;
        }
        let playing = if self.speaker.as_ref().is_some_and(|(r, _)| r.mode == mode) {
            self.speaker_heard(mode, now);
            true
        } else if self.speaker.is_none() && self.may_play(&Route::mode(mode), now) {
            // A call that was waiting (or joined mid-stream) takes the speaker.
            if let Some(st) = self.ref_waiting.remove(&mode) {
                if let Some(row) = self.lastheard.iter_mut().rev().find(|r| r.mode == mode.label() && !r.played && st.call.starts_with(r.call.as_str())) {
                    Self::mark_played(row, &self.calllog);
                }
                self.station = st;
                self.ber.reset();
            }
            true
        } else {
            false
        };
        if playing {
            self.last_rx = Some(now);
        }
        playing
    }

    /// Whether RedDV can transmit on `route` now.
    fn check_route(&self, route: &Route) -> Result<(), String> {
        if !self.device.as_ref().is_some_and(|d| d.kind.is_ambe()) {
            return Err("Reply needs an AMBE vocoder or the software vocoder.".into());
        }
        if !self.modes.contains(&route.mode) || self.tiles[route.mode.index()].state != LinkState::Linked {
            return Err(format!("{} is not connected.", route.mode.label()));
        }
        if route.mode == Mode::Dmr && route.tg == 0 {
            return Err("That DMR call has no talkgroup to answer on.".into());
        }
        Ok(())
    }

    fn route_label(&self, r: &Route) -> String {
        match r.mode {
            Mode::Dmr if r.private => format!("DMR ID {} (private)", self.directory.subscriber(r.tg).map(|s| s.call.clone()).unwrap_or_else(|| r.tg.to_string())),
            Mode::Dmr => match self.directory.talkgroup_name(r.tg) {
                Some(n) => format!("DMR TG {} {n}", r.tg),
                None => format!("DMR TG {}", r.tg),
            },
            m => match self.ref_targets.get(&m) {
                Some(t) => format!("{} {t}", m.label()),
                None => m.label().to_owned(),
            },
        }
    }

    fn reply_view(&self) -> ReplyView {
        let target_route = self.last_inbound.clone();
        let hold = self.qso.as_ref();
        ReplyView {
            enabled: target_route.as_ref().is_some_and(|r| self.check_route(r).is_ok() && !self.user.mode_mute[r.mode.index()]),
            target: target_route.as_ref().map(|r| self.route_label(r)).unwrap_or_default(),
            target_route,
            holding: hold.is_some(),
            hold_label: hold.map(|q| self.route_label(&q.route)).unwrap_or_default(),
            hold_route: hold.map(|q| q.route.clone()),
            hold_remaining_s: hold.map(|q| ((q.last + self.qso_hold_ms()).saturating_sub(self.now) / 1000) as u32).unwrap_or(0),
            reply_session: hold.is_some_and(|q| q.reply),
            hold_secs: self.cfg.qso_hold_secs,
            dial_last: self.dial_last_route().map(|r| format!("{} {}", if r.private { "ID" } else { "TG" }, r.tg)).unwrap_or_default(),
        }
    }

    fn set_ptt(&mut self, on: bool, now: u64) -> Result<(), String> {
        if on && !self.ptt_allowed() {
            if let Some(p) = self.tx_mode().and_then(|m| self.mute_tx_problem(m)) {
                return Err(p);
            }
            if let Some(p) = self.speaker_tx_problem() {
                return Err(p);
            }
            if let Some(p) = self.tx_mode().filter(|m| *m == Mode::Fusion).and_then(|_| self.fusion_tx_problem()) {
                return Err(p);
            }
            return Err("PTT needs an AMBE vocoder and a connected mode.".into());
        }
        if on && !self.ptt {
            self.ptt_since = now;
        }
        self.ptt = on;
        if !on {
            self.last_tx = Some(now);
        }
        Ok(())
    }

    fn ptt_allowed(&self) -> bool {
        self.device.as_ref().is_some_and(|d| d.kind.is_ambe() && d.detected())
            && self.tx_mode().is_some_and(|m| {
                self.tiles[m.index()].state == LinkState::Linked
                    && (m.is_analog() || self.provider_for(self.tx_codec(m), crate::plugin::Direction::Encode).is_some())
                    && (m != Mode::Fusion || self.fusion_tx_problem().is_none())
                    && !self.user.mode_mute[m.index()]
            })
            && self.speaker_tx_problem().is_none()
    }

    /// The PC operator cannot transmit with Speaker mute on: they would not
    /// hear whether the channel is in use. A remote
    /// controller is not affected (the PC speaker is muted for it anyway;
    /// the remote's own audio rule applies).
    fn speaker_tx_problem(&self) -> Option<String> {
        (self.user.speaker_mute && !self.remote_controlled)
            .then(|| "Speaker mute is on (Audio tab), so transmit is off: you cannot hear whether the channel is in use. Untick Speaker mute to transmit.".to_owned())
    }

    /// Who is at the controls: a remote, or the PC (set by the shell).
    pub fn set_remote_controlled(&mut self, on: bool) {
        self.remote_controlled = on;
    }

    /// What the OS reports for the speaker and microphone in use (set by
    /// the shell; `None` where it cannot tell).
    pub fn set_os_audio(&mut self, speaker: Option<OsEndpoint>, mic: Option<OsEndpoint>) {
        self.os_speaker = speaker;
        self.os_mic = mic;
    }

    /// Warnings from the OS's sound settings for the PC operator: advice only, because the OS can be wrong (drivers, virtual
    /// devices, headsets with their own volume).
    fn os_audio_warnings(&self) -> Vec<String> {
        if self.remote_controlled || !self.device.as_ref().is_some_and(|d| d.kind.is_ambe() && d.detected()) {
            return Vec::new();
        }
        let mut w = Vec::new();
        if let Some(e) = self.os_speaker.as_ref().filter(|e| e.muted || e.volume_zero) {
            let how = if e.muted { "muted" } else { "at volume 0" };
            w.push(format!("Your speaker ({}) is {how} in the system sound settings: you may not hear whether the channel is in use.", e.name));
        }
        if let Some(e) = self.os_mic.as_ref().filter(|e| e.muted || e.volume_zero) {
            let how = if e.muted { "muted" } else { "at volume 0" };
            w.push(format!("Your microphone ({}) is {how} in the system sound settings: you would transmit silence.", e.name));
        }
        w
    }

    /// Why a muted mode cannot transmit.
    fn mute_tx_problem(&self, m: Mode) -> Option<String> {
        self.user.mode_mute[m.index()].then(|| format!("{} is muted (Audio tab), so transmit is off: you cannot hear whether the channel is in use. Untick Mute to transmit.", m.label()))
    }

    /// A DMR destination worth a second look before PTT: a private
    /// call, or on BrandMeister a talkgroup its list does not know. Not
    /// during a reply, which goes back where the call came from.
    fn tx_warning(&self, dial: Option<u32>) -> String {
        let replying = self.qso.as_ref().is_some_and(|q| q.reply);
        let Some(id) = dial.filter(|_| self.selected_mode == Some(Mode::Dmr) && !self.cfg.dmr_network.is_reflector() && !replying) else {
            return String::new();
        };
        if self.user.call_type == CallType::Private {
            let who = self.directory.subscriber(id).map(|s| format!(" ({})", s.call)).unwrap_or_default();
            return format!("Private call to ID {id}{who}, not a talkgroup.");
        }
        if self.cfg.dmr_network == DmrNetwork::BM && self.directory.has_talkgroups() && self.directory.talkgroup_name(id).is_none() {
            return format!("TG {id} is not in BrandMeister's talkgroup list. Check the number before you transmit.");
        }
        String::new()
    }

    // ------------------------------------------------------------ tick

    pub fn tick(&mut self, now: u64) {
        self.now = now;
        if self.parrot_wait.is_some_and(|t| now >= t) {
            self.parrot_wait = None;
            self.lasting_fault("No parrot reply. This reflector may be a legacy one without #PARROT, and the test went out to everyone on the module.");
        }
        self.service_qso(now);
        self.service_call_log(now);
        // A hardware vocoder that never answers: carry on with the plugins.
        let silent = self.device.as_ref().is_some_and(|d| d.kind.is_hardware_vocoder() && !d.detected());
        if silent && now.saturating_sub(self.device_started) >= HARDWARE_DETECT_MS && self.plugins_installed() {
            let ep = self.device.as_ref().map(|d| d.port.endpoint()).unwrap_or_default();
            let label = self.cfg.device.label();
            self.start_plugins_only(now, format!("No {label} answered on {ep}."));
        }
        // Device
        let replies = self.device.as_mut().map(|d| d.tick(now)).unwrap_or_default();
        for r in replies {
            match r {
                DeviceReply::Detected => self.on_device_detected(now),
                DeviceReply::NotDetected => {
                    let ep = self.device.as_ref().map(|d| d.port.endpoint()).unwrap_or_default();
                    self.fault(format!("No device answered on {ep}. Check the port in Setup."));
                }
                DeviceReply::Stale => self.fault("Vocoder stopped answering, reconnecting…"),
                DeviceReply::Fresh => {
                    let ident = self.device.as_ref().and_then(|d| d.identity.clone()).unwrap_or_default();
                    self.status(format!("Vocoder {ident} connected"));
                }
                DeviceReply::ProfileRejected(p) => {
                    let label = codec_label(p);
                    self.fault(format!("Vocoder rejected the {label} codec profile"));
                }
            }
        }
        self.service_plugins(now);
        // DMR master
        if let Some(d) = self.dmr.as_mut() {
            let mut ev = Vec::new();
            for dg in d.port.recv(now) {
                ev.extend(d.client.on_datagram(now, &dg));
            }
            ev.extend(d.client.tick(now));
            self.handle_dmr_events(ev, now);
        }
        // Reflectors
        let mut updates = Vec::new();
        for (m, r) in self.reflectors.iter_mut() {
            if let Some(u) = r.poll(now) {
                updates.push((*m, u));
            }
        }
        let mut voice = Vec::new();
        for (m, r) in self.reflectors.iter_mut() {
            for v in r.take_voice() {
                voice.push((*m, v));
            }
        }
        for (m, v) in voice {
            self.on_reflector_voice(m, v, now);
        }
        for (m, u) in updates {
            match u {
                LinkUpdate::Linked(t) => {
                    // One announcement per link transition, 0.75 s after the acknowledgement.
                    if announces(m) && self.tiles[m.index()].state != LinkState::Linked {
                        self.queue_announcement(m, &crate::announce::linked_key(&t), &t, now + crate::announce::LINKED_DELAY_MS);
                    }
                    self.set_tile(m, LinkState::Linked, format!("Linked to {t}"))
                }
                LinkUpdate::Linking(t) => self.set_tile(m, LinkState::Linking, format!("Linking to {t}…")),
                LinkUpdate::Reconnecting => {
                    self.cancel_announcement(Some(m), now);
                    self.set_tile(m, LinkState::Fault, "Reconnecting…")
                }
                LinkUpdate::Failed(e) => {
                    self.cancel_announcement(Some(m), now);
                    self.set_tile(m, LinkState::Fault, e)
                }
            }
        }
        if self.call.as_ref().is_some_and(|c| now.saturating_sub(c.last) > CALL_HOLD_MS) {
            self.call = None;
        }
        self.service_announcement(now);
        self.service_tx(now);
        self.service_scripted_tx(now);
        self.service_rf(now);
        self.service_rf_dstar(now);
        self.service_aprs(now);
        // PTT limit
        if self.ptt {
            self.last_tx = Some(now);
            let limit = self.cfg.ptt_limit_minutes as u64 * 60_000;
            if now.saturating_sub(self.ptt_since) >= limit {
                self.ptt = false;
                self.status("Transmit limit reached; PTT released");
            } else if !self.ptt_allowed() {
                self.ptt = false;
            }
        }
        self.update_activity(now);
    }

    fn handle_dmr_events(&mut self, events: Vec<DmrEvent>, now: u64) {
        for e in events {
            match e {
                DmrEvent::Send(p) => {
                    if let Some(d) = self.dmr.as_mut() {
                        d.port.send(now, &p);
                    }
                }
                DmrEvent::Reopen => {
                    if let Some(d) = self.dmr.as_mut() {
                        d.port.reopen(now);
                    }
                }
                DmrEvent::Status(s) => {
                    let was_linked = self.dmr.as_ref().is_some_and(|d| d.status.is_linked());
                    let state = if s.is_linked() {
                        LinkState::Linked
                    } else if s.is_fault() {
                        LinkState::Fault
                    } else if s == DmrStatus::LoggedOut {
                        LinkState::Off
                    } else {
                        LinkState::Linking
                    };
                    let text = match self.dmr_reflector_module() {
                        Some(m) if s.is_linked() => format!("Linked to {} module {m}", self.dmr_selection()),
                        _ => s.text().to_string(),
                    };
                    self.set_tile(Mode::Dmr, state, text);
                    if s.is_fault() {
                        self.fault(format!("DMR: {}", s.text()));
                    } else if s.is_linked() && self.general_fault && self.general_status.starts_with("DMR:") {
                        self.status("DMR: master connection restored");
                    }
                    let now_linked = s.is_linked();
                    if let Some(d) = self.dmr.as_mut() {
                        d.status = s;
                    }
                    // XLX/URF: no module is chosen at sign-in; link it now.
                    if now_linked && !was_linked && self.cfg.dmr_network.is_reflector() {
                        let m = self.dmr_reflector_module();
                        if let Err(e) = self.relink_reflector_module(None, m, now) {
                            self.fault(e);
                        }
                    }
                }
                DmrEvent::Burst(f) => {
                    let kind = self.dmr.as_ref().and_then(|d| d.client.burst_kind(&f));
                    if let Some(kind) = kind {
                        self.on_dmr_burst(f, kind, now);
                    }
                }
            }
        }
    }

    fn on_dmr_burst(&mut self, f: Dmrd, kind: BurstKind, now: u64) {
        let slot = self.dmr.as_ref().map(|d| d.client.slot(&f)).unwrap_or(1);
        let log_key = format!("dmr:{}", f.stream);
        if kind == BurstKind::Terminator {
            self.log_end(&log_key, now);
        } else {
            self.log_seen(&log_key, now);
        }
        // A call whose terminator was lost ends after a second of silence.
        if self.call.as_ref().is_some_and(|c| now.saturating_sub(c.last) > CALL_HOLD_MS) {
            self.call = None;
        }
        let ours = self.call.as_ref().map(|c| c.stream) == Some(f.stream);
        if !ours {
            let waiting = self.skipped_streams.contains(&f.stream);
            let private = crate::dmr::is_private(f.flags);
            let route = Route { mode: Mode::Dmr, tg: if private { f.src } else { f.dst }, slot, private };
            // Not played: the slot is not selected, the other slot or another
            // path holds the speaker, or a QSO hold mutes this path.
            if self.call.is_some() || !self.user.rx_slots.allows(slot) || !self.may_play(&route, now) {
                if kind == BurstKind::Terminator {
                    self.skipped_streams.retain(|&s| s != f.stream);
                } else if !waiting {
                    if self.skipped_streams.len() >= 16 {
                        self.skipped_streams.pop_front();
                    }
                    self.skipped_streams.push_back(f.stream);
                    let sub = self.directory.subscriber(f.src);
                    self.queue_lookup(f.src, sub.is_none());
                    let call = sub.as_ref().map(|s| s.call.clone()).unwrap_or_else(|| f.src.to_string());
                    self.add_lastheard_slot(&call, sub.as_ref(), "DMR", &f.dst.to_string(), slot, false, Some(route), &format!("dmr:{}", f.stream), Some(f.src));
                }
                return;
            }
            if kind == BurstKind::Terminator {
                self.skipped_streams.retain(|&s| s != f.stream);
                return; // a stray terminator
            }
            // The speaker is free: this call takes it, including one that was waiting.
            self.skipped_streams.retain(|&s| s != f.stream);
            self.call = Some(CallInfo { stream: f.stream, slot, last: now, station: Station::default() });
            self.ber.reset();
            let sub = self.directory.subscriber(f.src);
            self.queue_lookup(f.src, sub.is_none());
            let call = sub.as_ref().map(|s| s.call.clone()).unwrap_or_else(|| f.src.to_string());
            let dest = match self.directory.talkgroup_name(f.dst) {
                Some(n) => format!("TG {} {}", f.dst, n),
                None => f.dst.to_string(),
            };
            self.station = Station {
                call: call.clone(),
                name: sub.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
                city: sub.as_ref().map(|s| s.city.clone()).unwrap_or_default(),
                country: sub.as_ref().map(|s| s.country.clone()).unwrap_or_default(),
                info: format!("ID {}", f.src),
                mode: format!("DMR TS{slot}"),
                destination: dest.clone(),
                ..Station::default()
            };
            if let Some(c) = self.call.as_mut() {
                c.station = self.station.clone();
            }
            self.tile(Mode::Dmr).last_call = call.clone();
            let dst = f.dst.to_string();
            match self.lastheard.iter_mut().rev().find(|r| waiting && !r.played && r.slot == slot && r.call == call && r.destination == dst) {
                Some(row) => Self::mark_played(row, &self.calllog),
                None => self.add_lastheard_slot(&call, sub.as_ref(), "DMR", &dst, slot, true, Some(route), &format!("dmr:{}", f.stream), Some(f.src)),
            }
        }
        self.speaker_heard(Mode::Dmr, now);
        if let Some(c) = self.call.as_mut() {
            c.last = now;
            // A pause longer than the activity timeout cleared the display; the call is still on.
            if self.station.call.is_empty() {
                self.station = c.station.clone();
            }
        }
        self.last_rx = Some(now);
        if matches!(kind, BurstKind::VoiceSync | BurstKind::Voice(_)) {
            let errors: u32 = crate::dmr::ambe_blocks(&f.burst).iter().map(|b| crate::ber::ambe72_errors(b, crate::ber::DMR_DEPTH)).sum();
            self.ber.add_frames(errors, crate::ber::DMR_BURST_PROTECTED);
            if let Some(e) = f.hotspot_ber.filter(|&e| u32::from(e) <= crate::ber::DMR_BURST_PROTECTED) {
                self.ber.add_hotspot(e.into(), crate::ber::DMR_BURST_PROTECTED);
            }
        }
        self.route_rx_burst(&f, kind, now);
        if kind == BurstKind::Terminator {
            self.call = None;
            self.speaker_end(Mode::Dmr);
        }
    }

    /// Queue a RadioID lookup for an unknown caller (once per ID).
    fn queue_lookup(&mut self, id: u32, unknown: bool) {
        if unknown && self.cfg.radioid_lookup && !self.backend.is_simulated() && self.lookup_seen.insert(id) {
            self.lookup_queue.push(id);
        }
    }

    /// Feed a received burst to the local device: AMBE blocks to the vocoder,
    /// or the whole burst to a radio modem.
    fn route_rx_burst(&mut self, f: &Dmrd, kind: BurstKind, now: u64) {
        let Some(d) = self.device.as_mut().filter(|d| d.detected()) else { return };
        if d.kind.is_ambe() {
            if matches!(kind, BurstKind::VoiceSync | BurstKind::Voice(_)) {
                self.pcm_mode = Some(Mode::Dmr);
                for block in crate::dmr::ambe_blocks(&f.burst) {
                    self.vocode_decode(Mode::Dmr, &block, now);
                }
            }
        } else {
            let status = match kind {
                BurstKind::Header => 0x41,
                BurstKind::VoiceSync => 0x20,
                BurstKind::Voice(n) => n,
                BurstKind::Terminator => 0x42,
            };
            let mut frame = vec![0xE0, 0x25, 0x1A, status];
            frame.extend_from_slice(&f.burst);
            d.port.write(now, &frame);
        }
    }

    /// Drain decoded RX audio (20 ms blocks). A muted mode's audio (Audio
    /// tab) is dropped here, for the speaker and remote listeners alike: its
    /// calls still show, like Speaker mute for that one mode.
    pub fn take_pcm(&mut self) -> Vec<[i16; 160]> {
        let mut blocks: Vec<[i16; 160]> = self.device.as_mut().map(|d| d.pcm_out.drain(..).collect()).unwrap_or_default();
        blocks.extend(self.plugin_pcm.drain(..));
        if self.pcm_mode.is_some_and(|m| self.user.mode_mute[m.index()]) {
            blocks.clear();
        }
        blocks
    }

    /// Replace the talkgroup list after a refresh (saved in `lists.db`).
    pub fn set_talkgroups(&mut self, raw_json: &str) {
        if let Ok(list) = crate::bm_api::parse_talkgroups(raw_json) {
            self.directory.set_talkgroups(list, crate::bm_api::TALKGROUPS_URL);
        }
    }

    /// Re-read host lists, callers and talkgroups after an Update batch.
    pub fn reload_data(&mut self) {
        self.backend.reload_lists();
        self.directory = self.backend.directory();
        self.status("Lists updated");
    }

    /// Whether the BrandMeister talkgroup list should be refreshed.
    pub fn talkgroups_need_refresh(&self) -> bool {
        !self.backend.is_simulated() && crate::bm_api::talkgroups_stale(&self.store.dir)
    }

    /// Caller IDs the shell should look up (drained).
    pub fn take_lookups(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.lookup_queue)
    }

    /// Add a looked-up caller and refresh any display showing its bare ID.
    pub fn learn_subscriber(&mut self, s: Subscriber) {
        let id = s.id.to_string();
        if self.station.info == format!("ID {id}") && self.station.call == id {
            self.station.call = s.call.clone();
            self.station.name = s.name.clone();
            self.station.city = s.city.clone();
            self.station.country = s.country.clone();
        }
        if let Some(c) = self.call.as_mut().filter(|c| c.station.call == id) {
            c.station.call = s.call.clone();
            c.station.name = s.name.clone();
            c.station.city = s.city.clone();
            c.station.country = s.country.clone();
        }
        for row in self.lastheard.iter_mut().filter(|r| r.call == id) {
            row.call = s.call.clone();
            row.name = s.name.clone();
        }
        if self.tiles[Mode::Dmr.index()].last_call == id {
            self.tiles[Mode::Dmr.index()].last_call = s.call.clone();
        }
        self.calllog.name_caller(&id, &s.call, &s.name, &s.city, &s.country);
        self.directory.insert(s);
    }

    /// The speaker mute. (A muted mode's calls are not decoded at all.)
    pub fn speaker_muted(&self) -> bool {
        self.user.speaker_mute
    }

    fn aprs_log(&mut self, e: AprsEntry) {
        if self.aprs.log.len() >= 200 {
            self.aprs.log.pop_front();
        }
        if !e.outgoing {
            self.aprs.unread += 1;
        }
        self.aprs.log.push_back(e);
    }

    fn aprs_time(&self) -> String {
        format_12h(&self.clock.now_local())
    }

    fn service_aprs(&mut self, now: u64) {
        use crate::aprs::{AprsClient, AprsConnection, AprsEvent};
        if !self.cfg.dstar_aprs {
            if let Some(c) = self.aprs.conn.take() {
                c.close();
            }
            self.aprs.connecting = None;
            self.aprs.status = "APRS is off".into();
            return;
        }
        let Some((host, port)) = self.backend.aprs_server() else {
            self.aprs.status = "Simulated APRS-IS (messages are echoed back)".into();
            return;
        };
        if self.aprs.conn.is_none() {
            if let Some(rx) = &self.aprs.connecting {
                match rx.try_recv() {
                    Ok(Ok(c)) => {
                        self.aprs.conn = Some(c);
                        self.aprs.connecting = None;
                        self.aprs.status = format!("Connected to {host}, signing in…");
                    }
                    Ok(Err(e)) => {
                        self.aprs.connecting = None;
                        self.aprs.retry_at = now + 30_000;
                        self.aprs.status = format!("APRS-IS unreachable ({e}); retrying in 30 s");
                    }
                    Err(_) => {}
                }
            } else if now >= self.aprs.retry_at {
                let (tx, rx) = std::sync::mpsc::channel();
                let call = self.cfg.my_call.clone();
                let addr = format!("{host}:{port}");
                std::thread::spawn(move || {
                    let r = std::net::ToSocketAddrs::to_socket_addrs(&addr).and_then(|mut a| {
                        let a = a.next().ok_or_else(|| std::io::Error::other("no address"))?;
                        AprsConnection::connect(a, AprsClient::new(&call), std::time::Duration::from_secs(8))
                    });
                    let _ = tx.send(r);
                });
                self.aprs.connecting = Some(rx);
                self.aprs.status = format!("Connecting to {host}…");
            }
            return;
        }
        let events = match self.aprs.conn.as_mut().unwrap().poll(std::time::Duration::ZERO) {
            Ok(e) => e,
            Err(e) => {
                self.aprs.conn = None;
                self.aprs.retry_at = now + 10_000;
                self.aprs.status = format!("APRS-IS connection lost ({e}); reconnecting");
                return;
            }
        };
        for e in events {
            match e {
                AprsEvent::LoggedIn => self.aprs.status = format!("Signed in to APRS-IS as {}", crate::aprs::gateway_call(&self.cfg.my_call)),
                AprsEvent::Unverified => self.aprs.status = "APRS-IS did not verify this callsign; messages will not be accepted".into(),
                AprsEvent::Message(m) => {
                    let time = self.aprs_time();
                    self.aprs_log(AprsEntry { time, from: m.from, to: m.to, text: m.text, outgoing: false, acked: None, msgid: m.msgid });
                }
                AprsEvent::Reply { msgid, accepted, .. } => {
                    if let Some(e) = self.aprs.log.iter_mut().rev().find(|e| e.outgoing && e.msgid.as_deref() == Some(msgid.as_str())) {
                        e.acked = Some(accepted);
                    }
                }
                AprsEvent::Send(_) => {}
            }
        }
    }

    fn aprs_send(&mut self, to: &str, text: &str) -> Result<(), String> {
        let to = to.trim().to_uppercase();
        let text = crate::aprs::clean_text(text);
        if !self.cfg.dstar_aprs {
            return Err("Turn APRS on in Setup › D-STAR first.".into());
        }
        if to.is_empty() || text.is_empty() {
            return Err("Enter a recipient and a message.".into());
        }
        let from = crate::aprs::gateway_call(&self.cfg.my_call);
        let msgid = if self.backend.aprs_server().is_none() {
            // Fixture: echo the message back as an incoming reply.
            let time = self.aprs_time();
            self.aprs_log(AprsEntry { time: time.clone(), from: to.clone(), to: from.clone(), text: format!("Echo: {text}"), outgoing: false, acked: None, msgid: None });
            Some("1".to_owned())
        } else {
            let conn = self.aprs.conn.as_mut().ok_or("APRS-IS is not connected yet.")?;
            conn.send_message(&to, &text, true).map_err(|e| format!("Could not send: {e}"))?
        };
        let time = self.aprs_time();
        let echo = self.backend.aprs_server().is_none();
        let entry = AprsEntry { time, from, to: to.clone(), text, outgoing: true, acked: if echo { Some(true) } else { None }, msgid };
        // Keep outgoing before its simulated reply.
        let at = if echo { self.aprs.log.len().saturating_sub(1) } else { self.aprs.log.len() };
        self.aprs.log.insert(at, entry);
        self.user.aprs_recipients.retain(|r| r != &to);
        self.user.aprs_recipients.insert(0, to);
        self.user.aprs_recipients.truncate(10);
        self.persist_user();
        Ok(())
    }

    fn on_reflector_voice(&mut self, mode: Mode, v: crate::transport::RefVoice, now: u64) {
        use crate::transport::RefVoice;
        if matches!(v, RefVoice::End) {
            self.log_end(&ref_log_key(mode), now);
        } else {
            self.log_seen(&ref_log_key(mode), now);
        }
        match v {
            RefVoice::Header { call, dest, info } => {
                // Our own call coming back after a #PARROT call is the echo.
                let mine = call.split_whitespace().next().is_some_and(|c| c.eq_ignore_ascii_case(self.cfg.my_call.trim()));
                let dest = if mode == Mode::M17 && mine && self.parrot_wait.take().is_some() { crate::m17::PARROT.to_owned() } else { dest };
                self.cancel_announcement(Some(mode), now);
                let play = self.may_play(&Route::mode(mode), now);
                // P25 IDs are usually the operator's DMR ID and NXDN IDs are in the
                // NXDN list: show the callsign. Callsign-only modes look up the callsign.
                let (sub, by_id) = match call.parse::<u32>() {
                    Ok(id) if mode == Mode::P25 => {
                        let sub = self.directory.subscriber(id);
                        self.queue_lookup(id, sub.is_none());
                        (sub, true)
                    }
                    Ok(id) if mode == Mode::Nxdn => (self.directory.nxdn_subscriber(id), true),
                    _ => (self.caller_by_call(&call), false),
                };
                let call = match &sub {
                    Some(s) if by_id => s.call.clone(),
                    _ => call,
                };
                let base = call.split_whitespace().next().unwrap_or(&call).to_owned();
                self.tile(mode).last_call = base.clone();
                // Only a DMR ID heard as such (P25) is offered for private replies.
                let radio_id = sub.as_ref().filter(|_| by_id && mode == Mode::P25).map(|s| s.id);
                self.add_lastheard_slot(&base, sub.as_ref(), mode.label(), &dest, 0, play, Some(Route::mode(mode)), &ref_log_key(mode), radio_id);
                let station = Station {
                    call: call.clone(),
                    name: sub.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
                    city: sub.as_ref().map(|s| s.city.clone()).unwrap_or_default(),
                    country: sub.as_ref().map(|s| s.country.clone()).unwrap_or_default(),
                    info,
                    mode: mode.label().into(),
                    destination: dest.clone(),
                    ..Station::default()
                };
                if play {
                    self.ref_waiting.remove(&mode);
                    self.station = station;
                    self.last_rx = Some(now);
                    self.ber.reset();
                } else {
                    self.ref_waiting.insert(mode, station);
                }
            }
            RefVoice::Text(t) => {
                if self.activity == Activity::Rx && self.speaker.as_ref().is_some_and(|(r, _)| r.mode == mode) {
                    self.station.info = t;
                }
            }
            RefVoice::ModemHeader(h) | RefVoice::ModemVoice(h) if mode == Mode::DStar => {
                if let Some(d) = self.device.as_mut().filter(|d| !d.kind.is_ambe() && d.detected()) {
                    let kind = if h.len() == 41 { 0x10 } else { 0x11 };
                    let mut f = vec![0xE0, (h.len() + 3) as u8, kind];
                    f.extend_from_slice(&h);
                    d.port.write(now, &f);
                }
            }
            RefVoice::ModemHeader(_) | RefVoice::ModemVoice(_) => {}
            RefVoice::Frame(f) => {
                if self.ref_rx_playing(mode, now) {
                    if let (Mode::DStar, Ok(a)) = (mode, <&[u8; 9]>::try_from(f.as_slice())) {
                        self.ber.add_frames(crate::ber::ambe72_errors(a, crate::ber::DSTAR_DEPTH), crate::ber::AMBE72_PROTECTED);
                    }
                    self.vocode_decode(mode, &f, now);
                }
            }
            RefVoice::Errors { errors, bits } => {
                if self.speaker.as_ref().is_some_and(|(r, _)| r.mode == mode) {
                    self.ber.add_frames(errors, bits);
                }
            }
            RefVoice::Pcm(p) => {
                if self.ref_rx_playing(mode, now) {
                    self.pcm_mode = Some(mode);
                    let mut b = [0i16; 160];
                    for (o, v) in b.iter_mut().zip(p.iter()) {
                        *o = *v;
                    }
                    let db = self.user.gains[mode.index()].spk;
                    self.plugin_pcm.push_back(apply_gain_db(&b, db));
                }
            }
            RefVoice::Coded { codec, frame, erased } => {
                if self.ref_rx_playing(mode, now) {
                    self.pcm_mode = Some(mode);
                    self.vocode_decode_frame(codec, &frame, erased, now);
                }
            }
            // Fusion VW: IMBE, whatever this station transmits with.
            RefVoice::Imbe(f) => {
                if self.ref_rx_playing(mode, now) {
                    self.pcm_mode = Some(mode);
                    self.vocode_decode_codec(crate::plugin::codec_for_mode(Mode::P25), &f, now);
                }
            }
            RefVoice::End => {
                self.speaker_end(mode);
                self.ref_waiting.remove(&mode);
                // End of a D-STAR stream on the modem (MMDVM end-of-transmission frame).
                if mode == Mode::DStar {
                    if let Some(d) = self.device.as_mut().filter(|d| !d.kind.is_ambe() && d.detected()) {
                        d.port.write(now, &[0xE0, 0x03, 0x13]);
                    }
                }
            }
        }
    }

    /// `key` names the call while it lasts (see [`Session::log_seen`]).
    fn add_lastheard(&mut self, call: &str, sub: Option<&Subscriber>, mode: &str, dest: &str, key: &str, radio_id: Option<u32>) {
        self.add_lastheard_slot(call, sub, mode, dest, 0, true, None, key, radio_id);
    }

    #[allow(clippy::too_many_arguments)]
    fn add_lastheard_slot(
        &mut self,
        call: &str,
        sub: Option<&Subscriber>,
        mode: &str,
        dest: &str,
        slot: u8,
        played: bool,
        route: Option<Route>,
        key: &str,
        radio_id: Option<u32>,
    ) {
        if SUPPRESSED_CALLS.contains(&call) {
            return;
        }
        let t = self.clock.now_local();
        let name = sub.map(|s| s.name.clone()).unwrap_or_default();
        let path = match &route {
            Some(r) => self.route_label(r),
            None if dest.is_empty() => mode.to_owned(),
            None => format!("{mode} {dest}"),
        };
        let entry = crate::calllog::CallEntry {
            direction: "rx".into(),
            local: t.format("%Y-%m-%d %H:%M:%S").to_string(),
            utc_ms: self.clock.now_utc_ms(),
            mode: mode.into(),
            call: call.into(),
            name: name.clone(),
            city: sub.map(|s| s.city.clone()).unwrap_or_default(),
            country: sub.map(|s| s.country.clone()).unwrap_or_default(),
            radio_id,
            destination: dest.into(),
            path,
            slot,
            played,
            route: route.as_ref().and_then(|r| serde_json::to_string(r).ok()),
            ..Default::default()
        };
        let log_id = self.log_call(&entry, key);
        if self.lastheard.len() >= LASTHEARD_ROWS {
            self.lastheard.pop_front();
        }
        self.lastheard.push_back(LastheardRow {
            time: format_12h(&t),
            call: call.into(),
            name,
            mode: mode.into(),
            destination: dest.into(),
            slot,
            played,
            route,
            log_id,
        });
    }

    /// Store a call in the call log and track it until it goes quiet.
    fn log_call(&mut self, entry: &crate::calllog::CallEntry, key: &str) -> Option<i64> {
        let id = self.calllog.insert(entry).map_err(|e| self.fault(format!("Could not write the call log: {e}"))).ok()?;
        self.log_open.retain(|o| o.key != key);
        self.log_open.push(OpenCall { key: key.to_owned(), id, start: self.now, last: self.now });
        Some(id)
    }

    /// The call named `key` is still going.
    fn log_seen(&mut self, key: &str, now: u64) {
        if let Some(o) = self.log_open.iter_mut().find(|o| o.key == key) {
            o.last = now;
        }
    }

    /// The call named `key` ended now.
    fn log_end(&mut self, key: &str, now: u64) {
        self.log_seen(key, now);
        if let Some(i) = self.log_open.iter().position(|o| o.key == key) {
            let o = self.log_open.remove(i);
            self.calllog.set_duration(o.id, o.last.saturating_sub(o.start) as i64);
        }
    }

    /// Our own transmission starts: one call log row until we stop.
    fn log_transmission(&mut self, route: Option<&Route>) {
        let t = self.clock.now_local();
        let (mode, destination, path) = match route {
            Some(r) => {
                let dest = match r.mode {
                    Mode::Dmr => r.tg.to_string(),
                    m => self.ref_targets.get(&m).cloned().unwrap_or_default(),
                };
                (r.mode.label().to_owned(), dest, self.route_label(r))
            }
            None => (String::new(), String::new(), String::new()),
        };
        let entry = crate::calllog::CallEntry {
            direction: "tx".into(),
            local: t.format("%Y-%m-%d %H:%M:%S").to_string(),
            utc_ms: self.clock.now_utc_ms(),
            mode,
            call: self.cfg.my_call.trim().to_owned(),
            radio_id: (route.is_some_and(|r| r.mode == Mode::Dmr)).then_some(self.cfg.ambe_dmr_id),
            destination,
            path,
            slot: route.map(|r| r.slot).unwrap_or(0),
            played: true,
            route: route.and_then(|r| serde_json::to_string(r).ok()),
            ..Default::default()
        };
        self.log_call(&entry, TX_LOG_KEY);
    }

    /// Mark a Lastheard row (and its call log row) as played.
    fn mark_played(row: &mut LastheardRow, log: &crate::calllog::CallLog) {
        row.played = true;
        if let Some(id) = row.log_id {
            log.set_played(id);
        }
    }

    /// Give quiet calls their duration; trim the log hourly.
    fn service_call_log(&mut self, now: u64) {
        // Our own transmission is one call while we keep transmitting.
        if self.activity == Activity::Tx {
            self.log_seen(TX_LOG_KEY, now);
        }
        let quiet: Vec<String> = self.log_open.iter().filter(|o| now.saturating_sub(o.last) > LOG_QUIET_MS).map(|o| o.key.clone()).collect();
        for k in quiet {
            let last = self.log_open.iter().find(|o| o.key == k).map(|o| o.last).unwrap_or(now);
            self.log_end(&k, last);
        }
        if self.log_trimmed.is_none_or(|t| now.saturating_sub(t) >= 3_600_000) {
            self.log_trimmed = Some(now);
            self.trim_call_log();
        }
    }

    fn trim_call_log(&mut self) {
        let limit = self.cfg.call_log_limit();
        let removed = self.calllog.enforce(limit, self.clock.now_utc_ms());
        if removed > 0 {
            let open: Vec<i64> = self.log_open.iter().map(|o| o.id).collect();
            let gone = |id: &Option<i64>| id.is_some_and(|id| !open.contains(&id) && self.calllog.get(id).is_none());
            for row in self.lastheard.iter_mut() {
                if gone(&row.log_id) {
                    row.log_id = None;
                }
            }
        }
    }

    /// The operator changed their own list entries: use them from now on.
    pub fn reload_lists(&mut self) {
        self.backend.reload_lists();
    }

    /// Replace the operator's selections (settings import).
    pub fn replace_user(&mut self, u: UserSettings) {
        self.user = u;
        self.persist_user();
    }

    /// The call log, for the Data manager.
    pub fn call_log(&self) -> &crate::calllog::CallLog {
        &self.calllog
    }

    /// Search the call log (newest first): every word must match the
    /// callsign, name, mode, destination or path.
    pub fn search_call_log(&self, query: &str, limit: usize) -> Vec<crate::calllog::CallEntry> {
        self.calllog.search(query, limit.min(1_000))
    }

    fn update_activity(&mut self, now: u64) {
        let recent = |t: Option<u64>| t.is_some_and(|t| now.saturating_sub(t) < ACTIVITY_EXPIRY_MS);
        let next = if recent(self.last_rx) {
            Activity::Rx
        } else if self.tx_active(now) || self.tx.is_some() || self.ref_tx.is_some() || recent(self.last_tx) {
            Activity::Tx
        } else {
            Activity::Listening
        };
        if next == Activity::Tx && self.activity != Activity::Tx && self.rf_call.is_none() && !self.rf_dstar_active {
            let route = self.tx_route();
            self.log_transmission(route.as_ref());
            let me = self.caller_by_call(&self.cfg.my_call.clone());
            self.station = Station {
                call: self.cfg.my_call.clone(),
                name: me.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
                city: me.as_ref().map(|s| s.city.clone()).unwrap_or_default(),
                country: me.as_ref().map(|s| s.country.clone()).unwrap_or_default(),
                mode: route.as_ref().map(|r| r.mode.label().to_owned()).unwrap_or_default(),
                destination: match &route {
                    Some(r) if r.mode == Mode::Dmr && self.reply_route().is_some() => r.tg.to_string(),
                    Some(r) if r.mode == Mode::Dmr => self.user.dial_text.clone(),
                    _ => String::new(),
                },
                ..Station::default()
            };
        }
        if next == Activity::Listening && self.activity != Activity::Listening {
            self.clear_station();
        }
        self.activity = next;
    }

    fn clear_station(&mut self) {
        self.station = Station::default();
        self.ber.reset();
        self.activity = Activity::Listening;
    }

    /// Log out and release everything (Exit / window close).
    pub fn shutdown(&mut self, now: u64) {
        self.serial_off(now);
        self.plugins.stop_all(now);
        let _ = self.store.save_user(&self.user);
    }

    // ------------------------------------------------------------ settings

    /// Save Setup. While the device is on, settings used only when connecting
    /// are saved but wait for a reconnect; the rest apply at
    /// once. The outcome lists the waiting ones.
    pub fn save_config(&mut self, mut cfg: Config) -> SaveOutcome {
        cfg.normalise();
        let errors = cfg.validate();
        let mut warnings: Vec<String> = cfg.frequency_warning().into_iter().collect();
        if !errors.is_empty() {
            return SaveOutcome { saved: false, errors, warnings, reconnect: vec![] };
        }
        // New remote-access secrets: warn if weak (never block), then keep only hashes.
        use crate::security;
        if !cfg.listen_pin.is_empty() && !security::is_hashed(&cfg.listen_pin) {
            warnings.extend(security::pin_warning(&cfg.listen_pin, 4, "listen"));
            cfg.listen_pin = security::hash_secret(cfg.listen_pin.trim());
        }
        if !cfg.listen_password.is_empty() && !security::is_hashed(&cfg.listen_password) {
            let (strength, why) = security::password_strength(&cfg.listen_password, &cfg.my_call, &cfg.instance_id);
            if strength != security::Strength::Strong {
                warnings.push(format!("The listen password is {}: {}.", if strength == security::Strength::Weak { "weak" } else { "only fair" }, why.join("; ")));
            }
            cfg.listen_password = security::hash_secret(&cfg.listen_password);
        }
        if !cfg.control_pin.is_empty() && !security::is_hashed(&cfg.control_pin) {
            warnings.extend(security::pin_warning(&cfg.control_pin, 6, "control"));
            cfg.control_pin = security::hash_secret(cfg.control_pin.trim());
        }
        if !cfg.control_password.is_empty() && !security::is_hashed(&cfg.control_password) {
            let (strength, why) = security::password_strength(&cfg.control_password, &cfg.my_call, &cfg.instance_id);
            if strength != security::Strength::Strong {
                warnings.push(format!("The control password is {}: {}.", if strength == security::Strength::Weak { "weak" } else { "only fair" }, why.join("; ")));
            }
            cfg.control_password = security::hash_secret(&cfg.control_password);
        }
        if !cfg.tgif_api_token.trim().is_empty() && matches!(cfg.tgif_password.trim(), "" | "passw0rd") {
            warnings.push("A TGIF Static TG API token is set, but the TGIF hotspot password is the plain passw0rd. TGIF only answers the token on a secure sign-in: put the Hotspot Security Key from TGIF Self Care in Setup › DMR › TGIF.".into());
        }
        if cfg.control_enabled && cfg.control_auth == "pin" && cfg.control_pin_anywhere {
            warnings.push("Control by PIN alone is allowed from outside private networks: anyone who guesses the PIN can transmit from your station.".into());
        }
        if let Err(e) = self.store.save_config(&cfg) {
            return SaveOutcome { saved: false, errors: vec![format!("Could not write settings: {e}")], warnings, reconnect: vec![] };
        }
        if self.serial_on {
            // Compare with what the connection was made with, so a change undone
            // in a later save no longer waits.
            let running = self.connected_cfg.clone().unwrap_or_else(|| self.cfg.clone());
            // Compare like with like: Setup always saves normalised values.
            let mut base = running.clone();
            base.normalise();
            let waiting: Vec<String> = base.connection_changes(&cfg).into_iter().map(String::from).collect();
            let options_before = self.options_text(self.cfg.dmr_network).map(str::to_owned);
            self.cfg = running.with_connection_of(cfg);
            self.connected_cfg = Some(running);
            // Options are not a connection setting: a changed string is sent now.
            if self.options_text(self.cfg.dmr_network).map(str::to_owned) != options_before {
                self.resend_options(self.now);
            }
            self.pending_reconnect = waiting.clone();
            if waiting.is_empty() {
                self.status("Setup saved");
            } else {
                self.status(format!("Setup saved. Changes to {} take effect when you reconnect.", waiting.join(", ")));
            }
            return SaveOutcome { saved: true, errors, warnings, reconnect: waiting };
        }
        self.apply_backend(&cfg);
        self.cfg = cfg;
        self.status("Setup saved");
        SaveOutcome { saved: true, errors, warnings, reconnect: vec![] }
    }

    /// The settings as saved, which Setup shows. While connected these can
    /// differ from [`Session::config`] until a reconnect.
    pub fn saved_config(&self) -> Config {
        self.store.load_config()
    }

    /// Rebuild the backend when its kind or the simulator delay changed.
    fn apply_backend(&mut self, cfg: &Config) {
        if cfg.backend != self.cfg.backend || cfg.sim_reply_ms != self.cfg.sim_reply_ms {
            self.backend = backend_for(cfg, &self.store.dir, &self.store.settings_path());
            self.directory = self.backend.directory();
        }
    }

    /// Disconnect everything and connect again with the saved settings, then
    /// turn the same modes back on and relink what was linked.
    fn reconnect(&mut self, now: u64) -> Result<(), String> {
        if !self.serial_on {
            return Err("The device is off: the new settings apply when you turn it on.".into());
        }
        let restore = Restore {
            modes: self.modes.clone(),
            selected: self.selected_mode,
            links: self.reflectors.keys().filter_map(|m| self.ref_targets.get(m).map(|t| (*m, t.clone()))).collect(),
            dmr_linked: self.dmr.is_some() && self.cfg.dmr_network.uses_link_controls(),
        };
        self.serial_off(now);
        // The callsign may have changed: sign in to APRS-IS again.
        if let Some(c) = self.aprs.conn.take() {
            c.close();
        }
        let saved = self.store.load_config();
        self.apply_backend(&saved);
        self.serial_on_(now)?;
        self.restore = Some(restore);
        self.status("Reconnecting with the new settings…");
        Ok(())
    }

    /// After a reconnect: the modes, links and selection from before.
    fn apply_restore(&mut self, now: u64) {
        let Some(r) = self.restore.take() else { return };
        for m in &r.modes {
            if self.mode_supported(*m) && !self.tiles[m.index()].on {
                let _ = self.enable_protocol(*m, now);
            }
        }
        if r.dmr_linked && self.tiles[Mode::Dmr.index()].on && self.dmr.is_none() {
            let _ = self.connect_dmr(now);
        }
        for (m, target) in &r.links {
            // Skip a link that is already open to the same target.
            let same = self.reflectors.contains_key(m) && self.ref_targets.get(m) == Some(target);
            if self.tiles[m.index()].on && !same {
                let _ = self.open_reflector(*m, target, now);
            }
        }
        // Turning the modes back on selected each in turn: put the operator's choice back.
        if let Some(m) = r.selected.filter(|m| self.tiles[m.index()].on) {
            self.select_mode(Some(m), now);
        }
    }

    pub fn search_talkgroups(&self, filter: &str) -> Vec<Talkgroup> {
        self.directory.search_talkgroups(filter)
    }

    /// A talkgroup's name from the downloaded lists ("" if unknown).
    pub fn talkgroup_name(&self, id: u32) -> String {
        self.directory.talkgroup_name(id).unwrap_or_default().to_owned()
    }

    pub fn search_stations(&self, prefix: &str) -> Vec<Subscriber> {
        self.directory.search_stations(prefix)
    }

    // ------------------------------------------------------------ snapshot

    fn link_panel(&self) -> LinkPanel {
        let hidden = LinkPanel {
            visible: false,
            families: vec![],
            family_labels: vec![],
            family_groups: vec![],
            family: String::new(),
            show_reflector: true,
            reflectors: vec![],
            reflector: String::new(),
            modules: vec![],
            module: String::new(),
            can_link: false,
            free_text: false,
            reflector_info: String::new(),
            to: String::new(),
        };
        let Some(mode) = self.selected_mode else { return hidden };
        let on = self.tiles[mode.index()].on;
        match mode {
            Mode::Dmr => {
                // The network and server are picked in the DMR tile
                // (`dmr_picker`); the bar keeps only the
                // reflector and module of XLX, URF and Vexillum.
                let net = self.cfg.dmr_network;
                if !net.is_reflector() {
                    return hidden;
                }
                let current = self.dmr_selection();
                let hosts = self.dmr_servers(net);
                let modules: Vec<String> = match hosts.iter().find(|h| h.name == current) {
                    Some(h) if !h.modules.is_empty() => h.modules.chars().map(String::from).collect(),
                    _ => ('A'..='Z').map(String::from).collect(),
                };
                let names = hosts.into_iter().map(|h| h.name).collect();
                LinkPanel {
                    visible: true,
                    families: vec![],
                    family_labels: vec![],
                    family_groups: vec![],
                    family: net.key().into(),
                    show_reflector: true,
                    reflectors: with_current(names, &current),
                    reflector: current,
                    module: self.dmr_reflector_module().map(String::from).unwrap_or_default(),
                    modules,
                    can_link: on,
                    free_text: false,
                    reflector_info: String::new(),
                    to: String::new(),
                }
            }
            Mode::DStar => {
                let mut fams: Vec<DStarFamily> = DStarFamily::ENGLISH.to_vec();
                if self.cfg.language == "Japanese" {
                    fams.push(DStarFamily::JPN);
                }
                let fam = if fams.contains(&self.user.dstar_family) { self.user.dstar_family } else { DStarFamily::REF };
                let key = format!("{fam:?}");
                let c = self.user.dstar_choice(fam);
                LinkPanel {
                    family_labels: vec![],
                    family_groups: vec![],
                    show_reflector: true,
                    visible: true,
                    families: fams.iter().map(|f| format!("{f:?}")).collect(),
                    family: key.clone(),
                    reflectors: with_current(
                        match fam {
                            DStarFamily::URF => self.urf_names(Mode::DStar),
                            DStarFamily::VEX => self.vex_names(Mode::DStar),
                            _ => self.backend.reflectors(&key),
                        },
                        &c.name,
                    ),
                    modules: match fam {
                        DStarFamily::URF => self.urf_modules(Mode::DStar, &c.name),
                        DStarFamily::VEX => self.vex_modules(Mode::DStar, &c.name),
                        _ => ('A'..='Z').map(String::from).collect(),
                    },
                    reflector: c.name,
                    module: c.module,
                    can_link: on,
                    free_text: false,
                    reflector_info: String::new(),
                    to: String::new(),
                }
            }
            Mode::Fusion => {
                let fam = self.user.fusion_family;
                let (key, current, modules, module) = match fam {
                    FusionFamily::YSF => ("YSF", self.user.ysf.clone(), vec![], String::new()),
                    FusionFamily::FCS => (
                        "FCS",
                        self.user.fcs.name.clone(),
                        (0..100).map(|n| format!("{n:02}")).collect(),
                        self.user.fcs.module.clone(),
                    ),
                    FusionFamily::XLX => ("XLXYSF", self.user.xlx_ysf.clone(), vec![], String::new()),
                    FusionFamily::URF => ("URF", self.urf_choice(Mode::Fusion).name, vec![], String::new()),
                    FusionFamily::VEX => ("VEX", self.vex_choice(Mode::Fusion).name, vec![], String::new()),
                };
                LinkPanel {
                    visible: true,
                    family_labels: vec![],
                    family_groups: vec![],
                    show_reflector: true,
                    families: vec!["YSF".into(), "FCS".into(), "XLX".into(), "URF".into(), "VEX".into()],
                    family: format!("{fam:?}"),
                    reflectors: with_current(
                        match fam {
                            FusionFamily::URF => self.urf_names(Mode::Fusion),
                            FusionFamily::VEX => self.vex_names(Mode::Fusion),
                            _ => self.backend.reflectors(key),
                        },
                        &current,
                    ),
                    reflector: current,
                    modules,
                    module,
                    can_link: on,
                    free_text: false,
                    reflector_info: String::new(),
                    to: String::new(),
                }
            }
            m @ (Mode::Nxdn | Mode::P25 | Mode::M17) if self.uses_vex(m) => {
                let c = self.vex_choice(m);
                LinkPanel {
                    family_labels: vec![],
                    family_groups: vec![],
                    show_reflector: true,
                    visible: true,
                    families: vec![m.key().into(), "URF".into(), "VEX".into()],
                    family: "VEX".into(),
                    reflectors: with_current(self.vex_names(m), &c.name),
                    modules: if m == Mode::M17 { self.vex_modules(m, &c.name) } else { vec![] },
                    module: if m == Mode::M17 { c.module.clone() } else { String::new() },
                    reflector: c.name,
                    can_link: on,
                    free_text: false,
                    reflector_info: String::new(),
                    to: String::new(),
                }
            }
            Mode::Analog => {
                if self.user.analog_family == "VAFM" {
                    LinkPanel {
                        visible: true,
                        families: vec!["ASL".into(), "VAFM".into()],
                        family_labels: vec!["AllStarLink".into(), "VAFM".into()],
                        family_groups: vec![],
                        family: "VAFM".into(),
                        show_reflector: true,
                        reflectors: with_current(self.vafm_names(), &self.user.vafm_server),
                        reflector: self.user.vafm_server.clone(),
                        modules: vec![],
                        module: String::new(),
                        can_link: on,
                        free_text: false,
                        reflector_info: String::new(),
                        to: String::new(),
                    }
                } else {
                    LinkPanel {
                        visible: true,
                        families: vec!["ASL".into(), "VAFM".into()],
                        family_labels: vec!["AllStarLink".into(), "VAFM".into()],
                        family_groups: vec![],
                        family: "ASL".into(),
                        show_reflector: true,
                        reflectors: with_current(self.user.asl_recent.clone(), &self.user.asl_node),
                        reflector: self.user.asl_node.clone(),
                        modules: vec![],
                        module: String::new(),
                        can_link: on,
                        free_text: true,
                        reflector_info: self.asl_node_info(&self.user.asl_node),
                        to: String::new(),
                    }
                }
            }
            m @ (Mode::Nxdn | Mode::P25 | Mode::M17) if self.uses_urf(m) => {
                let c = self.urf_choice(m);
                LinkPanel {
                    family_labels: vec![],
                    family_groups: vec![],
                    show_reflector: true,
                    visible: true,
                    families: vec![m.key().into(), "URF".into(), "VEX".into()],
                    family: "URF".into(),
                    reflectors: with_current(self.urf_names(m), &c.name),
                    // urfd links NXDN and P25 to a module of its own choosing.
                    modules: if m == Mode::M17 { self.urf_modules(m, &c.name) } else { vec![] },
                    module: if m == Mode::M17 { c.module.clone() } else { String::new() },
                    reflector: c.name,
                    can_link: on,
                    free_text: false,
                    reflector_info: String::new(),
                    to: String::new(),
                }
            }
            Mode::Nxdn => LinkPanel {
                family_labels: vec![],
                family_groups: vec![],
                show_reflector: true,
                visible: true,
                families: vec!["NXDN".into(), "URF".into(), "VEX".into()],
                family: "NXDN".into(),
                reflectors: with_current(self.backend.reflectors("NXDN"), &self.user.nxdn),
                reflector: self.user.nxdn.clone(),
                modules: vec![],
                module: String::new(),
                can_link: on,
                free_text: false,
                reflector_info: String::new(),
                to: String::new(),
            },
            Mode::P25 => LinkPanel {
                family_labels: vec![],
                family_groups: vec![],
                show_reflector: true,
                visible: true,
                families: vec!["P25".into(), "URF".into(), "VEX".into()],
                family: "P25".into(),
                reflectors: with_current(self.backend.reflectors("P25"), &self.user.p25),
                reflector: self.user.p25.clone(),
                modules: vec![],
                module: String::new(),
                can_link: on,
                free_text: false,
                reflector_info: String::new(),
                to: String::new(),
            },
            Mode::M17 => LinkPanel {
                family_labels: vec![],
                family_groups: vec![],
                show_reflector: true,
                visible: true,
                families: vec!["M17".into(), "URF".into(), "VEX".into()],
                family: "M17".into(),
                reflectors: with_current(self.backend.reflectors("M17"), &self.user.m17.name),
                reflector: self.user.m17.name.clone(),
                // The reflector's unencrypted modules, A–Z when the list gives none.
                modules: match self.backend.reflector_modules("M17", &self.user.m17.name) {
                    m if m.is_empty() => ('A'..='Z').map(String::from).collect(),
                    m => m.chars().map(String::from).collect(),
                },
                module: self.user.m17.module.clone(),
                can_link: on,
                free_text: false,
                reflector_info: String::new(),
                to: String::new(),
            },
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let dev = self.device.as_ref();
        let dmr_linked = self.tiles[Mode::Dmr.index()].state == LinkState::Linked;
        let ambe = dev.is_some_and(|d| d.kind.is_ambe() && d.detected());
        let dial: Option<u32> = self.user.dial_text.parse().ok();
        let tx_timer = if self.ptt {
            let s = self.now.saturating_sub(self.ptt_since) / 1000;
            format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
        } else {
            String::new()
        };
        let tx_remaining_s = self.ptt.then(|| {
            let limit = self.cfg.ptt_limit_minutes as u64 * 60_000;
            (limit.saturating_sub(self.now.saturating_sub(self.ptt_since)).div_ceil(1000)) as u32
        });
        Snapshot {
            version: VERSION,
            simulated: self.backend.is_simulated(),
            callsign: self.cfg.my_call.clone(),
            device_kind: self.cfg.device,
            device_label: self.cfg.device.label(),
            device_endpoint: dev.map(|d| d.port.endpoint()).unwrap_or_default(),
            hardware_problem: self.hardware_problem.clone().unwrap_or_default(),
            pending_reconnect: self.pending_reconnect.clone(),
            serial_on: self.serial_on,
            device_detected: self.device_detected(),
            firmware: dev.and_then(|d| d.identity.clone()).unwrap_or_else(|| "Not detected".into()),
            firmware_detail: dev.and_then(|d| d.firmware.clone()).unwrap_or_default(),
            // Profile acknowledgements come only from a hardware AMBE chip.
            codecs: if ambe && dev.is_some_and(|d| d.kind.is_hardware_vocoder()) {
                [Profile::DStar, Profile::Dmr, Profile::FusionNxdn]
                    .into_iter()
                    .map(|p| CodecSupport {
                        profile: p,
                        label: codec_label(p),
                        accepted: dev.and_then(|d| d.codecs.get(&profile_key(p)).copied()),
                    })
                    .collect()
            } else {
                vec![]
            },
            vocoders: self.mode_vocoders(),
            general_status: self.general_status.clone(),
            general_fault: self.general_fault,
            tiles: self.tiles.clone(),
            modes: self.modes.clone(),
            selected_mode: self.selected_mode,
            mode_select_enabled: !self.modes.is_empty(),
            link: {
                let mut p = self.link_panel();
                if p.family_labels.is_empty() {
                    p.family_labels = p.families.clone();
                }
                if p.family_groups.len() != p.families.len() {
                    p.family_groups = vec![String::new(); p.families.len()];
                }
                // M17 links (native and URF) carry a destination.
                if self.selected_mode == Some(Mode::M17) && matches!(p.family.as_str(), "M17" | "URF") {
                    p.to = self.m17_to.clone();
                }
                // The chosen reflector's name, place and twins (list service).
                if let Some(mode) = self.selected_mode.filter(|m| *m != Mode::Analog && p.show_reflector && p.reflector_info.is_empty()) {
                    p.reflector_info = self.backend.reflector_info(mode, &p.family, &p.reflector, p.module.chars().next());
                }
                p
            },
            activity: self.activity,
            rx_level: if self.activity == Activity::Rx { 100 } else { 0 },
            tx_level: if self.activity == Activity::Tx { ((self.cfg.power & 0x7F) * 100 / 127) as u8 } else { 0 },
            ber: self.ber.text(),
            ber_percent: self.ber.percent(),
            ber_source: if self.ber.hotspot.bits > 0 { "hotspot" } else if self.ber.frames.bits > 0 { "frames" } else { "" },
            station: self.station.clone(),
            frequency: if self.cfg.device == DeviceKind::Radio {
                format_frequency(self.cfg.frequency_hz())
            } else {
                String::new()
            },
            master: if dmr_linked { self.dmr.as_ref().map(|d| d.label.clone()).unwrap_or_default() } else { String::new() },
            dmr_picker: self.dmr_picker(),
            dmr_network: self.cfg.dmr_network,
            dmr_network_label: self.cfg.dmr_network.label(),
            tx_note: match self.selected_mode {
                Some(m) if self.user.mode_mute[m.index()] => self.mute_tx_problem(m).unwrap_or_default(),
                _ if self.speaker_tx_problem().is_some() => self.speaker_tx_problem().unwrap_or_default(),
                Some(Mode::Fusion) => self.fusion_tx_problem().unwrap_or_default(),
                _ => String::new(),
            },
            tx_warning: self.os_audio_warnings().into_iter().chain(Some(self.tx_warning(dial)).filter(|w| !w.is_empty())).collect::<Vec<_>>().join("\n"),
            dial_text: self.user.dial_text.clone(),
            dial_history: self.user.dial_history.clone(),
            dial_name: dial.and_then(|d| self.directory.talkgroup_name(d)).unwrap_or_default().to_owned(),
            call_type: self.user.call_type,
            tx_slot: self.tx_slot(),
            tx_slot_choice: self.user.tx_slot,
            dual_slot: self.dual_slot(),
            rx_slots: self.user.rx_slots,
            rx_slot: self.call.as_ref().filter(|_| self.activity == Activity::Rx).map(|c| c.slot),
            unlinking: self.scripted_tx.is_some(),
            bm_api_key: !self.cfg.bm_api_key.trim().is_empty(),
            plugins: self.plugins_view(),
            bm_talkgroup: self.user.bm_talkgroup.clone(),
            dial_enabled: ambe,
            ptt: self.ptt,
            ptt_enabled: self.ptt_allowed(),
            mic_level: self.mic_level,
            transmitting: self.tx.is_some() || self.ref_tx.is_some(),
            tx_timer,
            tx_remaining_s,
            noise_cancellation: self.cfg.noise_reduction != "off",
            noise_level: self.cfg.noise_reduction.clone(),
            gains: Mode::ALL
                .into_iter()
                .map(|m| GainRow {
                    mode: m,
                    label: m.label(),
                    mic: self.user.gains[m.index()].mic,
                    spk: self.user.gains[m.index()].spk,
                    mute: self.user.mode_mute[m.index()],
                })
                .collect(),
            vox_enabled: self.user.vox_enabled,
            vox_threshold: self.user.vox_threshold,
            vox_hang_ms: self.user.vox_hang_ms,
            speaker_mute: self.user.speaker_mute,
            ambe_controls_enabled: ambe,
            lastheard: self.lastheard.iter().cloned().collect(),
            reply: self.reply_view(),
            menus_enabled: !self.serial_on,
            aprs_enabled: self.cfg.dstar_aprs,
            aprs_status: self.aprs.status.clone(),
            aprs_log: self.aprs.log.iter().cloned().collect(),
            aprs_unread: self.aprs.unread,
            aprs_recipients: self.user.aprs_recipients.clone(),
            rxtx_colors: self.cfg.rxtx_colors,
            invert_rxtx_colors: self.cfg.invert_rxtx_colors,
            always_on_top: self.cfg.always_on_top,
        }
    }
}

/// The callsign without module letter or suffix: "JQ3AAL D" → "JQ3AAL",
/// "VK2ABC /9000" → "VK2ABC", "VK2ABC-HS" → "VK2ABC", "vk2abc/p" → "VK2ABC".
fn base_callsign(call: &str) -> String {
    call.trim().chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_uppercase()
}

fn codec_label(p: Profile) -> &'static str {
    match p {
        Profile::DStar => "D-STAR",
        Profile::Dmr => "DMR",
        Profile::FusionNxdn => "Fusion/NXDN",
    }
}

fn with_current(mut list: Vec<String>, current: &str) -> Vec<String> {
    if !current.is_empty() && !list.iter().any(|x| x == current) {
        list.insert(0, current.to_owned());
    }
    list
}

/// Modes whose codec only a plugin provides (no AMBE hardware does it).
fn plugin_only(mode: Mode) -> bool {
    matches!(mode, Mode::P25 | Mode::M17)
}

fn plugin_missing_text(mode: Mode) -> Option<&'static str> {
    match mode {
        Mode::P25 => Some("IMBE plugin missing: install it to use P25"),
        Mode::M17 => Some("Codec2 plugin missing: install it to use M17"),
        _ => None,
    }
}

fn off_text(mode: Mode) -> &'static str {
    match mode {
        Mode::Dmr => "Not connected",
        _ => "Not linked",
    }
}

/// D-STAR link command: identifier padded to six, module, `L`.
pub fn dstar_link_command(name: &str, module: &str) -> String {
    format!("{:<6}{}L", name.trim(), module)
}

/// D-STAR unlink command: seven spaces and `U`.
pub const DSTAR_UNLINK_COMMAND: &str = "       U";

/// Scale a 20 ms block by `db` decibels, saturating. Used for audio a plugin
/// vocodes (the AMBE chip applies its own gains).
fn apply_gain_db(block: &[i16; 160], db: i8) -> [i16; 160] {
    if db == 0 {
        return *block;
    }
    let k = 10f32.powf(db as f32 / 20.0);
    block.map(|x| (x as f32 * k).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16)
}

#[cfg(test)]
mod tests {

    #[test]
    fn base_callsign_drops_module_and_suffixes() {
        for (raw, base) in [("JQ3AAL D", "JQ3AAL"), ("VK2ABC /9000", "VK2ABC"), ("VK2ABC-HS", "VK2ABC"), (" vk2abc/p", "VK2ABC"), ("", "")] {
            assert_eq!(super::base_callsign(raw), base, "{raw:?}");
        }
    }
    use super::*;

    #[test]
    fn software_gain_in_db() {
        let b = [1000i16; 160];
        assert_eq!(apply_gain_db(&b, 0)[0], 1000);
        assert_eq!(apply_gain_db(&b, 6)[0], 1995);
        assert_eq!(apply_gain_db(&b, -6)[0], 501);
        assert_eq!(apply_gain_db(&[30000; 160], 6)[0], i16::MAX);
        assert_eq!(apply_gain_db(&[-30000; 160], 6)[0], i16::MIN);
    }

    #[test]
    fn dstar_commands() {
        assert_eq!(dstar_link_command("REF1", "C"), "REF1  CL");
        assert_eq!(dstar_link_command("DCS600", "A"), "DCS600AL");
        assert_eq!(DSTAR_UNLINK_COMMAND.len(), 8);
    }

    #[test]
    fn twelve_hour_time() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 11, 23).unwrap().and_hms_opt(14, 5, 9).unwrap();
        assert_eq!(format_12h(&t), "2:05 PM");
        let t = t.with_hour(0).unwrap();
        assert_eq!(format_12h(&t), "12:05 AM");
    }
}
