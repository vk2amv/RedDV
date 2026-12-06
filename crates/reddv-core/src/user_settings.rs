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

//! Operator selections and control state (mode, dial, reflectors, gains,
//! window position…), kept apart from Setup's settings
//! so a Setup reload never touches them. Stored in the `state`
//! table of `settings.db` ([`crate::settings_db`]).

use crate::model::{CallType, DStarFamily, FusionFamily, RxSlots};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gains {
    pub mic: i8,
    pub spk: i8,
}

const DEFAULT_GAINS: [Gains; crate::model::Mode::COUNT] = [
    Gains { mic: -5, spk: 3 },
    Gains { mic: 5, spk: 5 },
    Gains { mic: -5, spk: 5 },
    Gains { mic: -1, spk: 0 },
    Gains { mic: 0, spk: 0 },
    Gains { mic: 0, spk: 0 },
    Gains { mic: 0, spk: 0 },
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflectorChoice {
    pub name: String,
    pub module: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserSettings {
    /// Manual DMR destination (dial text).
    pub dial_text: String,
    pub dial_history: Vec<String>,
    pub call_type: CallType,
    pub dstar_family: DStarFamily,
    pub dstar_selection: BTreeMap<String, ReflectorChoice>,
    pub fusion_family: FusionFamily,
    pub ysf: String,
    pub fcs: ReflectorChoice,
    pub xlx_ysf: String,
    pub nxdn: String,
    /// Selected P25 reflector (talkgroup number).
    pub p25: String,
    /// Selected M17 reflector and module.
    pub m17: ReflectorChoice,
    /// Selected URF reflector per mode key (`FUSION`, `NXDN`, `P25`, `M17`).
    pub urf: BTreeMap<String, ReflectorChoice>,
    /// NXDN, P25 and M17 modes set to the URF family (by mode key).
    pub urf_family: Vec<String>,
    /// Selected Vexillum reflector per mode key (`FUSION`, `NXDN`, `P25`, `M17`).
    pub vex: BTreeMap<String, ReflectorChoice>,
    /// NXDN, P25 and M17 modes set to the Vexillum family (by mode key).
    pub vex_family: Vec<String>,
    /// Selected Vexillum server in DMR mode.
    pub vex_dmr: String,
    /// Analogue: `ASL` (AllStarLink) or `VAFM`.
    pub analog_family: String,
    /// AllStarLink node to connect to, and the ones used before (newest first).
    pub asl_node: String,
    pub asl_recent: Vec<String>,
    /// Selected VAFM server (by name).
    pub vafm_server: String,
    pub freedmr: String,
    pub systemx: String,
    pub tgif: String,
    pub adn: String,
    /// Selected DMR+ and VK-DMR masters (by name, from `dmr-networks.json`).
    pub dmrplus: String,
    pub vkdmr: String,
    /// The `other` network picked under *Other networks* (its id) and its server.
    pub dmr_other_network: String,
    pub dmr_other: String,
    /// Indexed by `Mode::index()`.
    pub gains: [Gains; crate::model::Mode::COUNT],
    pub vox_enabled: bool,
    pub vox_threshold: u32,
    pub vox_hang_ms: u32,
    pub speaker_mute: bool,
    /// Per-mode speaker mute, indexed by `Mode::index()`. A muted mode plays
    /// nothing and cannot transmit.
    pub mode_mute: [bool; crate::model::Mode::COUNT],
    pub aprs_recipients: Vec<String>,
    pub window_position: Option<(i32, i32)>,
    /// Sound devices by name; empty means the system default.
    pub sound_in: String,
    pub sound_out: String,
    /// Talkgroup entered on the BrandMeister talkgroup panel.
    pub bm_talkgroup: String,
    /// Selected XLX DMR host.
    pub xlx_dmr: String,
    /// Selected URF reflector in DMR mode.
    pub urf_dmr: String,
    /// Selected custom DMR server (by name).
    pub custom_dmr: String,
    /// Module chosen per XLX/URF reflector in DMR mode (`XLX001` → `D`).
    pub dmr_modules: BTreeMap<String, String>,
    /// DMR transmit slot (1 or 2); 0 uses the network default.
    pub tx_slot: u8,
    /// DMR slots played on the speaker.
    pub rx_slots: RxSlots,
    /// Plugin ids turned off by the operator.
    pub disabled_plugins: Vec<String>,
    /// Provider chosen per codec: `auto`, `device` or a plugin id.
    pub codec_provider: BTreeMap<String, String>,
    /// Providers switched off for a codec, as `provider:codec`.
    pub codec_off: Vec<String>,
    /// Plugin manifests outside the plugins folder.
    pub plugin_manifests: Vec<String>,
}

impl UserSettings {
    /// Put an AllStarLink node at the front of the recent list (at most 20).
    pub fn remember_node(&mut self, node: &str) {
        let node = node.trim();
        if node.is_empty() {
            return;
        }
        self.asl_recent.retain(|n| n != node);
        self.asl_recent.insert(0, node.to_owned());
        self.asl_recent.truncate(20);
    }
}

impl Default for UserSettings {
    fn default() -> Self {
        let choice = |n: &str, m: &str| ReflectorChoice { name: n.into(), module: m.into() };
        let mut dstar = BTreeMap::new();
        dstar.insert("REF".into(), choice("REF001", "A"));
        dstar.insert("DCS".into(), choice("DCS001", "B"));
        dstar.insert("XRF".into(), choice("XRF001", "C"));
        dstar.insert("XLX".into(), choice("XLX001", "B"));
        dstar.insert("JPN".into(), choice("JP3YIX", "B"));
        UserSettings {
            // Out of the box: TG 505 (Australia), a group call.
            dial_text: "505".into(),
            dial_history: vec!["505".into()],
            call_type: CallType::Group,
            // Open item: the shipped default family is JPN, which only exists in
            // the Japanese UI. RedDV starts on REF, the English fallback.
            dstar_family: DStarFamily::REF,
            dstar_selection: dstar,
            fusion_family: FusionFamily::YSF,
            ysf: "EUROPELINK".into(),
            fcs: choice("FCS004", "01"),
            xlx_ysf: String::new(),
            nxdn: "710".into(),
            p25: "10200".into(),
            m17: choice("", "A"),
            urf: BTreeMap::new(),
            urf_family: Vec::new(),
            vex: BTreeMap::new(),
            vex_family: Vec::new(),
            vex_dmr: String::new(),
            analog_family: "ASL".into(),
            asl_node: String::new(),
            asl_recent: Vec::new(),
            vafm_server: String::new(),
            freedmr: "EU".into(),
            systemx: String::new(),
            tgif: "TGIF".into(),
            adn: String::new(),
            dmrplus: String::new(),
            vkdmr: String::new(),
            dmr_other_network: String::new(),
            dmr_other: String::new(),
            // DMR, D-STAR, Fusion, NXDN, P25
            gains: DEFAULT_GAINS,
            vox_enabled: false,
            vox_threshold: 1000,
            vox_hang_ms: 3000,
            speaker_mute: false,
            mode_mute: [false; crate::model::Mode::COUNT],
            aprs_recipients: Vec::new(),
            window_position: None,
            sound_in: String::new(),
            sound_out: String::new(),
            bm_talkgroup: "91".into(),
            xlx_dmr: String::new(),
            urf_dmr: String::new(),
            custom_dmr: String::new(),
            dmr_modules: BTreeMap::new(),
            tx_slot: 0,
            rx_slots: RxSlots::Both,
            disabled_plugins: Vec::new(),
            codec_provider: BTreeMap::new(),
            codec_off: Vec::new(),
            plugin_manifests: Vec::new(),
        }
    }
}

impl UserSettings {
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("settings serialise")
    }

    pub fn dstar_choice(&self, family: DStarFamily) -> ReflectorChoice {
        let key = format!("{family:?}");
        self.dstar_selection
            .get(&key)
            .cloned()
            .unwrap_or(ReflectorChoice { name: String::new(), module: "A".into() })
    }

    /// Record a dialled destination at the front of the history (no duplicates, 10 max).
    pub fn remember_dial(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.dial_history.retain(|t| t != text);
        self.dial_history.insert(0, text.to_owned());
        self.dial_history.truncate(10);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn json_round_trip_and_tolerance() {
        let mut s = UserSettings::default();
        s.dial_text = "91".into();
        let back = UserSettings::from_json(&s.to_json());
        assert_eq!(back, s);
        // Missing fields take defaults; garbage yields defaults.
        let partial = UserSettings::from_json(r#"{"dialText":"505"}"#);
        assert_eq!(partial.dial_text, "505");
        assert_eq!(partial.vox_hang_ms, 3000);
        assert_eq!(UserSettings::from_json("not json"), UserSettings::default());
    }
}
