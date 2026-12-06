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

//! Readers for the RedDV list service's files (list format version 1).
//!
//! `ysf.json`, `nxdn.json`, `p25.json`, `m17.json`, `urf.json` and
//! `xlx.json` share the reflector entry; `dmr-networks.json` lists DMR
//! networks and their servers; `vex.json` is read by [`crate::vex`].
//! [`crate::lists`] has already checked each file's signature and hash
//! before it reaches `lists.db`.
//!
//! Readers follow the format's rules: optional fields may be missing,
//! unknown fields, mode keys and flags are ignored, and a file in another
//! format or version gives no entries.

use serde::Deserialize;
use std::collections::BTreeMap;

pub const YSF: &str = "ysf.json";
pub const NXDN: &str = "nxdn.json";
pub const P25: &str = "p25.json";
pub const M17: &str = "m17.json";
pub const URF: &str = "urf.json";
pub const XLX: &str = "xlx.json";
pub const DMR_NETWORKS: &str = "dmr-networks.json";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Module {
    pub module: String,
    /// URF: the module's modes; `None` means every mode of the entry.
    pub modes: Option<Vec<String>>,
    pub description: Option<String>,
    pub transcode: Option<bool>,
    /// M17: RedDV cannot decode an encrypted module.
    pub encrypted: bool,
}

impl Module {
    pub fn letter(&self) -> Option<char> {
        self.module.chars().next().filter(char::is_ascii_uppercase)
    }

    pub fn serves(&self, mode_key: &str) -> bool {
        self.modes.as_ref().is_none_or(|m| m.iter().any(|x| x.eq_ignore_ascii_case(mode_key)))
    }
}

/// A reflector entry (ysf, nxdn, p25, m17, urf, xlx).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub country: Option<String>,
    pub country_name: Option<String>,
    pub region: Option<String>,
    pub host: String,
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    pub port: Option<u16>,
    pub modes: Vec<String>,
    pub modules: Vec<Module>,
    pub dstar_protocols: Vec<String>,
    pub ports: BTreeMap<String, u16>,
    pub default_module: Option<String>,
    pub international: Option<bool>,
    pub urf: Option<String>,
    pub vex: Option<String>,
    pub xlx: Option<String>,
    pub flags: Vec<String>,
}

impl Entry {
    /// Where to connect: the DNS name, else IPv4, else IPv6.
    pub fn address(&self) -> &str {
        [Some(self.host.as_str()), self.ipv4.as_deref(), self.ipv6.as_deref()].into_iter().flatten().find(|h| !h.trim().is_empty()).unwrap_or("")
    }

    pub fn serves(&self, mode_key: &str) -> bool {
        self.modes.iter().any(|m| m.eq_ignore_ascii_case(mode_key))
    }

