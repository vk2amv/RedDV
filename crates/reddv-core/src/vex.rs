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

//! Vexillum ("VEX") reflectors (<https://vexdv.io/>).
//!
//! One Vexillum server runs a separate instance per mode, each with its
//! own number or name, host, port and modules. RedDV reads them from the
//! list service's `vex.json` (list format version 1), stored in `lists.db` as [`FILE`]; until the service is
//! live the list is empty.
//!
//! How each mode connects, from Vexillum's reference pages:
//! - **DMR:** HomeBrew sign-in with the server's shared password; slot 2
//!   only; one talkgroup per instance (default 7); a private call to
//!   64001–64026 links module A–Z and 64000 unlinks.
//! - **D-STAR:** DExtra only, at the instance's port.
//! - **Fusion, NXDN, P25, M17:** the usual MMDVM reflector protocols at the
//!   instance's port.
//! - **Analog (VAFM):** [`crate::vafm`].

use serde::Deserialize;

pub const FILE: &str = "vex.json";

/// DMR on Vexillum: the talkgroup a module is linked with, `64000` unlinks.
pub const DMR_UNLINK_TG: u32 = 64_000;
/// The talkgroup Vexillum carries a module's traffic on by default.
pub const DMR_TALK_TG: u32 = 7;
/// Vexillum forwards slot-2 traffic only.
pub const DMR_SLOT: u8 = 2;

pub fn dmr_module_tg(module: Option<char>) -> u32 {
    match module {
        Some(m @ 'A'..='Z') => 64_001 + (m as u32 - 'A' as u32),
        _ => DMR_UNLINK_TG,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Instance {
    /// Mode key: `DMR`, `DSTAR`, `FUSION`, `NXDN`, `P25`, `M17`, `ANALOG`.
    pub mode: String,
    /// The number or name used in this mode (`JET`, `9512`).
    pub id: String,
    pub host: String,
    pub ipv4: String,
    pub ipv6: String,
    pub port: u16,
    /// Module letters offered (DMR, D-STAR, M17).
    pub modules: Vec<String>,
    pub dstar_protocols: Vec<String>,
    /// `ANALOG` only: which analog system (`VAFM`).
    pub protocol: String,
    /// `ANALOG` (VAFM): the TCP port when it differs from `port`.
    pub tcp_port: Option<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub country: String,
    pub country_name: String,
    pub description: String,
    pub instances: Vec<Instance>,
}

#[derive(Deserialize)]
struct ListFile {
    #[serde(default)]
    format: String,
    #[serde(default)]
    format_version: u32,
    #[serde(default)]
    entries: Vec<Server>,
}

/// Parse `vex.json`; anything else (or a later format version) gives no servers.
pub fn parse(text: &str) -> Vec<Server> {
    match serde_json::from_str::<ListFile>(text) {
        Ok(f) if f.format == "reddv-list" && f.format_version == 1 => f.entries,
        _ => Vec::new(),
    }
}

/// One instance a mode's picker can offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What the picker shows and the link target names: the server's id
    /// and, when it has several instances in this mode, the instance's.
    pub name: String,
    pub server: String,
    pub instance: Instance,
}

impl Instance {
    /// The address to connect to: the host name, else an address.
    pub fn address(&self) -> Option<&str> {
        [&self.host, &self.ipv4, &self.ipv6].into_iter().map(|s| s.trim()).find(|s| !s.is_empty())
    }

    pub fn module_letters(&self) -> String {
        self.modules.iter().filter_map(|m| m.chars().next()).filter(char::is_ascii_uppercase).collect()
    }
}

/// The instances serving `mode_key`, named for the picker.
pub fn for_mode(servers: &[Server], mode_key: &str) -> Vec<Choice> {
    let mut out = Vec::new();
    for s in servers {
        let here: Vec<&Instance> = s.instances.iter().filter(|i| i.mode.eq_ignore_ascii_case(mode_key) && i.address().is_some() && i.port != 0).collect();
        for i in &here {
            let name = if here.len() > 1 { format!("{} {}", s.id, i.id) } else { s.id.clone() };
            out.push(Choice { name, server: s.id.clone(), instance: (*i).clone() });
        }
    }
    out.sort_by_key(|c| c.name.to_ascii_uppercase());
    out
}

/// The instance a picker name stands for.
pub fn find(servers: &[Server], mode_key: &str, name: &str) -> Option<Choice> {
    for_mode(servers, mode_key).into_iter().find(|c| c.name.eq_ignore_ascii_case(name.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "format": "reddv-list", "format_version": 1, "list": "vex", "generated_at": "2026-12-03T00:00:00Z",
      "sources": [], "notice": "x", "count": 2,
      "entries": [
        { "id": "VEX-JET", "name": "VEX-JET", "country": "US", "modes": ["M17", "DMR", "ANALOG"],
          "instances": [
            { "mode": "M17", "id": "JET", "host": "vex.n6jet.com", "ipv4": "5.161.18.72", "port": 17002, "modules": ["A", "B", "C"] },
            { "mode": "DMR", "id": "9512", "host": "vex.n6jet.com", "port": 62031, "modules": ["A", "B"] },
            { "mode": "ANALOG", "id": "VAFM-JET", "host": "vex.n6jet.com", "port": 43000, "protocol": "VAFM", "tcp_port": 43001 },
            { "mode": "SOMETHINGNEW", "id": "x", "host": "h", "port": 1 }
          ] },
        { "id": "VEX-TWO", "instances": [
            { "mode": "P25", "id": "100", "ipv4": "192.0.2.1", "port": 41100 },
            { "mode": "P25", "id": "200", "ipv4": "192.0.2.1", "port": 41101 }
          ] }
      ] }"#;

    #[test]
    fn reads_the_list_format() {
        let s = parse(SAMPLE);
        assert_eq!(s.len(), 2);
        let m17 = for_mode(&s, "M17");
        assert_eq!(m17.len(), 1);
        assert_eq!((m17[0].name.as_str(), m17[0].instance.port, m17[0].instance.module_letters().as_str()), ("VEX-JET", 17002, "ABC"));
        let vafm = find(&s, "ANALOG", "vex-jet").unwrap();
        assert_eq!((vafm.instance.protocol.as_str(), vafm.instance.tcp_port), ("VAFM", Some(43001)));
        // Two instances of one mode on one server are told apart.
        let p25: Vec<String> = for_mode(&s, "P25").into_iter().map(|c| c.name).collect();
        assert_eq!(p25, vec!["VEX-TWO 100", "VEX-TWO 200"]);
        assert_eq!(find(&s, "P25", "VEX-TWO 200").unwrap().instance.address(), Some("192.0.2.1"));
    }

    #[test]
    fn other_formats_give_nothing() {
        assert!(parse("{}").is_empty());
        assert!(parse(&SAMPLE.replace("\"format_version\": 1", "\"format_version\": 2")).is_empty());
    }

    #[test]
    fn dmr_module_talkgroups() {
        assert_eq!(dmr_module_tg(Some('A')), 64_001);
        assert_eq!(dmr_module_tg(Some('Z')), 64_026);
        assert_eq!(dmr_module_tg(None), 64_000);
    }
}
