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

//! The small I/O surface the session drives. Every method takes the
//! session's monotonic clock (milliseconds) so fixtures stay deterministic.
//! Real serial/UDP implementations plug in behind the same traits.

use crate::catalog::Directory;
use crate::config::Config;
use crate::model::Mode;
use serde::{Deserialize, Serialize};

/// Byte stream to the local device (COM port or AMBEserver socket).
pub trait DevicePort: Send {
    fn write(&mut self, now: u64, data: &[u8]);
    fn read(&mut self, now: u64) -> Vec<u8>;
    fn close(&mut self) {}
    /// Human-readable endpoint, e.g. `COM3 @ 460800` or `sim://ambe`.
    fn endpoint(&self) -> String;
    /// Fixture inspection hook (tests); real devices return `None`.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
    /// Fixture hook; real devices ignore it.
    fn inject(&mut self, _now: u64, _event: &SimEvent) -> bool {
        false
    }
}

/// Datagram socket to a network master or reflector.
pub trait DatagramPort: Send {
    fn send(&mut self, now: u64, data: &[u8]);
    fn recv(&mut self, now: u64) -> Vec<Vec<u8>>;
    /// Replace the socket (used after the master drops the session).
    fn reopen(&mut self, _now: u64) {}
    fn close(&mut self) {}
    fn endpoint(&self) -> String;
    /// Fixture inspection hook (tests); real transports return `None`.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
    /// Fixture hook; real transports ignore it.
    fn inject(&mut self, _now: u64, _event: &SimEvent) -> bool {
        false
    }
}

/// Link progress reported by a reflector session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkUpdate {
    Linking(String),
    Linked(String),
    Reconnecting,
    Failed(String),
}

/// Received traffic from a reflector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefVoice {
    /// Start of a call: source callsign or ID, destination, extra info.
    Header { call: String, dest: String, info: String },
    /// One encoded AMBE frame (9 bytes D-STAR, 7 bytes / 49 bits Fusion and NXDN).
    Frame(Vec<u8>),
    /// One IMBE frame (11 bytes) from a Fusion VW call.
    Imbe(Vec<u8>),
    /// A frame for a named plugin codec (M17 Codec2). `erased`: lost in
    /// transit; the decoder conceals it.
    Coded { codec: &'static str, frame: Vec<u8>, erased: bool },
    /// Bits the link's own coding corrected in the voice frames that follow,
    /// out of `bits` protected bits (Fusion; see [`crate::ber`]).
    Errors { errors: u32, bits: u32 },
    /// 160 samples (20 ms at 8 kHz) of analogue audio: no vocoder.
    Pcm(Vec<i16>),
    /// D-STAR slow-data text.
    Text(String),
    /// D-STAR radio header (41 bytes with CRC) for a radio modem.
    ModemHeader(Vec<u8>),
    /// D-STAR voice frame (9 AMBE + 3 slow-data bytes) for a radio modem.
    ModemVoice(Vec<u8>),
    End,
}

/// A D-STAR / Fusion / NXDN reflector session.
pub trait ReflectorPort: Send {
    fn poll(&mut self, now: u64) -> Option<LinkUpdate>;
    fn close(&mut self);
    /// Drain received call traffic.
    fn take_voice(&mut self) -> Vec<RefVoice> {
        Vec::new()
    }
    /// Start an outgoing call. `gateway` is this station's callsign (D-STAR
    /// RPT1), `callsign` the caller (the same for local PTT, the RF user when
    /// relaying); `text` is D-STAR slow data.
    fn tx_begin(&mut self, _gateway: &str, _callsign: &str, _text: &str) -> Result<(), String> {
        Err("Transmit on this reflector type is not available yet.".into())
    }
    /// One encoded AMBE frame from the vocoder.
    fn tx_frame(&mut self, _frame: &[u8]) {}
    /// Analogue links: one 160-sample block of microphone audio (8 kHz).
    fn tx_pcm(&mut self, _pcm: &[i16]) {}
    /// Fusion DG-ID for outgoing calls.
    fn set_dg_id(&mut self, _dg: u8) {}
    /// Fusion: send VW (IMBE, full rate) instead of DN; frames are then 11-byte IMBE.
    fn set_voice_wide(&mut self, _on: bool) {}
    /// M17 destination for outgoing calls (`@ALL`, `#PARROT`, a callsign).
    fn set_destination(&mut self, _to: &str) {}
    fn tx_end(&mut self) {}
    /// Simulated backend: produce `event` (an incoming reflector call).
    fn inject(&mut self, _now: u64, _event: &SimEvent) -> bool {
        false
    }
}