    /// The port for a mode key (`DMR`, `FUSION`, …) or D-STAR protocol
    /// (`DCS`, `DPLUS`, `DEXTRA`) from `ports`, else `fallback`.
    pub fn port_for(&self, key: &str, fallback: u16) -> u16 {
        let key = if key.eq_ignore_ascii_case("FUSION") { "YSF" } else { key };
        self.ports.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, p)| *p).unwrap_or(fallback)
    }

    /// Module letters usable in `mode_key`: listed, serving the mode, not
    /// encrypted. Empty when the entry lists no modules (A–Z then).
    pub fn module_letters(&self, mode_key: &str) -> String {
        self.modules.iter().filter(|m| m.serves(mode_key) && !m.encrypted).filter_map(Module::letter).collect()
    }

    /// Every listed module is encrypted (M17): nothing RedDV can link to.
    pub fn fully_encrypted(&self) -> bool {
        !self.modules.is_empty() && self.modules.iter().all(|m| m.encrypted)
    }

    /// YSF display name (*YSF names*): `XX-` or the country code in front,
    /// unless the name already starts with two capitals and a hyphen.
    pub fn ysf_name(&self) -> String {
        let name = self.name.clone().unwrap_or_else(|| self.id.clone());
        let b = name.as_bytes();
        let prefixed = b.len() >= 3 && b[0].is_ascii_uppercase() && b[1].is_ascii_uppercase() && b[2] == b'-';
        let prefix = if self.international == Some(true) { Some("XX") } else { self.country.as_deref() };
        match prefix {
            Some(p) if !prefixed && !p.is_empty() => format!("{p}-{name}"),
            _ => name,
        }
    }

    /// One line for the main screen under the picker: name, place and the
    /// same server's other names.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let twins: Vec<&str> = [self.xlx.as_deref(), self.urf.as_deref(), self.vex.as_deref()].into_iter().flatten().collect();
        if let Some(n) = self.name.as_deref().filter(|n| !n.eq_ignore_ascii_case(&self.id) && !twins.iter().any(|t| t.eq_ignore_ascii_case(n))) {
            parts.push(n.to_owned());
        }
        let place: Vec<&str> = [self.region.as_deref(), self.country_name.as_deref()].into_iter().flatten().collect();
        if !place.is_empty() {
            parts.push(place.join(", "));
        }
        if let Some(d) = self.description.as_deref().filter(|d| !d.is_empty() && Some(*d) != self.name.as_deref()) {
            parts.push(d.to_owned());
        }
        if !twins.is_empty() {
            parts.push(format!("also {}", twins.join(", ")));
        }
        // RefCheck flags (YSF): shown, never hidden (list format, *Every list*).
        for f in &self.flags {
            match f.as_str() {
                "protocol_abuse" => parts.push("reported for protocol abuse (RefCheck)".into()),
                "fcs_cross_listed" => parts.push("also listed on FCS".into()),
                _ => {}
            }
        }
        parts.join(" · ")
    }

    /// A note when `module` serves several modes without transcoding: then
    /// only modes sharing a codec hear each other (list format, *Multi-mode
    /// reflectors*).
    pub fn transcode_note(&self, module: char) -> Option<String> {
        let m = self.modules.iter().find(|m| m.letter() == Some(module))?;
        let modes = m.modes.as_ref().map(Vec::len).unwrap_or(self.modes.len());
        (m.transcode == Some(false) && modes > 1).then(|| format!("module {module} does not transcode: only modes with the same codec hear each other"))
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    format: String,
    format_version: u32,
    #[serde(default)]
    list: String,
    #[serde(default = "Vec::new")]
    entries: Vec<T>,
}

fn read<T: serde::de::DeserializeOwned>(text: &str, list: &str) -> Vec<T> {
    match serde_json::from_str::<Envelope<T>>(text) {
        Ok(e) if e.format == "reddv-list" && e.format_version == 1 && (e.list.is_empty() || e.list == list) => e.entries,
        _ => Vec::new(),
    }
}

/// Entries of a reflector list file (`ysf.json`, …); empty if absent or
/// not format version 1. Entries without an `id` or address are dropped.
pub fn entries(file: &str, text: &str) -> Vec<Entry> {
    let list = file.strip_suffix(".json").unwrap_or(file);
    read::<Entry>(text, list).into_iter().filter(|e| !e.id.trim().is_empty() && !e.address().is_empty()).collect()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub host: String,
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    pub port: Option<u16>,
    pub country: Option<String>,
    pub country_name: Option<String>,
    /// The network's published password, when it publishes one.
    pub password: Option<String>,
}

