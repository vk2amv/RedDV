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

//! Remote access in the app: runs the server from Setup,
//! publishes the console state and audio, and the Setup and station
//! commands (devices, invites, approvals, security log, authenticator
//! enrolment, certificates).

use crate::{certs, Shared};
use reddv_core::denoise::{MicChain, NoiseLevel};
use reddv_core::remote_store::{RemoteDevice, RemoteStore, SecurityEvent};
use reddv_core::security;
use reddv_core::session::{Command, Route};
use reddv_web::{Access, AuthMode, ControlError, ControlMsg, IpNet, LevelAuth, RemoteConfig, RemoteHost, RemoteServer};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Weak};
use std::time::Instant;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

/// The station side of the server: call-log searches, and carrying out
/// what the remote controller asks for, as the local window would.
///
/// Lock order: the server lock (`AppState::web`) may be held while this
/// takes the session lock (Take back control unkeys through it), so the
/// session lock is never held while taking the server lock.
pub struct Host(pub Weak<crate::AppState>);

impl RemoteHost for Host {
    fn search_calls(&self, query: &str) -> String {
        let Some(st) = self.0.upgrade() else { return "[]".into() };
        let rows = st.session.lock().unwrap().search_call_log(query, 200);
        serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into())
    }

    fn control(&self, msg: ControlMsg) -> Result<(), ControlError> {
        let st = self.0.upgrade().ok_or_else(|| ControlError::new("unavailable", "RedDV is closing."))?;
        let now = st.now();
        let cmd = match msg {
            ControlMsg::Command(v) if v.get("type").and_then(Value::as_str) == Some("update") => {
                let group = v.get("group").and_then(Value::as_str).unwrap_or("all");
                let groups = crate::update_groups(group).map_err(|e| ControlError::new("badCommand", &e))?;
                return if crate::start_update(&st, groups, false) { Ok(()) } else { Err(ControlError::new("unavailable", "An update is already running.")) };
            }
            ControlMsg::Command(v) => serde_json::from_value::<Command>(v).map_err(|e| ControlError::new("badCommand", &format!("That command could not be read: {e}")))?,
            ControlMsg::Ptt(on) => {
                if !on {
                    st.remote_mic.lock().unwrap().reset();
                }
                let r = st.session.lock().unwrap().command(Command::SetPtt { on }, now);
                return r.map_err(|e| ControlError::new("txRefused", &e));
            }
            ControlMsg::Reply(on) => {
                if !on {
                    // As for PTT: the next transmission starts with an empty buffer.
                    st.remote_mic.lock().unwrap().reset();
                }
                Command::Reply { on }
            }
            ControlMsg::ReplyTo(v) => Command::ReplyTo {
                route: serde_json::from_value::<Route>(v).map_err(|_| ControlError::new("badCommand", "That Lastheard row cannot be replied to."))?,
            },
        };
        let reply = matches!(cmd, Command::Reply { on: true } | Command::ReplyTo { .. });
        let r = st.session.lock().unwrap().command(cmd, now);
        r.map_err(|e| ControlError::new(if reply { "txRefused" } else { "unavailable" }, &e))
    }

    fn talkgroups(&self, cmd: &Value) -> Result<Value, ControlError> {
        let st = self.0.upgrade().ok_or_else(|| ControlError::new("unavailable", "RedDV is closing."))?;
        crate::talkgroups(&st, cmd).map_err(|e| ControlError::new("unavailable", &e))
    }

    fn mic(&self, samples: &[i16], buffer_ms: u32) {
        if let Some(st) = self.0.upgrade() {
            st.remote_mic.lock().unwrap().push(samples, buffer_ms);
        }
    }
}

/// The remote controller's microphone: 16 kHz from the network, through
/// RedDV's own chain (RNNoise at the session's level, low-pass, 8 kHz), then
/// held back by the smoothing buffer and handed to the vocoder at 50 blocks
/// a second, as a local microphone would.
///
/// The buffer is the station's, or the session's when its client raised it.
/// When the network stalls and the buffer runs dry, silence goes to the
/// vocoder while the buffer fills again (so the delay stays at the buffer,
/// not at the longest stall); when audio piles up beyond the buffer by more
/// than [`REMOTE_MIC_SLACK_BLOCKS`], the oldest is dropped to catch up.
pub struct RemoteMic {
    chain: MicChain,
    queue: VecDeque<[i16; 160]>,
    /// When paced output started, and blocks given since.
    started: Option<Instant>,
    given: u64,
    /// Waiting for the buffer to fill (at the start, or after running dry).
    filling: bool,
    /// The session's buffer, ms (0: the station's applies).
    session_buffer_ms: u32,
    /// Times the buffer ran dry in this transmission (for the log).
    pub underruns: u32,
}

