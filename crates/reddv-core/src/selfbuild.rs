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

//! Building the RedDV lists from public sources: for a RedDV built without the list service's token, and
//! for an official build whose token the service no longer accepts.
//!
//! The lists come out in the service's own format, so the readers ([`crate::reflist`]) do not
//! care where a list came from:
//!
//! * `ysf`, `nxdn`, `p25`, `m17`, `urf` and `vex` from DVRef's API, sent
//!   anonymously with the station callsign and RedDV's website as contact
//!   (`X-DVRef-Callsign`, `X-DVRef-Contact`), as DVRef asks;
//! * `xlx` from the XLX directory;
//! * `dmr-networks`: SystemX from FreeSTAR's directory and hosts file, ADN
//!   Systems from its server list, and DVRef's other networks, cleaned as the
//!   service does. DMR+ and VK-DMR publish no list: the user adds their
//!   masters in the Data manager.
//!
//! Left out compared with the service: the links between lists (`urf`,
//! `xlx`, `vex` on entries), country names, and the curated entries. DVRef
//! answers anonymous requests for Vexillum server details with `401`, so a
//! RedDV without the service has no Vexillum list. Each
//! list is built at most once a day; DVRef gets its first 8 requests at once
//! and then one every 65 seconds (its burst limit).

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub const DVREF: &str = "https://dvref.com/api/v2/";
pub const XLX_URL: &str = "http://xlxapi.rlx.lu/api.php?do=GetReflectorList";
pub const FREESTAR_API: &str = "https://api.freestar.network/v2/directory";
pub const FREESTAR_HOSTS: &str = "https://freestar.network/downloads/SystemX_Hosts.txt";
pub const ADN_CSV: &str = "https://adn.systems/servers/adn-servers.csv";
/// Sent to DVRef as the contact, with the station callsign.
pub const CONTACT: &str = "https://reddv.harveylabs.net";
/// The `source` recorded in `lists.db` for a list built here.
pub const SOURCE: &str = "built by RedDV from public sources";
const DVREF_BURST: u32 = 8;
const DVREF_SPACING_S: u64 = 65;

/// Gets one URL with extra headers.
pub type Get<'a> = dyn Fn(&str, &[(&str, &str)]) -> Result<Vec<u8>, String> + 'a;

/// One build session: shares DVRef's request count across lists.
pub struct Builder<'a> {
    get: &'a Get<'a>,
    callsign: String,
    dvref_calls: std::cell::Cell<u32>,
    /// Waits between DVRef requests after the burst (seconds); a test passes a no-op.
    pub wait: Box<dyn Fn(u64) + 'a>,
}

