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

//! The Update menu: host lists, the caller database and talkgroup names.
//!
//! RedDV ships with no lists. They are downloaded on first run and whenever
//! the operator picks an Update item. Each item fetches one source, converts
//! it to the layout RedDV's readers expect and stores it in `lists.db`
//! ([`crate::lists_db`]) in one transaction, only after a good conversion,
//! so a failed download keeps the previous copy. An error on one item is
//! recorded and the batch carries on with the next.
//!
//! **Sources:** the RedDV list service
//! ([`crate::lists`]) for YSF, NXDN, P25, M17, URF, XLX, Vexillum and the DMR
//! networks (the `RedDV lists` group: signed, for official builds with a
//! callsign set; other builds make the same lists from their public sources,
//! [`crate::selfbuild`]); Pi-Star's D-STAR REF/DCS/XRF hosts and FCS rooms;
//! RadioID's caller exports; the BrandMeister API; FreeDMR's server list;
//! AllStarLink's node lists.
//!
//! **Development cache:** while RedDV is in development a copy of every source
//! sits in a local folder so iterating does not download the lists again and
//! again. [`UpdateSource::resolve`] picks it up from `[REDDV] updateSource`,
//! the `REDDV_UPDATE_CACHE` environment variable, or a `download-cache`
//! folder next to the executable. Remove the folder for public builds.

use crate::lists_db::ListsDb;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};


/// One Update menu entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Group {
    DStar,
    Callers,
    Dmr,
    Fusion,
    /// AllStarLink's node list and node database.
    Allstar,
    /// The RedDV list service: signed lists, official builds only.
    Lists,
}

impl Group {
    /// In download order. The BrandMeister and FreeDMR masters (a few kB)
    /// come before the call database (RadioID, 17 MB plus the import): on
    /// the first start the setup wizard's master picker waits for them.
    pub const ALL: [Group; 6] = [Group::Lists, Group::Dmr, Group::DStar, Group::Callers, Group::Fusion, Group::Allstar];

    pub fn label(self) -> &'static str {
        match self {
            Group::DStar => "D-STAR REF, DCS and XRF hosts",
            Group::Callers => "Call database",
            Group::Dmr => "BrandMeister and FreeDMR masters",
            Group::Fusion => "Fusion FCS rooms",
            Group::Allstar => "AllStarLink nodes",
            Group::Lists => "RedDV lists",
        }
    }

    pub fn items(self) -> Vec<&'static Item> {
        ITEMS.iter().filter(|i| i.group == self).collect()
    }
}

/// How a downloaded source becomes the destination file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Convert {
    /// Already in the layout RedDV reads.
    Raw,
    /// Pi-Star `FCS_Hosts.txt` (rooms) → one `FCSnnn,host` row per server.
    FcsMasters,
    /// A RedDV list service file, checked against the signed manifest
    /// ([`crate::lists::sync`]) and stored as received.
    Signed,
}

#[derive(Debug)]
pub struct Item {
    pub group: Group,
    /// The list's name in `lists.db`.
    pub file: &'static str,
    pub url: &'static str,
    /// Path of the same source inside the development cache.
    pub cache: &'static str,
    pub convert: Convert,
    /// Published once a day (RadioID): fetched at most once per publication.
    pub daily: bool,
}

macro_rules! signed {
    ($file:expr) => {
        Item { group: Group::Lists, file: $file, url: concat!("https://reddv.harveylabs.net/lists/v1/", $file), cache: concat!("reddv-lists/v1/", $file), convert: Convert::Signed, daily: false }
    };
}

macro_rules! pistar {
    ($g:expr, $file:expr, $src:expr, $conv:expr) => {
        Item { group: $g, file: $file, url: concat!("https://www.pistar.uk/downloads/", $src), cache: concat!("pistar/", $src), convert: $conv, daily: false }
    };
}