impl Default for RemoteMic {
    fn default() -> Self {
        RemoteMic { chain: MicChain::new(16_000.0), queue: VecDeque::new(), started: None, given: 0, filling: true, session_buffer_ms: 0, underruns: 0 }
    }
}

/// Audio beyond the buffer kept before the oldest is dropped (blocks of 20 ms).
const REMOTE_MIC_SLACK_BLOCKS: usize = 5;

impl RemoteMic {
    pub fn push(&mut self, samples: &[i16], buffer_ms: u32) {
        self.session_buffer_ms = buffer_ms;
        self.chain.push(samples.iter().map(|s| *s as f32 / 32768.0));
        self.queue.extend(self.chain.take_blocks());
        let max = (self.session_buffer_ms.max(60) / 20) as usize + REMOTE_MIC_SLACK_BLOCKS;
        while self.queue.len() > max {
            self.queue.pop_front();
        }
    }

    /// PTT released: drop what is left; the next transmission fills the buffer again.
    pub fn reset(&mut self) {
        self.queue.clear();
        self.started = None;
        self.given = 0;
        self.filling = true;
        self.underruns = 0;
    }

    /// The blocks due now: one per 20 ms once paced output started (nothing
    /// before the buffer first fills), silence while it refills.
    pub fn due(&mut self, level: NoiseLevel, station_buffer_ms: u32) -> Vec<[i16; 160]> {
        self.chain.set_level(level);
        let buffer = station_buffer_ms.max(self.session_buffer_ms);
        let need = buffer.div_ceil(20) as usize;
        if self.filling && self.queue.len() >= need {
            self.filling = false;
        }
        let Some(start) = self.started else {
            if self.filling {
                return Vec::new();
            }
            self.started = Some(Instant::now());
            self.given = 1;
            return self.queue.pop_front().into_iter().collect();
        };
        let due = (start.elapsed().as_millis() as u64 / 20 + 1).saturating_sub(self.given);
        self.given += due;
        (0..due.min(10))
            .map(|_| {
                if self.filling {
                    return [0; 160];
                }
                match self.queue.pop_front() {
                    Some(b) => b,
                    None => {
                        // Ran dry: silence until the buffer is full again.
                        self.filling = true;
                        self.underruns += 1;
                        [0; 160]
                    }
                }
            })
            .collect()
    }
}

/// The access rule from Setup › Remote control.
pub fn web_access(c: &reddv_core::config::Config) -> Access {
    match c.web_access.as_str() {
        "subnet" => Access::Networks(local_subnets()),
        "private" => Access::Networks(IpNet::private_ranges()),
        "any" => Access::Anywhere,
        "list" => Access::Networks(reddv_web::parse_list(&c.web_allow).unwrap_or_default()),
        _ => Access::ThisPc,
    }
}

/// The networks this PC's interfaces are on (IPv4 and IPv6, loopback left out).
pub fn local_subnets() -> Vec<IpNet> {
    let mut nets: Vec<IpNet> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) => IpNet::from_netmask(IpAddr::V4(a.ip), IpAddr::V4(a.netmask)),
            if_addrs::IfAddr::V6(a) => IpNet::from_netmask(IpAddr::V6(a.ip), IpAddr::V6(a.netmask)),
        })
        .collect();
    nets.dedup();
    nets
}

/// The path part of the public address (`/reddv`), or empty.
fn base_path(public_url: &str) -> String {
    public_url.split_once("://").and_then(|(_, r)| r.find('/').map(|i| r[i..].trim_end_matches('/').to_owned())).unwrap_or_default()
}