impl Server {
    pub fn address(&self) -> &str {
        [Some(self.host.as_str()), self.ipv4.as_deref(), self.ipv6.as_deref()].into_iter().flatten().find(|h| !h.trim().is_empty()).unwrap_or("")
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Network {
    pub id: String,
    pub name: String,
    /// `major` or `other`.
    pub tier: String,
    /// `HOMEBREW` or `DMRPLUS`; anything else reads as `HOMEBREW`.
    pub protocol: String,
    pub description: Option<String>,
    pub url: Option<String>,
    pub servers: Vec<Server>,
}

impl Network {
    pub fn is_dmrplus(&self) -> bool {
        self.protocol.eq_ignore_ascii_case("DMRPLUS")
    }

    pub fn is_major(&self) -> bool {
        self.tier.eq_ignore_ascii_case("major")
    }

    /// The password to use with a server that publishes none: `PASSWORD`
    /// on DMR+ style networks, `passw0rd` elsewhere (*DMR networks and passwords*).
    pub fn default_password(&self) -> &'static str {
        if self.is_dmrplus() {
            "PASSWORD"
        } else {
            "passw0rd"
        }
    }
}

/// The networks of `dmr-networks.json`.
pub fn networks(text: &str) -> Vec<Network> {
    read::<Network>(text, "dmr-networks").into_iter().filter(|n| !n.id.trim().is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(list: &str, entries: &str) -> String {
        format!(r#"{{"format":"reddv-list","format_version":1,"list":"{list}","count":0,"entries":[{entries}],"future":1}}"#)
    }

    #[test]
    fn reads_entries_and_ignores_what_it_does_not_know() {
        let t = wrap(
            "urf",
            r#"{"id":"URF307","name":"Sydney","host":"urf.example","port":17000,"modes":["DSTAR","DMR","WARP"],
                "ports":{"DCS":30051,"DMR":62031,"YSF":42001},"xlx":"XLX307","new_field":[1],
                "modules":[{"module":"A","modes":["DMR","DSTAR"],"transcode":false},{"module":"B","modes":["M17"]},{"module":"C"}]},
               {"id":"","host":"x"},{"id":"URF9","modes":[]}"#,
        );
        let e = entries(URF, &t);
        assert_eq!(e.len(), 1);
        let u = &e[0];
        assert!(u.serves("dmr") && !u.serves("P25"));
        assert_eq!(u.port_for("DMR", 62030), 62031);
        assert_eq!(u.port_for("FUSION", 42000), 42001);
        assert_eq!(u.port_for("P25", 41000), 41000);
        assert_eq!(u.module_letters("DMR"), "AC");
        assert_eq!(u.module_letters("M17"), "BC");
        assert_eq!(u.summary(), "Sydney · also XLX307");
        assert_eq!(u.transcode_note('B'), None, "one mode only");
        assert!(u.transcode_note('A').unwrap().contains("does not transcode"));
        // Another list's file, another version, or junk: nothing.
        assert!(entries(YSF, &t).is_empty());
        assert!(entries(URF, &t.replace("\"format_version\":1", "\"format_version\":2")).is_empty());
        assert!(entries(URF, "not json").is_empty());
    }

    #[test]
    fn ysf_names_get_the_country_prefix() {
        let e = |name: &str, country: Option<&str>, intl: Option<bool>| Entry {
            id: "00001".into(),
            name: Some(name.into()),
            country: country.map(Into::into),
            international: intl,
            ..Default::default()
        };
        assert_eq!(e("HELLAS Zone A", Some("GR"), None).ysf_name(), "GR-HELLAS Zone A");
        assert_eq!(e("EUROPELINK", Some("DE"), Some(true)).ysf_name(), "XX-EUROPELINK");
        assert_eq!(e("ES-EA5RCZ", Some("ES"), None).ysf_name(), "ES-EA5RCZ");
        assert_eq!(e("Plain", None, None).ysf_name(), "Plain");
        let flagged = Entry { flags: vec!["protocol_abuse".into(), "new_flag".into()], ..e("Zone", Some("GR"), None) };
        assert_eq!(flagged.summary(), "Zone · reported for protocol abuse (RefCheck)");
    }

    #[test]
    fn m17_encrypted_modules_are_not_offered() {
        let t = wrap("m17", r#"{"id":"M17-ENC","host":"h","modes":["M17"],"modules":[{"module":"A","encrypted":true},{"module":"B"}]},
                               {"id":"M17-ALL","host":"h","modes":["M17"],"modules":[{"module":"A","encrypted":true}]}"#);
        let e = entries(M17, &t);
        assert_eq!(e[0].module_letters("M17"), "B");
        assert!(!e[0].fully_encrypted() && e[1].fully_encrypted());
    }

    #[test]
    fn dmr_networks_and_password_defaults() {
        let t = r#"{"format":"reddv-list","format_version":1,"list":"dmr-networks","entries":[
            {"id":"vkdmr","name":"VK-DMR","tier":"major","protocol":"DMRPLUS","servers":[{"id":"a","name":"IPSC2-Australia","host":"h","port":55555}]},
            {"id":"tiny","name":"Tiny","tier":"other","protocol":"SOMETHING","servers":[{"id":"b","name":"Tiny-1","host":"","ipv4":"1.2.3.4","port":62031,"password":"secret"}]}]}"#;
        let n = networks(t);
        assert_eq!(n.len(), 2);
        assert!(n[0].is_major() && n[0].is_dmrplus());
        assert_eq!(n[0].default_password(), "PASSWORD");
        assert!(!n[1].is_dmrplus());
        assert_eq!(n[1].default_password(), "passw0rd");
        assert_eq!(n[1].servers[0].address(), "1.2.3.4");
    }
}
