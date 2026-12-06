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

//! BrandMeister API v2 client for talkgroup management without transmitting.
//!
//! Endpoints (from the published v2 OpenAPI definition at
//! `https://api.brandmeister.network/api-docs?api-docs.json`):
//! - `GET    /device/{id}/profile`                       (public) subscriptions
//! - `GET    /device/{id}`                               (public) device record (DMO/repeater)
//! - `POST   /device/{id}/talkgroup` `{slot, group}`     (key)  add static talkgroup
//! - `DELETE /device/{id}/talkgroup/{slot}/{group}`      (key)  remove static talkgroup
//! - `GET    /device/{id}/action/dropDynamicGroups/{slot}` (key) drop dynamic subscriptions
//! - `GET    /device/{id}/action/dropCallRoute/{slot}`   (key)  drop the current incoming call
//!
//! The key is the operator's BrandMeister SelfCare API key, sent as a bearer token.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub const BASE: &str = "https://api.brandmeister.network/v2";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubscriptionKind {
    Static,
    Dynamic,
    Timed,
    AutoStatic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub talkgroup: u32,
    pub slot: u8,
    pub kind: SubscriptionKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: u64,
    pub callsign: String,
    pub hardware: String,
    pub status_text: String,
    pub last_known_master: Option<u32>,
}

impl DeviceInfo {
    /// Simplex hotspots (DMO) use slot 0 in the API; repeaters use 1 and 2.
    pub fn default_slot(&self) -> u8 {
        if self.status_text.eq_ignore_ascii_case("DMO") {
            0
        } else {
            2
        }
    }
}

fn num(v: &Value, k: &str) -> Option<u64> {
    match v.get(k)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Collect subscriptions from any of the shapes the profile uses (array or keyed object).
fn collect(v: Option<&Value>, kind: SubscriptionKind, out: &mut Vec<Subscription>) {
    let items: Vec<&Value> = match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => o.values().flat_map(|x| match x {
            Value::Array(a) => a.iter().collect::<Vec<_>>(),
            other => vec![other],
        }).collect(),
        _ => Vec::new(),
    };
    for it in items {
        let tg = num(it, "talkgroup").or_else(|| num(it, "group")).or_else(|| it.as_u64());
        if let Some(tg) = tg {
            let slot = num(it, "slot").unwrap_or(0) as u8;
            out.push(Subscription { talkgroup: tg as u32, slot, kind: kind.clone() });
        }
    }
}

/// Parse the `/talkgroup` map of ID strings to names.
pub fn parse_talkgroups(body: &str) -> Result<Vec<crate::catalog::Talkgroup>, String> {
    let v: serde_json::Map<String, Value> = serde_json::from_str(body).map_err(|e| format!("Unexpected talkgroup list: {e}"))?;
    let mut out: Vec<crate::catalog::Talkgroup> = v
        .into_iter()
        .filter_map(|(k, n)| Some(crate::catalog::Talkgroup { id: k.parse().ok()?, name: n.as_str()?.trim().to_owned() }))
        .collect();
    out.sort_by_key(|t| t.id);
    Ok(out)
}

/// The talkgroup list's name in `lists.db`.
pub const TALKGROUP_CACHE: &str = "bm-talkgroups.json";
pub const TALKGROUPS_URL: &str = "https://api.brandmeister.network/v2/talkgroup";

/// Whether the stored list is missing or a day old.
pub fn talkgroups_stale(dir: &std::path::Path) -> bool {
    let fetched = crate::lists_db::ListsDb::open(dir).ok().and_then(|d| d.fetched_at(TALKGROUP_CACHE));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    fetched.is_none_or(|t| now - t >= 86_400)
}

/// Parse a `/device/{id}/profile` body.
pub fn parse_profile(body: &str) -> Result<Vec<Subscription>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("Unexpected profile reply: {e}"))?;
    let mut out = Vec::new();
    collect(v.get("staticSubscriptions"), SubscriptionKind::Static, &mut out);
    collect(v.get("dynamicSubscriptions"), SubscriptionKind::Dynamic, &mut out);
    collect(v.get("timedSubscriptions"), SubscriptionKind::Timed, &mut out);
    match v.get("autoStatic") {
        Some(Value::Null) | None => {}
        Some(a) => collect(Some(&Value::Array(vec![a.clone()])), SubscriptionKind::AutoStatic, &mut out),
    }
    Ok(out)
}

pub use ureq::Agent;

/// HTTP agent with RedDV's user agent and a 10 s timeout.
pub fn agent() -> Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .user_agent(crate::USER_AGENT)
        .build()
}

pub struct BmApi {
    agent: ureq::Agent,
    base: String,
    key: Option<String>,
}

impl BmApi {
    pub fn new(key: Option<String>) -> Self {
        Self::with_base(BASE, key)
    }