/// The server settings from the running configuration; `None` when off.
pub fn build_config(state: &Shared) -> Result<Option<RemoteConfig>, String> {
    let (c, settings) = {
        let s = state.session.lock().unwrap();
        (s.config().clone(), s.store().settings_path())
    };
    if !c.enable_web {
        return Ok(None);
    }
    let tls = match c.web_tls.as_str() {
        "http" => None,
        "mine" => Some(certs::load_mine(&state.data_dir)?),
        _ => Some(certs::ensure_own(&state.data_dir, &certs::own_names(&c.web_public_url), false)?),
    };
    Ok(Some(RemoteConfig {
        port: c.web_port,
        tls,
        access: web_access(&c),
        trusted_proxies: reddv_web::parse_list(&c.web_trusted_proxies).unwrap_or_default(),
        base_path: base_path(&c.web_public_url),
        listen: LevelAuth {
            mode: AuthMode::parse(&c.listen_auth),
            pin_hash: c.listen_pin.clone(),
            password_hash: c.listen_password.clone(),
            totp_secret: c.listen_totp.clone(),
            open_anywhere: c.listen_open_anywhere,
            idle_minutes: c.listen_idle_minutes,
        },
        control: LevelAuth {
            mode: AuthMode::parse(&c.control_auth),
            pin_hash: c.control_pin.clone(),
            password_hash: c.control_password.clone(),
            totp_secret: c.control_totp.clone(),
            open_anywhere: c.control_pin_anywhere,
            idle_minutes: c.control_idle_minutes,
        },
        control_enabled: c.control_enabled,
        instance_id: c.instance_id.clone(),
        ptt_limit_s: c.ptt_limit_minutes * 60,
        app_unlock: c.control_app_unlock,
        extra_attestation_roots: Vec::new(),
        settings,
        buffer_ms: c.web_buffer_ms,
        station: c.my_call.trim().to_owned(),
        version: env!("CARGO_PKG_VERSION").into(),
    }))
}

/// Start, update or stop the server to match Setup.
pub fn restart(state: &Shared) {
    let cfg = build_config(state);
    let mut slot = state.web.lock().unwrap();
    *state.web_error.lock().unwrap() = String::new();
    match cfg {
        Ok(Some(cfg)) => {
            if let Some(srv) = slot.as_ref().filter(|s| !s.needs_restart(&cfg)) {
                srv.update(cfg);
                return;
            }
            if let Some(old) = slot.take() {
                old.stop();
            }
            match RemoteServer::start(cfg, Arc::new(Host(Arc::downgrade(state)))) {
                Ok(s) => {
                    *slot = Some(s);
                    *state.web_published.lock().unwrap() = None;
                }
                Err(e) => *state.web_error.lock().unwrap() = format!("Remote access could not start: {e}"),
            }
        }
        Ok(None) => {
            if let Some(old) = slot.take() {
                old.stop();
            }
        }
        Err(e) => {
            if let Some(old) = slot.take() {
                old.stop();
            }
            *state.web_error.lock().unwrap() = format!("Remote access could not start: {e}");
        }
    }
}

// ------------------------------------------------------------ console state

