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

//! End-to-end tests against a live server on 127.0.0.1: sign-in, the
//! WebSocket and HTTP-mode sessions, state and audio, TLS and certificate
//! swapping, proxies and devices.

use reddv_core::remote_store::RemoteStore;
use reddv_core::security;
use reddv_web::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Host;
impl RemoteHost for Host {
    fn search_calls(&self, query: &str) -> String {
        format!("[{{\"call\":\"N0TEST\",\"query\":\"{query}\"}}]")
    }
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("reddv-remote-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("settings.db")
}

fn cfg(name: &str, mode: AuthMode) -> RemoteConfig {
    RemoteConfig {
        port: 0,
        tls: None,
        access: Access::ThisPc,
        trusted_proxies: vec![],
        base_path: String::new(),
        listen: LevelAuth { mode, pin_hash: String::new(), password_hash: String::new(), totp_secret: String::new(), open_anywhere: false, idle_minutes: 30 },
        control: LevelAuth {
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
        settings: temp(name),
        buffer_ms: 150,
        station: "N0CALL".into(),
        version: "test".into(),
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}
impl Reply {
    fn header(&self, n: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str())
    }
    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }
}

fn parse_reply(all: &[u8]) -> Reply {
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").expect("head");
    let head = String::from_utf8_lossy(&all[..split]).to_string();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().into(), v.trim().into())).collect();
    Reply { status, headers, body: String::from_utf8_lossy(&all[split + 4..]).into() }
}

fn request(port: u16, method: &str, path: &str, headers: &str, body: &str) -> Reply {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len()).unwrap();
    let mut all = Vec::new();
    s.read_to_end(&mut all).unwrap();
    parse_reply(&all)
}

fn login(port: u16, body: &str) -> Reply {
    request(port, "POST", "/listen/api/login", "Content-Type: application/json\r\n", body)
}

fn cookie_of(r: &Reply) -> String {
    r.header("Set-Cookie").unwrap().split(';').next().unwrap().to_owned()
}

// ------------------------------------------------------------ WebSocket client

#[derive(Debug)]
struct Ws {
    s: TcpStream,
    buf: Vec<u8>,
}

fn ws_open(port: u16, cookie: &str) -> Result<Ws, String> {
    ws_open_at(port, "/listen/ws", cookie)
}

fn ws_open_at(port: u16, path: &str, cookie: &str) -> Result<Ws, String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nCookie: {cookie}\r\n\r\n").unwrap();
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).unwrap_or(0) == 0 {
            break;
        }
        head.push(b[0]);
    }
    let h = String::from_utf8_lossy(&head);
    if !h.starts_with("HTTP/1.1 101") {
        return Err(h.lines().next().unwrap_or("").to_owned());
    }
    Ok(Ws { s, buf: Vec::new() })
}

impl Ws {
    fn send(&mut self, text: &str) {
        self.send_op(0x81, text.as_bytes());
    }
    fn send_binary(&mut self, p: &[u8]) {
        self.send_op(0x82, p);
    }
    fn send_op(&mut self, first: u8, p: &[u8]) {
        let mask = [1u8, 2, 3, 4];
        let mut f = vec![first];
        if p.len() < 126 {
            f.push(0x80 | p.len() as u8);
        } else {
            f.push(0x80 | 126);
            f.extend_from_slice(&(p.len() as u16).to_be_bytes());
        }
        f.extend_from_slice(&mask);
        f.extend(p.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.s.write_all(&f).unwrap();
    }
    /// The next frame: (opcode, payload).
    fn next(&mut self) -> Option<(u8, Vec<u8>)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if self.buf.len() >= 2 {
                let op = self.buf[0] & 0x0f;
                let (len, at) = match self.buf[1] & 0x7f {
                    126 if self.buf.len() >= 4 => (u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize, 4),
                    126 => (usize::MAX, 0),
                    n => (n as usize, 2),
                };
                if len != usize::MAX && self.buf.len() >= at + len {
                    let p = self.buf[at..at + len].to_vec();
                    self.buf.drain(..at + len);
                    return Some((op, p));
                }
            }
            if Instant::now() > deadline {
                return None;
            }
            let mut b = [0u8; 4096];
            match self.s.read(&mut b) {
                Ok(0) => return None,
                Ok(n) => self.buf.extend_from_slice(&b[..n]),
                Err(_) => return None,
            }
        }
    }
    /// The next text message of a type.
    fn next_of(&mut self, ty: &str) -> serde_json::Value {
        loop {
            let (op, p) = self.next().unwrap_or_else(|| panic!("no {ty} message"));
            if op == 1 {
                let v: serde_json::Value = serde_json::from_slice(&p).unwrap();
                if v["type"] == ty {
                    return v;
                }
            }
        }
    }
}

const HELLO: &str = r#"{"type":"hello","api":1,"client":{"name":"test"},"codecs":["pcm"],"audio":true}"#;
const HELLO_OPUS: &str = r#"{"type":"hello","api":1,"client":{"name":"test"},"codecs":["opus","pcm"],"audio":true}"#;

