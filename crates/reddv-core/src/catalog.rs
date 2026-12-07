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

//! Host catalogs, the subscriber database and talkgroup names
//! Parsers follow the published field layouts; fixture data backs the simulated session.

use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostEntry {
    pub name: String,
    pub host: String,
    pub port: Option<u16>,
    pub password: Option<String>,
    /// Reflectors: the module linked unless the operator picks another
    /// (XLX host lists carry it as a link TG, `4004` → D).
    pub default_module: Option<char>,
    /// Reflectors: the modules it serves; empty means A–Z.
    pub modules: String,
    /// The IPv4 address to use when `host` does not resolve (the RedDV lists).
    pub ipv4: Option<String>,
}

impl HostEntry {
    /// The address to open: `host`, with `ipv4` as its fallback.
    pub fn address(&self) -> String {
        crate::net::with_fallback(&self.host, self.ipv4.as_deref())
    }
}

fn skip_line(line: &str) -> bool {
    line.is_empty() || line.starts_with(' ') || line.starts_with('#') || line.trim().is_empty()
}

/// REF, DCS, XRF, JPN, XLX DMR and XLX YSF: whitespace-separated name and host.
pub fn parse_whitespace_hosts(text: &str) -> Vec<HostEntry> {
    text.lines()
        .filter(|l| !skip_line(l))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (name, host) = (it.next()?, it.next()?);
            // XLX DMR lists: an optional third column holds the default link TG (4001–4026).
            let default_module = it.next().and_then(|tg| tg.parse::<u32>().ok()).and_then(module_of_tg);
            Some(HostEntry { name: name.into(), host: host.into(), default_module, ..Default::default() })
        })
        .collect()
}

/// xlxd/urfd DMR link TG → module: 4001 → A … 4026 → Z.
pub fn module_of_tg(tg: u32) -> Option<char> {
    (4001..=4026).contains(&tg).then(|| (b'A' + (tg - 4001) as u8) as char)
}

/// URF reflectors that serve DMR, as DMR hosts.
pub fn urf_dmr_hosts(list: &[crate::urf::UrfReflector]) -> Vec<HostEntry> {
    crate::urf::for_mode(list, "DMR")
        .into_iter()
        .map(|r| {
            let modules = r.modules_for("DMR");
            HostEntry {
                default_module: modules.first().copied(),
                modules: if r.entry.modules.is_empty() { String::new() } else { modules.into_iter().collect() },
                port: Some(r.port_for("DMR")),
                password: None,
                ipv4: r.entry.ipv4.clone(),
                name: r.name,
                host: r.host,
            }
        })
        .collect()
}

/// FreeDMR's server list: name, ID, host, password, port. `_DMO` is removed
/// from the name; rows with a bad port are skipped.
pub fn parse_freedmr_hosts(text: &str) -> Vec<HostEntry> {
    let host_col = 2;
    text.lines()
        .filter(|l| !skip_line(l))
        .filter_map(|l| {
            let c: Vec<&str> = l.split(',').map(str::trim).collect();
            let name = c.first()?.replace("_DMO", "");
            let host = *c.get(host_col)?;
            let password = c.get(host_col + 1)?.to_string();
            let port = c.get(host_col + 2)?.parse().ok()?;
            (!name.is_empty() && !host.is_empty())
                .then(|| HostEntry { name, host: host.into(), port: Some(port), password: Some(password), ..Default::default() })
        })
        .collect()
}

