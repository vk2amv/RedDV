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

//! The control level (docs/REMOTE-CONTROL.md, "Control safety"): one
//! controller at a time, its grace period after a network drop, the idle
//! and 24-hour limits, Take back control, and the PTT heartbeat watchdog.
//!
//! The controller is a session token. Its connections (a WebSocket, or an
//! HTTP-mode event stream) come and go; while none is open the grace period
//! runs, and when it ends the session is gone. PTT is released whenever the
//! heartbeat stops for a second or the last connection drops.

use crate::{ControlMsg, Shared};
use reddv_core::remote_store::{now_ms, RemoteStore};
use serde::Serialize;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

/// A dropped controller may come back without signing in for this long.
pub(crate) const GRACE_MS: i64 = 60_000;
/// A control session lasts at most this long (renewed while remembered).
pub(crate) const MAX_LIFETIME_MS: i64 = 24 * 3_600_000;
/// PTT is released when no heartbeat arrives for this long.
pub(crate) const HEARTBEAT_MS: i64 = 1_000;
/// Remembered sign-ins: valid this long from their last use…
pub(crate) const REMEMBER_SLIDE_MS: i64 = 72 * 3_600_000;
/// …and at most this long from the full sign-in.
pub(crate) const REMEMBER_MAX_MS: i64 = 30 * 86_400_000;
/// The store level remembered control sign-ins are kept under.
pub(crate) const REMEMBER_LEVEL: &str = "control-remember";
/// How often the watchdog looks.
const WATCH: Duration = Duration::from_millis(50);

pub(crate) struct Controller {
    pub token: String,
    pub device_id: Option<String>,
    pub device_name: String,
    pub address: IpAddr,
    pub since_ms: i64,
    pub ends_at_ms: i64,
    /// The remembered sign-in behind this session: the 24 h limit renews
    /// while it is valid.
    pub remember: Option<String>,
    /// Open connections (WebSocket or event stream).
    pub connections: u32,
    /// When the last connection closed (the grace period runs from here).
    pub lost_at_ms: i64,
    pub last_active_ms: i64,
    pub idle_ms: Option<i64>,
    pub ptt: bool,
    pub heartbeat_ms: i64,
}

/// Who controls the station, for the local window.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControllerInfo {
    /// The device's name (or what the client called itself).
    pub device: String,
    pub address: String,
    pub since_ms: i64,
    /// A connection is open (false: within the grace period).
    pub connected: bool,
    /// Seconds since the controller last did something.
    pub idle_s: u64,
    /// Seconds left of the grace period while not connected.
    pub grace_s: u64,
    pub ptt: bool,
}

#[derive(Default)]
pub(crate) struct ControlState {
    pub current: Mutex<Option<Controller>>,
    /// Take back control's block: no remote control until then (Unix ms).
    pub blocked_until: Mutex<i64>,
}

impl ControlState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Controller>> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn info(&self) -> Option<ControllerInfo> {
        let now = now_ms();
        self.lock().as_ref().map(|c| ControllerInfo {
            device: c.device_name.clone(),
            address: c.address.to_string(),
            since_ms: c.since_ms,
            connected: c.connections > 0,
            idle_s: ((now - c.last_active_ms).max(0) / 1000) as u64,
            grace_s: if c.connections > 0 { 0 } else { ((c.lost_at_ms + GRACE_MS - now).max(0) / 1000) as u64 },
            ptt: c.ptt,
        })
    }

    /// The token is the controller's.
    pub fn is(&self, token: &str) -> bool {
        self.lock().as_ref().is_some_and(|c| c.token == token)
    }

    pub fn device_is(&self, device_id: &str) -> bool {
        self.lock().as_ref().is_some_and(|c| c.device_id.as_deref() == Some(device_id))
    }

    /// Who holds control when it is not `token`.
    pub fn busy_with(&self, token: Option<&str>) -> Option<String> {
        self.lock().as_ref().filter(|c| Some(c.token.as_str()) != token).map(|c| {
            busy_message(c)
        })
    }

    pub fn blocked_for(&self) -> Option<u64> {
        let until = *self.blocked_until.lock().unwrap_or_else(|e| e.into_inner());
        let left = until - now_ms();
        (left > 0).then(|| (left as u64).div_ceil(1000))
    }

    pub fn unblock(&self) {
        *self.blocked_until.lock().unwrap_or_else(|e| e.into_inner()) = 0;
    }

    /// Something the controller did (a command, a touch): resets the idle timeout.
    pub fn active(&self, token: &str) {
        if let Some(c) = self.lock().as_mut().filter(|c| c.token == token) {
            c.last_active_ms = now_ms();
        }
    }

    pub fn heartbeat(&self, token: &str) {
        if let Some(c) = self.lock().as_mut().filter(|c| c.token == token) {
            c.heartbeat_ms = now_ms();
        }
    }

    pub fn set_ptt(&self, token: &str, on: bool) {
        if let Some(c) = self.lock().as_mut().filter(|c| c.token == token) {
            c.ptt = on;
            c.heartbeat_ms = now_ms();
        }
    }

    /// PTT is on for this controller (microphone audio is accepted).
    pub fn ptt(&self, token: &str) -> bool {
        self.lock().as_ref().is_some_and(|c| c.token == token && c.ptt)
    }

    /// The controller's idle timeout (its device's own, or the level's).
    pub fn idle_ms(&self, token: &str) -> Option<i64> {
        self.lock().as_ref().filter(|c| c.token == token).and_then(|c| c.idle_ms)
    }

    pub fn ends_at(&self, token: &str) -> Option<i64> {
        self.lock().as_ref().filter(|c| c.token == token).map(|c| c.ends_at_ms)
    }

    /// A connection of the controller opened.
    pub fn attach(&self, token: &str) {
        if let Some(c) = self.lock().as_mut().filter(|c| c.token == token) {
            c.connections += 1;
        }
    }
}

