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

//! Remote access records in `settings.db`: recognised
//! devices, remembered sign-ins and the security log. Keys and tokens are
//! stored only as SHA-256 hashes.

use crate::security::{random_key, sha256_hex};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A recognised device: from an invite, approved at the station, or an
/// address rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    /// `listen` or `control`.
    pub level: String,
    /// `invite`, `approved` or `ip`.
    pub kind: String,
    /// For `ip`: the address or network.
    pub net: String,
    /// Idle timeout in minutes: `None` the level's default, `Some(0)` off.
    pub idle_minutes: Option<u32>,
    pub created_ms: i64,
    pub last_seen_ms: Option<i64>,
    pub suspended: bool,
    /// Wrong PINs or passwords in a row from this device.
    pub failures: u32,
}

/// A remembered sign-in (session token).
/// An app device's keys (Android hardware keystore, EC P-256, SubjectPublicKeyInfo DER).
#[derive(Debug, Clone, PartialEq)]
pub struct AppKey {
    pub public_key: Vec<u8>,
    /// A second key for listening without an unlock, if the app enrolled one.
    pub listen_public_key: Option<Vec<u8>>,
    /// Android key attestation checked at enrolment.
    pub attested: bool,
    /// The key needs the phone unlocked (fingerprint, face or screen lock) to sign.
    pub unlock: bool,
    /// Where the key lives: `strongbox`, `tee`, or `unattested`.
    pub security: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteSession {
    pub level: String,
    pub device_id: Option<String>,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub last_seen_ms: i64,
}

/// One security log entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityEvent {
    pub utc_ms: i64,
    pub level: String,
    pub event: String,
    pub address: String,
    pub device: String,
    pub detail: String,
}

const LOG_MAX_ROWS: i64 = 1_000;
const LOG_MAX_AGE_MS: i64 = 90 * 86_400_000;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct RemoteStore {
    conn: Connection,
}

impl RemoteStore {
    pub fn open(settings: &Path) -> Result<RemoteStore, String> {
        if let Some(d) = settings.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        Self::init(Connection::open(settings).map_err(|e| e.to_string())?)
    }

    pub fn memory() -> RemoteStore {
        Self::init(Connection::open_in_memory().expect("in-memory SQLite")).expect("remote schema")
    }

