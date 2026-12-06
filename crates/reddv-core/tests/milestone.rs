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

//! First-milestone acceptance paths, driven on a virtual clock:
//! disconnected start, linking/linked, a simulated DMR call, a recoverable
//! connection error, and settings surviving a restart.

#![allow(clippy::field_reassign_with_default)]

use chrono::NaiveDate;
use reddv_core::config::{Backend, Config};
use reddv_core::model::*;
use reddv_core::session::*;
use reddv_core::sim::SimBackend;
use reddv_core::transport::SimEvent;
use std::path::PathBuf;

struct Rig {
    s: Session,
    now: u64,
    dir: PathBuf,
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("reddv-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn clock() -> Box<dyn WallClock> {
    Box::new(FixedClock(NaiveDate::from_ymd_opt(2026, 11, 23).unwrap().and_hms_opt(14, 5, 9).unwrap()))
}

impl Rig {
    fn new(name: &str, device: DeviceKind) -> Rig {
        let dir = temp_dir(name);
        let mut s = Session::new(DataStore::new(&dir, None), clock());
        let mut cfg = Config::default();
        cfg.my_call = "N0CALL".into();
        cfg.dmr_id = 3_109_900;
        cfg.device = device;
        cfg.sim_reply_ms = 40;
        assert!(s.save_config(cfg).saved);
        Rig { s, now: 1_000, dir }
    }

    fn reopen(&mut self) {
        self.s.shutdown(self.now);
        self.s = Session::new(DataStore::new(&self.dir, None), clock());
    }

    fn cmd(&mut self, c: Command) {
        self.s.command(c, self.now).unwrap();
    }

    /// Advance the clock in 20 ms ticks, recording each distinct DMR tile status.
    fn run(&mut self, ms: u64) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        let end = self.now + ms;
        while self.now < end {
            self.now += 20;
            self.s.tick(self.now);
            let st = self.s.snapshot().tiles[0].status.clone();
            if seen.last() != Some(&st) {
                seen.push(st);
            }
        }
        seen
    }

    fn snap(&self) -> Snapshot {
        self.s.snapshot()
    }

    /// Turn on the DMR networks a test uses (only BrandMeister is on out of the box).
    fn use_dmr_networks(&mut self) {
        let mut cfg = self.s.config().clone();
        for n in [&mut cfg.dmr_use_tgif, &mut cfg.dmr_use_freedmr, &mut cfg.dmr_use_dmrplus, &mut cfg.dmr_use_systemx, &mut cfg.dmr_use_adn, &mut cfg.dmr_use_xlx, &mut cfg.dmr_use_urf] {
            *n = true;
        }
        assert!(self.s.save_config(cfg).saved);
    }

    fn connect_dmr(&mut self) {
        self.cmd(Command::SetSerial { on: true });
        self.run(300);
        assert!(self.snap().device_detected, "{}", self.snap().general_status);
        self.cmd(Command::SetProtocol { mode: Mode::Dmr, on: true });
        self.run(500);
        assert_eq!(self.snap().tiles[0].state, LinkState::Linked);
    }
}

#[test]
fn starts_disconnected() {
    let r = Rig::new("disconnected", DeviceKind::AmbeSerial);
    let s = r.snap();
    assert!(!s.serial_on && !s.device_detected);
    assert_eq!(s.firmware, "Not detected");
    assert_eq!(s.activity, Activity::Listening);
    assert!(s.modes.is_empty() && s.selected_mode.is_none() && !s.mode_select_enabled);
    assert!(!s.ptt_enabled);
    assert_eq!(
        s.tiles.iter().map(|t| t.status.as_str()).collect::<Vec<_>>(),
        ["Not connected", "Not linked", "Not linked", "Not linked", "IMBE plugin missing: install it to use P25", "Codec2 plugin missing: install it to use M17", "Not linked"]
    );
    // P25 and M17 are always shown; without their plugins they say so.
    assert!(s.tiles[4].plugin_missing && s.tiles[5].plugin_missing && s.tiles[..4].iter().all(|t| !t.plugin_missing));
    assert!(s.tiles.iter().all(|t| !t.on && !t.available && t.state == LinkState::Off));
    assert!(s.menus_enabled);
    assert!(s.lastheard.is_empty());
}

#[test]
fn protocol_switches_need_a_detected_device() {
    let mut r = Rig::new("needs-device", DeviceKind::AmbeSerial);
    assert!(r.s.command(Command::SetProtocol { mode: Mode::Dmr, on: true }, r.now).is_err());
    assert!(r.snap().general_fault);
    r.cmd(Command::SetSerial { on: true });
    assert!(!r.snap().menus_enabled, "Setup/Update disabled while the device is on");
    assert!(!r.snap().device_detected);
    r.run(200);
    let s = r.snap();
    assert!(s.device_detected);
    assert_eq!(s.firmware, "AMBE3000R");
    assert!(s.tiles.iter().filter(|t| !t.plugin_missing).all(|t| t.available));
    assert!(!s.mode_select_enabled, "mode selector waits for a protocol");
    assert!(s.codecs.iter().all(|c| c.accepted == Some(true)), "{:?}", s.codecs);
    // The chip serves the four AMBE modes; P25 and M17 have no vocoder without plugins.
    let src = |m: Mode| s.vocoders.iter().find(|v| v.mode == m).map(|v| (v.source, v.provider.clone(), v.note.clone())).unwrap();
    for m in [Mode::Dmr, Mode::DStar, Mode::Fusion, Mode::Nxdn] {
        assert_eq!(src(m), ("hardware", "AMBE3000R".into(), String::new()), "{m:?}");
    }
    assert_eq!(src(Mode::P25), ("none", String::new(), "Needs the IMBE plugin.".into()));
    assert_eq!(src(Mode::M17), ("none", String::new(), "Needs the Codec2 plugin.".into()));
}

#[test]
fn dmr_links_through_login_states() {
    let mut r = Rig::new("linking", DeviceKind::AmbeSerial);
    r.cmd(Command::SetSerial { on: true });
    r.run(200);
    r.cmd(Command::SetProtocol { mode: Mode::Dmr, on: true });
    assert_eq!(r.snap().tiles[0].state, LinkState::Linking);
    let seen = r.run(500);
    assert_eq!(
        seen,
        ["Signing in to master…", "Authorising…", "Sending station configuration…", "Connected to master"]
    );
    let s = r.snap();
    assert_eq!(s.selected_mode, Some(Mode::Dmr));
    assert!(s.master.contains("BM master"));
    assert!(s.ptt_enabled);
    // Keepalives keep the session up.
    r.run(20_000);
    assert_eq!(r.snap().tiles[0].state, LinkState::Linked);
}

#[test]
fn simulated_incoming_call() {
    let mut r = Rig::new("call", DeviceKind::AmbeSerial);
    r.connect_dmr();
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 30, slot: 1 } });
    r.run(200);
    let s = r.snap();
    assert_eq!(s.activity, Activity::Rx);
    assert_eq!(s.rx_level, 100);
    assert_eq!(s.station.call, "N0TEST");
    assert_eq!(s.station.name, "Avery");
    assert_eq!(s.station.city, "Testville");
    assert_eq!(s.station.country, "United States");
    assert_eq!(s.station.destination, "TG 91 World-wide");
    assert_eq!(s.tiles[0].last_call, "N0TEST");
    assert_eq!(s.lastheard.len(), 1);
    assert_eq!(s.lastheard[0].time, "2:05 PM");
    assert_eq!(s.lastheard[0].call, "N0TEST");
    assert_eq!(s.lastheard[0].mode, "DMR");
    // The simulator's frames carry two corrected bits per burst (2 of 141).
    assert_eq!((s.ber.as_str(), s.ber_source), ("BER 1.4%", "frames"));
    // Each voice burst carries three AMBE frames, each decoded to 20 ms of PCM.
    let pcm = r.s.take_pcm();
    assert!(pcm.len() >= 6, "decoded {} blocks", pcm.len());
    assert!(pcm.iter().any(|b| b.iter().any(|&x| x != 0)));
    // 30 bursts x 60 ms, terminator, then the 600 ms activity expiry.
    r.run(1_700);
    assert_eq!(r.snap().activity, Activity::Rx);
    r.run(900);
    let s = r.snap();
    assert_eq!(s.activity, Activity::Listening);
    assert_eq!(s.station, Station::default(), "listening clears the station display");
    assert!(s.ber.is_empty());
    assert_eq!(s.lastheard.len(), 1, "one row per call");
    assert_eq!(s.tiles[0].last_call, "N0TEST", "tile keeps the last call");
}

#[test]
fn recoverable_master_error() {
    let mut r = Rig::new("recovery", DeviceKind::AmbeSerial);
    r.connect_dmr();
    r.cmd(Command::Simulate { event: SimEvent::MasterNak });
    let seen = r.run(600);
    assert_eq!(seen, ["Connected to master", "Master asked us to re-register, reconnecting", "Connected to master"]);
    assert_eq!(r.snap().tiles[0].state, LinkState::Linked);
    let s = r.snap();
    assert!(!s.general_fault);
    assert_eq!(s.general_status, "DMR: master connection restored");
    // Calls still work after recovery.
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_902, dst: 505, bursts: 6, slot: 1 } });
    r.run(100);
    assert_eq!(r.snap().station.call, "N1TEST");

    r.run(2_000);
    r.cmd(Command::Simulate { event: SimEvent::MasterClose });
    let seen = r.run(600);
    assert_eq!(seen, ["Connected to master", "Master closed the link, reconnecting", "Connected to master"]);
}

#[test]
fn settings_survive_restart() {
    let mut r = Rig::new("restart", DeviceKind::AmbeServer);
    r.cmd(Command::SetSerial { on: true });
    r.run(200);
    r.cmd(Command::SetProtocol { mode: Mode::Dmr, on: true });
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.cmd(Command::SelectMode { mode: Mode::DStar });
    r.cmd(Command::SetDial { text: "3100".into() });
    r.cmd(Command::SetCallType { call_type: CallType::Group });
    r.run(100);
    r.reopen();

    let s = r.snap();
    assert!(!s.serial_on, "restart begins disconnected");
    assert_eq!(s.device_kind, DeviceKind::AmbeServer);
    assert_eq!(s.dial_text, "3100");
    assert_eq!(s.dial_name, "USA Nationwide");
    assert_eq!(s.call_type, CallType::Group);
    assert_eq!(s.dial_history[0], "3100");

    // Turning the device on turns nothing on and links nothing.
    r.cmd(Command::SetSerial { on: true });
    r.run(1_000);
    let s = r.snap();
    assert!(s.tiles.iter().all(|t| !t.on), "no mode comes on by itself");
    assert!(s.selected_mode.is_none(), "the last-used mode is not remembered");
    // Turning D-STAR on by hand selects it but does not link the default reflector.
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.run(1_000);
    let s = r.snap();
    assert_eq!(s.selected_mode, Some(Mode::DStar));
    assert_eq!(s.tiles[1].state, LinkState::Off, "{}", s.tiles[1].status);
    assert_eq!(s.tiles[1].status, "Not linked");

    // Switching the device off and on again leaves every mode off.
    r.cmd(Command::SetSerial { on: false });
    r.cmd(Command::SetSerial { on: true });
    r.run(1_000);
    let s = r.snap();
    assert!(s.tiles.iter().all(|t| !t.on), "no mode comes on by itself");
}

/// Turn D-STAR on (which links nothing), then press Link.
fn dstar_on_and_link(r: &mut Rig) {
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.run(200);
    assert_eq!(r.snap().tiles[1].state, LinkState::Off, "enabling does not link");
    r.cmd(Command::Link);
    r.run(500);
}

#[test]
fn dstar_link_and_unlink() {
    let mut r = Rig::new("dstar", DeviceKind::AmbeSerial);
    r.cmd(Command::SetSerial { on: true });
    r.run(200);
    dstar_on_and_link(&mut r);
    assert_eq!(r.snap().tiles[1].state, LinkState::Linked);
    r.cmd(Command::SelectDStarFamily { family: DStarFamily::XRF });
    r.cmd(Command::SelectReflector { name: "XRF757".into() });
    r.cmd(Command::SelectModule { module: "C".into() });
    let link = r.snap().link;
    assert!(link.visible && link.can_link);
    assert_eq!((link.family.as_str(), link.reflector.as_str(), link.module.as_str()), ("XRF", "XRF757", "C"));
    assert_eq!(link.modules.len(), 26);
    r.cmd(Command::Link);
    assert_eq!(r.snap().tiles[1].status, "Linking to XRF757 C…");
    r.run(1_000);
    assert_eq!(r.snap().tiles[1].status, "Linked to XRF757 C");
    // A call's BER comes from its frames' error-correcting codes (the simulator's: 1 bit in 94).
    r.cmd(Command::Simulate { event: SimEvent::IncomingRefCall { mode: Mode::DStar, call: "N0TEST".into(), frames: 20 } });
    r.run(300);
    let s = r.snap();
    let ber = s.ber_percent.unwrap();
    assert!((0.9..1.2).contains(&ber) && s.ber_source == "frames", "{} {}", s.ber, s.ber_source);
    r.cmd(Command::Unlink);
    assert_eq!(r.snap().tiles[1].status, "Not linked");
    assert!(r.s.command(Command::SelectDStarFamily { family: DStarFamily::JPN }, r.now).is_err());
}

#[test]
fn bm_hides_link_controls_and_disabling_clears() {
    let mut r = Rig::new("bm-hide", DeviceKind::AmbeSerial);
    r.connect_dmr();
    // The network picker shows; BrandMeister has no server picker or Link.
    let s = r.snap();
    assert!(!s.link.visible && s.dmr_picker.network == "BM" && !s.dmr_picker.show_server);
    r.cmd(Command::SetProtocol { mode: Mode::Dmr, on: false });
    let s = r.snap();
    assert_eq!(s.tiles[0].status, "Not connected");
    assert!(s.modes.is_empty() && s.selected_mode.is_none());
    r.cmd(Command::SetSerial { on: false });
    let s = r.snap();
    assert!(!s.serial_on && s.menus_enabled && s.tiles.iter().all(|t| !t.available));
}