impl<'a> Builder<'a> {
    pub fn new(get: &'a Get<'a>, callsign: &str) -> Builder<'a> {
        Builder {
            get,
            callsign: callsign.to_owned(),
            dvref_calls: std::cell::Cell::new(0),
            wait: Box::new(|s| std::thread::sleep(std::time::Duration::from_secs(s))),
        }
    }

    fn dvref(&self, path: &str) -> Result<(Map<String, Value>, Value), String> {
        if self.dvref_calls.get() >= DVREF_BURST {
            (self.wait)(DVREF_SPACING_S);
        }
        self.dvref_calls.set(self.dvref_calls.get() + 1);
        let headers = [("X-DVRef-Callsign", self.callsign.as_str()), ("X-DVRef-Contact", CONTACT), ("Accept", "application/json")];
        let body = (self.get)(&format!("{DVREF}{path}"), &headers)?;
        let doc: Value = serde_json::from_slice(&body).map_err(|_| "DVRef's answer is not JSON.".to_owned())?;
        match (doc.get("status").and_then(Value::as_str), doc.get("data")) {
            (Some("success"), Some(Value::Object(data))) => Ok((data.clone(), dvref_source(&doc))),
            _ => Err("DVRef's answer has no data.".into()),
        }
    }

    fn dvref_list(&self, path: &str, key: &str) -> Result<(Vec<Value>, Value), String> {
        let (data, src) = self.dvref(path)?;
        match data.get(key) {
            Some(Value::Array(a)) => Ok((a.clone(), src)),
            _ => Err(format!("DVRef's answer has no {key} list.")),
        }
    }

    /// Build one list (`ysf.json`, …). `reflector_hosts` are the hosts and
    /// IPv4 addresses of the XLX, URF and VEX lists (for `dmr-networks.json`,
    /// whose long tail drops reflectors' DMR sides) and `reflector_ids` their ids.
    /// Returns the file's text and its entry count.
    pub fn build(&self, file: &str, reflector_hosts: &HashSet<String>, reflector_ids: &HashSet<String>) -> Result<(String, usize), String> {
        let list = file.strip_suffix(".json").unwrap_or(file);
        let (entries, sources): (Vec<Value>, Vec<Value>) = match list {
            "ysf" => self.dvref_list("ysf/reflectors/?include_description=true", "reflectors").map(|(r, s)| (r.iter().map(ysf).collect(), vec![s]))?,
            "nxdn" => self.dvref_list("nxdn/reflectors/?include_description=true", "reflectors").map(|(r, s)| (numbered(&r, "NXDN", 41_400), vec![s]))?,
            "p25" => self.dvref_list("p25/reflectors/?include_description=true", "reflectors").map(|(r, s)| (numbered(&r, "P25", 41_000), vec![s]))?,
            "m17" => self.dvref_list("mrefd/reflectors/?include_description=true", "reflectors").map(|(r, s)| (r.iter().map(m17).collect(), vec![s]))?,
            "urf" => self
                .dvref_list("urfd/reflectors/?include_description=true&resolve_ips=true", "reflectors")
                .map(|(r, s)| (r.iter().map(urf).collect(), vec![s]))?,
            "vex" => {
                let (servers, src) = self.dvref_list("vex/servers/", "servers")?;
                let mut out = Vec::new();
                for s in servers.iter().filter_map(|s| text(s.get("slug"))) {
                    // DVRef gives a server's details only to signed-in accounts (401 on 2026-12-04).
                    let (data, _) = self.dvref(&format!("vex/servers/{s}/")).map_err(|e| {
                        if e.contains("401") {
                            "DVRef gives Vexillum server details only to signed-in accounts, so Vexillum needs the RedDV list service.".to_owned()
                        } else {
                            e
                        }
                    })?;
                    if let Some(e) = data.get("server").and_then(vex) {
                        out.push(e);
                    }
                }
                (out, vec![src])
            }
            "xlx" => {
                let body = (self.get)(XLX_URL, &[])?;
                (xlx(&String::from_utf8_lossy(&body), unix_now()), vec![json!({"name": "XLX directory", "url": "http://xlxapi.rlx.lu",
                    "attribution": "Reflector list from the XLX directory, http://xlxapi.rlx.lu", "fetched_at": now_iso()})])
            }
            "dmr-networks" => self.dmr_networks(reflector_hosts, reflector_ids)?,
            _ => return Err(format!("RedDV cannot build {file} from public sources.")),
        };
        let mut entries: Vec<Value> = entries.into_iter().filter(|e| e.get("id").and_then(Value::as_str).is_some_and(|i| !i.is_empty())).collect();
        entries.sort_by_key(|e| e["id"].as_str().unwrap_or("").to_ascii_lowercase());
        if entries.is_empty() {
            return Err("The sources gave no entries; the previous copy was kept.".into());
        }
        let n = entries.len();
        let doc = json!({
            "format": "reddv-list", "format_version": 1, "list": list, "generated_at": now_iso(),
            "sources": sources, "notice": "Built by RedDV from public sources. The data belongs to the sources listed; see each source's licence.",
            "count": n, "entries": entries,
        });
        Ok((doc.to_string(), n))
    }

    fn dmr_networks(&self, reflector_hosts: &HashSet<String>, reflector_ids: &HashSet<String>) -> Result<(Vec<Value>, Vec<Value>), String> {
        let (mut nets, mut sources, mut errors) = (Vec::new(), Vec::new(), Vec::new());
        // SystemX: FreeSTAR's API and hosts file, joined by hostname (the API wins).
        let api = (self.get)(FREESTAR_API, &[]).ok().and_then(|b| freestar_api(&b));
        let hosts = (self.get)(FREESTAR_HOSTS, &[]).ok().map(|b| systemx_hosts(&String::from_utf8_lossy(&b)));
        match systemx(api.as_deref(), hosts.as_deref()) {
            Some(n) => {
                nets.push(n);
                sources.push(json!({"name": "FreeSTAR", "url": "https://freestar.network/", "attribution": "Directory data provided by FreeSTAR", "fetched_at": now_iso()}));
            }
            None => errors.push("SystemX"),
        }
        match (self.get)(ADN_CSV, &[]).map(|b| adn(&String::from_utf8_lossy(&b))) {
            Ok(Some(n)) => {
                nets.push(n);
                sources.push(json!({"name": "ADN Systems", "url": "https://adn.systems/", "attribution": "Server list published by ADN Systems", "fetched_at": now_iso()}));
            }
            _ => errors.push("ADN Systems"),
        }
        match self.dvref_list("dmr/networks/?include_description=true", "networks") {
            Ok((records, src)) => {
                nets.extend(dvref_networks(&records, reflector_hosts, reflector_ids));
                sources.push(src);
            }
            Err(_) => errors.push("DVRef"),
        }
        if nets.is_empty() {
            return Err(format!("Could not read {}.", errors.join(", ")));
        }
        Ok((nets, sources))
    }
}

// ------------------------------------------------------------------ helpers

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn now_iso() -> String {
    iso(unix_now())
}

fn iso(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default()
}

fn dvref_source(doc: &Value) -> Value {
    let meta = doc.get("_dvref_metadata");
    let mut s = json!({"name": "DVRef", "url": "https://dvref.com", "licence": "CC BY 4.0",
        "licence_url": meta.and_then(|m| m.pointer("/license/url")).and_then(Value::as_str).unwrap_or("https://creativecommons.org/licenses/by/4.0/")});
    if let Some(a) = meta.and_then(|m| text(m.get("attribution"))) {
        s["attribution"] = a.into();
    }
    s["fetched_at"] = now_iso().into();
    s
}

/// Trimmed text, or `None` when missing or empty.
fn text(v: Option<&Value>) -> Option<String> {
    let s = match v? {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!s.is_empty()).then_some(s)
}

fn ip(v: Option<&Value>) -> Option<String> {
    text(v).filter(|s| s.parse::<std::net::IpAddr>().is_ok())
}