/// The console state (docs/REMOTE-API.md section 5), from the snapshot.
/// Both levels get the same state; only control can act on it.
pub fn console_state(snap: &Value, listeners: usize, controller: Option<&reddv_web::ControllerInfo>, update: &Value) -> Value {
    let g = |k: &str| snap.get(k).cloned().unwrap_or(Value::Null);
    let st = g("station");
    let tiles: Vec<Value> = snap
        .get("tiles")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|t| {
                    json!({ "mode": t["mode"], "on": t["on"], "available": t["available"], "state": t["state"],
                            "status": t["status"], "lastCall": t["lastCall"] })
                })
                .collect()
        })
        .unwrap_or_default();
    let lastheard: Vec<Value> = snap
        .get("lastheard")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|r| json!({ "time": r["time"], "call": r["call"], "name": r["name"], "mode": r["mode"], "destination": r["destination"],
                                 "slot": r["slot"], "played": r["played"], "route": r["route"] }))
                .collect()
        })
        .unwrap_or_default();
    let mode_mute: Map<String, Value> = snap
        .get("gains")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|r| Some((r["mode"].as_str()?.to_owned(), r["mute"].clone()))).collect())
        .unwrap_or_default();
    let reply = g("reply");
    let link = g("link");
    json!({
        "station": g("callsign"),
        "simulated": g("simulated"),
        "device": { "on": g("serialOn"), "detected": g("deviceDetected"), "label": g("deviceLabel"), "problem": g("hardwareProblem") },
        "status": { "text": g("generalStatus"), "fault": g("generalFault") },
        "tiles": tiles,
        "modes": g("modes"),
        "selectedMode": g("selectedMode"),
        "modeSelectEnabled": g("modeSelectEnabled"),
        "link": { "visible": link["visible"], "families": link["families"], "familyLabels": link["familyLabels"],
                  "familyGroups": link["familyGroups"], "family": link["family"],
                  "showReflector": link["showReflector"], "reflectors": link["reflectors"], "reflector": link["reflector"],
                  "modules": link["modules"], "module": link["module"], "canLink": link["canLink"],
                  "freeText": link["freeText"], "reflectorInfo": link["reflectorInfo"], "to": link["to"] },
        "dmr": { "network": g("dmrNetwork"), "networkLabel": g("dmrNetworkLabel"), "dialText": g("dialText"), "dialName": g("dialName"),
                 "dialHistory": g("dialHistory"), "callType": g("callType"), "txSlot": g("txSlot"), "dualSlot": g("dualSlot"),
                 "rxSlots": g("rxSlots"), "dialEnabled": g("dialEnabled"), "picker": g("dmrPicker") },
        "activity": { "state": g("activity"), "rxLevel": g("rxLevel"), "txLevel": g("txLevel"), "ber": g("ber"), "berPercent": g("berPercent"), "berSource": g("berSource"), "rxSlot": g("rxSlot") },
        "caller": { "call": st["call"], "name": st["name"], "city": st["city"], "country": st["country"], "info": st["info"],
                    "mode": st["mode"], "destination": st["destination"], "codec": st["codec"] },
        "tx": { "ptt": g("ptt"), "pttEnabled": g("pttEnabled"), "transmitting": g("transmitting"), "note": g("txNote"), "warning": g("txWarning"),
                "timer": g("txTimer"), "remainingS": g("txRemainingS"), "micLevel": g("micLevel") },
        "reply": { "enabled": reply["enabled"], "target": reply["target"], "targetRoute": reply["targetRoute"], "holding": reply["holding"],
                   "holdLabel": reply["holdLabel"], "holdRoute": reply["holdRoute"], "holdRemainingS": reply["holdRemainingS"],
                   "replySession": reply["replySession"], "dialLast": reply["dialLast"] },
        "lastheard": lastheard,
        "audio": { "modeMute": mode_mute, "noiseLevel": g("noiseLevel") },
        "update": { "running": update["running"], "title": update["title"], "summary": update["summary"], "finished": update["finished"] },
        "listeners": listeners,
        "controller": controller.map(|c| json!({ "device": c.device, "since": c.since_ms, "connected": c.connected })),
    })
}

/// A JSON Merge Patch (RFC 7396) turning `old` into `new`; `None` if equal.
pub fn merge_patch(old: &Value, new: &Value) -> Option<Value> {
    if old == new {
        return None;
    }
    match (old, new) {
        (Value::Object(o), Value::Object(n)) => {
            let mut p = Map::new();
            for (k, nv) in n {
                match o.get(k) {
                    Some(ov) => {
                        if let Some(d) = merge_patch(ov, nv) {
                            // A null value must be sent as an object change, not "delete".
                            p.insert(k.clone(), if nv.is_null() { Value::Null } else { d });
                        }
                    }
                    None => {
                        p.insert(k.clone(), nv.clone());
                    }
                }
            }
            for k in o.keys().filter(|k| !n.contains_key(*k)) {
                p.insert(k.clone(), Value::Null);
            }
            Some(Value::Object(p))
        }
        // Arrays and values are replaced whole. A new null cannot be expressed
        // in a merge patch (it means delete); the state never uses null this way
        // except where the field is then absent to the client, which is the same.
        _ => Some(new.clone()),
    }
}

// ----------------------------------------------------------------- links

/// The address devices reach the station at: the public address, or this PC on the LAN.
fn invite_base(state: &Shared) -> String {
    // Never the server lock while holding the session's (see `Host`).
    let c = state.session.lock().unwrap().config().clone();
    let port = state.web.lock().unwrap().as_ref().map(|w| w.port()).unwrap_or(c.web_port);
    if !c.web_public_url.trim().is_empty() {
        return c.web_public_url.trim().trim_end_matches('/').to_owned();
    }
    let scheme = if c.web_tls == "http" { "http" } else { "https" };
    let host = if c.web_access == "local" {
        "localhost".to_owned()
    } else {
        // The address this PC uses for outgoing traffic (connecting a UDP
        // socket sends nothing), else the first other IPv4 address.
        std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|u| u.connect("192.0.2.1:9").map(|_| u))
            .and_then(|u| u.local_addr())
            .map(|a| a.ip())
            .ok()
            .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
            .or_else(|| if_addrs::get_if_addrs().unwrap_or_default().into_iter().filter(|i| !i.is_loopback()).map(|i| i.ip()).find(|ip| ip.is_ipv4()))
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "localhost".into())
    };
    format!("{scheme}://{host}:{port}")
}

