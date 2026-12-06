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

//! `calllog.db`: every call heard and sent, kept between sessions
//!. Lastheard's search and the Data manager's exports read it.
//!
//! One row per call. A row is written when the call starts and finished
//! (duration) when it goes quiet. The file is trimmed to a size or an age
//! limit, oldest calls first.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "calllog.db";
const SCHEMA_VERSION: i64 = 1;

/// One call as stored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallEntry {
    /// Row id (0 before it is stored).
    pub id: i64,
    /// `rx` (heard) or `tx` (sent).
    pub direction: String,
    /// Local wall-clock time, `YYYY-MM-DD HH:MM:SS`.
    pub local: String,
    /// The same moment in UTC, Unix milliseconds.
    pub utc_ms: i64,
    pub duration_ms: i64,
    /// Mode label (`DMR`, `D-STAR`, …).
    pub mode: String,
    pub call: String,
    pub name: String,
    pub city: String,
    pub country: String,
    /// DMR/NXDN/P25 ID when there is one.
    pub radio_id: Option<u32>,
    /// Talkgroup, private ID or reflector as Lastheard shows it.
    pub destination: String,
    /// The path in words (`DMR TG 91 World-wide`, `D-STAR REF001 C`).
    pub path: String,
    /// DMR time slot, 0 for other modes.
    pub slot: u8,
    /// Heard but not played (muted, held, another call had the speaker).
    pub played: bool,
    /// Route to reply on, as JSON ([`crate::session::Route`]).
    pub route: Option<String>,
}

/// How the log is trimmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// Keep the file's used space under this many bytes.
    Bytes(u64),
    /// Drop calls older than this many days.
    Days(u32),
}

pub struct CallLog {
    conn: Connection,
}

