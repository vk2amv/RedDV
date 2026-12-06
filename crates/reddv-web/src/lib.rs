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

//! RedDV remote access server (docs/REMOTE-CONTROL.md and
//! docs/REMOTE-API.md).
//!
//! One port, plain or TLS, IPv4 and IPv6. Everything sits under the
//! station's base path at `/listen/` and `/control/`, so a reverse
//! proxy can gate the levels separately. Each level has a WebSocket and a
//! plain-HTTP fallback (server-sent events, a streaming audio download and
//! posted client messages). Every connection is served by its own thread.

mod access;
mod attest;
mod auth;
mod conn;
mod control;
mod enrol;
mod http;
mod pages;
mod session;
mod sha1;
mod tls;
mod ws;

pub use access::{parse_list, Access, IpNet};
pub use control::ControllerInfo;
pub use tls::{certified_key, fingerprint, TlsMaterial};

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// The remote API's major version (docs/REMOTE-API.md).
pub const API_VERSION: u32 = 1;
/// Samples in one audio frame (20 ms at 8 kHz).
pub const PCM_FRAME_SAMPLES: usize = 160;
/// Samples in one microphone frame (20 ms at 16 kHz).
/// Audio frame kinds (docs/REMOTE-API.md section 6): received audio, the
/// station's own transmission (station → client), microphone (client → station).
pub const KIND_RX: u8 = 1;
pub const KIND_OWN_TX: u8 = 3;

/// No received audio for this long marks a pause in the station's audio.
pub const AUDIO_PAUSE: std::time::Duration = std::time::Duration::from_millis(200);
/// How far the received-audio sequence skips after a pause (10 or more: a
/// client never fills that as lost frames).
pub const AUDIO_PAUSE_SKIP: u16 = 16;
pub const MIC_FRAME_SAMPLES: usize = 320;
/// Audio frame codec byte (docs/REMOTE-API.md section 6).
pub const CODEC_PCM: u8 = 0;
pub const CODEC_OPUS: u8 = 1;
/// Received audio in Opus: narrowband speech from a vocoder needs little.
const OPUS_RX_BITRATE: i32 = 16_000;

/// How a level signs people in. Listen: open, PIN, password or devices.
/// Control: PIN, password, device, or device and PIN or password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    Open,
    Pin,
    Password,
    /// Registered devices only (listen).
    Devices,
    /// A registered device alone (control).
    Device,
    DevicePin,
    DevicePassword,
}

impl AuthMode {
    pub fn parse(s: &str) -> AuthMode {
        match s {
            "pin" => AuthMode::Pin,
            "password" => AuthMode::Password,
            "devices" => AuthMode::Devices,
            "device" => AuthMode::Device,
            "device+pin" => AuthMode::DevicePin,
            "device+password" => AuthMode::DevicePassword,
            _ => AuthMode::Open,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            AuthMode::Open => "open",
            AuthMode::Pin => "pin",
            AuthMode::Password => "password",
            AuthMode::Devices => "devices",
            AuthMode::Device => "device",
            AuthMode::DevicePin => "device+pin",
            AuthMode::DevicePassword => "device+password",
        }
    }
    pub fn needs_device(self) -> bool {
        matches!(self, AuthMode::Devices | AuthMode::Device | AuthMode::DevicePin | AuthMode::DevicePassword)
    }
    pub fn needs_pin(self) -> bool {
        matches!(self, AuthMode::Pin | AuthMode::DevicePin)
    }
    pub fn needs_password(self) -> bool {
        matches!(self, AuthMode::Password | AuthMode::DevicePassword)
    }
}

/// One level's sign-in settings.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelAuth {
    pub mode: AuthMode,
    /// Hashes from `reddv_core::security::hash_secret` (empty: not set).
    pub pin_hash: String,
    pub password_hash: String,
    /// Authenticator secret (base32) for password sign-in; empty: off.
    pub totp_secret: String,
    /// Listen: allow an open level from outside private networks.
    /// Control: allow a PIN alone from outside private networks.
    pub open_anywhere: bool,
    /// Idle timeout in minutes; 0: off.
    pub idle_minutes: u32,
}