/// The certificate the app pins: RedDV's own, when the phone talks to RedDV
/// directly. Behind a trusted proxy the Public address leads to the proxy and
/// its certificate, so the app validates that one normally (empty `fp`).
fn own_fingerprint(state: &Shared) -> Option<String> {
    let c = state.session.lock().unwrap().config().clone();
    let via_proxy = !c.web_public_url.trim().is_empty() && !c.web_trusted_proxies.trim().is_empty();
    (c.web_tls == "own" && !via_proxy).then(|| certs::ensure_own(&state.data_dir, &certs::own_names(&c.web_public_url), false).ok()).flatten().and_then(|m| reddv_web::fingerprint(&m.cert_pem))
}

fn store(state: &Shared) -> Result<RemoteStore, String> {
    RemoteStore::open(&state.session.lock().unwrap().store().settings_path())
}

// --------------------------------------------------------------- commands

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    on: bool,
    port: Option<u16>,
    url: String,
    error: String,
    tls: String,
    certificate: Option<certs::CertInfo>,
    sessions: Vec<reddv_web::SessionInfo>,
    requests: Vec<reddv_web::DeviceRequest>,
    untrusted_proxy: Option<String>,
    listen_totp: bool,
    control_totp: bool,
    instance_id: String,
    controller: Option<reddv_web::ControllerInfo>,
    /// Seconds left of a Take back control block.
    control_blocked_s: Option<u64>,
    /// Many wrong sign-ins: control logins are slowed for everyone.
    slowed: bool,
    /// Remembered control sign-ins (browsers that ticked Remember me).
    remembered: usize,
}

#[tauri::command]
pub fn remote_status(state: State<'_, Shared>) -> RemoteStatus {
    let c = state.session.lock().unwrap().config().clone();
    let certificate = match c.web_tls.as_str() {
        "mine" => certs::load_mine(&state.data_dir).ok().and_then(|m| certs::info(&m)),
        "own" => certs::ensure_own(&state.data_dir, &certs::own_names(&c.web_public_url), false).ok().and_then(|m| certs::info(&m)),
        _ => None,
    };
    // Before taking the server lock: invite_base takes it too.
    let url = format!("{}/listen/", invite_base(&state));
    let remembered = store(&state).map(|s| s.sessions_of("control-remember").len()).unwrap_or(0);
    let web = state.web.lock().unwrap();
    RemoteStatus {
        on: web.is_some(),
        port: web.as_ref().map(|w| w.port()),
        url,
        error: state.web_error.lock().unwrap().clone(),
        tls: c.web_tls.clone(),
        certificate,
        sessions: web.as_ref().map(|w| w.sessions()).unwrap_or_default(),
        requests: web.as_ref().map(|w| w.requests()).unwrap_or_default(),
        untrusted_proxy: web.as_ref().and_then(|w| w.untrusted_proxy()).map(|ip| ip.to_string()),
        listen_totp: !c.listen_totp.is_empty(),
        control_totp: !c.control_totp.is_empty(),
        instance_id: c.instance_id.clone(),
        controller: web.as_ref().and_then(|w| w.controller()),
        control_blocked_s: web.as_ref().and_then(|w| w.control_blocked_for()),
        slowed: web.as_ref().is_some_and(|w| w.slowed()),
        remembered,
    }
}