/// Files in processing order, grouped by menu entry.
pub static ITEMS: &[Item] = &[
    // The RedDV list service (FORMAT.md version 1).
    signed!("ysf.json"),
    signed!("nxdn.json"),
    signed!("p25.json"),
    signed!("m17.json"),
    signed!("urf.json"),
    signed!("xlx.json"),
    signed!("dmr-networks.json"),
    signed!("vex.json"),
    pistar!(Group::DStar, "DPlus_Hosts.txt", "DPlus_Hosts.txt", Convert::Raw),
    pistar!(Group::DStar, "DCS_Hosts.txt", "DCS_Hosts.txt", Convert::Raw),
    pistar!(Group::DStar, "DExtra_Hosts.txt", "DExtra_Hosts.txt", Convert::Raw),
    // RadioID's data access guide: the export runs daily at 05:00 UTC; fetch
    // around 06:00 UTC with a random delay of up to 15 minutes.
    Item {
        group: Group::Callers,
        file: "user.csv",
        url: "https://radioid.net/data/download/user.csv",
        cache: "radioid/user.csv",
        convert: Convert::Raw,
        daily: true,
    },
    Item {
        group: Group::Callers,
        file: "nxdn.csv",
        url: "https://radioid.net/data/download/nxdn.csv",
        cache: "radioid/nxdn.csv",
        convert: Convert::Raw,
        daily: true,
    },
    Item {
        group: Group::Callers,
        file: crate::bm_api::TALKGROUP_CACHE,
        url: "https://api.brandmeister.network/v2/talkgroup",
        cache: "brandmeister/talkgroup.json",
        convert: Convert::Raw,
        daily: false,
    },
    Item { group: Group::Dmr, file: "BMhosts.txt", url: "https://api.brandmeister.network/v2/master", cache: "brandmeister/master.json", convert: Convert::Raw, daily: false },
    // FreeDMR's own list, already in the layout RedDV reads (`name,ID,host,password,port`).
    // Served over HTTP only.
    Item {
        group: Group::Dmr,
        file: "FreeDMR_Hosts.txt",
        url: "http://downloads.freedmr.uk/downloads/FreeDMR_Hosts.txt",
        cache: "freedmr/FreeDMR_Hosts.txt",
        convert: Convert::Raw,
        daily: false,
    },
    pistar!(Group::Fusion, "fcs_masters.txt", "FCS_Hosts.txt", Convert::FcsMasters),
    // AllStarLink publishes both itself, cached 5 and 15 minutes; RedDV
    // fetches them only when the operator asks.
    Item { group: Group::Allstar, file: crate::asl::NODES_FILE, url: crate::asl::NODES_URL, cache: "allstarlink/gennodes.txt", convert: Convert::Raw, daily: false },
    Item { group: Group::Allstar, file: crate::asl::INFO_FILE, url: crate::asl::INFO_URL, cache: "allstarlink/allmondb.txt", convert: Convert::Raw, daily: false },
];

/// Where Update reads from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateSource {
    Online,
    /// Development cache folder (see the module note).
    Cache(PathBuf),
}

impl UpdateSource {
    /// `setting` is `[REDDV] updateSource`; `exe_dir` is the executable's folder.
    pub fn resolve(setting: &str, exe_dir: Option<&Path>) -> UpdateSource {
        let s = setting.trim();
        if !s.is_empty() {
            return UpdateSource::Cache(PathBuf::from(s));
        }
        if let Some(env) = std::env::var_os("REDDV_UPDATE_CACHE").filter(|v| !v.is_empty()) {
            return UpdateSource::Cache(PathBuf::from(env));
        }
        match exe_dir.map(|d| d.join("download-cache")).filter(|d| d.is_dir()) {
            Some(d) => UpdateSource::Cache(d),
            None => UpdateSource::Online,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            UpdateSource::Online => "online".into(),
            UpdateSource::Cache(p) => format!(
                "the development cache in {}, not the internet (remove that folder to update online; RedDV lists still come online)",
                p.display()
            ),
        }
    }

    fn fetch(&self, item: &Item) -> Result<Vec<u8>, String> {
        match self {
            UpdateSource::Cache(dir) => {
                let p = dir.join(item.cache);
                std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
            }
            UpdateSource::Online => {
                let agent = ureq::AgentBuilder::new()
                    .timeout_connect(std::time::Duration::from_secs(15))
                    .timeout(std::time::Duration::from_secs(300))
                    .user_agent(crate::USER_AGENT)
                    .build();
                let resp = agent.get(item.url).call().map_err(|e| e.to_string())?;
                let mut body = Vec::new();
                std::io::Read::read_to_end(&mut resp.into_reader(), &mut body).map_err(|e| e.to_string())?;
                Ok(body)
            }
        }
    }
}

// ------------------------------------------------------------- converters

fn data_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
}



fn header(source: &str) -> String {
    format!("# Converted by RedDV from {source}\n")
}

