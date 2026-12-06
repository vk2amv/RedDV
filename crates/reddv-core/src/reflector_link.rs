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

//! D-STAR, Fusion and NXDN reflector sessions over UDP, presented to the
//! session as [`ReflectorPort`]s, plus host resolution from the data folder.
//!
//! Host lists (catalog downloads are deferred): RedDV reads these files from
//! the data folder when present, and falls back to well-known DNS names.
//! - D-STAR: `DPlus_Hosts.txt`, `DCS_Hosts.txt`, `DExtra_Hosts.txt`,
//!   `XLX_Hosts.txt` (name host), `JPN_Hosts.txt`. Fallbacks: `REFnnn` →
//!   `refnnn.dstargateway.org`, `DCSnnn` → `dcsnnn.xreflector.net`.
//! - Fusion: `YSFHosts.txt` (`id;name;description;host;port[;…]`, the common
//!   hotspot format) or `XLXYSF_Hosts.txt` (name host). FCS hosts derive from
//!   the reflector key (`fcs00n.xreflector.net`, UDP 62500).
//! - NXDN: `NXDNHosts.txt` (id host port).
//! - P25: `P25Hosts.txt` (talkgroup host port).

use crate::hosts::HostLists;
use crate::dstar::{self, DStarClient, DStarEvent, Protocol};
use crate::net::Udp;
use crate::nxdn::{NxdnClient, NxdnEvent};
use crate::m17::{M17Client, M17Event};
use crate::p25::{P25Client, P25Event};
use crate::reflector::LinkStatus;
use crate::transport::{LinkUpdate, RefVoice, ReflectorPort};
use crate::ysf::{self, FcsClient, YsfClient, YsfEvent};

enum Ev {
    Send(Vec<u8>),
    Reopen,
    Status(LinkStatus),
    Voice(Vec<RefVoice>),
    Other,
}

impl From<DStarEvent> for Ev {
    fn from(e: DStarEvent) -> Ev {
        match e {
            DStarEvent::Send(p) => Ev::Send(p),
            DStarEvent::Reopen => Ev::Reopen,
            DStarEvent::Status(s) => Ev::Status(s),
            DStarEvent::Header { header, .. } => Ev::Voice(vec![RefVoice::ModemHeader(header.to_bytes().to_vec()), RefVoice::Header {
                call: if header.my_suffix.trim().is_empty() {
                    header.my.trim().to_owned()
                } else {
                    format!("{} /{}", header.my.trim(), header.my_suffix.trim())
                },
                dest: header.rpt2.trim().to_owned(),
                info: format!("To {}", header.your.trim()),
            }]),
            DStarEvent::Voice { ambe, slow, .. } => {
                Ev::Voice(vec![RefVoice::Frame(ambe.to_vec()), RefVoice::ModemVoice([&ambe[..], &slow[..]].concat())])
            }
            DStarEvent::Text(t) => Ev::Voice(vec![RefVoice::Text(t)]),
            DStarEvent::End { .. } => Ev::Voice(vec![RefVoice::End]),
        }
    }
}
impl From<YsfEvent> for Ev {
    fn from(e: YsfEvent) -> Ev {
        match e {
            YsfEvent::Send(p) => Ev::Send(p),
            YsfEvent::Reopen => Ev::Reopen,
            YsfEvent::Status(s) => Ev::Status(s),
            YsfEvent::Header { source, dest, fich } => Ev::Voice(vec![RefVoice::Header {
                call: source.trim().to_owned(),
                dest: dest.trim().to_owned(),
                info: format!("DG-ID {:02}", fich.dg_id()),
            }]),
            // V/D mode 2 carries five 49-bit AMBE frames per payload.
            YsfEvent::Voice { fich, payload, .. } if fich.dt() == 2 => {
                let (frames, errors) = ysf::vd_voice_counted(&payload);
                let mut v = vec![RefVoice::Errors { errors, bits: 5 * ysf::VD_VOICE_PROTECTED }];
                v.extend(frames.iter().map(|f| RefVoice::Frame(f.to_vec())));
                Ev::Voice(v)
            }
            YsfEvent::Voice { fich, payload, .. } if fich.dt() == 3 => {
                let (frames, errors) = ysf::vw_voice_counted(&fich, &payload);
                let mut v = vec![RefVoice::Errors { errors, bits: frames.len() as u32 * crate::imbe_fec::PROTECTED }];
                v.extend(frames.iter().map(|f| RefVoice::Imbe(f.to_vec())));
                Ev::Voice(v)
            }
            YsfEvent::End => Ev::Voice(vec![RefVoice::End]),
            _ => Ev::Other,
        }
    }
}
impl From<NxdnEvent> for Ev {
    fn from(e: NxdnEvent) -> Ev {
        match e {
            NxdnEvent::Send(p) => Ev::Send(p),
            NxdnEvent::Reopen => Ev::Reopen,
            NxdnEvent::Status(s) => Ev::Status(s),
            NxdnEvent::Header { src, dst, group } => Ev::Voice(vec![RefVoice::Header {
                call: src.to_string(),
                dest: format!("{}{dst}", if group { "TG " } else { "ID " }),
                info: format!("ID {src}"),
            }]),
            NxdnEvent::Voice { ambe, .. } => Ev::Voice(ambe.iter().map(|f| RefVoice::Frame(f.to_vec())).collect()),
            NxdnEvent::End => Ev::Voice(vec![RefVoice::End]),
        }
    }
}

impl From<M17Event> for Ev {
    fn from(e: M17Event) -> Ev {
        match e {
            M17Event::Send(p) => Ev::Send(p),
            M17Event::Reopen => Ev::Reopen,
            M17Event::Status(s) => Ev::Status(s),
            M17Event::Header { src, dst } => Ev::Voice(vec![RefVoice::Header { call: src, dest: dst, info: String::new() }]),
            M17Event::Voice { codec, frame, erased } => Ev::Voice(vec![RefVoice::Coded { codec, frame: frame.to_vec(), erased }]),
            M17Event::End => Ev::Voice(vec![RefVoice::End]),
        }
    }
}