/// Plain one-line text: tags removed, common entities decoded, whitespace
/// collapsed, at most 200 characters.
pub fn clean_text(v: Option<&Value>) -> Option<String> {
    let raw = text(v)?;
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        // A tag starts with `<` and a letter, `/` or `!`; `DStar <> DMR` is text.
        let tag_start = c == '<' && chars.peek().is_some_and(|n| n.is_ascii_alphabetic() || *n == '/' || *n == '!');
        match c {
            _ if tag_start && !in_tag => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = unescape(&out);
    let mut s: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 200 {
        s = s.chars().take(200).collect::<String>().trim_end().to_owned();
    }
    (!s.is_empty()).then_some(s)
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" | "#39" => '\'',
                "nbsp" => ' ',
                n if n.starts_with("#x") || n.starts_with("#X") => char::from_u32(u32::from_str_radix(&n[2..], 16).ok()?)?,
                n if n.starts_with('#') => char::from_u32(n[1..].parse().ok()?)?,
                _ => return None,
            };
            Some((c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn put(m: &mut Map<String, Value>, k: &str, v: Option<impl Into<Value>>) {
    if let Some(v) = v {
        m.insert(k.into(), v.into());
    }
}

fn port(v: Option<&Value>, default: u16) -> u16 {
    v.and_then(Value::as_u64).filter(|p| (1..=65_535).contains(p)).map(|p| p as u16).unwrap_or(default)
}

/// Fields every DVRef reflector record shares (address, name, place, links).
fn common(r: &Value, description: Option<String>) -> Map<String, Value> {
    let mut e = Map::new();
    put(&mut e, "name", text(r.get("name")));
    put(&mut e, "description", description.or_else(|| clean_text(r.get("description"))));
    put(&mut e, "country", text(r.get("country")).filter(|c| c.len() == 2 && c.chars().all(|x| x.is_ascii_alphabetic())).map(|c| c.to_ascii_uppercase()));
    let dns = text(r.get("dns")).map(|d| d.to_ascii_lowercase().trim_end_matches('.').to_owned());
    let mut ipv4 = ip(r.get("ipv4"));
    let mut ipv6 = ip(r.get("ipv6")).filter(|i| i.contains(':'));
    if ipv4.as_deref().is_some_and(|i| i.contains(':')) {
        ipv6 = ipv6.or(ipv4.take());
    }
    put(&mut e, "host", dns.or(ipv4.clone()).or(ipv6.clone()));
    put(&mut e, "ipv4", ipv4);
    put(&mut e, "ipv6", ipv6);
    put(&mut e, "url", text(r.get("url")));
    put(&mut e, "sponsor", text(r.get("sponsor")));
    put(&mut e, "last_verified_at", text(r.get("last_verified_at")));
    e
}

fn ysf(r: &Value) -> Value {
    let mut e = common(r, clean_text(r.get("description")).or_else(|| clean_text(r.get("extended_description"))));
    e.insert("id".into(), text(r.get("designator")).unwrap_or_default().into());
    e.insert("port".into(), port(r.get("port"), 42_000).into());
    e.insert("modes".into(), json!(["FUSION"]));
    if r.get("use_xx_prefix") == Some(&Value::Bool(true)) {
        e.insert("international".into(), true.into());
    }
    let flags: Vec<&str> = [("refcheck_protocol_abuse", "protocol_abuse"), ("refcheck_fcs_cross_listed", "fcs_cross_listed")]
        .into_iter()
        .filter(|(k, _)| r.get(*k) == Some(&Value::Bool(true)))
        .map(|(_, f)| f)
        .collect();
    if !flags.is_empty() {
        e.insert("flags".into(), json!(flags));
    }
    Value::Object(e)
}

fn numbered(records: &[Value], mode: &str, default_port: u16) -> Vec<Value> {
    records
        .iter()
        .map(|r| {
            let mut e = common(r, None);
            e.insert("id".into(), text(r.get("designator")).unwrap_or_default().into());
            e.insert("port".into(), port(r.get("port"), default_port).into());
            e.insert("modes".into(), json!([mode]));
            Value::Object(e)
        })
        .collect()
}

fn letters(v: Option<&Value>) -> BTreeSet<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|m| text(Some(m))).map(|m| m.to_ascii_uppercase()).filter(|m| m.len() == 1 && m.chars().all(|c| c.is_ascii_uppercase())).collect())
        .unwrap_or_default()
}

fn m17(r: &Value) -> Value {
    let mut e = common(r, None);
    e.insert("id".into(), text(r.get("designator")).map(|d| format!("M17-{}", d.to_ascii_uppercase())).unwrap_or_default().into());
    e.insert("port".into(), port(r.get("port"), 17_000).into());
    e.insert("modes".into(), json!(["M17"]));
    let (plain, enc) = (letters(r.get("modules")), letters(r.get("encrypted")));
    let modules: Vec<Value> = plain
        .union(&enc)
        .map(|l| if enc.contains(l) { json!({"module": l, "modes": ["M17"], "encrypted": true}) } else { json!({"module": l, "modes": ["M17"]}) })
        .collect();
    if !modules.is_empty() {
        e.insert("modules".into(), modules.into());
    }
    Value::Object(e)
}

const MODE_ORDER: [&str; 7] = ["DMR", "DSTAR", "FUSION", "NXDN", "P25", "M17", "ANALOG"];
const PROTOCOLS: [&str; 3] = ["DPLUS", "DEXTRA", "DCS"];

/// DVRef's URF mode names: the mode key and D-STAR protocol.
fn dvref_mode(name: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match name {
        "DMR" => ("DMR", None),
        "D-Star (DPlus)" => ("DSTAR", Some("DPLUS")),
        "D-Star (DExtra)" => ("DSTAR", Some("DEXTRA")),
        "D-Star (DCS)" => ("DSTAR", Some("DCS")),
        "M17" => ("M17", None),
        "NXDN" => ("NXDN", None),
        "P25" => ("P25", None),
        "YSF" => ("FUSION", None),
        _ => return None,
    })
}

fn ordered(set: &BTreeSet<&str>, order: &[&str]) -> Vec<String> {
    order.iter().filter(|m| set.contains(*m)).map(|m| m.to_string()).collect()
}

/// urfd's and xlxd's standard ports for the modes a reflector serves.
fn ports_for(modes: &BTreeSet<&str>, protocols: &BTreeSet<&str>) -> Map<String, Value> {
    let std = |k: &str| match k {
        "DCS" => 30_051,
        "DPLUS" => 20_001,
        "DEXTRA" => 30_001,
        "DMR" => 62_030,
        "YSF" => 42_000,
        "NXDN" => 41_400,
        "P25" => 41_000,
        _ => 17_000,
    };
    let mut p = Map::new();
    for k in ordered(protocols, &PROTOCOLS) {
        p.insert(k.clone(), std(&k).into());
    }
    for m in ordered(modes, &MODE_ORDER) {
        let k = if m == "FUSION" { "YSF".to_owned() } else { m };
        if k != "DSTAR" && k != "ANALOG" {
            p.insert(k.clone(), std(&k).into());
        }
    }
    p
}