/// Convert a downloaded source. Returns the destination text and its row
/// count; zero rows means the source was not in the expected layout.
pub fn convert(item: &Item, body: &[u8]) -> Result<(Vec<u8>, usize), String> {
    if item.convert == Convert::Raw {
        let rows = String::from_utf8_lossy(body);
        let n = if rows.trim_start().starts_with(['{', '[']) {
            match serde_json::from_slice::<serde_json::Value>(body) {
                Ok(serde_json::Value::Array(a)) => a.len(),
                Ok(serde_json::Value::Object(o)) => o.len(),
                _ => 0,
            }
        } else {
            data_lines(&rows).count()
        };
        return Ok((body.to_vec(), n));
    }
    let text = String::from_utf8_lossy(body);
    let mut out = header(item.url);
    let mut n = 0;
    let mut push = |line: String| {
        out.push_str(&line);
        out.push('\n');
        n += 1;
    };
    match item.convert {
        Convert::Raw => unreachable!(),
        Convert::Signed => return Err("Signed lists are checked by the list service sync.".into()),
        Convert::FcsMasters => {
            let mut seen = Vec::new();
            for l in data_lines(&text) {
                let key: String = l.chars().take(6).collect();
                if key.len() == 6 && key.starts_with("FCS") && key[3..].chars().all(|c| c.is_ascii_digit()) && !seen.contains(&key) {
                    seen.push(key);
                }
            }
            seen.sort();
            for k in seen {
                push(format!("{k},{}", crate::ysf::fcs_host(&k)));
            }
        }
    }
    Ok((out.into_bytes(), n))
}

// ------------------------------------------------------------------ batch

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "detail")]
pub enum Status {
    Waiting,
    Downloading,
    Done(String),
    Failed(String),
    /// Not fetched: the copy here is the latest one the source has published.
    Skipped(String),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub group: Group,
    pub file: &'static str,
    pub status: Status,
}

/// Progress of one batch, shown by the Update window.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub running: bool,
    pub title: String,
    pub source: String,
    pub rows: Vec<Row>,
    pub summary: String,
    /// Bumped at the end of every batch.
    pub finished: u64,
}

/// The lists a batch handles: every list of the groups, or with
/// `missing_only` just those not in `lists.db` yet (the first start).
pub fn batch_items(groups: &[Group], data_dir: &Path, missing_only: bool) -> Vec<&'static Item> {
    let db = if missing_only { ListsDb::open(data_dir).ok() } else { None };
    groups.iter().flat_map(|g| g.items()).filter(|i| db.as_ref().is_none_or(|d| !d.has(i.file))).collect()
}

impl Progress {
    pub fn start(groups: &[Group], source: &UpdateSource) -> Progress {
        Self::start_items(groups, &groups.iter().flat_map(|g| g.items()).collect::<Vec<_>>(), source)
    }