/// Everything the server needs from Setup.
#[derive(Debug, Clone)]
pub struct RemoteConfig {
    pub port: u16,
    /// `None`: plain HTTP (behind a TLS proxy).
    pub tls: Option<TlsMaterial>,
    pub access: Access,
    pub trusted_proxies: Vec<IpNet>,
    /// The path the station is served under behind a proxy (`""` or `/reddv`).
    pub base_path: String,
    pub listen: LevelAuth,
    pub control: LevelAuth,
    /// Remote control allowed at all.
    pub control_enabled: bool,
    /// Control's username (8 digits).
    pub instance_id: String,
    /// The PTT time limit, seconds.
    pub ptt_limit_s: u32,
    /// App devices must be attested and need the phone unlocked to control.
    pub app_unlock: bool,
    /// Attestation roots trusted besides Google's (SubjectPublicKeyInfo DER):
    /// for tests and development only; empty in RedDV.
    pub extra_attestation_roots: Vec<Vec<u8>>,
    /// `settings.db`, which holds devices, remembered sign-ins and the security log.
    pub settings: PathBuf,
    pub buffer_ms: u32,
    pub station: String,
    pub version: String,
}

/// REMOTE-CONSOLE-UI.md section 5: "Signed out after 30 minutes idle."
pub(crate) fn idle_message(minutes: i64) -> String {
    format!("Signed out after {minutes} minute{} idle.", if minutes == 1 { "" } else { "s" })
}

/// What the server asks of the application.
pub trait RemoteHost: Send + Sync {
    /// The call log search for `searchCalls`, as a JSON array of call entries.
    fn search_calls(&self, query: &str) -> String;
    /// Carry out something the controller asked for.
    fn control(&self, _msg: ControlMsg) -> Result<(), ControlError> {
        Err(ControlError::new("unavailable", "This station cannot be controlled."))
    }
    /// One 20 ms frame of the controller's microphone, 16 kHz (320 samples,
    /// already decoded from Opus), only while its PTT is on. `buffer_ms`: the
    /// smoothing buffer for this session (the station's, or raised by the client).
    fn mic(&self, _samples: &[i16], _buffer_ms: u32) {}
    /// A Talkgroups panel request (`TG_COMMANDS`): carried out through the
    /// network's API (BrandMeister, TGIF) or the session, then the panel is
    /// fetched once. Blocking (web requests): the server calls it on a thread
    /// of its own. Returns `{panel, message}` (REMOTE-API.md section 5a).
    fn talkgroups(&self, _cmd: &serde_json::Value) -> Result<serde_json::Value, ControlError> {
        Err(ControlError::new("unavailable", "This station cannot manage talkgroups."))
    }
}

/// Talkgroups panel requests (REMOTE-API.md section 5a): answered later, from
/// a thread, because they can wait on BrandMeister's or TGIF's servers.
/// `tgRefresh` is allowed at the listen level (the panel read-only).
pub const TG_COMMANDS: [&str; 5] = ["tgRefresh", "tgLink", "tgUnlink", "tgDropAll", "tgStopCall"];

/// What a controller asks for (docs/REMOTE-API.md sections 4 and 5).
#[derive(Debug, Clone, PartialEq)]
pub enum ControlMsg {
    /// A console command (already checked against the allowed list): the
    /// JSON object with its `type`.
    Command(serde_json::Value),
    Ptt(bool),
    Reply(bool),
    /// Reply on a Lastheard row: the `Route` object.
    ReplyTo(serde_json::Value),
}

/// Why the station refused: an error code of section 10 and a sentence.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlError {
    pub code: String,
    pub message: String,
}

impl ControlError {
    pub fn new(code: &str, message: &str) -> ControlError {
        ControlError { code: code.into(), message: message.into() }
    }
}

/// Commands a controller may send (docs/REMOTE-API.md section 5).
pub const REMOTE_COMMANDS: [&str; 22] = [
    "setSerial",
    "setProtocol",
    "selectMode",
    "selectDmrNetwork",
    "selectDmrServer",
    "selectDStarFamily",
    "selectFusionFamily",
    "selectModeFamily",
    "selectReflector",
    "selectModule",
    "setM17Destination",
    "link",
    "unlink",
    "setDial",
    "dialLastHeard",
    "setCallType",
    "setTxSlot",
    "setRxSlots",
    "resetQso",
    "setModeMute",
    "setNoiseLevel",
    "update",
];

/// One connected session, for the station's display.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub level: String,
    pub device: String,
    pub address: String,
    /// `websocket` or `http`.
    pub mode: String,
}

/// A device asking to be remembered (approve at the station).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRequest {
    pub id: String,
    pub name: String,
    pub level: String,
    pub address: String,
    pub created_ms: i64,
}