fn urf(r: &Value) -> Value {
    let mut e = common(r, None);
    e.insert("id".into(), text(r.get("designator")).map(|d| format!("URF{}", d.to_ascii_uppercase())).unwrap_or_default().into());
    let (mut modes, mut protocols) = (BTreeSet::new(), BTreeSet::new());
    for name in r.get("enabled_modes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        if let Some((m, p)) = dvref_mode(name) {
            modes.insert(m);
            protocols.extend(p);
        }
    }
    // Merge repeated letters; `All` means every mode the entry serves (filled in below).
    // Per letter: its modes, whether a row said `All`, description, transcode.
    type Merged<'m> = (BTreeSet<&'m str>, bool, Option<String>, Option<bool>);
    let mut merged: BTreeMap<String, Merged> = BTreeMap::new();
    for row in r.get("modules").and_then(Value::as_array).into_iter().flatten() {
        let Some(l) = text(row.get("module")).map(|m| m.to_ascii_uppercase()).filter(|m| m.len() == 1 && m.chars().all(|c| c.is_ascii_uppercase())) else {
            continue;
        };
        let m = merged.entry(l).or_default();
        match row.get("mode").and_then(Value::as_str) {
            Some("All") => m.1 = true,
            Some(name) => {
                if let Some((mode, p)) = dvref_mode(name) {
                    m.0.insert(mode);
                    modes.insert(mode);
                    protocols.extend(p);
                }
            }
            None => {}
        }
        m.2 = m.2.take().or_else(|| clean_text(row.get("description")));
        if let Some(t) = row.get("transcode").and_then(Value::as_bool) {
            m.3 = Some(m.3.unwrap_or(false) || t);
        }
    }
    e.insert("port".into(), 17_000.into());
    let ports = ports_for(&modes, &protocols);
    if !ports.is_empty() {
        e.insert("ports".into(), Value::Object(ports));
    }
    e.insert("modes".into(), json!(ordered(&modes, &MODE_ORDER)));
    if !protocols.is_empty() {
        e.insert("dstar_protocols".into(), json!(ordered(&protocols, &PROTOCOLS)));
    }
    let modules: Vec<Value> = merged
        .into_iter()
        .map(|(l, (ms, all, desc, transcode))| {
            let mut m = Map::new();
            m.insert("module".into(), l.into());
            let ms = if all { modes.clone() } else { ms };
            if !ms.is_empty() {
                m.insert("modes".into(), json!(ordered(&ms, &MODE_ORDER)));
            }
            put(&mut m, "description", desc);
            put(&mut m, "transcode", transcode);
            Value::Object(m)
        })
        .collect();
    if !modules.is_empty() {
        e.insert("modules".into(), modules.into());
    }
    Value::Object(e)
}

/// One VEX server's detail record (`None` when it is not listed).
fn vex(s: &Value) -> Option<Value> {
    if s.get("is_listed") == Some(&Value::Bool(false)) {
        return None;
    }
    let name = text(s.get("name"))?;
    let mut e = Map::new();
    e.insert("id".into(), name.clone().into());
    e.insert("name".into(), name.into());
    put(&mut e, "description", clean_text(s.get("description")));
    put(&mut e, "country", text(s.get("country")).filter(|c| c.len() == 2).map(|c| c.to_ascii_uppercase()));
    put(&mut e, "url", text(s.get("url")));
    put(&mut e, "sponsor", text(s.get("sponsor")));
    put(&mut e, "last_verified_at", text(s.get("last_verified_at")));
    let (mut instances, mut modes, mut protocols) = (Vec::new(), BTreeSet::new(), BTreeSet::new());
    for raw in s.get("instances").and_then(Value::as_array).into_iter().flatten() {
        if raw.get("is_listed") == Some(&Value::Bool(false)) {
            continue;
        }
        let mode = match raw.get("mode").and_then(Value::as_str).map(str::to_ascii_uppercase).as_deref() {
            Some("DMR") => "DMR",
            Some("DSTAR") => "DSTAR",
            Some("M17") => "M17",
            Some("NXDN") => "NXDN",
            Some("P25") => "P25",
            Some("YSF") => "FUSION",
            Some("VAFM") => "ANALOG",
            _ => continue,
        };
        let host = text(raw.get("effective_dns"))
            .or_else(|| ip(raw.get("effective_ipv4")))
            .or_else(|| text(raw.get("dns")))
            .or_else(|| ip(raw.get("ipv4")))
            .or_else(|| ip(raw.get("cached_ipv4")))
            .or_else(|| ip(raw.get("effective_ipv6")))
            .or_else(|| ip(raw.get("ipv6")))
            .or_else(|| ip(raw.get("cached_ipv6")));
        let mut base = Map::new();
        base.insert("mode".into(), mode.into());
        base.insert("id".into(), text(raw.get("designator")).unwrap_or_default().into());
        put(&mut base, "host", host.map(|h| h.to_ascii_lowercase().trim_end_matches('.').to_owned()));
        put(&mut base, "ipv4", ip(raw.get("effective_ipv4")).or_else(|| ip(raw.get("ipv4"))).or_else(|| ip(raw.get("cached_ipv4"))));
        put(&mut base, "ipv6", ip(raw.get("effective_ipv6")).or_else(|| ip(raw.get("ipv6"))).or_else(|| ip(raw.get("cached_ipv6"))));
        let module_key = match mode {
            "DMR" => "dmr_modules",
            "DSTAR" => "dstar_modules",
            "M17" => "m17_modules",
            _ => "",
        };
        let mods: Vec<String> = letters(raw.get(module_key)).into_iter().collect();
        if !mods.is_empty() {
            base.insert("modules".into(), json!(mods));
        }
        modes.insert(mode);
        if mode == "DSTAR" {
            let wanted: BTreeSet<String> = raw.get("dstar_modes").and_then(Value::as_array).into_iter().flatten().filter_map(|p| text(Some(p))).map(|p| p.to_ascii_uppercase()).collect();
            for p in PROTOCOLS.iter().filter(|p| wanted.contains(**p)) {
                let mut i = base.clone();
                put(&mut i, "port", raw.get(format!("dstar_{}_port", p.to_ascii_lowercase())).and_then(Value::as_u64));
                i.insert("dstar_protocols".into(), json!([p]));
                instances.push(Value::Object(i));
                protocols.insert(*p);
            }
            continue;
        }
        put(&mut base, "port", raw.get("port").and_then(Value::as_u64));
        if mode == "ANALOG" {
            base.insert("protocol".into(), "VAFM".into());
            put(&mut base, "tcp_port", raw.get("tcp_port").and_then(Value::as_u64));
        }
        instances.push(Value::Object(base));
    }
    e.insert("modes".into(), json!(ordered(&modes, &MODE_ORDER)));
    if !protocols.is_empty() {
        e.insert("dstar_protocols".into(), json!(ordered(&protocols, &PROTOCOLS)));
    }
    e.insert("instances".into(), instances.into());
    e.insert("details_fetched_at".into(), now_iso().into());
    Some(Value::Object(e))
}

