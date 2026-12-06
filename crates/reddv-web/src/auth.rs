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

//! Signing in: who the client really is (behind trusted proxies), guessing
//! protection, the info and login endpoints, and device requests.

use crate::access::{canonical, IpNet};
use crate::http::{Head, Response};
use crate::{AuthMode, RemoteConfig, Shared};
use reddv_core::remote_store::{now_ms, RemoteDevice, RemoteStore};
use reddv_core::security;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a remembered listen sign-in lasts.
pub(crate) const LISTEN_REMEMBER_MS: i64 = 30 * 86_400_000;
/// A wrong PIN or password is answered after this long.
const WRONG_DELAY: Duration = Duration::from_secs(1);
/// Failures from one address within [`FAIL_WINDOW`] that block it.
const FAIL_LIMIT: usize = 5;
const FAIL_WINDOW: Duration = Duration::from_secs(15 * 60);
const BLOCK_FOR: Duration = Duration::from_secs(15 * 60);
/// Wrong secrets in a row from a registered device that suspend it.
const DEVICE_FAIL_LIMIT: u32 = 10;
/// Device requests waiting for an answer expire after this long.
const REQUEST_TTL_MS: i64 = 10 * 60_000;

/// Who a request is from.
#[derive(Debug, Clone)]
pub(crate) struct Client {
    /// The real client (behind a trusted proxy: from its forwarding headers).
    pub ip: IpAddr,
    /// On a private network (and not arriving through an untrusted proxy).
    pub private: bool,
    /// Forwarding headers arrived from an address that is not a trusted proxy.
    pub untrusted_forwarding: bool,
    /// Arrived through a trusted proxy (which terminates TLS for plain HTTP).
    pub via_proxy: bool,
}

impl Client {
    pub fn resolve(peer: IpAddr, head: &Head, cfg: &RemoteConfig) -> Client {
        let peer = canonical(peer);
        let trusted = |ip: IpAddr| cfg.trusted_proxies.iter().any(|n| n.contains(ip));
        let mut chain = forwarded_for(head);
        let forwarded = !chain.is_empty();
        if forwarded && trusted(peer) {
            // Walk back from the nearest hop, skipping our own proxies.
            chain.reverse();
            let ip = chain.into_iter().find(|ip| !trusted(*ip)).unwrap_or(peer);
            return Client { ip, private: is_private(ip), untrusted_forwarding: false, via_proxy: true };
        }
        // Forwarding headers from anyone else are not believed, and the
        // request is treated as not private (stricter, never looser).
        Client { ip: peer, private: !forwarded && is_private(peer), untrusted_forwarding: forwarded, via_proxy: false }
    }
}

fn is_private(ip: IpAddr) -> bool {
    ip.is_loopback() || IpNet::private_ranges().iter().any(|n| n.contains(ip))
}

/// The addresses in `X-Forwarded-For` and `Forwarded: for=`, nearest last.
fn forwarded_for(head: &Head) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for (k, v) in &head.headers {
        if k.eq_ignore_ascii_case("X-Forwarded-For") {
            out.extend(v.split(',').filter_map(|s| parse_ip(s.trim())));
        } else if k.eq_ignore_ascii_case("Forwarded") {
            for part in v.split([',', ';']) {
                if let Some(f) = part.trim().strip_prefix("for=").or_else(|| part.trim().strip_prefix("For=")) {
                    if let Some(ip) = parse_ip(f.trim_matches('"')) {
                        out.push(ip);
                    }
                }
            }
        }
    }
    out
}

fn parse_ip(s: &str) -> Option<IpAddr> {
    let s = s.trim();
    // [v6]:port, v4:port, or a bare address.
    if let Some(r) = s.strip_prefix('[') {
        return r.split(']').next()?.parse().ok();
    }
    s.parse().ok().or_else(|| s.rsplit_once(':').and_then(|(a, _)| a.parse().ok()))
}