    pub fn with_base(base: &str, key: Option<String>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(10))
            .user_agent(crate::USER_AGENT)
            .build();
        BmApi { agent, base: base.trim_end_matches('/').to_owned(), key: key.filter(|k| !k.trim().is_empty()) }
    }

    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    fn need_key(&self) -> Result<&str, String> {
        self.key.as_deref().ok_or_else(|| {
            "A BrandMeister API key is needed to change talkgroups without transmitting. Add it in Setup › DMR.".to_owned()
        })
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>, auth: bool) -> Result<String, String> {
        let url = format!("{}{}", self.base, path);
        let mut req = self.agent.request(method, &url).set("Accept", "application/json");
        if auth {
            req = req.set("Authorization", &format!("Bearer {}", self.need_key()?));
        }
        let res = match body {
            Some(b) => req.set("Content-Type", "application/json").send_string(&b.to_string()),
            None => req.call(),
        };
        match res {
            Ok(r) => r.into_string().map_err(|e| e.to_string()),
            Err(ureq::Error::Status(401 | 403, _)) => Err("BrandMeister refused the API key (check it in SelfCare).".into()),
            Err(ureq::Error::Status(code, r)) => {
                let text = r.into_string().unwrap_or_default();
                Err(format!("BrandMeister API error {code}: {}", text.chars().take(160).collect::<String>()))
            }
            Err(e) => Err(format!("BrandMeister API unreachable: {e}")),
        }
    }

    pub fn device(&self, id: u64) -> Result<DeviceInfo, String> {
        let body = self.call("GET", &format!("/device/{id}"), None, false)?;
        let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        Ok(DeviceInfo {
            id,
            callsign: v.get("callsign").and_then(Value::as_str).unwrap_or("").to_owned(),
            hardware: v.get("hardware").and_then(Value::as_str).unwrap_or("").to_owned(),
            status_text: v.get("statusText").and_then(Value::as_str).unwrap_or("").to_owned(),
            last_known_master: num(&v, "lastKnownMaster").map(|n| n as u32),
        })
    }

    /// Public talkgroup list (`id -> name`).
    pub fn talkgroups(&self) -> Result<Vec<crate::catalog::Talkgroup>, String> {
        parse_talkgroups(&self.call("GET", "/talkgroup", None, false)?)
    }

    pub fn profile(&self, id: u64) -> Result<Vec<Subscription>, String> {
        parse_profile(&self.call("GET", &format!("/device/{id}/profile"), None, false)?)
    }

    pub fn add_static(&self, id: u64, slot: u8, group: u32) -> Result<(), String> {
        let body = serde_json::json!({ "slot": slot, "group": group });
        self.call("POST", &format!("/device/{id}/talkgroup"), Some(body), true).map(drop)
    }

    pub fn remove_static(&self, id: u64, slot: u8, group: u32) -> Result<(), String> {
        self.call("DELETE", &format!("/device/{id}/talkgroup/{slot}/{group}"), None, true).map(drop)
    }

    pub fn drop_dynamic(&self, id: u64, slot: u8) -> Result<(), String> {
        self.call("GET", &format!("/device/{id}/action/dropDynamicGroups/{slot}"), None, true).map(drop)
    }

    pub fn drop_call(&self, id: u64, slot: u8) -> Result<(), String> {
        self.call("GET", &format!("/device/{id}/action/dropCallRoute/{slot}"), None, true).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn profile_shapes() {
        let empty = r#"{"autoStatic":null,"blockedGroups":[],"dynamicSubscriptions":[],"clusters":[],"staticSubscriptions":[],"timedSubscriptions":[]}"#;
        assert!(parse_profile(empty).unwrap().is_empty());
        let busy = r#"{"autoStatic":{"talkgroup":"505","slot":0},
            "staticSubscriptions":[{"talkgroup":91,"repeaterid":505227701,"slot":0}],
            "dynamicSubscriptions":{"0":[{"talkgroup":3100,"slot":0}]},
            "timedSubscriptions":[]}"#;
        let subs = parse_profile(busy).unwrap();
        assert_eq!(subs.len(), 3);
        assert!(subs.contains(&Subscription { talkgroup: 91, slot: 0, kind: SubscriptionKind::Static }));
        assert!(subs.contains(&Subscription { talkgroup: 3100, slot: 0, kind: SubscriptionKind::Dynamic }));
        assert!(subs.contains(&Subscription { talkgroup: 505, slot: 0, kind: SubscriptionKind::AutoStatic }));
    }

    /// One-shot HTTP server capturing the request line, auth header and body.
    fn serve_once(reply: &'static str) -> (String, std::thread::JoinHandle<(String, String, String)>) {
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
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", reply.len(), reply).unwrap();
            (line.trim().to_owned(), auth, String::from_utf8(body).unwrap())
        });
        (base, h)
    }

    #[test]
    fn add_static_sends_bearer_and_body() {
        let (base, h) = serve_once(r#"{"talkgroup":91,"slot":0}"#);
        BmApi::with_base(&base, Some("k3y".into())).add_static(505227701, 0, 91).unwrap();
        let (line, auth, body) = h.join().unwrap();
        assert_eq!(line, "POST /device/505227701/talkgroup HTTP/1.1");
        assert_eq!(auth, "Bearer k3y");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v, serde_json::json!({"slot":0,"group":91}));
    }

    #[test]
    fn delete_and_drop_paths() {
        let (base, h) = serve_once("{}");
        BmApi::with_base(&base, Some("k".into())).remove_static(1, 2, 3100).unwrap();
        assert_eq!(h.join().unwrap().0, "DELETE /device/1/talkgroup/2/3100 HTTP/1.1");
        let (base, h) = serve_once("{}");
        BmApi::with_base(&base, Some("k".into())).drop_dynamic(1, 0).unwrap();
        assert_eq!(h.join().unwrap().0, "GET /device/1/action/dropDynamicGroups/0 HTTP/1.1");
    }

    #[test]
    fn talkgroup_map() {
        let v = parse_talkgroups(r#"{"91":"World-wide","1":"Local","x":"bad"}"#).unwrap();
        assert_eq!(v.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 91]);
    }

    #[test]
    fn writes_need_a_key() {
        let api = BmApi::with_base("http://127.0.0.1:9", None);
        assert!(api.add_static(1, 0, 91).unwrap_err().contains("API key"));
    }
}