    pub fn start_items(groups: &[Group], items: &[&'static Item], source: &UpdateSource) -> Progress {
        Progress {
            running: true,
            title: if groups.len() == 1 { format!("Update {}", groups[0].label()) } else { "Downloading host lists and the call database".into() },
            source: source.describe(),
            rows: items.iter().map(|i| Row { group: i.group, file: i.file, status: Status::Waiting }).collect(),
            summary: String::new(),
            finished: 0,
        }
    }

    fn finish(&mut self) {
        let failed = self.rows.iter().filter(|r| matches!(r.status, Status::Failed(_))).count();
        self.running = false;
        self.finished += 1;
        let skipped = self.rows.iter().filter(|r| matches!(r.status, Status::Skipped(_))).count();
        let updated = self.rows.len() - failed - skipped;
        self.summary = match (failed, skipped) {
            (0, 0) => format!("All {} lists updated.", self.rows.len()),
            (0, _) => format!("{updated} lists updated; {skipped} not downloaded (see each row)."),
            _ => format!("{failed} of {} lists failed.", self.rows.len()),
        };
    }
}

/// Store a converted item in `lists.db`: the caller databases and the
/// talkgroups go to their own tables, host lists are kept as text.
/// Returns the number of entries stored.
fn store(db: &mut ListsDb, item: &Item, bytes: &[u8], rows: usize) -> Result<usize, String> {
    let text = String::from_utf8_lossy(bytes);
    if item.group == Group::Callers && item.file.ends_with(".csv") {
        let callers = crate::catalog::parse_subscribers(&text);
        if callers.is_empty() {
            return Err("No callers found; the source layout may have changed.".into());
        }
        db.replace_callers(item.file, &callers, item.url)?;
        return Ok(callers.len());
    }
    if item.file == crate::bm_api::TALKGROUP_CACHE {
        let tgs = crate::bm_api::parse_talkgroups(&text)?;
        db.replace_talkgroups(item.file, &tgs, item.url)?;
        return Ok(tgs.len());
    }
    db.put_text(item.file, &text, rows, item.url)?;
    Ok(rows)
}

/// Run the batch for `groups`, calling `report` after every status change.
/// Several destinations share a source; it is fetched once per batch.
/// `callsign` is the station callsign, sent to the RedDV list service.
pub fn run(groups: &[Group], source: &UpdateSource, data_dir: &Path, callsign: &str, report: impl FnMut(&Progress)) -> Progress {
    run_items(groups, &batch_items(groups, data_dir, false), source, data_dir, callsign, report)
}

/// The RedDV list service rows of a batch (see [`crate::lists`]).
fn run_signed(p: &mut Progress, items: &[&'static Item], source: &UpdateSource, db: &ListsDb, callsign: &str, report: &mut impl FnMut(&Progress)) {
    let rows: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i.convert == Convert::Signed).map(|(n, _)| n).collect();
    if rows.is_empty() {
        return;
    }
    let skip = |p: &mut Progress, why: &str| rows.iter().for_each(|&r| p.rows[r].status = Status::Skipped(why.into()));
    let files: Vec<&str> = rows.iter().map(|&r| items[r].file).collect();
    let token = crate::lists::build_token();
    let online = *source == UpdateSource::Online;
    // A development cache without the service's files (the test builds'
    // cache) still fetches these online: it is our own service.
    let source = match source {
        UpdateSource::Cache(dir) if !dir.join("reddv-lists/v1").is_dir() => &UpdateSource::Online,
        s => s,
    };
    let fetch: Box<crate::lists::Fetcher<'static>> = match (source, token) {
        (UpdateSource::Cache(dir), _) => {
            let dir = dir.join("reddv-lists/v1");
            Box::new(move |f| std::fs::read(dir.join(f)).map_err(|e| crate::lists::FetchError::Other(format!("{}: {e}", dir.join(f).display()))))
        }
        // Built without the service's token: the same lists from their public sources.
        (UpdateSource::Online, None) if online => return run_selfbuilt(p, &rows, items, db, callsign, "", report),
        (UpdateSource::Online, None) => {
            skip(p, "This copy of RedDV was not built with the RedDV list service key, and the development cache has no copy of these lists.");
            return report(p);
        }
        (UpdateSource::Online, Some(_)) if !crate::lists::valid_callsign(callsign) => {
            skip(p, "Set your callsign in Setup first: the RedDV list service needs it.");
            return report(p);
        }
        (UpdateSource::Online, Some(token)) => {
            let call = callsign.to_owned();
            Box::new(move |f| crate::lists::fetch_online(f, token, &call))
        }
    };
    rows.iter().for_each(|&r| p.rows[r].status = Status::Downloading);
    report(p);
    let accepted = crate::lists::sync(db, &files, crate::lists::KEYS, fetch.as_ref(), |i, s| {
        p.rows[rows[i]].status = s;
        report(p);
    });
    if !accepted {
        let note = " The RedDV list service no longer accepts this version of RedDV: install the latest RedDV.";
        run_selfbuilt(p, &rows, items, db, callsign, note, report);
    }
}

/// Build the RedDV lists from their public sources ([`crate::selfbuild`]):
/// each at most once a day, the reflector lists before `dmr-networks.json`
/// (whose long tail leaves out reflectors' DMR sides). `note` is added to
/// each row's status.
fn run_selfbuilt(p: &mut Progress, rows: &[usize], items: &[&'static Item], db: &ListsDb, callsign: &str, note: &str, report: &mut impl FnMut(&Progress)) {
    if !crate::lists::valid_callsign(callsign) {
        rows.iter().for_each(|&r| p.rows[r].status = Status::Skipped(format!("Set your callsign in Setup first: RedDV sends it to DVRef, as DVRef asks.{note}")));
        return report(p);
    }
    let get = |url: &str, headers: &[(&str, &str)]| -> Result<Vec<u8>, String> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(120))
            .user_agent(crate::USER_AGENT)
            .build();
        let mut req = agent.get(url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        match req.call() {
            Ok(r) => {
                let mut body = Vec::new();
                std::io::Read::read_to_end(&mut r.into_reader(), &mut body).map_err(|e| e.to_string())?;
                Ok(body)
            }
            Err(ureq::Error::Status(429, _)) => Err("The source is busy (rate limit); try again later.".into()),
            Err(e) => Err(e.to_string()),
        }
    };
    run_selfbuilt_with(p, rows, items, db, callsign, note, &get, None, report);
}

