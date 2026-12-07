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

//! RedDV desktop shell. Owns a `reddv_core::Session`, ticks it every 20 ms,
//! moves audio between the session and the sound devices / browser monitor,
//! and bridges commands and snapshots to the web UI. Protocol and session
//! state live in `reddv-core`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod certs;
mod data_manager;
mod instance;
mod os_audio;
mod remote;

use reddv_core::catalog::{Subscriber, Talkgroup};
use reddv_core::config::Config;
use reddv_core::denoise::NoiseLevel;
use reddv_core::session::{Command, DataStore, SaveOutcome, Session, Snapshot, SystemClock};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, PhysicalPosition, State, WindowEvent};

const TICK: Duration = Duration::from_millis(20);

struct AppState {
    session: Mutex<Session>,
    start: Instant,
    data_dir: PathBuf,
    /// Bumped whenever the sound-device choice changes.
    audio_generation: Mutex<u64>,
    web: Mutex<Option<reddv_web::RemoteServer>>,
    web_error: Mutex<String>,
    /// The console state last published to remote sessions.
    web_published: Mutex<Option<serde_json::Value>>,
    update: Mutex<reddv_core::update::Progress>,
    /// No settings file when RedDV started: the window offers the setup wizard.
    first_run: bool,
    /// Started with `--data`: only the Data manager window, nothing connects.
    data_only: bool,
    /// Noise-reduction test (record the microphone, play original and cleaned).
    noise_test: Mutex<NoiseTestView>,
    noise_requests: Mutex<Vec<NoiseRequest>>,
    /// The remote controller's microphone, on its way to the vocoder.
    remote_mic: Mutex<remote::RemoteMic>,
    /// Hear the station here while a remote controls it.
    local_monitor: AtomicBool,
    /// What the OS reports for the speaker and microphone in use, refreshed every 2 s by its own thread.
    os_audio: Mutex<(Option<reddv_core::session::OsEndpoint>, Option<reddv_core::session::OsEndpoint>)>,
}

/// Noise test length for a click.
const NOISE_TEST_MS: u32 = 5_000;
/// Press and hold: record while held, up to this long.
const NOISE_TEST_MAX_MS: u32 = 20_000;
/// A press released sooner than this is a click.
const NOISE_TEST_HOLD_MS: u64 = 400;

/// Noise test: record a few seconds, then play it without and with noise
/// reduction. Held in memory only; nothing is saved.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct NoiseTestView {
    /// `idle`, `recording`, `original` (playing without) or `cleaned` (playing with).
    state: String,
    message: String,
    /// The level the cleaned copy was made with.
    level: String,
}

impl AppState {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

pub(crate) type Shared = Arc<AppState>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    data_dir: String,
    settings_path: String,
    web_url: String,
    web_error: String,
    first_run: bool,
    /// BrandMeister's hotspot port (its master list has none): the wizard sets it.
    bm_default_port: u16,
}

#[tauri::command]
fn snapshot(state: State<'_, Shared>) -> Snapshot {
    state.session.lock().unwrap().snapshot()
}

/// While a remote controls the station the local controls are view-only:
/// these still work (they change nothing on air).
fn allowed_while_remote(cmd: &Command) -> bool {
    matches!(cmd, Command::SetSpeakerMute { .. } | Command::SetGain { .. } | Command::AprsMarkRead | Command::Simulate { .. })
}

/// The error a local command gets while a remote controls the station; the
/// window answers it with the Take back control prompt.
const REMOTE_CONTROLLED: &str = "remoteControlled";

#[tauri::command]
fn command(state: State<'_, Shared>, cmd: Command) -> Result<Snapshot, String> {
    let remote = state.web.lock().unwrap().as_ref().is_some_and(|w| w.controller().is_some());
    if remote && !allowed_while_remote(&cmd) {
        return Err(REMOTE_CONTROLLED.into());
    }
    let now = state.now();
    let mut s = state.session.lock().unwrap();
    s.command(cmd, now)?;
    Ok(s.snapshot())
}

#[tauri::command]
fn get_config(state: State<'_, Shared>) -> Config {
    // Setup edits the saved settings, including any waiting for a reconnect.
    state.session.lock().unwrap().saved_config()
}

#[tauri::command]
fn save_config(app: tauri::AppHandle, state: State<'_, Shared>, config: Config) -> SaveOutcome {
    let out = state.session.lock().unwrap().save_config(config);
    if out.saved {
        apply_window_prefs(&app, &state);
        remote::restart(&state);
    }
    out
}

/// Serial ports present now, for the COM port pickers.
#[tauri::command(async)]
fn serial_ports() -> Vec<reddv_core::serial::PortInfo> {
    reddv_core::serial::Serial::ports()
}

#[tauri::command]
fn search_talkgroups(state: State<'_, Shared>, filter: String) -> Vec<Talkgroup> {
    state.session.lock().unwrap().search_talkgroups(&filter)
}