/// The XLX directory's not-quite-XML list: each `<reflector>` block and each
/// field is read on its own; reflectors silent for 30 days are left out.
pub fn xlx(body: &str, now: i64) -> Vec<Value> {
    let field = |block: &str, name: &str| -> Option<String> {
        let lower = block.to_ascii_lowercase();
        let start = lower.find(&format!("<{name}>"))? + name.len() + 2;
        let end = start + lower[start..].find(&format!("</{name}>"))?;
        let t = unescape(block[start..end].trim());
        (!t.is_empty()).then_some(t)
    };
    let mut out = Vec::new();
    let lower = body.to_ascii_lowercase();
    let mut at = 0;
    while let Some(s) = lower[at..].find("<reflector>") {
        let start = at + s + "<reflector>".len();
        let Some(e) = lower[start..].find("</reflector>") else { break };
        let block = &body[start..start + e];
        at = start + e;
        let Some(name) = field(block, "name").map(|n| n.to_ascii_uppercase()).filter(|n| n.len() == 6 && n.starts_with("XLX")) else { continue };
        let contact: i64 = field(block, "lastcontact").and_then(|c| c.parse().ok()).unwrap_or(0);
        if now - contact > 30 * 86_400 {
            continue;
        }
        let Some(ipv4) = field(block, "lastip").filter(|i| i.parse::<std::net::Ipv4Addr>().is_ok()) else { continue };
        let mut e = Map::new();
        e.insert("id".into(), name.into());
        put(&mut e, "description", clean_text(field(block, "comment").map(Value::String).as_ref()));
        put(&mut e, "country_name", field(block, "country"));
        e.insert("host".into(), ipv4.clone().into());
        e.insert("ipv4".into(), ipv4.into());
        e.insert("port".into(), 30_051.into());
        e.insert("ports".into(), json!({"DCS": 30051, "DPLUS": 20001, "DEXTRA": 30001, "DMR": 62030, "YSF": 42000}));
        e.insert("modes".into(), json!(["DMR", "DSTAR", "FUSION"]));
        e.insert("dstar_protocols".into(), json!(["DPLUS", "DEXTRA", "DCS"]));
        put(&mut e, "url", field(block, "dashboardurl"));
        if contact > 0 {
            e.insert("last_verified_at".into(), iso(contact).into());
        }
        out.push(Value::Object(e));
    }
    out
}

// --------------------------------------------------------------- DMR networks

fn valid_port(s: &str) -> Option<u64> {
    s.trim().parse::<u64>().ok().filter(|p| (1..=65_535).contains(p))
}

fn server(id: &str, name: &str, host: &str, port: u64, password: Option<&str>) -> Value {
    let mut s = Map::new();
    s.insert("id".into(), id.into());
    s.insert("name".into(), name.into());
    s.insert("host".into(), host.into());
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        s.insert("ipv4".into(), host.into());
    }
    s.insert("port".into(), port.into());
    put(&mut s, "password", password.filter(|p| !p.is_empty()));
    Value::Object(s)
}

fn sorted(mut servers: Vec<Value>) -> Vec<Value> {
    servers.sort_by_key(|s| s["name"].as_str().unwrap_or("").to_lowercase());
    servers
}

/// A FreeSTAR directory server: host, port, password.
type FreestarServer = (String, Option<u64>, Option<String>);
/// A `SystemX_Hosts.txt` row: label, host, password, port.
type SystemxRow = (String, String, Option<String>, Option<u64>);

/// FreeSTAR's directory: its DMR servers.
fn freestar_api(body: &[u8]) -> Option<Vec<FreestarServer>> {
    let doc: Value = serde_json::from_slice(body).ok()?;
    Some(
        doc.get("servers")?
            .as_array()?
            .iter()
            .filter(|s| s.get("mode").and_then(Value::as_str) == Some("dmr") && s.get("kind").and_then(Value::as_str) == Some("server"))
            .filter_map(|s| Some((text(s.get("hostname"))?.to_ascii_lowercase(), s.get("port").and_then(Value::as_u64), text(s.get("password")))))
            .collect(),
    )
}