impl CallLog {
    pub fn open(dir: &Path) -> Result<CallLog, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Self::init(Connection::open(dir.join(FILE)).map_err(|e| format!("{FILE}: {e}"))?)
    }

    pub fn memory() -> CallLog {
        Self::init(Connection::open_in_memory().expect("in-memory SQLite")).expect("call log schema")
    }

    fn init(conn: Connection) -> Result<CallLog, String> {
        let e = |e: rusqlite::Error| format!("{FILE}: {e}");
        conn.pragma_update(None, "journal_mode", "WAL").map_err(e)?;
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(e)?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(e)?;
        if version != 0 && version != SCHEMA_VERSION {
            return Err(format!("{FILE} was written by a newer RedDV (layout {version})."));
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS calls (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 direction TEXT NOT NULL, local TEXT NOT NULL, utc_ms INTEGER NOT NULL,
                 duration_ms INTEGER NOT NULL DEFAULT 0, mode TEXT NOT NULL,
                 call TEXT NOT NULL, name TEXT NOT NULL, city TEXT NOT NULL, country TEXT NOT NULL,
                 radio_id INTEGER, destination TEXT NOT NULL, path TEXT NOT NULL,
                 slot INTEGER NOT NULL, played INTEGER NOT NULL, route TEXT);
             CREATE INDEX IF NOT EXISTS calls_utc ON calls(utc_ms);
             CREATE INDEX IF NOT EXISTS calls_call ON calls(call COLLATE NOCASE);",
        )
        .map_err(e)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(e)?;
        Ok(CallLog { conn })
    }

    /// Store a call; returns its id.
    pub fn insert(&self, c: &CallEntry) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO calls (direction, local, utc_ms, duration_ms, mode, call, name, city, country,
                                    radio_id, destination, path, slot, played, route)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    c.direction, c.local, c.utc_ms, c.duration_ms, c.mode, c.call, c.name, c.city, c.country,
                    c.radio_id, c.destination, c.path, c.slot, c.played, c.route
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_duration(&self, id: i64, ms: i64) {
        let _ = self.conn.execute("UPDATE calls SET duration_ms = ?2 WHERE id = ?1", params![id, ms]);
    }

    pub fn set_played(&self, id: i64) {
        let _ = self.conn.execute("UPDATE calls SET played = 1 WHERE id = ?1", [id]);
    }

    /// A caller shown by number until a lookup named it: fill in every row.
    pub fn name_caller(&self, number: &str, call: &str, name: &str, city: &str, country: &str) {
        let _ = self.conn.execute(
            "UPDATE calls SET call = ?2, name = ?3, city = ?4, country = ?5 WHERE call = ?1",
            params![number, call, name, city, country],
        );
    }

    pub fn get(&self, id: i64) -> Option<CallEntry> {
        self.conn.query_row(&format!("SELECT {COLUMNS} FROM calls WHERE id = ?1"), [id], row_entry).optional().ok().flatten()
    }

    /// Newest first. Every word of `query` must match the callsign, name,
    /// mode, destination or path (case-insensitive substring).
    pub fn search(&self, query: &str, limit: usize) -> Vec<CallEntry> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(|w| format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")))
            .collect();
        let mut sql = format!("SELECT {COLUMNS} FROM calls");
        for (i, _) in words.iter().enumerate() {
            sql += if i == 0 { " WHERE " } else { " AND " };
            let p = i + 1;
            sql += &format!(
                "(call LIKE ?{p} ESCAPE '\\' OR name LIKE ?{p} ESCAPE '\\' OR mode LIKE ?{p} ESCAPE '\\'
                  OR destination LIKE ?{p} ESCAPE '\\' OR path LIKE ?{p} ESCAPE '\\')"
            );
        }
        sql += &format!(" ORDER BY id DESC LIMIT {limit}");
        let Ok(mut q) = self.conn.prepare(&sql) else { return Vec::new() };
        q.query_map(rusqlite::params_from_iter(words.iter()), row_entry).map(|r| r.flatten().collect()).unwrap_or_default()
    }

    pub fn count(&self) -> usize {
        self.conn.query_row("SELECT COUNT(*) FROM calls", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
    }

    /// Bytes in use (pages holding data, not free pages awaiting reuse).
    pub fn used_bytes(&self) -> u64 {
        let q = |p: &str| self.conn.pragma_query_value(None, p, |r| r.get::<_, i64>(0)).unwrap_or(0);
        ((q("page_count") - q("freelist_count")).max(0) * q("page_size")) as u64
    }

    /// Trim the oldest calls to the limit; returns how many were removed.
    /// Freed space is reused by new calls, so the file stops growing.
    pub fn enforce(&self, limit: Limit, now_utc_ms: i64) -> usize {
        match limit {
            Limit::Days(d) => {
                let cutoff = now_utc_ms - d as i64 * 86_400_000;
                self.conn.execute("DELETE FROM calls WHERE utc_ms < ?1", [cutoff]).unwrap_or(0)
            }
            Limit::Bytes(max) => {
                let mut removed = 0;
                while self.used_bytes() > max {
                    // A twentieth of the rows at a time (at least 100).
                    let n = (self.count() / 20).max(100);
                    let gone = self
                        .conn
                        .execute("DELETE FROM calls WHERE id IN (SELECT id FROM calls ORDER BY id LIMIT ?1)", [n as i64])
                        .unwrap_or(0);
                    if gone == 0 {
                        break;
                    }
                    removed += gone;
                }
                removed
            }
        }
    }

    /// Delete every call and give the space back.
    pub fn clear(&self) -> Result<(), String> {
        self.conn.execute_batch("DELETE FROM calls; VACUUM;").map_err(|e| e.to_string())
    }
}

/// A Data manager view of the log.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Filter {
    /// Words that must each match the callsign, name, mode, destination or path.
    pub text: String,
    /// First and last local date to include, `YYYY-MM-DD` (empty: no limit).
    pub from: String,
    pub to: String,
    /// Mode label (`DMR`, `D-STAR`, …); empty: every mode.
    pub mode: String,
    /// `rx`, `tx` or empty for both.
    pub direction: String,
}