/// The BrandMeister masters for the master pickers: the downloaded master
/// list, or before the first download the copy built into RedDV, so the
/// setup wizard never has to wait for a download.
#[tauri::command(async)]
fn bm_masters(state: State<'_, Shared>) -> Vec<reddv_core::catalog::BmMaster> {
    let downloaded = reddv_core::lists_db::ListsDb::open(&state.data_dir)
        .map(|db| reddv_core::catalog::parse_bm_masters(&db.text("BMhosts.txt")))
        .unwrap_or_default();
    if downloaded.is_empty() { reddv_core::catalog::builtin_bm_masters() } else { downloaded }
}

#[tauri::command]
fn search_stations(state: State<'_, Shared>, prefix: String) -> Vec<Subscriber> {
    state.session.lock().unwrap().search_stations(&prefix)
}

#[tauri::command]
fn app_info(state: State<'_, Shared>) -> AppInfo {
    // The server lock first: never while holding the session's (see remote::Host).
    let web_url = state
        .web
        .lock()
        .unwrap()
        .as_ref()
        .map(|w| format!("{}://localhost:{}/listen/", if w.config().tls.is_some() { "https" } else { "http" }, w.port()))
        .unwrap_or_default();
    let s = state.session.lock().unwrap();
    AppInfo {
        data_dir: state.data_dir.display().to_string(),
        settings_path: s.store().settings_path().display().to_string(),
        web_url,
        web_error: state.web_error.lock().unwrap().clone(),
        first_run: state.first_run && !s.store().has_settings(),
        bm_default_port: reddv_core::dmr::DEFAULT_PORT,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioDevices {
    inputs: Vec<String>,
    outputs: Vec<String>,
    input: String,
    output: String,
}

#[tauri::command(async)]
fn audio_devices(state: State<'_, Shared>) -> AudioDevices {
    let (input, output) = {
        let s = state.session.lock().unwrap();
        (s.user().sound_in.clone(), s.user().sound_out.clone())
    };
    AudioDevices { inputs: audio::input_names(), outputs: audio::output_names(), input, output }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum NoiseRequest {
    /// Button pressed: start the test, or stop it while it runs.
    Press,
    /// Button released: a click keeps the 5 s test; after a hold, play back now.
    Release,
}

/// `action`: `press` or `release` of the Test button.
#[tauri::command]
fn noise_test(state: State<'_, Shared>, action: String) -> Result<(), String> {
    let req = match action.as_str() {
        "press" => NoiseRequest::Press,
        "release" => NoiseRequest::Release,
        other => return Err(format!("Unknown noise test action {other}")),
    };
    state.noise_requests.lock().unwrap().push(req);
    Ok(())
}

/// Search the call log for the Lastheard tab (newest first, at most 200).
#[tauri::command]
fn search_calls(state: State<'_, Shared>, query: String) -> Vec<reddv_core::calllog::CallEntry> {
    state.session.lock().unwrap().search_call_log(&query, 200)
}

#[tauri::command]
fn set_audio_device(state: State<'_, Shared>, input: Option<String>, output: Option<String>) {
    state.session.lock().unwrap().set_sound_devices(input, output);
    *state.audio_generation.lock().unwrap() += 1;
}

// ------------------------------------------------------------ Talkgroups panel

/// One talkgroup request at a time (desktop and remotes together): each is
/// one or two web requests, and TGIF asks clients not to pile them up.
static TG_BUSY: Mutex<()> = Mutex::new(());

/// Carry out a Talkgroups panel request (`tgRefresh`, `tgLink`, …) and
/// fetch the panel once. Blocking: web requests to
/// BrandMeister or TGIF happen here, without holding the session.
pub(crate) fn talkgroups(state: &AppState, request: &serde_json::Value) -> Result<serde_json::Value, String> {
    use reddv_core::talkgroups::{handle, Apis, Request};
    let req = Request::from_json(request)?;
    let Ok(_busy) = TG_BUSY.try_lock() else {
        return Err("A talkgroup request is already running; try again in a moment.".into());
    };
    let (panel, message) = handle(
        &req,
        || state.session.lock().unwrap().talkgroup_context(),
        |cmd| state.session.lock().unwrap().command(cmd, state.now()),
        |p| {
            let s = state.session.lock().unwrap();
            p.fill_names(|tg| s.talkgroup_name(tg));
        },
        &Apis::default(),
    )?;
    Ok(serde_json::json!({ "panel": panel, "message": message }))
}

#[tauri::command(async)]
fn tg_request(state: State<'_, Shared>, request: serde_json::Value) -> Result<serde_json::Value, String> {
    talkgroups(&state, &request)
}

fn update_source(state: &AppState) -> reddv_core::update::UpdateSource {
    let setting = state.session.lock().unwrap().config().update_source.clone();
    let exe = std::env::current_exe().ok();
    reddv_core::update::UpdateSource::resolve(&setting, exe.as_deref().and_then(|e| e.parent()))
}

/// Start an Update batch in the background. Returns false if one is running.
/// `missing_only`: the first-start fetch, which only fetches files not here yet.
pub(crate) fn start_update(state: &Shared, groups: Vec<reddv_core::update::Group>, missing_only: bool) -> bool {
    let source = update_source(state);
    {
        let mut p = state.update.lock().unwrap();
        if p.running || groups.is_empty() {
            return false;
        }
        let finished = p.finished;
        let items = reddv_core::update::batch_items(&groups, &state.data_dir, missing_only);
        *p = reddv_core::update::Progress::start_items(&groups, &items, &source);
        p.finished = finished;
    }
    let st = state.clone();
    std::thread::spawn(move || {
        let base = st.update.lock().unwrap().finished;
        let items = reddv_core::update::batch_items(&groups, &st.data_dir, missing_only);
        let callsign = st.session.lock().unwrap().config().my_call.clone();
        let done = reddv_core::update::run_items(&groups, &items, &source, &st.data_dir, &callsign, |p| {
            let mut cur = p.clone();
            cur.finished += base;
            *st.update.lock().unwrap() = cur;
        });
        if done.rows.iter().any(|r| matches!(r.status, reddv_core::update::Status::Done(_))) {
            st.session.lock().unwrap().reload_data();
        }
    });
    true
}

/// Age in days of the caller lists, when RedDV should offer to update them
/// at start (a month or more old).
#[tauri::command]
fn caller_lists_stale(state: State<'_, Shared>) -> Option<u64> {
    reddv_core::update::caller_list_age_days(&state.data_dir).filter(|d| *d >= reddv_core::update::CALLER_LIST_STALE_DAYS)
}

/// Daily lists that an Update would skip now, as (file, reason).
#[tauri::command]
fn update_waits(state: State<'_, Shared>) -> Vec<(String, String)> {
    reddv_core::update::daily_waits(&state.data_dir, &update_source(&state))
}

/// The Update menu's groups: one by name, or every group with `all`.
pub(crate) fn update_groups(group: &str) -> Result<Vec<reddv_core::update::Group>, String> {
    use reddv_core::update::Group;
    if group == "all" {
        return Ok(Group::ALL.to_vec());
    }
    Ok(vec![serde_json::from_value(serde_json::Value::String(group.to_owned())).map_err(|_| format!("Unknown update {group}"))?])
}

/// Run the Update batch for one menu group, or every group with `all`.
#[tauri::command]
fn update_start(state: State<'_, Shared>, group: String) -> Result<(), String> {
    let groups = update_groups(&group)?;
    if start_update(&state, groups, false) {
        Ok(())
    } else {
        Err("An update is already running.".into())
    }
}

#[tauri::command]
fn update_progress(state: State<'_, Shared>) -> reddv_core::update::Progress {
    state.update.lock().unwrap().clone()
}

#[tauri::command]
fn open_web_monitor(app: tauri::AppHandle, state: State<'_, Shared>) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let (port, tls) = {
        let w = state.web.lock().unwrap();
        let w = w.as_ref().ok_or("Remote access is off. Turn it on in Setup › Remote control.")?;
        (w.port(), w.config().tls.is_some())
    };
    let scheme = if tls { "https" } else { "http" };
    app.opener().open_url(format!("{scheme}://localhost:{port}/listen/"), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn exit_app(app: tauri::AppHandle, state: State<'_, Shared>) {
    shutdown(&app, &state);
    app.exit(0);
}

/// Whether a window placed at (x, y) would show its title bar on a connected
/// monitor. A saved position can be off every screen: a monitor since
/// unplugged, or a minimised window's parking spot saved by an older build.
fn on_a_monitor(w: &tauri::WebviewWindow, x: i32, y: i32) -> bool {
    let width = w.outer_size().map(|s| s.width as i32).unwrap_or(800);
    // A grab point near the top-left of the title bar, inset from the edges.
    let (gx, gy) = (x + width.min(200) / 2, y + 16);
    w.available_monitors().unwrap_or_default().iter().any(|m| {
        let (p, s) = (m.position(), m.size());
        gx >= p.x && gx < p.x + s.width as i32 && gy >= p.y && gy < p.y + s.height as i32
    })
}

fn shutdown(app: &tauri::AppHandle, state: &Shared) {
    let now = state.now();
    let mut s = state.session.lock().unwrap();
    if let Some(w) = app.get_webview_window("main") {
        // A minimised window reports Windows' parking spot (-32000,-32000):
        // keep the last real position instead.
        if !w.is_minimized().unwrap_or(false) {
            if let Ok(p) = w.outer_position() {
                s.set_window_position(p.x, p.y);
            }
        }
    }
    s.shutdown(now);
    drop(s);
    if let Some(w) = state.web.lock().unwrap().take() {
        w.stop();
    }
}

/// After settings were saved (Setup or the Data manager): apply what takes
/// effect at once outside the session.
pub(crate) fn settings_saved(app: &tauri::AppHandle, state: &Shared) {
    apply_window_prefs(app, state);
    remote::restart(state);
}

fn apply_window_prefs(app: &tauri::AppHandle, state: &Shared) {
    let top = state.session.lock().unwrap().config().always_on_top;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_always_on_top(top);
    }
}

// ------------------------------------------------------------ remote access

/// Received and transmitted audio for the monitor: summed (saturating) where
/// both have a block, the rest of the longer one as it is.
fn mix_blocks(a: &[[i16; 160]], b: &[[i16; 160]]) -> Vec<[i16; 160]> {
    (0..a.len().max(b.len()))
        .map(|i| match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) => std::array::from_fn(|k| x[k].saturating_add(y[k])),
            (Some(x), None) => *x,
            (None, Some(y)) => *y,
            (None, None) => [0; 160],
        })
        .collect()
}

// ------------------------------------------------------------ main loop

fn ureq_agent() -> reddv_core::bm_api::Agent {
    reddv_core::bm_api::agent()
}

/// Data directory: `REDDV_DATA_DIR`, else the local application data folder
/// (`%LOCALAPPDATA%\RedDV` on Windows, `~/.local/share/RedDV` on Linux,
/// `~/Library/Application Support/RedDV` on macOS), else `~/RedDV`.
/// Not Documents: OneDrive often syncs it, which locks or duplicates live databases.
fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("REDDV_DATA_DIR") {
        return PathBuf::from(d);
    }
    dirs::data_local_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from(".")).join("RedDV")
}

