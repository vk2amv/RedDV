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

//! Shared domain identifiers.

use serde::{Deserialize, Serialize};

/// Radio/network modes. Idle is represented by `Option<Mode>::None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum Mode {
    #[serde(rename = "DMR")]
    Dmr,
    #[serde(rename = "DSTAR")]
    DStar,
    #[serde(rename = "FUSION")]
    Fusion,
    #[serde(rename = "NXDN")]
    Nxdn,
    /// Shown only while a vocoder plugin offers IMBE (`imbe-p25`).
    #[serde(rename = "P25")]
    P25,
    /// Codec2 voice; needs a Codec2 vocoder plugin (`codec2-3200`).
    #[serde(rename = "M17")]
    M17,
    /// Analogue FM linking networks (AllStarLink, VAFM): plain audio, no
    /// vocoder.
    #[serde(rename = "ANALOG")]
    Analog,
}

impl Mode {
    pub const ALL: [Mode; 7] = [Mode::Dmr, Mode::DStar, Mode::Fusion, Mode::Nxdn, Mode::P25, Mode::M17, Mode::Analog];
    pub const COUNT: usize = 7;

    /// Protocol mode identifier (idle is 0).
    pub fn id(self) -> u8 {
        match self {
            Mode::Dmr => 1,
            Mode::DStar => 2,
            Mode::Fusion => 3,
            Mode::Nxdn => 4,
            Mode::P25 => 5,
            Mode::M17 => 6,
            Mode::Analog => 7,
        }
    }

    pub fn index(self) -> usize {
        self.id() as usize - 1
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Dmr => "DMR",
            Mode::DStar => "D-STAR",
            Mode::Fusion => "Fusion",
            Mode::Nxdn => "NXDN",
            Mode::P25 => "P25",
            Mode::M17 => "M17",
            Mode::Analog => "Analogue",
        }
    }

    /// The key spelling used for startup and saved values.
    pub fn key(self) -> &'static str {
        match self {
            Mode::Dmr => "DMR",
            Mode::DStar => "DSTAR",
            Mode::Fusion => "FUSION",
            Mode::Nxdn => "NXDN",
            Mode::P25 => "P25",
            Mode::M17 => "M17",
            Mode::Analog => "ANALOG",
        }
    }

    /// Analogue: audio travels as PCM; no vocoder is involved.
    pub fn is_analog(self) -> bool {
        self == Mode::Analog
    }

    pub fn from_key(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.key().eq_ignore_ascii_case(s) || m.label().eq_ignore_ascii_case(s))
    }
}

/// RX/TX display state. Runtime identifiers are RX 0, TX 1, Listening 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Activity {
    Rx,
    Tx,
    Listening,
}

/// Which DMR time slots reach the speaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum RxSlots {
    /// Either slot; the first call to arrive holds the speaker until it ends.
    #[default]
    Both,
    Ts1,
    Ts2,
}

impl RxSlots {
    pub fn allows(self, slot: u8) -> bool {
        match self {
            RxSlots::Both => true,
            RxSlots::Ts1 => slot == 1,
            RxSlots::Ts2 => slot == 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CallType {
    #[default]
    Group,
    Private,
}

impl CallType {
    /// DMR group/private identifiers are 1/2.
    pub fn id(self) -> u8 {
        match self {
            CallType::Group => 1,
            CallType::Private => 2,
        }
    }
}

/// The local device the session drives. Derived from `GENERAL.dvdongle` and
/// `AMBE.enableAMBEServer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceKind {
    /// DVMEGA / MMDVM style radio modem on a COM port (device id 1).
    Radio,
    /// AMBE vocoder on a COM port (device id 2).
    AmbeSerial,
    /// AMBE vocoder reached through an AMBEserver over UDP (device id 2).
    AmbeServer,
    /// No vocoder hardware: every codec is handled by plugins (RedDV only).
    Plugins,
}

impl DeviceKind {
    /// A vocoder device (hardware or plugins), as opposed to a radio modem.
    pub fn is_ambe(self) -> bool {
        !matches!(self, DeviceKind::Radio)
    }

    /// A hardware AMBE vocoder (ThumbDV, BAO3000, AMBEserver).
    pub fn is_hardware_vocoder(self) -> bool {
        matches!(self, DeviceKind::AmbeSerial | DeviceKind::AmbeServer)
    }

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Radio => "Radio modem (DVMEGA/MMDVM)",
            DeviceKind::AmbeSerial => "AMBE vocoder (COM port)",
            DeviceKind::AmbeServer => "AMBE vocoder (AMBEserver UDP)",
            DeviceKind::Plugins => "No hardware (vocoder plugins)",
        }
    }
}