/// TGIF has one built-in entry, using the configured TGIF password.
pub fn tgif_host(password: &str) -> HostEntry {
    HostEntry { name: "TGIF".into(), host: "tgif.network".into(), port: Some(62031), password: Some(password.into()), ..Default::default() }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscriber {
    pub id: u32,
    pub call: String,
    pub name: String,
    pub city: String,
    pub country: String,
}

/// `user.csv` / `nxdn.csv`: skip the header line, split on commas (no quote
/// handling), take columns 0, 1, first word of 2, 4 and 6.
pub fn parse_subscribers(text: &str) -> Vec<Subscriber> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let c: Vec<&str> = l.split(',').collect();
            let id = c.first()?.trim().parse().ok()?;
            Some(Subscriber {
                id,
                call: c.get(1)?.trim().to_owned(),
                name: c.get(2).and_then(|n| n.split_whitespace().next()).unwrap_or("").to_owned(),
                city: c.get(4).map(|s| s.trim()).unwrap_or("").to_owned(),
                country: c.get(6).map(|s| s.trim()).unwrap_or("").to_owned(),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Talkgroup {
    pub id: u32,
    pub name: String,
}

/// Callers and talkgroup names. With a [`ListsDb`](crate::lists_db::ListsDb)
/// the caller database stays on disk (indexed lookups); callers added here
/// (fixtures, live lookups) are held in memory as well.
#[derive(Default)]
pub struct Directory {
    subscribers: HashMap<u32, Subscriber>,
    talkgroups: Vec<Talkgroup>,
    db: Option<crate::lists_db::ListsDb>,
}

impl std::fmt::Debug for Directory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Directory").field("subscribers", &self.subscribers.len()).field("talkgroups", &self.talkgroups.len()).finish()
    }
}

impl Directory {
    pub fn new(subscribers: Vec<Subscriber>, talkgroups: Vec<Talkgroup>) -> Self {
        Directory { subscribers: subscribers.into_iter().map(|s| (s.id, s)).collect(), talkgroups, db: None }
    }

    /// Callers from `lists.db`; talkgroups from it too, or `fallback` while it has none.
    pub fn from_db(db: crate::lists_db::ListsDb, fallback: Vec<Talkgroup>) -> Self {
        let tgs = db.talkgroups();
        Directory { subscribers: HashMap::new(), talkgroups: if tgs.is_empty() { fallback } else { tgs }, db: Some(db) }
    }

    /// Replace the talkgroup names (saved to `lists.db` when there is one).
    pub fn set_talkgroups(&mut self, t: Vec<Talkgroup>, source: &str) {
        if let Some(db) = self.db.as_mut() {
            let _ = db.replace_talkgroups(crate::bm_api::TALKGROUP_CACHE, &t, source);
        }
        self.talkgroups = t;
    }

    /// Add a caller learned from a live lookup (kept in `lists.db`).
    pub fn insert(&mut self, s: Subscriber) {
        if let Some(db) = &self.db {
            let _ = db.add_lookup(&s);
        }
        self.subscribers.insert(s.id, s);
    }

    pub fn subscriber(&self, id: u32) -> Option<Subscriber> {
        self.subscribers.get(&id).cloned().or_else(|| self.db.as_ref()?.caller(id))
    }

    /// An NXDN caller by NXDN ID.
    pub fn nxdn_subscriber(&self, id: u32) -> Option<Subscriber> {
        self.db.as_ref()?.nxdn_caller(id)
    }

    /// A caller by callsign, for modes that send only a callsign (D-STAR,
    /// Fusion, M17, analogue). `call` is the bare callsign, without suffix.
    pub fn subscriber_by_call(&self, call: &str) -> Option<Subscriber> {
        if call.is_empty() {
            return None;
        }
        let mem = self.subscribers.values().filter(|s| s.call.eq_ignore_ascii_case(call)).min_by_key(|s| s.id).cloned();
        mem.or_else(|| self.db.as_ref()?.caller_by_call(call))
    }

    /// Whether a talkgroup list is loaded (so a missing name means unknown).
    pub fn has_talkgroups(&self) -> bool {
        !self.talkgroups.is_empty()
    }

    pub fn talkgroup_name(&self, id: u32) -> Option<&str> {
        self.talkgroups.iter().find(|t| t.id == id).map(|t| t.name.as_str())
    }

    /// Substring of the ID, or of the uppercased name.
    pub fn search_talkgroups(&self, filter: &str) -> Vec<Talkgroup> {
        let f = filter.trim().to_uppercase();
        self.talkgroups
            .iter()
            .filter(|t| f.is_empty() || t.id.to_string().contains(&f) || t.name.to_uppercase().contains(&f))
            .cloned()
            .collect()
    }

    /// Callsign prefix search; starts once the input exceeds two characters.
    pub fn search_stations(&self, prefix: &str) -> Vec<Subscriber> {
        let p = prefix.trim().to_uppercase();
        if p.chars().count() <= 2 {
            return Vec::new();
        }
        let mut v: Vec<Subscriber> = self.db.as_ref().map(|d| d.callers_by_prefix(&p, 200)).unwrap_or_default();
        for s in self.subscribers.values().filter(|s| s.call.to_uppercase().starts_with(&p)) {
            if !v.iter().any(|x| x.id == s.id) {
                v.push(s.clone());
            }
        }
        v.sort_by(|a, b| a.call.cmp(&b.call).then(a.id.cmp(&b.id)));
        v.truncate(200);
        v
    }
}

/// Fixture data for the simulated backend. Callsigns use the non-assignable
/// `N0`/`N1` test pattern; talkgroup IDs are public network numbering.
pub mod fixtures {
    use super::*;

    pub const SUBSCRIBERS_CSV: &str = "RADIO_ID,CALLSIGN,FIRST_NAME,LAST_NAME,CITY,STATE,COUNTRY\n\
3109901,N0TEST,Avery Q,Sample,Testville,Ohio,United States\n\
3109902,N1TEST,Blair,Example,Mocktown,Maine,United States\n\
3109903,N0SIM,Casey,Fixture,Loopback,Nevada,United States\n\
9990,PARROT,Echo,,Network,,Global\n";

    pub fn talkgroups() -> Vec<Talkgroup> {
        [
            (8, "Regional"),
            (9, "Local"),
            (91, "World-wide"),
            (92, "Europe"),
            (93, "North America"),
            (505, "Australia"),
            (3100, "USA Nationwide"),
            (4000, "Disconnect"),
            (9990, "Parrot"),
        ]
        .into_iter()
        .map(|(id, name)| Talkgroup { id, name: name.into() })
        .collect()
    }

    pub fn directory() -> Directory {
        Directory::new(parse_subscribers(SUBSCRIBERS_CSV), talkgroups())
    }

    /// Simulated reflector lists per family key.
    pub fn reflectors(family: &str) -> Vec<String> {
        let names: &[&str] = match family {
            "REF" => &["REF001", "REF030", "REF063"],
            "DCS" => &["DCS001", "DCS006", "DCS600"],
            "XRF" => &["XRF001", "XRF012", "XRF757"],
            "XLX" => &["XLX001", "XLX307", "XLX950"],
            "YSF" => &["EUROPELINK", "SC Scotland", "NL-CENTRAL", "US-America"],
            "FCS" => &["FCS001", "FCS002", "FCS003", "FCS004"],
            "XLXYSF" => &["XLX001", "XLX307"],
            "NXDN" => &["710", "711", "65000"],
            "P25" => &["10100", "10200", "31672"],
            "M17" => &["M17-002", "M17-020", "M17-M17"],
            _ => &[],
        };
        names.iter().map(|s| s.to_string()).collect()
    }
}

/// One BrandMeister master from `BMhosts.txt` (the BrandMeister API's
/// `/v2/master` JSON, stored as fetched).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BmMaster {
    /// The master's number, e.g. 5051.
    pub id: u32,
    /// ISO 3166 country code, upper case (e.g. `AU`).
    pub country: String,
    pub address: String,
}