impl From<P25Event> for Ev {
    fn from(e: P25Event) -> Ev {
        match e {
            P25Event::Send(p) => Ev::Send(p),
            P25Event::Reopen => Ev::Reopen,
            P25Event::Status(s) => Ev::Status(s),
            P25Event::Header { src, dst, group } => Ev::Voice(vec![RefVoice::Header {
                call: if src == 0 { "Unknown".into() } else { src.to_string() },
                dest: format!("{}{dst}", if group { "TG " } else { "ID " }),
                info: format!("ID {src}"),
            }]),
            P25Event::Voice { imbe } => Ev::Voice(vec![RefVoice::Frame(imbe.to_vec())]),
            P25Event::End => Ev::Voice(vec![RefVoice::End]),
        }
    }
}

/// Stream IDs for outgoing calls: unique per call within the process.
fn next_stream_id() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    (std::process::id() as u16).wrapping_mul(31).wrapping_add(n.wrapping_mul(0x9E37)) | 1
}

pub enum Client {
    DStar(DStarClient),
    Ysf(YsfClient),
    Fcs(FcsClient),
    Nxdn(NxdnClient),
    P25(P25Client),
    M17(M17Client),
}

macro_rules! each {
    ($self:expr, $c:ident => $e:expr) => {
        match $self {
            Client::DStar($c) => $e.into_iter().map(Ev::from).collect::<Vec<_>>(),
            Client::Ysf($c) => $e.into_iter().map(Ev::from).collect::<Vec<_>>(),
            Client::Fcs($c) => $e.into_iter().map(Ev::from).collect::<Vec<_>>(),
            Client::Nxdn($c) => $e.into_iter().map(Ev::from).collect::<Vec<_>>(),
            Client::P25($c) => $e.into_iter().map(Ev::from).collect::<Vec<_>>(),
            Client::M17($c) => $e.into_iter().map(Ev::from).collect::<Vec<_>>(),
        }
    };
}

pub struct NetReflector {
    client: Client,
    udp: Udp,
    started: bool,
    voice: Vec<RefVoice>,
    tx: Option<RefTx>,
    /// D-STAR header fields for outgoing calls: reflector, module, local module.
    dstar_route: Option<(String, char, char)>,
    /// Name the operator picked, when the wire uses another (`XLX001` is linked as `DCS001`).
    shown_as: Option<(String, String)>,
    dg_id: u8,
    /// Fusion: transmit VW (IMBE) rather than DN.
    voice_wide: bool,
    /// M17 destination for outgoing calls (`@ALL`, `#PARROT`, a callsign).
    m17_to: String,
}

enum RefTx {
    DStar { slow: dstar::SlowDataEncoder },
    Nxdn { enc: crate::nxdn::NxdnTx, pending: Vec<[u8; 7]> },
    P25 { enc: crate::p25::P25Tx },
    M17 { enc: crate::m17::M17Tx },
    Ysf { call: String, frame: u8, pending: Vec<[u8; 7]>, wide: Vec<[u8; 11]>, dt: u8 },
}

/// Fusion FICH for outgoing traffic: FI (0 header, 1 communications,
/// 2 terminator), callsign information present, group call, frame number
/// within a 7-frame cycle (frame total 6), the data type (2 DN, 3 VW) and
/// the DG-ID. VW uses the same 7-frame cycle with five voice channels in
/// every frame, as MMDVM_CM's YSF2P25 sends it.
fn fusion_fich(fi: u8, frame: u8, dg: u8, dt: u8) -> ysf::Fich {
    ysf::Fich([(fi << 6) | (2 << 4), ((frame & 7) << 3) | 6, dt & 3, dg & 0x7F])
}

fn vd2_fich(fi: u8, frame: u8, dg: u8) -> ysf::Fich {
    fusion_fich(fi, frame, dg, 2)
}

/// Data-channel text for each frame of the cycle: destination, then source.
fn vd2_data(frame: u8, call: &str) -> [u8; 25] {
    match frame {
        0 => ysf::encode_data_channel(b"ALL"),
        1 => ysf::encode_data_channel(call.as_bytes()),
        _ => ysf::encode_data_channel(b""),
    }
}

impl NetReflector {
    pub fn open(client: Client, host: &str, port: u16) -> Result<NetReflector, String> {
        Ok(NetReflector {
            client,
            udp: Udp::open(host, port)?,
            started: false,
            voice: Vec::new(),
            tx: None,
            dstar_route: None,
            shown_as: None,
            dg_id: 0,
            voice_wide: false,
            m17_to: crate::m17::BROADCAST.into(),
        })
    }

    /// Send one Fusion payload on whichever Fusion session this is.
    fn ysf_send(&mut self, payload: &[u8; ysf::PAYLOAD_LEN], last: bool) {
        let pkt = match &mut self.client {
            Client::Ysf(c) => c.tx_frame(payload, last),
            Client::Fcs(c) => c.tx_frame(payload, last),
            _ => return,
        };
        self.udp.send(&pkt);
    }

    fn shown(&self, n: String) -> String {
        match &self.shown_as {
            Some((wire, picked)) => n.replacen(wire.as_str(), picked, 1),
            None => n,
        }
    }

    fn apply(&mut self, events: Vec<Ev>) -> Option<LinkUpdate> {
        let mut update = None;
        for e in events {
            match e {
                Ev::Send(p) => self.udp.send(&p),
                Ev::Reopen => self.udp.reopen(),
                Ev::Status(s) => {
                    update = Some(match s {
                        LinkStatus::Linked(n) => LinkUpdate::Linked(self.shown(n)),
                        LinkStatus::Linking(n) => LinkUpdate::Linking(self.shown(n)),
                        LinkStatus::Reconnecting => LinkUpdate::Reconnecting,
                        other => LinkUpdate::Failed(other.text()),
                    })
                }
                Ev::Voice(v) => self.voice.extend(v),
                Ev::Other => {}
            }
        }
        update
    }
}