#[allow(clippy::too_many_arguments)]
fn run_selfbuilt_with(
    p: &mut Progress,
    rows: &[usize],
    items: &[&'static Item],
    db: &ListsDb,
    callsign: &str,
    note: &str,
    get: &crate::selfbuild::Get<'_>,
    wait: Option<Box<dyn Fn(u64) + '_>>,
    report: &mut impl FnMut(&Progress),
) {
    let mut b = crate::selfbuild::Builder::new(get, callsign);
    if let Some(w) = wait {
        b.wait = w;
    }
    let mut order: Vec<usize> = rows.to_vec();
    let rank = |f: &str| match f {
        "xlx.json" | "urf.json" | "vex.json" => 0,
        "dmr-networks.json" => 2,
        _ => 1,
    };
    order.sort_by_key(|&r| rank(items[r].file));
    let now = unix_now();
    for r in order {
        let file = items[r].file;
        let key = format!("selfbuild:{file}");
        if let Some(next) = db.daily_next(&key).filter(|&n| now < n && db.has(file)) {
            p.rows[r].status = Status::Skipped(format!("Built from public sources already today; again after {}.{note}", local_time(next)));
            report(p);
            continue;
        }
        p.rows[r].status = Status::Downloading;
        report(p);
        let (hosts, ids) = reflector_addresses(db);
        p.rows[r].status = match b.build(file, &hosts, &ids).and_then(|(text, n)| db.put_text(file, &text, n, crate::selfbuild::SOURCE).map(|_| n)) {
            Ok(n) => {
                db.set_daily_next(&key, now + 86_400);
                Status::Done(format!("{n} entries, built from public sources.{note}"))
            }
            Err(e) => Status::Failed(format!("{e}{note}")),
        };
        report(p);
    }
}

/// The hosts, IPv4 addresses and ids of the XLX, URF and VEX reflectors held.
fn reflector_addresses(db: &ListsDb) -> (std::collections::HashSet<String>, std::collections::HashSet<String>) {
    let (mut hosts, mut ids) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    for file in [crate::reflist::XLX, crate::reflist::URF] {
        for e in crate::reflist::entries(file, &db.text(file)) {
            hosts.insert(e.host.to_ascii_lowercase());
            hosts.extend(e.ipv4.clone());
            ids.insert(e.id.to_ascii_uppercase());
        }
    }
    for s in crate::vex::parse(&db.text(crate::vex::FILE)) {
        for i in s.instances.iter().filter(|i| i.mode == "DMR") {
            hosts.insert(i.host.to_ascii_lowercase());
            hosts.insert(i.ipv4.clone());
        }
    }
    hosts.remove("");
    (hosts, ids)
}

/// Run a batch over chosen files (see [`batch_items`]).
pub fn run_items(groups: &[Group], items: &[&'static Item], source: &UpdateSource, data_dir: &Path, callsign: &str, mut report: impl FnMut(&Progress)) -> Progress {
    let mut p = Progress::start_items(groups, items, source);
    report(&p);
    let mut db = match ListsDb::open(data_dir) {
        Ok(db) => db,
        Err(e) => {
            for r in &mut p.rows {
                r.status = Status::Failed(e.clone());
            }
            p.finish();
            report(&p);
            return p;
        }
    };
    run_signed(&mut p, items, source, &db, callsign, &mut report);
    let mut fetched: HashMap<&str, Result<Vec<u8>, String>> = HashMap::new();
    let now = unix_now();
    for (i, item) in items.iter().enumerate() {
        if item.convert == Convert::Signed {
            continue;
        }
        // Daily lists already fetched since their last publication are left alone,
        // so repeated Updates do not hammer the source. The cache is exempt.
        if item.daily && *source == UpdateSource::Online && db.has(item.file) {
            if let Some(next) = db.daily_next(item.file).filter(|&n| now < n) {
                p.rows[i].status = Status::Skipped(format!("Up to date. RadioID publishes once a day; available again after {}.", local_time(next)));
                report(&p);
                continue;
            }
        }
        p.rows[i].status = Status::Downloading;
        report(&p);
        let body = fetched.entry(item.url).or_insert_with(|| source.fetch(item)).clone();
        p.rows[i].status = match body.and_then(|b| convert(item, &b)) {
            Ok((_, 0)) => Status::Failed("No entries found; the source layout may have changed. The previous copy was kept.".into()),
            Ok((bytes, n)) => match store(&mut db, item, &bytes, n) {
                Ok(n) => {
                    if item.daily {
                        db.set_daily_next(item.file, next_daily_after(now, jitter_secs()));
                    }
                    Status::Done(format!("{n} entries"))
                }
                Err(e) => Status::Failed(format!("{e} The previous copy was kept.")),
            },
            Err(e) => Status::Failed(e),
        };
        report(&p);
    }
    p.finish();
    report(&p);
    p
}

// ------------------------------------------------------------ daily sources

/// The hour (UTC) after which a daily source has a new edition: RadioID
/// exports at 05:00 UTC and asks clients to fetch around 06:00 UTC.
pub const DAILY_HOUR_UTC: u64 = 6;
/// Up to this many seconds of random delay after [`DAILY_HOUR_UTC`].
pub const DAILY_JITTER_SECS: u64 = 15 * 60;

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A random delay of up to [`DAILY_JITTER_SECS`], so clients spread out.
fn jitter_secs() -> u64 {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) as u64;
    (n ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9)) % (DAILY_JITTER_SECS + 1)
}