#[test]
fn lastheard_keeps_thirteen_rows_and_the_call_log_keeps_every_call() {
    let mut r = Rig::new("lastheard", DeviceKind::AmbeSerial);
    r.connect_dmr();
    for i in 0..15u32 {
        let src = [3_109_901, 3_109_902, 3_109_903][(i % 3) as usize];
        r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src, dst: 91, bursts: 1, slot: 1 } });
        r.run(900);
    }
    r.run(2_000);
    let s = r.snap();
    assert_eq!(s.lastheard.len(), 13);
    assert_eq!(s.lastheard.last().unwrap().call, "N0SIM");
    // Every call, newest first, with its time, path and duration; kept across restarts.
    r.reopen();
    let log = r.s.search_call_log("", 100);
    assert_eq!(log.len(), 15);
    let first = log.last().unwrap();
    assert_eq!((first.call.as_str(), first.name.as_str(), first.mode.as_str()), ("N0TEST", "Avery", "DMR"));
    assert_eq!((first.local.as_str(), first.direction.as_str(), first.radio_id), ("2026-11-23 14:05:09", "rx", Some(3_109_901)));
    assert_eq!((first.destination.as_str(), first.path.as_str(), first.slot), ("91", "DMR TG 91 World-wide", 1));
    assert!(log.iter().all(|c| c.duration_ms > 0 && c.played), "{log:?}");
    assert!(first.route.as_deref().is_some_and(|r| r.contains("\"tg\":91")), "{:?}", first.route);
    // Search: every word must match.
    assert_eq!(r.s.search_call_log("casey", 100).len(), 5);
    assert_eq!(r.s.search_call_log("world N0TEST", 100).len(), 5);
    assert!(r.s.search_call_log("australia", 100).is_empty());
    // Clear empties it.
    r.cmd(Command::ClearCallLog);
    assert!(r.s.search_call_log("", 100).is_empty());
    assert!(!r.dir.join("CallLogging.txt").exists(), "no QSO log text file any more");
}

#[test]
fn own_transmissions_are_logged_with_their_path_and_length() {
    let mut r = Rig::new("txlog", DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetDial { text: "505".into() });
    r.cmd(Command::SetCallType { call_type: CallType::Group });
    r.cmd(Command::SetPtt { on: true });
    r.run(1_000);
    r.cmd(Command::SetPtt { on: false });
    r.run(3_000);
    let tx: Vec<_> = r.s.search_call_log("", 10).into_iter().filter(|c| c.direction == "tx").collect();
    assert_eq!(tx.len(), 1, "{tx:?}");
    assert_eq!((tx[0].call.as_str(), tx[0].mode.as_str(), tx[0].destination.as_str()), ("N0CALL", "DMR", "505"));
    assert_eq!(tx[0].path, "DMR TG 505 Australia");
    assert!((800..=2_000).contains(&tx[0].duration_ms), "{}", tx[0].duration_ms);
}

#[test]
fn radio_modem_path() {
    let mut r = Rig::new("radio", DeviceKind::Radio);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    let s = r.snap();
    assert!(s.device_detected);
    assert_eq!(s.firmware, "RedDV SIM HR1.0");
    assert_eq!(s.frequency, "434.300.000");
    assert!(!s.tiles[3].available, "radio path leaves NXDN unavailable");
    r.cmd(Command::SetProtocol { mode: Mode::Dmr, on: true });
    r.run(500);
    assert!(!r.snap().ptt_enabled, "PTT stays disabled on the radio path");
}

#[test]
fn rejected_codec_profile_is_reported() {
    let dir = temp_dir("codec");
    let mut s = Session::with_backend(
        DataStore::new(&dir, None),
        clock(),
        Box::new(SimBackend { reject_fusion_nxdn: true, ..SimBackend::default() }),
    );
    let mut cfg = Config::default();
    cfg.device = DeviceKind::AmbeServer;
    // Keep the injected backend: an unchanged backend kind and delay don't rebuild it.
    cfg.sim_reply_ms = s.config().sim_reply_ms;
    assert!(s.save_config(cfg).saved);
    s.command(Command::SetSerial { on: true }, 0).unwrap();
    for t in (20..400).step_by(20) {
        s.tick(t);
    }
    let snap = s.snapshot();
    let fusion = snap.codecs.iter().find(|c| c.label == "Fusion/NXDN").unwrap();
    assert_eq!(fusion.accepted, Some(false));
    s.command(Command::SetProtocol { mode: Mode::Nxdn, on: true }, 400).unwrap();
    assert!(s.snapshot().general_status.contains("rejected the NXDN codec profile"));
}

#[test]
fn hardware_backend_reports_missing_port() {
    let dir = temp_dir("hardware");
    let mut s = Session::new(DataStore::new(&dir, None), clock());
    let mut cfg = Config::default();
    cfg.backend = Backend::Hardware;
    cfg.device = DeviceKind::Radio;
    cfg.comport = "/dev/reddv-no-such-port".into();
    assert!(s.save_config(cfg).saved);
    let err = s.command(Command::SetSerial { on: true }, 0).unwrap_err();
    assert!(err.contains("Cannot open /dev/reddv-no-such-port"), "{err}");
    assert!(s.snapshot().general_fault);
    assert!(!s.snapshot().serial_on);
}

#[test]
fn setup_validation_and_ptt_limit() {
    let mut r = Rig::new("setup", DeviceKind::AmbeSerial);
    let mut bad = r.s.config().clone();
    bad.my_call = "X".into();
    bad.frequency = "1234".into();
    let out = r.s.save_config(bad);
    assert!(!out.saved && out.errors.len() == 2);
    r.connect_dmr();
    let out = r.s.save_config(r.s.config().clone());
    assert!(out.saved && out.reconnect.is_empty(), "Setup saves while connected; unchanged needs no reconnect");
    r.cmd(Command::SetPtt { on: true });
    r.run(1_000);
    let s = r.snap();
    assert_eq!(s.activity, Activity::Tx);
    assert_eq!(s.station.call, "N0CALL");
    assert_eq!(s.tx_timer, "00:00:01");
    r.run(5 * 60_000);
    let s = r.snap();
    assert!(!s.ptt && s.tx_timer.is_empty());
    assert_eq!(s.activity, Activity::Listening);
    assert_eq!(s.general_status, "Transmit limit reached; PTT released");
}

#[test]
fn muting_a_mode_silences_its_audio_but_shows_its_calls_and_blocks_transmit() {
    let mut r = Rig::new("modemute", DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetModeMute { mode: Mode::Dmr, on: true });
    let s = r.snap();
    assert!(s.gains.iter().any(|g| g.mode == Mode::Dmr && g.mute));
    assert!(s.tx_note.contains("DMR is muted"), "{}", s.tx_note);
    assert!(s.tx_note.contains("cannot hear"), "{}", s.tx_note);
    // A muted mode's calls still show (caller, Lastheard), like Speaker
    // mute for that mode: only the audio is dropped.
    r.s.take_pcm();
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 12, slot: 1 } });
    let mut heard = 0;
    for _ in 0..10 {
        r.run(30);
        heard += r.s.take_pcm().len();
    }
    let s = r.snap();
    assert_eq!((s.activity, s.station.call.as_str()), (Activity::Rx, "N0TEST"));
    assert!(s.lastheard.last().unwrap().played);
    assert_eq!(heard, 0, "no audio from a muted mode");
    r.run(3_000);
    r.s.take_pcm();
    // Unmuted, the same call is heard.
    r.cmd(Command::SetModeMute { mode: Mode::Dmr, on: false });
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 12, slot: 1 } });
    let mut heard = 0;
    for _ in 0..10 {
        r.run(30);
        heard += r.s.take_pcm().len();
    }
    assert!(heard > 0, "audio once unmuted");
    r.run(3_000);
    // A muted mode cannot transmit: you cannot hear whether the channel
    // is in use. Reply is off on it too.
    r.cmd(Command::SetModeMute { mode: Mode::Dmr, on: true });
    assert!(!r.snap().ptt_enabled);
    assert!(!r.snap().reply.enabled);
    let err = r.s.command(Command::SetPtt { on: true }, r.now).unwrap_err();
    assert!(err.contains("muted"), "{err}");
    r.run(100);
    assert!(!r.snap().ptt && !r.snap().transmitting);
    // Muting while transmitting releases PTT.
    r.cmd(Command::SetModeMute { mode: Mode::Dmr, on: false });
    assert!(r.snap().tx_note.is_empty());
    r.cmd(Command::SetPtt { on: true });
    r.run(100);
    assert!(r.snap().ptt);
    r.cmd(Command::SetModeMute { mode: Mode::Dmr, on: true });
    r.run(100);
    assert!(!r.snap().ptt);
    // Saved with the user settings.
    r.reopen();
    assert!(r.snap().gains.iter().any(|g| g.mode == Mode::Dmr && g.mute));
}

#[test]
fn speaker_mute_blocks_the_pc_operator_but_not_a_remote() {
    use reddv_core::session::OsEndpoint;
    let mut r = Rig::new("spkmute", DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetCallType { call_type: CallType::Group });
    r.cmd(Command::SetDial { text: "3100".into() });
    assert!(r.snap().ptt_enabled);
    // Speaker mute: the PC operator cannot hear, so cannot transmit.
    r.cmd(Command::SetSpeakerMute { on: true });
    let s = r.snap();
    assert!(!s.ptt_enabled);
    assert!(s.tx_note.contains("Speaker mute is on") && s.tx_note.contains("cannot hear"), "{}", s.tx_note);
    let err = r.s.command(Command::SetPtt { on: true }, r.now).unwrap_err();
    assert!(err.contains("Speaker mute"), "{err}");
    // A remote in control is not blocked by the PC's Speaker mute.
    r.s.set_remote_controlled(true);
    assert!(r.snap().ptt_enabled);
    assert!(r.snap().tx_note.is_empty(), "{}", r.snap().tx_note);
    r.cmd(Command::SetPtt { on: true });
    r.run(100);
    assert!(r.snap().ptt);
    r.cmd(Command::SetPtt { on: false });
    r.run(3_000);
    r.s.set_remote_controlled(false);
    // Unmuted: PTT works; muting during an over releases it.
    r.cmd(Command::SetSpeakerMute { on: false });
    r.cmd(Command::SetPtt { on: true });
    r.run(100);
    assert!(r.snap().ptt);
    r.cmd(Command::SetSpeakerMute { on: true });
    r.run(100);
    assert!(!r.snap().ptt);
    r.cmd(Command::SetSpeakerMute { on: false });
    r.run(3_000);

    // The OS's sound settings only warn (they can be wrong): PTT still works.
    let ep = |name: &str, muted: bool, zero: bool| Some(OsEndpoint { name: name.into(), muted, volume_zero: zero });
    r.s.set_os_audio(ep("Headphones", true, false), ep("Headset Mic", false, false));
    let s = r.snap();
    assert!(s.ptt_enabled);
    assert_eq!(s.tx_warning, "Your speaker (Headphones) is muted in the system sound settings: you may not hear whether the channel is in use.");
    r.s.set_os_audio(ep("Headphones", false, true), ep("Headset Mic", true, false));
    let w = r.snap().tx_warning;
    assert!(w.contains("Your speaker (Headphones) is at volume 0"), "{w}");
    assert!(w.contains("\nYour microphone (Headset Mic) is muted in the system sound settings: you would transmit silence."), "{w}");
    // With a DMR warning too, one per line, the OS ones first.
    r.cmd(Command::SetDial { text: "1234567".into() });
    let w = r.snap().tx_warning;
    assert_eq!(w.lines().count(), 3, "{w}");
    assert!(w.lines().last().unwrap().starts_with("TG 1234567"), "{w}");
    // Not for a remote controller: the PC's devices are not theirs.
    r.s.set_remote_controlled(true);
    assert!(r.snap().tx_warning.starts_with("TG 1234567"), "{}", r.snap().tx_warning);
    r.s.set_remote_controlled(false);
    r.s.set_os_audio(ep("Headphones", false, false), None);
    r.cmd(Command::SetDial { text: "3100".into() });
    assert_eq!(r.snap().tx_warning, "");
}

#[test]
fn dmr_destination_warning_before_ptt() {
    let mut r = Rig::new("txwarn", DeviceKind::AmbeServer);
    r.connect_dmr();
    // A known BrandMeister talkgroup: nothing to say.
    r.cmd(Command::SetCallType { call_type: CallType::Group });
    r.cmd(Command::SetDial { text: "3100".into() });
    assert_eq!(r.snap().tx_warning, "");
    // A number the talkgroup list does not know.
    r.cmd(Command::SetDial { text: "1234567".into() });
    let w = r.snap().tx_warning;
    assert!(w.contains("TG 1234567 is not in BrandMeister's talkgroup list"), "{w}");
    // A private call, whatever the number.
    r.cmd(Command::SetDial { text: "9990".into() });
    r.cmd(Command::SetCallType { call_type: CallType::Private });
    let s = r.snap();
    assert!(s.tx_warning.starts_with("Private call to ID 9990"), "{}", s.tx_warning);
    assert!(s.tx_warning.ends_with(", not a talkgroup."), "{}", s.tx_warning);
    // Advice only: PTT still keys.
    assert!(s.ptt_enabled);
    // Another mode selected: no DMR warning.
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.cmd(Command::SelectMode { mode: Mode::DStar });
    assert_eq!(r.snap().tx_warning, "");
}