pub(crate) struct Shared {
    pub cfg: RwLock<RemoteConfig>,
    pub tls: Option<(Arc<tls::Resolver>, Arc<rustls::ServerConfig>)>,
    pub host: Arc<dyn RemoteHost>,
    pub stop: AtomicBool,
    pub sessions: session::Registry,
    /// The latest whole console state (JSON).
    pub state: RwLock<Arc<str>>,
    pub audio_seq: AtomicU16,
    /// When the last received-audio frame went out: after a pause the
    /// sequence skips ahead (see `broadcast_audio`).
    pub audio_last: Mutex<Option<std::time::Instant>>,
    pub guard: auth::Guard,
    pub requests: Mutex<Vec<auth::Request>>,
    /// The authenticator step last used, per level (each code works once).
    pub totp_last: Mutex<[Option<u64>; 2]>,
    pub untrusted_proxy: Mutex<Option<IpAddr>>,
    /// A BrandMeister command is running (one at a time).
    pub tg_busy: Arc<AtomicBool>,
    /// When each refused address was last written to the Security log.
    pub denied_logged: Mutex<std::collections::HashMap<IpAddr, std::time::Instant>>,
    pub control: control::ControlState,
    /// One Opus encoder for received audio: every Opus session gets the same packets.
    pub opus_rx: Mutex<Option<opus::Encoder>>,
    /// *Add phone* codes and sign-in challenges.
    pub enrol: enrol::EnrolState,
    /// Google's revoked attestation keys.
    pub revocations: attest::Revocations,
}