/// `SystemX_Hosts.txt`: `Country,IP/Hostname,Password,Port` rows.
fn systemx_hosts(text: &str) -> Vec<SystemxRow> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let p: Vec<&str> = l.split(',').map(str::trim).collect();
            (p.len() == 4 && !p[1].is_empty()).then(|| (p[0].to_owned(), p[1].to_ascii_lowercase(), (!p[2].is_empty()).then(|| p[2].to_owned()), valid_port(p[3])))
        })
        .collect()
}

fn systemx(api: Option<&[FreestarServer]>, hosts: Option<&[SystemxRow]>) -> Option<Value> {
    // Per host: label, port, password.
    type Joined = (Option<String>, Option<u64>, Option<String>);
    let mut merged: BTreeMap<String, Joined> = BTreeMap::new();
    for (label, host, pw, port) in hosts.unwrap_or_default() {
        merged.insert(host.clone(), (Some(label.clone()).filter(|l| !l.is_empty()), *port, pw.clone()));
    }
    for (host, port, pw) in api.unwrap_or_default() {
        let m = merged.entry(host.clone()).or_default();
        m.1 = port.or(m.1);
        m.2 = pw.clone().or(m.2.take());
    }
    let servers: Vec<Value> = merged
        .iter()
        .filter_map(|(host, (label, port, pw))| Some(server(host, label.as_deref().unwrap_or(host), host, (*port)?, pw.as_deref())))
        .collect();
    (!servers.is_empty()).then(|| json!({"id": "systemx", "name": "SystemX (FreeSTAR)", "tier": "major", "protocol": "HOMEBREW",
        "url": "https://freestar.network/", "servers": sorted(servers)}))
}

/// ADN Systems' `name,number,host,password,port` list.
fn adn(text: &str) -> Option<Value> {
    let servers: Vec<Value> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let p: Vec<&str> = l.split(',').map(str::trim).collect();
            if p.len() != 5 || p[0].is_empty() || p[2].is_empty() {
                return None;
            }
            let name = p[0].replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ");
            Some(server(if p[1].is_empty() { p[2] } else { p[1] }, &name, &p[2].to_ascii_lowercase(), valid_port(p[4])?, Some(p[3])))
        })
        .collect();
    (!servers.is_empty()).then(|| json!({"id": "adn", "name": "ADN Systems", "tier": "major", "protocol": "HOMEBREW", "url": "https://adn.systems/", "servers": sorted(servers)}))
}

/// A DNS name or a public IP address that could be a server.
fn usable_host(h: &str) -> bool {
    match h.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => {
            // Private, local and public resolvers (`8.8.8.8` was once listed as a server) are not servers.
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_documentation()
                || ["8.8.8.8", "8.8.4.4", "1.1.1.1", "1.0.0.1", "9.9.9.9"].contains(&h))
        }
        Ok(std::net::IpAddr::V6(a)) => !(a.is_loopback() || a.is_unspecified()),
        Err(_) => {
            h.contains('.')
                && !h.replace('.', "").chars().all(|c| c.is_ascii_digit())
                && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        }
    }
}