/// D-STAR reflector families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DStarFamily {
    REF,
    DCS,
    XRF,
    XLX,
    JPN,
    /// URF (urfd) reflectors that serve D-STAR, linked over DCS.
    URF,
    /// Vexillum reflectors, linked over DExtra.
    VEX,
}

impl DStarFamily {
    pub const ENGLISH: [DStarFamily; 6] = [DStarFamily::REF, DStarFamily::DCS, DStarFamily::XRF, DStarFamily::XLX, DStarFamily::URF, DStarFamily::VEX];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FusionFamily {
    YSF,
    FCS,
    XLX,
    /// URF (urfd) reflectors that serve Fusion, linked over YSF.
    URF,
    /// Vexillum reflectors' YSF instances.
    VEX,
}

/// DMR network selector (`DMR.DMRtypeSelection`). Unknown values fall back to BM.
/// `VKDMR`, `URF` and `CUSTOM` are RedDV additions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DmrNetwork {
    BM,
    TGIF,
    FREEDMR,
    DMRPLUS,
    VKDMR,
    SYSTEMX,
    ADNSYSTEMS,
    XLXDMR,
    URF,
    /// Vexillum reflectors' DMR instances.
    VEX,
    /// One of the `other` networks of the list service's `dmr-networks.json`
    ///; which one is a user setting.
    OTHER,
    CUSTOM,
}

impl DmrNetwork {
    /// In the order the main-screen network picker lists them. VK-DMR comes
    /// ahead of the other list-service networks (the operator's home network).
    pub const ALL: [DmrNetwork; 12] = [
        DmrNetwork::BM,
        DmrNetwork::TGIF,
        DmrNetwork::VKDMR,
        DmrNetwork::FREEDMR,
        DmrNetwork::DMRPLUS,
        DmrNetwork::SYSTEMX,
        DmrNetwork::ADNSYSTEMS,
        DmrNetwork::XLXDMR,
        DmrNetwork::URF,
        DmrNetwork::VEX,
        DmrNetwork::OTHER,
        DmrNetwork::CUSTOM,
    ];