impl Shared {
    pub fn config(&self) -> RemoteConfig {
        self.cfg.read().map(|c| c.clone()).expect("config lock")
    }
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// A running remote access server. Dropping it stops everything.
pub struct RemoteServer {
    shared: Arc<Shared>,
    port: u16,
    local_only: bool,
    threads: Vec<JoinHandle<()>>,
}

impl RemoteServer {
    /// Listen on `cfg.port` (0 picks a free port): on loopback only for
    /// [`Access::ThisPc`], otherwise on every interface, IPv4 and IPv6.
    pub fn start(cfg: RemoteConfig, host: Arc<dyn RemoteHost>) -> io::Result<RemoteServer> {
        let local_only = cfg.access.local_only();
        let (v6, v4) = if local_only {
            (IpAddr::V6(Ipv6Addr::LOCALHOST), IpAddr::V4(Ipv4Addr::LOCALHOST))
        } else {
            (IpAddr::V6(Ipv6Addr::UNSPECIFIED), IpAddr::V4(Ipv4Addr::UNSPECIFIED))
        };
        let tls = match &cfg.tls {
            Some(m) => {
                let key = tls::certified_key(m).map_err(io::Error::other)?;
                let r = Arc::new(tls::Resolver::new(key));
                Some((r.clone(), tls::server_config(r)))
            }
            None => None,
        };
        let listeners = bind_both(v6, v4, cfg.port)?;
        let port = listeners[0].local_addr()?.port();
        let shared = Arc::new(Shared {
            cfg: RwLock::new(cfg),
            tls,
            host,
            stop: AtomicBool::new(false),
            sessions: session::Registry::default(),
            state: RwLock::new(Arc::from("{}")),
            audio_seq: AtomicU16::new(0),
            audio_last: Mutex::new(None),
            guard: auth::Guard::default(),
            requests: Mutex::new(Vec::new()),
            totp_last: Mutex::new([None, None]),
            untrusted_proxy: Mutex::new(None),
            tg_busy: Arc::new(AtomicBool::new(false)),
            denied_logged: Mutex::new(std::collections::HashMap::new()),
            control: control::ControlState::default(),
            opus_rx: Mutex::new(None),
            enrol: enrol::EnrolState::default(),
            revocations: attest::Revocations::default(),
        });
        let mut threads = Vec::new();
        {
            let sh = shared.clone();
            threads.push(thread::Builder::new().name("reddv-remote-watch".into()).spawn(move || control::watchdog(sh))?);
        }
        for l in listeners {
            l.set_nonblocking(true)?;
            let sh = shared.clone();
            threads.push(thread::Builder::new().name("reddv-remote".into()).spawn(move || accept_loop(l, sh))?);
        }
        Ok(RemoteServer { shared, port, local_only, threads })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn config(&self) -> RemoteConfig {
        self.shared.config()
    }

    /// Whether `new` needs the server restarted (port, TLS on or off, or
    /// listening widened or narrowed); otherwise [`update`](Self::update) applies it live.
    pub fn needs_restart(&self, new: &RemoteConfig) -> bool {
        (new.port != self.port && new.port != 0) || new.tls.is_some() != self.shared.tls.is_some() || new.access.local_only() != self.local_only
    }

    /// Apply new settings. Changing a level's sign-in signs it out (control
    /// also on a new Instance ID or when turned off, and forgets remembered
    /// sign-ins).
    pub fn update(&self, cfg: RemoteConfig) {
        let old = self.shared.config();
        let changed = |a: &LevelAuth, b: &LevelAuth| a.mode != b.mode || a.pin_hash != b.pin_hash || a.password_hash != b.password_hash || a.totp_secret != b.totp_secret;
        let signed_out = changed(&old.listen, &cfg.listen);
        let control_out = changed(&old.control, &cfg.control) || old.instance_id != cfg.instance_id || (old.control_enabled && !cfg.control_enabled);
        if let Some(m) = cfg.tls.as_ref().filter(|m| Some(*m) != old.tls.as_ref()) {
            let _ = self.set_tls(m);
        }
        if let Ok(mut c) = self.shared.cfg.write() {
            *c = cfg;
        }
        if signed_out {
            self.sign_out("listen");
        }
        if control_out {
            self.sign_out("control");
        }
    }

    /// Swap the certificate: new connections use it, open ones carry on.
    pub fn set_tls(&self, m: &TlsMaterial) -> Result<(), String> {
        let Some((r, _)) = &self.shared.tls else { return Err("This server runs plain HTTP.".into()) };
        r.swap(tls::certified_key(m)?);
        if let Ok(mut c) = self.shared.cfg.write() {
            c.tls = Some(m.clone());
        }
        Ok(())
    }

    /// The whole console state (JSON), and the change since the last one
    /// (a JSON Merge Patch) when there is one.
    pub fn publish_state(&self, full: &str, patch: Option<&str>) {
        let full: Arc<str> = Arc::from(full);
        if let Ok(mut s) = self.shared.state.write() {
            *s = full.clone();
        }
        self.shared.sessions.publish(&full, patch);
    }

    /// One 20 ms frame of received (or our transmitted) audio, 8 kHz: PCM
    /// for PCM sessions and, encoded once, Opus for Opus sessions.
    pub fn broadcast_audio(&self, samples: &[i16; PCM_FRAME_SAMPLES]) {
        self.broadcast_frame(samples, false)
    }

    /// Send a frame of the station's own transmission (Include my
    /// transmissions): listeners play it, the device that is talking does not.
    pub fn broadcast_own_tx(&self, samples: &[i16; PCM_FRAME_SAMPLES]) {
        self.broadcast_frame(samples, true)
    }

    fn broadcast_frame(&self, samples: &[i16; PCM_FRAME_SAMPLES], own_tx: bool) {
        let kind = if own_tx { KIND_OWN_TX } else { KIND_RX };
        // The station had no audio for a while (a call ended, the next began):
        // skip ahead so clients see a new stream, not frames that came late.
        if let Ok(mut last) = self.shared.audio_last.lock() {
            let now = std::time::Instant::now();
            if last.is_some_and(|t| now.duration_since(t) >= AUDIO_PAUSE) {
                self.shared.audio_seq.fetch_add(AUDIO_PAUSE_SKIP, Ordering::Relaxed);
            }
            *last = Some(now);
        }
        let seq = self.shared.audio_seq.fetch_add(1, Ordering::Relaxed);
        let mut f = Vec::with_capacity(4 + PCM_FRAME_SAMPLES * 2);
        f.extend_from_slice(&[kind, CODEC_PCM]);
        f.extend_from_slice(&seq.to_be_bytes());
        for s in samples {
            f.extend_from_slice(&s.to_le_bytes());
        }
        let opus = if self.shared.sessions.opus_listeners() > 0 { self.encode_opus(samples, kind, seq) } else { None };
        self.shared.sessions.audio(Arc::from(f), opus);
    }

    fn encode_opus(&self, samples: &[i16; PCM_FRAME_SAMPLES], kind: u8, seq: u16) -> Option<Arc<[u8]>> {
        let mut enc = self.shared.opus_rx.lock().ok()?;
        if enc.is_none() {
            let mut e = opus::Encoder::new(8_000, opus::Channels::Mono, opus::Application::Voip).ok()?;
            let _ = e.set_bitrate(opus::Bitrate::Bits(OPUS_RX_BITRATE));
            *enc = Some(e);
        }
        let mut out = [0u8; 4 + 400];
        out[..4].copy_from_slice(&[kind, CODEC_OPUS, (seq >> 8) as u8, seq as u8]);
        let n = enc.as_mut()?.encode(samples, &mut out[4..]).ok()?;
        Some(Arc::from(&out[..4 + n]))
    }

    /// Listen sessions connected now.
    pub fn listener_count(&self) -> usize {
        self.shared.sessions.count("listen")
    }

    /// Who is connected now.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.shared.sessions.info()
    }