#[test]
fn transmit_to_simulated_parrot_and_hear_echo() {
    let mut r = Rig::new("parrot", DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetDial { text: "9990".into() });
    r.cmd(Command::SetCallType { call_type: CallType::Private });
    r.cmd(Command::SetPtt { on: true });
    let tone: [i16; 160] = std::array::from_fn(|i| ((i as f64 * 0.5).sin() * 5000.0) as i16);
    for _ in 0..60 {
        r.s.feed_mic(r.now, &tone);
        r.run(20);
    }
    let s = r.snap();
    assert!(s.transmitting && s.activity == Activity::Tx);
    assert!(s.mic_level > 10);
    assert!(s.general_status.starts_with("Transmitting to ID 9990"), "{}", s.general_status);
    r.cmd(Command::SetPtt { on: false });
    r.run(100);
    assert!(!r.snap().transmitting);
    // Echo arrives about a second after the terminator.
    r.run(1_500);
    let s = r.snap();
    assert_eq!(s.activity, Activity::Rx);
    assert_eq!(s.station.call, "PARROT");
    r.run(2_500);
    let s = r.snap();
    assert_eq!(s.lastheard.last().unwrap().call, "PARROT");
    assert_eq!(s.activity, Activity::Listening);
}

#[test]
fn vox_keys_and_releases() {
    let mut r = Rig::new("vox", DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetDial { text: "9990".into() });
    r.cmd(Command::SetVox { enabled: true, threshold: 1000, hang_ms: 500 });
    let loud: [i16; 160] = std::array::from_fn(|i| if i % 2 == 0 { 4000 } else { -4000 });
    let quiet = [0i16; 160];
    for _ in 0..10 {
        r.s.feed_mic(r.now, &loud);
        r.run(20);
    }
    assert!(r.snap().transmitting, "VOX keyed");
    for _ in 0..40 {
        r.s.feed_mic(r.now, &quiet);
        r.run(20);
    }
    assert!(!r.snap().transmitting, "VOX released after hang");
}

#[test]
fn freedmr_link_static_talkgroups_without_transmitting() {
    let mut r = Rig::new("freedmr", DeviceKind::AmbeServer);
    let mut cfg = r.s.config().clone();
    cfg.dmr_network = DmrNetwork::FREEDMR;
    cfg.dmr_use_freedmr = true;
    assert!(r.s.save_config(cfg).saved);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    r.cmd(Command::SetProtocol { mode: Mode::Dmr, on: true });
    let s = r.snap();
    // Turning DMR on signs in to the server in the DMR tile:
    // the default, EU; the bar shows nothing for FreeDMR.
    assert_eq!(s.tiles[0].status, "Signing in to master…");
    assert!(!s.link.visible);
    assert!(s.dmr_picker.show_server && s.dmr_picker.on);
    assert_eq!((s.dmr_picker.servers.clone(), s.dmr_picker.server.as_str()), (vec!["EU".to_string(), "UK".into(), "US".into()], "EU"));
    // Another server while on signs in again there.
    r.cmd(Command::SelectDmrServer { name: "UK".into() });
    r.run(500);
    let s = r.snap();
    assert_eq!(s.tiles[0].status, "Connected to master", "{}", s.general_status);
    assert_eq!(s.master, "FreeDMR UK");
    r.cmd(Command::NetworkLinkTalkgroup { talkgroup: 91, slot: 2 });
    r.cmd(Command::NetworkLinkTalkgroup { talkgroup: 235, slot: 2 });
    let nt = r.s.talkgroup_context().options.unwrap();
    assert_eq!((nt.ts2.clone(), nt.live), (vec![91, 235], true));
    r.cmd(Command::NetworkUnlinkTalkgroup { talkgroup: 91, slot: None });
    assert_eq!(r.s.talkgroup_context().options.unwrap().ts2, vec![235]);
    // Calls arrive with binary flags and still display.
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_902, dst: 235, bursts: 6, slot: 1 } });
    r.run(150);
    assert_eq!(r.snap().station.call, "N1TEST");
    r.run(1_500);
    // Parrot over the binary dialect.
    r.cmd(Command::SetDial { text: "9990".into() });
    r.cmd(Command::SetPtt { on: true });
    let tone: [i16; 160] = std::array::from_fn(|i| ((i as f64 * 0.4).sin() * 5000.0) as i16);
    for _ in 0..30 {
        r.s.feed_mic(r.now, &tone);
        r.run(20);
    }
    r.cmd(Command::SetPtt { on: false });
    r.run(2_000);
    assert_eq!(r.snap().lastheard.last().unwrap().call, "PARROT");
    // Options persist across restart.
    r.reopen();
    assert_eq!(r.s.talkgroup_context().options.unwrap().ts2, vec![235]);
    // Turning DMR on signs in to the server in the tile; Unlink disconnects.
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    r.cmd(Command::SetProtocol { mode: Mode::Dmr, on: true });
    r.run(500);
    assert_eq!(r.snap().tiles[0].status, "Connected to master");
    r.cmd(Command::Unlink);
    assert_eq!(r.snap().tiles[0].status, "Not connected");
}

#[test]
fn network_options_are_a_setup_field_the_talkgroups_tab_edits() {
    let mut r = Rig::new("freedmr-options", DeviceKind::AmbeServer);
    let mut cfg = r.s.config().clone();
    cfg.dmr_network = DmrNetwork::FREEDMR;
    cfg.dmr_use_freedmr = true;
    cfg.freedmr_options = " \"TS2=235;DIAL=0;TIMER=10;LANG=en_GB;\" ".into();
    cfg.dmrplus_options = "StartRef=4000;RelinkTime=60;".into();
    assert!(r.s.save_config(cfg).saved);
    assert_eq!(r.s.saved_config().freedmr_options, "TS2=235;DIAL=0;TIMER=10;LANG=en_GB;", "trimmed, quotes removed");
    assert_eq!(r.s.talkgroup_context().options.unwrap().ts2, vec![235]);
    // A static added on the Talkgroups tab rewrites the Setup string and keeps the other keys.
    r.cmd(Command::NetworkLinkTalkgroup { talkgroup: 91, slot: 2 });
    assert_eq!(r.s.saved_config().freedmr_options, "TS1=;TS2=235,91;DIAL=0;TIMER=10;LANG=en_GB;");
    assert_eq!(r.s.config().freedmr_options, r.s.saved_config().freedmr_options);
    r.cmd(Command::NetworkUnlinkAll);
    assert_eq!(r.s.saved_config().freedmr_options, "TS1=;TS2=;DIAL=0;TIMER=10;LANG=en_GB;");
    // Each network has its own; DMR+ statics use its own spelling.
    let mut cfg = r.s.saved_config();
    cfg.dmr_network = DmrNetwork::DMRPLUS;
    cfg.dmr_use_dmrplus = true;
    assert!(r.s.save_config(cfg).saved);
    r.cmd(Command::NetworkLinkTalkgroup { talkgroup: 262, slot: 2 });
    assert_eq!(r.s.saved_config().dmrplus_options, "StartRef=4000;RelinkTime=60;TS1_1=0;TS2_1=262;");
    assert_eq!(r.s.saved_config().freedmr_options, "TS1=;TS2=;DIAL=0;TIMER=10;LANG=en_GB;");
    // Too long or not plain text: Setup refuses it.
    let mut cfg = r.s.saved_config();
    cfg.systemx_options = "TS2=".to_string() + &"1,".repeat(100);
    assert!(!r.s.save_config(cfg).saved);
    let mut cfg = r.s.saved_config();
    cfg.adn_options = "TS2=91;
".into();
    let out = r.s.save_config(cfg);
    assert!(out.saved, "a trailing newline is trimmed: {:?}", out.errors);
    // Kept across restarts.
    r.reopen();
    assert_eq!(r.s.config().dmrplus_options, "StartRef=4000;RelinkTime=60;TS1_1=0;TS2_1=262;");
}

#[test]
fn dmrplus_picks_a_master_from_the_list_and_links() {
    let mut r = Rig::new("dmrplus", DeviceKind::AmbeServer);
    r.use_dmr_networks();
    r.connect_dmr();
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::DMRPLUS, other: None });
    let d = r.snap().dmr_picker;
    assert!(d.show_server && !r.snap().link.visible);
    assert_eq!(d.servers, ["IPSC2-DL-Sim", "IPSC2-VK-Sim"]);
    assert_eq!(r.snap().tiles[0].state, LinkState::Off, "waits for a server");
    assert_eq!(r.snap().tiles[0].status, "Choose a server in the DMR tile");
    // DMR is on: picking the server signs in to it.
    r.cmd(Command::SelectDmrServer { name: "IPSC2-VK-Sim".into() });
    r.run(500);
    let s = r.snap();
    assert_eq!(s.tiles[0].state, LinkState::Linked);
    assert!(s.master.starts_with("DMR+ IPSC2-VK-Sim"), "{}", s.master);
}

#[test]
fn other_dmr_networks_are_listed_under_their_own_heading() {
    let mut r = Rig::new("dmr-other", DeviceKind::AmbeServer);
    let mut cfg = r.s.config().clone();
    cfg.dmr_use_other = true;
    assert!(r.s.save_config(cfg).saved);
    r.connect_dmr();
    let d = r.snap().dmr_picker;
    assert_eq!(d.networks, ["BM", "OTHER:ipsc3", "OTHER:hamnet"]);
    assert_eq!(d.labels, ["BrandMeister", "IPSC3", "HamNet Sim"]);
    assert_eq!(d.groups, ["", "Other networks", "Other networks"]);
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::OTHER, other: Some("hamnet".into()) });
    let d = r.snap().dmr_picker;
    assert_eq!((d.network.as_str(), d.servers.clone()), ("OTHER:hamnet", vec!["HamNet-1".to_string()]));
    // Another of the other networks: its own servers.
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::OTHER, other: Some("ipsc3".into()) });
    let d = r.snap().dmr_picker;
    assert_eq!(d.network, "OTHER:ipsc3");
    assert_eq!(d.servers, ["IPSC3-UK", "IPSC3-US"]);
    assert!(r.s.command(Command::SelectDmrNetwork { network: DmrNetwork::OTHER, other: Some("nope".into()) }, r.now).is_err());
    r.cmd(Command::SelectDmrServer { name: "IPSC3-US".into() });
    r.run(500);
    let s = r.snap();
    assert_eq!(s.tiles[0].state, LinkState::Linked);
    assert!(s.master.starts_with("IPSC3 IPSC3-US"), "{}", s.master);
    assert_eq!(r.s.saved_config().dmr_network, DmrNetwork::OTHER);
}

#[test]
fn aprs_chat_with_simulated_server() {
    let mut r = Rig::new("aprs", DeviceKind::AmbeServer);
    assert!(r.s.command(Command::AprsSend { to: "N1TEST".into(), text: "hi".into() }, r.now).is_err(), "APRS off");
    let mut cfg = r.s.config().clone();
    cfg.dstar_aprs = true;
    assert!(r.s.save_config(cfg).saved);
    r.run(40);
    assert!(r.snap().aprs_status.starts_with("Simulated"));
    r.cmd(Command::AprsSend { to: "n1test".into(), text: "Hello | there".into() });
    let s = r.snap();
    assert_eq!(s.aprs_log.len(), 2);
    assert!(s.aprs_log[0].outgoing && s.aprs_log[0].to == "N1TEST" && s.aprs_log[0].text == "Hello  there");
    assert_eq!(s.aprs_log[1].from, "N1TEST");
    assert_eq!(s.aprs_unread, 1);
    assert_eq!(s.aprs_recipients[0], "N1TEST");
    r.cmd(Command::AprsMarkRead);
    assert_eq!(r.snap().aprs_unread, 0);
}

#[test]
fn transmit_on_a_linked_reflector() {
    let mut r = Rig::new("reftx", DeviceKind::AmbeServer);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    dstar_on_and_link(&mut r);
    assert_eq!(r.snap().tiles[1].state, LinkState::Linked);
    r.cmd(Command::SetPtt { on: true });
    let tone: [i16; 160] = std::array::from_fn(|i| ((i as f64 * 0.3).sin() * 4000.0) as i16);
    for _ in 0..20 {
        r.s.feed_mic(r.now, &tone);
        r.run(20);
    }
    let s = r.snap();
    assert!(s.transmitting, "{}", s.general_status);
    assert_eq!(s.general_status, "Transmitting on D-STAR");
    assert_eq!(s.activity, Activity::Tx);
    r.cmd(Command::SetPtt { on: false });
    r.run(100);
    assert!(!r.snap().transmitting);
    assert_eq!(r.snap().general_status, "Transmission ended");
}

#[test]
fn radio_modem_relays_rf_calls_to_the_network() {
    let mut r = Rig::new("rf", DeviceKind::Radio);
    r.connect_dmr();
    // A handheld calls the parrot through the hotspot.
    r.cmd(Command::Simulate { event: SimEvent::RfDmrCall { src: 3_109_903, dst: 9990, private: true, bursts: 12 } });
    r.run(200);
    let s = r.snap();
    assert_eq!(s.activity, Activity::Tx, "relaying RF to the network");
    assert_eq!(s.station.call, "N0SIM");
    assert_eq!(s.station.destination, "ID 9990");
    assert_eq!(s.lastheard.last().unwrap().call, "N0SIM");
    // The simulated master's parrot echoes it back to the radio.
    r.run(3_000);
    let s = r.snap();
    assert_eq!(s.lastheard.last().unwrap().call, "PARROT", "{:?}", s.lastheard);
}