/// Runs on its own thread: ticks the session and owns the sound streams
/// (cpal streams are not `Send` on every platform).
fn run_session(state: Shared, handle: tauri::AppHandle) {
    let mut last = serde_json::Value::Null;
    let mut out: Option<audio::Output> = None;
    let mut mic: Option<audio::Input> = None;
    let mut generation = u64::MAX;
    let mut audio_error = String::new();
    let mut audio_retry_at = 0u64;
    // Noise test: a microphone or speaker opened only for the test while the
    // device is off, the last recording, and what is left to play.
    let mut test_mic: Option<audio::Input> = None;
    let mut test_out: Option<audio::Output> = None;
    // Test playback: the original, then the cleaned copy.
    let mut playback: std::collections::VecDeque<[i16; 160]> = Default::default();
    let mut then_cleaned: Vec<i16> = Vec::new();
    // When the press that started the recording began, until it is released.
    let mut test_pressed: Option<Instant> = None;
    let mut web_refresh = Instant::now();
    let mut web_ticks: u64 = 0;
    let mut cert_stamp = certs::mine_stamp(&state.data_dir);
    let mut web_last_publish = Instant::now();
    // The activity panel's meters: the audio heard and the audio transmitted
    // (reddv_core::level), on a clock of their own.
    let meter_clock = Instant::now();
    let (mut meter_sent, mut last_meters) = (Instant::now(), serde_json::Value::Null);
    let (mut rx_meter, mut tx_meter, mut mic_meter) = (reddv_core::level::LevelMeter::default(), reddv_core::level::LevelMeter::default(), reddv_core::level::LevelMeter::default());
    let (found_tx, found_rx) = std::sync::mpsc::channel::<reddv_core::catalog::Subscriber>();
    let (tg_tx, tg_rx) = std::sync::mpsc::channel::<String>();
    // BrandMeister talkgroup names: checked at start and hourly, fetched once a day.
    let mut tg_checked: Option<Instant> = None;
    let dev_cache = matches!(update_source(&state), reddv_core::update::UpdateSource::Cache(_));
    let mut was_controlled = false;
    // The OS's view of our sound devices, away from the 20 ms loop: COM calls
    // can be slow when devices change.
    {
        let st = state.clone();
        std::thread::spawn(move || loop {
            let (i, o) = {
                let s = st.session.lock().unwrap();
                (s.user().sound_in.clone(), s.user().sound_out.clone())
            };
            let found = (os_audio::endpoint(true, &o), os_audio::endpoint(false, &i));
            *st.os_audio.lock().unwrap() = found;
            std::thread::sleep(Duration::from_secs(2));
        });
    }
    loop {
        std::thread::sleep(TICK);
        let now = state.now();
        // Who controls the station remotely (taken before the session lock:
        // see remote::Host for the lock order).
        let controller = state.web.lock().unwrap().as_ref().and_then(|w| w.controller());
        let controlled = controller.is_some();
        if was_controlled && !controlled {
            // The remote session ended: the local speaker goes back to normal.
            state.local_monitor.store(false, Ordering::Relaxed);
            state.remote_mic.lock().unwrap().reset();
        }
        was_controlled = controlled;
        let mut s = state.session.lock().unwrap();
        s.set_remote_controlled(controlled);
        {
            let (spk, mic) = state.os_audio.lock().unwrap().clone();
            s.set_os_audio(spk, mic);
        }
        s.tick(now);
        let snap = s.snapshot();
        // Open sound devices while the device is on; close them when it goes off.
        let gen = *state.audio_generation.lock().unwrap();
        let want = snap.serial_on && snap.device_detected;
        if !want {
            out = None;
            mic = None;
        } else if gen != generation || (out.is_none() && now >= audio_retry_at) {
            generation = gen;
            // An unplugged device is retried every 5 s, not every tick.
            audio_retry_at = now + 5_000;
            let (i, o) = (s.user().sound_in.clone(), s.user().sound_out.clone());
            audio_error.clear();
            out = audio::Output::open(Some(&o)).map_err(|e| audio_error = format!("Speaker: {e}")).ok();
            mic = if snap.ambe_controls_enabled {
                audio::Input::open(Some(&i), NoiseLevel::parse(&snap.noise_level)).map_err(|e| audio_error = format!("Microphone: {e}")).ok()
            } else {
                None
            };
        }
        // What we transmit, for the browser monitor (Setup › Remote control).
        let mut tx_audio: Vec<[i16; 160]> = Vec::new();
        let send_tx = snap.transmitting && s.config().web_include_tx && s.config().enable_web;
        if let Some(m) = &mic {
            m.set_level(NoiseLevel::parse(&snap.noise_level));
            for b in m.take() {
                // While a remote controls, the local microphone is not used.
                if controlled {
                    continue;
                }
                s.feed_mic(now, &b);
                let t = meter_clock.elapsed().as_millis() as u64;
                mic_meter.push(&b, t);
                if snap.transmitting {
                    tx_meter.push(&b, t);
                }
                if send_tx {
                    tx_audio.push(b);
                }
            }
        }
        if controlled {
            let buffer = s.config().web_buffer_ms;
            let blocks = if snap.ptt { state.remote_mic.lock().unwrap().due(NoiseLevel::parse(&snap.noise_level), buffer) } else { Vec::new() };
            for b in blocks {
                s.feed_remote_mic(now, &b);
                if snap.transmitting {
                    tx_meter.push(&b, meter_clock.elapsed().as_millis() as u64);
                }
                if send_tx {
                    tx_audio.push(b);
                }
            }
        }
        // Remote access housekeeping, every 5 s: an installed certificate
        // replaced on disk (e.g. by a Let's Encrypt renewal) is loaded; every
        // minute a "My local network" rule follows the PC's networks.
        if web_refresh.elapsed() >= Duration::from_secs(5) {
            web_refresh = Instant::now();
            web_ticks += 1;
            let (on, tls, access) = (s.config().enable_web, s.config().web_tls.clone(), s.config().web_access.clone());
            if on && tls == "mine" {
                let stamp = certs::mine_stamp(&state.data_dir);
                if stamp != cert_stamp {
                    if cert_stamp.is_some() {
                        // The server lock only without the session's (see remote::Host).
                        drop(s);
                        let res = certs::load_mine(&state.data_dir).and_then(|m| state.web.lock().unwrap().as_ref().map(|w| w.set_tls(&m)).unwrap_or(Ok(())));
                        *state.web_error.lock().unwrap() = match res {
                            Ok(()) => String::new(),
                            Err(e) => format!("The new certificate was not used (the previous one stays): {e}"),
                        };
                        s = state.session.lock().unwrap();
                    }
                    cert_stamp = stamp;
                }
            }
            if on && access == "subnet" && web_ticks.is_multiple_of(12) {
                drop(s);
                remote::restart(&state);
                s = state.session.lock().unwrap();
            }
        }
        {
            let requests: Vec<NoiseRequest> = std::mem::take(&mut *state.noise_requests.lock().unwrap());
            let mut view = state.noise_test.lock().unwrap();
            let stop = |view: &mut NoiseTestView, msg: &str| {
                view.state = "idle".into();
                view.message = msg.into();
            };
            for req in requests {
                let active = mic.as_ref().or(test_mic.as_ref());
                if req == NoiseRequest::Release {
                    // Only the release of the press that started this recording counts.
                    if let (Some(at), Some(m)) = (test_pressed.take(), active) {
                        if view.state == "recording" {
                            let held = at.elapsed().as_millis() as u64;
                            m.limit_test(if held < NOISE_TEST_HOLD_MS { NOISE_TEST_MS } else { 0 });
                        }
                    }
                    continue;
                }
                if view.state != "idle" {
                    // Stop: drop the recording or the rest of the playback.
                    playback.clear();
                    then_cleaned.clear();
                    test_mic = None;
                    test_out = None;
                    test_pressed = None;
                    stop(&mut view, "Test stopped.");
                    continue;
                }
                if mic.is_none() && test_mic.is_none() {
                    let name = s.user().sound_in.clone();
                    match audio::Input::open(Some(&name), NoiseLevel::parse(&snap.noise_level)) {
                        Ok(m) => test_mic = Some(m),
                        Err(e) => stop(&mut view, &format!("Microphone: {e}")),
                    }
                }
                if let Some(m) = mic.as_ref().or(test_mic.as_ref()) {
                    // Up to the hold limit; a quick release cuts it to 5 s.
                    m.start_test(NOISE_TEST_MAX_MS);
                    test_pressed = Some(Instant::now());
                    view.state = "recording".into();
                    view.message = format!("Recording {} s: talk as you would on air, with your usual background noise…", NOISE_TEST_MS / 1000);
                }
            }
            if let (Some(at), "recording") = (test_pressed, view.state.as_str()) {
                let held = at.elapsed().as_millis() as u64;
                if held >= NOISE_TEST_HOLD_MS {
                    view.message = format!("Recording while you hold: {} s (up to {} s). Release to play it back.", held / 1000, NOISE_TEST_MAX_MS / 1000);
                }
            }
            if view.state == "recording" {
                if let Some(t) = mic.as_ref().or(test_mic.as_ref()).and_then(|m| m.take_test()) {
                    test_mic = None;
                    // Held to the 20 s limit: the later release is ignored.
                    test_pressed = None;
                    if out.is_none() && test_out.is_none() {
                        let name = s.user().sound_out.clone();
                        match audio::Output::open(Some(&name)) {
                            Ok(o) => test_out = Some(o),
                            Err(e) => stop(&mut view, &format!("Speaker: {e}")),
                        }
                    }
                    if view.state == "recording" {
                        playback = t.original.chunks_exact(160).map(|c| c.try_into().unwrap()).collect();
                        then_cleaned = t.cleaned;
                        view.level = t.level.label().into();
                        view.state = "original".into();
                        view.message = "Playing without noise reduction…".into();
                    }
                } else if mic.is_none() && test_mic.is_none() {
                    stop(&mut view, "The test stopped: the microphone closed.");
                }
            }
            if let Some(o) = out.as_ref().or(test_out.as_ref()) {
                // Keep about 0.3 s queued.
                while o.queued() < 2_400 {
                    let Some(b) = playback.pop_front() else { break };
                    o.push(&b);
                }
                if playback.is_empty() && o.queued() == 0 {
                    if view.state == "original" {
                        playback = then_cleaned.chunks_exact(160).map(|c| c.try_into().unwrap()).collect();
                        then_cleaned.clear();
                        view.state = "cleaned".into();
                        view.message = format!("Playing with noise reduction ({})…", view.level);
                    } else if view.state == "cleaned" {
                        test_out = None;
                        let msg = format!("Done: you heard it without, then with noise reduction ({}).", view.level);
                        stop(&mut view, &msg);
                    }
                }
            } else if view.state == "original" || view.state == "cleaned" {
                playback.clear();
                stop(&mut view, "The test stopped: no speaker.");
            }
        }
        for id in s.take_lookups() {
            let tx = found_tx.clone();
            std::thread::spawn(move || {
                if let Ok(Some(sub)) = reddv_core::radioid::lookup(id) {
                    let _ = tx.send(sub);
                }
            });
        }
        while let Ok(sub) = found_rx.try_recv() {
            s.learn_subscriber(sub);
        }
        if tg_checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(3_600)) {
            tg_checked = Some(Instant::now());
            // The development cache stands in for every download, this one included.
            if s.talkgroups_need_refresh() && !dev_cache {
                let tx = tg_tx.clone();
                std::thread::spawn(move || {
                    let agent = ureq_agent();
                    let body = agent.get("https://api.brandmeister.network/v2/talkgroup").call().ok().and_then(|r| r.into_string().ok());
                    if let Some(body) = body {
                        let _ = tx.send(body);
                    }
                });
            }
        }
        if let Ok(body) = tg_rx.try_recv() {
            s.set_talkgroups(&body);
        }
        let pcm = s.take_pcm();
        let meter_now = meter_clock.elapsed().as_millis() as u64;
        for b in &pcm {
            rx_meter.push(b, meter_now);
        }
        if !snap.transmitting {
            tx_meter.reset();
        }
        // While a remote controls, the local speaker is muted unless the
        // operator monitors here (which never affects the remote).
        let muted = if controlled { !state.local_monitor.load(Ordering::Relaxed) } else { s.speaker_muted() };
        drop(s);
        if let Some(w) = state.web.lock().unwrap().as_ref() {
            // Both sides of a QSO: received audio and our own transmission,
            // mixed where they overlap.
            for (i, b) in mix_blocks(&pcm, &tx_audio).iter().enumerate() {
                // Our own transmission is marked so the talking device does not play it back.
                if i < tx_audio.len() {
                    w.broadcast_own_tx(b);
                } else {
                    w.broadcast_audio(b);
                }
            }
        }
        if let (Some(o), false) = (&out, muted) {
            for b in &pcm {
                o.push(b);
            }
        }
        let mut value = serde_json::to_value(&snap).unwrap_or_default();
        if let Some(obj) = value.as_object_mut() {
            obj.insert("audioError".into(), audio_error.clone().into());
            obj.insert("speakerDevice".into(), out.as_ref().map(|o| o.device.clone()).unwrap_or_default().into());
            obj.insert("micDevice".into(), mic.as_ref().map(|m| m.device.clone()).unwrap_or_default().into());
            obj.insert("noiseTest".into(), serde_json::to_value(&*state.noise_test.lock().unwrap()).unwrap_or_default());
            let web = state.web.lock().unwrap();
            obj.insert("webClients".into(), web.as_ref().map(|w| w.listener_count()).unwrap_or(0).into());
            obj.insert("webOn".into(), web.is_some().into());
            obj.insert("webRequests".into(), serde_json::to_value(web.as_ref().map(|w| w.requests()).unwrap_or_default()).unwrap_or_default());
            obj.insert("webError".into(), state.web_error.lock().unwrap().clone().into());
            obj.insert("remoteControl".into(), serde_json::to_value(&controller).unwrap_or_default());
            obj.insert("controlBlockedS".into(), web.as_ref().and_then(|w| w.control_blocked_for()).into());
            obj.insert("localMonitor".into(), state.local_monitor.load(Ordering::Relaxed).into());
            // The console state for remote sessions: whole on (re)start, then
            // only what changed, at most 10 times a second.
            if let Some(w) = web.as_ref() {
                if web_last_publish.elapsed() >= Duration::from_millis(100) {
                    let update = serde_json::to_value(&*state.update.lock().unwrap()).unwrap_or_default();
                    let now_state = remote::console_state(&serde_json::to_value(&snap).unwrap_or_default(), w.listener_count(), controller.as_ref(), &update);
                    let mut published = state.web_published.lock().unwrap();
                    match published.as_ref() {
                        None => w.publish_state(&now_state.to_string(), None),
                        Some(old) => {
                            if let Some(p) = remote::merge_patch(old, &now_state) {
                                w.publish_state(&now_state.to_string(), Some(&p.to_string()));
                            }
                        }
                    }
                    *published = Some(now_state);
                    web_last_publish = Instant::now();
                }
            }
            obj.insert("update".into(), serde_json::to_value(&*state.update.lock().unwrap()).unwrap_or_default());
        }
        if value != last {
            let _ = handle.emit("snapshot", &value);
            last = value;
        }
        // Meter positions 0–1 every 50 ms, as their own small event (the
        // snapshot is sent only when something changes). Desktop only: the
        // remote API's levels are unchanged.
        if meter_sent.elapsed() >= Duration::from_millis(50) {
            meter_sent = Instant::now();
            let m = serde_json::json!({
                "rx": (rx_meter.position_at(meter_now) * 100.0).round(),
                "mic": (mic_meter.position_at(meter_now) * 100.0).round(),
                "tx": if snap.transmitting { serde_json::Value::from((tx_meter.position_at(meter_now) * 100.0).round()) } else { serde_json::Value::Null },
            });
            if m != last_meters {
                let _ = handle.emit("meters", &m);
                last_meters = m;
            }
        }
    }
}