/// Failed sign-ins per address and level.
#[derive(Default)]
pub(crate) struct Guard {
    fails: Mutex<HashMap<(IpAddr, &'static str), VecDeque<Instant>>>,
    blocked: Mutex<HashMap<(IpAddr, &'static str), Instant>>,
    /// Every failure (any address, any level) within the window.
    all: Mutex<VecDeque<Instant>>,
}

/// More failures than this overall within [`FAIL_WINDOW`] slow control
/// logins for everyone (never a lockout: that would lock the owner out).
const SLOW_LIMIT: usize = 20;
const SLOW_DELAY: Duration = Duration::from_secs(5);

impl Guard {
    /// Seconds left of a block on this address, if any. This PC is never blocked.
    pub fn blocked_for(&self, ip: IpAddr, level: &'static str) -> Option<u64> {
        if ip.is_loopback() {
            return None;
        }
        let mut b = self.blocked.lock().ok()?;
        let until = *b.get(&(ip, level))?;
        let now = Instant::now();
        if until <= now {
            b.remove(&(ip, level));
            return None;
        }
        Some((until - now).as_secs().max(1))
    }

    /// Record a failure; true when it blocks the address.
    pub fn fail(&self, ip: IpAddr, level: &'static str) -> bool {
        if ip.is_loopback() {
            return false;
        }
        let now = Instant::now();
        if let Ok(mut all) = self.all.lock() {
            all.push_back(now);
            while all.front().is_some_and(|t| now.duration_since(*t) > FAIL_WINDOW) {
                all.pop_front();
            }
        }
        let Ok(mut f) = self.fails.lock() else { return false };
        let q = f.entry((ip, level)).or_default();
        q.push_back(now);
        while q.front().is_some_and(|t| now.duration_since(*t) > FAIL_WINDOW) {
            q.pop_front();
        }
        if q.len() >= FAIL_LIMIT {
            q.clear();
            if let Ok(mut b) = self.blocked.lock() {
                b.insert((ip, level), now + BLOCK_FOR);
            }
            return true;
        }
        false
    }

    /// Many failures overall: control logins are slowed.
    pub fn slowed(&self) -> bool {
        let now = Instant::now();
        self.all.lock().map(|a| a.iter().filter(|t| now.duration_since(**t) <= FAIL_WINDOW).count() > SLOW_LIMIT).unwrap_or(false)
    }

    pub fn clear(&self, ip: IpAddr, level: &'static str) {
        if let Ok(mut f) = self.fails.lock() {
            f.remove(&(ip, level));
        }
    }
}

/// A device request waiting at the station.
#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub public: crate::DeviceRequest,
    /// Set once approved, handed to the client on its next poll.
    pub key: Option<String>,
    pub denied: bool,
}

/// What a request handler needs.
pub(crate) struct Ctx<'a> {
    pub shared: &'a Shared,
    pub client: &'a Client,
    /// The base path this request used (`""` or `/reddv`).
    pub prefix: &'a str,
    pub tls: bool,
}

fn store(ctx: &Ctx) -> Result<RemoteStore, Response> {
    RemoteStore::open(&ctx.shared.config().settings)
        .map_err(|e| Response::error("500 Internal Server Error", "unavailable", &format!("Settings could not be opened: {e}"), None))
}

fn level_static(level: &str) -> &'static str {
    if level == "control" {
        "control"
    } else {
        "listen"
    }
}

/// The sign-in settings of a level.
fn level_auth(cfg: &RemoteConfig, level: &str) -> crate::LevelAuth {
    if level == "control" {
        cfg.control.clone()
    } else {
        cfg.listen.clone()
    }
}

/// What `info` and the sign-in form show: the method, with `+totp` when an
/// authenticator code follows the password.
fn auth_name(a: &crate::LevelAuth) -> String {
    if a.mode.needs_password() && !a.totp_secret.is_empty() {
        format!("{}+totp", a.mode.as_str())
    } else {
        a.mode.as_str().to_owned()
    }
}