    /// Devices waiting for approval at the station.
    pub fn requests(&self) -> Vec<DeviceRequest> {
        auth::pending_requests(&self.shared)
    }

    /// Approve (creating the device) or deny a request.
    pub fn answer_request(&self, id: &str, approve: bool, name: &str, idle_minutes: Option<u32>) -> Result<(), String> {
        auth::answer_request(&self.shared, id, approve, name, idle_minutes)
    }

    /// End every session of a level and forget its remembered sign-ins.
    pub fn sign_out(&self, level: &str) {
        let cfg = self.shared.config();
        if let Ok(store) = reddv_core::remote_store::RemoteStore::open(&cfg.settings) {
            store.delete_sessions(level);
            if level == "control" {
                store.delete_sessions(control::REMEMBER_LEVEL);
            }
        }
        if level == "control" {
            control::release(&self.shared, None);
        }
        self.shared.sessions.end_level(level, 4003, "signedOut", "Signed out: the sign-in settings changed at the station.");
    }

    /// End the sessions of a revoked or suspended device.
    pub fn end_device(&self, device_id: &str) {
        if self.shared.control.device_is(device_id) {
            control::release(&self.shared, None);
        }
        if let Ok(store) = reddv_core::remote_store::RemoteStore::open(&self.shared.config().settings) {
            store.delete_device_remembered(device_id);
        }
        self.shared.sessions.end_device(device_id, 4004, "deviceRevoked", "This device's access was removed at the station.");
    }

    /// Who controls the station now, if anyone (connected or within the grace period).
    pub fn controller(&self) -> Option<ControllerInfo> {
        self.shared.control.info()
    }

    /// Take back control: release PTT, end the controller's session (it does
    /// not reconnect by itself) and optionally refuse remote control for a while.
    pub fn take_back(&self, block_minutes: u32) {
        control::take_back(&self.shared, block_minutes);
    }

    /// Seconds left of a Take back control block, if any.
    pub fn control_blocked_for(&self) -> Option<u64> {
        self.shared.control.blocked_for()
    }

    /// Lift a Take back control block early.
    pub fn unblock_control(&self) {
        self.shared.control.unblock();
    }

    /// A one-time *Add phone* code and when it expires (Unix ms); valid 10 minutes.
    pub fn new_enrol_code(&self) -> (String, i64) {
        self.shared.enrol.new_code()
    }

    /// Revoke every app device: their sessions end at once.
    pub fn revoke_app_devices(&self) -> usize {
        let Ok(store) = reddv_core::remote_store::RemoteStore::open(&self.shared.config().settings) else { return 0 };
        let ids = store.delete_app_devices();
        for id in &ids {
            self.end_device(id);
        }
        store.log("control", "deviceRevoked", "station", "", &format!("all app devices ({})", ids.len()));
        ids.len()
    }

    /// Forget every remembered control sign-in (Setup).
    pub fn forget_remembered(&self) {
        if let Ok(store) = reddv_core::remote_store::RemoteStore::open(&self.shared.config().settings) {
            store.delete_sessions(control::REMEMBER_LEVEL);
            store.log("control", "forgotten", "station", "", "remembered sign-ins forgotten");
        }
    }

    /// Many wrong sign-ins overall: control logins are being slowed.
    pub fn slowed(&self) -> bool {
        self.shared.guard.slowed()
    }

    /// A proxy forwarding requests that is not in Trusted proxies, if seen.
    pub fn untrusted_proxy(&self) -> Option<IpAddr> {
        self.shared.untrusted_proxy.lock().ok().and_then(|p| *p)
    }

    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl std::fmt::Debug for RemoteServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteServer").field("port", &self.port).field("listeners", &self.listener_count()).finish()
    }
}