/// Events the simulated backend can be asked to produce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SimEvent {
    /// A group call from `src` to talkgroup `dst` lasting `bursts` voice bursts,
    /// on time slot `slot` (1 when omitted).
    #[serde(rename_all = "camelCase")]
    IncomingDmrCall {
        src: u32,
        dst: u32,
        bursts: u32,
        #[serde(default = "one")]
        slot: u8,
    },
    /// Master answers the next datagram with `MSTNAK` (recoverable).
    MasterNak,
    /// Master sends `MSTCL` (recoverable).
    MasterClose,
    /// A handheld keys up on RF into the radio modem (hotspot mode).
    #[serde(rename_all = "camelCase")]
    RfDmrCall { src: u32, dst: u32, private: bool, bursts: u32 },
    /// A D-STAR radio keys up on RF into the radio modem.
    #[serde(rename_all = "camelCase")]
    RfDStarCall { call: String, frames: u32 },
    /// A call from `call` on the reflector linked in `mode`, `frames` 20 ms frames long.
    #[serde(rename_all = "camelCase")]
    IncomingRefCall { mode: crate::model::Mode, call: String, frames: u32 },
}

/// Opens transports for the session.
pub trait Backend: Send {
    fn is_simulated(&self) -> bool;
    fn open_device(&mut self, cfg: &Config) -> Result<Box<dyn DevicePort>, String>;
    /// Open a UDP session to a DMR master (`binary` selects the HomeBrew
    /// binary protocol; fixtures use `password` to answer sign-in).
    fn open_dmr(&mut self, host: &str, port: u16, binary: bool, password: &str) -> Result<Box<dyn DatagramPort>, String>;
    /// Host list for a DMR network family (FreeDMR, SystemX, ADN, DMR+, VK-DMR, XLX, …).
    fn dmr_hosts(&self, _net: crate::model::DmrNetwork) -> Vec<crate::catalog::HostEntry> {
        Vec::new()
    }
    /// The DMR networks of the list service's `dmr-networks.json`.
    fn dmr_networks(&self) -> Vec<crate::reflist::Network> {
        Vec::new()
    }
    /// The servers of one `dmr-networks.json` network, by id.
    fn dmr_network_hosts(&self, _id: &str) -> Vec<crate::catalog::HostEntry> {
        Vec::new()
    }
    /// The modules a reflector of a family lists (`M17`); empty means A–Z.
    fn reflector_modules(&self, _family: &str, _name: &str) -> String {
        String::new()
    }
    /// One line about a reflector in a family (`YSF`, `XLX`, `URF`, …).
    fn reflector_info(&self, _mode: Mode, _family: &str, _name: &str, _module: Option<char>) -> String {
        String::new()
    }
    /// `family` is the selected family key (`REF`, `DCS`, `YSF`, `FCS`, …) or empty.
    fn open_reflector(&mut self, cfg: &Config, mode: Mode, family: &str, target: &str, now: u64)
        -> Result<Box<dyn ReflectorPort>, String>;
    fn directory(&self) -> Directory;
    /// Re-read the host lists (after an Update or an edit of the operator's own entries).
    fn reload_lists(&mut self) {}
    /// Reflector names for a family key (`REF`, `DCS`, `YSF`, `FCS`, `NXDN`, …).
    fn reflectors(&self, family: &str) -> Vec<String>;
    /// URF reflectors with the modes and modules each serves.
    fn urf(&self) -> Vec<crate::urf::UrfReflector> {
        crate::urf::placeholder()
    }
    /// Vexillum servers and their per-mode instances (`vex.json`).
    fn vex(&self) -> Vec<crate::vex::Server> {
        Vec::new()
    }
    /// What AllStarLink's node database says about a node.
    fn asl_info(&self, _node: u32) -> Option<crate::asl::NodeInfo> {
        None
    }
    /// APRS-IS server to use, or `None` for the in-process chat fixture.
    fn aprs_server(&self) -> Option<(String, u16)> {
        Some((crate::aprs::DEFAULT_HOST.into(), crate::aprs::DEFAULT_PORT))
    }
}