#[test]
fn radio_modem_relays_rf_dstar_to_the_reflector() {
    let mut r = Rig::new("rf-dstar", DeviceKind::Radio);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    dstar_on_and_link(&mut r);
    assert_eq!(r.snap().tiles[1].state, LinkState::Linked);
    r.cmd(Command::Simulate { event: SimEvent::RfDStarCall { call: "N0SIM".into(), frames: 30 } });
    r.run(200);
    let s = r.snap();
    assert!(s.transmitting, "relaying");
    assert_eq!(s.station.call, "N0SIM");
    assert_eq!(s.lastheard.last().unwrap().mode, "D-STAR");
    r.run(1_000);
    assert!(!r.snap().transmitting, "EOT ends the relay");
}

#[test]
fn unlink_during_rf_dstar_relay_does_not_leave_tx_stuck() {
    let mut r = Rig::new("rf-stuck", DeviceKind::Radio);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    dstar_on_and_link(&mut r);
    r.cmd(Command::Simulate { event: SimEvent::RfDStarCall { call: "N0SIM".into(), frames: 100 } });
    r.run(200);
    assert!(r.snap().transmitting);
    r.cmd(Command::Unlink);
    r.run(1_500);
    let s = r.snap();
    assert!(!s.transmitting, "relay ended after unlink");
    assert_ne!(s.activity, Activity::Tx);
    r.cmd(Command::SetSerial { on: false });
    assert!(!r.snap().transmitting);
}

#[test]
fn out_of_the_box_dial_is_group_tg_505() {
    let r = Rig::new("default-dial", DeviceKind::AmbeServer);
    let s = r.snap();
    assert_eq!((s.dial_text.as_str(), s.call_type), ("505", CallType::Group));
}

#[test]
fn changing_mode_during_dmr_tx_ends_the_call() {
    let mut r = Rig::new("mode-switch-tx", DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.run(500);
    r.cmd(Command::SelectMode { mode: Mode::Dmr });
    r.cmd(Command::SetDial { text: "9990".into() });
    r.cmd(Command::SetCallType { call_type: CallType::Private });
    r.cmd(Command::SetPtt { on: true });
    let tone: [i16; 160] = std::array::from_fn(|i| ((i as f64 * 0.3).sin() * 4000.0) as i16);
    for _ in 0..15 {
        r.s.feed_mic(r.now, &tone);
        r.run(20);
    }
    assert!(r.snap().general_status.starts_with("Transmitting to ID 9990"));
    r.cmd(Command::SelectMode { mode: Mode::DStar });
    r.cmd(Command::SetPtt { on: false });
    r.run(800);
    let s = r.snap();
    assert!(!s.transmitting, "{}", s.general_status);
    assert_eq!(s.activity, Activity::Listening);
    // The DMR call was terminated, so the simulated parrot echoes it.
    r.run(2_500);
    assert_eq!(r.snap().lastheard.last().unwrap().call, "PARROT");
}

#[test]
fn rf_call_after_lost_terminator_uses_its_own_ids() {
    let mut r = Rig::new("rf-lost-term", DeviceKind::Radio);
    r.connect_dmr();
    r.cmd(Command::Simulate { event: SimEvent::RfDmrCall { src: 3_109_903, dst: 91, private: false, bursts: 40 } });
    r.run(300);
    r.cmd(Command::SetSerial { on: false });
    r.connect_dmr();
    r.cmd(Command::Simulate { event: SimEvent::RfDmrCall { src: 3_109_902, dst: 505, private: false, bursts: 6 } });
    r.run(200);
    let s = r.snap();
    assert_eq!(s.station.call, "N1TEST");
    assert_eq!(s.lastheard.last().unwrap().call, "N1TEST");
}

#[test]
fn slot_flags_follow_brandmeister_ascii_bit_order() {
    use reddv_core::dmr::{slot_of, is_private, BurstKind};
    // Base values are TS1; TS2 sets bit 0; the parrot echo adds the private bit 1.
    assert_eq!(BurstKind::Header.tx_flags_on(1), 0x18);
    assert_eq!(BurstKind::Header.tx_flags_on(2), 0x19);
    assert_eq!(BurstKind::Voice(5).tx_flags_on(2), 0x51);
    assert_eq!(BurstKind::from_rx_flags(0x1B), Some(BurstKind::Header));
    assert_eq!(BurstKind::from_rx_flags(0x53), Some(BurstKind::Voice(5)));
    assert_eq!((slot_of(0x1A), is_private(0x1A)), (1, true));
    assert_eq!((slot_of(0x29), is_private(0x29)), (2, false));
}

#[test]
fn duplex_sign_in_declares_two_slots() {
    use reddv_core::dmr::{config_packet, StationConfig};
    let mut st = StationConfig {
        callsign: "N0CALL".into(), id: 3_109_900, frequency_hz: 434_300_000, latitude: "+00.0000".into(),
        longitude: "+000.0000".into(), height: 0, location: "Here".into(), description: "RedDV".into(),
        url: String::new(), software: "x".into(), client: "Windows:RedDV".into(), duplex: false,
    };
    let simplex = config_packet(&st);
    st.duplex = true;
    let duplex = config_packet(&st);
    assert_eq!((simplex.len(), duplex.len()), (306, 306));
    assert_eq!(&simplex[20..38], b"434300000434300000");
    assert_eq!(&duplex[20..38], b"429300000434300000");
    // Description 19 + slots: the 20th character is `3` only for duplex.
    let desc = 4 + 8 + 8 + 9 + 9 + 2 + 2 + 8 + 9 + 3 + 20;
    assert_eq!(simplex[desc + 19], b' ');
    assert_eq!(duplex[desc + 19], b'3');
}

fn duplex_rig(name: &str) -> Rig {
    let mut r = Rig::new(name, DeviceKind::AmbeServer);
    let mut cfg = r.s.config().clone();
    cfg.dmr_duplex = true;
    assert!(r.s.save_config(cfg).saved);
    r.connect_dmr();
    r
}

#[test]
fn received_slot_is_shown_and_filtered() {
    let mut r = duplex_rig("rxslot");
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 10, slot: 2 } });
    r.run(200);
    let s = r.snap();
    assert_eq!(s.rx_slot, Some(2));
    assert_eq!(s.station.mode, "DMR TS2");
    assert_eq!((s.lastheard[0].slot, s.lastheard[0].played), (2, true));
    r.run(2_000);
    assert_eq!(r.snap().rx_slot, None);
    // Speaker on TS1 only: a TS2 call is listed but not played.
    r.cmd(Command::SetRxSlots { slots: RxSlots::Ts1 });
    r.s.take_pcm();
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_902, dst: 505, bursts: 10, slot: 2 } });
    r.run(400);
    let s = r.snap();
    assert_eq!(s.rx_slot, None);
    assert_eq!(s.activity, Activity::Listening);
    assert!(r.s.take_pcm().is_empty(), "filtered slot must not reach the speaker");
    let row = s.lastheard.last().unwrap();
    assert_eq!((row.call.as_str(), row.slot, row.played), ("N1TEST", 2, false));
}

#[test]
fn first_slot_holds_the_speaker_then_the_other_takes_over() {
    let mut r = duplex_rig("bothslots");
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 10, slot: 1 } });
    r.run(100);
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_902, dst: 505, bursts: 30, slot: 2 } });
    r.run(300);
    let s = r.snap();
    assert_eq!(s.rx_slot, Some(1), "TS1 arrived first and keeps the speaker");
    assert_eq!(s.station.call, "N0TEST");
    let ts2 = s.lastheard.iter().find(|row| row.slot == 2).expect("TS2 call listed");
    assert!(!ts2.played);
    // TS1 ends after 10 bursts; TS2 is still going and takes the speaker.
    r.run(700);
    let s = r.snap();
    assert_eq!(s.rx_slot, Some(2));
    assert_eq!(s.station.call, "N1TEST");
    assert!(s.lastheard.iter().find(|row| row.slot == 2).unwrap().played);
    assert_eq!(s.lastheard.len(), 2, "the waiting call's row is reused");
}

#[test]
fn tx_slot_choice_needs_duplex() {
    let mut r = Rig::new("txslot", DeviceKind::AmbeServer);
    r.connect_dmr();
    assert_eq!(r.snap().tx_slot, 1, "BrandMeister default is TS1");
    assert!(r.s.command(Command::SetTxSlot { slot: 2 }, r.now).is_err(), "simplex has one slot");
    let mut r = duplex_rig("txslot2");
    r.cmd(Command::SetTxSlot { slot: 2 });
    assert_eq!(r.snap().tx_slot, 2);
    assert!(r.snap().dual_slot);
}

#[test]
fn unlink_slot_sends_a_short_tg_4000_call() {
    let mut r = duplex_rig("unlink4000");
    r.cmd(Command::UnlinkSlot { slot: 2 });
    assert!(r.snap().unlinking);
    assert!(r.s.command(Command::UnlinkSlot { slot: 1 }, r.now).is_err(), "one at a time");
    r.run(1_000);
    let s = r.snap();
    assert!(!s.unlinking);
    assert_eq!(s.general_status, "Short call sent");
    // Three headers, each on TS2.
    assert_eq!(r.s.sim_master_unlinked(), Some(vec![2, 2, 2]));
}

#[test]
fn link_talkgroup_with_a_short_call() {
    let mut r = duplex_rig("linkcall");
    assert!(r.s.command(Command::LinkTalkgroupByCall { talkgroup: 0, slot: 1 }, r.now).is_err());
    r.cmd(Command::LinkTalkgroupByCall { talkgroup: 505, slot: 1 });
    let s = r.snap();
    assert!(s.unlinking);
    assert!(s.general_status.starts_with("Linking TG 505 on TS1"), "{}", s.general_status);
    assert_eq!(s.bm_talkgroup, "505");
    r.run(1_000);
    assert!(!r.snap().unlinking);
    // Not a TG 4000 call, so the simulated master records no unlink.
    assert_eq!(r.s.sim_master_unlinked(), Some(vec![]));
}


// ------------------------------------------------------------------ plugins

use reddv_core::plugin::testing::{fake_spawner, install_fake};

fn with_fake_plugins(r: &mut Rig, plugins: &[(&str, &[&str])]) {
    let dir = r.dir.join("plugins");
    for (id, _) in plugins {
        install_fake(&dir, id);
    }
    let spec = plugins.iter().map(|(id, c)| (id.to_string(), c.iter().map(|s| s.to_string()).collect())).collect();
    r.s.set_plugin_spawner(fake_spawner(spec), r.now);
    r.run(40);
}

/// Plugin audio gets the mode's gains in software; 0 dB keeps the fake tone exact.
fn flat_gains(r: &mut Rig) {
    for mode in [Mode::Dmr, Mode::DStar] {
        r.cmd(Command::SetGain { mode, mic: 0, spk: 0 });
    }
}

fn tone_blocks(r: &mut Rig) -> usize {
    // The fake plugin decodes to a 1 kHz tone at amplitude 4000; the simulated
    // hardware vocoder returns other audio.
    r.s.take_pcm().iter().filter(|b| b.iter().map(|x| x.unsigned_abs()).max() == Some(4000)).count()
}

#[test]
fn plugins_only_device_receives_and_transmits_dmr() {
    let mut r = Rig::new("plugonly", DeviceKind::Plugins);
    flat_gains(&mut r);
    with_fake_plugins(&mut r, &[("soft-ambe", &["ambe2-dmr", "ambe-dstar"])]);
    r.connect_dmr();
    let s = r.snap();
    assert!(s.plugins.visible);
    assert_eq!(s.plugins.plugins[0].state, reddv_core::plugin::PluginState::Ready);
    let dmr = s.plugins.codecs.iter().find(|c| c.id == "ambe2-dmr").unwrap();
    assert_eq!(dmr.active.as_deref(), Some("soft-ambe"));
    assert!(dmr.providers.iter().all(|p| p.id != "device"), "no hardware provider");
    assert!(s.codecs.is_empty(), "no AMBE profile pills without a hardware vocoder: {:?}", s.codecs);
    let dmr_voc = s.vocoders.iter().find(|v| v.mode == Mode::Dmr).unwrap();
    assert_eq!(dmr_voc.source, "software");
    let fusion_voc = s.vocoders.iter().find(|v| v.mode == Mode::Fusion).unwrap();
    assert_eq!(fusion_voc.source, "none");
    // Receive: the plugin decodes.
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 6, slot: 1 } });
    r.run(500);
    assert!(tone_blocks(&mut r) >= 6);
    // Transmit: the plugin encodes and the simulated parrot echoes the call.
    r.run(1_500);
    r.cmd(Command::SetDial { text: "9990".into() });
    r.cmd(Command::SetCallType { call_type: CallType::Private });
    assert!(r.snap().ptt_enabled);
    r.cmd(Command::SetPtt { on: true });
    for _ in 0..30 {
        r.s.feed_mic(r.now, &[1000; 160]);
        r.run(20);
    }
    assert!(r.snap().transmitting);
    assert_eq!(r.snap().station.codec, "AMBE+2 - Plugin", "shown while transmitting too");
    r.cmd(Command::SetPtt { on: false });
    r.run(1_800);
    assert_eq!(r.snap().station.call, "PARROT");
}