/// The first `DAILY_HOUR_UTC`:00 UTC strictly after `t`, plus `jitter` seconds.
pub fn next_daily_after(t: u64, jitter: u64) -> u64 {
    let day = 86_400;
    let today = t - t % day + DAILY_HOUR_UTC * 3_600;
    let next = if today > t { today } else { today + day };
    next + jitter
}

/// Daily files that would be skipped now, with the local time they can be
/// fetched again, for the Update confirmation. Only applies to downloads
/// from the source itself.
pub fn daily_waits(data_dir: &Path, source: &UpdateSource) -> Vec<(String, String)> {
    if *source != UpdateSource::Online {
        return Vec::new();
    }
    let Ok(db) = ListsDb::open(data_dir) else { return Vec::new() };
    let now = unix_now();
    ITEMS
        .iter()
        .filter(|i| i.daily && db.has(i.file))
        .filter_map(|i| {
            let n = db.daily_next(i.file).filter(|&n| now < n)?;
            Some((i.file.to_owned(), local_time(n)))
        })
        .collect()
}

fn local_time(t: u64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(t as i64, 0).single() {
        Some(l) if l.date_naive() == chrono::Local::now().date_naive() => l.format("%-I:%M %p today").to_string(),
        Some(l) => l.format("%-I:%M %p on %a %-d %b").to_string(),
        None => "the next daily update".into(),
    }
}

/// The caller lists' age in whole days (the older of `user.csv` and
/// `nxdn.csv`), if they have been fetched.
pub fn caller_list_age_days(data_dir: &Path) -> Option<u64> {
    let db = ListsDb::open(data_dir).ok()?;
    let now = unix_now() as i64;
    ITEMS.iter().filter(|i| i.daily).filter_map(|i| db.fetched_at(i.file)).map(|t| (now - t).max(0) as u64 / 86_400).max()
}

/// At this age RedDV offers to update the caller lists when it starts.
pub const CALLER_LIST_STALE_DAYS: u64 = 30;