impl ReflectorPort for NetReflector {
    fn poll(&mut self, now: u64) -> Option<LinkUpdate> {
        let mut ev = Vec::new();
        if !self.started {
            self.started = true;
            ev.extend(each!(&mut self.client, c => c.start(now)));
        }
        for d in self.udp.recv_all() {
            ev.extend(each!(&mut self.client, c => c.on_datagram(now, &d)));
        }
        ev.extend(each!(&mut self.client, c => c.tick(now)));
        self.apply(ev)
    }
    fn close(&mut self) {
        if self.tx.is_some() {
            self.tx_end();
        }
        let ev = each!(&mut self.client, c => c.stop());
        self.apply(ev);
    }
    fn take_voice(&mut self) -> Vec<RefVoice> {
        std::mem::take(&mut self.voice)
    }
    fn tx_begin(&mut self, gateway: &str, callsign: &str, text: &str) -> Result<(), String> {
        if self.tx.is_some() {
            self.tx_end();
        }
        // A fresh stream ID for every call.
        let stream = next_stream_id();
        match &mut self.client {
            Client::DStar(c) => {
                let (refl, module, local) = self.dstar_route.clone().ok_or("No D-STAR route")?;
                let call = callsign.trim().to_ascii_uppercase();
                let gw = gateway.trim().to_ascii_uppercase();
                let header = dstar::DStarHeader {
                    flags: [0, 0, 0],
                    rpt2: format!("{:<7}{module}", refl.chars().take(7).collect::<String>()),
                    rpt1: format!("{:<7}{local}", gw.chars().take(7).collect::<String>()),
                    your: "CQCQCQ".into(),
                    my: call,
                    my_suffix: "RDDV".into(),
                };
                for p in c.begin_tx(stream, header) {
                    self.udp.send(&p);
                }
                self.tx = Some(RefTx::DStar { slow: dstar::SlowDataEncoder::new(text) });
                Ok(())
            }
            Client::Nxdn(c) => {
                let mut enc = c.tx(c.reflector_id, true);
                self.udp.send(&enc.header());
                self.tx = Some(RefTx::Nxdn { enc, pending: Vec::new() });
                Ok(())
            }
            Client::P25(c) => {
                // P25 has no separate header: link control rides in every LDU1.
                self.tx = Some(RefTx::P25 { enc: c.tx() });
                Ok(())
            }
            Client::M17(c) => {
                self.tx = Some(RefTx::M17 { enc: c.tx(stream, &self.m17_to) });
                Ok(())
            }
            Client::Ysf(_) | Client::Fcs(_) => {
                let call = callsign.trim().to_ascii_uppercase();
                let (h1, h2) = ysf::tx_header_halves(&call, &call);
                let dt = if self.voice_wide { 3 } else { 2 };
                let header = ysf::full_rate_payload(&fusion_fich(0, 0, self.dg_id, dt), &h1, &h2);
                self.ysf_send(&header, false);
                self.tx = Some(RefTx::Ysf { call, frame: 0, pending: Vec::new(), wide: Vec::new(), dt });
                Ok(())
            }
        }
    }
    fn set_dg_id(&mut self, dg: u8) {
        self.dg_id = dg.min(99);
    }
    fn set_voice_wide(&mut self, on: bool) {
        self.voice_wide = on;
    }
    fn set_destination(&mut self, to: &str) {
        self.m17_to = to.to_owned();
    }
    fn tx_frame(&mut self, frame: &[u8]) {
        match (&mut self.tx, &mut self.client) {
            (Some(RefTx::DStar { slow }), Client::DStar(c)) if frame.len() >= 9 => {
                let mut ambe = [0u8; 9];
                ambe.copy_from_slice(&frame[..9]);
                let block = slow.block(c.tx_seq());
                for p in c.tx_voice(ambe, block) {
                    self.udp.send(&p);
                }
            }
            (Some(RefTx::Nxdn { enc, pending }), _) if frame.len() >= 7 => {
                let mut f = [0u8; 7];
                f.copy_from_slice(&frame[..7]);
                pending.push(f);
                if pending.len() == 4 {
                    let four = [pending[0], pending[1], pending[2], pending[3]];
                    pending.clear();
                    self.udp.send(&enc.voice(&four));
                }
            }
            (Some(RefTx::P25 { enc }), _) if frame.len() >= crate::p25::IMBE_BYTES => {
                let mut f = [0u8; crate::p25::IMBE_BYTES];
                f.copy_from_slice(&frame[..crate::p25::IMBE_BYTES]);
                self.udp.send(&enc.voice(&f));
            }
            (Some(RefTx::M17 { enc }), _) if frame.len() >= crate::m17::CODEC2_BYTES => {
                let mut f = [0u8; crate::m17::CODEC2_BYTES];
                f.copy_from_slice(&frame[..crate::m17::CODEC2_BYTES]);
                if let Some(p) = enc.voice(&f) {
                    self.udp.send(&p);
                }
            }
            (Some(RefTx::Ysf { frame: counter, wide, dt: 3, .. }), _) if frame.len() >= 11 => {
                let mut f = [0u8; 11];
                f.copy_from_slice(&frame[..11]);
                wide.push(f);
                if wide.len() == 5 {
                    let five = [wide[0], wide[1], wide[2], wide[3], wide[4]];
                    wide.clear();
                    let fnum = *counter;
                    *counter = (*counter + 1) % 7;
                    let payload = ysf::vw_payload(&fusion_fich(1, fnum, self.dg_id, 3), &five);
                    self.ysf_send(&payload, false);
                }
            }
            (Some(RefTx::Ysf { call, frame: counter, pending, dt: 2, .. }), _) if frame.len() >= 7 => {
                let mut f = [0u8; 7];
                f.copy_from_slice(&frame[..7]);
                pending.push(f);
                if pending.len() == 5 {
                    let five = [pending[0], pending[1], pending[2], pending[3], pending[4]];
                    pending.clear();
                    let fnum = *counter;
                    *counter = (*counter + 1) % 7;
                    let payload = ysf::vd_payload(&vd2_fich(1, fnum, self.dg_id), &vd2_data(fnum, call), &five);
                    self.ysf_send(&payload, false);
                }
            }
            _ => {}
        }
    }
    fn tx_end(&mut self) {
        match (self.tx.take(), &mut self.client) {
            (Some(RefTx::DStar { .. }), Client::DStar(c)) => {
                for p in c.end_tx() {
                    self.udp.send(&p);
                }
            }
            (Some(RefTx::Nxdn { mut enc, .. }), _) => self.udp.send(&enc.release()),
            (Some(RefTx::P25 { mut enc }), _) => {
                // The terminator is sent twice: losing it would leave the call open.
                let t = enc.end();
                self.udp.send(&t);
                self.udp.send(&t);
            }
            (Some(RefTx::M17 { mut enc }), _) => self.udp.send(&enc.end()),
            (Some(RefTx::Ysf { call, dt, .. }), _) => {
                let (h1, h2) = ysf::tx_header_halves(&call, &call);
                let term = ysf::full_rate_payload(&fusion_fich(2, 0, self.dg_id, dt), &h1, &h2);
                self.ysf_send(&term, true);
            }
            _ => {}
        }
    }
}