/// Bind `port` on IPv6 and IPv4. Where the IPv6 socket already takes IPv4
/// too (Linux), the IPv4 bind finds the port in use and is skipped; where
/// it does not (Windows), both listen. Either family alone is enough.
fn bind_both(v6: IpAddr, v4: IpAddr, port: u16) -> io::Result<Vec<TcpListener>> {
    let mut out = Vec::new();
    let mut port = port;
    let mut err = None;
    for addr in [v6, v4] {
        match TcpListener::bind(SocketAddr::new(addr, port)) {
            Ok(l) => {
                port = l.local_addr()?.port();
                out.push(l);
            }
            Err(e) => err = Some(e),
        }
    }
    if out.is_empty() {
        return Err(err.unwrap_or_else(|| io::Error::other("no address to listen on")));
    }
    Ok(out)
}

const ACCEPT_POLL: Duration = Duration::from_millis(25);

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stopping() {
        match listener.accept() {
            Ok((stream, peer)) => {
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let sh = shared.clone();
                let _ = thread::Builder::new().name("reddv-remote-conn".into()).spawn(move || serve(stream, peer.ip(), sh));
            }
            Err(_) => thread::sleep(ACCEPT_POLL),
        }
    }
}

/// One connection: TLS if configured, read the request, check who it is
/// from, and route it.
fn serve(stream: TcpStream, peer: IpAddr, shared: Arc<Shared>) {
    let _ = stream.set_nodelay(true);
    let mut conn = match &shared.tls {
        Some((_, cfg)) => match rustls::ServerConnection::new(cfg.clone()) {
            Ok(c) => conn::Conn::Tls(Box::new(rustls::StreamOwned::new(c, stream))),
            Err(_) => return,
        },
        None => conn::Conn::Plain(stream),
    };
    conn.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = conn.tcp().set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(head) = http::read_head(&mut conn) else {
        conn.close();
        return;
    };
    let cfg = shared.config();
    let client = auth::Client::resolve(peer, &head, &cfg);
    if client.untrusted_forwarding {
        if let Ok(mut p) = shared.untrusted_proxy.lock() {
            *p = Some(peer);
        }
    }
    let peer_ok = cfg.access.allows(peer) || cfg.trusted_proxies.iter().any(|n| n.contains(peer));
    if !peer_ok || !cfg.access.allows(client.ip) {
        let why = if client.untrusted_forwarding {
            "refused: arrived through a proxy that is not in Trusted proxies"
        } else {
            "refused: address not allowed by Who can connect"
        };
        log_denied(&shared, client.ip, why);
        let r = http::Response::new(
            "403 Forbidden",
            http::TEXT,
            "This RedDV station does not allow connections from your address (Setup > Remote control > Who can connect).",
        );
        let _ = http::write_response(&mut conn, &r, false);
        conn.close();
        return;
    }
    route(conn, head, client, &shared);
}

/// How long a refused address stays out of the Security log after an entry,
/// so a scanner or a page's many requests make one row, not hundreds.
const DENIED_LOG_QUIET: Duration = Duration::from_secs(600);

/// Write a refused connection to the Security log, at most once per address
/// every 10 minutes.
fn log_denied(shared: &Shared, ip: IpAddr, why: &str) {
    let now = std::time::Instant::now();
    {
        let Ok(mut seen) = shared.denied_logged.lock() else { return };
        if seen.get(&ip).is_some_and(|t| now.duration_since(*t) < DENIED_LOG_QUIET) {
            return;
        }
        if seen.len() >= 1024 {
            seen.retain(|_, t| now.duration_since(*t) < DENIED_LOG_QUIET);
        }
        if seen.len() >= 1024 {
            return;
        }
        seen.insert(ip, now);
    }
    if let Ok(store) = reddv_core::remote_store::RemoteStore::open(&shared.config().settings) {
        store.log("access", "denied", &ip.to_string(), "", &format!("{why} (repeats from this address are not logged for 10 min)"));
    }
}

/// Split the configured base path off a request path. Direct access without
/// the base path (on the LAN, bypassing the proxy) works too.
fn strip_base<'a>(path: &'a str, base: &str) -> (&'a str, &'a str) {
    match path.strip_prefix(base) {
        Some(rest) if !base.is_empty() && (rest.is_empty() || rest.starts_with('/')) => (&path[..base.len()], rest),
        _ => ("", path),
    }
}