/// The BrandMeister master list built into RedDV (`assets/bm-masters.json`, the
/// API's `/v2/master` as fetched), used until the first download. It is a
/// committed snapshot, not fetched at build time, so a commit always builds
/// the same files. Refresh it before a release:
/// `curl -fsS https://api.brandmeister.network/v2/master -o assets/bm-masters.json`.
pub fn builtin_bm_masters() -> Vec<BmMaster> {
    parse_bm_masters(include_str!("../../../assets/bm-masters.json"))
}

/// The BrandMeister masters, by number; entries without an address are left out.
pub fn parse_bm_masters(text: &str) -> Vec<BmMaster> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(text) else { return Vec::new() };
    let mut out: Vec<BmMaster> = items
        .iter()
        .filter_map(|m| {
            let id = u32::try_from(m.get("id")?.as_u64()?).ok()?;
            let address = m.get("address")?.as_str()?.trim();
            let country = m.get("country").and_then(|c| c.as_str()).unwrap_or("").trim().to_ascii_uppercase();
            (!address.is_empty()).then(|| BmMaster { id, country, address: address.to_owned() })
        })
        .collect();
    out.sort_by_key(|m| m.id);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_master_list_parses() {
        let m = builtin_bm_masters();
        assert!(m.len() >= 20, "only {} masters", m.len());
        assert!(m.iter().any(|m| m.id == 5051 && m.country == "AU"));
    }

    #[test]
    fn bm_masters_from_the_api_json() {
        let text = r#"[{"id":5051,"country":"au","address":"103.230.158.71"},{"id":2022,"country":"GR","address":"185.4.134.95"},{"id":9,"country":"X","address":""}]"#;
        let m = parse_bm_masters(text);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0], BmMaster { id: 2022, country: "GR".into(), address: "185.4.134.95".into() });
        assert_eq!(m[1].country, "AU");
        assert!(parse_bm_masters("").is_empty());
    }

    #[test]
    fn host_parsers() {
        let h = parse_whitespace_hosts("# c\n ignored x\nREF001 ref001.example.net\nDUPONLY\n\nXRF002\thost2 extra\n");
        assert_eq!(h.len(), 2);
        assert_eq!(h[1].host, "host2");
    }

    #[test]
    fn dmr_comma_host_parsers() {
        let f = parse_freedmr_hosts("# c\nFreeDMR_UK_DMO,x,uk.example.net,passw0rd,62031\nBAD,x,host,pw,notaport\nshort,row\n");
        assert_eq!(
            f,
            vec![HostEntry { name: "FreeDMR_UK".into(), host: "uk.example.net".into(), port: Some(62031), password: Some("passw0rd".into()), ..Default::default() }]
        );
        let t = tgif_host("secret");
        assert_eq!((t.host.as_str(), t.port, t.password.as_deref()), ("tgif.network", Some(62031), Some("secret")));
    }

    #[test]
    fn subscribers_and_search() {
        let d = fixtures::directory();
        let s = d.subscriber(3109901).unwrap();
        assert_eq!((s.call.as_str(), s.name.as_str(), s.city.as_str()), ("N0TEST", "Avery", "Testville"));
        assert!(d.search_stations("N0").is_empty(), "needs more than two characters");
        assert_eq!(d.search_stations("n0t").len(), 1);
        assert_eq!(d.search_talkgroups("9").len(), 5);
        assert_eq!(d.search_talkgroups("wide")[0].id, 91);
        assert_eq!(d.talkgroup_name(91), Some("World-wide"));
    }
}