/// `NAME M` → (`NAME`, `M`) when the last word is a module letter. Vexillum
/// names can contain spaces (`VEX-TWO 100`), so the module is split off the end.
fn name_and_module(target: &str) -> (String, char) {
    let t = target.trim();
    match t.rsplit_once(' ') {
        Some((n, m)) if m.len() == 1 && m.chars().all(|c| c.is_ascii_alphabetic()) => (n.trim().to_owned(), m.chars().next().unwrap().to_ascii_uppercase()),
        _ => (t.to_owned(), 'A'),
    }
}

/// A Vexillum instance in `mode`: the mode's usual client at the instance's own address and port.
fn open_vex(dir: &HostLists, cfg: &crate::config::Config, mode: crate::model::Mode, target: &str) -> Result<Box<dyn ReflectorPort>, String> {
    use crate::model::Mode;
    let call = cfg.my_call.trim();
    let servers = crate::vex::parse(&dir.text(crate::vex::FILE));
    let with_module = matches!(mode, Mode::DStar | Mode::M17);
    let (name, module) = if with_module { name_and_module(target) } else { (target.trim().to_owned(), 'A') };
    let c = crate::vex::find(&servers, mode.key(), &name).ok_or_else(|| format!("{name} is not a Vexillum reflector serving {}.", mode.label()))?;
    let host = c.instance.address().unwrap_or_default().to_owned();
    let port = c.instance.port;
    let mut r = match mode {
        Mode::DStar => {
            // Vexillum serves D-STAR over DExtra only. The instance id is the reflector name on the wire.
            let local = cfg.dstar_module.chars().next().unwrap_or('D');
            let wire = c.instance.id.trim().to_ascii_uppercase();
            let dc = DStarClient::new(Protocol::DExtra, call, local, &wire, module);
            let mut r = NetReflector::open(Client::DStar(dc), &host, port)?;
            r.dstar_route = Some((wire.clone(), module, local));
            r.shown_as = Some((wire, c.name.clone()));
            return Ok(Box::new(r));
        }
        Mode::Fusion => NetReflector::open(Client::Ysf(YsfClient::new(call, &c.name)), &host, port)?,
        Mode::Nxdn => {
            let id: u16 = c.instance.id.trim().parse().unwrap_or(0);
            NetReflector::open(Client::Nxdn(NxdnClient::new(call, cfg.nxdn_id as u16, id)), &host, port)?
        }
        Mode::P25 => {
            let tg: u32 = c.instance.id.trim().parse().unwrap_or(0);
            NetReflector::open(Client::P25(P25Client::new(call, cfg.p25_local_id(), tg)), &host, port)?
        }
        Mode::M17 => NetReflector::open(Client::M17(M17Client::new(call, &c.name, module)), &host, port)?,
        Mode::Dmr | Mode::Analog => return Err("This mode does not link to Vexillum here.".into()),
    };
    r.shown_as = None;
    Ok(Box::new(r))
}

/// Analogue: an AllStarLink node (`ASL`) or a VAFM server (`VAFM`).
fn open_analog(dir: &HostLists, cfg: &crate::config::Config, family: &str, target: &str) -> Result<Box<dyn ReflectorPort>, String> {
    let call = cfg.my_call.trim();
    if call.is_empty() || call.eq_ignore_ascii_case("NOCALL") {
        return Err("Set your callsign in Setup › General first.".into());
    }
    if family == "VAFM" {
        let name = target.trim();
        if let Some(v) = cfg.vafm_servers.iter().find(|v| v.name.eq_ignore_ascii_case(name)) {
            let tcp = v.transport == "tcp";
            return Ok(Box::new(crate::analog_link::VafmLink::open(call, &v.name, &v.host, v.port, tcp, &v.passphrase)?));
        }
        let servers = crate::vex::parse(&dir.text(crate::vex::FILE));
        let c = crate::vex::find(&servers, "ANALOG", name)
            .filter(|c| c.instance.protocol.eq_ignore_ascii_case("VAFM"))
            .ok_or_else(|| format!("{name} is not a VAFM server RedDV knows. Add it in Setup › Analogue › VAFM servers."))?;
        let host = c.instance.address().unwrap_or_default().to_owned();
        return Ok(Box::new(crate::analog_link::VafmLink::open(call, &c.name, &host, c.instance.port, false, "")?));
    }
    let node = crate::asl::parse_node(target).ok_or_else(|| format!("{} is not an AllStarLink node number.", target.trim()))?;
    let (host, port) = match crate::asl::parse_nodes(&dir.text(crate::asl::NODES_FILE)).remove(&node) {
        Some(a) => (a.host, a.port),
        // Not in the downloaded list (or no list yet): AllStarLink's DNS has every registered node.
        None => (format!("{node}.{}", crate::asl::DNS_ZONE), crate::iax2::DEFAULT_PORT),
    };
    let info = crate::asl::parse_info(&dir.text(crate::asl::INFO_FILE)).remove(&node).map(|i| i.summary()).unwrap_or_default();
    let access = if cfg.asl_access == "direct" {
        crate::analog_link::AslAccess::Direct { user: cfg.asl_user.clone(), secret: cfg.asl_secret.clone() }
    } else {
        if cfg.asl_password.is_empty() {
            return Err("Enter your AllStarLink portal password in Setup › Analogue to connect to nodes.".into());
        }
        crate::analog_link::AslAccess::App { url: crate::asl::APPAUTH_URL.into(), password: cfg.asl_password.clone(), client_id: cfg.asl_client_id.clone() }
    };
    Ok(Box::new(crate::analog_link::AslLink::new(call, node, &host, port, &info, access)))
}

/// A URF reflector that serves `mode_key`.
fn urf_find(dir: &HostLists, mode_key: &str, name: &str) -> Result<crate::urf::UrfReflector, String> {
    crate::urf::for_mode(&crate::urf::load(&dir.lists), mode_key)
        .into_iter()
        .find(|r| r.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("{name} is not a URF reflector serving this mode. Use Update › Update RedDV lists."))
}

