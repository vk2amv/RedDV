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

//! App devices (docs/REMOTE-API.md section 3a): enrolment by the one-time
//! code of the *Add phone* QR or by Instance ID and password, the sign-in
//! challenges, and signing in with an app device's key.

use crate::attest;
use crate::auth::{self, Ctx};
use crate::http::Response;
use reddv_core::remote_store::{now_ms, AppKey, RemoteStore};
use reddv_core::security;
use serde_json::{json, Value};

/// An *Add phone* code works once, for this long.
pub(crate) const CODE_TTL_MS: i64 = 10 * 60_000;
/// A sign-in challenge must be signed within this long.
const CHALLENGE_TTL_MS: i64 = 60_000;
/// An enrolment challenge (password enrolment) lasts this long.
const ENROL_CHALLENGE_TTL_MS: i64 = 10 * 60_000;
/// Outstanding challenges kept at most (oldest dropped).
const MAX_NONCES: usize = 200;

#[derive(Debug, Clone)]
pub(crate) struct Nonce {
    pub bytes: Vec<u8>,
    /// `None`: for an enrolment; otherwise the device and level signing in.
    pub device: Option<(String, &'static str)>,
    pub expires_ms: i64,
}

#[derive(Default)]
pub(crate) struct EnrolState {
    pub codes: std::sync::Mutex<Vec<(String, i64)>>,
    pub nonces: std::sync::Mutex<Vec<Nonce>>,
}

impl EnrolState {
    pub fn new_code(&self) -> (String, i64) {
        let code = security::random_key()[..16].to_owned();
        let expires = now_ms() + CODE_TTL_MS;
        if let Ok(mut c) = self.codes.lock() {
            c.retain(|(_, e)| *e > now_ms());
            c.push((code.clone(), expires));
        }
        (code, expires)
    }

    /// Use a code (once).
    fn take_code(&self, code: &str) -> bool {
        let Ok(mut c) = self.codes.lock() else { return false };
        let now = now_ms();
        c.retain(|(_, e)| *e > now);
        match c.iter().position(|(k, _)| k == code) {
            Some(i) => {
                c.remove(i);
                true
            }
            None => false,
        }
    }