/// Take back control: unkey, end the remote session (it does not reconnect
/// by itself) and optionally refuse remote control for `block_minutes`.
#[tauri::command]
pub fn remote_take_back(state: State<'_, Shared>, block_minutes: u32) {
    {
        let now = state.now();
        let mut s = state.session.lock().unwrap();
        let _ = s.command(Command::SetPtt { on: false }, now);
    }
    state.remote_mic.lock().unwrap().reset();
    if let Some(w) = state.web.lock().unwrap().as_ref() {
        w.take_back(block_minutes.min(24 * 60));
    }
    state.local_monitor.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Lift a Take back control block early.
#[tauri::command]
pub fn remote_unblock(state: State<'_, Shared>) {
    if let Some(w) = state.web.lock().unwrap().as_ref() {
        w.unblock_control();
    }
}

/// Hear the station here while a remote controls it (never affects the remote).
#[tauri::command]
pub fn remote_monitor(state: State<'_, Shared>, on: bool) {
    state.local_monitor.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Forget every remembered control sign-in.
#[tauri::command]
pub fn remote_forget_remembered(state: State<'_, Shared>) -> Result<(), String> {
    match state.web.lock().unwrap().as_ref() {
        Some(w) => w.forget_remembered(),
        None => {
            let s = store(&state)?;
            s.delete_sessions("control-remember");
            s.log("control", "forgotten", "station", "", "remembered sign-ins forgotten");
        }
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddPhone {
    /// What the QR code holds (REMOTE-API.md section 3a).
    uri: String,
    svg: String,
    expires_ms: i64,
}

/// *Add phone*: a one-time enrolment code (10 minutes) as a QR code for the RedDV app.
#[tauri::command]
pub fn remote_add_phone(state: State<'_, Shared>) -> Result<AddPhone, String> {
    let (enabled, id) = {
        let s = state.session.lock().unwrap();
        (s.config().control_enabled && s.config().enable_web, s.config().instance_id.clone())
    };
    if !enabled {
        return Err("Turn on Serve remote access and Allow remote control, and Save, first.".into());
    }
    let base = invite_base(&state);
    let fp = own_fingerprint(&state).unwrap_or_default();
    let (code, expires_ms) = state.web.lock().unwrap().as_ref().ok_or("Remote access is not running.")?.new_enrol_code();
    let uri = format!("reddv-enrol:?u={}&id={id}&fp={fp}&c={code}", percent(&base));
    let qr = qrcode::QrCode::new(uri.as_bytes()).map_err(|e| e.to_string())?;
    let svg = qr.render::<qrcode::render::svg::Color>().min_dimensions(240, 240).quiet_zone(true).build();
    if let Ok(s) = store(&state) {
        s.log("control", "enrolCode", "station", "", "Add phone code shown");
    }
    Ok(AddPhone { uri, svg, expires_ms })
}

/// Percent-encode a URL for a query value.
fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Revoke every app device (their sessions end at once).
#[tauri::command]
pub fn remote_revoke_apps(state: State<'_, Shared>) -> Result<usize, String> {
    match state.web.lock().unwrap().as_ref() {
        Some(w) => Ok(w.revoke_app_devices()),
        None => Ok(store(&state)?.delete_app_devices().len()),
    }
}

/// A new random Instance ID for Setup (saved with Setup).
#[tauri::command]
pub fn new_instance_id() -> String {
    reddv_core::config::new_instance_id()
}

#[tauri::command]
pub fn remote_devices(state: State<'_, Shared>) -> Result<Vec<RemoteDevice>, String> {
    Ok(store(&state)?.devices())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    device: RemoteDevice,
    link: String,
}

/// A new invited device and its link (shown once).
#[tauri::command]
pub fn remote_invite(state: State<'_, Shared>, name: String, level: String, idle_minutes: Option<u32>) -> Result<Invite, String> {
    let s = store(&state)?;
    let (device, key) = s.create_device(&name, &level, "invite", "", idle_minutes)?;
    s.log(&level, "deviceInvited", "station", &device.name, "");
    let fp = own_fingerprint(&state).map(|f| format!("&fp={f}")).unwrap_or_default();
    // Control invites carry the Instance ID (it names the station; not a secret).
    let id = if level == "control" { format!("&id={}", state.session.lock().unwrap().config().instance_id) } else { String::new() };
    let link = format!("{}/{level}/invite#k={}{fp}{id}", invite_base(&state), key.unwrap_or_default());
    Ok(Invite { device, link })
}

#[tauri::command]
pub fn remote_ip_rule(state: State<'_, Shared>, name: String, net: String, idle_minutes: Option<u32>) -> Result<RemoteDevice, String> {
    net.parse::<IpNet>()?;
    let s = store(&state)?;
    let (d, _) = s.create_device(&name, "listen", "ip", &net, idle_minutes)?;
    Ok(d)
}

#[tauri::command]
pub fn remote_device_update(state: State<'_, Shared>, id: String, name: String, level: String, net: String, idle_minutes: Option<u32>) -> Result<(), String> {
    if !net.trim().is_empty() {
        net.parse::<IpNet>()?;
    }
    store(&state)?.update_device(&id, &name, &level, &net, idle_minutes)
}

#[tauri::command]
pub fn remote_device_revoke(state: State<'_, Shared>, id: String) -> Result<(), String> {
    let s = store(&state)?;
    if let Some(d) = s.device(&id) {
        s.log(&d.level, "deviceRevoked", "station", &d.name, "");
    }
    s.delete_device(&id);
    if let Some(w) = state.web.lock().unwrap().as_ref() {
        w.end_device(&id);
    }
    Ok(())
}

#[tauri::command]
pub fn remote_device_suspend(state: State<'_, Shared>, id: String, suspended: bool) -> Result<(), String> {
    let s = store(&state)?;
    s.set_suspended(&id, suspended);
    if let Some(d) = s.device(&id) {
        s.log(&d.level, if suspended { "deviceSuspended" } else { "deviceEnabled" }, "station", &d.name, "");
    }
    if suspended {
        if let Some(w) = state.web.lock().unwrap().as_ref() {
            w.end_device(&id);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn remote_answer(state: State<'_, Shared>, id: String, approve: bool, name: String, idle_minutes: Option<u32>) -> Result<(), String> {
    let web = state.web.lock().unwrap();
    web.as_ref().ok_or("Remote access is off.")?.answer_request(&id, approve, &name, idle_minutes)
}

#[tauri::command]
pub fn security_log(state: State<'_, Shared>, limit: usize) -> Result<Vec<SecurityEvent>, String> {
    Ok(store(&state)?.log_entries(limit.min(1_000)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StrengthView {
    strength: security::Strength,
    why: Vec<String>,
}

/// The password meter in Setup.
#[tauri::command]
pub fn password_strength(state: State<'_, Shared>, password: String) -> StrengthView {
    let (call, id) = {
        let s = state.session.lock().unwrap();
        (s.config().my_call.clone(), s.config().instance_id.clone())
    };
    let (strength, why) = security::password_strength(&password, &call, &id);
    StrengthView { strength, why }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TotpEnrol {
    secret: String,
    uri: String,
    svg: String,
}

/// Start authenticator enrolment for `level` (`listen` or `control`): a new
/// secret and its QR code (nothing saved yet).
#[tauri::command]
pub fn totp_begin(state: State<'_, Shared>, level: String) -> Result<TotpEnrol, String> {
    let (call, id) = {
        let s = state.session.lock().unwrap();
        (s.config().my_call.trim().to_owned(), s.config().instance_id.clone())
    };
    let secret = security::totp_secret();
    let label = if level == "control" { format!("RedDV {call} ({id})") } else { format!("RedDV {call} listen") };
    let uri = security::totp_uri(&secret, &label);
    let code = qrcode::QrCode::new(uri.as_bytes()).map_err(|e| e.to_string())?;
    let svg = code.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).quiet_zone(true).build();
    Ok(TotpEnrol { secret, uri, svg })
}

/// Finish enrolment: only a correct code switches the authenticator on.
#[tauri::command]
pub fn totp_confirm(app: AppHandle, state: State<'_, Shared>, level: String, secret: String, code: String) -> Result<(), String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    security::totp_verify(&secret, &code, now, None).ok_or("That code is not right. Check the app shows RedDV and try the current code.")?;
    set_totp(&app, &state, &level, secret)
}

#[tauri::command]
pub fn totp_disable(app: AppHandle, state: State<'_, Shared>, level: String) -> Result<(), String> {
    set_totp(&app, &state, &level, String::new())
}

/// Turning an authenticator on or off signs that level out (and, for
/// control, forgets remembered sign-ins).
fn set_totp(app: &AppHandle, state: &Shared, level: &str, secret: String) -> Result<(), String> {
    let out = {
        let mut s = state.session.lock().unwrap();
        let mut c = s.saved_config();
        if level == "control" {
            c.control_totp = secret;
        } else {
            c.listen_totp = secret;
        }
        s.save_config(c)
    };
    if !out.saved {
        return Err(out.errors.join(" "));
    }
    crate::settings_saved(app, state);
    Ok(())
}

/// Make RedDV's own certificate again (devices that pinned it need a new invite).
#[tauri::command]
pub fn cert_new(state: State<'_, Shared>) -> Result<(), String> {
    let url = state.session.lock().unwrap().config().web_public_url.clone();
    let m = certs::ensure_own(&state.data_dir, &certs::own_names(&url), true)?;
    if let Some(w) = state.web.lock().unwrap().as_ref() {
        w.set_tls(&m)?;
    }
    if let Ok(s) = store(&state) {
        s.log("listen", "certificate", "station", "", "own certificate made again");
    }
    Ok(())
}

/// Save RedDV's own certificate (public part) to install on your devices.
#[tauri::command]
pub async fn cert_export(app: AppHandle, state: State<'_, Shared>) -> Result<Option<String>, String> {
    let url = state.session.lock().unwrap().config().web_public_url.clone();
    let m = certs::ensure_own(&state.data_dir, &certs::own_names(&url), false)?;
    let Some(path) = app.dialog().file().add_filter("Certificate", &["crt", "pem"]).set_file_name("reddv-station.crt").set_title("Export certificate").blocking_save_file() else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, &m.cert_pem).map_err(|e| e.to_string())?;
    Ok(Some(format!("Certificate saved to {}.", path.display())))
}

/// Pick a certificate and its key and install them (as `--install-cert` does).
#[tauri::command]
pub async fn cert_install(app: AppHandle, state: State<'_, Shared>) -> Result<Option<String>, String> {
    let Some(cert) = app.dialog().file().add_filter("Certificate (PEM)", &["pem", "crt", "cer"]).set_title("Choose the certificate (full chain)").blocking_pick_file() else {
        return Ok(None);
    };
    let Some(key) = app.dialog().file().add_filter("Private key (PEM)", &["pem", "key"]).set_title("Choose its private key").blocking_pick_file() else {
        return Ok(None);
    };
    let (cert, key) = (cert.into_path().map_err(|e| e.to_string())?, key.into_path().map_err(|e| e.to_string())?);
    let url = state.session.lock().unwrap().config().web_public_url.clone();
    let done = certs::install(&state.data_dir, &cert, &key, &url).map_err(|(_, e)| e)?;
    crate::settings_saved(&app, &state);
    Ok(Some(match done.warning {
        Some(w) => format!("{} {w}", done.message),
        None => done.message,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_mic_waits_for_the_buffer_then_paces() {
        let mut m = RemoteMic::default();
        // 60 ms arrived: less than the 150 ms buffer, nothing yet.
        for _ in 0..3 {
            m.push(&[1000; 320], 0);
        }
        assert!(m.due(NoiseLevel::Off, 150).is_empty());
        // 200 ms arrived: output starts, one block now…
        for _ in 0..7 {
            m.push(&[1000; 320], 0);
        }
        assert_eq!(m.due(NoiseLevel::Off, 150).len(), 1);
        assert!(m.due(NoiseLevel::Off, 150).is_empty(), "…then one per 20 ms");
        std::thread::sleep(std::time::Duration::from_millis(45));
        assert_eq!(m.due(NoiseLevel::Off, 150).len(), 2);
        // PTT released: what is left goes, and the buffer fills again next time.
        m.reset();
        assert!(m.due(NoiseLevel::Off, 150).is_empty());
    }

    #[test]
    fn remote_mic_refills_after_running_dry_and_follows_the_session_buffer() {
        let mut m = RemoteMic::default();
        for _ in 0..10 {
            m.push(&[1000; 320], 0);
        }
        assert_eq!(m.due(NoiseLevel::Off, 150).len(), 1);
        // Use up what is queued, then keep asking: silence, and refilling.
        std::thread::sleep(std::time::Duration::from_millis(260));
        let out = m.due(NoiseLevel::Off, 150);
        assert_eq!(out.len(), 10, "at most 10 blocks at a time");
        assert_eq!(m.underruns, 1);
        // Audio comes back: silence until 150 ms are queued again, then audio.
        for _ in 0..3 {
            m.push(&[1000; 320], 0);
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert!(m.due(NoiseLevel::Off, 150).iter().all(|b| b.iter().all(|s| *s == 0)), "still filling");
        for _ in 0..6 {
            m.push(&[1000; 320], 0);
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert!(m.due(NoiseLevel::Off, 150).iter().any(|b| b.iter().any(|s| *s != 0)), "playing again");
        // A session that raised its buffer to 300 ms: the station waits for 300.
        let mut m = RemoteMic::default();
        for _ in 0..10 {
            m.push(&[1000; 320], 300);
        }
        assert!(m.due(NoiseLevel::Off, 150).is_empty(), "200 ms is not enough for a 300 ms session buffer");
    }

    #[test]
    fn merge_patches_follow_rfc_7396() {
        let a = json!({ "s": "x", "n": { "a": 1, "b": 2 }, "l": [1, 2], "gone": 1 });
        let b = json!({ "s": "x", "n": { "a": 1, "b": 3 }, "l": [1, 2, 3], "new": true });
        let p = merge_patch(&a, &b).unwrap();
        assert_eq!(p, json!({ "n": { "b": 3 }, "l": [1, 2, 3], "new": true, "gone": null }));
        assert!(merge_patch(&b, &b).is_none());
        assert_eq!(base_path("https://example.com/reddv/"), "/reddv");
        assert_eq!(base_path("https://radio.example.com"), "");
    }
}
