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

//! The RedDV list service (list format version 1): signed lists for the official builds.
//!
//! **Access.** Every request under `/lists/v1/` carries two headers:
//! `X-RedDV-Token`, the build token compiled in from the `REDDV_LISTS_TOKEN`
//! environment variable at build time (a CI secret for releases;
//! never in the repository), and `X-RedDV-Callsign`, the station
//! callsign from Setup (unverified). A build without the token, or before a
//! callsign is set, does not ask the service at all. The token is a deterrent
//! against other software reusing the lists, not a secret that can be kept:
//! anyone with an official build can pull it out.
//!
//! **Integrity.** The service signs `manifest.json` with Ed25519; the
//! manifest pins each list's SHA-256. RedDV checks, in order: the key named
//! by `key_id` is one compiled in below, the signature is good over the exact
//! bytes received, the manifest is not older than the one already held (no
//! rollback), and every downloaded list matches its SHA-256. Any failure
//! keeps the lists RedDV already has. An unsigned or unverified list is
//! never used.
//!
//! **Answers.** `403`: the service no longer accepts this build's token; the
//! user is told to install a newer RedDV. `429`: rate-limited; try at the
//! next Update, not sooner.

use crate::lists_db::ListsDb;
use crate::update::Status;
use serde::Deserialize;
use std::collections::BTreeMap;

pub const BASE_URL: &str = "https://reddv.harveylabs.net/lists/v1/";
pub const MANIFEST: &str = "manifest.json";
pub const SIGNATURE: &str = "manifest.sig.json";
/// The verified manifest RedDV holds, kept in `lists.db` for the rollback check.
pub const HELD_MANIFEST: &str = "reddv-lists/manifest.json";

/// The build token, when this is an official build.
pub fn build_token() -> Option<&'static str> {
    option_env!("REDDV_LISTS_TOKEN").map(str::trim).filter(|t| !t.is_empty())
}

/// A list-service signing key compiled into RedDV.
#[derive(Debug, Clone, Copy)]
pub struct PublicKey {
    pub id: &'static str,
    pub key: [u8; 32],
}

/// The service's public keys. Keep an old key here while lists signed with it
/// may still be served, so the signing key can be rotated.
pub const KEYS: &[PublicKey] = &[PublicKey {
    // hrtB85/Z9I1aK3Udt1cZ6+LadP+j48lZnS482MOyYEI= (2026-12-03)
    id: "ed25519-96add7695c66",
    key: [
        134, 187, 65, 243, 159, 217, 244, 141, 90, 43, 117, 29, 183, 87, 25, 235, 226, 218, 116, 255, 163, 227, 201, 89, 157, 46, 60, 216,
        195, 178, 96, 66,
    ],
}];

/// What the server accepts in `X-RedDV-Callsign`: 1–20 of `A-Z a-z 0-9 / -`.
pub fn valid_callsign(call: &str) -> bool {
    (1..=20).contains(&call.len()) && call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/' || b == b'-')
}

/// Gets one file under `/lists/v1/`.
pub type Fetcher<'a> = dyn Fn(&str) -> Result<Vec<u8>, FetchError> + 'a;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// 403: this build's token is retired or not accepted.
    Forbidden,
    /// 429: rate-limited.
    RateLimited,
    Other(String),
}

// --------------------------------------------------------------- manifest

#[derive(Debug, Clone, Deserialize)]
struct Signature {
    format: String,
    format_version: u32,
    file: String,
    alg: String,
    key_id: String,
    signature: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub generated_at: String,
    #[serde(default)]
    pub lists: BTreeMap<String, ListEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListEntry {
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub count: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Manifest, String> {
        let m: Manifest = serde_json::from_slice(bytes).map_err(|e| format!("The manifest is not valid JSON ({e})."))?;
        if m.format != "reddv-list-manifest" || m.format_version != 1 {
            return Err(format!("The manifest is {} version {}; this RedDV reads version 1.", m.format, m.format_version));
        }
        Ok(m)
    }

    /// The entry for a list file (`ysf.json`), by its `file` or its key.
    pub fn entry(&self, file: &str) -> Option<&ListEntry> {
        let key = file.strip_suffix(".json").unwrap_or(file);
        self.lists.values().find(|e| e.file.as_deref() == Some(file)).or_else(|| self.lists.get(key))
    }
}

/// Check `manifest.sig.json` over the manifest bytes exactly as received,
/// then parse the manifest.
pub fn verify(manifest: &[u8], signature: &[u8], keys: &[PublicKey]) -> Result<Manifest, String> {
    let sig: Signature = serde_json::from_slice(signature).map_err(|e| format!("The signature file is not valid JSON ({e})."))?;
    if sig.format != "reddv-list-signature" || sig.format_version != 1 || sig.file != MANIFEST || sig.alg != "ed25519" {
        return Err(format!("The signature file is {} version {} ({}, {}); RedDV expects an Ed25519 signature of {MANIFEST}.", sig.format, sig.format_version, sig.alg, sig.file));
    }
    let key = keys.iter().find(|k| k.id == sig.key_id).ok_or_else(|| format!("The lists are signed with key {}, which this RedDV does not know.", sig.key_id))?;
    let raw = base64_decode(&sig.signature).filter(|s| s.len() == 64).ok_or("The signature is not 64 bytes of base64.")?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key.key)
        .verify(manifest, &raw)
        .map_err(|_| "The manifest's signature does not match.".to_owned())?;
    Manifest::parse(manifest)
}

