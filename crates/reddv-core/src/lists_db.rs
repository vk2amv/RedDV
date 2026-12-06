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

//! `lists.db`: everything Update downloads, in one SQLite file in the data
//! folder.
//!
//! The file is disposable: Update rebuilds it and deleting it is a valid
//! reset. The operator's own entries live in the settings, never here.
//!
//! * `lists`: each host list as the text RedDV's parsers read, keyed by its
//!   list name (`DPlus_Hosts.txt`, `YSFHosts.txt`, …), with its row count,
//!   source and fetch time. Replaced whole by each Update.
//! * `callers`: the RadioID DMR and NXDN databases plus single callers looked
//!   up live, keyed by network and ID (NXDN IDs, 1–65535, overlap DMR service
//!   numbers such as the parrot 9990) and indexed by callsign, so nothing is
//!   loaded into memory.
//! * `talkgroups`: BrandMeister talkgroup names.
//! * `daily`: when a once-a-day source (RadioID) may be fetched again.

use crate::catalog::{Subscriber, Talkgroup};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub const FILE: &str = "lists.db";
/// 2: callers keyed by (net, id). An older file is dropped and downloaded again.
const SCHEMA_VERSION: i64 = 2;

/// Caller rows from a live RadioID lookup (kept across Updates).
pub const SOURCE_LOOKUP: &str = "lookup";

/// The network a caller list belongs to: RadioID's NXDN list, else DMR.
fn net_of(list: &str) -> &'static str {
    if list == "nxdn.csv" { "nxdn" } else { "dmr" }
}

pub struct ListsDb {
    conn: Connection,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl ListsDb {
    /// Open (creating if needed) `lists.db` in `dir`.
    pub fn open(dir: &Path) -> Result<ListsDb, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let conn = Connection::open(dir.join(FILE)).map_err(|e| format!("{FILE}: {e}"))?;
        Self::init(conn)
    }

    /// An empty in-memory database (tests, simulated sessions).
    pub fn memory() -> ListsDb {
        Self::init(Connection::open_in_memory().expect("in-memory SQLite")).expect("lists schema")
    }