/// REMOTE-CONSOLE-UI.md section 5: "Another device is controlling the station: <name>."
fn busy_message(c: &Controller) -> String {
    let who = if c.device_name.is_empty() { c.address.to_string() } else { format!("{} ({})", c.device_name, c.address) };
    format!("Another device is controlling the station: {who}.")
}

/// What a new controller brings.
pub(crate) struct Claim {
    pub token: String,
    pub device_id: Option<String>,
    pub device_name: String,
    pub address: IpAddr,
    pub idle_ms: Option<i64>,
    pub remember: Option<String>,
    pub ends_at_ms: i64,
}

/// Become the controller. Fails with the message naming the current one
/// when someone else controls.
pub(crate) fn claim(shared: &Shared, c: Claim) -> Result<(), String> {
    // The same registered device signing in afresh replaces its old session.
    let same_device = shared.control.lock().as_ref().is_some_and(|o| o.token != c.token && o.device_id.is_some() && o.device_id == c.device_id);
    if same_device {
        release(shared, Some((4003, "signedOut", "This device signed in again.")));
    }
    let mut cur = shared.control.lock();
    if let Some(other) = cur.as_ref().filter(|o| o.token != c.token) {
        return Err(busy_message(other));
    }
    let now = now_ms();
    match cur.as_mut() {
        // The same session again (resumed, or after a restart of the server).
        Some(me) => {
            me.address = c.address;
            me.last_active_ms = now;
        }
        None => {
            *cur = Some(Controller {
                token: c.token,
                device_id: c.device_id,
                device_name: c.device_name,
                address: c.address,
                since_ms: now,
                ends_at_ms: c.ends_at_ms,
                remember: c.remember,
                connections: 0,
                lost_at_ms: now,
                last_active_ms: now,
                idle_ms: c.idle_ms,
                ptt: false,
                heartbeat_ms: now,
            })
        }
    }
    Ok(())
}

/// A connection of the controller closed. With none left, PTT is released
/// and the grace period starts.
pub(crate) fn detach(shared: &Shared, token: &str) {
    let release = {
        let mut cur = shared.control.lock();
        match cur.as_mut().filter(|c| c.token == token) {
            Some(c) => {
                c.connections = c.connections.saturating_sub(1);
                if c.connections == 0 {
                    c.lost_at_ms = now_ms();
                    std::mem::take(&mut c.ptt)
                } else {
                    false
                }
            }
            None => false,
        }
    };
    if release {
        let _ = shared.host.control(ControlMsg::Ptt(false));
        log(shared, "pttReleased", "connection lost");
    }
}