/// Refuse a manifest older than the one held (times are UTC ISO 8601 with
/// `Z` and whole seconds, so they compare as text).
pub fn check_not_older(new: &Manifest, held: Option<&Manifest>) -> Result<(), String> {
    match held {
        Some(h) if new.generated_at.as_str() < h.generated_at.as_str() => {
            Err(format!("The service sent lists from {}, older than the ones RedDV has ({}).", new.generated_at, h.generated_at))
        }
        _ => Ok(()),
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let s = s.trim().trim_end_matches('=');
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Check a downloaded list's envelope: the right list, format version 1.
fn check_envelope(file: &str, body: &[u8]) -> Result<u64, String> {
    #[derive(Deserialize)]
    struct Envelope {
        format: String,
        format_version: u32,
        list: String,
        #[serde(default)]
        count: u64,
    }
    let e: Envelope = serde_json::from_slice(body).map_err(|e| format!("Not a list file ({e})."))?;
    let want = file.strip_suffix(".json").unwrap_or(file);
    if e.format != "reddv-list" || e.format_version != 1 || e.list != want {
        return Err(format!("Expected the {want} list, version 1; got {} {} version {}.", e.format, e.list, e.format_version));
    }
    Ok(e.count)
}

// ------------------------------------------------------------------- sync

/// Update the lists in `files` from the service: verify the manifest, then
/// download and store each list whose SHA-256 differs from the copy held.
/// `fetch` gets one file under `/lists/v1/`. Reports one status per file;
/// returns `false` when the service refused this build's token (`403`).
pub fn sync(db: &ListsDb, files: &[&str], keys: &[PublicKey], fetch: &Fetcher<'_>, mut progress: impl FnMut(usize, Status)) -> bool {
    let all = |s: Status, progress: &mut dyn FnMut(usize, Status)| (0..files.len()).for_each(|i| progress(i, s.clone()));
    let refused = |e: FetchError| match e {
        FetchError::Forbidden => Status::Failed(
            "The RedDV list service no longer accepts this version of RedDV. Install the latest RedDV; until then RedDV keeps the lists it has.".into(),
        ),
        FetchError::RateLimited => Status::Skipped("The list service is busy. Try again later; RedDV keeps the lists it has.".into()),
        FetchError::Other(e) => Status::Failed(format!("Could not reach the list service: {e}")),
    };
    let signed = fetch(MANIFEST).and_then(|m| fetch(SIGNATURE).map(|s| (m, s)));
    let (manifest_bytes, sig) = match signed {
        Ok(v) => v,
        Err(FetchError::Forbidden) => return false,
        Err(e) => {
            all(refused(e), &mut progress);
            return true;
        }
    };
    let manifest = match verify(&manifest_bytes, &sig, keys) {
        Ok(m) => m,
        Err(e) => {
            all(Status::Failed(format!("{e} RedDV kept the lists it has.")), &mut progress);
            return true;
        }
    };
    let held = db.has(HELD_MANIFEST).then(|| Manifest::parse(db.text(HELD_MANIFEST).as_bytes()).ok()).flatten();
    if let Err(e) = check_not_older(&manifest, held.as_ref()) {
        all(Status::Failed(format!("{e} RedDV kept them.")), &mut progress);
        return true;
    }
    // The manifest is trusted from here: hold it for the next rollback check.
    let _ = db.put_text(HELD_MANIFEST, &String::from_utf8_lossy(&manifest_bytes), manifest.lists.len(), BASE_URL);

    for (i, file) in files.iter().enumerate() {
        let Some(entry) = manifest.entry(file) else {
            progress(i, Status::Skipped("Not published by the list service yet.".into()));
            continue;
        };
        let Some(sha) = entry.sha256.as_deref().filter(|_| matches!(entry.status.as_str(), "ok" | "stale")) else {
            let why = entry.error.as_deref().unwrap_or("not published yet");
            progress(i, Status::Skipped(format!("Not available from the list service ({why}).")));
            continue;
        };
        if db.has(file) && sha256_hex(db.text(file).as_bytes()).eq_ignore_ascii_case(sha) {
            progress(i, Status::Skipped("Already up to date.".into()));
            continue;
        }
        progress(i, Status::Downloading);
        let path = entry.file.as_deref().unwrap_or(file);
        let status = match fetch(path) {
            Err(e) => refused(e),
            Ok(body) if !sha256_hex(&body).eq_ignore_ascii_case(sha) => {
                Status::Failed("The download does not match the signed manifest. The previous copy was kept.".into())
            }
            Ok(body) => match (check_envelope(file, &body), std::str::from_utf8(&body)) {
                (Err(e), _) => Status::Failed(format!("{e} The previous copy was kept.")),
                (_, Err(_)) => Status::Failed("The list is not UTF-8 text. The previous copy was kept.".into()),
                (Ok(count), Ok(text)) => match db.put_text(file, text, count as usize, &format!("{BASE_URL}{path}")) {
                    Err(e) => Status::Failed(format!("{e} The previous copy was kept.")),
                    Ok(()) if entry.status == "stale" => Status::Done(format!(
                        "{count} entries (the service could not refresh it last time: {})",
                        entry.error.as_deref().unwrap_or("no reason given")
                    )),
                    Ok(()) => Status::Done(format!("{count} entries")),
                },
            },
        };
        progress(i, status);
    }
    true
}

/// Fetch one file from the service with the access headers.
pub fn fetch_online(file: &str, token: &str, callsign: &str) -> Result<Vec<u8>, FetchError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(crate::USER_AGENT)
        .build();
    let resp = agent.get(&format!("{BASE_URL}{file}")).set("X-RedDV-Token", token).set("X-RedDV-Callsign", callsign).call();
    match resp {
        Ok(r) => {
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).map_err(|e| FetchError::Other(e.to_string()))?;
            Ok(body)
        }
        Err(ureq::Error::Status(403, _)) => Err(FetchError::Forbidden),
        Err(ureq::Error::Status(429, _)) => Err(FetchError::RateLimited),
        Err(e) => Err(FetchError::Other(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn b64(bytes: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in bytes.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for k in 0..4 {
                s.push(if k <= c.len() { A[(n >> (18 - 6 * k)) as usize & 63] as char } else { '=' });
            }
        }
        s
    }

    struct Server {
        pair: ring::signature::Ed25519KeyPair,
        files: RefCell<HashMap<String, Vec<u8>>>,
        log: RefCell<Vec<String>>,
    }

    impl Server {
        fn new() -> Server {
            let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
            Server { pair: ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap(), files: Default::default(), log: Default::default() }
        }
        fn key(&self) -> PublicKey {
            PublicKey { id: "test", key: self.pair.public_key().as_ref().try_into().unwrap() }
        }
        fn list(name: &str, count: u64) -> Vec<u8> {
            format!(r#"{{"format":"reddv-list","format_version":1,"list":"{name}","count":{count},"entries":[]}}"#).into_bytes()
        }
        /// Publish lists (name, body) as a release generated at `at`.
        fn publish(&self, at: &str, lists: &[(&str, Vec<u8>)]) {
            let mut f = self.files.borrow_mut();
            let mut entries = Vec::new();
            for (name, body) in lists {
                entries.push(format!(r#""{name}":{{"file":"{name}.json","sha256":"{}","status":"ok"}}"#, sha256_hex(body)));
                f.insert(format!("{name}.json"), body.clone());
            }
            let m = format!(r#"{{"format":"reddv-list-manifest","format_version":1,"generated_at":"{at}","lists":{{{}}}}}"#, entries.join(","));
            let sig = self.pair.sign(m.as_bytes());
            f.insert(
                SIGNATURE.into(),
                format!(r#"{{"format":"reddv-list-signature","format_version":1,"file":"manifest.json","alg":"ed25519","key_id":"test","signature":"{}"}}"#, b64(sig.as_ref())).into_bytes(),
            );
            f.insert(MANIFEST.into(), m.into_bytes());
        }
        fn fetch(&self, file: &str) -> Result<Vec<u8>, FetchError> {
            self.log.borrow_mut().push(file.into());
            self.files.borrow().get(file).cloned().ok_or(FetchError::Other("404".into()))
        }
        fn sync(&self, db: &ListsDb, files: &[&str]) -> Vec<Status> {
            let mut out = vec![Status::Waiting; files.len()];
            sync(db, files, &[self.key()], &|f| self.fetch(f), |i, s| out[i] = s);
            out
        }
    }

    #[test]
    fn the_compiled_key_decodes_from_the_published_base64() {
        assert_eq!(base64_decode("hrtB85/Z9I1aK3Udt1cZ6+LadP+j48lZnS482MOyYEI=").unwrap(), KEYS[0].key);
        assert_eq!(b64(&KEYS[0].key), "hrtB85/Z9I1aK3Udt1cZ6+LadP+j48lZnS482MOyYEI=");
    }

    #[test]
    fn callsigns_follow_the_servers_rule() {
        assert!(valid_callsign("VK2ABC"));
        assert!(valid_callsign("VK2ABC/P"));
        assert!(!valid_callsign(""));
        assert!(!valid_callsign("VK2 FD"));
        assert!(!valid_callsign(&"A".repeat(21)));
    }

    #[test]
    fn a_signed_release_is_stored_and_unchanged_lists_are_not_downloaded_again() {
        let srv = Server::new();
        let db = ListsDb::memory();
        srv.publish("2026-12-04T01:00:00Z", &[("ysf", Server::list("ysf", 3)), ("vex", Server::list("vex", 1))]);
        let st = srv.sync(&db, &["ysf.json", "vex.json", "m17.json"]);
        assert_eq!(st[0], Status::Done("3 entries".into()));
        assert_eq!(st[1], Status::Done("1 entries".into()));
        assert!(matches!(st[2], Status::Skipped(_)));
        assert_eq!(db.text("ysf.json").as_bytes(), Server::list("ysf", 3));

        // A newer release changes only ysf: vex is not fetched again.
        srv.publish("2026-12-04T02:00:00Z", &[("ysf", Server::list("ysf", 4)), ("vex", Server::list("vex", 1))]);
        srv.log.borrow_mut().clear();
        let st = srv.sync(&db, &["ysf.json", "vex.json"]);
        assert_eq!(st[0], Status::Done("4 entries".into()));
        assert_eq!(st[1], Status::Skipped("Already up to date.".into()));
        assert_eq!(*srv.log.borrow(), vec![MANIFEST, SIGNATURE, "ysf.json"]);
    }

    #[test]
    fn a_bad_signature_unknown_key_or_rollback_keeps_the_lists() {
        let srv = Server::new();
        let db = ListsDb::memory();
        srv.publish("2026-12-04T02:00:00Z", &[("ysf", Server::list("ysf", 3))]);
        srv.sync(&db, &["ysf.json"]);

        // Tampered manifest: same signature, different bytes.
        srv.publish("2026-12-04T03:00:00Z", &[("ysf", Server::list("ysf", 9))]);
        let m = String::from_utf8(srv.files.borrow()[MANIFEST].clone()).unwrap().replace("03:00", "04:00");
        srv.files.borrow_mut().insert(MANIFEST.into(), m.into_bytes());
        assert!(matches!(&srv.sync(&db, &["ysf.json"])[0], Status::Failed(e) if e.contains("signature")));

        // A key RedDV does not know.
        srv.publish("2026-12-04T03:00:00Z", &[("ysf", Server::list("ysf", 9))]);
        let mut out = Status::Waiting;
        sync(&db, &["ysf.json"], KEYS, &|f| srv.fetch(f), |_, s| out = s);
        assert!(matches!(&out, Status::Failed(e) if e.contains("does not know")));

        // An older signed release (replayed).
        srv.publish("2026-12-04T01:00:00Z", &[("ysf", Server::list("ysf", 9))]);
        assert!(matches!(&srv.sync(&db, &["ysf.json"])[0], Status::Failed(e) if e.contains("older")));
        assert_eq!(db.text("ysf.json").as_bytes(), Server::list("ysf", 3));
    }

    #[test]
    fn a_list_that_does_not_match_its_hash_or_envelope_is_refused() {
        let srv = Server::new();
        let db = ListsDb::memory();
        srv.publish("2026-12-04T01:00:00Z", &[("ysf", Server::list("ysf", 3)), ("p25", Server::list("nxdn", 2))]);
        srv.files.borrow_mut().insert("ysf.json".into(), Server::list("ysf", 7));
        let st = srv.sync(&db, &["ysf.json", "p25.json"]);
        assert!(matches!(&st[0], Status::Failed(e) if e.contains("does not match")));
        assert!(matches!(&st[1], Status::Failed(e) if e.contains("Expected the p25 list")));
        assert!(!db.has("ysf.json") && !db.has("p25.json"));
    }

    #[test]
    fn forbidden_and_rate_limited_answers_say_what_to_do() {
        let db = ListsDb::memory();
        let mut out = vec![Status::Waiting; 2];
        // A refused token is the caller's to handle (it builds the lists from public sources).
        assert!(!sync(&db, &["ysf.json", "vex.json"], KEYS, &|_| Err(FetchError::Forbidden), |i, s| out[i] = s));
        assert!(out.iter().all(|s| *s == Status::Waiting));
        sync(&db, &["ysf.json"], KEYS, &|_| Err(FetchError::RateLimited), |i, s| out[i] = s);
        assert!(matches!(&out[0], Status::Skipped(e) if e.contains("busy")));
    }
}
