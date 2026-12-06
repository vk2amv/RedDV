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

//! TGIF Static Talkgroups API v1 client.
//!
//! From TGIF's developer page (`https://tgif.network/api_helper.php`, read
//! 2026-12-03 and 2026-12-04):
//! - `GET    /v1/static-talkgroups/{device}`: the state (`enabled`, `limit`,
//!   `supports_ts1`, `supports_ts2`, `memberships: [{slot, talkgroup}]`);
//! - `POST`  with `{"slot", "talkgroup"}`: add one; `DELETE` with the same
//!   body: remove one (`PUT` replaces the whole set; RedDV does not use it).
//! - `Authorization: Bearer <Static TG API token>`. The token is made in TGIF
//!   Self Care, belongs to one device ID (the ESSID the hotspot signs in
//!   with) and is not the Hotspot Security Key.
//! - The device must be connected, with secure hotspot authentication.
//! - No polling: one GET when the panel opens, on a manual Refresh, and once
//!   after each change.
//!
//! Slots are 1 and 2 as TGIF numbers them; simplex hotspots get TS2 only.

use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

pub const BASE: &str = "https://api.tgif.network/v1";

/// Talkgroups TGIF never accepts as statics (its page: 9, 777, 4000, 9990, 31000).
pub const PROTECTED: [u32; 5] = [9, 777, 4000, 9990, 31000];

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Membership {
    pub slot: u8,
    pub talkgroup: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct State {
    pub device: u64,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub supports_ts1: bool,
    #[serde(default)]
    pub supports_ts2: bool,
    #[serde(default)]
    pub memberships: Vec<Membership>,
}

impl State {
    pub fn slots(&self) -> Vec<u8> {
        let mut s = Vec::new();
        if self.supports_ts1 {
            s.push(1);
        }
        if self.supports_ts2 {
            s.push(2);
        }
        s
    }
}

/// What went wrong, in terms the Talkgroups tab can explain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TgifError {
    /// 409 `device_not_connected` (or another 409: disabled, busy).
    NotConnected,
    Conflict(String),
    /// 403 `secure_hotspot_required`: signed in with a plain password.
    SecureRequired,
    /// 403 otherwise: the token is for another device or account.
    Scope,
    /// 401: the token is wrong or was withdrawn.
    BadToken,
    /// 422 and the other request errors: TGIF's own code.
    Refused(String),
    /// 429 / 503: busy; try later.
    Busy,
    Other(String),
}

impl std::fmt::Display for TgifError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            TgifError::NotConnected => "Connect to TGIF first: TGIF only answers while this hotspot is signed in.".to_owned(),
            TgifError::Conflict(code) => format!("TGIF could not change the talkgroups just now ({code}). Try again in a moment."),
            TgifError::SecureRequired => {
                "TGIF needs a secure sign-in for this: put the Hotspot Security Key from TGIF Self Care in Setup › DMR › TGIF › Hotspot password (not passw0rd), then reconnect.".to_owned()
            }
            TgifError::Scope => "TGIF refused the token for this hotspot. A Static TG API token works for one DMR ID only: check it was made for the ID RedDV signs in with (Setup › General).".to_owned(),
            TgifError::BadToken => "TGIF did not accept the Static TG API token. Check it, or make a new one in TGIF Self Care › Static TG API Tokens.".to_owned(),
            TgifError::Refused(code) => match code.as_str() {
                c if c.contains("limit") => "TGIF's limit of static talkgroups on this slot is reached.".to_owned(),
                c if c.contains("duplicate") => "That talkgroup is already static on this slot.".to_owned(),
                c if c.contains("reserved") || c.contains("protected") => "TGIF does not allow that talkgroup as a static.".to_owned(),
                c if c.contains("slot") => "TGIF does not support that slot on this hotspot.".to_owned(),
                c => format!("TGIF refused the change ({c})."),
            },
            TgifError::Busy => "TGIF is busy. Try again in a minute.".to_owned(),
            TgifError::Other(e) => format!("TGIF: {e}"),
        };
        f.write_str(&s)
    }
}

