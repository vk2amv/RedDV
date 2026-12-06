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

//! `settings.db`: Setup's settings and the operator's selections, in one
//! SQLite file in the data folder.
//!
//! * `config`: one row per [`Config`] field, keyed by its camelCase name,
//!   the value as JSON.
//! * `state`: the same for [`UserSettings`] (mode, dial, reflectors, gains,
//!   window position…).
//!
//! Loading starts from the defaults and applies each stored row on its own,
//! so a row that no longer fits (a field renamed or removed in a later
//! RedDV) is skipped instead of losing the rest.

use crate::config::Config;
use crate::user_settings::UserSettings;
use rusqlite::{params, Connection};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

pub const FILE: &str = "settings.db";
const SCHEMA_VERSION: i64 = 1;

pub struct SettingsDb {
    conn: Connection,
}

impl SettingsDb {
    pub fn open(path: &Path) -> Result<SettingsDb, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| FILE.into());
        let e = |e: rusqlite::Error| format!("{name}: {e}");
        let conn = Connection::open(path).map_err(e)?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(e)?;
        if version > SCHEMA_VERSION {
            return Err(format!("{name} was written by a newer RedDV (layout {version})."));
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS config (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .map_err(e)?;
        crate::hosts::own_table(&conn).map_err(e)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(e)?;
        Ok(SettingsDb { conn })
    }

    /// Whether Setup has ever been saved here.
    pub fn has_config(&self) -> bool {
        self.conn.query_row("SELECT COUNT(*) FROM config", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
    }

    pub fn load_config(&self) -> Config {
        self.load("config")
    }

    pub fn save_config(&self, cfg: &Config) -> Result<(), String> {
        self.save("config", cfg)
    }

    pub fn load_state(&self) -> UserSettings {
        self.load("state")
    }

    pub fn save_state(&self, u: &UserSettings) -> Result<(), String> {
        self.save("state", u)
    }

    /// Stored rows of a table as `(key, JSON text)`, by key.
    pub fn rows(&self, table: &str) -> Vec<(String, String)> {
        let Ok(mut q) = self.conn.prepare(&format!("SELECT key, value FROM {} ORDER BY key", table_name(table))) else {
            return Vec::new();
        };
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default()
    }

    fn load<T: Serialize + DeserializeOwned + Default>(&self, table: &str) -> T {
        let defaults = serde_json::to_value(T::default()).unwrap_or(Value::Null);
        let Value::Object(mut merged) = defaults.clone() else { return T::default() };
        for (key, text) in self.rows(table) {
            let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
            // Apply each row on its own: one that no longer fits is skipped.
            let mut trial: Map<String, Value> = merged.clone();
            trial.insert(key.clone(), value.clone());
            if serde_json::from_value::<T>(Value::Object(trial)).is_ok() {
                merged.insert(key, value);
            }
        }
        serde_json::from_value(Value::Object(merged)).unwrap_or_default()
    }

    fn save<T: Serialize>(&self, table: &str, v: &T) -> Result<(), String> {
        let Value::Object(map) = serde_json::to_value(v).map_err(|e| e.to_string())? else {
            return Err("settings are not an object".into());
        };
        let table = table_name(table);
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute(&format!("DELETE FROM {table}"), []).map_err(|e| e.to_string())?;
        {
            let mut ins = tx.prepare(&format!("INSERT INTO {table} (key, value) VALUES (?1, ?2)")).map_err(|e| e.to_string())?;
            for (k, v) in map {
                ins.execute(params![k, v.to_string()]).map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }
}

/// A settings file for another PC or a backup: Setup, the selections and
/// the operator's own list entries. Passwords and the BM API key are included.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsExport {
    pub app: String,
    pub version: String,
    pub exported: String,
    pub config: Config,
    pub state: UserSettings,
    #[serde(default)]
    pub hosts: Vec<crate::hosts::OwnEntry>,
}

impl SettingsExport {
    pub fn new(config: Config, state: UserSettings, hosts: Vec<crate::hosts::OwnEntry>) -> SettingsExport {
        SettingsExport {
            app: "RedDV".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            exported: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            config,
            state,
            hosts,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Read an export; fields it lacks take their defaults.
    pub fn from_json(text: &str) -> Result<SettingsExport, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("Not a RedDV settings file: {e}"))?;
        if v.get("app").and_then(Value::as_str) != Some("RedDV") {
            return Err("Not a RedDV settings file.".into());
        }
        serde_json::from_value(v).map_err(|e| format!("This settings file could not be read: {e}"))
    }
}

fn table_name(t: &str) -> &'static str {
    if t == "state" {
        "state"
    } else {
        "config"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("reddv-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(FILE)
    }

    #[test]
    fn config_and_state_round_trip() {
        let path = temp("rt");
        let db = SettingsDb::open(&path).unwrap();
        assert!(!db.has_config());
        assert_eq!(db.load_config(), Config::default());
        let mut cfg = Config { my_call: "VK2ABC".into(), ..Config::default() };
        cfg.dmr_custom.push(crate::config::CustomDmrServer { name: "Home".into(), host: "h".into(), port: 62031, password: "p".into(), options: String::new() });
        db.save_config(&cfg).unwrap();
        let u = UserSettings { dial_text: "505".into(), ..UserSettings::default() };
        db.save_state(&u).unwrap();
        drop(db);
        let db = SettingsDb::open(&path).unwrap();
        assert!(db.has_config());
        assert_eq!(db.load_config(), cfg);
        assert_eq!(db.load_state(), u);
        // One row per field, readable as JSON.
        assert!(db.rows("config").iter().any(|(k, v)| k == "myCall" && v == "\"VK2ABC\""));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn export_round_trip() {
        let cfg = Config { my_call: "VK2ABC".into(), ..Config::default() };
        let e = SettingsExport::new(cfg.clone(), UserSettings::default(), vec![]);
        let back = SettingsExport::from_json(&e.to_json()).unwrap();
        assert_eq!(back.config, cfg);
        assert!(SettingsExport::from_json("{\"app\":\"Other\"}").is_err());
        assert!(SettingsExport::from_json("nonsense").is_err());
    }

    #[test]
    fn a_row_that_no_longer_fits_is_skipped() {
        let path = temp("bad");
        let db = SettingsDb::open(&path).unwrap();
        db.save_config(&Config { my_call: "VK2ABC".into(), ..Config::default() }).unwrap();
        db.conn.execute("UPDATE config SET value = '\"not a number\"' WHERE key = 'dmrId'", []).unwrap();
        db.conn.execute("INSERT INTO config (key, value) VALUES ('removedField', '1')", []).unwrap();
        let cfg = db.load_config();
        assert_eq!(cfg.my_call, "VK2ABC");
        assert_eq!(cfg.dmr_id, Config::default().dmr_id);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