#[test]
fn providers_stack_and_switch_live() {
    let mut r = Rig::new("plugswitch", DeviceKind::AmbeServer);
    flat_gains(&mut r);
    with_fake_plugins(&mut r, &[("alpha", &["ambe2-dmr"]), ("beta", &["ambe2-dmr", "imbe-p25"])]);
    r.connect_dmr();
    let dmr = |r: &Rig| r.snap().plugins.codecs.into_iter().find(|c| c.id == "ambe2-dmr").unwrap();
    let ids: Vec<String> = dmr(&r).providers.iter().map(|p| p.id.clone()).collect();
    assert_eq!(ids, ["device", "alpha", "beta"], "hardware first, then plugins in order");
    assert_eq!(dmr(&r).active.as_deref(), Some("device"), "Auto prefers hardware");
    let p25 = r.snap().plugins.codecs.into_iter().find(|c| c.id == "imbe-p25").unwrap();
    assert_eq!(p25.active.as_deref(), Some("beta"));
    // Choose a plugin for DMR: received audio now comes from it.
    r.cmd(Command::SetCodecProvider { codec: "ambe2-dmr".into(), provider: "beta".into() });
    assert_eq!(dmr(&r).active.as_deref(), Some("beta"));
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 6, slot: 1 } });
    r.run(300);
    assert_eq!(r.snap().station.codec, "AMBE+2 - Plugin", "the station panel names the codec and its source");
    r.run(200);
    assert!(tone_blocks(&mut r) >= 6);
    // Switch beta off for DMR: falls back to Auto order (hardware).
    r.cmd(Command::SetProviderEnabled { codec: "ambe2-dmr".into(), provider: "beta".into(), on: false });
    assert_eq!(dmr(&r).active.as_deref(), Some("device"));
    r.run(2_000);
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_902, dst: 91, bursts: 6, slot: 1 } });
    r.run(300);
    assert_eq!(r.snap().station.codec, "AMBE+2 - Hardware");
    r.run(2_000);
    assert_eq!(r.snap().station.codec, "", "cleared with the station after the call");
    // Force plugins only: hardware off too, alpha takes over.
    r.cmd(Command::SetProviderEnabled { codec: "ambe2-dmr".into(), provider: "device".into(), on: false });
    assert_eq!(dmr(&r).active.as_deref(), Some("alpha"));
    // Everything off: no provider and no PTT.
    r.cmd(Command::SetProviderEnabled { codec: "ambe2-dmr".into(), provider: "alpha".into(), on: false });
    assert_eq!(dmr(&r).active, None);
    assert!(!r.snap().ptt_enabled);
    // Disabling a plugin persists across restarts.
    r.cmd(Command::SetPluginEnabled { id: "alpha".into(), on: false });
    r.reopen();
    let s = r.snap();
    let alpha = s.plugins.plugins.iter().find(|p| p.id == "alpha").unwrap();
    assert!(!alpha.enabled);
}

#[test]
fn p25_appears_with_an_imbe_plugin_links_and_transmits() {
    let mut r = Rig::new("p25", DeviceKind::AmbeServer);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    let p25 = |r: &Rig| r.snap().tiles.into_iter().find(|t| t.mode == Mode::P25).unwrap();
    assert!(p25(&r).plugin_missing && !p25(&r).available);
    assert!(p25(&r).status.contains("IMBE plugin missing"));
    let err = r.s.command(Command::SetProtocol { mode: Mode::P25, on: true }, r.now).unwrap_err();
    assert!(err.contains("IMBE vocoder plugin"), "{err}");
    assert!(r.snap().plugins.visible && r.snap().plugins.imbe_missing);
    // A plugin offering IMBE makes P25 visible and usable.
    with_fake_plugins(&mut r, &[("imbe", &["imbe-p25"])]);
    assert!(!p25(&r).plugin_missing && p25(&r).available);
    assert_eq!(p25(&r).status, "Not linked");
    assert!(!r.snap().plugins.imbe_missing);
    r.cmd(Command::SetProtocol { mode: Mode::P25, on: true });
    let s = r.snap();
    assert_eq!(s.selected_mode, Some(Mode::P25));
    assert!(s.link.visible);
    assert_eq!(s.link.reflectors, ["10100", "10200", "31672"]);
    assert_eq!(s.link.reflector, "10200", "default selection");
    r.cmd(Command::SelectReflector { name: "31672".into() });
    r.cmd(Command::Link);
    r.run(500);
    assert_eq!(p25(&r).state, LinkState::Linked, "{}", r.snap().general_status);
    // PTT: the plugin encodes IMBE for the reflector.
    assert!(r.snap().ptt_enabled);
    r.cmd(Command::SetPtt { on: true });
    for _ in 0..20 {
        r.s.feed_mic(r.now, &[1000; 160]);
        r.run(20);
    }
    assert!(r.snap().transmitting);
    r.cmd(Command::SetPtt { on: false });
    r.run(500);
    assert!(!r.snap().transmitting);
    // The selection persists; removing the plugin turns P25 off and shows the note again.
    r.cmd(Command::SetPluginEnabled { id: "imbe".into(), on: false });
    r.run(100);
    let t = p25(&r);
    assert!(!t.on && t.plugin_missing);
    assert!(t.status.contains("IMBE plugin missing"));
    assert!(r.snap().general_status.contains("IMBE"), "{}", r.snap().general_status);
    // P25 stays off on the next start, but is still the remembered mode.
    r.cmd(Command::SetPluginEnabled { id: "imbe".into(), on: true });
    r.run(200);
    r.cmd(Command::SetProtocol { mode: Mode::P25, on: true });
    r.reopen();
    assert_eq!(r.s.user().p25, "31672");
    r.s.set_plugin_spawner(fake_spawner(vec![("imbe".into(), vec!["imbe-p25".into()])]), r.now);
    r.cmd(Command::SetSerial { on: true });
    r.run(400);
    assert!(!p25(&r).on, "nothing comes on by itself");
}

#[test]
fn missing_vocoder_hardware_still_allows_plugin_modes() {
    let mut r = Rig::new("nohw", DeviceKind::AmbeSerial);
    let mut cfg = r.s.config().clone();
    cfg.backend = Backend::Hardware;
    cfg.ambe_comport = "/dev/reddv-no-such-thumbdv".into();
    assert!(r.s.save_config(cfg).saved);
    // Without plugins the missing port is an error, as before.
    assert!(r.s.command(Command::SetSerial { on: true }, r.now).is_err());
    with_fake_plugins(&mut r, &[("imbe", &["imbe-p25"])]);
    r.cmd(Command::SetSerial { on: true });
    r.run(200);
    let s = r.snap();
    assert!(s.device_detected, "{}", s.general_status);
    assert!(s.general_status.contains("Running on vocoder plugins only"), "{}", s.general_status);
    assert!(s.hardware_problem.contains("reddv-no-such-thumbdv"), "{}", s.hardware_problem);
    let tile = |r: &Rig, m: Mode| r.snap().tiles.into_iter().find(|t| t.mode == m).unwrap();
    assert!(tile(&r, Mode::P25).available, "P25 works through the plugin");
    assert!(!tile(&r, Mode::Dmr).available, "DMR needs the missing ThumbDV");
    r.cmd(Command::SetProtocol { mode: Mode::P25, on: true });
    assert!(r.s.command(Command::SetProtocol { mode: Mode::Dmr, on: true }, r.now).is_err());
    r.cmd(Command::SetSerial { on: false });
    assert!(r.snap().hardware_problem.is_empty());
}

#[test]
fn silent_vocoder_hardware_falls_back_after_five_seconds() {
    let mut r = Rig::new("silenthw", DeviceKind::AmbeServer);
    let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut cfg = r.s.config().clone();
    cfg.backend = Backend::Hardware;
    cfg.ambe_server_host = "127.0.0.1".into();
    cfg.ambe_server_port = quiet.local_addr().unwrap().port();
    assert!(r.s.save_config(cfg).saved);
    with_fake_plugins(&mut r, &[("imbe", &["imbe-p25"])]);
    r.cmd(Command::SetSerial { on: true });
    r.run(3_000);
    assert!(!r.snap().device_detected, "still waiting for the vocoder");
    r.run(2_500);
    let s = r.snap();
    assert!(s.device_detected && s.general_status.contains("answered"), "{}", s.general_status);
    assert!(s.tiles.iter().find(|t| t.mode == Mode::P25).unwrap().available);
}

#[test]
fn setup_saves_while_connected_and_reconnect_applies_connection_settings() {
    let mut r = Rig::new("reconnect", DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetProtocol { mode: Mode::Nxdn, on: true });
    r.cmd(Command::SelectReflector { name: "711".into() });
    r.cmd(Command::Link);
    r.run(500);
    r.cmd(Command::SelectMode { mode: Mode::Dmr });
    let tile = |r: &Rig, m: Mode| r.snap().tiles.into_iter().find(|t| t.mode == m).unwrap();
    assert_eq!(tile(&r, Mode::Nxdn).state, LinkState::Linked);
    assert!(r.snap().serial_on);

    // Saving Setup unchanged, as the form sends it, needs no reconnect.
    let mut form = r.s.saved_config();
    form.normalise();
    assert!(r.s.save_config(form).reconnect.is_empty());
    // A live setting applies at once and needs no reconnect.
    let mut cfg = r.s.config().clone();
    cfg.dstar_slow_text = "Live change".into();
    cfg.ptt_limit_minutes = 4;
    let out = r.s.save_config(cfg);
    assert!(out.saved && out.reconnect.is_empty(), "{out:?}");
    assert_eq!(r.s.config().dstar_slow_text.trim_end(), "Live change");
    assert_eq!(r.snap().general_status, "Setup saved");

    // A connection setting is saved but waits; live ones in the same save apply.
    let mut cfg = r.s.config().clone();
    cfg.my_call = "VK2NEW".into();
    cfg.dmr_password = "changed".into();
    cfg.call_log_max_days = 90;
    let out = r.s.save_config(cfg);
    assert!(out.saved);
    assert_eq!(out.reconnect, ["Callsign", "Hotspot password"]);
    assert_eq!(r.s.config().my_call, "N0CALL", "the running connection keeps its callsign");
    assert_eq!(r.s.config().call_log_max_days, 90);
    assert_eq!(r.snap().pending_reconnect, ["Callsign", "Hotspot password"]);
    assert!(r.snap().general_status.contains("Changes to Callsign, Hotspot password take effect when you reconnect"));
    // Undoing the change in a later save clears it.
    let mut cfg = r.s.config().clone();
    cfg.dmr_password = r.s.config().dmr_password.clone();
    cfg.my_call = "VK2NEW".into();
    assert_eq!(r.s.save_config(cfg).reconnect, ["Callsign"]);

    // Reconnect now: everything comes back with the new settings.
    r.cmd(Command::Reconnect);
    r.run(1_000);
    let s = r.snap();
    assert_eq!(r.s.config().my_call, "VK2NEW");
    assert!(s.pending_reconnect.is_empty());
    assert_eq!(tile(&r, Mode::Dmr).state, LinkState::Linked, "{}", s.general_status);
    assert_eq!(tile(&r, Mode::Nxdn).state, LinkState::Linked);
    assert!(tile(&r, Mode::Nxdn).status.contains("711"), "{}", tile(&r, Mode::Nxdn).status);
    assert_eq!(s.selected_mode, Some(Mode::Dmr));
}

#[test]
fn saved_connection_settings_apply_on_the_next_manual_reconnect() {
    let mut r = Rig::new("reconnect-later", DeviceKind::AmbeServer);
    r.connect_dmr();
    let mut cfg = r.s.config().clone();
    cfg.my_call = "VK2LTR".into();
    assert_eq!(r.s.save_config(cfg).reconnect, ["Callsign"]);
    r.cmd(Command::SetSerial { on: false });
    assert!(r.s.command(Command::Reconnect, r.now).is_err(), "nothing to reconnect while off");
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    assert_eq!(r.s.config().my_call, "VK2LTR");
    assert!(r.snap().pending_reconnect.is_empty());
}

#[test]
fn a_mode_turned_on_keeps_its_last_reflector_but_does_not_link() {
    let mut r = Rig::new("startmode", DeviceKind::AmbeServer);
    // A mode turned on by hand keeps the last reflector filled in but does not link.
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    r.cmd(Command::SetProtocol { mode: Mode::Nxdn, on: true });
    r.cmd(Command::SelectReflector { name: "65000".into() });
    r.cmd(Command::SetProtocol { mode: Mode::Nxdn, on: false });
    r.cmd(Command::SetProtocol { mode: Mode::Nxdn, on: true });
    r.run(500);
    let s = r.snap();
    assert_eq!(s.link.reflector, "65000", "last choice filled in");
    assert_eq!(s.tiles[Mode::Nxdn.index()].state, LinkState::Off, "but not linked");
}

#[test]
fn dstar_links_are_announced_on_every_protocol_after_750_ms() {
    let mut r = Rig::new("announce", DeviceKind::Plugins);
    flat_gains(&mut r);
    with_fake_plugins(&mut r, &[("soft-ambe", &["ambe-dstar"])]);
    let bank = pcm_bank();
    r.s.set_pcm_bank(Some(bank.clone()));
    r.cmd(Command::SetSerial { on: true });
    r.run(200);
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.run(200);
    for (family, name) in [(DStarFamily::REF, "REF001"), (DStarFamily::DCS, "DCS001"), (DStarFamily::XRF, "XRF757"), (DStarFamily::XLX, "XLX001")] {
        r.cmd(Command::SelectDStarFamily { family });
        r.cmd(Command::SelectReflector { name: name.into() });
        r.cmd(Command::SelectModule { module: "B".into() });
        r.cmd(Command::Link);
        // Step until the acknowledgement links it.
        let mut waited = 0;
        while r.snap().tiles[1].state != LinkState::Linked {
            r.run(10);
            waited += 10;
            assert!(waited < 3_000, "{name}: never linked");
        }
        let _ = r.s.take_pcm();
        assert_eq!(r.snap().tiles[1].status, format!("Linked to {name} B"));
        let expected = bank.phrase(&reddv_core::announce::linked_key(&format!("{name} B"))).len();
        // Silent for the first 0.7 s after the acknowledgement...
        r.run(700);
        assert_eq!(r.s.take_pcm().len(), 0, "{name}: waits before speaking");
        // ...then the whole announcement.
        let mut n = 0;
        for _ in 0..(200 / 20 + expected) {
            r.run(20);
            n += r.s.take_pcm().len();
        }
        assert!(n + 2 >= expected && n <= expected, "{name}: played {n} of {expected} frames");
        // Unlinking says "not linked" (44 frames).
        r.cmd(Command::Unlink);
        r.run(1_500);
        let n = r.s.take_pcm().len();
        assert!((42..=44).contains(&n), "{name}: not linked: {n}");
    }
    // Pressing Unlink again while not linked still confirms "not linked".
    r.cmd(Command::Unlink);
    r.run(1_500);
    let n = r.s.take_pcm().len();
    assert!((42..=44).contains(&n), "not linked again: {n}");
}