pub const LATER: &str = "is scheduled for a later RedDV milestone";

/// The device port of the plugins-only vocoder: no hardware behind it.
pub struct NullPort;

impl DevicePort for NullPort {
    fn write(&mut self, _now: u64, _data: &[u8]) {}
    fn read(&mut self, _now: u64) -> Vec<u8> {
        Vec::new()
    }
    fn endpoint(&self) -> String {
        "plugins".into()
    }
}

/// Real transports: COM ports, AMBEserver UDP and network masters.
pub struct HardwareBackend {
    /// The data folder, which holds `lists.db`.
    pub data_dir: std::path::PathBuf,
    hosts: crate::hosts::HostLists,
    /// AllStarLink node database, parsed on first use (40,000 lines).
    asl_info: std::cell::RefCell<Option<std::collections::HashMap<u32, crate::asl::NodeInfo>>>,
}

impl HardwareBackend {
    /// `settings` is the settings file, which holds the operator's own list entries.
    pub fn new(data_dir: &std::path::Path, settings: &std::path::Path) -> HardwareBackend {
        // A broken lists.db must not stop RedDV: run with no lists until Update rebuilds it.
        let lists = crate::lists_db::ListsDb::open(data_dir).unwrap_or_else(|e| {
            eprintln!("{e}");
            crate::lists_db::ListsDb::memory()
        });
        HardwareBackend {
            data_dir: data_dir.to_path_buf(),
            hosts: crate::hosts::HostLists::new(lists, settings.to_path_buf()),
            asl_info: std::cell::RefCell::new(None),
        }
    }
}

