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

//! Host lists as RedDV uses them: the downloaded lists in `lists.db`,
//! merged with the operator's own entries from `settings.db`.
//!
//! The lists are named as RedDV's pickers use them (`YSFHosts.txt`, …).
//! Those the RedDV list service covers are built from its files (`ysf.json`,
//! …); the rest (D-STAR REF/DCS/XRF, FCS, FreeDMR) are the text
//! host files of the same name.
//!
//! An own entry with the same name as a downloaded one replaces it; a hidden
//! entry removes a downloaded one. Parsed lists are cached until an Update
//! or an edit invalidates them (the link panels read them on every refresh).

use crate::catalog::{self, HostEntry};
use crate::lists_db::ListsDb;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A list the operator can browse and add to: its name in `lists.db` and
/// what it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListInfo {
    pub file: &'static str,
    pub label: &'static str,
    /// The entry has a port of its own (else the protocol default).
    pub port: bool,
    /// The entry has a password (DMR servers).
    pub password: bool,
    /// The entry lists the modules it serves.
    pub modules: bool,
}

const fn info(file: &'static str, label: &'static str, port: bool, password: bool, modules: bool) -> ListInfo {
    ListInfo { file, label, port, password, modules }
}

pub const LISTS: [ListInfo; 16] = [
    info("DPlus_Hosts.txt", "D-STAR REF (DPlus)", false, false, false),
    info("DCS_Hosts.txt", "D-STAR DCS", false, false, false),
    info("DExtra_Hosts.txt", "D-STAR XRF (DExtra)", false, false, false),
    info("XLX_Hosts.txt", "D-STAR XLX", false, false, false),
    info("YSFHosts.txt", "Fusion YSF", true, false, false),
    info("fcs_masters.txt", "Fusion FCS", false, false, false),
    info("XLXYSF_Hosts.txt", "Fusion XLX", false, false, false),
    info("NXDNHosts.txt", "NXDN", true, false, false),
    info("P25Hosts.txt", "P25", true, false, false),
    info("M17Hosts.txt", "M17", true, false, false),
    info("FreeDMR_Hosts.txt", "DMR FreeDMR", true, true, false),
    info("SystemX_Hosts.txt", "DMR SystemX", true, true, false),
    info("ADNSYSTEMS_Hosts.txt", "DMR ADN Systems", true, true, false),
    info(DMRPLUS, "DMR DMR+", true, true, false),
    info(VKDMR, "DMR VK-DMR", true, true, false),
    info("xlx_DMRMaster.txt", "DMR XLX", false, false, true),
];

/// DMR+ and VK-DMR masters (from `dmr-networks.json`).
pub const DMRPLUS: &str = "DMRPLUS_Hosts.txt";
pub const VKDMR: &str = "VKDMR_Hosts.txt";
/// Prefix of a DMR network's server list by its `dmr-networks.json` id
/// (`dmr:ipsc3`), for the networks under *Other networks*.
pub const DMR_NETWORK_PREFIX: &str = "dmr:";

/// The `dmr-networks.json` network behind a DMR list name.
pub fn dmr_network_id(file: &str) -> Option<&str> {
    Some(match file {
        "SystemX_Hosts.txt" => "systemx",
        "ADNSYSTEMS_Hosts.txt" => "adn",
        DMRPLUS => "dmrplus",
        VKDMR => "vkdmr",
        f => f.strip_prefix(DMR_NETWORK_PREFIX)?,
    })
}

/// The service file a list is built from, when there is one.
fn service_file(file: &str) -> Option<&'static str> {
    use crate::reflist::*;
    Some(match file {
        "YSFHosts.txt" | "XLXYSF_Hosts.txt" => YSF,
        "NXDNHosts.txt" => NXDN,
        "P25Hosts.txt" => P25,
        "M17Hosts.txt" => M17,
        "XLX_Hosts.txt" | "xlx_DMRMaster.txt" => XLX,
        f if dmr_network_id(f).is_some() => DMR_NETWORKS,
        _ => return None,
    })
}

