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

//! Live sessions: one per signed-in client connection (a WebSocket, or in
//! HTTP mode an event stream with its audio stream and posted messages).
//! Each has its own queues; publishing never waits on a slow client.

use crate::auth::{self, Ctx};
use crate::conn::{would_block, Conn};
use crate::http::{Head, Response, TEXT};
use crate::ws::{self, Msg};
use crate::{ControlMsg, Shared};
use reddv_core::remote_store::now_ms;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Text messages queued per session before it falls back to a whole state.
const TEXT_QUEUE: usize = 200;
/// Audio frames queued per session (half a second).
const AUDIO_QUEUE: usize = 25;
/// How long a connection's read waits before doing other work.
const POLL: Duration = Duration::from_millis(20);
/// Keep-alive comment on the event stream.
const SSE_KEEPALIVE_MS: i64 = 15_000;
/// Grace after the event stream closes before an HTTP-mode session goes.
const HTTP_ATTACH_GRACE_MS: i64 = 5_000;

#[derive(Debug, Clone)]
pub(crate) struct Ending {
    pub code: u16,
    pub reason: &'static str,
    pub message: String,
    /// Seconds until the client may try again (a block at the station).
    pub retry_after_s: Option<u64>,
}

pub(crate) struct Live {
    pub id: u64,
    pub token: String,
    pub level: &'static str,
    pub device_id: Option<String>,
    pub device_name: String,
    pub client: IpAddr,
    /// Idle timeout; `None` when off.
    pub idle_ms: Option<i64>,
    pub last_active: AtomicU64,
    pub text: Mutex<VecDeque<Arc<str>>>,
    pub audio: Mutex<VecDeque<Arc<[u8]>>>,
    pub audio_on: AtomicBool,
    /// Hello received: state and audio flow.
    pub ready: AtomicBool,
    pub ending: Mutex<Option<Ending>>,
    pub buffer_ms: AtomicU32,
    /// `websocket` or `http`.
    pub mode: &'static str,
    /// HTTP mode: the event stream is attached.
    pub attached: AtomicBool,
    pub detached_at: AtomicU64,
    /// Received audio codec agreed in the hello ([`crate::CODEC_PCM`] or [`crate::CODEC_OPUS`]).
    pub codec: AtomicU8,
    /// The microphone: an Opus decoder (made on the first Opus frame) and the last sequence number.
    pub mic: Mutex<MicIn>,
}

#[derive(Default)]
pub(crate) struct MicIn {
    dec: Option<opus::Decoder>,
    last_seq: Option<u16>,
}

/// Lost Opus microphone frames up to this many are concealed (libopus PLC).
const MIC_CONCEAL_MAX: u16 = 3;

impl Live {
    fn push_text(&self, msg: Arc<str>) {
        if let Ok(mut q) = self.text.lock() {
            q.push_back(msg);
        }
    }
    fn end(&self, code: u16, reason: &'static str, message: &str) {
        self.end_retry(code, reason, message, None);
    }
    fn end_retry(&self, code: u16, reason: &'static str, message: &str, retry_after_s: Option<u64>) {
        if let Ok(mut e) = self.ending.lock() {
            e.get_or_insert(Ending { code, reason, message: message.to_owned(), retry_after_s });
        }
    }
    fn ending(&self) -> Option<Ending> {
        self.ending.lock().ok().and_then(|e| e.clone())
    }
    fn idle_expired(&self) -> bool {
        self.idle_ms.is_some_and(|ms| now_ms() - self.last_active.load(Ordering::Relaxed) as i64 >= ms)
    }
}

#[derive(Default)]
pub(crate) struct Registry {
    list: Mutex<Vec<Arc<Live>>>,
    next: AtomicU64,
}