    fn new_nonce(&self, device: Option<(String, &'static str)>, ttl_ms: i64) -> Vec<u8> {
        let bytes = security::random_bytes(32);
        if let Ok(mut n) = self.nonces.lock() {
            let now = now_ms();
            n.retain(|x| x.expires_ms > now);
            if n.len() >= MAX_NONCES {
                n.remove(0);
            }
            n.push(Nonce { bytes: bytes.clone(), device, expires_ms: now + ttl_ms });
        }
        bytes
    }

    /// Use a challenge (once) issued for `device` (or for an enrolment).
    fn take_nonce(&self, bytes: &[u8], device: Option<(&str, &str)>) -> bool {
        let Ok(mut n) = self.nonces.lock() else { return false };
        let now = now_ms();
        n.retain(|x| x.expires_ms > now);
        let pos = n.iter().position(|x| x.bytes == bytes && x.device.as_ref().map(|(d, l)| (d.as_str(), *l)) == device);
        match pos {
            Some(i) => {
                n.remove(i);
                true
            }
            None => false,
        }
    }
}

fn b64_field(req: &Value, key: &str) -> Option<Vec<u8>> {
    req.get(key).and_then(Value::as_str).and_then(security::b64_decode).filter(|v| !v.is_empty())
}

/// `POST /control/api/enrol/challenge`: the attestation challenge for an
/// enrolment by password (the QR route uses its code instead).
pub(crate) fn enrol_challenge(ctx: &Ctx) -> Response {
    if let Err(r) = control_open(ctx) {
        return r;
    }
    let bytes = ctx.shared.enrol.new_nonce(None, ENROL_CHALLENGE_TTL_MS);
    Response::json("200 OK", &json!({ "challenge": security::b64(&bytes), "expiresInS": ENROL_CHALLENGE_TTL_MS / 1000 }))
}

/// Remote control is on, over HTTPS (or a TLS proxy, or this PC), and not blocked.
fn control_open(ctx: &Ctx) -> Result<(), Response> {
    let cfg = ctx.shared.config();
    if !cfg.control_enabled {
        return Err(Response::error("403 Forbidden", "notAllowed", "Remote control is off at this station.", None));
    }
    if !ctx.tls && !ctx.client.via_proxy && !ctx.client.ip.is_loopback() {
        return Err(Response::error("403 Forbidden", "notAllowed", "Remote control needs HTTPS: this station serves plain HTTP, which is only for use behind a TLS proxy.", None));
    }
    if let Some(s) = ctx.shared.control.blocked_for() {
        return Err(Response::error("423 Locked", "remoteBlocked", &format!("Remote control is blocked at the station for {} more minutes.", s.div_ceil(60)), Some(s)));
    }
    if let Some(s) = ctx.shared.guard.blocked_for(ctx.client.ip, "control") {
        return Err(Response::error("423 Locked", "blocked", &format!("Too many wrong attempts from your address. Try again in {} minutes.", s.div_ceil(60)), Some(s)));
    }
    Ok(())
}

/// `POST /control/api/enrol`.
pub(crate) fn enrol(ctx: &Ctx, body: &[u8]) -> Response {
    if let Err(r) = control_open(ctx) {
        return r;
    }
    let cfg = ctx.shared.config();
    let addr = ctx.client.ip.to_string();
    let req: Value = serde_json::from_slice(body).unwrap_or_default();
    let text = |k: &str| req.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let bad = |code: &str, msg: &str| Response::error("400 Bad Request", code, msg, None);
    let name: String = text("name").unwrap_or_default().chars().take(40).collect();
    if name.is_empty() {
        return bad("badRequest", "Give the phone a name.");
    }
    let Some(public_key) = b64_field(&req, "publicKey") else { return bad("badRequest", "The app sent no public key.") };
    if let Err(e) = attest::p256_point(&public_key) {
        return bad("badKey", &e);
    }
    let listen_key = b64_field(&req, "listenPublicKey");
    if let Some(Err(e)) = listen_key.as_deref().map(attest::p256_point) {
        return bad("badKey", &e);
    }
    let chain: Vec<Vec<u8>> = req
        .get("attestation")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|c| c.as_str().and_then(security::b64_decode)).collect())
        .unwrap_or_default();
    let store = match RemoteStore::open(&cfg.settings) {
        Ok(s) => s,
        Err(e) => return Response::error("500 Internal Server Error", "unavailable", &format!("Settings could not be opened: {e}"), None),
    };
    // Who may enrol: the one-time code, or the Instance ID and the control password.
    let challenge: Vec<u8> = if let Some(code) = text("code") {
        if !ctx.shared.enrol.take_code(&code) {
            store.log("control", "enrolFailed", &addr, &name, "unknown, used or expired code");
            return Response::error("401 Unauthorized", "badCode", "That code is not valid any more: show a new one at the station (Setup > Remote control > Add phone).", None);
        }
        code.into_bytes()
    } else {
        if text("pin").is_some() && text("password").is_none() {
            return Response::error("403 Forbidden", "passwordRequired", "A PIN is not accepted for enrolling the app: scan the QR code from Setup > Remote control > Add phone.", None);
        }
        if cfg.control.password_hash.is_empty() {
            return Response::error("403 Forbidden", "passwordRequired", "This station has no control password: scan the QR code from Setup > Remote control > Add phone.", None);
        }
        let Some(ch) = b64_field(&req, "challenge").filter(|c| ctx.shared.enrol.take_nonce(c, None)) else {
            return bad("badChallenge", "Ask for a new enrolment challenge and try again.");
        };
        let wrong = |what: &str| {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let blocked = ctx.shared.guard.fail(ctx.client.ip, "control");
            store.log("control", "enrolFailed", &addr, &name, what);
            if blocked {
                store.log("control", "blocked", &addr, &name, "5 wrong attempts in 15 minutes");
            }
        };
        if text("instanceId").as_deref() != Some(cfg.instance_id.as_str()) || !text("password").is_some_and(|p| security::verify_secret(&p, &cfg.control.password_hash)) {
            wrong("wrong Instance ID or password");
            return Response::error("401 Unauthorized", "badCredentials", "The Instance ID or password is not right.", None);
        }
        if !cfg.control.totp_secret.is_empty() {
            let Some(code) = text("totp") else {
                return Response::error("401 Unauthorized", "totpRequired", "Enter the code from your authenticator app.", None);
            };
            let now_s = (now_ms() / 1000) as u64;
            let mut last = ctx.shared.totp_last.lock().unwrap_or_else(|e| e.into_inner());
            match security::totp_verify(&cfg.control.totp_secret, &code, now_s, last[1]) {
                Some(step) => last[1] = Some(step),
                None => {
                    drop(last);
                    wrong("wrong authenticator code");
                    return Response::error("401 Unauthorized", "badTotp", "That authenticator code is not right (or was already used).", None);
                }
            }
        }
        ch
    };
    // The key itself: attested by the phone's secure hardware.
    let trusted = attest::roots(&cfg.extra_attestation_roots);
    let mut checked = if chain.is_empty() { Err("The app sent no attestation.".to_string()) } else { attest::verify(&chain, &public_key, &challenge, &trusted) };
    // A genuine chain: is any of its keys on Google's revocation list?
    if checked.is_ok() && attest::google_rooted(&chain) {
        match ctx.shared.revocations.revoked(&chain) {
            Some(r) if !r.is_empty() => checked = Err(format!("The phone's attestation key has been revoked by Google ({}).", r.join(", "))),
            Some(_) => {}
            None => store.log("control", "enrolNote", &addr, &name, "Google's revocation list could not be fetched; enrolled without that check"),
        }
    }
    let key = match (&checked, cfg.app_unlock) {
        (Ok(a), true) if !a.unlock => {
            store.log("control", "enrolFailed", &addr, &name, "key does not need the phone unlocked");
            return Response::error(
                "401 Unauthorized",
                "unlockRequired",
                "This station needs the app's key to work only after the phone is unlocked (fingerprint, face or screen lock). Turn on the phone's screen lock and enrol again.",
                None,
            );
        }
        (Err(e), true) => {
            store.log("control", "enrolFailed", &addr, &name, e);
            return Response::error("401 Unauthorized", "attestationFailed", &format!("{e} This station only enrols phones whose key the secure hardware vouches for (Setup > Remote control > App devices must unlock)."), None);
        }
        (Ok(a), _) => AppKey { public_key, listen_public_key: listen_key, attested: true, unlock: a.unlock, security: a.security.into() },
        // Unlock to control off: an unattested key is accepted (an emulator, an older phone).
        (Err(_), false) => AppKey { public_key, listen_public_key: listen_key, attested: false, unlock: false, security: "unattested".into() },
    };
    match store.create_app_device(&name, &key) {
        Ok(d) => {
            ctx.shared.guard.clear(ctx.client.ip, "control");
            store.log("control", "enrolled", &addr, &d.name, &format!("app device ({}, {})", key.security, if key.unlock { "unlock to control" } else { "no unlock" }));
            Response::json(
                "200 OK",
                &json!({ "deviceId": d.id, "name": d.name, "level": "control", "attested": key.attested, "unlock": key.unlock, "security": key.security }),
            )
        }
        Err(e) => Response::error("500 Internal Server Error", "unavailable", &e, None),
    }
}