impl Filter {
    fn sql(&self) -> (String, Vec<String>) {
        let mut parts: Vec<String> = Vec::new();
        let mut args: Vec<String> = Vec::new();
        for w in self.text.split_whitespace() {
            args.push(format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
            let p = args.len();
            parts.push(format!(
                "(call LIKE ?{p} ESCAPE '\\' OR name LIKE ?{p} ESCAPE '\\' OR mode LIKE ?{p} ESCAPE '\\'
                  OR destination LIKE ?{p} ESCAPE '\\' OR path LIKE ?{p} ESCAPE '\\')"
            ));
        }
        let mut eq = |cond: &str, v: &str| {
            if !v.trim().is_empty() {
                args.push(v.trim().to_owned());
                parts.push(cond.replace('?', &format!("?{}", args.len())));
            }
        };
        eq("substr(local, 1, 10) >= ?", &self.from);
        eq("substr(local, 1, 10) <= ?", &self.to);
        eq("mode = ?", &self.mode);
        eq("direction = ?", &self.direction);
        let w = if parts.is_empty() { String::new() } else { format!(" WHERE {}", parts.join(" AND ")) };
        (w, args)
    }
}

impl CallLog {
    /// Newest first, `limit` rows from `offset`.
    pub fn query(&self, f: &Filter, offset: usize, limit: usize) -> Vec<CallEntry> {
        let (w, args) = f.sql();
        let sql = format!("SELECT {COLUMNS} FROM calls{w} ORDER BY id DESC LIMIT {limit} OFFSET {offset}");
        let Ok(mut q) = self.conn.prepare(&sql) else { return Vec::new() };
        q.query_map(rusqlite::params_from_iter(args.iter()), row_entry).map(|r| r.flatten().collect()).unwrap_or_default()
    }

    pub fn count_matching(&self, f: &Filter) -> usize {
        let (w, args) = f.sql();
        self.conn
            .query_row(&format!("SELECT COUNT(*) FROM calls{w}"), rusqlite::params_from_iter(args.iter()), |r| r.get::<_, i64>(0))
            .unwrap_or(0) as usize
    }

    /// Every matching call, oldest first (exports).
    pub fn all_matching(&self, f: &Filter) -> Vec<CallEntry> {
        let mut v = self.query(f, 0, usize::MAX >> 1);
        v.reverse();
        v
    }

    /// These calls, oldest first.
    pub fn by_ids(&self, ids: &[i64]) -> Vec<CallEntry> {
        let mut v: Vec<CallEntry> = ids.iter().filter_map(|&id| self.get(id)).collect();
        v.sort_by_key(|c| c.id);
        v
    }

    pub fn delete(&self, ids: &[i64]) -> Result<usize, String> {
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut n = 0;
        for id in ids {
            n += tx.execute("DELETE FROM calls WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(n)
    }

    /// Heard calls among `rows` on a path we also transmitted on within
    /// [`CONTACT_WINDOW_MS`] of the call (before it started or after our
    /// transmission ended): the likely contacts for an ADIF export.
    pub fn likely_contacts(&self, rows: &[CallEntry]) -> Vec<CallEntry> {
        let heard: Vec<&CallEntry> = rows.iter().filter(|c| c.direction == "rx").collect();
        let (Some(lo), Some(hi)) = (heard.iter().map(|c| c.utc_ms).min(), heard.iter().map(|c| c.utc_ms + c.duration_ms).max()) else {
            return Vec::new();
        };
        let Ok(mut q) = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM calls WHERE direction = 'tx' AND utc_ms + duration_ms >= ?1 AND utc_ms <= ?2"
        )) else {
            return Vec::new();
        };
        let sent: Vec<CallEntry> =
            q.query_map([lo - CONTACT_WINDOW_MS, hi + CONTACT_WINDOW_MS], row_entry).map(|r| r.flatten().collect()).unwrap_or_default();
        heard
            .into_iter()
            .filter(|c| {
                sent.iter().any(|t| {
                    t.mode == c.mode
                        && t.path == c.path
                        && c.utc_ms + c.duration_ms >= t.utc_ms - CONTACT_WINDOW_MS
                        && c.utc_ms <= t.utc_ms + t.duration_ms + CONTACT_WINDOW_MS
                })
            })
            .cloned()
            .collect()
    }
}