/// Show command-line output in the console RedDV was started from (the
/// Windows build is a GUI program, which has no console of its own).
fn attach_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(process_id: u32) -> i32;
        }
        // ATTACH_PARENT_PROCESS
        unsafe {
            AttachConsole(u32::MAX);
        }
    }
}

fn main() {
    // `reddv --install-cert <fullchain.pem> <privkey.pem>`: for renewal tools.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(instance::ASK_ARG) {
        instance::ask_and_exit();
    }
    if args.first().map(String::as_str) == Some("--install-cert") {
        attach_console();
        std::process::exit(certs::install_cli(&data_dir(), &args[1..]));
    }
    // The first argument, when given, names the settings file inside the data directory.
    let settings_name = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let dir = data_dir();
    let data_only = std::env::args().skip(1).any(|a| a == "--data");
    // Already running for this data folder (often just minimised)? Ask before
    // anything opens a database, a port or a device.
    let claim = if data_only {
        None
    } else {
        match instance::check(&dir) {
            instance::Check::First(c) => Some(c),
            instance::Check::Unknown => None,
            instance::Check::Running(r) => match instance::ask() {
                instance::Choice::Switch => {
                    r.show();
                    return;
                }
                instance::Choice::Another => None,
                instance::Choice::Cancel => return,
            },
        }
    };
    let store = DataStore::new(&dir, settings_name.as_deref());
    let first_run = !store.has_settings();
    let mut session = Session::new(store, Box::new(SystemClock));
    // The radio modem path is parked: Setup does
    // not offer it, and a saved one becomes the AMBE vocoder on a COM port.
    // The core keeps the radio modem code (and its tests) for when it returns.
    if session.config().device == reddv_core::model::DeviceKind::Radio {
        let mut cfg = session.config().clone();
        cfg.device = reddv_core::model::DeviceKind::AmbeSerial;
        session.save_config(cfg);
    }
    // Plugins for every user of the PC sit in `plugins` beside reddv.exe.
    let system_plugins = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("plugins")));
    session.set_system_plugins_dir(system_plugins, 0);
    // Link prompts: `voice\en_gb.pcm` (speaker) and `voice\en_gb.ambe` (D-STAR modem), per user first, then beside reddv.exe.
    let mut voice = vec![dir.join("voice")];
    voice.extend(std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("voice"))));
    // Development builds also find the repository's prompts. Not compiled into
    // release builds, which would otherwise contain the build's checkout path.
    #[cfg(debug_assertions)]
    voice.push(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/voice"));
    session.set_voice_dirs(&voice);
    let state: Shared = Arc::new(AppState {
        session: Mutex::new(session),
        start: Instant::now(),
        data_dir: dir,
        audio_generation: Mutex::new(0),
        web: Mutex::new(None),
        web_error: Mutex::new(String::new()),
        web_published: Mutex::new(None),
        update: Mutex::new(Default::default()),
        first_run,
        data_only,
        noise_test: Mutex::new(NoiseTestView { state: "idle".into(), ..Default::default() }),
        noise_requests: Mutex::new(Vec::new()),
        remote_mic: Mutex::new(remote::RemoteMic::default()),
        local_monitor: AtomicBool::new(false),
        os_audio: Mutex::new((None, None)),
    });

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(state.clone())
        .invoke_handler(tauri::generate_handler![
            snapshot,
            command,
            get_config,
            save_config,
            search_talkgroups,
            serial_ports,
            search_stations,
            bm_masters,
            app_info,
            audio_devices,
            set_audio_device,
            tg_request,
            update_start,
            update_waits,
            caller_lists_stale,
            update_progress,
            open_web_monitor,
            remote::remote_status,
            remote::remote_devices,
            remote::remote_invite,
            remote::remote_ip_rule,
            remote::remote_device_update,
            remote::remote_device_revoke,
            remote::remote_device_suspend,
            remote::remote_answer,
            remote::security_log,
            remote::password_strength,
            remote::totp_begin,
            remote::totp_confirm,
            remote::totp_disable,
            remote::cert_new,
            remote::cert_export,
            remote::cert_install,
            remote::remote_take_back,
            remote::remote_unblock,
            remote::remote_monitor,
            remote::remote_forget_remembered,
            remote::new_instance_id,
            remote::remote_add_phone,
            remote::remote_revoke_apps,
            noise_test,
            search_calls,
            data_manager::open_data_manager,
            data_manager::dm_calls,
            data_manager::dm_delete_calls,
            data_manager::dm_export_calls,
            data_manager::dm_lists,
            data_manager::dm_list_entries,
            data_manager::dm_save_entry,
            data_manager::dm_delete_entry,
            data_manager::dm_settings,
            data_manager::dm_set_setting,
            data_manager::dm_export_settings,
            data_manager::dm_import_settings,
            exit_app
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Some(c) = claim {
                c.serve(handle.clone());
            }
            if let Some(w) = app.get_webview_window("main") {
                let pos = state.session.lock().unwrap().user().window_position;
                if let Some((x, y)) = pos.filter(|&(x, y)| on_a_monitor(&w, x, y)) {
                    let _ = w.set_position(PhysicalPosition::new(x, y));
                }
            }
            if state.data_only {
                // Only the Data manager: the main window stays hidden and nothing starts.
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
                data_manager::open_window(&handle).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            } else {
                apply_window_prefs(&handle, &state);
                remote::restart(&state);
                // RedDV ships without lists: fetch whatever is missing on first run.
                let missing = reddv_core::update::missing(&state.data_dir);
                if !missing.is_empty() {
                    start_update(&state, missing, true);
                }
            }
            let ticker = state.clone();
            std::thread::Builder::new().name("reddv-session".into()).spawn(move || run_session(ticker, handle))?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                let app = window.app_handle();
                let state: State<'_, Shared> = app.state();
                // Closing the Data manager closes only it, unless it is all that runs.
                if window.label() == data_manager::LABEL && !state.data_only {
                    return;
                }
                if let Some(w) = app.get_webview_window(data_manager::LABEL).filter(|_| window.label() == "main") {
                    let _ = w.close();
                }
                shutdown(app, &state);
                if state.data_only {
                    app.exit(0);
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("RedDV failed to start");
}