/// `POST /{level}/api/challenge`: a challenge for an app device to sign.
pub(crate) fn challenge(ctx: &Ctx, level: &'static str, body: &[u8]) -> Response {
    let req: Value = serde_json::from_slice(body).unwrap_or_default();
    let id = req.get("deviceId").and_then(Value::as_str).unwrap_or("").to_owned();
    let store = match RemoteStore::open(&ctx.shared.config().settings) {
        Ok(s) => s,
        Err(e) => return Response::error("500 Internal Server Error", "unavailable", &e, None),
    };
    match store.device(&id) {
        Some(d) if d.kind == "app" && d.suspended => {
            Response::error("403 Forbidden", "deviceSuspended", "This phone is suspended. Re-enable it at the station (Setup > Remote control > Devices).", None)
        }
        Some(d) if d.kind == "app" => {
            let bytes = ctx.shared.enrol.new_nonce(Some((d.id, level)), CHALLENGE_TTL_MS);
            Response::json("200 OK", &json!({ "challenge": security::b64(&bytes), "expiresInS": CHALLENGE_TTL_MS / 1000 }))
        }
        _ => Response::error("403 Forbidden", "deviceRevoked", "This phone is not enrolled at the station (any more). Enrol it again.", None),
    }
}

/// Sign in with `appDevice { deviceId, challenge, signature }`.
pub(crate) fn app_login(ctx: &Ctx, level: &'static str, app: &Value) -> Response {
    let cfg = ctx.shared.config();
    let addr = ctx.client.ip.to_string();
    let store = match RemoteStore::open(&cfg.settings) {
        Ok(s) => s,
        Err(e) => return Response::error("500 Internal Server Error", "unavailable", &e, None),
    };
    let id = app.get("deviceId").and_then(Value::as_str).unwrap_or("");
    let device = match store.device(id) {
        Some(d) if d.kind == "app" && d.suspended => {
            return Response::error("403 Forbidden", "deviceSuspended", "This phone is suspended. Re-enable it at the station (Setup > Remote control > Devices).", None)
        }
        Some(d) if d.kind == "app" => d,
        _ => return Response::error("403 Forbidden", "deviceRevoked", "This phone is not enrolled at the station (any more). Enrol it again.", None),
    };
    let Some(key) = store.app_key(&device.id) else {
        return Response::error("403 Forbidden", "deviceRevoked", "This phone is not enrolled at the station (any more). Enrol it again.", None);
    };
    let (Some(ch), Some(sig)) = (b64_field(app, "challenge"), b64_field(app, "signature")) else {
        return Response::error("400 Bad Request", "badRequest", "The sign-in needs a challenge and its signature.", None);
    };
    if !ctx.shared.enrol.take_nonce(&ch, Some((&device.id, level))) {
        return Response::error("401 Unauthorized", "badChallenge", "That challenge has expired or was already used: ask for a new one.", None);
    }
    // Control takes the main key; listening may also use the unlock-free listen key.
    let signed = attest::verify_signature(&key.public_key, &ch, &sig)
        || (level == "listen" && key.listen_public_key.as_deref().is_some_and(|k| attest::verify_signature(k, &ch, &sig)));
    if !signed {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let blocked = ctx.shared.guard.fail(ctx.client.ip, level);
        store.log(level, "loginFailed", &addr, &device.name, "bad app signature");
        if blocked {
            store.log(level, "blocked", &addr, &device.name, "5 wrong attempts in 15 minutes");
        }
        if store.device_failure(&device.id) >= 10 {
            store.set_suspended(&device.id, true);
            store.log(level, "deviceSuspended", &addr, &device.name, "10 wrong attempts in a row");
        }
        return Response::error("401 Unauthorized", "badCredentials", "The phone's signature did not verify.", None);
    }
    if level == "control" && cfg.app_unlock && !key.unlock {
        store.log(level, "refused", &addr, &device.name, "enrolled without unlock to control");
        return Response::error(
            "401 Unauthorized",
            "unlockRequired",
            "This phone was enrolled without unlock to control, which the station now requires: remove the station in the app and enrol again.",
            None,
        );
    }
    ctx.shared.guard.clear(ctx.client.ip, level);
    store.clear_failures(&device.id);
    store.touch_device(&device.id);
    let lifetime = if level == "control" { crate::control::MAX_LIFETIME_MS } else { auth::LISTEN_REMEMBER_MS };
    let token = store.create_session(level, Some(&device.id), lifetime);
    if level == "control" {
        if let Err(r) = auth::become_controller(ctx, &store, &token, Some(&device), None, None, now_ms() + lifetime) {
            store.delete_session(&token);
            return r;
        }
    }
    store.log(level, "login", &addr, &device.name, "app device");
    auth::success(ctx, level, &token, now_ms() + lifetime, Some(&device), None)
}