/// How close our transmission must be to a heard call for a likely contact.
pub const CONTACT_WINDOW_MS: i64 = 10 * 60_000;

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

fn utc(ms: i64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

/// CSV with a header row, one line per call.
pub fn to_csv(rows: &[CallEntry]) -> String {
    let mut out = String::from("Local time,UTC,Direction,Callsign,Name,City,Country,Radio ID,Mode,Destination,Path,Slot,Duration (s),Played\r\n");
    for c in rows {
        let cols = [
            c.local.clone(),
            utc(c.utc_ms).format("%Y-%m-%d %H:%M:%S").to_string(),
            if c.direction == "tx" { "sent".into() } else { "heard".into() },
            c.call.clone(),
            c.name.clone(),
            c.city.clone(),
            c.country.clone(),
            c.radio_id.map(|i| i.to_string()).unwrap_or_default(),
            c.mode.clone(),
            c.destination.clone(),
            c.path.clone(),
            if c.slot > 0 { c.slot.to_string() } else { String::new() },
            format!("{:.1}", c.duration_ms as f64 / 1000.0),
            if c.played { "yes".into() } else { "no".into() },
        ];
        out += &cols.iter().map(|v| csv_field(v)).collect::<Vec<_>>().join(",");
        out += "\r\n";
    }
    out
}

/// ADIF band for a frequency in Hz (amateur VHF/UHF/HF allocations).
pub fn band_of(hz: u64) -> Option<&'static str> {
    let mhz = hz as f64 / 1e6;
    [
        (1.8, 2.0, "160m"), (3.5, 4.0, "80m"), (7.0, 7.3, "40m"), (14.0, 14.35, "20m"), (21.0, 21.45, "15m"),
        (28.0, 29.7, "10m"), (50.0, 54.0, "6m"), (144.0, 148.0, "2m"), (219.0, 225.0, "1.25m"),
        (420.0, 450.0, "70cm"), (902.0, 928.0, "33cm"), (1240.0, 1300.0, "23cm"),
    ]
    .into_iter()
    .find(|(lo, hi, _)| mhz >= *lo && mhz <= *hi)
    .map(|(_, _, b)| b)
}

fn adif_field(name: &str, value: &str) -> String {
    // ADI is ASCII: other characters become '?'.
    let v: String = value.chars().map(|c| if c.is_ascii() && !c.is_ascii_control() { c } else { '?' }).collect();
    if v.is_empty() {
        String::new()
    } else {
        format!("<{name}:{}>{v} ", v.len())
    }
}

/// ADIF (ADI) for heard calls: MODE DIGITALVOICE with the SUBMODE ADIF
/// defines (DMR, DSTAR, C4FM, M17; NXDN and P25 go in the comment), FREQ and
/// BAND from the hotspot frequency, the path as the comment.
pub fn to_adif(rows: &[CallEntry], station_call: &str, freq_hz: u64, version: &str) -> String {
    let mut out = format!(
        "ADIF export from RedDV\r\n{}{}{}{}<EOH>\r\n",
        adif_field("ADIF_VER", "3.1.4"),
        adif_field("PROGRAMID", "RedDV"),
        adif_field("PROGRAMVERSION", version),
        adif_field("CREATED_TIMESTAMP", &chrono::Utc::now().format("%Y%m%d %H%M%S").to_string()),
    );
    let band = band_of(freq_hz);
    for c in rows.iter().filter(|c| c.direction == "rx") {
        let on = utc(c.utc_ms);
        let off = utc(c.utc_ms + c.duration_ms);
        let submode = match c.mode.as_str() {
            "DMR" => "DMR",
            "D-STAR" => "DSTAR",
            "Fusion" => "C4FM",
            "M17" => "M17",
            _ => "",
        };
        let mut comment = c.path.clone();
        if submode.is_empty() {
            comment = format!("{} {}", c.mode, comment).trim().to_owned();
        }
        let mut r = String::new();
        r += &adif_field("CALL", &c.call);
        r += &adif_field("QSO_DATE", &on.format("%Y%m%d").to_string());
        r += &adif_field("TIME_ON", &on.format("%H%M%S").to_string());
        r += &adif_field("QSO_DATE_OFF", &off.format("%Y%m%d").to_string());
        r += &adif_field("TIME_OFF", &off.format("%H%M%S").to_string());
        r += &adif_field("MODE", "DIGITALVOICE");
        r += &adif_field("SUBMODE", submode);
        if freq_hz > 0 {
            r += &adif_field("FREQ", &format!("{:.6}", freq_hz as f64 / 1e6));
        }
        r += &adif_field("BAND", band.unwrap_or(""));
        r += &adif_field("NAME", &c.name);
        r += &adif_field("QTH", &c.city);
        r += &adif_field("STATION_CALLSIGN", station_call);
        r += &adif_field("COMMENT", &comment);
        out += r.trim_end();
        out += " <EOR>\r\n";
    }
    out
}