impl Backend for HardwareBackend {
    fn is_simulated(&self) -> bool {
        false
    }
    fn open_device(&mut self, cfg: &Config) -> Result<Box<dyn DevicePort>, String> {
        use crate::model::DeviceKind;
        use crate::serial::{LineSetup, Serial};
        Ok(match cfg.device {
            DeviceKind::AmbeServer => {
                Box::new(crate::net::AmbeServerPort(crate::net::Udp::open(cfg.ambe_server_host.trim(), cfg.ambe_server_port)?))
            }
            DeviceKind::Plugins => Box::new(NullPort),
            DeviceKind::AmbeSerial => Box::new(Serial::open(cfg.ambe_comport.trim(), cfg.ambe_speed, LineSetup::Ambe)?),
            DeviceKind::Radio => {
                Box::new(Serial::open(cfg.comport.trim(), 115_200, LineSetup::Radio { invert_dtr: cfg.invert_dtr })?)
            }
        })
    }
    fn open_dmr(&mut self, host: &str, port: u16, _binary: bool, _password: &str) -> Result<Box<dyn DatagramPort>, String> {
        if host.trim().is_empty() {
            return Err("Set the master address in Setup › DMR.".into());
        }
        Ok(Box::new(crate::net::UdpPort(crate::net::Udp::open(host.trim(), port)?)))
    }
    fn dmr_hosts(&self, net: crate::model::DmrNetwork) -> Vec<crate::catalog::HostEntry> {
        use crate::catalog::*;
        use crate::model::DmrNetwork::*;
        match net {
            FREEDMR => self.hosts.entries("FreeDMR_Hosts.txt"),
            ADNSYSTEMS => self.hosts.entries("ADNSYSTEMS_Hosts.txt"),
            SYSTEMX => self.hosts.entries("SystemX_Hosts.txt"),
            DMRPLUS => self.hosts.entries(crate::hosts::DMRPLUS),
            VKDMR => self.hosts.entries(crate::hosts::VKDMR),
            XLXDMR => self.hosts.entries("xlx_DMRMaster.txt"),
            URF => urf_dmr_hosts(&crate::urf::load(&self.hosts.lists)),
            VEX => crate::vex::for_mode(&self.vex(), "DMR")
                .into_iter()
                .map(|c| HostEntry {
                    ipv4: Some(c.instance.ipv4.clone()).filter(|i| !i.is_empty()),
                    host: c.instance.address().unwrap_or_default().to_owned(),
                    port: Some(c.instance.port),
                    password: None,
                    default_module: c.instance.module_letters().chars().next(),
                    modules: c.instance.module_letters(),
                    name: c.name,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    fn dmr_networks(&self) -> Vec<crate::reflist::Network> {
        self.hosts.dmr_networks()
    }
    fn dmr_network_hosts(&self, id: &str) -> Vec<crate::catalog::HostEntry> {
        // The major networks keep their own list names, so own entries apply.
        let list = match id {
            "systemx" => "SystemX_Hosts.txt".to_owned(),
            "adn" => "ADNSYSTEMS_Hosts.txt".to_owned(),
            "dmrplus" => crate::hosts::DMRPLUS.to_owned(),
            "vkdmr" => crate::hosts::VKDMR.to_owned(),
            other => format!("{}{other}", crate::hosts::DMR_NETWORK_PREFIX),
        };
        self.hosts.entries(&list)
    }
    fn reflector_info(&self, mode: Mode, family: &str, name: &str, module: Option<char>) -> String {
        crate::reflector_link::info(&self.hosts, mode, family, name, module)
    }
    fn reflector_modules(&self, family: &str, name: &str) -> String {
        let list = match family {
            "M17" => "M17Hosts.txt",
            _ => return String::new(),
        };
        self.hosts.entries(list).into_iter().find(|e| e.name.eq_ignore_ascii_case(name)).map(|e| e.modules).unwrap_or_default()
    }
    fn open_reflector(&mut self, cfg: &Config, mode: Mode, family: &str, target: &str, _: u64) -> Result<Box<dyn ReflectorPort>, String> {
        crate::reflector_link::open(&self.hosts, cfg, mode, family, target)
    }
    fn directory(&self) -> Directory {
        // Its own connection: the directory is replaced after each Update.
        match crate::lists_db::ListsDb::open(&self.data_dir) {
            Ok(db) => Directory::from_db(db, crate::catalog::fixtures::talkgroups()),
            Err(_) => Directory::new(Vec::new(), crate::catalog::fixtures::talkgroups()),
        }
    }
    fn reflectors(&self, family: &str) -> Vec<String> {
        crate::reflector_link::names(&self.hosts, family)
    }
    fn reload_lists(&mut self) {
        self.hosts.invalidate();
        self.asl_info.replace(None);
    }
    fn urf(&self) -> Vec<crate::urf::UrfReflector> {
        crate::urf::load(&self.hosts.lists)
    }
    fn vex(&self) -> Vec<crate::vex::Server> {
        crate::vex::parse(&self.hosts.text(crate::vex::FILE))
    }
    fn asl_info(&self, node: u32) -> Option<crate::asl::NodeInfo> {
        let mut cache = self.asl_info.borrow_mut();
        cache.get_or_insert_with(|| crate::asl::parse_info(&self.hosts.text(crate::asl::INFO_FILE))).get(&node).cloned()
    }
}

fn one() -> u8 {
    1
}