/// A list built from the service's file (`json` is its text).
fn from_service(file: &str, json: &str) -> Vec<HostEntry> {
    use crate::reflist::{entries, networks};
    let entry = |name: String, host: &str, port: u16| HostEntry { name, host: host.to_owned(), port: Some(port), ..Default::default() };
    // The DNS name, with the IPv4 address as its fallback.
    let with_ip = |h: HostEntry, ipv4: &Option<String>| HostEntry { ipv4: ipv4.clone(), ..h };
    let mut v: Vec<HostEntry> = match file {
        "YSFHosts.txt" => entries("ysf.json", json).iter().map(|e| with_ip(entry(e.ysf_name(), e.address(), e.port.unwrap_or(crate::ysf::YSF_PORT)), &e.ipv4)).collect(),
        // XLX reflectors in Fusion: the YSF entries that name their XLX twin,
        // shown under the XLX id (*Which list feeds which mode*).
        "XLXYSF_Hosts.txt" => entries("ysf.json", json)
            .iter()
            .filter_map(|e| Some(with_ip(entry(e.xlx.clone()?, e.address(), e.port.unwrap_or(crate::ysf::YSF_PORT)), &e.ipv4)))
            .collect(),
        "NXDNHosts.txt" => entries("nxdn.json", json).iter().map(|e| with_ip(entry(e.id.clone(), e.address(), e.port.unwrap_or(crate::nxdn::DEFAULT_PORT)), &e.ipv4)).collect(),
        "P25Hosts.txt" => entries("p25.json", json).iter().map(|e| with_ip(entry(e.id.clone(), e.address(), e.port.unwrap_or(crate::p25::DEFAULT_PORT)), &e.ipv4)).collect(),
        // Reflectors encrypted on every module are left out: RedDV cannot use them.
        "M17Hosts.txt" => entries("m17.json", json)
            .iter()
            .filter(|e| !e.fully_encrypted())
            .map(|e| HostEntry { modules: e.module_letters("M17"), ipv4: e.ipv4.clone(), ..entry(e.id.clone(), e.address(), e.port.unwrap_or(crate::m17::DEFAULT_PORT)) })
            .collect(),
        "XLX_Hosts.txt" => entries("xlx.json", json)
            .iter()
            .filter(|e| e.serves("DSTAR"))
            .map(|e| with_ip(entry(e.id.clone(), e.address(), e.port_for("DCS", crate::dstar::DCS_PORT)), &e.ipv4))
            .collect(),
        // XLX in DMR: module D (TG 4004) unless the list names another.
        "xlx_DMRMaster.txt" => entries("xlx.json", json)
            .iter()
            .filter(|e| e.serves("DMR"))
            .map(|e| HostEntry {
                default_module: e.default_module.as_deref().and_then(|m| m.chars().next()).or(Some('D')),
                ipv4: e.ipv4.clone(),
                ..entry(e.id.clone(), e.address(), e.port_for("DMR", crate::homebrew::XLX_PORT))
            })
            .collect(),
        f => {
            let id = dmr_network_id(f).unwrap_or_default();
            networks(json)
                .into_iter()
                .find(|n| n.id.eq_ignore_ascii_case(id))
                .map(|n| {
                    n.servers
                        .iter()
                        .filter(|s| !s.name.is_empty() && !s.address().is_empty())
                        .map(|s| HostEntry {
                            password: s.password.clone(),
                            ipv4: s.ipv4.clone(),
                            ..entry(s.name.clone(), s.address(), s.port.unwrap_or(crate::homebrew::DEFAULT_PORT))
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
    };
    // Names are what the picker shows and links by: the first of a name wins.
    let mut seen = std::collections::HashSet::new();
    v.retain(|e| seen.insert(e.name.to_ascii_uppercase()));
    v
}

/// A list's downloaded entries (own entries not applied): from the list
/// service's file when the list is one it covers, else the text host file.
pub fn downloaded(lists: &ListsDb, file: &str) -> Vec<HostEntry> {
    match service_file(file) {
        Some(s) => from_service(file, &lists.text(s)),
        None => parse_list(file, &lists.text(file)),
    }
}

/// The `lists.db` name a list is downloaded as (`ysf.json` for `YSFHosts.txt`).
pub fn stored_as(file: &str) -> &str {
    service_file(file).unwrap_or(file)
}

pub fn list_info(file: &str) -> Option<ListInfo> {
    LISTS.iter().copied().find(|l| l.file == file)
}

/// The downloaded entries of a list, parsed.
pub fn parse_list(file: &str, text: &str) -> Vec<HostEntry> {
    match file {
        "fcs_masters.txt" => text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' '))
            .filter_map(|l| {
                let mut c = l.split(',').map(str::trim);
                let (name, host) = (c.next()?, c.next().unwrap_or(""));
                (!name.is_empty()).then(|| HostEntry { name: name.into(), host: host.into(), ..Default::default() })
            })
            .collect(),
        "FreeDMR_Hosts.txt" => catalog::parse_freedmr_hosts(text),
        _ => catalog::parse_whitespace_hosts(text),
    }
}

/// One of the operator's own entries, or (with `hidden`) a downloaded entry
/// to leave out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OwnEntry {
    pub list: String,
    pub name: String,
    pub host: String,
    pub port: Option<u16>,
    pub password: Option<String>,
    pub modules: String,
    pub hidden: bool,
}

/// The own-entries table in `settings.db`.
pub fn own_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS hosts (
             list TEXT NOT NULL, name TEXT NOT NULL, host TEXT NOT NULL, port INTEGER,
             password TEXT, modules TEXT NOT NULL, hidden INTEGER NOT NULL,
             PRIMARY KEY (list, name));",
    )
}