/// A URF reflector's address (its IPv4 address as the fallback) and port for a mode or protocol.
fn urf_address(r: &crate::urf::UrfReflector, key: &str) -> (String, u16) {
    (crate::net::with_fallback(&r.host, r.entry.ipv4.as_deref()), r.port_for(key))
}

/// A registered single-mode entry's address (IPv4 as the fallback).
fn entry_address(e: &crate::reflist::Entry) -> String {
    crate::net::with_fallback(e.address(), e.ipv4.as_deref())
}

/// The entry a URF reflector registered in a single-mode list (`ysf.json`,
/// `nxdn.json`, `p25.json`): its number there is the one to link with
/// (*Multi-mode reflectors*).
fn urf_registered(dir: &HostLists, file: &str, urf: &str) -> Option<crate::reflist::Entry> {
    crate::reflist::entries(file, &dir.text(file)).into_iter().find(|e| e.urf.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(urf)))
}

/// The number in a URF name (`URF307` → 307), used where the protocol wants a reflector ID.
fn urf_number(name: &str) -> u32 {
    name.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
}

/// The host list a D-STAR family's names come from.
fn dstar_list(family: &str) -> Option<&'static str> {
    Some(match family {
        "REF" => "DPlus_Hosts.txt",
        "DCS" => "DCS_Hosts.txt",
        "XRF" => "DExtra_Hosts.txt",
        "XLX" => "XLX_Hosts.txt",
        "JPN" => "JPN_Hosts.txt",
        _ => return None,
    })
}

/// A D-STAR reflector's address and, when its list gives one, its port.
fn dstar_lookup(dir: &HostLists, family: &str, name: &str) -> Option<(String, Option<u16>)> {
    if family == "URF" {
        return urf_find(dir, "DSTAR", name).ok().map(|r| {
            let (host, port) = urf_address(&r, "DCS");
            (host, Some(port))
        });
    }
    let entries = dstar_list(family).map(|f| dir.entries(f)).unwrap_or_default();
    if let Some(e) = entries.into_iter().find(|e| e.name.eq_ignore_ascii_case(name)) {
        return Some((e.address(), e.port));
    }
    let lower = name.to_ascii_lowercase();
    match family {
        "REF" if name.starts_with("REF") => Some((format!("{lower}.dstargateway.org"), None)),
        "DCS" if name.starts_with("DCS") => Some((format!("{lower}.xreflector.net"), None)),
        _ => None,
    }
}

/// One line about a reflector for the main screen: its name, place,
/// description and the same server's other names (XLX/URF/VEX twins),
/// from the list service's files. Empty when unknown.
pub fn info(dir: &HostLists, mode: crate::model::Mode, family: &str, name: &str, module: Option<char>) -> String {
    use crate::model::Mode;
    use crate::reflist::*;
    // D-STAR and M17 targets carry the module after the name; YSF names have spaces.
    let name = if matches!(mode, Mode::DStar | Mode::M17) { name.split_whitespace().next().unwrap_or("") } else { name.trim() };
    if name.is_empty() {
        return String::new();
    }
    let file = match (mode, family) {
        (Mode::Fusion, "YSF") => YSF,
        (_, "XLX" | "XLXYSF" | "XLXDMR") => XLX,
        (_, "URF") => URF,
        (Mode::Nxdn, _) => NXDN,
        (Mode::P25, _) => P25,
        (Mode::M17, _) => M17,
        _ => return String::new(),
    };
    let Some(e) = dir.service_entry(file, name) else { return String::new() };
    let mut line = e.summary();
    if let Some(note) = module.filter(|_| file == URF).and_then(|m| e.transcode_note(m)) {
        line = if line.is_empty() { note } else { format!("{line} · {note}") };
    }
    line
}

/// Reflector names from the host lists (own entries included), for the selector list.
pub fn names(dir: &HostLists, family: &str) -> Vec<String> {
    let list = match family {
        "YSF" => "YSFHosts.txt",
        "XLXYSF" => "XLXYSF_Hosts.txt",
        "FCS" => "fcs_masters.txt",
        "NXDN" => "NXDNHosts.txt",
        "P25" => "P25Hosts.txt",
        "M17" => "M17Hosts.txt",
        f => match dstar_list(f) {
            Some(l) => l,
            None => return Vec::new(),
        },
    };
    let mut v: Vec<String> = dir.entries(list).into_iter().map(|e| e.name).collect();
    if family == "FCS" && v.is_empty() {
        v = (1..=5).map(|n| format!("FCS{n:03}")).collect();
    }
    v.dedup();
    v
}