    fn init(conn: Connection) -> Result<ListsDb, String> {
        let e = |e: rusqlite::Error| format!("{FILE}: {e}");
        // WAL: the Update thread writes while the session reads.
        conn.pragma_update(None, "journal_mode", "WAL").map_err(e)?;
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(e)?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(e)?;
        if version != SCHEMA_VERSION {
            // Disposable: an unknown layout is dropped and rebuilt by Update.
            conn.execute_batch(
                "DROP TABLE IF EXISTS lists; DROP TABLE IF EXISTS callers;
                 DROP TABLE IF EXISTS talkgroups; DROP TABLE IF EXISTS daily;",
            )
            .map_err(e)?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS lists (
                 name TEXT PRIMARY KEY, body TEXT NOT NULL, rows INTEGER NOT NULL,
                 source TEXT NOT NULL, fetched_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS callers (
                 net TEXT NOT NULL, id INTEGER NOT NULL, call TEXT NOT NULL, name TEXT NOT NULL,
                 city TEXT NOT NULL, country TEXT NOT NULL, source TEXT NOT NULL,
                 PRIMARY KEY (net, id));
             CREATE INDEX IF NOT EXISTS callers_call ON callers(call COLLATE NOCASE);
             CREATE TABLE IF NOT EXISTS talkgroups (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS daily (name TEXT PRIMARY KEY, next INTEGER NOT NULL);",
        )
        .map_err(e)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(e)?;
        Ok(ListsDb { conn })
    }

    // ------------------------------------------------------------ host lists

    /// A host list's text; empty if it was never fetched.
    pub fn text(&self, name: &str) -> String {
        self.conn
            .query_row("SELECT body FROM lists WHERE name = ?1", [name], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Whether a list (or caller source, or the talkgroups) has been fetched.
    pub fn has(&self, name: &str) -> bool {
        self.fetched_at(name).is_some()
    }

    /// Unix time the list was last stored.
    pub fn fetched_at(&self, name: &str) -> Option<i64> {
        self.conn.query_row("SELECT fetched_at FROM lists WHERE name = ?1", [name], |r| r.get(0)).optional().ok().flatten()
    }

    /// Replace a list's text.
    pub fn put_text(&self, name: &str, body: &str, rows: usize, source: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO lists (name, body, rows, source, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(name) DO UPDATE SET body = ?2, rows = ?3, source = ?4, fetched_at = ?5",
                params![name, body, rows as i64, source, unix_now()],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }


    // ---------------------------------------------------------------- callers

    /// Replace every caller from `list` (e.g. `user.csv`) in one transaction.
    /// Callers looked up live are kept unless the list now has them.
    pub fn replace_callers(&mut self, list: &str, callers: &[Subscriber], source: &str) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM callers WHERE source = ?1", [list]).map_err(|e| e.to_string())?;
        {
            let mut ins = tx
                .prepare("INSERT OR REPLACE INTO callers (net, id, call, name, city, country, source) VALUES (?7, ?1, ?2, ?3, ?4, ?5, ?6)")
                .map_err(|e| e.to_string())?;
            let net = net_of(list);
            for s in callers {
                ins.execute(params![s.id, s.call, s.name, s.city, s.country, list, net]).map_err(|e| e.to_string())?;
            }
        }
        mark(&tx, list, callers.len(), source).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Store one caller from a live lookup (RadioID's DMR API).
    pub fn add_lookup(&self, s: &Subscriber) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO callers (net, id, call, name, city, country, source) VALUES ('dmr', ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(net, id) DO UPDATE SET call = ?2, name = ?3, city = ?4, country = ?5
                 WHERE source = ?6",
                params![s.id, s.call, s.name, s.city, s.country, SOURCE_LOOKUP],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// A DMR caller by ID (never an NXDN entry with the same number).
    pub fn caller(&self, id: u32) -> Option<Subscriber> {
        self.caller_on("dmr", id)
    }

    /// An NXDN caller by NXDN ID.
    pub fn nxdn_caller(&self, id: u32) -> Option<Subscriber> {
        self.caller_on("nxdn", id)
    }

    fn caller_on(&self, net: &str, id: u32) -> Option<Subscriber> {
        self.conn
            .query_row("SELECT id, call, name, city, country FROM callers WHERE net = ?1 AND id = ?2", params![net, id], row_subscriber)
            .optional()
            .ok()
            .flatten()
    }

    /// A caller by callsign (any case): the DMR entry with the lowest ID, else an NXDN one.
    pub fn caller_by_call(&self, call: &str) -> Option<Subscriber> {
        self.conn
            .query_row(
                "SELECT id, call, name, city, country FROM callers WHERE call = ?1 COLLATE NOCASE
                 ORDER BY net = 'dmr' DESC, id LIMIT 1",
                params![call],
                row_subscriber,
            )
            .optional()
            .ok()
            .flatten()
    }

    /// DMR callers whose callsign starts with `prefix`, by callsign then ID.
    pub fn callers_by_prefix(&self, prefix: &str, limit: usize) -> Vec<Subscriber> {
        let pattern = format!("{}%", prefix.replace(['%', '_'], ""));
        let Ok(mut q) = self.conn.prepare(
            "SELECT id, call, name, city, country FROM callers WHERE net = 'dmr' AND call LIKE ?1 COLLATE NOCASE
             ORDER BY call COLLATE NOCASE, id LIMIT ?2",
        ) else {
            return Vec::new();
        };
        q.query_map(params![pattern, limit as i64], row_subscriber).map(|r| r.flatten().collect()).unwrap_or_default()
    }

    pub fn caller_count(&self) -> usize {
        self.conn.query_row("SELECT COUNT(*) FROM callers", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
    }

    // ------------------------------------------------------------- talkgroups

    pub fn replace_talkgroups(&mut self, list: &str, tgs: &[Talkgroup], source: &str) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM talkgroups", []).map_err(|e| e.to_string())?;
        {
            let mut ins = tx.prepare("INSERT OR REPLACE INTO talkgroups (id, name) VALUES (?1, ?2)").map_err(|e| e.to_string())?;
            for t in tgs {
                ins.execute(params![t.id, t.name]).map_err(|e| e.to_string())?;
            }
        }
        mark(&tx, list, tgs.len(), source).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn talkgroups(&self) -> Vec<Talkgroup> {
        let Ok(mut q) = self.conn.prepare("SELECT id, name FROM talkgroups ORDER BY id") else { return Vec::new() };
        q.query_map([], |r| Ok(Talkgroup { id: r.get(0)?, name: r.get(1)? })).map(|r| r.flatten().collect()).unwrap_or_default()
    }

    // ------------------------------------------------------------------ daily

    /// When a once-a-day source may be fetched again (Unix seconds).
    pub fn daily_next(&self, name: &str) -> Option<u64> {
        self.conn
            .query_row("SELECT next FROM daily WHERE name = ?1", [name], |r| r.get::<_, i64>(0))
            .optional()
            .ok()
            .flatten()
            .map(|n| n as u64)
    }

    pub fn set_daily_next(&self, name: &str, next: u64) {
        let _ = self.conn.execute(
            "INSERT INTO daily (name, next) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET next = ?2",
            params![name, next as i64],
        );
    }
}

/// Record a fetch without text (caller databases, talkgroups): their rows
/// live in their own tables; `lists` keeps the source and time.
fn mark(conn: &Connection, name: &str, rows: usize, source: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO lists (name, body, rows, source, fetched_at) VALUES (?1, '', ?2, ?3, ?4)
         ON CONFLICT(name) DO UPDATE SET body = '', rows = ?2, source = ?3, fetched_at = ?4",
        params![name, rows as i64, source, unix_now()],
    )
    .map(|_| ())
}

fn row_subscriber(r: &rusqlite::Row) -> rusqlite::Result<Subscriber> {
    Ok(Subscriber { id: r.get(0)?, call: r.get(1)?, name: r.get(2)?, city: r.get(3)?, country: r.get(4)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(id: u32, call: &str) -> Subscriber {
        Subscriber { id, call: call.into(), name: "N".into(), city: "C".into(), country: "X".into() }
    }

    #[test]
    fn lists_round_trip_and_replace() {
        let db = ListsDb::memory();
        assert_eq!(db.text("YSFHosts.txt"), "");
        assert!(!db.has("YSFHosts.txt"));
        db.put_text("YSFHosts.txt", "a", 1, "src").unwrap();
        db.put_text("YSFHosts.txt", "b", 1, "src").unwrap();
        assert_eq!(db.text("YSFHosts.txt"), "b");
        assert!(db.has("YSFHosts.txt"));
    }

    #[test]
    fn callers_by_callsign_prefer_dmr_and_the_lowest_id() {
        let mut db = ListsDb::memory();
        db.replace_callers("nxdn.csv", &[sub(1, "JQ3AAL")], "n").unwrap();
        assert_eq!(db.caller_by_call("jq3aal").unwrap().id, 1, "NXDN when there is no DMR entry");
        db.replace_callers("user.csv", &[sub(4402002, "JQ3AAL"), sub(4402001, "JQ3AAL")], "u").unwrap();
        assert_eq!(db.caller_by_call("JQ3AAL").unwrap().id, 4402001);
        assert!(db.caller_by_call("JQ3AA").is_none(), "whole callsign only");
    }

    #[test]
    fn callers_replace_by_list_and_keep_lookups() {
        let mut db = ListsDb::memory();
        db.add_lookup(&sub(5, "N0LOOK")).unwrap();
        db.replace_callers("user.csv", &[sub(1, "N0AAA"), sub(2, "N0AAB"), sub(3, "N1ZZZ")], "u").unwrap();
        db.replace_callers("nxdn.csv", &[sub(9, "N0NX"), sub(2, "N0NXDN")], "n").unwrap();
        // NXDN IDs live apart from DMR IDs: the DMR parrot (9990) is not an NXDN user.
        assert_eq!(db.caller(2).unwrap().call, "N0AAB");
        assert_eq!(db.nxdn_caller(2).unwrap().call, "N0NXDN");
        assert!(db.caller(9).is_none() && db.nxdn_caller(9).is_some());
        assert_eq!(db.caller(5).unwrap().call, "N0LOOK");
        assert_eq!(db.callers_by_prefix("n0aa", 10).iter().map(|s| s.id).collect::<Vec<_>>(), [1, 2]);
        // A new edition replaces the old rows of that list only.
        db.replace_callers("user.csv", &[sub(1, "N0AAA")], "u").unwrap();
        assert!(db.caller(2).is_none());
        assert!(db.nxdn_caller(9).is_some() && db.caller(5).is_some());
        assert_eq!(db.caller_count(), 4);
        // A lookup never overwrites a listed caller.
        db.add_lookup(&sub(1, "WRONG")).unwrap();
        assert_eq!(db.caller(1).unwrap().call, "N0AAA");
        assert!(db.has("user.csv"));
    }

    #[test]
    fn talkgroups_and_daily() {
        let mut db = ListsDb::memory();
        db.replace_talkgroups("bm-talkgroups.json", &[Talkgroup { id: 91, name: "World".into() }], "bm").unwrap();
        assert_eq!(db.talkgroups().len(), 1);
        assert!(db.has("bm-talkgroups.json"));
        assert_eq!(db.daily_next("user.csv"), None);
        db.set_daily_next("user.csv", 123);
        assert_eq!(db.daily_next("user.csv"), Some(123));
    }

    #[test]
    fn file_is_created_and_reopened() {
        let dir = std::env::temp_dir().join(format!("reddv-listsdb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ListsDb::open(&dir).unwrap().put_text("x", "y", 1, "s").unwrap();
        assert_eq!(ListsDb::open(&dir).unwrap().text("x"), "y");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
