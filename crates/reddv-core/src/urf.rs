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

//! URF reflectors (urfd).
//!
//! One urfd reflector can serve D-STAR (DCS, DPlus, DExtra), DMR (MMDVM),
//! Fusion (YSF), NXDN, P25 and M17, but each operator chooses which, and
//! which modules exist. The list records both, so each mode only offers the
//! URF reflectors that serve it.
//!
//! The list is the RedDV list service's `urf.json` ([`crate::reflist`]): per-protocol ports, modules with their own modes, and the
//! same server's XLX or Vexillum name. Without it the hardware backend has
//! no URF reflectors; the simulated one uses [`placeholder`] entries, whose
//! hosts end in `.invalid` and never resolve.

use crate::reflist::Entry;

/// urfd's default ports per protocol (used when `ports` has none).
pub const DMR_PORT: u16 = 62_030;
pub const DCS_PORT: u16 = 30_051;
pub const YSF_PORT: u16 = 42_000;
pub const NXDN_PORT: u16 = 41_400;
pub const P25_PORT: u16 = 41_000;
pub const M17_PORT: u16 = 17_000;

#[derive(Debug, Clone)]
pub struct UrfReflector {
    pub name: String,
    pub host: String,
    pub entry: Entry,
}

impl UrfReflector {
    fn new(entry: Entry) -> UrfReflector {
        UrfReflector { name: entry.id.to_ascii_uppercase(), host: entry.address().to_owned(), entry }
    }

    pub fn serves(&self, mode_key: &str) -> bool {
        self.entry.serves(mode_key)
    }

    /// The modules offered for linking in a mode: those listed for it, or
    /// A–Z when the list gives none.
    pub fn modules_for(&self, mode_key: &str) -> Vec<char> {
        if self.entry.modules.is_empty() {
            return ('A'..='Z').collect();
        }
        self.entry.module_letters(mode_key).chars().collect()
    }

    /// The port for a mode key or D-STAR protocol, else urfd's default.
    pub fn port_for(&self, key: &str) -> u16 {
        let default = match key {
            "DMR" => DMR_PORT,
            "FUSION" | "YSF" => YSF_PORT,
            "NXDN" => NXDN_PORT,
            "P25" => P25_PORT,
            "M17" => M17_PORT,
            _ => DCS_PORT,
        };
        self.entry.port_for(key, default)
    }
}

/// The reflectors in `urf.json`'s text.
pub fn parse(json: &str) -> Vec<UrfReflector> {
    crate::reflist::entries(crate::reflist::URF, json).into_iter().map(UrfReflector::new).collect()
}

/// Stand-in entries for the simulated backend. Different mode sets show the
/// per-mode filtering.
pub fn placeholder() -> Vec<UrfReflector> {
    let e = |id: &str, modes: &[&str], modules: &str| {
        UrfReflector::new(Entry {
            id: id.into(),
            host: format!("{}.placeholder.invalid", id.to_ascii_lowercase()),
            modes: modes.iter().map(|m| m.to_string()).collect(),
            modules: modules.chars().map(|c| crate::reflist::Module { module: c.into(), ..Default::default() }).collect(),
            ..Default::default()
        })
    };
    vec![
        e("URF000", &["DMR", "DSTAR", "FUSION", "NXDN", "P25", "M17"], "ABCDEFGHIJ"),
        e("URF001", &["DMR", "FUSION"], "ABC"),
        e("URF002", &["DSTAR", "M17"], "ABCDE"),
        e("URF003", &["NXDN", "P25"], "A"),
    ]
}

/// The list from `lists.db` (empty when it has no `urf.json`).
pub fn load(lists: &crate::lists_db::ListsDb) -> Vec<UrfReflector> {
    parse(&lists.text(crate::reflist::URF))
}

/// Reflectors serving `mode_key`.
pub fn for_mode(list: &[UrfReflector], mode_key: &str) -> Vec<UrfReflector> {
    list.iter().filter(|r| r.serves(mode_key)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_modes_modules_and_ports_from_urf_json() {
        let l = parse(
            r#"{"format":"reddv-list","format_version":1,"list":"urf","entries":[
               {"id":"urf307","host":"urf307.example.org","port":17000,"modes":["DMR","DSTAR"],"ports":{"DMR":62031},
                "modules":[{"module":"A","modes":["DMR"]},{"module":"B"},{"module":"C","modes":["DSTAR"]}]},
               {"id":"URF9","ipv4":"192.0.2.9","modes":["P25"]}]}"#,
        );
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].name.as_str(), l[0].host.as_str()), ("URF307", "urf307.example.org"));
        assert!(l[0].serves("DMR") && l[0].serves("DSTAR") && !l[0].serves("FUSION"));
        assert_eq!(l[0].modules_for("DMR"), vec!['A', 'B']);
        assert_eq!(l[0].modules_for("DSTAR"), vec!['B', 'C']);
        assert_eq!((l[0].port_for("DMR"), l[0].port_for("DCS")), (62031, DCS_PORT));
        assert_eq!(l[1].host, "192.0.2.9");
        assert_eq!(l[1].modules_for("P25").len(), 26);
    }

    #[test]
    fn each_mode_sees_only_the_reflectors_that_serve_it() {
        let l = placeholder();
        let names = |m: &str| for_mode(&l, m).into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(names("DMR"), ["URF000", "URF001"]);
        assert_eq!(names("DSTAR"), ["URF000", "URF002"]);
        assert_eq!(names("P25"), ["URF000", "URF003"]);
        assert!(l.iter().all(|r| r.host.ends_with(".invalid")));
    }
}