/// Build and open a reflector session for `mode` and the UI target text.
pub fn open(
    dir: &HostLists,
    cfg: &crate::config::Config,
    mode: crate::model::Mode,
    family: &str,
    target: &str,
) -> Result<Box<dyn ReflectorPort>, String> {
    use crate::model::Mode;
    let call = cfg.my_call.trim();
    if family == "VEX" && mode != Mode::Analog {
        return open_vex(dir, cfg, mode, target);
    }
    match mode {
        Mode::Analog => open_analog(dir, cfg, family, target),
        Mode::DStar => {
            let mut parts = target.split_whitespace();
            let name = parts.next().unwrap_or("").to_ascii_uppercase();
            let module = parts.next().and_then(|m| m.chars().next()).unwrap_or('A');
            let fam = if family.is_empty() { &name[..3.min(name.len())] } else { family };
            let (host, list_port) = dstar_lookup(dir, fam, &name)
                .ok_or_else(|| format!("No host known for {name}. Use Update › Update D-STAR REF, DCS and XRF hosts, or Update RedDV lists for XLX."))?;
            let (protocol, port, linked_name) = match fam {
                "REF" | "XRF" => (Protocol::DPlus, dstar::DPLUS_PORT, name.clone()),
                // XLX: DCS, on the port the list gives (xlxd's 30051 by default).
                "XLX" => (Protocol::Dcs, list_port.unwrap_or(dstar::DCS_PORT), name.replacen("XLX", "DCS", 1)),
                // urfd serves DCS on 30051; it is linked like XLX, as a DCS name.
                "URF" => (Protocol::Dcs, list_port.unwrap_or(crate::urf::DCS_PORT), format!("DCS{:03}", urf_number(&name) % 1000)),
                _ => (Protocol::Dcs, dstar::DCS_PORT, name.clone()),
            };
            let local = cfg.dstar_module.chars().next().unwrap_or('D');
            let c = DStarClient::new(protocol, call, local, &linked_name, module);
            let mut r = NetReflector::open(Client::DStar(c), &host, port)?;
            if linked_name != name {
                r.shown_as = Some((linked_name.clone(), name));
            }
            r.dstar_route = Some((linked_name, module, local));
            Ok(Box::new(r))
        }
        Mode::Fusion => {
            if family == "FCS" {
                let key: String = target.chars().take(6).collect();
                let session = [b'0' + (std::process::id() % 10) as u8, b'1'];
                let c = FcsClient::new(call, target, session);
                return Ok(Box::new(NetReflector::open(Client::Fcs(c), &ysf::fcs_host(&key), ysf::FCS_PORT)?));
            }
            let (host, port) = if family == "URF" {
                match urf_registered(dir, crate::reflist::YSF, target) {
                    Some(e) => Some((entry_address(&e), e.port.unwrap_or(ysf::YSF_PORT))),
                    None => urf_find(dir, "FUSION", target).map(|r| urf_address(&r, "FUSION")).ok(),
                }
            } else if family == "XLX" {
                dir.entries("XLXYSF_Hosts.txt").into_iter().find(|e| e.name == target).map(|e| (e.address(), e.port.unwrap_or(ysf::YSF_PORT)))
            } else {
                dir.entries("YSFHosts.txt").into_iter().find(|e| e.name == target).map(|e| (e.address(), e.port.unwrap_or(ysf::YSF_PORT)))
            }
            .ok_or_else(|| format!("No host known for {target}. Use Update › Update RedDV lists."))?;
            let mut c = YsfClient::new(call, target);
            // Station details for the reflector's list, including the status text.
            c.info = Some(ysf::StationInfo {
                callsign: call.to_owned(),
                rx_hz: cfg.frequency_hz(),
                tx_hz: cfg.frequency_hz(),
                locator: cfg.fusion_qth.trim().to_owned(),
                status: cfg.fusion_status_text.trim().to_owned(),
                dmr_id: cfg.ambe_dmr_id,
            });
            Ok(Box::new(NetReflector::open(Client::Ysf(c), &host, port)?))
        }
        Mode::Nxdn if family == "URF" => {
            let (host, port, id) = match urf_registered(dir, crate::reflist::NXDN, target) {
                Some(e) => (entry_address(&e), e.port.unwrap_or(crate::urf::NXDN_PORT), e.id.parse().unwrap_or(0)),
                None => {
                    let (host, port) = urf_address(&urf_find(dir, "NXDN", target)?, "NXDN");
                    (host, port, (urf_number(target) % 65_536) as u16)
                }
            };
            let c = NxdnClient::new(call, cfg.nxdn_id as u16, id);
            Ok(Box::new(NetReflector::open(Client::Nxdn(c), &host, port)?))
        }
        Mode::P25 if family == "URF" => {
            let (host, port, tg) = match urf_registered(dir, crate::reflist::P25, target) {
                Some(e) => (entry_address(&e), e.port.unwrap_or(crate::urf::P25_PORT), e.id.parse().unwrap_or(0)),
                None => {
                    let (host, port) = urf_address(&urf_find(dir, "P25", target)?, "P25");
                    (host, port, urf_number(target))
                }
            };
            let c = P25Client::new(call, cfg.p25_local_id(), tg);
            Ok(Box::new(NetReflector::open(Client::P25(c), &host, port)?))
        }
        Mode::M17 if family == "URF" => {
            let mut parts = target.split_whitespace();
            let name = parts.next().unwrap_or("").to_ascii_uppercase();
            let module = parts.next().and_then(|m| m.chars().next()).unwrap_or('A').to_ascii_uppercase();
            let (host, port) = urf_address(&urf_find(dir, "M17", &name)?, "M17");
            let c = M17Client::new(call, &name, module);
            Ok(Box::new(NetReflector::open(Client::M17(c), &host, port)?))
        }
        Mode::Nxdn => {
            let id: u16 = target.trim().parse().map_err(|_| format!("{target} is not an NXDN reflector number."))?;
            let entry = dir
                .entries("NXDNHosts.txt")
                .into_iter()
                .find(|e| e.name == id.to_string())
                .ok_or_else(|| format!("NXDN reflector {id} is not in the NXDN list. Use Update › Update RedDV lists."))?;
            let c = NxdnClient::new(call, cfg.nxdn_id as u16, id);
            Ok(Box::new(NetReflector::open(Client::Nxdn(c), &entry.address(), entry.port.unwrap_or(crate::nxdn::DEFAULT_PORT))?))
        }
        Mode::P25 => {
            let tg: u32 = target.trim().parse().map_err(|_| format!("{target} is not a P25 reflector number."))?;
            let entry = dir
                .entries("P25Hosts.txt")
                .into_iter()
                .find(|e| e.name == tg.to_string())
                .ok_or_else(|| format!("P25 reflector {tg} is not in the P25 list. Use Update › Update RedDV lists."))?;
            let c = P25Client::new(call, cfg.p25_local_id(), tg);
            Ok(Box::new(NetReflector::open(Client::P25(c), &entry.address(), entry.port.unwrap_or(crate::p25::DEFAULT_PORT))?))
        }
        Mode::M17 => {
            // `M17-002 C`: reflector, then module.
            let mut parts = target.split_whitespace();
            let name = parts.next().unwrap_or("").to_ascii_uppercase();
            let module = parts.next().and_then(|m| m.chars().next()).unwrap_or('A').to_ascii_uppercase();
            let entry = dir
                .entries("M17Hosts.txt")
                .into_iter()
                .find(|e| e.name == name)
                .ok_or_else(|| format!("M17 reflector {name} is not in the M17 list. Use Update › Update RedDV lists."))?;
            let c = M17Client::new(call, &name, module);
            Ok(Box::new(NetReflector::open(Client::M17(c), &entry.address(), entry.port.unwrap_or(crate::m17::DEFAULT_PORT))?))
        }
        Mode::Dmr => Err("DMR uses the master connection.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;

    #[test]
    fn ysf_transmit_frames_decode() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let mut r = NetReflector::open(Client::Ysf(YsfClient::new("N0CALL", "TEST")), "127.0.0.1", port).unwrap();
        r.set_dg_id(7);
        r.tx_begin("N0CALL", "N0CALL", "").unwrap();
        let frame = [0x5A, 0x3C, 0x11, 0x22, 0x33, 0x44, 0x80];
        for _ in 0..5 {
            r.tx_frame(&frame);
        }
        r.tx_end();
        let mut buf = [0u8; 256];
        let mut fis = Vec::new();
        for _ in 0..3 {
            let (n, _) = server.recv_from(&mut buf).unwrap();
            assert_eq!(n, 155);
            assert!(buf.starts_with(b"YSFD"));
            let payload: [u8; ysf::PAYLOAD_LEN] = buf[35..155].try_into().unwrap();
            let fich = ysf::payload_fich(&payload).expect("FICH decodes");
            assert_eq!((fich.dt(), fich.dg_id()), (2, 7));
            fis.push(fich.fi());
            if fich.fi() == 1 {
                assert_eq!(ysf::vd_voice(&payload)[0], frame, "voice survives the V/D coding");
                assert_eq!(&ysf::vd_data(&payload).unwrap()[..3], b"ALL");
            }
        }
        assert_eq!(fis, [0, 1, 2]);
    }

    #[test]
    fn ysf_vw_transmits_imbe_and_decodes_back() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let mut r = NetReflector::open(Client::Ysf(YsfClient::new("N0CALL", "TEST")), "127.0.0.1", port).unwrap();
        r.set_voice_wide(true);
        r.tx_begin("N0CALL", "N0CALL", "").unwrap();
        let imbe = |i: u8| [i, 0x0C, 0xFD, 0x7B, 0xFB, 0x7D, 0xF2, 0x7B, 0x3D, 0x9E, 0x44];
        for i in 0..10 {
            r.tx_frame(&imbe(i));
        }
        r.tx_end();
        let mut buf = [0u8; 256];
        let mut seen = Vec::new();
        for _ in 0..4 {
            let (n, _) = server.recv_from(&mut buf).unwrap();
            assert_eq!(n, 155);
            let payload: [u8; ysf::PAYLOAD_LEN] = buf[35..155].try_into().unwrap();
            let fich = ysf::payload_fich(&payload).expect("FICH decodes");
            assert_eq!(fich.dt(), 3, "every VW frame, header and terminator say DT 3");
            if fich.fi() == 1 {
                assert_eq!((fich.frame_total(), fich.frame_number()), (6, seen.len() as u8 / 5));
                seen.extend(ysf::vw_voice(&fich, &payload));
            }
        }
        assert_eq!(seen, (0..10).map(imbe).collect::<Vec<_>>());
    }

    #[test]
    fn vw_first_frame_after_header_carries_two_voice_channels() {
        let imbe = [0x11; 11];
        let fich = ysf::Fich([0x40 | (2 << 4), 1, 3, 0]); // FN 0, FT 1
        let p = ysf::vw_payload(&fich, &[imbe; 5]);
        assert_eq!(ysf::vw_voice(&fich, &p), vec![imbe; 2]);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn ysf_link_sends_the_fusion_status_text() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let dir = HostLists::memory();
        let ysf = format!(r#"{{"format":"reddv-list","format_version":1,"list":"ysf","entries":[{{"id":"00001","name":"TEST-ROOM","host":"127.0.0.1","port":{port},"modes":["FUSION"]}}]}}"#);
        dir.lists.put_text("ysf.json", &ysf, 1, "test").unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.my_call = "VK2AMV".into();
        cfg.fusion_status_text = "Fusion via RedDV".into();
        cfg.dstar_slow_text = "Not this one".into();
        let mut r = open(&dir, &cfg, crate::model::Mode::Fusion, "YSF", "TEST-ROOM").unwrap();
        let _ = r.poll(0);
        let mut buf = [0u8; 256];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert!(buf[..n].starts_with(b"YSFP"));
        server.send_to(&buf[..n], from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        for t in 1..10 {
            let _ = r.poll(t * 20);
        }
        let info = (0..5)
            .map(|_| server.recv_from(&mut buf).map(|(n, _)| buf[..n].to_vec()).unwrap())
            .find(|p| p.starts_with(b"YSFI"))
            .expect("YSFI after linking");
        assert_eq!(info.len(), 80);
        assert_eq!(&info[38..58], b"Fusion via RedDV    ");
    }

    #[test]
    fn dstar_fallback_hosts() {
        let d = &HostLists::memory();
        assert_eq!(dstar_lookup(d, "REF", "REF001"), Some(("ref001.dstargateway.org".into(), None)));
        assert_eq!(dstar_lookup(d, "DCS", "DCS006"), Some(("dcs006.xreflector.net".into(), None)));
        assert_eq!(dstar_lookup(d, "XRF", "XRF757"), None);
    }

    #[test]
    fn m17_links_receives_and_transmits_over_loopback() {
        use crate::m17;
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let mut r = NetReflector::open(Client::M17(M17Client::new("VK2AMV", "M17-002", 'C')), "127.0.0.1", port).unwrap();
        let _ = r.poll(0);
        let mut buf = [0u8; 64];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &m17::connect("VK2AMV", 'C')[..]);
        server.send_to(b"ACKN", from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let linked = (1..20).find_map(|t| r.poll(t * 20));
        assert!(matches!(linked, Some(LinkUpdate::Linked(ref n)) if n == "M17-002 C"), "{linked:?}");
        // Receive a two-packet call.
        let dst = m17::destination("M17-002", 'C');
        server.send_to(&m17::voice_packet(7, &dst, "N0CALL", 0, false, &[1; 16]), from).unwrap();
        server.send_to(&m17::voice_packet(7, &dst, "N0CALL", 1, true, &[2; 16]), from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = r.poll(500);
        let v = r.take_voice();
        assert!(matches!(&v[0], RefVoice::Header { call, dest, .. } if call == "N0CALL" && dest == "M17-002 C"), "{:?}", v[0]);
        let frames: Vec<u8> = v.iter().filter_map(|x| if let RefVoice::Coded { frame, .. } = x { Some(frame[0]) } else { None }).collect();
        assert_eq!(frames, [1, 1, 2, 2]);
        assert!(matches!(v.last(), Some(RefVoice::End)));
        // Transmit: one packet per two Codec2 frames, the last one flagged.
        r.tx_begin("", "VK2AMV", "").unwrap();
        for i in 0..4u8 {
            r.tx_frame(&[i; m17::CODEC2_BYTES]);
        }
        r.tx_end();
        let mut got = Vec::new();
        for _ in 0..3 {
            let (n, _) = server.recv_from(&mut buf).unwrap();
            let p = m17::parse_voice(&buf[..n]).expect("valid M17 packet");
            assert_eq!((p.src.as_str(), p.dst.as_str()), ("VK2AMV", "@ALL"));
            got.push((p.frames[0][0], p.last));
        }
        assert_eq!(got, [(0, false), (2, false), (m17::CODEC2_SILENCE[0], true)]);
    }

    #[test]
    fn p25_links_receives_and_transmits_over_loopback() {
        use crate::p25::{self, P25Tx, IMBE_BYTES};
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let mut r = NetReflector::open(Client::P25(P25Client::new("VK2AMV", 5_051_234, 10_200)), "127.0.0.1", port).unwrap();
        let _ = r.poll(0);
        let mut buf = [0u8; 64];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &p25::poll("VK2AMV")[..]);
        server.send_to(&p25::poll("P25REF"), from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let linked = (1..20).find_map(|t| r.poll(t * 20));
        assert!(matches!(linked, Some(LinkUpdate::Linked(ref n)) if n == "10200"), "{linked:?}");
        // Receive one superframe and the terminator.
        let mut tx = P25Tx::new(3_109_901, 10_200, true);
        for i in 0..18u8 {
            server.send_to(&tx.voice(&[i; IMBE_BYTES]), from).unwrap();
        }
        server.send_to(&tx.end(), from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = r.poll(500);
        let v = r.take_voice();
        assert!(matches!(&v[0], RefVoice::Header { call, dest, .. } if call == "3109901" && dest == "TG 10200"), "{:?}", v[0]);
        let frames: Vec<u8> = v.iter().filter_map(|x| if let RefVoice::Frame(f) = x { Some(f[0]) } else { None }).collect();
        assert_eq!(frames, (0..18).collect::<Vec<u8>>());
        assert!(matches!(v.last(), Some(RefVoice::End)));
        // Transmit: one record per IMBE frame, then the terminator twice.
        r.tx_begin("", "VK2AMV", "").unwrap();
        for i in 0..3u8 {
            r.tx_frame(&[i; IMBE_BYTES]);
        }
        r.tx_end();
        let mut kinds = Vec::new();
        for _ in 0..5 {
            let (n, _) = server.recv_from(&mut buf).unwrap();
            kinds.push(buf[0]);
            if buf[0] == 0x66 {
                assert_eq!(n, 17);
                assert_eq!(&buf[1..4], &[0x4D, 0x13, 0x62], "source ID 5051234");
            }
        }
        assert_eq!(kinds, [0x62, 0x63, 0x64, 0x80, 0x80]);
    }

    #[test]
    fn xlx_link_reports_the_xlx_name_not_dcs() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let c = DStarClient::new(Protocol::Dcs, "N0CALL", 'D', "DCS001", 'E');
        let mut r = NetReflector::open(Client::DStar(c), "127.0.0.1", port).unwrap();
        r.shown_as = Some(("DCS001".into(), "XLX001".into()));
        let mut updates = vec![r.poll(0)];
        let mut buf = [0u8; 600];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert_eq!(n, 519);
        server.send_to(b"N0CALL  DEACK\0", from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        for t in 1..20 {
            updates.push(r.poll(t * 20));
        }
        let updates: Vec<LinkUpdate> = updates.into_iter().flatten().collect();
        assert!(updates.contains(&LinkUpdate::Linked("XLX001 E".into())), "{updates:?}");
        assert!(!format!("{updates:?}").contains("DCS"), "{updates:?}");
    }

    #[test]
    fn nxdn_links_over_loopback() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let port = server.local_addr().unwrap().port();
        let c = NxdnClient::new("N0CALL", 1234, 1110);
        let mut r = NetReflector::open(Client::Nxdn(c), "127.0.0.1", port).unwrap();
        let _ = r.poll(0);
        let mut buf = [0u8; 64];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert!(buf[..n].starts_with(b"NXDNP"));
        server.send_to(&buf[..n], from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut linked = None;
        for t in 1..20 {
            if let Some(u) = r.poll(t * 20) {
                linked = Some(u);
                break;
            }
        }
        assert!(matches!(linked, Some(LinkUpdate::Linked(_))), "{linked:?}");
        // A call from the reflector surfaces as header, frames and end.
        let mut tx = crate::nxdn::NxdnTx::new(4321, 1110, true);
        // 49-bit frames: only the top bit of the seventh byte is used.
        let f = |b: u8| [b, b, b, b, b, b, 0x80];
        let frames = [f(0x11), f(0x22), f(0x33), f(0x44)];
        for pkt in [tx.header().to_vec(), tx.voice(&frames).to_vec(), tx.release().to_vec()] {
            server.send_to(&pkt, from).unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = r.poll(500);
        let v = r.take_voice();
        assert!(matches!(&v[0], RefVoice::Header { call, dest, .. } if call == "4321" && dest == "TG 1110"), "{v:?}");
        let got: Vec<&RefVoice> = v.iter().filter(|x| matches!(x, RefVoice::Frame(_))).collect();
        assert_eq!(got.len(), 4);
        assert_eq!(got[0], &RefVoice::Frame(f(0x11).to_vec()));
        assert_eq!(v.last(), Some(&RefVoice::End));
        // Transmit: header, one voice packet per four frames, release.
        r.tx_begin("N0CALL", "N0CALL", "").unwrap();
        for i in 0..4u8 {
            r.tx_frame(&f(i));
        }
        r.tx_end();
        let mut kinds = Vec::new();
        for _ in 0..3 {
            let (n, _) = server.recv_from(&mut buf).unwrap();
            assert_eq!(n, 43);
            assert!(buf.starts_with(b"NXDND"));
            kinds.push(buf[9]);
        }
        assert_eq!(kinds.len(), 3);
        assert_ne!(kinds[0] & crate::nxdn::FLAG_HEADER, 0);
        assert_ne!(kinds[2] & crate::nxdn::FLAG_RELEASE, 0);
    }
}