const COLUMNS: &str = "id, direction, local, utc_ms, duration_ms, mode, call, name, city, country, radio_id, destination, path, slot, played, route";

fn row_entry(r: &rusqlite::Row) -> rusqlite::Result<CallEntry> {
    Ok(CallEntry {
        id: r.get(0)?,
        direction: r.get(1)?,
        local: r.get(2)?,
        utc_ms: r.get(3)?,
        duration_ms: r.get(4)?,
        mode: r.get(5)?,
        call: r.get(6)?,
        name: r.get(7)?,
        city: r.get(8)?,
        country: r.get(9)?,
        radio_id: r.get(10)?,
        destination: r.get(11)?,
        path: r.get(12)?,
        slot: r.get(13)?,
        played: r.get(14)?,
        route: r.get(15)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(n: i64, mode: &str, call: &str, name: &str, path: &str) -> CallEntry {
        CallEntry {
            direction: "rx".into(),
            local: format!("2026-11-28 10:00:{:02}", n % 60),
            utc_ms: 1_000_000 + n * 1_000,
            mode: mode.into(),
            call: call.into(),
            name: name.into(),
            path: path.into(),
            played: true,
            ..Default::default()
        }
    }

    #[test]
    fn insert_update_and_search() {
        let log = CallLog::memory();
        let a = log.insert(&call(1, "DMR", "VK2ABC", "Alex", "DMR TG 505 Australia")).unwrap();
        log.insert(&call(2, "D-STAR", "N0TEST", "Avery", "D-STAR REF001 C")).unwrap();
        let c = log.insert(&call(3, "DMR", "3109901", "", "DMR TG 91 World-wide")).unwrap();
        log.set_duration(a, 4_200);
        log.set_played(c);
        assert_eq!(log.get(a).unwrap().duration_ms, 4_200);
        // Newest first; every word must match something.
        assert_eq!(log.search("", 10).iter().map(|e| e.id).collect::<Vec<_>>(), [c, 2, a]);
        assert_eq!(log.search("australia", 10).len(), 1);
        assert_eq!(log.search("dmr vk2", 10).iter().map(|e| e.id).collect::<Vec<_>>(), [a]);
        assert_eq!(log.search("ref001", 10)[0].call, "N0TEST");
        assert!(log.search("50%", 10).is_empty(), "% is literal");
        // A looked-up caller is named on every row.
        log.name_caller("3109901", "N0SIM", "Casey", "Loopback", "US");
        assert_eq!(log.get(c).unwrap().call, "N0SIM");
        assert_eq!(log.search("casey", 10).len(), 1);
    }

    #[test]
    fn trims_by_age_and_by_size_oldest_first() {
        let log = CallLog::memory();
        for n in 0..3_000 {
            log.insert(&call(n, "DMR", &format!("VK2{n:04}"), "Some Name Here", "DMR TG 505 Australia")).unwrap();
        }
        // Age: everything older than 1 day before the last call.
        let newest = 1_000_000 + 2_999 * 1_000;
        // The cut-off is call 1499's time: calls 0..1499 go.
        assert_eq!(log.enforce(Limit::Days(1), newest + 86_400_000 - 1_500_000), 1_499);
        assert_eq!(log.count(), 1_501);
        // Size: under the limit, keeping the newest.
        let before = log.used_bytes();
        let removed = log.enforce(Limit::Bytes(before / 2), 0);
        assert!(removed > 0 && log.used_bytes() <= before / 2);
        assert_eq!(log.search("", 1)[0].call, "VK22999");
        log.clear().unwrap();
        assert_eq!(log.count(), 0);
    }

    #[test]
    fn filters_likely_contacts_and_exports() {
        let log = CallLog::memory();
        let mut a = call(0, "DMR", "VK2ABC", "Alex, Jr", "DMR TG 505 Australia");
        a.local = "2026-11-27 23:00:00".into();
        a.utc_ms = 1_764_284_400_000; // 2025-11-27 23:00 UTC
        a.duration_ms = 5_000;
        a.city = "Sydney".into();
        let a_id = log.insert(&a).unwrap();
        // We answered on the same path 2 minutes later.
        let t = CallEntry { direction: "tx".into(), utc_ms: a.utc_ms + 120_000, duration_ms: 4_000, local: "2026-11-27 23:02:00".into(), ..a.clone() };
        log.insert(&t).unwrap();
        // Heard on another talkgroup: not a contact.
        let mut b = a.clone();
        b.call = "VK3XYZ".into();
        b.path = "DMR TG 91 World-wide".into();
        b.local = "2026-11-28 00:10:00".into();
        log.insert(&b).unwrap();
        let day = |d: &str| Filter { from: d.into(), to: d.into(), ..Default::default() };
        assert_eq!(log.count_matching(&day("2026-11-27")), 2);
        assert_eq!(log.count_matching(&Filter { direction: "rx".into(), ..Default::default() }), 2);
        assert_eq!(log.count_matching(&Filter { text: "jr".into(), mode: "DMR".into(), ..Default::default() }), 3);
        assert_eq!(log.query(&Filter::default(), 1, 1).len(), 1);
        let all = log.all_matching(&Filter::default());
        assert_eq!(all.first().map(|c| c.id), Some(a_id), "oldest first");
        let likely = log.likely_contacts(&all);
        assert_eq!(likely.iter().map(|c| c.call.as_str()).collect::<Vec<_>>(), ["VK2ABC"]);
        // CSV quotes fields with commas.
        let csv = to_csv(&likely);
        assert!(csv.lines().nth(1).unwrap().contains("\"Alex, Jr\""), "{csv}");
        // ADIF: DMR submode, 70cm from 434.3 MHz, UTC date and time.
        let adif = to_adif(&likely, "VK2XYZ", 434_300_000, "0.1.0");
        assert!(adif.contains("<CALL:6>VK2ABC"), "{adif}");
        assert!(adif.contains("<MODE:12>DIGITALVOICE <SUBMODE:3>DMR"), "{adif}");
        assert!(adif.contains("<FREQ:10>434.300000 <BAND:4>70cm"), "{adif}");
        assert!(adif.contains("<QSO_DATE:8>20251127 <TIME_ON:6>230000"), "{adif}");
        assert!(adif.contains("<COMMENT:20>DMR TG 505 Australia <EOR>"), "{adif}");
        assert_eq!(adif.matches("<EOR>").count(), 1);
        assert_eq!(band_of(146_500_000), Some("2m"));
        assert_eq!(log.delete(&[a_id]).unwrap(), 1);
        assert_eq!(log.count(), 2);
    }

    #[test]
    fn file_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("reddv-calllog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CallLog::open(&dir).unwrap().insert(&call(1, "M17", "N0M17", "", "M17 M17-002 C")).unwrap();
        assert_eq!(CallLog::open(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