/// `GET /{level}/api/info`.
pub(crate) fn info(ctx: &Ctx, level: &str) -> Response {
    let cfg = ctx.shared.config();
    let a = level_auth(&cfg, level);
    let mut v = json!({
        "api": crate::API_VERSION,
        "station": cfg.station,
        "version": cfg.version,
        "level": level,
        "auth": auth_name(&a),
        "privateClient": ctx.client.private,
        "tls": if ctx.tls { "on" } else { "none" },
        "openHere": a.mode != AuthMode::Open || ctx.client.private || a.open_anywhere,
    });
    if level == "control" {
        v["enabled"] = cfg.control_enabled.into();
        // The Instance ID is not a secret, but only nearby clients get it filled in.
        if ctx.client.private {
            v["instanceId"] = cfg.instance_id.clone().into();
        }
        v["pinHere"] = (a.mode != AuthMode::Pin || ctx.client.private || a.open_anywhere).into();
        v["remember"] = true.into();
    }
    Response::json("200 OK", &v)
}

/// A recognised device by address rule: the most specific network containing `ip`.
fn ip_rule(store: &RemoteStore, ip: IpAddr) -> Option<RemoteDevice> {
    store
        .devices()
        .into_iter()
        .filter(|d| d.kind == "ip" && !d.suspended)
        .filter_map(|d| {
            let net: IpNet = d.net.parse().ok()?;
            net.contains(ip).then(|| (net.to_string().rsplit('/').next().and_then(|p| p.parse::<u8>().ok()).unwrap_or(0), d))
        })
        .max_by_key(|(p, _)| *p)
        .map(|(_, d)| d)
}

fn cookie(ctx: &Ctx, name: &str, path: &str, value: &str, max_age_s: i64) -> String {
    let secure = if ctx.tls { "; Secure" } else { "" };
    format!("Set-Cookie: {name}={value}; Path={}/{path}; HttpOnly; SameSite=Strict; Max-Age={max_age_s}{secure}", ctx.prefix)
}