impl Registry {
    fn add(&self, live: Arc<Live>) {
        if let Ok(mut l) = self.list.lock() {
            l.push(live);
        }
    }
    fn remove(&self, id: u64) {
        if let Ok(mut l) = self.list.lock() {
            l.retain(|x| x.id != id);
        }
    }
    fn find(&self, token: &str, mode: &str) -> Option<Arc<Live>> {
        self.list.lock().ok()?.iter().rev().find(|x| x.token == token && x.mode == mode).cloned()
    }
    fn each(&self, mut f: impl FnMut(&Arc<Live>)) {
        if let Ok(l) = self.list.lock() {
            l.iter().for_each(&mut f);
        }
    }
    pub fn info(&self) -> Vec<crate::SessionInfo> {
        self.list
            .lock()
            .map(|l| {
                l.iter()
                    .map(|x| crate::SessionInfo { level: x.level.into(), device: x.device_name.clone(), address: x.client.to_string(), mode: x.mode.into() })
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn count(&self, level: &str) -> usize {
        self.list.lock().map(|l| l.iter().filter(|x| x.level == level).count()).unwrap_or(0)
    }
    pub fn publish(&self, full: &Arc<str>, patch: Option<&str>) {
        let patch_msg: Option<Arc<str>> = patch.map(|p| Arc::from(format!("{{\"type\":\"patch\",\"patch\":{p}}}")));
        let full_msg: Arc<str> = Arc::from(format!("{{\"type\":\"state\",\"state\":{full}}}"));
        self.each(|l| {
            if !l.ready.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(mut q) = l.text.lock() {
                match &patch_msg {
                    Some(p) if q.len() < TEXT_QUEUE => q.push_back(p.clone()),
                    _ => {
                        // Too far behind (or no patch): start again from the whole state.
                        q.retain(|m| !m.starts_with("{\"type\":\"patch\"") && !m.starts_with("{\"type\":\"state\""));
                        q.push_back(full_msg.clone());
                    }
                }
            }
        });
    }
    /// One frame to every session that hears audio, in its codec.
    pub fn audio(&self, pcm: Arc<[u8]>, opus: Option<Arc<[u8]>>) {
        self.each(|l| {
            if l.ready.load(Ordering::Relaxed) && l.audio_on.load(Ordering::Relaxed) {
                let frame = match (&opus, l.codec.load(Ordering::Relaxed)) {
                    (Some(o), crate::CODEC_OPUS) => o.clone(),
                    _ => pcm.clone(),
                };
                if let Ok(mut q) = l.audio.lock() {
                    if q.len() >= AUDIO_QUEUE {
                        q.pop_front();
                    }
                    q.push_back(frame);
                }
            }
        });
    }
    /// Sessions that want received audio in Opus now.
    pub fn opus_listeners(&self) -> usize {
        self.list
            .lock()
            .map(|l| l.iter().filter(|x| x.ready.load(Ordering::Relaxed) && x.audio_on.load(Ordering::Relaxed) && x.codec.load(Ordering::Relaxed) == crate::CODEC_OPUS).count())
            .unwrap_or(0)
    }
    pub fn end_level(&self, level: &str, code: u16, reason: &'static str, message: &str) {
        self.each(|l| {
            if l.level == level {
                l.end(code, reason, message);
            }
        });
    }
    pub fn end_token(&self, token: &str, code: u16, reason: &'static str, message: &str) {
        self.end_token_retry(token, code, reason, message, None);
    }
    pub fn end_token_retry(&self, token: &str, code: u16, reason: &'static str, message: &str, retry_after_s: Option<u64>) {
        self.each(|l| {
            if l.token == token {
                l.end_retry(code, reason, message, retry_after_s);
            }
        });
    }
    pub fn end_device(&self, device_id: &str, code: u16, reason: &'static str, message: &str) {
        self.each(|l| {
            if l.device_id.as_deref() == Some(device_id) {
                l.end(code, reason, message);
            }
        });
    }
}

fn new_live(ctx: &Ctx, a: &auth::Authed, level: &'static str, mode: &'static str) -> Arc<Live> {
    let cfg = ctx.shared.config();
    // Control's idle timeout belongs to the controller, across reconnects
    // (the watchdog in control.rs); listen's to each connection.
    let idle_min = if level == "control" { 0 } else { a.device.as_ref().and_then(|d| d.idle_minutes).unwrap_or(cfg.listen.idle_minutes) };
    Arc::new(Live {
        id: ctx.shared.sessions.next.fetch_add(1, Ordering::Relaxed),
        token: a.token.clone(),
        level,
        device_id: a.device.as_ref().map(|d| d.id.clone()),
        device_name: a.device.as_ref().map(|d| d.name.clone()).unwrap_or_default(),
        client: ctx.client.ip,
        idle_ms: (idle_min > 0).then_some(idle_min as i64 * 60_000),
        last_active: AtomicU64::new(now_ms() as u64),
        text: Mutex::new(VecDeque::new()),
        audio: Mutex::new(VecDeque::new()),
        audio_on: AtomicBool::new(false),
        ready: AtomicBool::new(false),
        ending: Mutex::new(None),
        buffer_ms: AtomicU32::new(cfg.buffer_ms),
        mode,
        attached: AtomicBool::new(mode == "http"),
        detached_at: AtomicU64::new(0),
        codec: AtomicU8::new(crate::CODEC_PCM),
        mic: Mutex::new(MicIn::default()),
    })
}

/// The `welcome` message and the whole state, after a hello.
fn welcome(shared: &Shared, live: &Live, codecs: &[String], audio: bool) -> Result<(), Ending> {
    if !codecs.iter().any(|c| c == "pcm") {
        return Err(Ending { code: 4400, reason: "badHello", message: "This client does not offer PCM audio.".into(), retry_after_s: None });
    }
    // The client's first choice that RedDV has (both).
    let opus = codecs.iter().find(|c| *c == "pcm" || *c == "opus").is_some_and(|c| c == "opus");
    live.codec.store(if opus { crate::CODEC_OPUS } else { crate::CODEC_PCM }, Ordering::Relaxed);
    let cfg = shared.config();
    let control = live.level == "control";
    let idle_s = if control {
        shared.control.idle_ms(&live.token).unwrap_or(0) / 1000
    } else {
        live.idle_ms.map(|ms| ms / 1000).unwrap_or(0)
    };
    let mut w = json!({
        "type": "welcome", "api": crate::API_VERSION, "level": live.level, "station": cfg.station,
        "codec": if opus { "opus" } else { "pcm" }, "rxRate": 8000, "micRate": 16000, "bufferMs": live.buffer_ms.load(Ordering::Relaxed),
        "session": { "idleTimeoutS": idle_s, "graceS": crate::control::GRACE_MS / 1000, "endsAt": Value::Null },
        "pttLimitS": Value::Null, "device": if live.device_name.is_empty() { Value::Null } else { live.device_name.clone().into() },
    });
    if control {
        w["instanceId"] = cfg.instance_id.clone().into();
        w["pttLimitS"] = cfg.ptt_limit_s.into();
        w["session"]["endsAt"] = shared.control.ends_at(&live.token).map(Value::from).unwrap_or(Value::Null);
    }
    live.push_text(Arc::from(w.to_string()));
    let state = shared.state.read().map(|s| s.clone()).unwrap_or_else(|_| Arc::from("{}"));
    live.push_text(Arc::from(format!("{{\"type\":\"state\",\"state\":{state}}}")));
    live.audio_on.store(audio, Ordering::Relaxed);
    live.ready.store(true, Ordering::Relaxed);
    Ok(())
}

/// Handle one client message. Replies go on the session's text queue.
fn handle(shared: &Shared, live: &Arc<Live>, text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    let reply = |v: Value| live.push_text(Arc::from(v.to_string()));
    let ok = || reply(json!({ "type": "result", "id": id, "ok": true }));
    let err = |code: &str, msg: &str| reply(json!({ "type": "result", "id": id, "ok": false, "error": code, "message": msg }));
    match m.get("type").and_then(Value::as_str).unwrap_or("") {
        "hello" => {
            let api = m.get("api").and_then(Value::as_u64).unwrap_or(0);
            if api != crate::API_VERSION as u64 {
                live.end(4400, "badHello", &format!("This station speaks API version {}; the client asked for {api}.", crate::API_VERSION));
                return;
            }
            let codecs: Vec<String> = m.get("codecs").and_then(Value::as_array).map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            let audio = m.get("audio").and_then(Value::as_bool).unwrap_or(true);
            if let Err(e) = welcome(shared, live, &codecs, audio) {
                live.end(e.code, e.reason, &e.message);
            }
        }
        "audio" => live.audio_on.store(m.get("on").and_then(Value::as_bool).unwrap_or(false), Ordering::Relaxed),
        "active" => {
            live.last_active.store(now_ms() as u64, Ordering::Relaxed);
            shared.control.active(&live.token);
        }
        "searchCalls" => {
            live.last_active.store(now_ms() as u64, Ordering::Relaxed);
            let q = m.get("query").and_then(Value::as_str).unwrap_or("");
            let rows = shared.host.search_calls(q);
            live.push_text(Arc::from(format!("{{\"type\":\"calls\",\"id\":{id},\"rows\":{rows}}}")));
        }
        "buffer" => {
            let station = shared.config().buffer_ms;
            let ms = m.get("ms").and_then(Value::as_u64).unwrap_or(station as u64).clamp(station as u64, 300) as u32;
            live.buffer_ms.store(ms, Ordering::Relaxed);
            reply(json!({ "type": "result", "id": id, "ok": true, "bufferMs": ms }));
        }
        "ping" => ok(),
        // The Talkgroups panel, read-only, for listeners too.
        "command" if m.get("command").and_then(|c| c.get("type")).and_then(Value::as_str) == Some("tgRefresh") => {
            live.last_active.store(now_ms() as u64, Ordering::Relaxed);
            talkgroups(shared, live, id, m.get("command").cloned().unwrap_or(Value::Null))
        }
        "command" | "ptt" | "heartbeat" | "reply" | "replyTo" if live.level != "control" => {
            err("notController", "Listening only: this session cannot change anything.")
        }
        "heartbeat" => shared.control.heartbeat(&live.token),
        kind @ ("command" | "ptt" | "reply" | "replyTo") => {
            if !shared.control.is(&live.token) {
                return err("notController", "This session no longer controls the station.");
            }
            shared.control.active(&live.token);
            let msg = match kind {
                "command" => {
                    let cmd = m.get("command").cloned().unwrap_or(Value::Null);
                    let t = cmd.get("type").and_then(Value::as_str).unwrap_or("");
                    if crate::TG_COMMANDS.contains(&t) {
                        return talkgroups(shared, live, id, cmd);
                    }
                    if !crate::REMOTE_COMMANDS.contains(&t) {
                        return err("notRemote", "That can only be done at the station.");
                    }
                    ControlMsg::Command(cmd)
                }
                "ptt" => ControlMsg::Ptt(m.get("on").and_then(Value::as_bool).unwrap_or(false)),
                "reply" => ControlMsg::Reply(m.get("on").and_then(Value::as_bool).unwrap_or(false)),
                _ => ControlMsg::ReplyTo(m.get("route").cloned().unwrap_or(Value::Null)),
            };
            // Reply keys the transmitter too: the same heartbeat and microphone rules.
            let ptt = match msg {
                ControlMsg::Ptt(on) | ControlMsg::Reply(on) => Some(on),
                _ => None,
            };
            if ptt == Some(false) {
                // Released whatever the station answers: the watchdog must not key it again.
                shared.control.set_ptt(&live.token, false);
            }
            match shared.host.control(msg) {
                Ok(()) => {
                    if ptt == Some(true) {
                        shared.control.set_ptt(&live.token, true);
                    }
                    ok()
                }
                Err(e) => err(&e.code, &e.message),
            }
        }
        _ => err("badCommand", "Unknown message."),
    }
}

/// A Talkgroups panel request: run on its own thread (BrandMeister's and
/// TGIF's servers can take seconds; heartbeats and PTT must not wait), one at
/// a time, answered with a `result` carrying `talkgroups: {panel, message}`.
fn talkgroups(shared: &Shared, live: &Arc<Live>, id: Value, cmd: Value) {
    if shared.tg_busy.swap(true, Ordering::AcqRel) {
        let r = json!({ "type": "result", "id": id, "ok": false, "error": "unavailable", "message": "A talkgroup request is already running; try again in a moment." });
        live.push_text(Arc::from(r.to_string()));
        return;
    }
    let (host, live, busy) = (shared.host.clone(), live.clone(), shared.tg_busy.clone());
    std::thread::spawn(move || {
        let r = match host.talkgroups(&cmd) {
            Ok(state) => json!({ "type": "result", "id": id, "ok": true, "talkgroups": state }),
            Err(e) => json!({ "type": "result", "id": id, "ok": false, "error": e.code, "message": e.message }),
        };
        busy.store(false, Ordering::Release);
        live.push_text(Arc::from(r.to_string()));
    });
}

/// One microphone frame from the controller (kind 2; PCM, 320 samples at
/// 16 kHz, or one 20 ms Opus packet). Dropped unless this session controls
/// the station with PTT on. A few lost Opus frames are concealed.
fn mic_frame(shared: &Shared, live: &Live, frame: &[u8]) {
    if live.level != "control" || frame.len() < 4 || frame[0] != 2 || !shared.control.ptt(&live.token) {
        return;
    }
    let seq = u16::from_be_bytes([frame[2], frame[3]]);
    let buffer = live.buffer_ms.load(Ordering::Relaxed);
    let Ok(mut m) = live.mic.lock() else { return };
    let gap = m.last_seq.map(|l| seq.wrapping_sub(l).wrapping_sub(1)).unwrap_or(0);
    if gap >= 0x8000 {
        return; // late or repeated: already played (or concealed)
    }
    m.last_seq = Some(seq);
    match frame[1] {
        crate::CODEC_PCM if frame.len() == 4 + crate::MIC_FRAME_SAMPLES * 2 => {
            let samples: Vec<i16> = frame[4..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            shared.host.mic(&samples, buffer);
        }
        crate::CODEC_OPUS if frame.len() > 4 && frame.len() <= 4 + 1275 => {
            if m.dec.is_none() {
                m.dec = opus::Decoder::new(16_000, opus::Channels::Mono).ok();
            }
            let Some(dec) = m.dec.as_mut() else { return };
            let mut out = [0i16; crate::MIC_FRAME_SAMPLES];
            if (1..=MIC_CONCEAL_MAX).contains(&gap) {
                for _ in 0..gap {
                    if dec.decode(&[], &mut out, false).is_ok_and(|n| n == out.len()) {
                        shared.host.mic(&out, buffer);
                    }
                }
            }
            if dec.decode(&frame[4..], &mut out, false).is_ok_and(|n| n == out.len()) {
                shared.host.mic(&out, buffer);
            }
        }
        _ => {}
    }
}

fn ending_json(e: &Ending) -> String {
    let mut v = json!({ "type": "ending", "reason": e.reason, "message": e.message });
    if let Some(s) = e.retry_after_s {
        v["retryAfterS"] = s.into();
    }
    v.to_string()
}

/// The WebSocket at `/{level}/ws`.
pub(crate) fn websocket(mut conn: Conn, head: &Head, ctx: &Ctx, level: &'static str) {
    let a = match auth::session(ctx, head, level) {
        Ok(a) => a,
        Err(r) => {
            let _ = crate::http::write_response(&mut conn, &r, false);
            conn.close();
            return;
        }
    };
    let Some(key) = head.header("Sec-WebSocket-Key").filter(|_| head.header("Sec-WebSocket-Version") == Some("13")) else {
        let _ = crate::http::write_response(&mut conn, &Response::new("400 Bad Request", TEXT, "Not a WebSocket request."), false);
        conn.close();
        return;
    };
    let accept = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", ws::accept_key(key));
    if conn.write_all(accept.as_bytes()).and_then(|_| conn.flush()).is_err() {
        return;
    }
    let live = new_live(ctx, &a, level, "websocket");
    ctx.shared.sessions.add(live.clone());
    if level == "control" {
        ctx.shared.control.attach(&live.token);
    }
    log_connect(ctx, &live, "connected (WebSocket)");
    conn.set_read_timeout(Some(POLL));
    let mut parser = ws::Parser::default();
    parser.push(&head.rest);
    let mut buf = [0u8; 8192];
    let end = loop {
        if ctx.shared.stopping() {
            break Some(Ending { code: 4010, reason: "stationStopping", message: "The station is restarting or closing.".into(), retry_after_s: None });
        }
        if live.idle_expired() {
            live.end(4001, "idle", &crate::idle_message(live.idle_ms.unwrap_or(0) / 60_000));
        }
        if let Some(e) = live.ending() {
            break Some(e);
        }
        if write_queued_ws(&mut conn, &live).is_err() {
            break None;
        }
        match conn.read(&mut buf) {
            Ok(0) => break None,
            Ok(n) => parser.push(&buf[..n]),
            Err(e) if would_block(&e) => {}
            Err(_) => break None,
        }
        let mut closed = false;
        while let Some(m) = parser.next() {
            match m {
                Msg::Text(t) => handle(ctx.shared, &live, &t),
                Msg::Binary(b) => mic_frame(ctx.shared, &live, &b),
                Msg::Ping(p) => {
                    let _ = conn.write_all(&ws::encode_frame(ws::OP_PONG, &p));
                }
                Msg::Close => {
                    let _ = conn.write_all(&ws::close_frame(1000, ""));
                    closed = true;
                }
                Msg::Bad(code) => {
                    let _ = conn.write_all(&ws::close_frame(code, ""));
                    closed = true;
                }
            }
        }
        if closed {
            break None;
        }
    };
    if let Some(e) = end {
        let _ = write_queued_ws(&mut conn, &live);
        let _ = conn.write_all(&ws::encode_frame(ws::OP_TEXT, ending_json(&e).as_bytes()));
        let _ = conn.write_all(&ws::close_frame(e.code, e.reason));
        let _ = conn.flush();
        log_connect(ctx, &live, &format!("ended: {}", e.reason));
    }
    ctx.shared.sessions.remove(live.id);
    if level == "control" {
        crate::control::detach(ctx.shared, &live.token);
    }
    conn.close();
}

fn write_queued_ws(conn: &mut Conn, live: &Live) -> std::io::Result<()> {
    let texts: Vec<Arc<str>> = live.text.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
    let frames: Vec<Arc<[u8]>> = live.audio.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
    if texts.is_empty() && frames.is_empty() {
        return Ok(());
    }
    let mut out = Vec::new();
    for t in texts {
        out.extend(ws::encode_frame(ws::OP_TEXT, t.as_bytes()));
    }
    for f in frames {
        out.extend(ws::encode_frame(ws::OP_BINARY, &f));
    }
    conn.write_all(&out)?;
    conn.flush()
}

fn log_connect(ctx: &Ctx, live: &Live, what: &str) {
    if let Ok(store) = reddv_core::remote_store::RemoteStore::open(&ctx.shared.config().settings) {
        store.log(live.level, "session", &ctx.client.ip.to_string(), &live.device_name, what);
    }
}

/// HTTP mode: the event stream at `/{level}/events` (hello taken from the query).
pub(crate) fn events(mut conn: Conn, head: &Head, ctx: &Ctx, level: &'static str) {
    let a = match auth::session(ctx, head, level) {
        Ok(a) => a,
        Err(r) => {
            let _ = crate::http::write_response(&mut conn, &r, false);
            conn.close();
            return;
        }
    };
    let live = new_live(ctx, &a, level, "http");
    let codecs: Vec<String> = head.query("codecs").unwrap_or_else(|| "pcm".into()).split(',').map(str::to_owned).collect();
    let api: u32 = head.query("api").and_then(|a| a.parse().ok()).unwrap_or(crate::API_VERSION);
    if api != crate::API_VERSION {
        live.end(4400, "badHello", "Unsupported API version.");
    } else if let Err(e) = welcome(ctx.shared, &live, &codecs, head.query("audio").as_deref() != Some("0")) {
        live.end(e.code, e.reason, &e.message);
    }
    ctx.shared.sessions.add(live.clone());
    if level == "control" {
        ctx.shared.control.attach(&live.token);
    }
    log_connect(ctx, &live, "connected (HTTP mode)");
    let start = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nX-Accel-Buffering: no\r\nConnection: close\r\n\r\n: reddv\n\n";
    let mut alive = conn.write_all(start.as_bytes()).and_then(|_| conn.flush()).is_ok();
    let mut last_write = now_ms();
    while alive {
        if ctx.shared.stopping() {
            live.end(4010, "stationStopping", "The station is restarting or closing.");
        }
        if live.idle_expired() {
            live.end(4001, "idle", &crate::idle_message(live.idle_ms.unwrap_or(0) / 60_000));
        }
        let texts: Vec<Arc<str>> = live.text.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        let mut out = String::new();
        for t in &texts {
            out.push_str("data: ");
            out.push_str(t);
            out.push_str("\n\n");
        }
        let ending = live.ending();
        if let Some(e) = &ending {
            out.push_str(&format!("data: {}\n\n", ending_json(e)));
        }
        if out.is_empty() && now_ms() - last_write >= SSE_KEEPALIVE_MS {
            out.push_str(": keep-alive\n\n");
        }
        if !out.is_empty() {
            alive = conn.write_all(out.as_bytes()).and_then(|_| conn.flush()).is_ok();
            last_write = now_ms();
        }
        if ending.is_some() {
            break;
        }
        std::thread::sleep(POLL);
    }
    live.attached.store(false, Ordering::Relaxed);
    live.detached_at.store(now_ms() as u64, Ordering::Relaxed);
    if live.ending().is_none() {
        // The stream dropped: give the client a moment, then let the session go.
        std::thread::sleep(Duration::from_millis(HTTP_ATTACH_GRACE_MS as u64));
    }
    ctx.shared.sessions.remove(live.id);
    if level == "control" {
        crate::control::detach(ctx.shared, &live.token);
    }
    conn.close();
}

/// HTTP mode: received audio at `/{level}/audio`, frames prefixed with a
/// 2-byte big-endian length.
pub(crate) fn audio_stream(mut conn: Conn, head: &Head, ctx: &Ctx, level: &'static str) {
    let live = match auth::session(ctx, head, level) {
        Ok(a) => ctx.shared.sessions.find(&a.token, "http"),
        Err(r) => {
            let _ = crate::http::write_response(&mut conn, &r, false);
            conn.close();
            return;
        }
    };
    let Some(live) = live else {
        let r = Response::error("409 Conflict", "noSession", "Open the event stream first.", None);
        let _ = crate::http::write_response(&mut conn, &r, false);
        conn.close();
        return;
    };
    live.audio_on.store(true, Ordering::Relaxed);
    let start = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nCache-Control: no-store\r\nX-Accel-Buffering: no\r\nConnection: close\r\n\r\n";
    if conn.write_all(start.as_bytes()).is_err() {
        return;
    }
    loop {
        if ctx.shared.stopping() || live.ending().is_some() || !live.attached.load(Ordering::Relaxed) {
            break;
        }
        let frames: Vec<Arc<[u8]>> = live.audio.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        if !frames.is_empty() {
            let mut out = Vec::new();
            for f in frames {
                out.extend_from_slice(&(f.len() as u16).to_be_bytes());
                out.extend_from_slice(&f);
            }
            if conn.write_all(&out).and_then(|_| conn.flush()).is_err() {
                break;
            }
        }
        std::thread::sleep(POLL);
    }
    conn.close();
}

/// HTTP mode: `POST /{level}/send`, one client message.
pub(crate) fn send(head: &Head, ctx: &Ctx, level: &'static str, body: &[u8]) -> Response {
    let a = match auth::session(ctx, head, level) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(live) = ctx.shared.sessions.find(&a.token, "http") else {
        return Response::error("409 Conflict", "noSession", "Open the event stream first.", None);
    };
    handle(ctx.shared, &live, &String::from_utf8_lossy(body));
    Response::new("204 No Content", TEXT, "")
}

/// HTTP mode: `POST /control/mic`, microphone frames each prefixed with a
/// 2-byte big-endian length.
pub(crate) fn mic(head: &Head, ctx: &Ctx, body: &[u8]) -> Response {
    let a = match auth::session(ctx, head, "control") {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(live) = ctx.shared.sessions.find(&a.token, "http") else {
        return Response::error("409 Conflict", "noSession", "Open the event stream first.", None);
    };
    let mut at = 0;
    while body.len() - at >= 2 {
        let n = u16::from_be_bytes([body[at], body[at + 1]]) as usize;
        if body.len() - at - 2 < n {
            break;
        }
        mic_frame(ctx.shared, &live, &body[at + 2..at + 2 + n]);
        at += 2 + n;
    }
    Response::new("204 No Content", TEXT, "")
}