/// End the control session: PTT released first, the session forgotten and
/// its connections closed with `ending` (`None`: they are closed elsewhere).
pub(crate) fn release(shared: &Shared, ending: Option<(u16, &'static str, &str)>) {
    let Some(c) = shared.control.lock().take() else { return };
    if c.ptt {
        let _ = shared.host.control(ControlMsg::Ptt(false));
    }
    if let Ok(store) = RemoteStore::open(&shared.config().settings) {
        store.delete_session(&c.token);
    }
    if let Some((code, reason, message)) = ending {
        shared.sessions.end_token(&c.token, code, reason, message);
    }
}

pub(crate) fn take_back(shared: &Shared, block_minutes: u32) {
    let who = shared.control.info();
    if block_minutes > 0 {
        *shared.control.blocked_until.lock().unwrap_or_else(|e| e.into_inner()) = now_ms() + block_minutes as i64 * 60_000;
    }
    // The device is told how long the block lasts, so it can count down.
    let token = shared.control.lock().as_ref().map(|c| c.token.clone());
    release(shared, None);
    if let Some(t) = token {
        let (message, retry) = if block_minutes > 0 {
            (format!("Session ended at the station. Remote control is blocked for {block_minutes} min."), Some(block_minutes as u64 * 60))
        } else {
            ("Session ended at the station.".to_owned(), None)
        };
        shared.sessions.end_token_retry(&t, 4000, "endedAtStation", &message, retry);
    }
    if let (Some(w), Ok(store)) = (who, RemoteStore::open(&shared.config().settings)) {
        let detail = if block_minutes > 0 { format!("taken back; remote control blocked for {block_minutes} min") } else { "taken back".into() };
        store.log("control", "endedAtStation", &w.address, &w.device, &detail);
    }
}

fn log(shared: &Shared, event: &str, detail: &str) {
    let who = shared.control.info();
    if let Ok(store) = RemoteStore::open(&shared.config().settings) {
        store.log("control", event, &who.as_ref().map(|w| w.address.clone()).unwrap_or_default(), &who.map(|w| w.device).unwrap_or_default(), detail);
    }
}

/// Whether a remembered sign-in is still good: 72 h since its last use and
/// 30 days since the full sign-in (the store drops it after 30 days).
pub(crate) fn remember_valid(s: &reddv_core::remote_store::RemoteSession) -> bool {
    s.level == REMEMBER_LEVEL && now_ms() - s.last_seen_ms < REMEMBER_SLIDE_MS && now_ms() - s.created_ms < REMEMBER_MAX_MS
}

/// What the watchdog found to do (done outside the lock).
enum Act {
    Ptt,
    End(u16, &'static str, String, &'static str),
    Renew(String),
}

/// Every 50 ms: release PTT when the heartbeat stops, end the session when
/// the grace period, the idle timeout or the 24 h limit runs out.
pub(crate) fn watchdog(shared: std::sync::Arc<Shared>) {
    while !shared.stopping() {
        std::thread::sleep(WATCH);
        let now = now_ms();
        let act = {
            let mut cur = shared.control.lock();
            match cur.as_mut() {
                None => None,
                Some(c) if c.ptt && now - c.heartbeat_ms > HEARTBEAT_MS => {
                    c.ptt = false;
                    Some(Act::Ptt)
                }
                Some(c) if c.connections == 0 && now - c.lost_at_ms > GRACE_MS => {
                    Some(Act::End(4000, "graceExpired", "The connection was lost for too long; sign in again.".into(), "grace period over"))
                }
                Some(c) if c.idle_ms.is_some_and(|ms| now - c.last_active_ms >= ms) => {
                    let min = c.idle_ms.unwrap_or(0) / 60_000;
                    Some(Act::End(4001, "idle", crate::idle_message(min), "idle timeout"))
                }
                Some(c) if now >= c.ends_at_ms => match c.remember.clone() {
                    Some(r) => {
                        // Remembered: the 24 h limit renews by itself while the
                        // remembered sign-in is valid.
                        c.ends_at_ms = now + MAX_LIFETIME_MS;
                        Some(Act::Renew(r))
                    }
                    None => Some(Act::End(4002, "maxLifetime", "Control sessions last 24 hours; sign in again.".into(), "24 h limit")),
                },
                Some(_) => None,
            }
        };
        match act {
            None => {}
            Some(Act::Ptt) => {
                let _ = shared.host.control(ControlMsg::Ptt(false));
                log(&shared, "pttReleased", "no heartbeat for 1 s");
            }
            Some(Act::End(code, reason, message, why)) => {
                log(&shared, "sessionEnded", why);
                release(&shared, Some((code, reason, &message)));
            }
            Some(Act::Renew(remember)) => {
                let ok = RemoteStore::open(&shared.config().settings).ok().and_then(|st| st.session(&remember)).is_some_and(|s| remember_valid(&s));
                let token = shared.control.lock().as_ref().map(|c| c.token.clone());
                match (ok, token) {
                    (true, Some(t)) => {
                        if let Ok(st) = RemoteStore::open(&shared.config().settings) {
                            st.set_session_expiry(&t, now + MAX_LIFETIME_MS);
                        }
                    }
                    _ => release(&shared, Some((4002, "maxLifetime", "Control sessions last 24 hours; sign in again."))),
                }
            }
        }
    }
    // The server is stopping: never leave the station keyed.
    if shared.control.lock().as_ref().is_some_and(|c| c.ptt) {
        let _ = shared.host.control(ControlMsg::Ptt(false));
    }
}