    fn init(conn: Connection) -> Result<RemoteStore, String> {
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS remote_devices (
                 id TEXT PRIMARY KEY, name TEXT NOT NULL, level TEXT NOT NULL, kind TEXT NOT NULL,
                 key_hash TEXT, net TEXT NOT NULL DEFAULT '', idle_minutes INTEGER,
                 created_ms INTEGER NOT NULL, last_seen_ms INTEGER, suspended INTEGER NOT NULL DEFAULT 0,
                 failures INTEGER NOT NULL DEFAULT 0);
             CREATE UNIQUE INDEX IF NOT EXISTS remote_devices_key ON remote_devices(key_hash);
             CREATE TABLE IF NOT EXISTS remote_sessions (
                 token_hash TEXT PRIMARY KEY, level TEXT NOT NULL, device_id TEXT,
                 created_ms INTEGER NOT NULL, expires_ms INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS app_keys (
                 device_id TEXT PRIMARY KEY, public_key BLOB NOT NULL, listen_public_key BLOB,
                 attested INTEGER NOT NULL, unlock INTEGER NOT NULL, security TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS security_log (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, utc_ms INTEGER NOT NULL, level TEXT NOT NULL,
                 event TEXT NOT NULL, address TEXT NOT NULL, device TEXT NOT NULL, detail TEXT NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
        Ok(RemoteStore { conn })
    }

    // ------------------------------------------------------------ devices

    /// Create a device. For `invite` and `approved` returns the key to hand
    /// over once (only its hash is kept).
    pub fn create_device(&self, name: &str, level: &str, kind: &str, net: &str, idle_minutes: Option<u32>) -> Result<(RemoteDevice, Option<String>), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Enter a name for the device.".into());
        }
        if !["listen", "control"].contains(&level) || !["invite", "approved", "ip", "app"].contains(&kind) {
            return Err("Unknown device level or kind.".into());
        }
        // App devices prove themselves with their own key pair (app_keys), not a shared key.
        let key = (kind == "invite" || kind == "approved").then(random_key);
        let d = RemoteDevice {
            id: random_key()[..12].to_owned(),
            name: name.to_owned(),
            level: level.into(),
            kind: kind.into(),
            net: net.trim().to_owned(),
            idle_minutes,
            created_ms: now_ms(),
            last_seen_ms: None,
            suspended: false,
            failures: 0,
        };
        self.conn
            .execute(
                "INSERT INTO remote_devices (id, name, level, kind, key_hash, net, idle_minutes, created_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![d.id, d.name, d.level, d.kind, key.as_deref().map(|k| sha256_hex(k.as_bytes())), d.net, d.idle_minutes, d.created_ms],
            )
            .map_err(|e| e.to_string())?;
        Ok((d, key))
    }

    pub fn devices(&self) -> Vec<RemoteDevice> {
        let Ok(mut q) = self.conn.prepare(&format!("SELECT {DEV_COLS} FROM remote_devices ORDER BY created_ms")) else { return Vec::new() };
        q.query_map([], row_device).map(|r| r.flatten().collect()).unwrap_or_default()
    }

    pub fn device(&self, id: &str) -> Option<RemoteDevice> {
        self.conn.query_row(&format!("SELECT {DEV_COLS} FROM remote_devices WHERE id = ?1"), [id], row_device).optional().ok().flatten()
    }

    /// The device holding `key`.
    pub fn device_by_key(&self, key: &str) -> Option<RemoteDevice> {
        self.conn
            .query_row(&format!("SELECT {DEV_COLS} FROM remote_devices WHERE key_hash = ?1"), [sha256_hex(key.as_bytes())], row_device)
            .optional()
            .ok()
            .flatten()
    }

    pub fn update_device(&self, id: &str, name: &str, level: &str, net: &str, idle_minutes: Option<u32>) -> Result<(), String> {
        if name.trim().is_empty() || !["listen", "control"].contains(&level) {
            return Err("Enter a name and a level.".into());
        }
        self.conn
            .execute(
                "UPDATE remote_devices SET name = ?2, level = ?3, net = ?4, idle_minutes = ?5 WHERE id = ?1",
                params![id, name.trim(), level, net.trim(), idle_minutes],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Revoke: the device, its app keys and its remembered sign-ins are gone.
    pub fn delete_device(&self, id: &str) {
        let _ = self.conn.execute("DELETE FROM remote_devices WHERE id = ?1", [id]);
        let _ = self.conn.execute("DELETE FROM remote_sessions WHERE device_id = ?1", [id]);
        let _ = self.conn.execute("DELETE FROM app_keys WHERE device_id = ?1", [id]);
    }

    // -------------------------------------------------------- app devices

    /// Enrol an app device (always control level; permanent until revoked).
    pub fn create_app_device(&self, name: &str, key: &AppKey) -> Result<RemoteDevice, String> {
        let (d, _) = self.create_device(name, "control", "app", "", None)?;
        self.conn
            .execute(
                "INSERT INTO app_keys (device_id, public_key, listen_public_key, attested, unlock, security) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![d.id, key.public_key, key.listen_public_key, key.attested, key.unlock, key.security],
            )
            .map_err(|e| e.to_string())?;
        Ok(d)
    }

    pub fn app_key(&self, device_id: &str) -> Option<AppKey> {
        self.conn
            .query_row("SELECT public_key, listen_public_key, attested, unlock, security FROM app_keys WHERE device_id = ?1", [device_id], |r| {
                Ok(AppKey { public_key: r.get(0)?, listen_public_key: r.get(1)?, attested: r.get(2)?, unlock: r.get(3)?, security: r.get(4)? })
            })
            .optional()
            .ok()
            .flatten()
    }

    /// Revoke every app device; returns their ids.
    pub fn delete_app_devices(&self) -> Vec<String> {
        let ids: Vec<String> = self.devices().into_iter().filter(|d| d.kind == "app").map(|d| d.id).collect();
        for id in &ids {
            self.delete_device(id);
        }
        ids
    }

    /// A good sign-in: the count of wrong attempts in a row starts again.
    pub fn clear_failures(&self, id: &str) {
        let _ = self.conn.execute("UPDATE remote_devices SET failures = 0 WHERE id = ?1", [id]);
    }

    pub fn set_suspended(&self, id: &str, suspended: bool) {
        let _ = self.conn.execute("UPDATE remote_devices SET suspended = ?2, failures = 0 WHERE id = ?1", params![id, suspended]);
        if suspended {
            let _ = self.conn.execute("DELETE FROM remote_sessions WHERE device_id = ?1", [id]);
        }
    }

    pub fn touch_device(&self, id: &str) {
        let _ = self.conn.execute("UPDATE remote_devices SET last_seen_ms = ?2, failures = 0 WHERE id = ?1", params![id, now_ms()]);
    }

    /// Count a wrong secret from a device; returns the run so far.
    pub fn device_failure(&self, id: &str) -> u32 {
        let _ = self.conn.execute("UPDATE remote_devices SET failures = failures + 1 WHERE id = ?1", [id]);
        self.device(id).map(|d| d.failures).unwrap_or(0)
    }

    // ----------------------------------------------------------- sessions

    /// Remember a sign-in for `lifetime_ms`; returns its token.
    pub fn create_session(&self, level: &str, device_id: Option<&str>, lifetime_ms: i64) -> String {
        let token = random_key();
        let now = now_ms();
        let _ = self.conn.execute(
            "INSERT INTO remote_sessions (token_hash, level, device_id, created_ms, expires_ms, last_seen_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?4)",
            params![sha256_hex(token.as_bytes()), level, device_id, now, now + lifetime_ms],
        );
        token
    }

    /// A remembered sign-in, if it is still valid (expired ones are dropped).
    pub fn session(&self, token: &str) -> Option<RemoteSession> {
        let h = sha256_hex(token.as_bytes());
        let s = self
            .conn
            .query_row(
                "SELECT level, device_id, created_ms, expires_ms, last_seen_ms FROM remote_sessions WHERE token_hash = ?1",
                [&h],
                |r| Ok(RemoteSession { level: r.get(0)?, device_id: r.get(1)?, created_ms: r.get(2)?, expires_ms: r.get(3)?, last_seen_ms: r.get(4)? }),
            )
            .optional()
            .ok()
            .flatten()?;
        if s.expires_ms <= now_ms() {
            let _ = self.conn.execute("DELETE FROM remote_sessions WHERE token_hash = ?1", [&h]);
            return None;
        }
        Some(s)
    }

    pub fn touch_session(&self, token: &str) {
        let _ = self.conn.execute("UPDATE remote_sessions SET last_seen_ms = ?2 WHERE token_hash = ?1", params![sha256_hex(token.as_bytes()), now_ms()]);
    }

    pub fn delete_session(&self, token: &str) {
        let _ = self.conn.execute("DELETE FROM remote_sessions WHERE token_hash = ?1", [sha256_hex(token.as_bytes())]);
    }

    /// Sign everyone out of a level (its PIN or password changed).
    pub fn delete_sessions(&self, level: &str) {
        let _ = self.conn.execute("DELETE FROM remote_sessions WHERE level = ?1", [level]);
    }

    /// Forget a device's sign-ins (suspended or revoked).
    pub fn delete_device_remembered(&self, device_id: &str) {
        let _ = self.conn.execute("DELETE FROM remote_sessions WHERE device_id = ?1", [device_id]);
    }

    /// Move a sign-in's expiry (the control session's 24 h renewing while remembered).
    pub fn set_session_expiry(&self, token: &str, expires_ms: i64) {
        let _ = self.conn.execute("UPDATE remote_sessions SET expires_ms = ?2 WHERE token_hash = ?1", params![sha256_hex(token.as_bytes()), expires_ms]);
    }

    /// Remembered sign-ins of a level, newest use first (for Setup's list).
    pub fn sessions_of(&self, level: &str) -> Vec<RemoteSession> {
        let Ok(mut q) = self.conn.prepare("SELECT level, device_id, created_ms, expires_ms, last_seen_ms FROM remote_sessions WHERE level = ?1 AND expires_ms > ?2 ORDER BY last_seen_ms DESC") else {
            return Vec::new();
        };
        q.query_map(params![level, now_ms()], |r| Ok(RemoteSession { level: r.get(0)?, device_id: r.get(1)?, created_ms: r.get(2)?, expires_ms: r.get(3)?, last_seen_ms: r.get(4)? }))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    // ------------------------------------------------------- security log

    pub fn log(&self, level: &str, event: &str, address: &str, device: &str, detail: &str) {
        let now = now_ms();
        let _ = self.conn.execute(
            "INSERT INTO security_log (utc_ms, level, event, address, device, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![now, level, event, address, device, detail],
        );
        let _ = self.conn.execute(
            "DELETE FROM security_log WHERE utc_ms < ?1 OR id <= (SELECT MAX(id) FROM security_log) - ?2",
            params![now - LOG_MAX_AGE_MS, LOG_MAX_ROWS],
        );
    }

    /// Newest first.
    pub fn log_entries(&self, limit: usize) -> Vec<SecurityEvent> {
        let Ok(mut q) = self.conn.prepare("SELECT utc_ms, level, event, address, device, detail FROM security_log ORDER BY id DESC LIMIT ?1") else {
            return Vec::new();
        };
        q.query_map([limit as i64], |r| {
            Ok(SecurityEvent { utc_ms: r.get(0)?, level: r.get(1)?, event: r.get(2)?, address: r.get(3)?, device: r.get(4)?, detail: r.get(5)? })
        })
        .map(|r| r.flatten().collect())
        .unwrap_or_default()
    }
}

const DEV_COLS: &str = "id, name, level, kind, net, idle_minutes, created_ms, last_seen_ms, suspended, failures";

fn row_device(r: &rusqlite::Row) -> rusqlite::Result<RemoteDevice> {
    Ok(RemoteDevice {
        id: r.get(0)?,
        name: r.get(1)?,
        level: r.get(2)?,
        kind: r.get(3)?,
        net: r.get(4)?,
        idle_minutes: r.get(5)?,
        created_ms: r.get(6)?,
        last_seen_ms: r.get(7)?,
        suspended: r.get(8)?,
        failures: r.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_sessions_and_log() {
        let s = RemoteStore::memory();
        let (d, key) = s.create_device("Kitchen PC", "listen", "invite", "", Some(0)).unwrap();
        let key = key.unwrap();
        assert_eq!(s.device_by_key(&key).unwrap().id, d.id);
        assert!(s.device_by_key("nope").is_none());
        let (ip, k) = s.create_device("Work", "listen", "ip", "10.1.0.0/16", Some(480)).unwrap();
        assert!(k.is_none());
        assert_eq!(s.devices().len(), 2);
        s.update_device(&ip.id, "Work range", "listen", "10.1.0.0/16", None).unwrap();
        assert_eq!(s.device(&ip.id).unwrap().idle_minutes, None);
        assert_eq!(s.device_failure(&d.id), 1);
        assert_eq!(s.device_failure(&d.id), 2);
        s.touch_device(&d.id);
        assert_eq!(s.device(&d.id).unwrap().failures, 0);
        // Sessions: valid until they expire; revoking the device ends them.
        let t = s.create_session("listen", Some(&d.id), 60_000);
        assert_eq!(s.session(&t).unwrap().device_id.as_deref(), Some(d.id.as_str()));
        let old = s.create_session("listen", None, -1);
        assert!(s.session(&old).is_none(), "expired");
        s.delete_device(&d.id);
        assert!(s.session(&t).is_none() && s.device_by_key(&key).is_none());
        let t2 = s.create_session("listen", None, 60_000);
        s.delete_sessions("listen");
        assert!(s.session(&t2).is_none());
        for i in 0..1_005 {
            s.log("listen", "loginFailed", "10.0.0.9", "", &i.to_string());
        }
        let log = s.log_entries(2_000);
        assert_eq!(log.len(), 1_000);
        assert_eq!(log[0].detail, "1004");
    }
}