/// `POST /{level}/api/login`.
pub(crate) fn login(ctx: &Ctx, head: &Head, level: &str, body: &[u8]) -> Response {
    let level = level_static(level);
    let ip = ctx.client.ip;
    let addr = ip.to_string();
    let cfg = ctx.shared.config();
    let control = level == "control";
    if control {
        if !cfg.control_enabled {
            return Response::error("403 Forbidden", "notAllowed", "Remote control is off at this station.", None);
        }
        // Plain HTTP carries the PIN in the clear unless a proxy in front adds TLS.
        if !ctx.tls && !ctx.client.via_proxy && !ip.is_loopback() {
            return Response::error(
                "403 Forbidden",
                "notAllowed",
                "Remote control needs HTTPS: this station serves plain HTTP, which is only for use behind a TLS proxy.",
                None,
            );
        }
        if let Some(s) = ctx.shared.control.blocked_for() {
            return Response::error("423 Locked", "remoteBlocked", &format!("Remote control is blocked at the station for {} more minutes.", s.div_ceil(60)), Some(s));
        }
    }
    if let Some(s) = ctx.shared.guard.blocked_for(ip, level) {
        return Response::error("423 Locked", "blocked", &format!("Too many wrong attempts from your address. Try again in {} minutes.", s.div_ceil(60)), Some(s));
    }
    if control && ctx.shared.guard.slowed() && !ip.is_loopback() {
        std::thread::sleep(SLOW_DELAY);
    }
    let req: Value = serde_json::from_slice(body).unwrap_or(Value::Object(Default::default()));
    // An enrolled app signs a challenge instead (section 3a).
    if let Some(app) = req.get("appDevice").filter(|v| v.is_object()) {
        return crate::enrol::app_login(ctx, level, app);
    }
    let text = |k: &str| req.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let a = level_auth(&cfg, level);
    let store = match store(ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let lifetime = if control { crate::control::MAX_LIFETIME_MS } else { LISTEN_REMEMBER_MS };

    // Resuming a control session within its grace period (or after the
    // station restarted): no credentials.
    if control {
        if let Some(t) = text("resume") {
            return match store.session(&t).filter(|s| s.level == "control") {
                Some(s) => {
                    let device = s.device_id.as_deref().and_then(|id| store.device(id));
                    if s.device_id.is_some() && device.as_ref().is_none_or(|d| d.suspended) {
                        return Response::error("403 Forbidden", "deviceRevoked", "This device's access was removed at the station.", None);
                    }
                    match become_controller(ctx, &store, &t, device.as_ref(), text("clientName"), None, s.expires_ms) {
                        Ok(()) => success(ctx, level, &t, s.expires_ms, device.as_ref(), None),
                        Err(r) => r,
                    }
                }
                None => Response::error("401 Unauthorized", "signedOut", "That session has ended; sign in again.", None),
            };
        }
        // A remembered sign-in (browsers): from the body or its cookie.
        let remembered = text("remembered").or_else(|| head.cookie(REMEMBER_COOKIE)).filter(|t| !t.is_empty());
        if let Some(r) = remembered {
            let s = store.session(&r).filter(crate::control::remember_valid);
            let Some(s) = s else {
                store.delete_session(&r);
                return Response::error("401 Unauthorized", "rememberExpired", "Please sign in again (remembered sign-in expired).", None)
                    .with(&cookie(ctx, REMEMBER_COOKIE, "control", "", 0));
            };
            let device = s.device_id.as_deref().and_then(|id| store.device(id));
            if s.device_id.is_some() && device.as_ref().is_none_or(|d| d.suspended) {
                store.delete_session(&r);
                return Response::error("403 Forbidden", "deviceRevoked", "This device's access was removed at the station.", None);
            }
            if a.mode.needs_device() && device.is_none() {
                store.delete_session(&r);
                return Response::error("401 Unauthorized", "rememberExpired", "Please sign in again (remembered sign-in expired).", None);
            }
            let token = store.create_session(level, device.as_ref().map(|d| d.id.as_str()), lifetime);
            if let Err(resp) = become_controller(ctx, &store, &token, device.as_ref(), text("clientName"), Some(r.clone()), now_ms() + lifetime) {
                store.delete_session(&token);
                return resp;
            }
            store.touch_session(&r);
            store.log(level, "login", &addr, &device.as_ref().map(|d| d.name.clone()).unwrap_or_default(), "remembered sign-in");
            return success(ctx, level, &token, now_ms() + lifetime, device.as_ref(), None);
        }
    }

    // A device key identifies the device, whatever the sign-in method. A key
    // the station no longer knows (the device was revoked) only matters when
    // this sign-in needs a device; otherwise it is ignored and the browser is
    // told to forget it.
    let mut device = None;
    let mut stale_key = false;
    if let Some(k) = text("deviceKey") {
        match store.device_by_key(&k) {
            Some(d) if d.suspended => {
                store.log(level, "refused", &addr, &d.name, "suspended device");
                return Response::error("403 Forbidden", "deviceSuspended", "This device is suspended. Re-enable it at the station (Setup > Remote control > Devices).", None);
            }
            Some(d) => device = Some(d),
            None if a.mode.needs_device() => {
                return Response::error("403 Forbidden", "deviceRevoked", "This device is no longer registered at the station. Ask for a new invite.", None);
            }
            None => stale_key = true,
        }
    }
    if control && device.as_ref().is_some_and(|d| d.level != "control") {
        if a.mode.needs_device() {
            return Response::error("403 Forbidden", "deviceRequired", "This device is registered for listening only. Ask the station for a control invite.", None);
        }
        // Recognised, but not as a control device: sign in as an unregistered one.
        device = None;
    }
    let dev_name = device.as_ref().map(|d| d.name.clone()).unwrap_or_default();
    let wrong = |what: &str| {
        std::thread::sleep(WRONG_DELAY);
        let blocked = ctx.shared.guard.fail(ip, level);
        store.log(level, "loginFailed", &addr, &dev_name, what);
        if blocked {
            store.log(level, "blocked", &addr, &dev_name, "5 wrong attempts in 15 minutes");
        }
        if let Some(d) = &device {
            if store.device_failure(&d.id) >= DEVICE_FAIL_LIMIT {
                store.set_suspended(&d.id, true);
                store.log(level, "deviceSuspended", &addr, &d.name, "10 wrong attempts in a row");
            }
        }
    };
    if control {
        if text("instanceId").as_deref() != Some(cfg.instance_id.as_str()) {
            wrong("wrong Instance ID");
            return Response::error("401 Unauthorized", "badCredentials", "The Instance ID, PIN or password is not right.", None);
        }
        if a.mode == AuthMode::Pin && !ctx.client.private && !a.open_anywhere {
            return Response::error("403 Forbidden", "notAllowed", "Control by PIN is limited to private networks at this station.", None);
        }
    }
    if a.mode == AuthMode::Open && !ctx.client.private && !a.open_anywhere {
        return Response::error("403 Forbidden", "notAllowed", "Open listening is limited to private networks at this station.", None);
    }
    if a.mode.needs_device() && device.is_none() {
        let msg = if control { "Remote control needs a registered device. Ask the station for an invite." } else { "This station only lets registered devices listen. Ask for an invite." };
        return Response::error("403 Forbidden", "deviceRequired", msg, None);
    }
    let not_set_up = || Response::error("403 Forbidden", "notAllowed", if control { "Remote control is not set up at the station yet." } else { "Listening is not set up at the station yet." }, None);
    if a.mode.needs_pin() {
        if a.pin_hash.is_empty() {
            return not_set_up();
        }
        if !text("pin").is_some_and(|p| security::verify_secret(&p, &a.pin_hash)) {
            wrong("wrong PIN");
            return Response::error("401 Unauthorized", "badCredentials", if control { "The Instance ID, PIN or password is not right." } else { "That PIN is not right." }, None);
        }
    }
    if a.mode.needs_password() {
        if a.password_hash.is_empty() {
            return not_set_up();
        }
        if !text("password").is_some_and(|p| security::verify_secret(&p, &a.password_hash)) {
            wrong("wrong password");
            return Response::error("401 Unauthorized", "badCredentials", if control { "The Instance ID, PIN or password is not right." } else { "That password is not right." }, None);
        }
        if !a.totp_secret.is_empty() {
            let Some(code) = text("totp") else {
                return Response::error("401 Unauthorized", "totpRequired", "Enter the code from your authenticator app.", None);
            };
            let now_s = (now_ms() / 1000) as u64;
            let slot = usize::from(control);
            let mut last = ctx.shared.totp_last.lock().unwrap_or_else(|e| e.into_inner());
            match security::totp_verify(&a.totp_secret, &code, now_s, last[slot]) {
                Some(step) => {
                    if step != now_s / 30 {
                        store.log(level, "clock", &addr, &dev_name, "authenticator code one step off: check the clocks");
                    }
                    last[slot] = Some(step);
                }
                None => {
                    drop(last);
                    wrong("wrong authenticator code");
                    return Response::error("401 Unauthorized", "badTotp", "That authenticator code is not right (or was already used).", None);
                }
            }
        }
    }
    ctx.shared.guard.clear(ip, level);
    let device = if control { device } else { device.or_else(|| ip_rule(&store, ip)) };
    if let Some(d) = &device {
        store.touch_device(&d.id);
    }
    let token = store.create_session(level, device.as_ref().map(|d| d.id.as_str()), lifetime);
    let name = device.as_ref().map(|d| d.name.clone()).or_else(|| text("clientName")).unwrap_or_default();
    // Remember me (control, browsers): a separate long-lived sign-in.
    let remember = (control && req.get("remember").and_then(Value::as_bool) == Some(true))
        .then(|| store.create_session(crate::control::REMEMBER_LEVEL, device.as_ref().map(|d| d.id.as_str()), crate::control::REMEMBER_MAX_MS));
    if control {
        if let Err(resp) = become_controller(ctx, &store, &token, device.as_ref(), text("clientName"), remember.clone(), now_ms() + lifetime) {
            store.delete_session(&token);
            if let Some(r) = &remember {
                store.delete_session(r);
            }
            return resp;
        }
    }
    store.log(level, "login", &addr, &name, &auth_name(&a));
    let r = success(ctx, level, &token, now_ms() + lifetime, device.as_ref(), remember.as_deref());
    if stale_key { r.with_json_field("forgetDeviceKey", json!(true)) } else { r }
}

const REMEMBER_COOKIE: &str = "reddv_control_remember";

/// Take control with this session, unless someone else has it.
pub(crate) fn become_controller(ctx: &Ctx, store: &RemoteStore, token: &str, device: Option<&RemoteDevice>, client_name: Option<String>, remember: Option<String>, ends_at_ms: i64) -> Result<(), Response> {
    let cfg = ctx.shared.config();
    let idle_min = device.and_then(|d| d.idle_minutes).unwrap_or(cfg.control.idle_minutes);
    let claim = crate::control::Claim {
        token: token.to_owned(),
        device_id: device.map(|d| d.id.clone()),
        device_name: device.map(|d| d.name.clone()).or(client_name).unwrap_or_default(),
        address: ctx.client.ip,
        idle_ms: (idle_min > 0).then_some(idle_min as i64 * 60_000),
        remember,
        ends_at_ms,
    };
    crate::control::claim(ctx.shared, claim).map_err(|msg| {
        store.log("control", "refused", &ctx.client.ip.to_string(), &device.map(|d| d.name.clone()).unwrap_or_default(), "another device controls");
        Response::error("409 Conflict", "controlBusy", &msg, None)
    })
}

pub(crate) fn success(ctx: &Ctx, level: &str, token: &str, expires_at: i64, device: Option<&RemoteDevice>, remember: Option<&str>) -> Response {
    let max_age = (expires_at - now_ms()).max(0) / 1000;
    let mut r = Response::json(
        "200 OK",
        &json!({ "token": token, "level": level, "expiresAt": expires_at, "deviceName": device.map(|d| d.name.clone()), "remembered": remember }),
    )
    .with(&cookie(ctx, &format!("reddv_{level}"), level, token, max_age));
    if let Some(rm) = remember {
        r = r.with(&cookie(ctx, REMEMBER_COOKIE, "control", rm, crate::control::REMEMBER_MAX_MS / 1000));
    }
    r
}

/// The session token a request carries: cookie, bearer header or `token` query.
pub(crate) fn token_of(head: &Head, level: &str) -> Option<String> {
    head.cookie(&format!("reddv_{level}"))
        .or_else(|| head.header("Authorization").and_then(|a| a.strip_prefix("Bearer ")).map(|t| t.trim().to_owned()))
        .or_else(|| head.query("token"))
        .filter(|t| !t.is_empty())
}

/// A signed-in session: its token and device.
pub(crate) struct Authed {
    pub token: String,
    pub device: Option<RemoteDevice>,
}

/// Check a request's session token for `level`. A control session must be
/// the controller's (after a restart of the server it takes control again,
/// unless someone else has meanwhile).
pub(crate) fn session(ctx: &Ctx, head: &Head, level: &str) -> Result<Authed, Response> {
    let unauth = || Response::error("401 Unauthorized", "signedOut", "Please sign in.", None);
    let token = token_of(head, level).ok_or_else(unauth)?;
    let store = store(ctx)?;
    let s = store.session(&token).filter(|s| s.level == level).ok_or_else(unauth)?;
    let device = match s.device_id.as_deref() {
        Some(id) => match store.device(id) {
            Some(d) if !d.suspended => Some(d),
            _ => return Err(Response::error("403 Forbidden", "deviceRevoked", "This device's access was removed at the station.", None)),
        },
        None => None,
    };
    if level == "control" && !ctx.shared.control.is(&token) {
        let cfg = ctx.shared.config();
        if !cfg.control_enabled {
            return Err(Response::error("403 Forbidden", "notAllowed", "Remote control is off at this station.", None));
        }
        if ctx.shared.control.busy_with(Some(&token)).is_some() {
            // Someone else took control meanwhile: this session is over.
            store.delete_session(&token);
            return Err(unauth());
        }
        become_controller(ctx, &store, &token, device.as_ref(), None, None, s.expires_ms)?;
    }
    store.touch_session(&token);
    Ok(Authed { token, device })
}

/// `POST /{level}/api/logout`: ends the session (control: and forgets this
/// browser's remembered sign-in).
pub(crate) fn logout(ctx: &Ctx, head: &Head, level: &str) -> Response {
    let token = token_of(head, level);
    if let (Some(t), Ok(store)) = (&token, store(ctx)) {
        if level == "control" && ctx.shared.control.is(t) {
            crate::control::release(ctx.shared, Some((4003, "signedOut", "Signed out.")));
        }
        store.delete_session(t);
        if level == "control" {
            if let Some(r) = head.cookie(REMEMBER_COOKIE) {
                store.delete_session(&r);
            }
        }
        store.log(level, "logout", &ctx.client.ip.to_string(), "", "");
    }
    let mut r = Response::json("200 OK", &json!({ "ok": true })).with(&cookie(ctx, &format!("reddv_{level}"), level, "", 0));
    if level == "control" {
        r = r.with(&cookie(ctx, REMEMBER_COOKIE, "control", "", 0));
    }
    r
}

/// `POST /control/api/release`: give control back now (the console's
/// *Listen only* link), without the 60 s grace hold a dropped connection
/// gets. Unlike logout, this browser's remembered sign-in stays, so coming
/// back to Control takes it again without the PIN.
pub(crate) fn release(ctx: &Ctx, head: &Head) -> Response {
    if let Some(t) = token_of(head, "control") {
        if ctx.shared.control.is(&t) {
            crate::control::release(ctx.shared, Some((4005, "released", "You gave control back.")));
            if let Ok(store) = store(ctx) {
                store.log("control", "released", &ctx.client.ip.to_string(), "", "");
            }
        } else if let Ok(store) = store(ctx) {
            store.delete_session(&t);
        }
    }
    Response::json("200 OK", &json!({ "ok": true })).with(&cookie(ctx, "reddv_control", "control", "", 0))
}

/// `POST /{level}/api/device/request`: ask to be remembered.
pub(crate) fn device_request(ctx: &Ctx, level: &str, body: &[u8]) -> Response {
    let req: Value = serde_json::from_slice(body).unwrap_or_default();
    let name: String = req.get("name").and_then(Value::as_str).unwrap_or("").trim().chars().take(40).collect();
    if name.is_empty() {
        return Response::error("400 Bad Request", "badRequest", "Give this device a name.", None);
    }
    let Ok(mut list) = ctx.shared.requests.lock() else { return Response::error("500 Internal Server Error", "unavailable", "Try again.", None) };
    let now = now_ms();
    list.retain(|r| now - r.public.created_ms < REQUEST_TTL_MS);
    if list.iter().filter(|r| r.public.address == ctx.client.ip.to_string()).count() >= 3 || list.len() >= 20 {
        return Response::error("429 Too Many Requests", "slowDown", "Too many requests are waiting at the station.", None);
    }
    let id = security::random_key()[..16].to_owned();
    list.push(Request {
        public: crate::DeviceRequest { id: id.clone(), name, level: level.into(), address: ctx.client.ip.to_string(), created_ms: now },
        key: None,
        denied: false,
    });
    Response::json("200 OK", &json!({ "id": id }))
}

/// `GET /{level}/api/device/request/{id}`.
pub(crate) fn device_request_poll(ctx: &Ctx, id: &str) -> Response {
    let Ok(mut list) = ctx.shared.requests.lock() else { return Response::error("500 Internal Server Error", "unavailable", "Try again.", None) };
    let now = now_ms();
    let Some(i) = list.iter().position(|r| r.public.id == id && now - r.public.created_ms < REQUEST_TTL_MS) else {
        return Response::json("200 OK", &json!({ "state": "expired" }));
    };
    if list[i].denied {
        list.remove(i);
        return Response::json("200 OK", &json!({ "state": "denied" }));
    }
    match list[i].key.clone() {
        Some(k) => {
            list.remove(i);
            Response::json("200 OK", &json!({ "state": "approved", "deviceKey": k }))
        }
        None => Response::json("200 OK", &json!({ "state": "pending" })),
    }
}

pub(crate) fn pending_requests(shared: &Shared) -> Vec<crate::DeviceRequest> {
    let now = now_ms();
    shared
        .requests
        .lock()
        .map(|l| l.iter().filter(|r| r.key.is_none() && !r.denied && now - r.public.created_ms < REQUEST_TTL_MS).map(|r| r.public.clone()).collect())
        .unwrap_or_default()
}

pub(crate) fn answer_request(shared: &Shared, id: &str, approve: bool, name: &str, idle_minutes: Option<u32>) -> Result<(), String> {
    let cfg = shared.config();
    let mut list = shared.requests.lock().map_err(|_| "busy".to_string())?;
    let r = list.iter_mut().find(|r| r.public.id == id).ok_or("That request has expired.")?;
    let store = RemoteStore::open(&cfg.settings)?;
    if approve {
        let name = if name.trim().is_empty() { r.public.name.clone() } else { name.trim().to_owned() };
        let (d, key) = store.create_device(&name, &r.public.level, "approved", "", idle_minutes)?;
        store.log(&r.public.level, "deviceApproved", &r.public.address, &d.name, "");
        r.key = key;
    } else {
        store.log(&r.public.level, "deviceDenied", &r.public.address, &r.public.name, "");
        r.denied = true;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(headers: &[(&str, &str)]) -> Head {
        Head { headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), ..Default::default() }
    }

    fn cfg(trusted: &[&str]) -> RemoteConfig {
        RemoteConfig {
            port: 0,
            tls: None,
            access: crate::Access::Anywhere,
            trusted_proxies: trusted.iter().map(|s| s.parse().unwrap()).collect(),
            base_path: String::new(),
            listen: crate::LevelAuth {
                mode: AuthMode::Open,
                pin_hash: String::new(),
                password_hash: String::new(),
                totp_secret: String::new(),
                open_anywhere: false,
                idle_minutes: 30,
            },
            control: crate::LevelAuth {
                mode: AuthMode::DevicePin,
                pin_hash: String::new(),
                password_hash: String::new(),
                totp_secret: String::new(),
                open_anywhere: false,
                idle_minutes: 30,
            },
            control_enabled: false,
            instance_id: "48213907".into(),
            ptt_limit_s: 180,
            app_unlock: true,
            extra_attestation_roots: vec![],
            settings: std::path::PathBuf::new(),
            buffer_ms: 150,
            station: "N0CALL".into(),
            version: "0".into(),
        }
    }

    #[test]
    fn real_client_only_through_trusted_proxies() {
        let proxy: IpAddr = "192.168.1.5".parse().unwrap();
        let h = head(&[("X-Forwarded-For", "8.8.8.8, 192.168.1.6")]);
        // Trusted chain: the nearest untrusted hop is the client.
        let c = Client::resolve(proxy, &h, &cfg(&["192.168.1.5", "192.168.1.6"]));
        assert_eq!((c.ip.to_string(), c.private, c.untrusted_forwarding), ("8.8.8.8".into(), false, false));
        // Not trusted: headers ignored and the request counts as not private.
        let c = Client::resolve(proxy, &h, &cfg(&[]));
        assert_eq!((c.ip, c.private, c.untrusted_forwarding), (proxy, false, true));
        // No headers: the peer, private.
        let c = Client::resolve(proxy, &head(&[]), &cfg(&[]));
        assert!(c.private && !c.untrusted_forwarding);
        // Forwarded: for="[2001:db8::1]:4711"
        let c = Client::resolve(proxy, &head(&[("Forwarded", "for=\"[2001:db8::1]:4711\";proto=https")]), &cfg(&["192.168.1.5"]));
        assert_eq!(c.ip.to_string(), "2001:db8::1");
    }

    #[test]
    fn guard_blocks_after_five_but_never_loopback() {
        let g = Guard::default();
        let ip: IpAddr = "10.0.0.9".parse().unwrap();
        for _ in 0..4 {
            assert!(!g.fail(ip, "listen"));
        }
        assert!(g.fail(ip, "listen"));
        assert!(g.blocked_for(ip, "listen").is_some());
        assert!(g.blocked_for(ip, "control").is_none(), "per level");
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        for _ in 0..10 {
            assert!(!g.fail(lo, "listen"));
        }
        assert!(g.blocked_for(lo, "listen").is_none());
    }
}