/// Groups with at least one list not in `lists.db` yet: the first-run
/// download fetches these.
pub fn missing(data_dir: &Path) -> Vec<Group> {
    // AllStarLink's lists are large and only for its users: not on first run.
    let first_run = Group::ALL.into_iter().filter(|g| *g != Group::Allstar);
    let Ok(db) = ListsDb::open(data_dir) else { return first_run.collect() };
    first_run.filter(|g| g.items().iter().any(|i| !db.has(i.file))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_service_the_lists_are_built_from_public_sources_once_a_day() {
        let db = ListsDb::memory();
        let items: Vec<&'static Item> = Group::Lists.items();
        let mut p = Progress::start_items(&[Group::Lists], &items, &UpdateSource::Online);
        let rows: Vec<usize> = (0..items.len()).collect();
        let calls = std::cell::RefCell::new(Vec::<String>::new());
        let ok = |key: &str, v: serde_json::Value| serde_json::json!({"status": "success", "data": {key: v}}).to_string().into_bytes();
        let get = |url: &str, _: &[(&str, &str)]| -> Result<Vec<u8>, String> {
            calls.borrow_mut().push(url.to_owned());
            let p = url.strip_prefix(crate::selfbuild::DVREF).unwrap_or(url);
            Ok(match p {
                _ if p.starts_with("ysf/") => ok("reflectors", serde_json::json!([{"designator": "00001", "ipv4": "203.0.113.1"}])),
                _ if p.starts_with("nxdn/") || p.starts_with("p25/") => ok("reflectors", serde_json::json!([{"designator": 1, "ipv4": "203.0.113.1"}])),
                _ if p.starts_with("mrefd/") => ok("reflectors", serde_json::json!([{"designator": "ONE", "ipv4": "203.0.113.1"}])),
                _ if p.starts_with("urfd/") => ok("reflectors", serde_json::json!([{"designator": "001", "ipv4": "203.0.113.7", "enabled_modes": ["DMR"]}])),
                "vex/servers/" => ok("servers", serde_json::json!([])),
                _ if p.starts_with("dmr/") => ok("networks", serde_json::json!([{"network": "Side", "slug": "side", "servers": [{"server": "s", "ipv4": "203.0.113.7", "port": 62030}]},
                                                                                {"network": "Real", "slug": "real", "servers": [{"server": "r", "dns": "real.example", "port": 62031}]}])),
                _ if p == crate::selfbuild::XLX_URL => format!("<reflector><name>XLX001</name><lastip>203.0.113.8</lastip><lastcontact>{}</lastcontact></reflector>", unix_now()).into_bytes(),
                _ => return Err("offline".into()),
            })
        };
        run_selfbuilt_with(&mut p, &rows, &items, &db, "VK2ABC", "", &get, Some(Box::new(|_| {})), &mut |_| {});
        let status = |p: &Progress, f: &str| p.rows[items.iter().position(|i| i.file == f).unwrap()].status.clone();
        assert!(matches!(status(&p, "ysf.json"), Status::Done(d) if d.contains("public sources")));
        // VEX has no servers today: nothing to store, the row says so.
        assert!(matches!(status(&p, "vex.json"), Status::Failed(_)));
        // The URF reflector's DMR side is left out of the long tail, built after it.
        let nets = crate::reflist::networks(&db.text("dmr-networks.json"));
        assert_eq!(nets.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["real"]);
        assert_eq!(crate::reflist::entries("xlx.json", &db.text("xlx.json"))[0].id, "XLX001");
        // A second Update the same day asks nobody.
        let before = calls.borrow().len();
        let mut p = Progress::start_items(&[Group::Lists], &items, &UpdateSource::Online);
        run_selfbuilt_with(&mut p, &rows, &items, &db, "VK2ABC", "", &get, Some(Box::new(|_| {})), &mut |_| {});
        assert!(matches!(status(&p, "ysf.json"), Status::Skipped(s) if s.contains("already today")));
        assert_eq!(calls.borrow().len() - before, 1, "only the list not stored yet (VEX) is asked again");
    }

    #[test]
    fn daily_lists_wait_for_the_next_0600_utc_plus_jitter() {
        let day = 86_400;
        let base = 20_000 * day; // a midnight UTC
        // 03:00 → same day 06:00; 06:00 exactly and 13:30 → next day 06:00.
        assert_eq!(next_daily_after(base + 3 * 3_600, 0), base + 6 * 3_600);
        assert_eq!(next_daily_after(base + 6 * 3_600, 0), base + day + 6 * 3_600);
        assert_eq!(next_daily_after(base + 13 * 3_600 + 1_800, 120), base + day + 6 * 3_600 + 120);
        assert!(jitter_secs() <= DAILY_JITTER_SECS);
        assert!(ITEMS.iter().filter(|i| i.daily).all(|i| i.url.starts_with("https://radioid.net/data/download/")));
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reddv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sub(id: u32) -> crate::catalog::Subscriber {
        crate::catalog::Subscriber { id, call: "N0X".into(), name: String::new(), city: String::new(), country: String::new() }
    }

    #[test]
    fn first_start_fetches_only_missing_lists_and_age_is_measured_in_days() {
        let dir = temp("age");
        assert_eq!(caller_list_age_days(&dir), None);
        ListsDb::open(&dir).unwrap().replace_callers("user.csv", &[sub(1)], "test").unwrap();
        // user.csv is stored, so the first-start batch leaves it alone.
        let files: Vec<&str> = batch_items(&[Group::Callers], &dir, true).iter().map(|i| i.file).collect();
        assert_eq!(files, ["nxdn.csv", crate::bm_api::TALKGROUP_CACHE]);
        assert_eq!(batch_items(&[Group::Callers], &dir, false).len(), 3);
        assert_eq!(caller_list_age_days(&dir), Some(0));
        // 40 days old: offered at start.
        rusqlite::Connection::open(dir.join(crate::lists_db::FILE))
            .unwrap()
            .execute("UPDATE lists SET fetched_at = fetched_at - ?1 WHERE name = 'user.csv'", [40 * 86_400 + 60])
            .unwrap();
        assert_eq!(caller_list_age_days(&dir), Some(40));
        assert!(caller_list_age_days(&dir).unwrap() >= CALLER_LIST_STALE_DAYS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fresh_radioid_list_is_not_fetched_again_until_the_next_edition() {
        let dir = temp("daily");
        let db = ListsDb::open(&dir).unwrap();
        let mut db = db;
        db.replace_callers("user.csv", &[sub(1)], "test").unwrap();
        db.set_daily_next("user.csv", unix_now() + 3_600);
        db.set_daily_next("nxdn.csv", unix_now() + 3_600); // waiting, but missing: fetch it
        let w = daily_waits(&dir, &UpdateSource::Online);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].0, "user.csv");
        assert!(w[0].1.contains(':'), "a time: {}", w[0].1);
        // The development cache is not rate limited.
        assert!(daily_waits(&dir, &UpdateSource::Cache(dir.clone())).is_empty());
        // Once the time has passed it can be fetched again.
        db.set_daily_next("user.csv", unix_now() - 1);
        assert!(daily_waits(&dir, &UpdateSource::Online).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn item(file: &str) -> &'static Item {
        ITEMS.iter().find(|i| i.file == file).unwrap()
    }


    #[test]
    fn freedmr_official_list_is_read_as_is() {
        let body = "#FreeDMR Hosts.txt\n#Country,DMR-ID,IP/Hostname,Password,Port\nAustralia-3,5053,hot.vkfreedmr.org,passw0rd,62031\nEU,2349,freedmreu.gb7fr.org.uk,passw0rd,62031\n";
        let it = item("FreeDMR_Hosts.txt");
        assert!(it.url.starts_with("http://downloads.freedmr.uk/"));
        let (fd, n) = convert(it, body.as_bytes()).unwrap();
        assert_eq!(n, 2);
        let hosts = crate::catalog::parse_freedmr_hosts(&String::from_utf8(fd).unwrap());
        assert_eq!(hosts.len(), 2);
        assert_eq!((hosts[0].name.as_str(), hosts[0].host.as_str(), hosts[0].port), ("Australia-3", "hot.vkfreedmr.org", Some(62031)));
        assert_eq!(hosts[0].password.as_deref(), Some("passw0rd"));
    }



    #[test]
    fn fcs_masters_from_rooms() {
        let src = b"FCS00100;Repeater;FCS001 - Repeater;;;\nFCS00101;Deutschland;x;;;\nFCS00290;Test;x;;;\n";
        let (d, n) = convert(item("fcs_masters.txt"), src).unwrap();
        assert_eq!(n, 2);
        let t = String::from_utf8(d).unwrap();
        assert!(t.contains("FCS001,fcs001.xreflector.net"), "{t}");
        assert!(t.contains("FCS002,"));
    }

    #[test]
    fn batch_from_cache_stores_lists_and_records_failures() {
        let root = temp("update");
        let cache = root.join("cache");
        let data = root.join("data");
        std::fs::create_dir_all(cache.join("pistar")).unwrap();
        std::fs::create_dir_all(cache.join("radioid")).unwrap();
        std::fs::write(cache.join("pistar/DPlus_Hosts.txt"), "# REF\nREF001\tref001.example\n").unwrap();
        std::fs::write(cache.join("pistar/DCS_Hosts.txt"), "# only a comment\n").unwrap();
        std::fs::write(cache.join("radioid/user.csv"), "RADIO_ID,CALLSIGN,FIRST_NAME,LAST_NAME,CITY,STATE,COUNTRY\n3109901,N0TEST,Avery Q,S,Testville,Ohio,United States\n").unwrap();
        ListsDb::open(&data).unwrap().put_text("DCS_Hosts.txt", "DCS001 old.example\n", 1, "old").unwrap();
        let mut reports = 0;
        let items = vec![item("DPlus_Hosts.txt"), item("DCS_Hosts.txt")];
        let p = run_items(&[Group::DStar], &items, &UpdateSource::Cache(cache.clone()), &data, "VK2ABC", |_| reports += 1);
        assert!(!p.running);
        assert_eq!(p.rows[0].status, Status::Done("1 entries".into()));
        assert!(matches!(p.rows[1].status, Status::Failed(_)));
        assert_eq!(p.summary, "1 of 2 lists failed.");
        assert!(reports >= 6);
        let db = ListsDb::open(&data).unwrap();
        let hosts = crate::catalog::parse_whitespace_hosts(&db.text("DPlus_Hosts.txt"));
        assert_eq!(hosts[0].host, "ref001.example");
        // The failed item kept the previous copy.
        assert!(db.text("DCS_Hosts.txt").contains("old.example"));
        assert!(missing(&data).contains(&Group::DStar), "DExtra is still missing");
        assert!(missing(&data).contains(&Group::Lists));
        // Callers go to their own table, and nothing but lists.db is written.
        let items = vec![item("user.csv")];
        let p = run_items(&[Group::Callers], &items, &UpdateSource::Cache(cache), &data, "VK2ABC", |_| {});
        assert_eq!(p.rows[0].status, Status::Done("1 entries".into()));
        assert_eq!(db.caller(3109901).map(|s| s.call), Some("N0TEST".into()));
        let files: Vec<String> = std::fs::read_dir(&data).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(files.iter().all(|f| f.starts_with("lists.db")), "{files:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