fn error_code(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

/// Map an HTTP status and error body to a [`TgifError`].
pub fn classify(status: u16, body: &str) -> TgifError {
    let code = error_code(body);
    match status {
        401 => TgifError::BadToken,
        403 if code == "secure_hotspot_required" => TgifError::SecureRequired,
        403 => TgifError::Scope,
        409 if code == "device_not_connected" || code.is_empty() => TgifError::NotConnected,
        409 => TgifError::Conflict(code),
        429 | 503 => TgifError::Busy,
        400 | 413 | 415 | 422 => TgifError::Refused(if code.is_empty() { format!("HTTP {status}") } else { code }),
        _ => TgifError::Other(format!("HTTP {status} {code}").trim().to_owned()),
    }
}

pub struct TgifApi {
    agent: ureq::Agent,
    base: String,
    token: String,
}

impl TgifApi {
    pub fn new(token: &str) -> Self {
        Self::with_base(BASE, token)
    }

    pub fn with_base(base: &str, token: &str) -> Self {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).user_agent(crate::USER_AGENT).build();
        TgifApi { agent, base: base.trim_end_matches('/').to_owned(), token: token.trim().to_owned() }
    }

    fn call(&self, method: &str, device: u64, body: Option<Value>) -> Result<String, TgifError> {
        let url = format!("{}/static-talkgroups/{device}", self.base);
        let req = self.agent.request(method, &url).set("Accept", "application/json").set("Authorization", &format!("Bearer {}", self.token));
        let res = match body {
            Some(b) => req.set("Content-Type", "application/json").send_string(&b.to_string()),
            None => req.call(),
        };
        match res {
            Ok(r) => r.into_string().map_err(|e| TgifError::Other(e.to_string())),
            Err(ureq::Error::Status(code, r)) => Err(classify(code, &r.into_string().unwrap_or_default())),
            Err(e) => Err(TgifError::Other(format!("unreachable: {e}"))),
        }
    }

    pub fn state(&self, device: u64) -> Result<State, TgifError> {
        let body = self.call("GET", device, None)?;
        serde_json::from_str(&body).map_err(|e| TgifError::Other(format!("unexpected reply: {e}")))
    }

    pub fn add(&self, device: u64, slot: u8, talkgroup: u32) -> Result<(), TgifError> {
        self.call("POST", device, Some(serde_json::json!({ "slot": slot, "talkgroup": talkgroup }))).map(drop)
    }

    pub fn remove(&self, device: u64, slot: u8, talkgroup: u32) -> Result<(), TgifError> {
        self.call("DELETE", device, Some(serde_json::json!({ "slot": slot, "talkgroup": talkgroup }))).map(drop)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// One-shot HTTP server: answers `status` with `reply`, returns the
    /// request line, the Authorization header and the body.
    pub(crate) fn serve_once(status: u16, reply: &'static str) -> (String, std::thread::JoinHandle<(String, String, String)>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let (mut auth, mut len) = (String::new(), 0usize);
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                let lower = h.to_ascii_lowercase();
                if lower.starts_with("authorization:") {
                    auth = h[14..].trim().to_owned();
                }
                if lower.starts_with("content-length:") {
                    len = h[15..].trim().parse().unwrap();
                }
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body).unwrap();
            write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", reply.len(), reply).unwrap();
            (line.trim().to_owned(), auth, String::from_utf8(body).unwrap())
        });
        (base, h)
    }

    #[test]
    fn reads_the_state_tgif_sent_live() {
        // The reply TGIF gave for RedDV's hotspot on 2026-12-04.
        let (base, h) = serve_once(200, r#"{"ok":true,"device":505227701,"enabled":true,"limit":5,"supports_ts1":false,"supports_ts2":true,"memberships":[{"slot":2,"talkgroup":31665}],"request_id":"c4c8492ea615ae8b"}"#);
        let st = TgifApi::with_base(&base, "t0k").state(505227701).unwrap();
        let (line, auth, _) = h.join().unwrap();
        assert_eq!(line, "GET /static-talkgroups/505227701 HTTP/1.1");
        assert_eq!(auth, "Bearer t0k");
        assert_eq!((st.limit, st.slots()), (5, vec![2]));
        assert_eq!(st.memberships, vec![Membership { slot: 2, talkgroup: 31665 }]);
    }

    #[test]
    fn add_and_remove_send_the_body() {
        let (base, h) = serve_once(200, r#"{"ok":true}"#);
        TgifApi::with_base(&base, "t").add(1234567, 2, 31665).unwrap();
        let (line, _, body) = h.join().unwrap();
        assert_eq!(line, "POST /static-talkgroups/1234567 HTTP/1.1");
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), serde_json::json!({"slot":2,"talkgroup":31665}));
        let (base, h) = serve_once(200, r#"{"ok":true}"#);
        TgifApi::with_base(&base, "t").remove(1234567, 2, 31665).unwrap();
        let (line, _, body) = h.join().unwrap();
        assert_eq!(line, "DELETE /static-talkgroups/1234567 HTTP/1.1");
        assert!(body.contains("31665"));
    }

    #[test]
    fn errors_name_the_cause() {
        // The three answers seen live on 2026-12-04.
        let (base, _h) = serve_once(409, r#"{"ok":false,"error":"device_not_connected","request_id":"e2076d42c3e8897f"}"#);
        assert_eq!(TgifApi::with_base(&base, "t").state(1).unwrap_err(), TgifError::NotConnected);
        let (base, _h) = serve_once(403, r#"{"ok":false,"error":"secure_hotspot_required","request_id":"8df8160fd6e1784d"}"#);
        assert_eq!(TgifApi::with_base(&base, "t").state(1).unwrap_err(), TgifError::SecureRequired);
        assert_eq!(classify(403, r#"{"ok":false,"error":"forbidden"}"#), TgifError::Scope);
        assert_eq!(classify(401, ""), TgifError::BadToken);
        assert_eq!(classify(429, ""), TgifError::Busy);
        assert!(classify(422, r#"{"ok":false,"error":"membership_limit"}"#).to_string().contains("limit"));
        assert!(TgifError::SecureRequired.to_string().contains("Hotspot Security Key"));
    }
}