fn own_conn(settings: &Path) -> Result<Connection, String> {
    if let Some(d) = settings.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let c = Connection::open(settings).map_err(|e| e.to_string())?;
    c.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    own_table(&c).map_err(|e| e.to_string())?;
    Ok(c)
}

/// The operator's own entries (all lists, or one).
pub fn own_entries(settings: &Path, list: Option<&str>) -> Vec<OwnEntry> {
    let Ok(c) = own_conn(settings) else { return Vec::new() };
    let Ok(mut q) = c.prepare(
        "SELECT list, name, host, port, password, modules, hidden FROM hosts WHERE ?1 IS NULL OR list = ?1 ORDER BY list, name",
    ) else {
        return Vec::new();
    };
    q.query_map([list], |r| {
        Ok(OwnEntry {
            list: r.get(0)?,
            name: r.get(1)?,
            host: r.get(2)?,
            port: r.get(3)?,
            password: r.get(4)?,
            modules: r.get(5)?,
            hidden: r.get(6)?,
        })
    })
    .map(|r| r.flatten().collect())
    .unwrap_or_default()
}

/// Add or replace an own entry (or a hide marker).
pub fn save_own(settings: &Path, e: &OwnEntry) -> Result<(), String> {
    let info = list_info(&e.list).ok_or_else(|| format!("{} is not a list you can add to.", e.list))?;
    let name = e.name.trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if name.contains(char::is_whitespace) || name.contains([',', ';']) {
        return Err("The name cannot contain spaces, commas or semicolons.".into());
    }
    if !e.hidden && e.host.trim().is_empty() {
        return Err("Enter the host name or IP address.".into());
    }
    if !e.hidden && info.port && e.port.is_none_or(|p| p == 0) {
        return Err("Enter the port.".into());
    }
    own_conn(settings)?
        .execute(
            "INSERT OR REPLACE INTO hosts (list, name, host, port, password, modules, hidden) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                e.list,
                name,
                e.host.trim(),
                if info.port { e.port } else { None },
                if info.password { e.password.clone() } else { None },
                if info.modules { e.modules.trim().to_ascii_uppercase() } else { String::new() },
                e.hidden
            ],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn delete_own(settings: &Path, list: &str, name: &str) -> Result<(), String> {
    own_conn(settings)?.execute("DELETE FROM hosts WHERE list = ?1 AND name = ?2", params![list, name]).map(|_| ()).map_err(|e| e.to_string())
}

/// Downloaded entries with the own entries applied.
pub fn merge(mut downloaded: Vec<HostEntry>, own: &[OwnEntry]) -> Vec<HostEntry> {
    downloaded.retain(|h| !own.iter().any(|o| o.name.eq_ignore_ascii_case(&h.name)));
    for o in own.iter().filter(|o| !o.hidden) {
        downloaded.push(HostEntry {
            name: o.name.clone(),
            host: o.host.clone(),
            port: o.port,
            password: o.password.clone(),
            default_module: None,
            modules: o.modules.clone(),
            ipv4: None,
        });
    }
    downloaded
}

/// The host lists for one session: downloaded plus own, cached.
pub struct HostLists {
    pub lists: ListsDb,
    settings: PathBuf,
    cache: RefCell<HashMap<String, Vec<HostEntry>>>,
}

impl HostLists {
    pub fn new(lists: ListsDb, settings: PathBuf) -> HostLists {
        HostLists { lists, settings, cache: RefCell::new(HashMap::new()) }
    }

    /// For tests and simulated sessions: no settings file, nothing downloaded.
    pub fn memory() -> HostLists {
        HostLists::new(ListsDb::memory(), PathBuf::new())
    }

    /// A list's entries, own entries applied.
    pub fn entries(&self, file: &str) -> Vec<HostEntry> {
        if let Some(v) = self.cache.borrow().get(file) {
            return v.clone();
        }
        let own = if self.settings.as_os_str().is_empty() { Vec::new() } else { own_entries(&self.settings, Some(file)) };
        let v = merge(self.downloaded(file), &own);
        self.cache.borrow_mut().insert(file.to_owned(), v.clone());
        v
    }

    fn downloaded(&self, file: &str) -> Vec<HostEntry> {
        downloaded(&self.lists, file)
    }

    /// The DMR networks of `dmr-networks.json` (empty without it).
    pub fn dmr_networks(&self) -> Vec<crate::reflist::Network> {
        crate::reflist::networks(&self.lists.text(crate::reflist::DMR_NETWORKS))
    }

    /// The service's entry for a reflector (`ysf.json`, …) by id, or for YSF by display name.
    pub fn service_entry(&self, file: &str, name: &str) -> Option<crate::reflist::Entry> {
        crate::reflist::entries(file, &self.lists.text(file))
            .into_iter()
            .find(|e| e.id.eq_ignore_ascii_case(name) || (file == crate::reflist::YSF && e.ysf_name() == name))
    }

    /// A list's raw text (lists RedDV reads differently, such as URF).
    pub fn text(&self, file: &str) -> String {
        self.lists.text(file)
    }

    /// Forget the parsed lists (after an Update or an edit).
    pub fn invalidate(&self) {
        self.cache.borrow_mut().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_entries_replace_add_and_hide() {
        let dir = std::env::temp_dir().join(format!("reddv-hosts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = dir.join("settings.db");
        let lists = ListsDb::memory();
        lists
            .put_text(
                "ysf.json",
                r#"{"format":"reddv-list","format_version":1,"list":"ysf","entries":[{"id":"1","name":"ALPHA","host":"a.example","port":42000},{"id":"2","name":"BRAVO","host":"b.example","port":42000}]}"#,
                2,
                "t",
            )
            .unwrap();
        let h = HostLists::new(lists, settings.clone());
        assert_eq!(h.entries("YSFHosts.txt").len(), 2);
        let own = |name: &str, host: &str, hidden: bool| OwnEntry { list: "YSFHosts.txt".into(), name: name.into(), host: host.into(), port: Some(42001), hidden, ..Default::default() };
        save_own(&settings, &own("ALPHA", "mine.example", false)).unwrap();
        save_own(&settings, &own("BRAVO", "", true)).unwrap();
        save_own(&settings, &own("HOME", "10.0.0.2", false)).unwrap();
        // Cached until invalidated.
        assert_eq!(h.entries("YSFHosts.txt").len(), 2);
        h.invalidate();
        let e = h.entries("YSFHosts.txt");
        let names: Vec<&str> = e.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["ALPHA", "HOME"]);
        assert_eq!((e[0].host.as_str(), e[0].port), ("mine.example", Some(42001)));
        // Validation.
        assert!(save_own(&settings, &own("BAD NAME", "h", false)).is_err());
        assert!(save_own(&settings, &OwnEntry { port: None, ..own("NOPORT", "h", false) }).is_err());
        assert!(save_own(&settings, &OwnEntry { list: "nope".into(), ..own("X", "h", false) }).is_err());
        delete_own(&settings, "YSFHosts.txt", "BRAVO").unwrap();
        h.invalidate();
        assert_eq!(h.entries("YSFHosts.txt").len(), 3);
        assert_eq!(own_entries(&settings, None).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_come_from_the_list_service_when_it_is_there() {
        let lists = ListsDb::memory();
        let env = |list: &str, entries: &str| format!(r#"{{"format":"reddv-list","format_version":1,"list":"{list}","entries":[{entries}]}}"#);
        lists
            .put_text(
                "ysf.json",
                &env("ysf", r#"{"id":"00029","name":"Australia","country":"AU","host":"ysf.example","port":42001,"modes":["FUSION"],"xlx":"XLX029"},
                               {"id":"00030","name":"EUROPELINK","international":true,"ipv4":"192.0.2.30","port":42000,"modes":["FUSION"]}"#),
                2,
                "t",
            )
            .unwrap();
        lists
            .put_text(
                "m17.json",
                &env("m17", r#"{"id":"M17-AUS","host":"m17.example","port":17000,"modes":["M17"],"modules":[{"module":"A"},{"module":"B","encrypted":true}]},
                               {"id":"M17-ENC","host":"m17e.example","port":17000,"modes":["M17"],"modules":[{"module":"A","encrypted":true}]}"#),
                2,
                "t",
            )
            .unwrap();
        lists
            .put_text(
                "xlx.json",
                &env("xlx", r#"{"id":"XLX307","host":"xlx.example","port":30051,"modes":["DSTAR","DMR"],"ports":{"DCS":30051,"DMR":62031}},
                               {"id":"XLX900","host":"x9.example","port":30051,"modes":["DSTAR"]}"#),
                2,
                "t",
            )
            .unwrap();
        lists
            .put_text(
                "dmr-networks.json",
                &env("dmr-networks", r#"{"id":"systemx","name":"SystemX","tier":"major","protocol":"HOMEBREW","servers":[{"id":"a","name":"SX-EU","host":"sx.example","port":62031,"password":"passw0rd"}]},
                                        {"id":"vkdmr","name":"VK-DMR","tier":"major","protocol":"DMRPLUS","servers":[{"id":"b","name":"IPSC2-Australia","host":"vk.example","port":55555}]},
                                        {"id":"ipsc3","name":"IPSC3","tier":"other","protocol":"DMRPLUS","servers":[{"id":"c","name":"IPSC3-UK","host":"uk.example","port":55555}]}"#),
                3,
                "t",
            )
            .unwrap();
        let h = HostLists::new(lists, PathBuf::new());
        let names = |f: &str| h.entries(f).into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names("YSFHosts.txt"), ["AU-Australia", "XX-EUROPELINK"]);
        assert_eq!(h.entries("YSFHosts.txt")[1].host, "192.0.2.30");
        assert_eq!(names("XLXYSF_Hosts.txt"), ["XLX029"]);
        let m17 = h.entries("M17Hosts.txt");
        assert_eq!((m17.len(), m17[0].modules.as_str()), (1, "A"), "encrypted modules and reflectors left out");
        assert_eq!(names("XLX_Hosts.txt"), ["XLX307", "XLX900"]);
        let dmr = h.entries("xlx_DMRMaster.txt");
        assert_eq!((dmr.len(), dmr[0].port, dmr[0].default_module), (1, Some(62031), Some('D')));
        let sx = h.entries("SystemX_Hosts.txt");
        assert_eq!((sx[0].name.as_str(), sx[0].password.as_deref()), ("SX-EU", Some("passw0rd")));
        assert_eq!(names(VKDMR), ["IPSC2-Australia"]);
        assert_eq!(names("dmr:ipsc3"), ["IPSC3-UK"]);
        assert!(names(DMRPLUS).is_empty());
        assert_eq!(h.dmr_networks().len(), 3);
        assert_eq!(h.service_entry("ysf.json", "AU-Australia").map(|e| e.summary()).unwrap_or_default(), "Australia · also XLX029");
    }

    #[test]
    fn every_list_parses_its_downloaded_layout() {
        for (file, text, host) in [
            ("DPlus_Hosts.txt", "REF001 ref001.example\n", "ref001.example"),
            ("fcs_masters.txt", "FCS001,fcs001.example\n", "fcs001.example"),
            ("FreeDMR_Hosts.txt", "EU,2349,eu.example,pw,62031\n", "eu.example"),
        ] {
            let e = parse_list(file, text);
            assert_eq!(e.first().map(|e| e.host.as_str()), Some(host), "{file}");
        }
    }
}