#[test]
fn nxdn_and_p25_links_are_announced_with_the_reflector_number() {
    let mut r = Rig::new("announce2", DeviceKind::Plugins);
    with_fake_plugins(&mut r, &[("soft", &["ambe-dstar", "ambe2-2450", "imbe-p25"])]);
    let bank = pcm_bank();
    r.s.set_pcm_bank(Some(bank.clone()));
    r.cmd(Command::SetSerial { on: true });
    r.run(200);
    for mode in [Mode::Nxdn, Mode::P25] {
        r.cmd(Command::SetProtocol { mode, on: true });
        r.cmd(Command::SelectMode { mode });
        r.run(100);
        r.cmd(Command::Link);
        let mut waited = 0;
        while r.snap().tiles[mode.index()].state != LinkState::Linked {
            r.run(10);
            waited += 10;
            assert!(waited < 3_000, "{mode:?}: never linked");
        }
        let _ = r.s.take_pcm();
        let number = r.snap().tiles[mode.index()].status.trim_start_matches("Linked to ").to_owned();
        assert!(number.chars().all(|c| c.is_ascii_digit()), "{mode:?}: {number}");
        let expected = bank.phrase(&reddv_core::announce::linked_key(&number)).len();
        r.run(700);
        assert_eq!(r.s.take_pcm().len(), 0, "{mode:?}: waits before speaking");
        let mut n = 0;
        for _ in 0..(200 / 20 + expected) {
            r.run(20);
            n += r.s.take_pcm().len();
        }
        assert!(n + 2 >= expected && n <= expected, "{mode:?} {number}: played {n} of {expected} frames");
        r.cmd(Command::Unlink);
        r.run(1_500);
        let n = r.s.take_pcm().len();
        assert!((42..=44).contains(&n), "{mode:?}: not linked: {n}");
    }
}

#[test]
fn fusion_m17_and_analogue_links_are_announced_long_names_only_say_linked() {
    let mut r = Rig::new("announce3", DeviceKind::Plugins);
    with_fake_plugins(&mut r, &[("soft", &["ambe2-2450", "codec2-3200"])]);
    let bank = pcm_bank();
    r.s.set_pcm_bank(Some(bank.clone()));
    r.cmd(Command::SetSerial { on: true });
    r.run(200);
    // (mode, reflector, what is said)
    let cases: [(Mode, &str, String); 4] = [
        (Mode::Fusion, "FCS001", String::new()),
        (Mode::Fusion, "EUROPELINK", "%".into()),
        (Mode::M17, "M17-020", "!M17-020_C".into()),
        (Mode::Analog, "2002", "!2002".into()),
    ];
    for (mode, name, key) in cases {
        r.cmd(Command::SetProtocol { mode, on: true });
        r.cmd(Command::SelectMode { mode });
        r.run(100);
        if mode == Mode::Fusion {
            let family = if name.starts_with("FCS") { FusionFamily::FCS } else { FusionFamily::YSF };
            r.cmd(Command::SelectFusionFamily { family });
        }
        r.cmd(Command::SelectReflector { name: name.into() });
        if mode == Mode::M17 {
            r.cmd(Command::SelectModule { module: "C".into() });
        }
        r.cmd(Command::Link);
        let mut waited = 0;
        while r.snap().tiles[mode.index()].state != LinkState::Linked {
            r.run(10);
            waited += 10;
            assert!(waited < 3_000, "{name}: never linked");
        }
        let _ = r.s.take_pcm();
        let target = r.snap().tiles[mode.index()].status.trim_start_matches("Linked to ").to_owned();
        let key = if key.is_empty() { reddv_core::announce::linked_key(&target) } else { key };
        assert_eq!(reddv_core::announce::linked_key(&target), key, "{name}: {target}");
        let expected = bank.phrase(&key).len();
        r.run(700);
        assert_eq!(r.s.take_pcm().len(), 0, "{name}: waits before speaking");
        let mut n = 0;
        for _ in 0..(200 / 20 + expected) {
            r.run(20);
            n += r.s.take_pcm().len();
        }
        assert!(n + 2 >= expected && n <= expected, "{name}: played {n} of {expected}");
        r.cmd(Command::Unlink);
        r.run(1_500);
        let n = r.s.take_pcm().len();
        assert!((42..=44).contains(&n), "{name}: not linked: {n}");
    }
    // Off in Setup: silent.
    let mut cfg = r.s.config().clone();
    cfg.m17_announce = false;
    assert!(r.s.save_config(cfg).saved);
    r.cmd(Command::SelectMode { mode: Mode::M17 });
    r.cmd(Command::Link);
    r.run(3_000);
    assert_eq!(r.snap().tiles[Mode::M17.index()].state, LinkState::Linked);
    assert_eq!(r.s.take_pcm().len(), 0, "M17 announcements switched off");
}

fn pcm_bank() -> reddv_core::announce::PcmBank {
    let raw = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/voice/en_gb.pcm")).unwrap();
    reddv_core::announce::PcmBank::parse(&raw).unwrap()
}

#[test]
fn dmr_network_is_picked_on_the_main_screen() {
    let mut r = Rig::new("dmr-net-pick", DeviceKind::AmbeSerial);
    r.connect_dmr();
    // Out of the box only BrandMeister is offered.
    assert_eq!(r.snap().dmr_picker.networks, ["BM"]);
    assert!(r.s.command(Command::SelectDmrNetwork { network: DmrNetwork::TGIF, other: None }, r.now).is_err());
    r.use_dmr_networks();
    let d = r.snap().dmr_picker;
    // Only networks turned on in Setup; VK-DMR and Custom stay off here.
    assert_eq!(d.networks, ["BM", "TGIF", "FREEDMR", "DMRPLUS", "SYSTEMX", "ADNSYSTEMS", "XLXDMR", "URF"]);
    assert_eq!(d.labels[3], "DMR+");
    assert!(d.groups.iter().all(String::is_empty));
    // BrandMeister has no server to pick and nothing in the bar.
    assert!(!d.show_server && !r.snap().link.visible);
    assert!(r.s.command(Command::SelectDmrNetwork { network: DmrNetwork::CUSTOM, other: None }, r.now).is_err());

    // A server-list network signs out of BrandMeister and signs in to the
    // server chosen in the tile.
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::FREEDMR, other: None });
    let s = r.snap();
    assert!(s.dmr_picker.show_server && !s.link.visible);
    // FreeDMR has a server chosen (EU), so it signs straight in there.
    r.run(500);
    assert_eq!(r.snap().tiles[0].state, LinkState::Linked);
    assert_eq!(r.snap().master, "FreeDMR EU");
    // BrandMeister and TGIF sign straight in.
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::TGIF, other: None });
    r.run(500);
    assert_eq!(r.snap().tiles[0].state, LinkState::Linked);
    // DMR+ has no master chosen yet, so it waits; the choice is the startup network.
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::DMRPLUS, other: None });
    assert_eq!(r.snap().tiles[0].state, LinkState::Off);
    assert_eq!(r.s.saved_config().dmr_network, DmrNetwork::DMRPLUS);

    // VK-DMR is off until turned on; it links talkgroups by key-up, drops
    // with TG 400, and uses PASSWORD when a master publishes none.
    assert!(r.s.command(Command::SelectDmrNetwork { network: DmrNetwork::VKDMR, other: None }, r.now).unwrap_err().contains("VK-DMR"));
    assert!(DmrNetwork::VKDMR.keyup_talkgroups() && DmrNetwork::VKDMR.unlink_tg() == 400);
    assert_eq!((DmrNetwork::VKDMR.default_password(), DmrNetwork::DMRPLUS.default_password(), DmrNetwork::SYSTEMX.default_password()), ("PASSWORD", "PASSWORD", "passw0rd"));
    // Turning off the network in use falls back to one that is on.
    let mut cfg = r.s.saved_config();
    cfg.dmr_use_dmrplus = false;
    assert!(r.s.save_config(cfg).saved);
    assert_eq!(r.s.saved_config().dmr_network, DmrNetwork::BM);
}

#[test]
fn xlx_dmr_links_the_module_after_sign_in_and_talks_on_tg9_ts2() {
    let mut r = Rig::new("xlx-dmr-module", DeviceKind::AmbeSerial);
    r.use_dmr_networks();
    r.connect_dmr();
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::XLXDMR, other: None });
    r.cmd(Command::SelectReflector { name: "XLX307".into() });
    let l = r.snap().link;
    assert_eq!(l.modules.len(), 26);
    assert_eq!(l.module, "B", "the host list's default module");
    r.cmd(Command::Link);
    r.run(500);
    let s = r.snap();
    assert_eq!(s.tiles[0].status, "Linked to XLX307 module B");
    // Header-and-terminator private call to 4002 on TS2, as DMRGateway sends.
    assert_eq!(r.s.sim_master_calls(), Some(vec![(4002, 2, true)]));
    assert_eq!(r.s.tx_slot(), 2);

    // A new module: unlink (4000) first, then link 4004.
    r.cmd(Command::SelectModule { module: "D".into() });
    r.run(500);
    assert_eq!(r.s.sim_master_calls(), Some(vec![(4002, 2, true), (4000, 2, true), (4004, 2, true)]));
    assert_eq!(r.snap().tiles[0].status, "Linked to XLX307 module D");
    assert_eq!(r.snap().link.module, "D");
}

#[test]
fn urf_offers_only_reflectors_serving_dmr_and_their_modules() {
    let mut r = Rig::new("urf-dmr", DeviceKind::AmbeSerial);
    r.use_dmr_networks();
    r.connect_dmr();
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::URF, other: None });
    r.cmd(Command::SelectReflector { name: "URF001".into() });
    let l = r.snap().link;
    assert_eq!(l.reflectors, ["URF000", "URF001"]);
    assert_eq!(l.modules, ["A", "B", "C"]);
    assert_eq!(l.module, "A");
}

#[test]
fn custom_dmr_servers_come_from_setup() {
    let mut r = Rig::new("dmr-custom", DeviceKind::AmbeSerial);
    let mut cfg = r.s.config().clone();
    cfg.dmr_custom = vec![
        reddv_core::config::CustomDmrServer { name: "Club".into(), host: "club.sim".into(), port: 62031, password: "passw0rd".into(), options: "TS2=505;".into() },
        reddv_core::config::CustomDmrServer { name: "Test".into(), host: "test.sim".into(), port: 62032, password: "passw0rd".into(), options: String::new() },
    ];
    cfg.dmr_use_custom = true;
    assert!(r.s.save_config(cfg.clone()).saved);
    // Survives saving and loading.
    assert_eq!(r.s.saved_config().dmr_custom, cfg.dmr_custom);
    r.connect_dmr();
    assert!(r.snap().dmr_picker.networks.contains(&"CUSTOM".to_string()));
    // Custom signs in to the first server straight away, then the one picked.
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::CUSTOM, other: None });
    assert_eq!(r.snap().dmr_picker.servers, ["Club", "Test"]);
    assert_eq!(r.snap().dmr_picker.server, "Club");
    r.cmd(Command::SelectDmrServer { name: "Test".into() });
    r.run(500);
    let s = r.snap();
    assert_eq!(s.tiles[0].state, LinkState::Linked, "{}", s.general_status);
    assert_eq!(s.master, "Test (test.sim:62032)");
}

#[test]
fn fusion_vw_explains_why_it_cannot_transmit() {
    let mut r = Rig::new("fusion-vw", DeviceKind::AmbeSerial);
    let mut cfg = r.s.config().clone();
    cfg.fusion_voice = "VW".into();
    assert!(r.s.save_config(cfg).saved);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    r.cmd(Command::SetProtocol { mode: Mode::Fusion, on: true });
    r.cmd(Command::SelectMode { mode: Mode::Fusion });
    r.run(100);
    // No IMBE plugin here: VW cannot be encoded.
    assert!(r.snap().tx_note.contains("IMBE"), "{}", r.snap().tx_note);
    r.cmd(Command::SelectFusionFamily { family: FusionFamily::XLX });
    assert!(r.snap().tx_note.contains("XLX"), "{}", r.snap().tx_note);
    // DN has no such limits.
    let mut cfg = r.s.config().clone();
    cfg.fusion_voice = "DN".into();
    assert!(r.s.save_config(cfg).saved);
    assert_eq!(r.snap().tx_note, "");
}

#[test]
fn m17_needs_the_codec2_plugin_then_links_and_transmits() {
    let mut r = Rig::new("m17", DeviceKind::AmbeSerial);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    let m17 = |r: &Rig| r.snap().tiles[Mode::M17.index()].clone();
    assert!(m17(&r).plugin_missing && !m17(&r).available);
    let err = r.s.command(Command::SetProtocol { mode: Mode::M17, on: true }, r.now).unwrap_err();
    assert!(err.contains("Codec2"), "{err}");
    with_fake_plugins(&mut r, &[("codec2", &["codec2-3200"])]);
    assert!(!m17(&r).plugin_missing && m17(&r).available);
    r.cmd(Command::SetProtocol { mode: Mode::M17, on: true });
    let s = r.snap();
    assert_eq!(s.selected_mode, Some(Mode::M17));
    assert_eq!(s.link.reflectors, ["M17-002", "M17-020", "M17-M17"]);
    assert_eq!(s.link.modules.len(), 26);
    r.cmd(Command::SelectReflector { name: "M17-020".into() });
    r.cmd(Command::SelectModule { module: "C".into() });
    r.cmd(Command::Link);
    r.run(500);
    assert_eq!(m17(&r).state, LinkState::Linked, "{}", r.snap().general_status);
    assert_eq!(m17(&r).status, "Linked to M17-020 C");
    // PTT: the plugin encodes Codec2 for the reflector.
    assert!(r.snap().ptt_enabled);
    r.cmd(Command::SetPtt { on: true });
    for _ in 0..20 {
        r.s.feed_mic(r.now, &[1000; 160]);
        r.run(20);
    }
    assert!(r.snap().transmitting);
    r.cmd(Command::SetPtt { on: false });
    r.run(500);
    assert!(!r.snap().transmitting);
    assert_eq!(r.s.user().m17.name, "M17-020");
}