fn bad_request() -> http::Response {
    http::Response::error("400 Bad Request", "badRequest", "The request could not be read.", None)
}

fn route(mut conn: conn::Conn, head: http::Head, client: auth::Client, shared: &Arc<Shared>) {
    let cfg = shared.config();
    let (prefix, path) = strip_base(head.path(), &cfg.base_path);
    let prefix = prefix.to_owned();
    let path = path.to_owned();
    let get = head.method.eq_ignore_ascii_case("GET") || head.method.eq_ignore_ascii_case("HEAD");
    let post = head.method.eq_ignore_ascii_case("POST");
    let ctx = auth::Ctx { shared, client: &client, prefix: &prefix, tls: conn.is_tls() };
    // `/listen/…` and `/control/…`: the same endpoints at each level.
    let (level, rest): (&'static str, &str) = match path.strip_prefix("/listen") {
        Some(r) => ("listen", r),
        None => match path.strip_prefix("/control") {
            Some(r) => ("control", r),
            None => ("", path.as_str()),
        },
    };
    let resp = match (level, rest) {
        ("", "" | "/") if get => http::Response::redirect(&format!("{prefix}/listen/")),
        ("", "/favicon.ico") if get => http::Response::new("204 No Content", http::TEXT, ""),
        ("", _) => http::Response::new("404 Not Found", http::TEXT, "Not found."),
        (l, "") if get => http::Response::redirect(&format!("{prefix}/{l}/")),
        (_, "/" | "/invite") if get => http::Response::ok(http::HTML, pages::CONSOLE_HTML),
        (_, "/console.js") if get => http::Response::ok(http::JS, pages::CONSOLE_JS),
        (_, "/console.css") if get => http::Response::ok(http::CSS, pages::CONSOLE_CSS),
        (_, "/player.js") if get => http::Response::ok(http::JS, pages::PLAYER_JS),
        (l, "/api/info") if get => auth::info(&ctx, l),
        (l, "/api/login") if post => match http::read_body(&mut conn, &head) {
            Ok(b) => auth::login(&ctx, &head, l, &b),
            Err(_) => bad_request(),
        },
        (l, "/api/logout") if post => auth::logout(&ctx, &head, l),
        ("control", "/api/release") if post => auth::release(&ctx, &head),
        (l, "/api/device/request") if post => match http::read_body(&mut conn, &head) {
            Ok(b) => auth::device_request(&ctx, l, &b),
            Err(_) => bad_request(),
        },
        (_, p) if get && p.starts_with("/api/device/request/") => auth::device_request_poll(&ctx, &p["/api/device/request/".len()..]),
        (l, "/ws") if get && head.is_upgrade() => return session::websocket(conn, &head, &ctx, l),
        (l, "/events") if get => return session::events(conn, &head, &ctx, l),
        (l, "/audio") if get => return session::audio_stream(conn, &head, &ctx, l),
        (l, "/send") if post => match http::read_body(&mut conn, &head) {
            Ok(b) => session::send(&head, &ctx, l, &b),
            Err(_) => bad_request(),
        },
        ("control", "/api/enrol") if post => match http::read_body(&mut conn, &head) {
            Ok(b) => enrol::enrol(&ctx, &b),
            Err(_) => bad_request(),
        },
        ("control", "/api/enrol/challenge") if post => enrol::enrol_challenge(&ctx),
        (l, "/api/challenge") if post => match http::read_body(&mut conn, &head) {
            Ok(b) => enrol::challenge(&ctx, l, &b),
            Err(_) => bad_request(),
        },
        ("control", "/mic") if post => match http::read_body(&mut conn, &head) {
            Ok(b) => session::mic(&head, &ctx, &b),
            Err(_) => bad_request(),
        },
        _ => http::Response::new("404 Not Found", http::TEXT, "Not found."),
    };
    let head_only = head.method.eq_ignore_ascii_case("HEAD");
    let _ = http::write_response(&mut conn, &resp, head_only);
    conn.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_path_is_optional() {
        assert_eq!(strip_base("/reddv/listen/", "/reddv"), ("/reddv", "/listen/"));
        assert_eq!(strip_base("/listen/", "/reddv"), ("", "/listen/"));
        assert_eq!(strip_base("/reddvx/listen/", "/reddv"), ("", "/reddvx/listen/"));
        assert_eq!(strip_base("/listen/", ""), ("", "/listen/"));
    }
}