    pub fn key(self) -> &'static str {
        match self {
            DmrNetwork::BM => "BM",
            DmrNetwork::TGIF => "TGIF",
            DmrNetwork::FREEDMR => "FREEDMR",
            DmrNetwork::DMRPLUS => "DMRPLUS",
            DmrNetwork::VKDMR => "VKDMR",
            DmrNetwork::SYSTEMX => "SYSTEMX",
            DmrNetwork::ADNSYSTEMS => "ADNSYSTEMS",
            DmrNetwork::XLXDMR => "XLXDMR",
            DmrNetwork::URF => "URF",
            DmrNetwork::VEX => "VEX",
            DmrNetwork::OTHER => "OTHER",
            DmrNetwork::CUSTOM => "CUSTOM",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DmrNetwork::BM => "BrandMeister",
            DmrNetwork::TGIF => "TGIF",
            DmrNetwork::FREEDMR => "FreeDMR",
            DmrNetwork::DMRPLUS => "DMR+",
            DmrNetwork::VKDMR => "VK-DMR",
            DmrNetwork::SYSTEMX => "SystemX",
            DmrNetwork::ADNSYSTEMS => "ADN Systems",
            DmrNetwork::XLXDMR => "XLX",
            DmrNetwork::URF => "URF",
            DmrNetwork::VEX => "Vexillum",
            DmrNetwork::OTHER => "Other networks",
            DmrNetwork::CUSTOM => "Custom",
        }
    }

    pub fn parse(s: &str) -> DmrNetwork {
        DmrNetwork::ALL.into_iter().find(|n| n.key() == s).unwrap_or(DmrNetwork::BM)
    }

    /// Networks with one master set in Setup sign in as soon as DMR is on
    /// (or the network is picked). The others pick a server or reflector
    /// on the main screen and use Link/Unlink. DMR+ and VK-DMR pick a
    /// master from the list service.
    pub fn uses_link_controls(self) -> bool {
        !matches!(self, DmrNetwork::BM | DmrNetwork::TGIF)
    }

    /// The password a server that publishes none is given: `PASSWORD` on
    /// DMR+ style networks, `passw0rd` elsewhere (list format, *DMR networks
    /// and passwords*). `OTHER` networks say which they are themselves.
    pub fn default_password(self) -> &'static str {
        if matches!(self, DmrNetwork::DMRPLUS | DmrNetwork::VKDMR) {
            "PASSWORD"
        } else {
            "passw0rd"
        }
    }

    /// Reflector networks (xlxd/urfd): a module is linked with a private
    /// call to 4001–4026 on TS2, 4000 unlinks, and traffic is TG 9 on TS2.
    pub fn is_reflector(self) -> bool {
        matches!(self, DmrNetwork::XLXDMR | DmrNetwork::URF | DmrNetwork::VEX)
    }

    /// The private call that links `module` (or unlinks), and the talkgroup
    /// traffic goes to: xlxd/urfd use 4001–4026 and TG 9; Vexillum uses
    /// 64001–64026 and TG 7.
    pub fn reflector_module_tg(self, module: Option<char>) -> u32 {
        if self == DmrNetwork::VEX {
            crate::vex::dmr_module_tg(module)
        } else {
            reflector_module_tg(module)
        }
    }

    pub fn reflector_talk_tg(self) -> u32 {
        if self == DmrNetwork::VEX {
            crate::vex::DMR_TALK_TG
        } else {
            9
        }
    }

    /// Talkgroups follow a key-up (a short group call links, TG 4000 drops;
    /// TG 400 on VK-DMR).
    pub fn keyup_talkgroups(self) -> bool {
        matches!(self, DmrNetwork::BM | DmrNetwork::TGIF | DmrNetwork::VKDMR | DmrNetwork::OTHER | DmrNetwork::CUSTOM)
    }

    /// The talkgroup that drops dynamic links: 400 on VK-DMR (its
    /// hotspot guide), 4000 elsewhere.
    pub fn unlink_tg(self) -> u32 {
        if self == DmrNetwork::VKDMR {
            400
        } else {
            4000
        }
    }
}

/// xlxd/urfd DMR: the talkgroup that links `module` (A–Z), or 4000 to unlink.
pub fn reflector_module_tg(module: Option<char>) -> u32 {
    match module {
        Some(m @ 'A'..='Z') => 4001 + (m as u32 - 'A' as u32),
        _ => 4000,
    }
}

/// Group decimal digits in threes with `.`, e.g. `434300000` → `434.300.000`.
pub fn format_frequency(hz: u64) -> String {
    let digits = hz.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_grouping() {
        assert_eq!(format_frequency(434_300_000), "434.300.000");
        assert_eq!(format_frequency(1_234), "1.234");
        assert_eq!(format_frequency(12), "12");
    }

    #[test]
    fn ids() {
        assert_eq!(Mode::ALL.map(Mode::id), [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(Mode::from_key("ANALOG"), Some(Mode::Analog));
        assert_eq!(Mode::from_key("Analogue"), Some(Mode::Analog));
        assert_eq!(CallType::Private.id(), 2);
        assert_eq!(DmrNetwork::parse("nonsense"), DmrNetwork::BM);
    }

    #[test]
    fn reflector_networks_link_modules_their_own_way() {
        assert_eq!(DmrNetwork::XLXDMR.reflector_module_tg(Some('D')), 4004);
        assert_eq!(DmrNetwork::XLXDMR.reflector_talk_tg(), 9);
        assert_eq!(DmrNetwork::VEX.reflector_module_tg(Some('B')), 64_002);
        assert_eq!(DmrNetwork::VEX.reflector_module_tg(None), 64_000);
        assert_eq!(DmrNetwork::VEX.reflector_talk_tg(), 7);
        assert!(DmrNetwork::VEX.is_reflector());
    }
}