#[test]
fn m17_destination_all_parrot_or_a_callsign_and_the_parrot_echo() {
    let mut r = Rig::new("m17-to", DeviceKind::AmbeSerial);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    with_fake_plugins(&mut r, &[("codec2", &["codec2-3200"])]);
    r.cmd(Command::SetProtocol { mode: Mode::M17, on: true });
    r.cmd(Command::SelectReflector { name: "M17-020".into() });
    r.cmd(Command::SelectModule { module: "C".into() });
    assert_eq!(r.snap().link.to, "@ALL", "out of the box");
    // Typed values are checked and upper-cased; blank is @ALL.
    r.cmd(Command::SetM17Destination { to: "vk2amv".into() });
    assert_eq!(r.snap().link.to, "VK2AMV");
    let err = r.s.command(Command::SetM17Destination { to: "M17-020 C".into() }, r.now).unwrap_err();
    assert!(err.contains("not an M17 destination"), "{err}");
    assert_eq!(r.snap().link.to, "VK2AMV", "a refused value changes nothing");
    r.cmd(Command::SetM17Destination { to: "#PARROT".into() });
    // Linking starts at @ALL again.
    r.cmd(Command::Link);
    r.run(500);
    assert_eq!(r.snap().tiles[Mode::M17.index()].state, LinkState::Linked, "{}", r.snap().general_status);
    assert_eq!(r.snap().link.to, "@ALL");
    let talk = |r: &mut Rig| {
        r.cmd(Command::SetPtt { on: true });
        for _ in 0..20 {
            r.s.feed_mic(r.now, &[1000; 160]);
            r.run(20);
        }
        let status = r.snap().general_status;
        r.cmd(Command::SetPtt { on: false });
        r.run(100);
        status
    };
    assert_eq!(talk(&mut r), "Transmitting on M17");
    r.run(6_000);
    assert!(!r.snap().general_fault, "no parrot wait after a call to @ALL");
    // To the parrot: the call comes back as our own, shown as #PARROT.
    r.cmd(Command::SetM17Destination { to: "#parrot".into() });
    assert_eq!(talk(&mut r), "Transmitting on M17 to #PARROT");
    r.run(700);
    let me = r.s.config().my_call.clone();
    let s = r.snap();
    assert_eq!((s.station.call.as_str(), s.station.destination.as_str()), (me.as_str(), "#PARROT"));
    assert_eq!(s.lastheard[0].destination, "#PARROT");
    r.run(6_000);
    assert!(!r.snap().general_fault, "{}", r.snap().general_status);
    // A reflector without a parrot (the simulated URF): say so after 5 s. A QSO
    // hold after transmitting ends 8 s after the call, while that fault shows.
    let mut cfg = r.s.config().clone();
    cfg.qso_hold_after_tx = true;
    cfg.qso_hold_secs = 8;
    assert!(r.s.save_config(cfg).saved);
    r.cmd(Command::SelectModeFamily { family: "URF".into() });
    r.cmd(Command::SelectReflector { name: "URF002".into() });
    r.cmd(Command::Link);
    r.run(500);
    assert_eq!(r.snap().link.to, "@ALL");
    r.cmd(Command::SetM17Destination { to: "#PARROT".into() });
    talk(&mut r);
    r.run(4_000);
    assert!(!r.snap().general_fault);
    r.run(1_500);
    let s = r.snap();
    assert!(s.general_fault && s.general_status.starts_with("No parrot reply"), "{}", s.general_status);
    // It stays for remote clients: background news doesn't replace it.
    assert!(r.snap().reply.holding);
    r.run(4_000);
    let s = r.snap();
    assert!(!s.reply.holding, "the QSO hold ended");
    assert!(s.general_fault && s.general_status.starts_with("No parrot reply"), "{}", s.general_status);
    // Other modes have no destination box.
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.cmd(Command::SelectMode { mode: Mode::DStar });
    assert_eq!(r.snap().link.to, "");
}

#[test]
fn urf_is_a_reflector_family_in_every_mode_filtered_by_what_it_serves() {
    let mut r = Rig::new("urf-modes", DeviceKind::AmbeSerial);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    with_fake_plugins(&mut r, &[("soft", &["imbe-p25", "codec2-3200"])]);
    // D-STAR: URF next to REF/DCS/XRF/XLX, only reflectors serving D-STAR, their modules.
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.cmd(Command::SelectDStarFamily { family: DStarFamily::URF });
    r.cmd(Command::SelectReflector { name: "URF002".into() });
    let l = r.snap().link;
    assert_eq!(l.families, ["REF", "DCS", "XRF", "XLX", "URF", "VEX"]);
    assert_eq!(l.reflectors, ["URF000", "URF002"]);
    assert_eq!(l.modules, ["A", "B", "C", "D", "E"]);
    r.cmd(Command::SelectModule { module: "C".into() });
    r.cmd(Command::Link);
    r.run(500);
    assert_eq!(r.snap().tiles[Mode::DStar.index()].state, LinkState::Linked, "{}", r.snap().general_status);
    // Fusion.
    r.cmd(Command::SetProtocol { mode: Mode::Fusion, on: true });
    r.cmd(Command::SelectFusionFamily { family: FusionFamily::URF });
    assert_eq!(r.snap().link.reflectors, ["URF000", "URF001"]);
    // NXDN, P25 and M17 gain a native/URF choice.
    for (mode, want) in [(Mode::Nxdn, vec!["URF000", "URF003"]), (Mode::P25, vec!["URF000", "URF003"]), (Mode::M17, vec!["URF000", "URF002"])] {
        r.cmd(Command::SetProtocol { mode, on: true });
        r.cmd(Command::SelectMode { mode });
        assert_eq!(r.snap().link.families, [mode.key(), "URF", "VEX"]);
        r.cmd(Command::SelectModeFamily { family: "URF".into() });
        let l = r.snap().link;
        assert_eq!(l.family, "URF");
        assert_eq!(l.reflectors, want, "{mode:?}");
        r.cmd(Command::SelectReflector { name: want[1].into() });
        r.cmd(Command::Link);
        r.run(500);
        assert_eq!(r.snap().tiles[mode.index()].state, LinkState::Linked, "{mode:?}: {}", r.snap().general_status);
        r.cmd(Command::SelectModeFamily { family: mode.key().into() });
        assert_eq!(r.snap().link.family, mode.key());
    }
}

// ------------------------------------------------------------ listening on every path, Reply, QSO hold

/// DMR (dial TG 505, selected) and D-STAR linked to REF001 B.
fn dmr_and_dstar(name: &str) -> Rig {
    let mut r = Rig::new(name, DeviceKind::AmbeServer);
    r.connect_dmr();
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.run(300);
    r.cmd(Command::SelectMode { mode: Mode::DStar });
    r.cmd(Command::SelectDStarFamily { family: DStarFamily::REF });
    r.cmd(Command::SelectReflector { name: "REF001".into() });
    r.cmd(Command::SelectModule { module: "B".into() });
    r.cmd(Command::Link);
    r.run(2_000);
    assert_eq!(r.snap().tiles[1].state, LinkState::Linked);
    r.cmd(Command::SelectMode { mode: Mode::Dmr });
    r.cmd(Command::SetDial { text: "505".into() });
    r.cmd(Command::SetCallType { call_type: CallType::Group });
    r.run(100);
    r
}

fn dstar_call(r: &mut Rig, call: &str, frames: u32) {
    r.cmd(Command::Simulate { event: SimEvent::IncomingRefCall { mode: Mode::DStar, call: call.into(), frames } });
}

#[test]
fn callsign_only_calls_are_looked_up_in_the_caller_list() {
    let mut r = dmr_and_dstar("calllookup");
    // D-STAR sends only a callsign (here with a module letter): the caller list fills in the rest.
    dstar_call(&mut r, "N0TEST B", 10);
    r.run(300);
    let s = r.snap();
    assert_eq!(s.station.call, "N0TEST B", "the callsign is shown as sent");
    assert!(s.station.name.starts_with("Avery"), "{:?}", s.station);
    assert_eq!((s.station.city.as_str(), s.station.country.as_str()), ("Testville", "United States"));
    let row = s.lastheard.iter().rev().find(|h| h.mode == "D-STAR").unwrap();
    assert!(row.name.starts_with("Avery"), "{row:?}");
    // Someone not in the list: only the country, from the callsign prefix.
    r.run(3_000);
    dstar_call(&mut r, "JQ3AAL D", 10);
    r.run(300);
    let s = r.snap();
    assert_eq!((s.station.call.as_str(), s.station.name.as_str(), s.station.country.as_str()), ("JQ3AAL D", "", "Japan"));
    let row = s.lastheard.iter().rev().find(|h| h.mode == "D-STAR").unwrap();
    assert_eq!(row.call, "JQ3AAL");
    // Not a callsign (no digit): nothing.
    r.run(3_000);
    dstar_call(&mut r, "ECHO", 10);
    r.run(300);
    assert_eq!(r.snap().station.country, "");
}

fn dmr_call(r: &mut Rig, dst: u32) {
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst, bursts: 6, slot: 1 } });
}

fn last_row(r: &Rig) -> LastheardRow {
    r.snap().lastheard.last().unwrap().clone()
}

#[test]
fn every_linked_path_plays_and_the_first_call_holds_the_speaker() {
    let mut r = dmr_and_dstar("listenall");
    // D-STAR plays although DMR is the selected mode.
    dstar_call(&mut r, "N0REF", 100);
    r.run(300);
    let row = last_row(&r);
    assert!(row.call == "N0REF" && row.played, "{row:?}");
    assert_eq!(r.snap().station.call, "N0REF");
    assert_eq!(r.snap().activity, Activity::Rx);
    assert!(r.snap().reply.target.starts_with("D-STAR"), "{}", r.snap().reply.target);
    // The hardware vocoder was switched to the D-STAR profile for it.
    let under = r.s.sim_vocoder_decodes().unwrap();
    assert!(!under.is_empty() && under.iter().all(|p| *p == Some(reddv_core::ambe::Profile::DStar)), "{under:?}");
    // A DMR call meanwhile is listed but not played.
    dmr_call(&mut r, 91);
    r.run(500);
    let row = last_row(&r);
    assert!(row.mode == "DMR" && !row.played, "{row:?}");
    assert_eq!(r.snap().station.call, "N0REF");
    // Once the D-STAR call ends, the next DMR call plays.
    r.run(3_000);
    dmr_call(&mut r, 91);
    r.run(500);
    assert!(last_row(&r).played);
    assert_eq!(r.snap().reply.target, "DMR TG 91 World-wide");
    // ...on the DMR profile again.
    let under = r.s.sim_vocoder_decodes().unwrap();
    assert_eq!(under.last(), Some(&Some(reddv_core::ambe::Profile::Dmr)));
    assert!(under.iter().all(Option::is_some));
    assert_eq!(r.snap().reply.target_route, Some(Route { mode: Mode::Dmr, tg: 91, slot: 1, private: false }));
}

#[test]
fn selected_mode_priority_lets_the_selected_mode_cut_in() {
    let mut r = dmr_and_dstar("priority");
    let mut cfg = r.s.config().clone();
    cfg.overlap_priority = "selected".into();
    assert!(r.s.save_config(cfg).saved);
    dstar_call(&mut r, "N0REF", 100);
    r.run(300);
    dmr_call(&mut r, 91);
    r.run(500);
    let row = last_row(&r);
    assert!(row.mode == "DMR" && row.played, "DMR is selected, so it cuts in: {row:?}");
    assert_ne!(r.snap().station.call, "N0REF");
}

#[test]
fn reply_answers_the_last_path_and_holds_the_qso() {
    let mut r = dmr_and_dstar("reply");
    assert!(!r.snap().reply.enabled, "nothing heard yet");
    assert!(r.s.command(Command::Reply { on: true }, r.now).is_err());
    dstar_call(&mut r, "N0REF", 20);
    r.run(1_000);
    assert!(r.snap().reply.enabled);
    // Reply transmits on D-STAR although DMR (TG 505) is the selected path.
    r.cmd(Command::Reply { on: true });
    r.run(200);
    let s = r.snap();
    assert!(s.transmitting && s.general_status == "Transmitting on D-STAR", "{}", s.general_status);
    assert!(s.reply.holding && s.reply.reply_session);
    r.cmd(Command::Reply { on: false });
    r.run(200);
    // Other paths are muted during the hold...
    dmr_call(&mut r, 91);
    r.run(500);
    assert!(!last_row(&r).played);
    // ...while the QSO's own path plays and keeps the hold alive.
    r.run(10_000);
    dstar_call(&mut r, "N0REF", 20);
    r.run(1_000);
    assert!(last_row(&r).played);
    // PTT follows the reply path during the session.
    r.cmd(Command::SetPtt { on: true });
    r.run(200);
    assert_eq!(r.snap().general_status, "Transmitting on D-STAR");
    r.cmd(Command::SetPtt { on: false });
    r.run(1_000);
    let left = r.snap().reply.hold_remaining_s;
    assert!((28..=30).contains(&left), "{left}");
    // 30 s after the last activity everything plays again and PTT is back on TG 505.
    r.run(30_500);
    assert!(!r.snap().reply.holding);
    assert!(r.snap().general_status.starts_with("QSO hold ended"), "{}", r.snap().general_status);
    dmr_call(&mut r, 91);
    r.run(500);
    assert!(last_row(&r).played);
    r.run(2_000);
    r.cmd(Command::SetPtt { on: true });
    r.run(200);
    assert!(r.snap().general_status.starts_with("Transmitting to TG 505"), "{}", r.snap().general_status);
    r.cmd(Command::SetPtt { on: false });
    r.run(200);
}