#[test]
fn open_listen_websocket_state_patches_audio_and_search() {
    let s = RemoteServer::start(cfg("open", AuthMode::Open), Arc::new(Host)).unwrap();
    let port = s.port();
    let info = request(port, "GET", "/listen/api/info", "", "").json();
    assert_eq!((info["auth"].as_str(), info["privateClient"].as_bool(), info["tls"].as_str()), (Some("open"), Some(true), Some("none")));
    // The page and its assets; / redirects to /listen/.
    assert!(request(port, "GET", "/listen/", "", "").body.contains("console.js"));
    assert_eq!(request(port, "GET", "/", "", "").header("Location"), Some("/listen/"));
    assert_eq!(request(port, "GET", "/control/api/info", "", "").json()["enabled"], false);
    assert_eq!(request(port, "POST", "/control/api/login", "", r#"{"instanceId":"48213907"}"#).json()["error"], "notAllowed");
    // Not signed in: no WebSocket.
    assert!(ws_open(port, "").unwrap_err().contains("401"));
    let r = login(port, "{}");
    assert_eq!(r.status, 200, "{}", r.body);
    let cookie = cookie_of(&r);
    assert!(r.header("Set-Cookie").unwrap().contains("HttpOnly") && r.header("Set-Cookie").unwrap().contains("Path=/listen"));
    s.publish_state(r#"{"station":"N0CALL","status":{"text":"Listening"}}"#, None);
    let mut ws = ws_open(port, &cookie).unwrap();
    ws.send(HELLO);
    let w = ws.next_of("welcome");
    assert_eq!((w["codec"].as_str(), w["bufferMs"].as_u64(), w["session"]["idleTimeoutS"].as_u64()), (Some("pcm"), Some(150), Some(1800)));
    assert_eq!(ws.next_of("state")["state"]["station"], "N0CALL");
    let t = Instant::now();
    while s.listener_count() == 0 && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(s.listener_count(), 1);
    s.publish_state(r#"{"station":"N0CALL","status":{"text":"RX"}}"#, Some(r#"{"status":{"text":"RX"}}"#));
    assert_eq!(ws.next_of("patch")["patch"]["status"]["text"], "RX");
    // Audio: header (kind 1, PCM, sequence) then 320 bytes.
    s.broadcast_audio(&[7i16; 160]);
    let (op, frame) = loop {
        let f = ws.next().unwrap();
        if f.0 == 2 {
            break f;
        }
    };
    assert_eq!((op, frame.len(), frame[0], frame[1]), (2, 324, 1, 0));
    assert_eq!(i16::from_le_bytes([frame[4], frame[5]]), 7);
    // Frames sent one after another number on; after a pause the sequence skips ahead.
    let mut next_seq = || loop {
        let f = ws.next().unwrap();
        if f.0 == 2 {
            break u16::from_be_bytes([f.1[2], f.1[3]]);
        }
    };
    let first = u16::from_be_bytes([frame[2], frame[3]]);
    s.broadcast_audio(&[0; 160]);
    assert_eq!(next_seq(), first.wrapping_add(1), "no pause: the next number");
    std::thread::sleep(reddv_web::AUDIO_PAUSE + Duration::from_millis(30));
    s.broadcast_audio(&[0; 160]);
    assert_eq!(next_seq(), first.wrapping_add(2 + reddv_web::AUDIO_PAUSE_SKIP), "after a pause: skipped ahead");
    // The station's own transmission is kind 3 (the talking device does not play it).
    s.broadcast_own_tx(&[5; 160]);
    let own = loop {
        let f = ws.next().unwrap();
        if f.0 == 2 {
            break f.1;
        }
    };
    assert_eq!((own[0], own[1]), (reddv_web::KIND_OWN_TX, 0));
    ws.send(r#"{"type":"searchCalls","id":5,"query":"n0"}"#);
    let c = ws.next_of("calls");
    assert_eq!((c["id"].as_u64(), c["rows"][0]["query"].as_str()), (Some(5), Some("n0")));
    ws.send(r#"{"type":"ptt","id":6,"on":true}"#);
    assert_eq!(ws.next_of("result")["error"], "notController");
    ws.send(r#"{"type":"buffer","id":7,"ms":400}"#);
    assert_eq!(ws.next_of("result")["bufferMs"], 300, "raised, capped at 300");
    // Signing everyone out ends the session with 4003.
    s.sign_out("listen");
    assert_eq!(ws.next_of("ending")["reason"], "signedOut");
    assert!(ws_open(port, &cookie).unwrap_err().contains("401"), "remembered sign-in forgotten");
}

#[test]
fn pin_and_password_with_authenticator_and_guessing_protection() {
    let mut c = cfg("pin", AuthMode::Pin);
    c.listen.pin_hash = security::hash_secret("4321");
    let s = RemoteServer::start(c.clone(), Arc::new(Host)).unwrap();
    let port = s.port();
    let t = Instant::now();
    let r = login(port, r#"{"pin":"0000"}"#);
    assert_eq!((r.status, r.json()["error"].as_str()), (401, Some("badCredentials")));
    assert!(t.elapsed() >= Duration::from_millis(900), "a wrong PIN is answered after 1 s");
    assert_eq!(login(port, r#"{"pin":"4321"}"#).status, 200);
    // Password plus authenticator code.
    let secret = security::totp_secret();
    c.listen = LevelAuth { mode: AuthMode::Password, password_hash: security::hash_secret("Correct Horse 9!"), totp_secret: secret.clone(), ..c.listen };
    s.update(c);
    assert_eq!(request(port, "GET", "/listen/api/info", "", "").json()["auth"], "password+totp");
    let r = login(port, r#"{"password":"Correct Horse 9!"}"#);
    assert_eq!(r.json()["error"], "totpRequired");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let code = security::totp_code(&secret, security::totp_step(now)).unwrap();
    let r = login(port, &format!(r#"{{"password":"Correct Horse 9!","totp":"{code}"}}"#));
    assert_eq!(r.status, 200, "{}", r.body);
    let r = login(port, &format!(r#"{{"password":"Correct Horse 9!","totp":"{code}"}}"#));
    assert_eq!(r.json()["error"], "badTotp", "each code works once");
    // This PC is never blocked, however many wrong attempts.
    for _ in 0..6 {
        login(port, r#"{"password":"wrong"}"#);
    }
    assert_ne!(login(port, r#"{"password":"wrong"}"#).status, 423);
    let log = RemoteStore::open(&s.config().settings).unwrap().log_entries(50);
    assert!(log.iter().any(|e| e.event == "loginFailed") && log.iter().any(|e| e.event == "login"));
}

#[test]
fn http_mode_events_send_and_audio_stream() {
    let s = RemoteServer::start(cfg("http", AuthMode::Open), Arc::new(Host)).unwrap();
    let port = s.port();
    let cookie = cookie_of(&login(port, "{}"));
    // Before the event stream: /send answers 409 (signed in, no session); without a cookie 401.
    assert_eq!(request(port, "POST", "/listen/send", "", r#"{"type":"ping"}"#).status, 401);
    assert_eq!(request(port, "POST", "/listen/send", &format!("Cookie: {cookie}\r\n"), r#"{"type":"ping"}"#).status, 409);
    s.publish_state(r#"{"station":"N0CALL"}"#, None);
    let mut ev = TcpStream::connect(("127.0.0.1", port)).unwrap();
    ev.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(ev, "GET /listen/events?api=1&codecs=pcm&audio=1 HTTP/1.1\r\nHost: x\r\nCookie: {cookie}\r\n\r\n").unwrap();
    let mut got = String::new();
    let mut b = [0u8; 4096];
    while !got.contains("\"type\":\"state\"") {
        let n = ev.read(&mut b).unwrap();
        got.push_str(&String::from_utf8_lossy(&b[..n]));
    }
    assert!(got.starts_with("HTTP/1.1 200") && got.contains("text/event-stream") && got.contains("\"type\":\"welcome\""));
    assert_eq!(request(port, "POST", "/listen/send", &format!("Cookie: {cookie}\r\n"), r#"{"type":"searchCalls","id":3,"query":"x"}"#).status, 204);
    while !got.contains("\"type\":\"calls\"") {
        let n = ev.read(&mut b).unwrap();
        got.push_str(&String::from_utf8_lossy(&b[..n]));
    }
    // The audio stream: length-prefixed frames.
    let mut au = TcpStream::connect(("127.0.0.1", port)).unwrap();
    au.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(au, "GET /listen/audio HTTP/1.1\r\nHost: x\r\nCookie: {cookie}\r\n\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    s.broadcast_audio(&[3i16; 160]);
    let mut all = Vec::new();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) {
        let n = au.read(&mut b).unwrap_or(0);
        all.extend_from_slice(&b[..n]);
        if let Some(p) = all.windows(4).position(|w| w == b"\r\n\r\n") {
            let body = &all[p + 4..];
            if body.len() >= 2 + 324 {
                assert_eq!(u16::from_be_bytes([body[0], body[1]]), 324);
                assert_eq!(&body[2..4], &[1, 0]);
                return;
            }
        }
    }
    panic!("no audio frame: {:?}", String::from_utf8_lossy(&all));
}

#[test]
fn devices_invites_approval_and_revoke() {
    let c = cfg("devices", AuthMode::Devices);
    let s = RemoteServer::start(c.clone(), Arc::new(Host)).unwrap();
    let port = s.port();
    assert_eq!(login(port, "{}").json()["error"], "deviceRequired");
    let store = RemoteStore::open(&c.settings).unwrap();
    let (d, key) = store.create_device("Kitchen PC", "listen", "invite", "", Some(0)).unwrap();
    let key = key.unwrap();
    let r = login(port, &format!(r#"{{"deviceKey":"{key}"}}"#));
    assert_eq!((r.status, r.json()["deviceName"].as_str()), (200, Some("Kitchen PC")));
    let cookie = cookie_of(&r);
    let mut ws = ws_open(port, &cookie).unwrap();
    ws.send(HELLO);
    assert_eq!(ws.next_of("welcome")["session"]["idleTimeoutS"], 0, "the device's own timeout: off");
    // Approval at the station.
    let id = request(port, "POST", "/listen/api/device/request", "", r#"{"name":"Laptop"}"#).json()["id"].as_str().unwrap().to_owned();
    assert_eq!(request(port, "GET", &format!("/listen/api/device/request/{id}"), "", "").json()["state"], "pending");
    assert_eq!(s.requests().len(), 1);
    s.answer_request(&id, true, "Work laptop", Some(480)).unwrap();
    let p = request(port, "GET", &format!("/listen/api/device/request/{id}"), "", "").json();
    assert_eq!(p["state"], "approved");
    assert_eq!(login(port, &format!(r#"{{"deviceKey":"{}"}}"#, p["deviceKey"].as_str().unwrap())).json()["deviceName"], "Work laptop");
    // Revoke: the key stops working and the live session ends.
    store.delete_device(&d.id);
    s.end_device(&d.id);
    assert_eq!(ws.next_of("ending")["reason"], "deviceRevoked");
    let stale = format!(r#"{{"deviceKey":"{key}","pin":"4321"}}"#);
    assert_eq!(login(port, &stale).json()["error"], "deviceRevoked", "registered devices only: the revoked key is refused");
    // A sign-in that needs no device ignores the revoked key (the browser
    // still holds it) and tells the browser to forget it.
    let mut pin = c.clone();
    pin.listen.mode = AuthMode::Pin;
    pin.listen.pin_hash = security::hash_secret("4321");
    s.update(pin);
    let r = login(port, &stale);
    assert_eq!((r.status, r.json()["forgetDeviceKey"].as_bool()), (200, Some(true)));
    assert_eq!(login(port, r#"{"pin":"4321"}"#).json().get("forgetDeviceKey"), None);
}

#[test]
fn forwarded_headers_only_from_trusted_proxies() {
    let s = RemoteServer::start(cfg("proxy", AuthMode::Open), Arc::new(Host)).unwrap();
    let port = s.port();
    // An untrusted proxy: not private, so open listening is refused, and noticed.
    let r = request(port, "POST", "/listen/api/login", "X-Forwarded-For: 192.168.1.50\r\n", "{}");
    assert_eq!(r.json()["error"], "notAllowed");
    assert_eq!(s.untrusted_proxy().map(|ip| ip.to_string()).as_deref(), Some("127.0.0.1"));
    let mut c = s.config();
    c.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
    // A trusted proxy forwarding a private client: allowed.
    c.access = Access::Anywhere;
    s.update(c.clone());
    assert_eq!(request(port, "POST", "/listen/api/login", "X-Forwarded-For: 192.168.1.50\r\n", "{}").status, 200);
    // ...and an internet client behind it: refused (open is private-only).
    assert_eq!(request(port, "POST", "/listen/api/login", "X-Forwarded-For: 8.8.8.8\r\n", "{}").json()["error"], "notAllowed");
    // A base path behind the proxy works, and so does direct access.
    c.base_path = "/reddv".into();
    s.update(c);
    assert_eq!(request(port, "GET", "/reddv/", "", "").header("Location"), Some("/reddv/listen/"));
    assert!(request(port, "GET", "/reddv/listen/", "", "").body.contains("console.js"));
    assert_eq!(request(port, "GET", "/listen/api/info", "", "").status, 200);
}

#[test]
fn refused_connections_are_logged_once_per_address() {
    let mut c = cfg("denied", AuthMode::Open);
    c.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
    let s = RemoteServer::start(c, Arc::new(Host)).unwrap();
    let port = s.port();
    // This PC only: an internet client behind the trusted proxy is refused.
    for _ in 0..3 {
        assert_eq!(request(port, "GET", "/listen/", "X-Forwarded-For: 203.0.113.9\r\n", "").status, 403);
    }
    assert_eq!(request(port, "GET", "/listen/", "X-Forwarded-For: 198.51.100.4\r\n", "").status, 403);
    let log = RemoteStore::open(&s.config().settings).unwrap().log_entries(50);
    let denied: Vec<&str> = log.iter().filter(|e| e.event == "denied").map(|e| e.address.as_str()).collect();
    assert_eq!(denied, ["198.51.100.4", "203.0.113.9"], "one row per address, newest first");
    assert!(log[0].detail.contains("Who can connect"), "{}", log[0].detail);
}

// ------------------------------------------------------------------ TLS

fn self_signed() -> TlsMaterial {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    TlsMaterial { cert_pem: c.cert.pem(), key_pem: c.signing_key.serialize_pem() }
}

fn tls_get(port: u16, cert_pem: &str, path: &str) -> (Reply, String) {
    use rustls::pki_types::{pem::PemObject, CertificateDer, ServerName};
    let mut roots = rustls::RootCertStore::empty();
    for c in CertificateDer::pem_slice_iter(cert_pem.as_bytes()) {
        roots.add(c.unwrap()).unwrap();
    }
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let conn = rustls::ClientConnection::new(Arc::new(cfg), ServerName::try_from("localhost").unwrap()).unwrap();
    let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    write!(tls, "GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut all = Vec::new();
    let _ = tls.read_to_end(&mut all);
    let fp = tls.conn.peer_certificates().map(|c| security::sha256_hex(c[0].as_ref())).unwrap_or_default();
    (parse_reply(&all), fp)
}

#[test]
fn tls_serves_and_swaps_certificates_live() {
    let first = self_signed();
    let mut c = cfg("tls", AuthMode::Open);
    c.tls = Some(first.clone());
    let s = RemoteServer::start(c, Arc::new(Host)).unwrap();
    let (r, fp) = tls_get(s.port(), &first.cert_pem, "/listen/api/info");
    assert_eq!((r.status, r.json()["tls"].as_str()), (200, Some("on")));
    assert_eq!(Some(fp), fingerprint(&first.cert_pem));
    // A mismatched pair is refused and the old certificate kept.
    let second = self_signed();
    let bad = TlsMaterial { cert_pem: second.cert_pem.clone(), key_pem: first.key_pem.clone() };
    assert!(s.set_tls(&bad).unwrap_err().contains("does not belong"));
    assert_eq!(tls_get(s.port(), &first.cert_pem, "/listen/api/info").1, fingerprint(&first.cert_pem).unwrap());
    // A good one: new connections get it.
    s.set_tls(&second).unwrap();
    assert_eq!(tls_get(s.port(), &second.cert_pem, "/listen/api/info").1, fingerprint(&second.cert_pem).unwrap());
    // Login over TLS sets a Secure cookie.
    let (r, _) = tls_get(s.port(), &second.cert_pem, "/listen/");
    assert_eq!(r.status, 200);
}

// ------------------------------------------------------------------ control

#[derive(Default)]
struct Station {
    msgs: std::sync::Mutex<Vec<ControlMsg>>,
    mic_frames: std::sync::atomic::AtomicUsize,
}
impl RemoteHost for Station {
    fn search_calls(&self, _: &str) -> String {
        "[]".into()
    }
    fn control(&self, msg: ControlMsg) -> Result<(), ControlError> {
        let refuse = matches!(&msg, ControlMsg::Command(c) if c["type"] == "setDial" && c["text"] == "0");
        self.msgs.lock().unwrap().push(msg);
        if refuse {
            return Err(ControlError::new("badCommand", "No such talkgroup."));
        }
        Ok(())
    }
    fn mic(&self, samples: &[i16], _buffer_ms: u32) {
        assert_eq!(samples.len(), 320);
        self.mic_frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
impl Station {
    fn last(&self) -> Option<ControlMsg> {
        self.msgs.lock().unwrap().last().cloned()
    }
    fn wait_for(&self, want: ControlMsg, within: Duration) -> bool {
        let t = Instant::now();
        while t.elapsed() < within {
            if self.msgs.lock().unwrap().contains(&want) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
    fn clear(&self) {
        self.msgs.lock().unwrap().clear();
    }
}

/// A station whose talkgroup requests take a while, as BrandMeister's and
/// TGIF's APIs can.
struct SlowTg;
impl RemoteHost for SlowTg {
    fn search_calls(&self, _: &str) -> String {
        "[]".into()
    }
    fn talkgroups(&self, cmd: &serde_json::Value) -> Result<serde_json::Value, ControlError> {
        std::thread::sleep(Duration::from_millis(400));
        if cmd["type"] == "tgLink" && cmd["talkgroup"] == 0 {
            return Err(ControlError::new("unavailable", "Enter a talkgroup number."));
        }
        Ok(serde_json::json!({ "panel": { "network": "TGIF", "source": "api", "slots": [2],
            "rows": [{ "talkgroup": 505, "slot": 2, "kind": "static", "name": "" }], "asked": cmd["type"] }, "message": "" }))
    }
}

#[test]
fn talkgroup_requests_answer_later_without_blocking_the_session() {
    let mut c = cfg("tg", AuthMode::Open);
    c.control_enabled = true;
    c.control.mode = AuthMode::Pin;
    c.control.pin_hash = security::hash_secret("246810");
    let s = RemoteServer::start(c, Arc::new(SlowTg)).unwrap();
    let port = s.port();
    // Listening sees the panel but cannot change it.
    let mut lw = ws_open(port, &cookie_of(&login(port, "{}"))).unwrap();
    lw.send(HELLO);
    lw.next_of("welcome");
    lw.send(r#"{"type":"command","id":1,"command":{"type":"tgRefresh"}}"#);
    let r = lw.next_of("result");
    assert_eq!((r["ok"].as_bool(), r["talkgroups"]["panel"]["asked"].as_str()), (Some(true), Some("tgRefresh")));
    lw.send(r#"{"type":"command","id":2,"command":{"type":"tgLink","talkgroup":505,"slot":2}}"#);
    assert_eq!(lw.next_of("result")["error"], "notController");

    let r = control_login(port, r#"{"instanceId":"48213907","pin":"246810"}"#, "");
    let mut ws = ws_open_at(port, "/control/ws", &cookie_of(&r)).unwrap();
    ws.send(HELLO);
    ws.next_of("welcome");
    ws.send(r#"{"type":"command","id":1,"command":{"type":"tgLink","talkgroup":505,"slot":2}}"#);
    // While the network is asked: a second request is refused, pings are answered at once.
    ws.send(r#"{"type":"command","id":2,"command":{"type":"tgRefresh"}}"#);
    ws.send(r#"{"type":"ping","id":3}"#);
    let r2 = ws.next_of("result");
    assert_eq!((r2["id"].as_u64(), r2["error"].as_str()), (Some(2), Some("unavailable")));
    assert_eq!(ws.next_of("result")["id"], 3, "the ping is not held up");
    let r1 = ws.next_of("result");
    assert_eq!((r1["id"].as_u64(), r1["ok"].as_bool()), (Some(1), Some(true)));
    assert_eq!(r1["talkgroups"]["panel"]["asked"], "tgLink");
    assert_eq!(r1["talkgroups"]["panel"]["rows"][0]["talkgroup"], 505);
    // Free again; errors come back as a result.
    ws.send(r#"{"type":"command","id":4,"command":{"type":"tgLink","talkgroup":0,"slot":2}}"#);
    let r4 = ws.next_of("result");
    assert_eq!((r4["id"].as_u64(), r4["error"].as_str()), (Some(4), Some("unavailable")));
}

fn control_login(port: u16, body: &str, cookie: &str) -> Reply {
    let extra = if cookie.is_empty() { String::new() } else { format!("Cookie: {cookie}\r\n") };
    request(port, "POST", "/control/api/login", &format!("Content-Type: application/json\r\n{extra}"), body)
}

fn cookies_of(r: &Reply) -> Vec<String> {
    r.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("Set-Cookie")).map(|(_, v)| v.split(';').next().unwrap().to_owned()).collect()
}

#[test]
fn control_one_controller_heartbeat_grace_take_back_and_remember() {
    let mut c = cfg("control", AuthMode::Open);
    c.control_enabled = true;
    c.control.mode = AuthMode::Pin;
    c.control.pin_hash = security::hash_secret("246810");
    let station = Arc::new(Station::default());
    let s = RemoteServer::start(c, station.clone()).unwrap();
    let port = s.port();
    // This PC is private: the Instance ID is filled in for it.
    let info = request(port, "GET", "/control/api/info", "", "").json();
    assert_eq!((info["auth"].as_str(), info["instanceId"].as_str(), info["enabled"].as_bool()), (Some("pin"), Some("48213907"), Some(true)));
    assert!(request(port, "GET", "/control/", "", "").body.contains("console.js"), "the console page");
    // Wrong Instance ID or PIN: refused.
    assert_eq!(control_login(port, r#"{"instanceId":"11111111","pin":"246810"}"#, "").json()["error"], "badCredentials");
    assert_eq!(control_login(port, r#"{"instanceId":"48213907","pin":"000000"}"#, "").json()["error"], "badCredentials");
    // Right, remembered.
    let r = control_login(port, r#"{"instanceId":"48213907","pin":"246810","remember":true,"clientName":"Laptop"}"#, "");
    assert_eq!(r.status, 200, "{}", r.body);
    let cookies = cookies_of(&r);
    let session = cookies.iter().find(|c| c.starts_with("reddv_control=")).unwrap().clone();
    let remember = cookies.iter().find(|c| c.starts_with("reddv_control_remember=")).unwrap().clone();
    assert_eq!(s.controller().unwrap().device, "Laptop");
    // One controller at a time.
    let busy = control_login(port, r#"{"instanceId":"48213907","pin":"246810","clientName":"Phone"}"#, "");
    assert_eq!((busy.status, busy.json()["error"].as_str()), (409, Some("controlBusy")));
    assert_eq!(busy.json()["message"], "Another device is controlling the station: Laptop (127.0.0.1).");
    // A listen session cannot use the control socket.
    let listen = cookie_of(&login(port, "{}"));
    assert!(ws_open_at(port, "/control/ws", &listen).unwrap_err().contains("401"));

    let mut ws = ws_open_at(port, "/control/ws", &session).unwrap();
    ws.send(HELLO);
    let w = ws.next_of("welcome");
    assert_eq!((w["level"].as_str(), w["instanceId"].as_str(), w["pttLimitS"].as_u64()), (Some("control"), Some("48213907"), Some(180)));
    assert!(w["session"]["endsAt"].as_i64().unwrap() > 0);
    assert!(s.controller().unwrap().connected);
    // Commands: the allowed ones reach the station, others are refused.
    ws.send(r#"{"type":"command","id":1,"command":{"type":"selectMode","mode":"DMR"}}"#);
    assert_eq!(ws.next_of("result")["ok"], true);
    assert_eq!(station.last(), Some(ControlMsg::Command(serde_json::json!({"type":"selectMode","mode":"DMR"}))));
    ws.send(r#"{"type":"command","id":2,"command":{"type":"simulate","event":"dmrCall"}}"#);
    assert_eq!(ws.next_of("result")["error"], "notRemote");
    ws.send(r#"{"type":"command","id":3,"command":{"type":"setDial","text":"0"}}"#);
    let r3 = ws.next_of("result");
    assert_eq!((r3["error"].as_str(), r3["message"].as_str()), (Some("badCommand"), Some("No such talkgroup.")));

    // Microphone frames count only while PTT is on.
    let mut frame = vec![2u8, 0, 0, 1];
    frame.extend(std::iter::repeat_n(0u8, 640));
    ws.send_binary(&frame);
    ws.send(r#"{"type":"ping","id":4}"#);
    ws.next_of("result");
    assert_eq!(station.mic_frames.load(std::sync::atomic::Ordering::Relaxed), 0);
    station.clear();
    ws.send(r#"{"type":"ptt","id":5,"on":true}"#);
    assert_eq!(ws.next_of("result")["ok"], true);
    assert_eq!(station.last(), Some(ControlMsg::Ptt(true)));
    ws.send_binary(&frame);
    ws.send(r#"{"type":"ping","id":6}"#);
    ws.next_of("result");
    assert_eq!(station.mic_frames.load(std::sync::atomic::Ordering::Relaxed), 1);
    // Heartbeats keep it keyed; when they stop, PTT is released within about a second.
    for _ in 0..6 {
        ws.send(r#"{"type":"heartbeat"}"#);
        std::thread::sleep(Duration::from_millis(250));
    }
    assert_eq!(station.last(), Some(ControlMsg::Ptt(true)), "heartbeats keep PTT on");
    assert!(station.wait_for(ControlMsg::Ptt(false), Duration::from_millis(1600)), "released without heartbeats");

    // A dropped connection releases PTT and keeps the session for the grace period.
    station.clear();
    ws.send(r#"{"type":"ptt","id":7,"on":true}"#);
    assert_eq!(ws.next_of("result")["ok"], true);
    drop(ws);
    assert!(station.wait_for(ControlMsg::Ptt(false), Duration::from_millis(500)), "released on disconnect");
    let t = Instant::now();
    while s.controller().unwrap().connected && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let ctl = s.controller().unwrap();
    assert!(!ctl.connected && ctl.grace_s > 50, "{ctl:?}");
    // Back within the grace period: the same session, no sign-in.
    let mut ws = ws_open_at(port, "/control/ws", &session).unwrap();
    ws.send(HELLO);
    ws.next_of("welcome");
    // Reply keys the transmitter too: the same heartbeat watchdog.
    station.clear();
    ws.send(r#"{"type":"reply","id":8,"on":true}"#);
    assert_eq!(ws.next_of("result")["ok"], true);
    assert_eq!(station.last(), Some(ControlMsg::Reply(true)));
    assert!(station.wait_for(ControlMsg::Ptt(false), Duration::from_millis(1600)), "a reply without heartbeats is released");
    // `resume` with the token works too (apps).
    let token = session.split_once('=').unwrap().1;
    assert_eq!(control_login(port, &format!(r#"{{"resume":"{token}"}}"#), "").status, 200);

    // Take back control: ended at the station, kicked stays kicked, blocked for a while.
    s.take_back(10);
    let e = ws.next_of("ending");
    assert_eq!(e["reason"], "endedAtStation");
    assert_eq!(e["retryAfterS"], 600, "the device is told how long the block lasts");
    assert!(s.controller().is_none());
    assert!(ws_open_at(port, "/control/ws", &session).unwrap_err().contains("401"), "the session is gone");
    let blocked = control_login(port, r#"{"instanceId":"48213907","pin":"246810"}"#, "");
    assert_eq!((blocked.status, blocked.json()["error"].as_str()), (423, Some("remoteBlocked")));
    assert!(blocked.json()["retryAfterS"].as_u64().is_some_and(|t| t > 590));
    assert!(s.control_blocked_for().unwrap() > 590);
    s.unblock_control();
    // The remembered sign-in survives Take back control: Reconnect needs no typing.
    let again = control_login(port, "{}", &remember);
    assert_eq!(again.status, 200, "{}", again.body);
    assert!(s.controller().is_some());
    // Listen only gives control back at once (no grace hold); the remembered
    // sign-in stays, so Control takes it again without the PIN.
    let held = cookies_of(&again).into_iter().find(|c| c.starts_with("reddv_control=")).unwrap();
    let mut ws = ws_open_at(port, "/control/ws", &held).unwrap();
    ws.send(HELLO);
    ws.next_of("welcome");
    let r = request(port, "POST", "/control/api/release", &format!("Cookie: {held}\r\n"), "");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(ws.next_of("ending")["reason"], "released");
    assert!(s.controller().is_none(), "released, not held for the grace period");
    assert!(ws_open_at(port, "/control/ws", &held).unwrap_err().contains("401"), "the session is gone");
    assert_eq!(control_login(port, "{}", &remember).status, 200);
    assert!(s.controller().is_some());
    // Signing control out (PIN changed) forgets remembered sign-ins.
    s.sign_out("control");
    assert!(s.controller().is_none());
    assert_eq!(control_login(port, "{}", &remember).json()["error"], "rememberExpired");
    let log: Vec<String> = RemoteStore::open(&s.config().settings).unwrap().log_entries(100).into_iter().map(|e| e.event).collect();
    assert!(log.contains(&"endedAtStation".to_string()) && log.contains(&"pttReleased".to_string()), "{log:?}");
}

#[test]
fn control_devices_private_limits_and_plain_http() {
    let mut c = cfg("control-dev", AuthMode::Open);
    c.control_enabled = true;
    c.control.pin_hash = security::hash_secret("246810");
    c.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
    c.access = Access::Anywhere;
    let station = Arc::new(Station::default());
    let s = RemoteServer::start(c.clone(), station).unwrap();
    let port = s.port();
    let store = RemoteStore::open(&c.settings).unwrap();
    // Device + PIN (the default): a PIN alone is not enough.
    let r = control_login(port, r#"{"instanceId":"48213907","pin":"246810"}"#, "");
    assert_eq!(r.json()["error"], "deviceRequired");
    let (_, listen_key) = store.create_device("Kitchen", "listen", "invite", "", None).unwrap();
    let r = control_login(port, &format!(r#"{{"instanceId":"48213907","pin":"246810","deviceKey":"{}"}}"#, listen_key.unwrap()), "");
    assert_eq!(r.json()["error"], "deviceRequired", "a listen device cannot control");
    let (dev, key) = store.create_device("Laptop", "control", "invite", "", Some(5)).unwrap();
    let key = key.unwrap();
    let r = control_login(port, &format!(r#"{{"instanceId":"48213907","pin":"246810","deviceKey":"{key}"}}"#), "");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(s.controller().unwrap().device, "Laptop");
    // The same device signing in again replaces its own session.
    let r2 = control_login(port, &format!(r#"{{"instanceId":"48213907","pin":"246810","deviceKey":"{key}"}}"#), "");
    assert_eq!(r2.status, 200);
    let mut ws = ws_open_at(port, "/control/ws", &cookie_of(&r2)).unwrap();
    ws.send(HELLO);
    assert_eq!(ws.next_of("welcome")["session"]["idleTimeoutS"], 300, "the device's own idle timeout");
    // Revoking the device ends its control at once.
    s.end_device(&dev.id);
    assert_eq!(ws.next_of("ending")["reason"], "deviceRevoked");
    assert!(s.controller().is_none());

    // PIN-only control from a public address (through the trusted proxy): refused.
    let mut c2 = c.clone();
    c2.control.mode = AuthMode::Pin;
    s.update(c2);
    let fwd = "Content-Type: application/json\r\nX-Forwarded-For: 8.8.8.8\r\n";
    let r = request(port, "POST", "/control/api/login", fwd, r#"{"instanceId":"48213907","pin":"246810"}"#);
    assert_eq!((r.status, r.json()["error"].as_str()), (403, Some("notAllowed")));
    let info = request(port, "GET", "/control/api/info", "X-Forwarded-For: 8.8.8.8\r\n", "").json();
    assert!(info.get("instanceId").is_none() && info["pinHere"] == false, "{info}");
    // From a private address through the proxy, plain HTTP is fine (the proxy has TLS).
    let r = request(port, "POST", "/control/api/login", "Content-Type: application/json\r\nX-Forwarded-For: 192.168.1.9\r\n", r#"{"instanceId":"48213907","pin":"246810"}"#);
    assert_eq!(r.status, 200, "{}", r.body);
}

#[test]
fn opus_both_ways_alongside_pcm() {
    let mut c = cfg("opus", AuthMode::Open);
    c.control_enabled = true;
    c.control.mode = AuthMode::Pin;
    c.control.pin_hash = security::hash_secret("246810");
    let station = Arc::new(Station::default());
    let s = RemoteServer::start(c, station.clone()).unwrap();
    let port = s.port();
    // A listener on PCM and the controller on Opus.
    let mut pcm = ws_open(port, &cookie_of(&login(port, "{}"))).unwrap();
    pcm.send(HELLO);
    assert_eq!(pcm.next_of("welcome")["codec"], "pcm");
    let r = control_login(port, r#"{"instanceId":"48213907","pin":"246810"}"#, "");
    let mut ws = ws_open_at(port, "/control/ws", &cookie_of(&r)).unwrap();
    ws.send(HELLO_OPUS);
    assert_eq!(ws.next_of("welcome")["codec"], "opus");
    ws.send(r#"{"type":"ping","id":1}"#);
    ws.next_of("result");
    pcm.send(r#"{"type":"ping","id":1}"#);
    pcm.next_of("result");
    // A 400 Hz tone, 20 ms at 8 kHz.
    let tone: [i16; 160] = std::array::from_fn(|i| ((i as f32 * 2.0 * std::f32::consts::PI * 400.0 / 8000.0).sin() * 8000.0) as i16);
    let mut dec = opus::Decoder::new(8_000, opus::Channels::Mono).unwrap();
    let mut peak = 0i16;
    for _ in 0..5 {
        s.broadcast_audio(&tone);
        let f = loop {
            let f = ws.next().unwrap();
            if f.0 == 2 {
                break f.1;
            }
        };
        assert_eq!((f[0], f[1]), (1, 1), "received audio, Opus");
        assert!(f.len() < 4 + 100, "much smaller than PCM: {}", f.len());
        let mut out = [0i16; 160];
        assert_eq!(dec.decode(&f[4..], &mut out, false).unwrap(), 160);
        peak = peak.max(out.iter().map(|x| x.abs()).max().unwrap());
        let p = loop {
            let f = pcm.next().unwrap();
            if f.0 == 2 {
                break f.1;
            }
        };
        assert_eq!((p[1], p.len()), (0, 324), "the PCM listener still gets PCM");
    }
    assert!(peak > 3000, "the tone survives Opus: peak {peak}");
    // Opus microphone at 16 kHz while PTT is on; two lost frames are concealed.
    ws.send(r#"{"type":"ptt","id":2,"on":true}"#);
    assert_eq!(ws.next_of("result")["ok"], true);
    let mut enc = opus::Encoder::new(16_000, opus::Channels::Mono, opus::Application::Voip).unwrap();
    let mic = [1000i16; 320];
    let mut send = |seq: u16, ws: &mut Ws| {
        let mut pkt = vec![2u8, 1, (seq >> 8) as u8, seq as u8];
        let mut buf = [0u8; 400];
        let n = enc.encode(&mic, &mut buf).unwrap();
        pkt.extend_from_slice(&buf[..n]);
        ws.send_binary(&pkt);
    };
    send(10, &mut ws);
    send(11, &mut ws);
    send(14, &mut ws); // 12 and 13 lost
    send(13, &mut ws); // late: dropped
    ws.send(r#"{"type":"ping","id":3}"#);
    ws.next_of("result");
    assert_eq!(station.mic_frames.load(std::sync::atomic::Ordering::Relaxed), 5, "10, 11, two concealed, 14");
    ws.send(r#"{"type":"ptt","id":4,"on":false}"#);
    ws.next_of("result");
}

// ------------------------------------------------------------ app devices
// A simulated phone: a P-256 key as the Android keystore makes, and an
// attestation chain from a test root (trusted through `extra_attestation_roots`).

mod phone {
    use ring::rand::SystemRandom;
    use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

    pub fn der(tag: &[u8], content: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        let n = content.len();
        if n < 128 {
            out.push(n as u8);
        } else {
            out.extend([0x81, n as u8]);
        }
        out.extend_from_slice(content);
        out
    }

    /// Android's KeyDescription with a hardware-enforced list.
    pub fn key_description(security: u8, challenge: &[u8], unlock: bool) -> Vec<u8> {
        let mut hw = der(&[0xa2], &der(&[0x02], &[3])); // [2] algorithm EC
        if unlock {
            hw.extend(der(&[0xbf, 0x83, 0x78], &der(&[0x02], &[2]))); // [504] userAuthType: fingerprint
        } else {
            hw.extend(der(&[0xbf, 0x83, 0x77], &[0x05, 0x00])); // [503] noAuthRequired
        }
        let mut seq = der(&[0x02], &[1, 44]); // attestationVersion 300
        seq.extend(der(&[0x0a], &[security]));
        seq.extend(der(&[0x02], &[1, 44]));
        seq.extend(der(&[0x0a], &[security]));
        seq.extend(der(&[0x04], challenge));
        seq.extend(der(&[0x04], &[]));
        seq.extend(der(&[0x30], &[]));
        seq.extend(der(&[0x30], &hw));
        der(&[0x30], &seq)
    }

    pub struct Phone {
        pkcs8: Vec<u8>,
        pub spki: Vec<u8>,
    }

    impl Phone {
        pub fn new() -> Phone {
            let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new()).unwrap().as_ref().to_vec();
            let kp = rcgen::KeyPair::try_from(pkcs8.as_slice()).unwrap();
            let spki = rcgen::PublicKeyData::subject_public_key_info(&kp);
            Phone { pkcs8, spki }
        }
        pub fn sign(&self, msg: &[u8]) -> Vec<u8> {
            let k = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &self.pkcs8, &SystemRandom::new()).unwrap();
            k.sign(&SystemRandom::new(), msg).unwrap().as_ref().to_vec()
        }
        /// An attestation chain [leaf, root] signed by `root`.
        pub fn attest(&self, root: &Root, security: u8, challenge: &[u8], unlock: bool) -> Vec<Vec<u8>> {
            let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
            p.custom_extensions.push(rcgen::CustomExtension::from_oid_content(&[1, 3, 6, 1, 4, 1, 11129, 2, 1, 17], key_description(security, challenge, unlock)));
            let kp = rcgen::KeyPair::try_from(self.pkcs8.as_slice()).unwrap();
            let issuer = rcgen::Issuer::from_params(&root.params, &root.key);
            let leaf = p.signed_by(&kp, &issuer).unwrap();
            vec![leaf.der().to_vec(), root.cert.der().to_vec()]
        }
    }

    pub struct Root {
        params: rcgen::CertificateParams,
        key: rcgen::KeyPair,
        cert: rcgen::Certificate,
        pub spki: Vec<u8>,
    }

    impl Root {
        pub fn new() -> Root {
            let key = rcgen::KeyPair::generate().unwrap();
            let mut params = rcgen::CertificateParams::new(vec![]).unwrap();
            params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            let cert = params.self_signed(&key).unwrap();
            let spki = rcgen::PublicKeyData::subject_public_key_info(&key);
            Root { params, key, cert, spki }
        }
    }
}

fn b64(d: &[u8]) -> String {
    security::b64(d)
}

fn post_json(port: u16, path: &str, body: &serde_json::Value) -> Reply {
    request(port, "POST", path, "Content-Type: application/json\r\n", &body.to_string())
}

/// Sign in as an app device at `level`.
fn app_login(port: u16, level: &str, id: &str, phone: &phone::Phone) -> Reply {
    let ch = post_json(port, &format!("/{level}/api/challenge"), &serde_json::json!({ "deviceId": id })).json();
    let challenge = security::b64_decode(ch["challenge"].as_str().unwrap()).unwrap();
    post_json(port, &format!("/{level}/api/login"), &serde_json::json!({ "appDevice": { "deviceId": id, "challenge": b64(&challenge), "signature": b64(&phone.sign(&challenge)) } }))
}

#[test]
fn app_devices_enrol_by_qr_code_and_sign_in_with_their_key() {
    let root = phone::Root::new();
    let mut c = cfg("app", AuthMode::Open);
    c.control_enabled = true;
    c.control.mode = AuthMode::DevicePin;
    c.control.pin_hash = security::hash_secret("246810");
    c.extra_attestation_roots = vec![root.spki.clone()];
    let station = Arc::new(Station::default());
    let s = RemoteServer::start(c.clone(), station).unwrap();
    let port = s.port();
    let p = phone::Phone::new();
    let (code, expires) = s.new_enrol_code();
    assert!(expires - reddv_core::remote_store::now_ms() > 590_000, "10 minutes");
    let enrol = |code: &str, phone: &phone::Phone, chain: &[Vec<u8>]| {
        post_json(port, "/control/api/enrol", &serde_json::json!({ "code": code, "name": "Pixel 8", "publicKey": b64(&phone.spki), "attestation": chain.iter().map(|c| b64(c)).collect::<Vec<_>>() }))
    };
    let r = enrol(&code, &p, &p.attest(&root, 1, code.as_bytes(), true));
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!((v["level"].as_str(), v["unlock"].as_bool(), v["security"].as_str()), (Some("control"), Some(true), Some("tee")));
    let id = v["deviceId"].as_str().unwrap().to_owned();
    // The code works once.
    assert_eq!(enrol(&code, &p, &p.attest(&root, 1, code.as_bytes(), true)).json()["error"], "badCode");
    // Signing in: no PIN, no device key, just the phone's signature over a fresh challenge.
    let r = app_login(port, "control", &id, &p);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(s.controller().unwrap().device, "Pixel 8");
    let mut ws = ws_open_at(port, "/control/ws", &cookie_of(&r)).unwrap();
    ws.send(HELLO);
    assert_eq!(ws.next_of("welcome")["device"], "Pixel 8");
    // Another phone's signature, or a used challenge, does not get in.
    let other = phone::Phone::new();
    assert_eq!(app_login(port, "listen", &id, &other).json()["error"], "badCredentials");
    let ch = post_json(port, "/listen/api/challenge", &serde_json::json!({ "deviceId": id })).json()["challenge"].as_str().unwrap().to_owned();
    let raw = security::b64_decode(&ch).unwrap();
    let body = serde_json::json!({ "appDevice": { "deviceId": id, "challenge": ch, "signature": b64(&p.sign(&raw)) } });
    assert_eq!(post_json(port, "/listen/api/login", &body).status, 200);
    assert_eq!(post_json(port, "/listen/api/login", &body).json()["error"], "badChallenge", "a challenge works once");
    // A challenge for listening cannot be used to control.
    let ch = post_json(port, "/listen/api/challenge", &serde_json::json!({ "deviceId": id })).json()["challenge"].as_str().unwrap().to_owned();
    let raw = security::b64_decode(&ch).unwrap();
    let r = post_json(port, "/control/api/login", &serde_json::json!({ "appDevice": { "deviceId": id, "challenge": ch, "signature": b64(&p.sign(&raw)) } }));
    assert_eq!(r.json()["error"], "badChallenge");

    // Refused enrolments: no unlock, software keys, an untrusted root, a wrong challenge.
    let q = phone::Phone::new();
    let (code, _) = s.new_enrol_code();
    assert_eq!(enrol(&code, &q, &q.attest(&root, 1, code.as_bytes(), false)).json()["error"], "unlockRequired");
    let (code, _) = s.new_enrol_code();
    assert_eq!(enrol(&code, &q, &q.attest(&root, 0, code.as_bytes(), true)).json()["error"], "attestationFailed");
    let (code, _) = s.new_enrol_code();
    let stranger = phone::Root::new();
    assert_eq!(enrol(&code, &q, &q.attest(&stranger, 1, code.as_bytes(), true)).json()["error"], "attestationFailed");
    let (code, _) = s.new_enrol_code();
    assert_eq!(enrol(&code, &q, &q.attest(&root, 1, b"another code", true)).json()["error"], "attestationFailed");
    let (code, _) = s.new_enrol_code();
    assert_eq!(enrol(&code, &q, &p.attest(&root, 1, code.as_bytes(), true)).json()["error"], "attestationFailed", "a chain for another key");

    // Revoke all app devices: the session ends and the phone is unknown.
    assert_eq!(s.revoke_app_devices(), 1);
    assert_eq!(ws.next_of("ending")["reason"], "deviceRevoked");
    assert_eq!(post_json(port, "/control/api/challenge", &serde_json::json!({ "deviceId": id })).json()["error"], "deviceRevoked");
}

#[test]
fn app_devices_enrol_by_password_and_without_unlock() {
    let root = phone::Root::new();
    let mut c = cfg("app-pw", AuthMode::Open);
    c.control_enabled = true;
    c.control.mode = AuthMode::Pin;
    c.control.pin_hash = security::hash_secret("246810");
    c.extra_attestation_roots = vec![root.spki.clone()];
    let s = RemoteServer::start(c.clone(), Arc::new(Station::default())).unwrap();
    let port = s.port();
    let p = phone::Phone::new();
    let ch = || security::b64_decode(post_json(port, "/control/api/enrol/challenge", &serde_json::json!({})).json()["challenge"].as_str().unwrap()).unwrap();
    // PIN-only station: the QR code is the only way.
    let n = ch();
    let body = |n: &[u8], pw: Option<&str>, pin: Option<&str>| {
        serde_json::json!({ "instanceId": "48213907", "password": pw, "pin": pin, "challenge": b64(n), "name": "Phone",
            "publicKey": b64(&p.spki), "attestation": p.attest(&root, 2, n, true).iter().map(|c| b64(c)).collect::<Vec<_>>() })
    };
    assert_eq!(post_json(port, "/control/api/enrol", &body(&n, None, Some("246810"))).json()["error"], "passwordRequired");
    // With a control password.
    let mut c2 = c.clone();
    c2.control.mode = AuthMode::DevicePassword;
    c2.control.password_hash = security::hash_secret("Kettle-Orbit-Lantern-42");
    s.update(c2.clone());
    let n = ch();
    assert_eq!(post_json(port, "/control/api/enrol", &body(&n, Some("wrong"), None)).json()["error"], "badCredentials");
    let n = ch();
    let r = post_json(port, "/control/api/enrol", &body(&n, Some("Kettle-Orbit-Lantern-42"), None));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["security"], "strongbox");
    // Unlock to control off: an unattested key (an emulator) enrols, and controls.
    let mut c3 = c2.clone();
    c3.app_unlock = false;
    s.update(c3);
    let e = phone::Phone::new();
    let (code, _) = s.new_enrol_code();
    let r = post_json(port, "/control/api/enrol", &serde_json::json!({ "code": code, "name": "Emulator", "publicKey": b64(&e.spki), "attestation": [] }));
    assert_eq!((r.status, r.json()["attested"].as_bool()), (200, Some(false)), "{}", r.body);
    let id = r.json()["deviceId"].as_str().unwrap().to_owned();
    assert_eq!(app_login(port, "control", &id, &e).status, 200);
    // Unlock to control back on: that phone may still listen, not control.
    s.update(c2);
    assert_eq!(app_login(port, "control", &id, &e).json()["error"], "unlockRequired");
    assert_eq!(app_login(port, "listen", &id, &e).status, 200);
    let log: Vec<String> = RemoteStore::open(&c.settings).unwrap().log_entries(100).into_iter().map(|e| e.event).collect();
    assert!(log.contains(&"enrolled".to_string()) && log.contains(&"enrolFailed".to_string()), "{log:?}");
}