/// DVRef's DMR networks, cleaned as the list service does: no SystemX, FreeDMR, ADN or DMR+/IPSC2
/// networks (covered elsewhere or not available here), no reflectors' DMR
/// sides, no servers without a port or a usable public host.
fn dvref_networks(records: &[Value], reflector_hosts: &HashSet<String>, reflector_ids: &HashSet<String>) -> Vec<Value> {
    const COVERED: [&str; 5] = ["systemx", "cq-uk-dmr-master", "scotland", "system-x-guatemala", "freedmr-network"];
    let mut taken: HashSet<String> = ["systemx", "adn", "dmrplus", "vkdmr"].into_iter().map(String::from).collect();
    let mut out = Vec::new();
    for r in records {
        let name = text(r.get("network")).unwrap_or_default();
        let slug = text(r.get("slug")).unwrap_or_default().to_ascii_lowercase();
        let both = format!("{name} {}", text(r.get("url")).unwrap_or_default());
        let lname = name.to_ascii_lowercase();
        let is_adn = both.contains("adn.systems") || both.contains("adn-systems") || both.split_whitespace().any(|w| w == "ADN") || both.contains("FD_ADN");
        if COVERED.contains(&slug.as_str()) || is_adn || lname.trim_start().starts_with("ipsc2") || slug.starts_with("ipsc2") {
            continue;
        }
        let named_reflector = name
            .to_ascii_uppercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w.len() == 6 && (w.starts_with("XLX") || w.starts_with("URF")) && reflector_ids.contains(w));
        if named_reflector {
            continue;
        }
        let servers: Vec<Value> = r
            .get("servers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|s| {
                let port = s.get("port").and_then(Value::as_u64).filter(|p| (1..=65_535).contains(p))?;
                let ipv4 = ip(s.get("ipv4")).filter(|i| !i.contains(':'));
                let host = text(s.get("dns")).map(|d| d.to_ascii_lowercase().trim_end_matches('.').to_owned()).or(ipv4.clone())?;
                if !usable_host(&host) || host.ends_with("adn.systems") || reflector_hosts.contains(&host) || ipv4.as_ref().is_some_and(|i| reflector_hosts.contains(i)) {
                    return None;
                }
                let mut v = server(&text(s.get("slug")).unwrap_or_else(|| host.clone()), &text(s.get("server")).unwrap_or_else(|| host.clone()), &host, port, None);
                put(v.as_object_mut()?, "ipv4", ipv4);
                put(v.as_object_mut()?, "ipv6", ip(s.get("ipv6")));
                put(v.as_object_mut()?, "country", text(s.get("country")).filter(|c| c.len() == 2).map(|c| c.to_ascii_uppercase()));
                Some(v)
            })
            .collect();
        if servers.is_empty() {
            continue;
        }
        let mut id = if slug.is_empty() { lname.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_owned() } else { slug.clone() };
        if taken.contains(&id) {
            id.push_str("-dvref");
        }
        taken.insert(id.clone());
        let ipsc3 = lname.trim_start().starts_with("ipsc3") || slug.starts_with("ipsc3");
        let mut n = Map::new();
        n.insert("id".into(), id.clone().into());
        n.insert("name".into(), if name.is_empty() { id.into() } else { name.into() });
        n.insert("tier".into(), "other".into());
        n.insert("protocol".into(), if ipsc3 { "DMRPLUS" } else { "HOMEBREW" }.into());
        put(&mut n, "description", clean_text(r.get("description")));
        put(&mut n, "url", text(r.get("url")));
        put(&mut n, "sponsor", text(r.get("sponsor")));
        n.insert("servers".into(), sorted(servers).into());
        out.push(Value::Object(n));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reflist;

    fn dvref_doc(key: &str, items: Value) -> Vec<u8> {
        json!({"status": "success", "_dvref_metadata": {"attribution": "Reflector data provided by DVRef", "license": {"url": "https://creativecommons.org/licenses/by/4.0/"}},
               "data": {key: items}})
        .to_string()
        .into_bytes()
    }

    fn fake(url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>, String> {
        if url.starts_with(DVREF) {
            assert!(headers.contains(&("X-DVRef-Callsign", "VK2AMV")) && headers.contains(&("X-DVRef-Contact", CONTACT)));
        }
        let path = url.strip_prefix(DVREF).unwrap_or(url);
        Ok(match path {
            p if p.starts_with("ysf/") => dvref_doc("reflectors", json!([
                {"designator": "00029", "name": "Australia", "country": "AU", "dns": "YSF.Example.", "ipv4": "203.0.113.29", "port": 42001,
                 "description": "<p>Hello &amp; welcome</p>", "use_xx_prefix": false, "refcheck_protocol_abuse": true},
                {"designator": "00030", "name": "EUROPELINK", "ipv4": "203.0.113.30", "description": "", "extended_description": "<b>Big</b> link", "use_xx_prefix": true}])),
            p if p.starts_with("nxdn/") => dvref_doc("reflectors", json!([{"designator": 10200, "ipv4": "203.0.113.2"}])),
            p if p.starts_with("mrefd/") => dvref_doc("reflectors", json!([{"designator": "aus", "dns": "m17.example", "modules": ["A", "B"], "encrypted": ["B", "C"]}])),
            p if p.starts_with("urfd/") => dvref_doc("reflectors", json!([{"designator": "307", "dns": "urf.example", "enabled_modes": ["DMR", "D-Star (DCS)"],
                "modules": [{"module": "A", "mode": "All", "transcode": true}, {"module": "B", "mode": "YSF"}, {"module": "B", "mode": "M17"}]}])),
            "vex/servers/" => dvref_doc("servers", json!([{"name": "VEX-JET", "slug": "vex-jet"}, {"name": "Hidden", "slug": "hidden"}])),
            "vex/servers/vex-jet/" => json!({"status": "success", "data": {"server": {"name": "VEX-JET", "country": "us", "instances": [
                {"mode": "M17", "designator": "JET", "effective_dns": "vex.example", "port": 17002, "m17_modules": ["A", "B"]},
                {"mode": "DSTAR", "designator": "XRF123", "effective_ipv4": "203.0.113.9", "dstar_modes": ["DEXTRA"], "dstar_dextra_port": 30092, "dstar_modules": ["A"]},
                {"mode": "VAFM", "designator": "VAFM-JET", "effective_dns": "vex.example", "port": 43000, "tcp_port": 43001},
                {"mode": "YSF", "designator": "x", "is_listed": false}]}}}).to_string().into_bytes(),
            "vex/servers/hidden/" => json!({"status": "success", "data": {"server": {"name": "Hidden", "is_listed": false}}}).to_string().into_bytes(),
            p if p.starts_with("dmr/networks") => dvref_doc("networks", json!([
                {"network": "Tiny Net", "slug": "tiny", "servers": [{"server": "Tiny-1", "dns": "tiny.example", "port": 62031, "country": "nz"},
                                                                     {"server": "NoPort", "dns": "np.example"},
                                                                     {"server": "Private", "ipv4": "192.168.1.2", "port": 62031},
                                                                     {"server": "XLX side", "ipv4": "203.0.113.50", "port": 62030}]},
                {"network": "IPSC3", "slug": "ipsc3", "servers": [{"server": "IPSC3-UK", "dns": "uk.ipsc3.example", "port": 55555}]},
                {"network": "IPSC2-DL", "slug": "ipsc2-dl", "servers": [{"server": "x", "dns": "dl.example", "port": 55555}]},
                {"network": "SystemX", "slug": "systemx", "servers": [{"server": "x", "dns": "sx.example", "port": 62031}]},
                {"network": "ADN Spain", "url": "https://adn.systems", "servers": [{"server": "x", "dns": "a.example", "port": 62031}]},
                {"network": "DMR XLX026", "servers": [{"server": "x", "dns": "x26.example", "port": 62030}]},
                {"network": "Empty", "slug": "empty", "servers": []}])),
            p if p == XLX_URL => "<reflectorlist><reflector><name>XLX307</name><lastip>203.0.113.50</lastip><lastcontact>1764800000</lastcontact>\
                <country>Australia</country><comment>DStar <> DMR & more</comment><dashboardurl>http://xlx307.example</dashboardurl></reflector>\
                <reflector><name>XLX999</name><lastip>203.0.113.99</lastip><lastcontact>1000</lastcontact></reflector></reflectorlist>".as_bytes().to_vec(),
            p if p == FREESTAR_API => json!({"servers": [{"mode": "dmr", "kind": "server", "hostname": "Europe.Freestar.network", "port": 62031, "password": "passw0rd", "country": "EU"},
                                                          {"mode": "tetra", "kind": "server", "hostname": "tetra.example"}]}).to_string().into_bytes(),
            p if p == FREESTAR_HOSTS => b"# header\nEurope,europe.freestar.network,old,62031\nCQUK,dmr.cq-uk.uk,cqukdmr,62031\n".to_vec(),
            p if p == ADN_CSV => b"ADN_2131_Andorra,2131,2131.adn.systems,passw0rd,62031\r\nbad,row\r\n".to_vec(),
            other => return Err(format!("unexpected {other}")),
        })
    }

    fn builder<'a>(get: &'a Get<'a>) -> Builder<'a> {
        let mut b = Builder::new(get, "VK2AMV");
        b.wait = Box::new(|_| {});
        b
    }

    #[test]
    fn dvref_reflector_lists_come_out_in_the_service_format() {
        let get: &Get = &fake;
        let b = builder(get);
        let none = HashSet::new();
        let (y, n) = b.build("ysf.json", &none, &none).unwrap();
        assert_eq!(n, 2);
        let e = reflist::entries("ysf.json", &y);
        assert_eq!((e[0].id.as_str(), e[0].host.as_str(), e[0].port), ("00029", "ysf.example", Some(42001)));
        assert_eq!(e[0].description.as_deref(), Some("Hello & welcome"));
        assert_eq!(e[0].flags, ["protocol_abuse"]);
        assert_eq!((e[1].ysf_name(), e[1].description.as_deref()), ("XX-EUROPELINK".to_string(), Some("Big link")));
        assert!(y.contains("\"licence\":\"CC BY 4.0\""));

        let (t, _) = b.build("nxdn.json", &none, &none).unwrap();
        assert_eq!(reflist::entries("nxdn.json", &t)[0].port, Some(41_400));
        let (t, _) = b.build("m17.json", &none, &none).unwrap();
        let m = &reflist::entries("m17.json", &t)[0];
        assert_eq!((m.id.as_str(), m.module_letters("M17").as_str()), ("M17-AUS", "A"));
        assert_eq!(m.modules.len(), 3, "encrypted modules are listed, marked");

        let (t, _) = b.build("urf.json", &none, &none).unwrap();
        let u = &crate::urf::parse(&t)[0];
        assert_eq!(u.name, "URF307");
        assert!(u.serves("DMR") && u.serves("DSTAR") && u.serves("FUSION") && u.serves("M17"));
        // `All` is every mode the entry serves, including those only a module names.
        assert_eq!(u.modules_for("FUSION"), vec!['A', 'B']);
        assert_eq!(u.modules_for("DMR"), vec!['A']);
        assert_eq!((u.port_for("DCS"), u.port_for("DMR")), (30_051, 62_030));

        let (t, n) = b.build("vex.json", &none, &none).unwrap();
        assert_eq!(n, 1, "unlisted servers are left out");
        let v = crate::vex::parse(&t);
        let d = crate::vex::find(&v, "DSTAR", "VEX-JET").unwrap();
        assert_eq!(d.instance.port, 30_092);
        assert_eq!(crate::vex::find(&v, "M17", "VEX-JET").unwrap().instance.port, 17_002);
        assert!(crate::vex::find(&v, "ANALOG", "VEX-JET").is_some());
        assert!(crate::vex::find(&v, "FUSION", "VEX-JET").is_none());
    }

    #[test]
    fn xlx_directory_is_read_leniently_and_silent_reflectors_dropped() {
        let e = xlx(std::str::from_utf8(&fake(XLX_URL, &[]).unwrap()).unwrap(), 1_764_900_000);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0]["id"], "XLX307");
        assert_eq!(e[0]["description"], "DStar <> DMR & more");
        assert_eq!(e[0]["ports"]["DMR"], 62030);
    }

    #[test]
    fn dmr_networks_join_systemx_adn_and_the_cleaned_long_tail() {
        let get: &Get = &fake;
        let b = builder(get);
        let hosts: HashSet<String> = ["203.0.113.50".to_string()].into();
        let ids: HashSet<String> = ["XLX026".to_string()].into();
        let (t, n) = b.build("dmr-networks.json", &hosts, &ids).unwrap();
        let nets = reflist::networks(&t);
        let names: Vec<&str> = nets.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(n, 4);
        assert_eq!(names, ["adn", "ipsc3", "systemx", "tiny"]);
        let sx = &nets[2];
        assert_eq!(sx.servers.len(), 2);
        let eu = sx.servers.iter().find(|s| s.host == "europe.freestar.network").unwrap();
        assert_eq!((eu.name.as_str(), eu.password.as_deref()), ("Europe", Some("passw0rd")), "API wins on the password");
        assert_eq!(nets[0].servers[0].name, "ADN 2131 Andorra");
        assert!(nets[1].is_dmrplus() && !nets[1].is_major());
        assert_eq!(nets[3].servers.len(), 1, "no port, private address and reflector sides dropped");
        assert_eq!(nets[3].servers[0].password, None);
    }

    #[test]
    fn dvref_requests_after_the_burst_are_spaced() {
        let waits = std::cell::RefCell::new(Vec::new());
        let get: &Get = &fake;
        let mut b = Builder::new(get, "VK2AMV");
        b.wait = Box::new(|s| waits.borrow_mut().push(s));
        let none = HashSet::new();
        for _ in 0..6 {
            b.build("nxdn.json", &none, &none).unwrap();
        }
        b.build("vex.json", &none, &none).unwrap();
        // 6 + the VEX list and one detail = 8 at once; the last detail waits.
        assert_eq!(*waits.borrow(), vec![65]);
    }

    #[test]
    fn clean_text_strips_tags_and_entities() {
        assert_eq!(clean_text(Some(&json!("<p>A&nbsp;&lt;b&gt;  B</p>\n<br>C &#38; D &bogus"))).as_deref(), Some("A <b> B C & D &bogus"));
        assert_eq!(clean_text(Some(&json!("  "))), None);
    }
}