#[test]
fn reply_on_dmr_answers_the_talkgroup_and_reset_ends_the_hold() {
    let mut r = dmr_and_dstar("replydmr");
    dmr_call(&mut r, 91);
    r.run(1_500);
    r.cmd(Command::Reply { on: true });
    r.run(200);
    assert!(r.snap().general_status.starts_with("Transmitting to TG 91 on TS1"), "{}", r.snap().general_status);
    r.cmd(Command::Reply { on: false });
    r.run(200);
    assert_eq!(r.snap().reply.hold_label, "DMR TG 91 World-wide");
    // A call on another talkgroup is muted; Reset lets it play again at once.
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_902, dst: 505, bursts: 6, slot: 1 } });
    r.run(1_000);
    assert!(!last_row(&r).played);
    // A D-STAR call during the hold waits; Reset lets it play from where it is.
    dstar_call(&mut r, "N0WAIT", 100);
    r.run(500);
    assert!(!last_row(&r).played);
    r.cmd(Command::ResetQso);
    assert!(!r.snap().reply.holding);
    r.run(300);
    let row = last_row(&r);
    assert!(row.call == "N0WAIT" && row.played, "{row:?}");
    assert_eq!(r.snap().station.call, "N0WAIT");
    r.run(2_500);
    dstar_call(&mut r, "N0REF", 10);
    r.run(500);
    assert!(last_row(&r).played);
    r.run(1_000);
    r.cmd(Command::SetPtt { on: true });
    r.run(200);
    assert!(r.snap().general_status.starts_with("Transmitting to TG 505"), "{}", r.snap().general_status);
    r.cmd(Command::SetPtt { on: false });
}

#[test]
fn dial_last_heard_puts_the_last_dmr_call_in_the_dial() {
    // Duplex, so the slot follows the call too.
    let mut r = duplex_rig("diallast");
    r.cmd(Command::SetProtocol { mode: Mode::DStar, on: true });
    r.run(300);
    r.cmd(Command::SelectMode { mode: Mode::DStar });
    r.cmd(Command::SelectDStarFamily { family: DStarFamily::REF });
    r.cmd(Command::SelectReflector { name: "REF001".into() });
    r.cmd(Command::SelectModule { module: "B".into() });
    r.cmd(Command::Link);
    r.run(2_000);
    r.cmd(Command::SelectMode { mode: Mode::Dmr });
    r.cmd(Command::SetDial { text: "505".into() });
    r.cmd(Command::SetTxSlot { slot: 1 });
    assert_eq!(r.snap().reply.dial_last, "");
    assert_eq!(r.s.command(Command::DialLastHeard, r.now).unwrap_err(), "No DMR call heard yet.");
    r.cmd(Command::Simulate { event: SimEvent::IncomingDmrCall { src: 3_109_901, dst: 91, bursts: 6, slot: 2 } });
    r.run(1_500);
    assert_eq!(r.snap().reply.dial_last, "TG 91");
    r.cmd(Command::DialLastHeard);
    let s = r.snap();
    assert_eq!((s.dial_text.as_str(), s.tx_slot, s.general_status.as_str()), ("91", 2, "DMR dial: TG 91 on TS2"));
    // Plain PTT now goes to the dialled talkgroup on its slot, no Reply needed.
    r.run(3_000);
    r.cmd(Command::SetPtt { on: true });
    r.run(200);
    assert!(r.snap().general_status.starts_with("Transmitting to TG 91 on TS2"), "{}", r.snap().general_status);
    r.cmd(Command::SetPtt { on: false });
    r.run(200);
    // A D-STAR call is not dialable: the button has nothing to offer.
    r.cmd(Command::ResetQso);
    r.run(3_000);
    dstar_call(&mut r, "N0REF", 10);
    r.run(1_000);
    assert!(last_row(&r).played);
    assert_eq!(r.snap().reply.dial_last, "");
}

#[test]
fn transmitting_holds_the_qso_on_the_default_path_for_the_set_time() {
    let mut r = dmr_and_dstar("holdtx");
    let mut cfg = r.s.config().clone();
    cfg.qso_hold_secs = 10;
    assert!(r.s.save_config(cfg).saved);
    r.cmd(Command::SetPtt { on: true });
    r.run(500);
    r.cmd(Command::SetPtt { on: false });
    r.run(200);
    let s = r.snap();
    assert!(s.reply.holding && !s.reply.reply_session);
    assert_eq!(s.reply.hold_label, "DMR TG 505 Australia");
    dstar_call(&mut r, "N0REF", 10);
    r.run(500);
    assert!(!last_row(&r).played, "other paths are muted after we transmit");
    r.run(1_000);
    dmr_call(&mut r, 505);
    r.run(1_000);
    assert!(last_row(&r).played, "the QSO's own talkgroup plays");
    r.run(11_000);
    assert!(!r.snap().reply.holding);
    dstar_call(&mut r, "N0REF", 10);
    r.run(500);
    assert!(last_row(&r).played);
    // With the hold turned off, transmitting mutes nothing.
    let mut cfg = r.s.config().clone();
    cfg.qso_hold_after_tx = false;
    assert!(r.s.save_config(cfg).saved);
    r.run(1_000);
    r.cmd(Command::SetPtt { on: true });
    r.run(500);
    r.cmd(Command::SetPtt { on: false });
    r.run(200);
    assert!(!r.snap().reply.holding);
}

#[test]
fn reply_to_a_lastheard_row_starts_a_session_on_its_path() {
    let mut r = dmr_and_dstar("replyrow");
    dmr_call(&mut r, 91);
    r.run(1_500);
    dstar_call(&mut r, "N0REF", 10);
    r.run(1_000);
    let dmr_row = r.snap().lastheard.iter().find(|x| x.mode == "DMR").unwrap().clone();
    let route = dmr_row.route.clone().unwrap();
    r.cmd(Command::ReplyTo { route });
    let s = r.snap();
    assert!(s.reply.holding && s.reply.reply_session && !s.transmitting, "a row picks the path; nothing is sent yet");
    r.cmd(Command::SetPtt { on: true });
    r.run(200);
    assert!(r.snap().general_status.starts_with("Transmitting to TG 91"), "{}", r.snap().general_status);
    r.cmd(Command::SetPtt { on: false });
    r.run(200);
    // A path that is not connected is refused.
    let err = r.s.command(Command::ReplyTo { route: Route { mode: Mode::P25, tg: 0, slot: 0, private: false } }, r.now).unwrap_err();
    assert!(err.contains("not connected"), "{err}");
}

#[test]
fn noise_reduction_level_steps_and_persists() {
    let mut r = Rig::new("noisered", DeviceKind::AmbeServer);
    let level = |r: &Rig| r.snap().noise_level;
    assert_eq!(level(&r), "medium", "Medium by default");
    // F2 steps up, stopping at High; F3 steps down, stopping at Off.
    r.cmd(Command::StepNoiseLevel { up: true });
    assert_eq!(level(&r), "high");
    r.cmd(Command::StepNoiseLevel { up: true });
    assert_eq!(level(&r), "high");
    for want in ["medium", "low", "off", "off"] {
        r.cmd(Command::StepNoiseLevel { up: false });
        assert_eq!(level(&r), want);
    }
    assert!(!r.snap().noise_cancellation);
    // The buttons set a level directly; it is saved.
    r.cmd(Command::SetNoiseLevel { level: "low".into() });
    r.reopen();
    assert_eq!(level(&r), "low");
    // Works while connected too, without a reconnect.
    r.connect_dmr();
    r.cmd(Command::SetNoiseLevel { level: "high".into() });
    assert_eq!(level(&r), "high");
    assert_eq!(r.s.saved_config().noise_reduction, "high");
}

// ------------------------------------------------------------ Analogue

/// Analogue needs no vocoder: with plugins only it links, plays audio as PCM and transmits.
#[test]
fn analogue_links_plays_and_transmits_without_a_vocoder() {
    let mut r = Rig::new("analogue", DeviceKind::Plugins);
    r.cmd(Command::SetSerial { on: true });
    r.run(300);
    r.cmd(Command::SetProtocol { mode: Mode::Analog, on: true });
    r.cmd(Command::SelectMode { mode: Mode::Analog });
    let l = r.snap().link;
    assert_eq!((l.families.clone(), l.family.as_str(), l.free_text), (vec!["ASL".to_owned(), "VAFM".to_owned()], "ASL", true));
    // A node number is typed; anything else is refused at Link.
    r.cmd(Command::SelectReflector { name: "abc".into() });
    assert!(r.s.command(Command::Link, r.now).is_err());
    r.cmd(Command::SelectReflector { name: "2002 WB6NIL Parrot".into() });
    assert_eq!(r.snap().link.reflector, "2002");
    r.cmd(Command::Link);
    r.run(1_000);
    let s = r.snap();
    assert_eq!(s.tiles[Mode::Analog.index()].state, LinkState::Linked, "{}", s.general_status);
    assert_eq!(s.link.reflectors, ["2002"], "remembered");
    let voc = s.vocoders.iter().find(|v| v.mode == Mode::Analog).unwrap();
    assert_eq!(voc.source, "audio");
    // A received call reaches the speaker as PCM.
    r.s.take_pcm();
    r.cmd(Command::Simulate { event: SimEvent::IncomingRefCall { mode: Mode::Analog, call: "2002".into(), frames: 10 } });
    r.run(400);
    let pcm = r.s.take_pcm();
    assert!(pcm.len() >= 5 && pcm.iter().any(|b| b.iter().any(|&x| x != 0)), "{} blocks", pcm.len());
    assert!(r.snap().lastheard.iter().any(|h| h.mode == "Analogue"));
    // Transmit: the microphone goes straight to the link.
    r.run(3_000);
    r.cmd(Command::SetPtt { on: true });
    r.run(40);
    for _ in 0..5 {
        let now = r.now;
        r.s.feed_mic(now, &[1000; 160]);
        r.run(20);
    }
    assert!(r.snap().general_status.starts_with("Transmitting on Analogue"), "{}", r.snap().general_status);
    r.cmd(Command::SetPtt { on: false });
    r.run(100);
    // VAFM: the servers from Setup are offered.
    let mut cfg = r.s.config().clone();
    cfg.vafm_servers = vec![reddv_core::config::VafmServer { name: "Club".into(), host: "192.0.2.5".into(), port: 43000, transport: "udp".into(), passphrase: String::new() }];
    assert!(r.s.save_config(cfg).saved);
    r.cmd(Command::SelectModeFamily { family: "VAFM".into() });
    let l = r.snap().link;
    assert_eq!((l.family.as_str(), l.reflectors.clone(), l.free_text), ("VAFM", vec!["Club".to_owned()], false));
    assert!(r.s.command(Command::SelectModeFamily { family: "XYZ".into() }, r.now).is_err());
}

#[test]
fn key_up_networks_remember_the_last_talkgroup_keyed() {
    let mut r = Rig::new("tg-keyed", DeviceKind::AmbeServer);
    r.use_dmr_networks();
    r.connect_dmr();
    r.cmd(Command::SelectDmrNetwork { network: DmrNetwork::TGIF, other: None });
    r.run(500);
    // Without a Static TG API token TGIF is a key-up network: no list, RedDV's own record.
    let c = r.s.talkgroup_context();
    assert_eq!(c.source(), reddv_core::talkgroups::Source::Keyup);
    assert!(c.last_keyed.is_none());
    r.cmd(Command::SetDial { text: "505".into() });
    r.cmd(Command::SetCallType { call_type: reddv_core::model::CallType::Group });
    r.cmd(Command::SetPtt { on: true });
    let tone: [i16; 160] = std::array::from_fn(|i| ((i as f64 * 0.4).sin() * 5000.0) as i16);
    for _ in 0..10 {
        r.s.feed_mic(r.now, &tone);
        r.run(20);
    }
    r.cmd(Command::SetPtt { on: false });
    r.run(500);
    let k = r.s.talkgroup_context().last_keyed.expect("the keyed talkgroup");
    assert_eq!((k.talkgroup, k.slot), (505, 2));
    let p = reddv_core::talkgroups::panel(&r.s.talkgroup_context(), &Default::default());
    assert!(p.last_keyed.contains("TG 505 on TS2"), "{}", p.last_keyed);
    assert!(p.rows.is_empty() && p.actions[0].transmits);
    // Disconnect all (a short call to 4000) forgets it.
    r.cmd(Command::UnlinkSlot { slot: 2 });
    r.run(1_500);
    assert!(r.s.talkgroup_context().last_keyed.is_none());
    // With a token TGIF is an API network.
    let mut cfg = r.s.config().clone();
    cfg.tgif_api_token = "t0k3n".into();
    cfg.tgif_password = "passw0rd".into();
    let out = r.s.save_config(cfg);
    assert!(out.warnings.iter().any(|w| w.contains("Hotspot Security Key")), "{:?}", out.warnings);
    assert_eq!(r.s.talkgroup_context().source(), reddv_core::talkgroups::Source::Api);
}
