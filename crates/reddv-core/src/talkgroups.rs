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

//! The Talkgroups panel: one model for every DMR network. The desktop, the browser console and the Android app all
//! draw it as it comes.
//!
//! How a network's talkgroups are managed (its [`Source`]):
//! - `api`: BrandMeister (its API; viewing works without a key) and TGIF with
//!   a Static TG API token. Nothing is transmitted.
//! - `options`: FreeDMR, SystemX, ADN and DMR+ keep static talkgroups in the
//!   options string RedDV signs in with. Nothing is transmitted.
//! - `keyup`: TGIF without a token, VK-DMR, the other networks and custom
//!   servers. Talkgroups follow a key-up on the main screen, so the panel
//!   lists nothing; *Disconnect all* transmits a short call.
//! - `none`: XLX, URF and Vexillum, which link modules instead.
//!
//! The panel manages statics only: dynamic links are made by dialling and
//! keying up on the main screen. It is fetched when it opens, on Refresh and
//! once after each change; never on a timer (TGIF forbids polling).
//!
//! Slots are shown as TS1/TS2 and only those the network supports. A
//! simplex hotspot has TS2 only; BrandMeister calls that slot 0, which the
//! panel translates both ways.
//!
//! The panel is built from a [`Context`] the session hands over, so the web
//! requests run without holding the session.

use crate::bm_api::{BmApi, SubscriptionKind};
use crate::model::DmrNetwork;
use crate::session::Command;
use crate::tgif_api::{TgifApi, TgifError};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Api,
    Options,
    Keyup,
    None,
}

/// What the session knows, captured under its lock.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub network: Option<DmrNetwork>,
    /// The network's name (an *Other network*'s own name).
    pub label: String,
    /// The DMR ID / ESSID RedDV signs in with.
    pub dmr_id: u64,
    pub duplex: bool,
    pub bm_key: String,
    pub tgif_token: String,
    /// Static talkgroups in the options string, when the network uses one.
    pub options: Option<OptionStatics>,
    /// RedDV's own record of the last talkgroup keyed on this network.
    pub last_keyed: Option<LastKeyed>,
    /// The talkgroup that drops dynamic links (4000; 400 on VK-DMR).
    pub unlink_tg: u32,
    /// Signed in to the network now.
    pub connected: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OptionStatics {
    pub ts1: Vec<u32>,
    pub ts2: Vec<u32>,
    /// Applied while connected; otherwise RedDV signs in again.
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LastKeyed {
    pub talkgroup: u32,
    pub slot: u8,
    /// Local time, e.g. "9:14 AM".
    pub at: String,
}

impl Context {
    pub fn source(&self) -> Source {
        let Some(net) = self.network else { return Source::None };
        match net {
            n if n.is_reflector() => Source::None,
            DmrNetwork::BM => Source::Api,
            DmrNetwork::TGIF if !self.tgif_token.trim().is_empty() => Source::Api,
            _ if self.options.is_some() => Source::Options,
            n if n.keyup_talkgroups() || n == DmrNetwork::TGIF => Source::Keyup,
            _ => Source::None,
        }
    }

    /// The slots RedDV uses: both when signed in as duplex, else TS2.
    fn own_slots(&self) -> Vec<u8> {
        if self.duplex {
            vec![1, 2]
        } else {
            vec![2]
        }
    }

    /// BrandMeister's slot number for a shown slot: 0 on a simplex hotspot.
    fn bm_slot(&self, slot: u8) -> u8 {
        if self.duplex {
            slot
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub talkgroup: u32,
    pub name: String,
    /// `static`, `dynamic`, `timed` or `autoStatic`.
    pub kind: String,
    /// 1 or 2.
    pub slot: u8,
    /// What removing the row sends (null: it cannot be removed here).
    pub remove: Option<Value>,
    pub remove_title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    /// `dropAll` or `stopCall`; sent as `tg` + capitalised id with the slot.
    pub id: String,
    pub label: String,
    pub title: String,
    pub transmits: bool,
    /// Non-empty: ask with this text before sending.
    pub confirm: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Panel {
    pub network: String,
    pub network_label: String,
    pub source: Source,
    pub title: String,
    /// One line about the hotspot or how the network works.
    pub info: String,
    /// Advice (a missing key, statics turned off); empty for none.
    pub note: String,
    /// What went wrong fetching or changing; empty for none.
    pub error: String,
    /// The slots shown (TS1/TS2); one slot means no picker.
    pub slots: Vec<u8>,
    pub simplex: bool,
    /// Statics allowed per slot, when the network says.
    pub limit: Option<u32>,
    pub rows: Vec<Row>,
    /// Add (link a static) is offered.
    pub can_add: bool,
    /// Talkgroups the network never takes as statics.
    pub protected: Vec<u32>,
    pub actions: Vec<Action>,
    /// "Last keyed: TG 505 on TS2 at 9:14 AM (RedDV's record)"; empty for none.
    pub last_keyed: String,
    /// When it was fetched, local time.
    pub updated: String,
}

impl Panel {
    /// Names for the rows, from the station's lists (called with the session
    /// at hand). TGIF numbers its talkgroups differently from BrandMeister,
    /// so its rows stay unnamed until a TGIF list exists.
    pub fn fill_names(&mut self, name: impl Fn(u32) -> String) {
        if self.network == DmrNetwork::TGIF.key() {
            return;
        }
        for r in self.rows.iter_mut() {
            r.name = name(r.talkgroup);
        }
    }
}

/// Where the APIs live (tests point them at a local server).
#[derive(Debug, Clone)]
pub struct Apis {
    pub bm: String,
    pub tgif: String,
}

impl Default for Apis {
    fn default() -> Self {
        Apis { bm: crate::bm_api::BASE.into(), tgif: crate::tgif_api::BASE.into() }
    }
}

fn now_label() -> String {
    let t = chrono::Local::now().naive_local();
    use chrono::Timelike;
    let (pm, h) = t.hour12();
    format!("{}:{:02}:{:02} {}", h, t.minute(), t.second(), if pm { "PM" } else { "AM" })
}

fn kind_key(k: &SubscriptionKind) -> &'static str {
    match k {
        SubscriptionKind::Static => "static",
        SubscriptionKind::Dynamic => "dynamic",
        SubscriptionKind::Timed => "timed",
        SubscriptionKind::AutoStatic => "autoStatic",
    }
}

fn drop_all(label: &str, title: &str, transmits: bool, confirm: String) -> Action {
    Action { id: "dropAll".into(), label: label.into(), title: title.into(), transmits, confirm, enabled: true }
}

/// The transmitting *Disconnect all* of a key-up network.
fn keyup_drop(ctx: &Context) -> Action {
    let tg = ctx.unlink_tg;
    drop_all(
        "Disconnect all (transmits)",
        &format!("Sends a short call to TG {tg} on the slot (about 0.7 s on air), which drops the dynamic talkgroups"),
        true,
        format!("This transmits a short call to TG {tg} (about 0.7 s) to drop the dynamic talkgroups on {}.", ctx.label),
    )
}

/// Build the panel: the web requests for `api` networks happen here.
pub fn panel(ctx: &Context, apis: &Apis) -> Panel {
    let source = ctx.source();
    let net = ctx.network.map(|n| n.key()).unwrap_or("").to_owned();
    let mut p = Panel {
        network: net,
        network_label: ctx.label.clone(),
        source,
        title: if ctx.label.is_empty() { "Talkgroups".into() } else { format!("{} talkgroups", ctx.label) },
        info: String::new(),
        note: String::new(),
        error: String::new(),
        slots: ctx.own_slots(),
        simplex: !ctx.duplex,
        limit: None,
        rows: vec![],
        can_add: false,
        protected: vec![],
        actions: vec![],
        last_keyed: String::new(),
        updated: now_label(),
    };
    let keyed = || {
        ctx.last_keyed
            .as_ref()
            .map(|k| format!("Last keyed: TG {} on TS{} at {} (RedDV's own record; {} does not report dynamic links)", k.talkgroup, k.slot, k.at, ctx.label))
            .unwrap_or_default()
    };
    match (source, ctx.network) {
        (Source::None, Some(n)) if n.is_reflector() => {
            p.info = format!("{} is a reflector: there are no talkgroups to link.", ctx.label);
            p.note = "Pick the reflector and module in the bar above. RedDV links the module for you after signing in.".into();
        }
        (Source::None, _) => p.info = "Choose a DMR network to see its talkgroups.".into(),
        (Source::Api, Some(DmrNetwork::BM)) => bm_panel(ctx, apis, &mut p),
        (Source::Api, Some(DmrNetwork::TGIF)) => {
            tgif_panel(ctx, apis, &mut p);
            p.last_keyed = keyed();
        }
        (Source::Options, _) => {
            let o = ctx.options.clone().unwrap_or_default();
            p.info = format!(
                "Static talkgroups go to the {} server in the options string RedDV signs in with. {} Nothing is transmitted.",
                ctx.label,
                if o.live { "Changes apply while connected." } else { "RedDV signs in again to apply a change." }
            );
            for (slot, list) in [(1u8, &o.ts1), (2u8, &o.ts2)] {
                for &tg in list {
                    p.rows.push(Row {
                        talkgroup: tg,
                        name: String::new(),
                        kind: "static".into(),
                        slot,
                        remove: Some(json!({ "type": "tgUnlink", "talkgroup": tg, "slot": slot })),
                        remove_title: "Remove this static talkgroup".into(),
                    });
                }
            }
            p.can_add = true;
            p.actions.push(drop_all(
                "Disconnect all static",
                "Removes every static talkgroup from the options string (no transmission)",
                false,
                format!("Remove every static talkgroup on {}? Nothing is transmitted.", ctx.label),
            ));
        }
        (Source::Keyup, n) => {
            p.info = format!("{} links talkgroups by key-up: dial a talkgroup on the main screen and transmit. It does not report what is linked.", ctx.label);
            p.note = match n {
                Some(DmrNetwork::TGIF) => "Add a Static TG API token in Setup › DMR › TGIF to see and change static talkgroups here without transmitting.".into(),
                Some(DmrNetwork::VKDMR) => "A call to a talkgroup camps on it; a call to TG 400 cancels the camp. TG 505 is the static call channel; TG 777 scans.".into(),
                _ => String::new(),
            };
            p.actions.push(keyup_drop(ctx));
            p.last_keyed = keyed();
        }
        (Source::Api, _) => {}
    }
    p
}

fn bm_panel(ctx: &Context, apis: &Apis, p: &mut Panel) {
    let api = BmApi::with_base(&apis.bm, Some(ctx.bm_key.clone()));
    let has_key = api.has_key();
    let device = api.device(ctx.dmr_id).ok();
    p.info = match &device {
        Some(d) => {
            let mut s = format!("Hotspot {} · {}", ctx.dmr_id, if d.callsign.is_empty() { "—" } else { &d.callsign });
            if !d.status_text.is_empty() {
                s.push_str(&format!(" · {}", d.status_text));
            }
            if let Some(m) = d.last_known_master {
                s.push_str(&format!(" · master {m}"));
            }
            s
        }
        None => format!("Hotspot {} (not yet known to BrandMeister)", ctx.dmr_id),
    };
    if !has_key {
        p.note = "Add your BrandMeister API key in Setup › DMR › BrandMeister to add and remove static talkgroups here without transmitting. Viewing works without a key.".into();
    }
    match api.profile(ctx.dmr_id) {
        Ok(subs) => {
            for s in subs {
                let slot = if s.slot == 0 { 2 } else { s.slot };
                let kind = kind_key(&s.kind);
                let (remove, title) = match (&s.kind, has_key) {
                    (_, false) => (None, String::new()),
                    (SubscriptionKind::Static, true) => {
                        (Some(json!({ "type": "tgUnlink", "talkgroup": s.talkgroup, "slot": slot })), "Remove this static talkgroup".to_owned())
                    }
                    (_, true) => (
                        Some(json!({ "type": "tgDropAll", "slot": slot })),
                        format!("BrandMeister removes dynamic links per slot: this drops every dynamic talkgroup on TS{slot}"),
                    ),
                };
                p.rows.push(Row { talkgroup: s.talkgroup, name: String::new(), kind: kind.into(), slot, remove, remove_title: title });
            }
        }
        // A hotspot BrandMeister has not seen yet has no profile: the info
        // line already says so.
        Err(e) if device.is_none() && e.contains("error 404") => {}
        Err(e) => p.error = e,
    }
    p.can_add = has_key;
    if has_key {
        p.actions.push(drop_all(
            "Disconnect all dynamic",
            "Drops every dynamic talkgroup on the slot through the BrandMeister API (no transmission)",
            false,
            "Drop every dynamic talkgroup on this slot? Nothing is transmitted.".into(),
        ));
        p.actions.push(Action {
            id: "stopCall".into(),
            label: "Stop current call".into(),
            title: "Stop the call BrandMeister is routing to this hotspot now (no transmission)".into(),
            transmits: false,
            confirm: String::new(),
            enabled: true,
        });
    } else {
        p.actions.push(keyup_drop(ctx));
    }
}

fn tgif_panel(ctx: &Context, apis: &Apis, p: &mut Panel) {
    p.protected = crate::tgif_api::PROTECTED.to_vec();
    p.info = format!("Hotspot {} on TGIF · static talkgroups through TGIF's API (no transmission)", ctx.dmr_id);
    let api = TgifApi::with_base(&apis.tgif, &ctx.tgif_token);
    match api.state(ctx.dmr_id) {
        Ok(st) => {
            let slots = st.slots();
            if !slots.is_empty() {
                p.simplex = !st.supports_ts1;
                p.slots = slots;
            }
            p.limit = (st.limit > 0).then_some(st.limit);
            if !st.enabled {
                p.note = "Static talkgroups are turned off for this hotspot in TGIF Self Care.".into();
            }
            p.can_add = st.enabled;
            for m in st.memberships {
                p.rows.push(Row {
                    talkgroup: m.talkgroup,
                    name: String::new(),
                    kind: "static".into(),
                    slot: m.slot,
                    remove: st.enabled.then(|| json!({ "type": "tgUnlink", "talkgroup": m.talkgroup, "slot": m.slot })),
                    remove_title: "Remove this static talkgroup".into(),
                });
            }
        }
        Err(e) => p.error = e.to_string(),
    }
    p.actions.push(keyup_drop(ctx));
}

/// A request from the panel (desktop or remote), as JSON: `tgRefresh`,
/// `tgLink {talkgroup, slot}`, `tgUnlink {talkgroup, slot}`,
/// `tgDropAll {slot}`, `tgStopCall {slot}`.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Refresh,
    Link { talkgroup: u32, slot: u8 },
    Unlink { talkgroup: u32, slot: u8 },
    DropAll { slot: u8 },
    StopCall { slot: u8 },
}

/// The panel's commands (REMOTE-API.md section 5a).
pub const COMMANDS: [&str; 5] = ["tgRefresh", "tgLink", "tgUnlink", "tgDropAll", "tgStopCall"];

impl Request {
    pub fn from_json(v: &Value) -> Result<Request, String> {
        let slot = || match v.get("slot").and_then(Value::as_u64) {
            Some(s @ 1..=2) => Ok(s as u8),
            _ => Err("Slot must be 1 or 2.".to_owned()),
        };
        let tg = || match v.get("talkgroup").and_then(Value::as_u64) {
            Some(t @ 1..=16_777_215) => Ok(t as u32),
            _ => Err("Enter a talkgroup number (1 to 16777215).".to_owned()),
        };
        Ok(match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "tgRefresh" => Request::Refresh,
            "tgLink" => Request::Link { talkgroup: tg()?, slot: slot()? },
            "tgUnlink" => Request::Unlink { talkgroup: tg()?, slot: slot()? },
            "tgDropAll" => Request::DropAll { slot: slot()? },
            "tgStopCall" => Request::StopCall { slot: slot()? },
            t => return Err(format!("Unknown talkgroup request {t}.")),
        })
    }

    /// Whether it changes anything (a remote needs control for that).
    pub fn changes(&self) -> bool {
        *self != Request::Refresh
    }
}

/// What carrying out a request comes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Done through a network's API; the message says what.
    Done(String),
    /// A session command (options string, or a short call that transmits).
    Session(Command),
    Nothing,
}

/// Carry out `req`: API calls happen here, session work is handed back.
pub fn execute(ctx: &Context, req: &Request, apis: &Apis) -> Result<Effect, String> {
    let source = ctx.source();
    let label = ctx.label.as_str();
    if let Request::Link { slot, .. } | Request::Unlink { slot, .. } | Request::DropAll { slot } | Request::StopCall { slot } = req {
        if source != Source::Api && !ctx.own_slots().contains(slot) {
            return Err(format!("This hotspot signs in as simplex: use TS2. Turn on duplex sign-in in Setup › DMR to use TS{slot}."));
        }
    }
    let statics_only = || Err(format!("{label} links talkgroups by key-up: dial the talkgroup on the main screen and transmit."));
    match (source, ctx.network, req) {
        (_, _, Request::Refresh) => Ok(Effect::Nothing),
        (Source::None, _, _) => Err(format!("{label} has no talkgroups to manage.")),
        (Source::Api, Some(DmrNetwork::BM), r) => {
            let api = BmApi::with_base(&apis.bm, Some(ctx.bm_key.clone()));
            let id = ctx.dmr_id;
            let bm = |e: String| format!("BrandMeister: {e}");
            match (r, api.has_key()) {
                (Request::DropAll { slot }, false) => Ok(Effect::Session(Command::UnlinkSlot { slot: *slot })),
                (_, false) => Err("Add your BrandMeister API key in Setup › DMR › BrandMeister to change talkgroups without transmitting.".into()),
                (Request::Link { talkgroup, slot }, true) => {
                    api.add_static(id, ctx.bm_slot(*slot), *talkgroup).map_err(bm)?;
                    Ok(Effect::Done(format!("TG {talkgroup} linked as a static on TS{slot}")))
                }
                (Request::Unlink { talkgroup, slot }, true) => {
                    api.remove_static(id, ctx.bm_slot(*slot), *talkgroup).map_err(bm)?;
                    Ok(Effect::Done(format!("TG {talkgroup} removed from TS{slot}")))
                }
                (Request::DropAll { slot }, true) => {
                    api.drop_dynamic(id, ctx.bm_slot(*slot)).map_err(bm)?;
                    Ok(Effect::Done(format!("Dynamic talkgroups dropped on TS{slot}")))
                }
                (Request::StopCall { slot }, true) => {
                    api.drop_call(id, ctx.bm_slot(*slot)).map_err(bm)?;
                    Ok(Effect::Done(format!("Current call stopped on TS{slot}")))
                }
                (Request::Refresh, true) => Ok(Effect::Nothing),
            }
        }
        (Source::Api, Some(DmrNetwork::TGIF), r) => {
            let api = TgifApi::with_base(&apis.tgif, &ctx.tgif_token);
            let id = ctx.dmr_id;
            let e = |e: TgifError| e.to_string();
            match r {
                Request::Link { talkgroup, .. } if crate::tgif_api::PROTECTED.contains(talkgroup) => {
                    Err(format!("TGIF does not allow TG {talkgroup} as a static (TGs 9, 777, 4000, 9990 and 31000 are protected)."))
                }
                Request::Link { talkgroup, slot } => {
                    api.add(id, *slot, *talkgroup).map_err(e)?;
                    Ok(Effect::Done(format!("TG {talkgroup} linked as a static on TS{slot}")))
                }
                Request::Unlink { talkgroup, slot } => {
                    api.remove(id, *slot, *talkgroup).map_err(e)?;
                    Ok(Effect::Done(format!("TG {talkgroup} removed from TS{slot}")))
                }
                Request::DropAll { slot } => Ok(Effect::Session(Command::UnlinkSlot { slot: *slot })),
                Request::StopCall { .. } => Err("TGIF has no way to stop a call from here.".into()),
                Request::Refresh => Ok(Effect::Nothing),
            }
        }
        (Source::Options, _, r) => Ok(Effect::Session(match r {
            Request::Link { talkgroup, slot } => Command::NetworkLinkTalkgroup { talkgroup: *talkgroup, slot: *slot },
            Request::Unlink { talkgroup, slot } => Command::NetworkUnlinkTalkgroup { talkgroup: *talkgroup, slot: Some(*slot) },
            Request::DropAll { .. } => Command::NetworkUnlinkAll,
            Request::StopCall { .. } => return Err(format!("{label} has no way to stop a call from here.")),
            Request::Refresh => return Ok(Effect::Nothing),
        })),
        (Source::Keyup, _, Request::DropAll { slot }) => Ok(Effect::Session(Command::UnlinkSlot { slot: *slot })),
        (Source::Keyup, _, Request::StopCall { .. }) => Err(format!("{label} has no way to stop a call from here.")),
        (Source::Keyup, _, _) => statics_only(),
        (Source::Api, _, _) => Err(format!("{label} has no talkgroups to manage.")),
    }
}

/// The whole round for a desktop or remote request: carry it out, then
/// fetch the panel once. `session` runs a session command and captures the
/// context again afterwards; `names` fills in the talkgroup names.
pub fn handle(
    req: &Request,
    context: impl Fn() -> Context,
    mut session: impl FnMut(Command) -> Result<(), String>,
    names: impl Fn(&mut Panel),
    apis: &Apis,
) -> Result<(Panel, String), String> {
    let ctx = context();
    let message = match execute(&ctx, req, apis)? {
        Effect::Done(m) => {
            // BrandMeister takes a moment to show a change.
            if ctx.network == Some(DmrNetwork::BM) {
                std::thread::sleep(std::time::Duration::from_millis(1200));
            }
            m
        }
        Effect::Session(cmd) => {
            session(cmd)?;
            String::new()
        }
        Effect::Nothing => String::new(),
    };
    let mut p = panel(&context(), apis);
    names(&mut p);
    Ok((p, message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tgif_api::tests::serve_once;

    fn ctx(net: DmrNetwork) -> Context {
        Context {
            network: Some(net),
            label: net.label().into(),
            dmr_id: 505227701,
            duplex: false,
            unlink_tg: net.unlink_tg(),
            ..Default::default()
        }
    }

    #[test]
    fn each_network_has_its_source() {
        assert_eq!(ctx(DmrNetwork::BM).source(), Source::Api);
        assert_eq!(ctx(DmrNetwork::TGIF).source(), Source::Keyup);
        assert_eq!(Context { tgif_token: "t".into(), ..ctx(DmrNetwork::TGIF) }.source(), Source::Api);
        assert_eq!(Context { options: Some(OptionStatics::default()), ..ctx(DmrNetwork::FREEDMR) }.source(), Source::Options);
        assert_eq!(ctx(DmrNetwork::VKDMR).source(), Source::Keyup);
        assert_eq!(ctx(DmrNetwork::XLXDMR).source(), Source::None);
        assert_eq!(Context::default().source(), Source::None);
    }

    #[test]
    fn tgif_panel_follows_the_state() {
        let (base, _h) = serve_once(200, r#"{"ok":true,"device":505227701,"enabled":true,"limit":5,"supports_ts1":false,"supports_ts2":true,"memberships":[{"slot":2,"talkgroup":31665}]}"#);
        let c = Context { tgif_token: "t".into(), last_keyed: Some(LastKeyed { talkgroup: 505, slot: 2, at: "9:14 AM".into() }), ..ctx(DmrNetwork::TGIF) };
        let p = panel(&c, &Apis { bm: String::new(), tgif: base });
        assert_eq!((p.slots.clone(), p.simplex, p.limit), (vec![2], true, Some(5)));
        assert_eq!(p.rows.len(), 1);
        assert_eq!(p.rows[0].remove, Some(json!({"type":"tgUnlink","talkgroup":31665,"slot":2})));
        assert!(p.can_add && p.error.is_empty());
        assert!(p.protected.contains(&9990));
        assert!(p.last_keyed.contains("TG 505 on TS2 at 9:14 AM"));
        let drop = &p.actions[0];
        assert!(drop.transmits && !drop.confirm.is_empty());
    }

    #[test]
    fn tgif_errors_show_in_the_panel() {
        let (base, _h) = serve_once(409, r#"{"ok":false,"error":"device_not_connected"}"#);
        let p = panel(&Context { tgif_token: "t".into(), ..ctx(DmrNetwork::TGIF) }, &Apis { bm: String::new(), tgif: base });
        assert!(p.error.contains("Connect to TGIF first"));
        assert!(p.rows.is_empty() && !p.can_add);
    }

    #[test]
    fn token_for_another_hotspot_is_named() {
        let (base, _h) = serve_once(403, r#"{"ok":false,"error":"forbidden"}"#);
        let p = panel(&Context { tgif_token: "t".into(), ..ctx(DmrNetwork::TGIF) }, &Apis { bm: String::new(), tgif: base });
        assert!(p.error.contains("one DMR ID"), "{}", p.error);
    }

    #[test]
    fn tgif_protected_talkgroups_are_refused_up_front() {
        let c = Context { tgif_token: "t".into(), ..ctx(DmrNetwork::TGIF) };
        let e = execute(&c, &Request::Link { talkgroup: 9990, slot: 2 }, &Apis { bm: String::new(), tgif: "http://127.0.0.1:9".into() }).unwrap_err();
        assert!(e.contains("protected"));
    }

    #[test]
    fn tgif_add_goes_to_the_api() {
        let (base, h) = serve_once(200, r#"{"ok":true}"#);
        let c = Context { tgif_token: "t".into(), ..ctx(DmrNetwork::TGIF) };
        let r = execute(&c, &Request::Link { talkgroup: 31665, slot: 2 }, &Apis { bm: String::new(), tgif: base }).unwrap();
        assert!(matches!(r, Effect::Done(_)));
        assert_eq!(h.join().unwrap().0, "POST /static-talkgroups/505227701 HTTP/1.1");
    }

    #[test]
    fn bm_simplex_slot_is_zero_on_the_wire() {
        let (base, h) = serve_once(200, "{}");
        let c = Context { bm_key: "k".into(), ..ctx(DmrNetwork::BM) };
        execute(&c, &Request::Link { talkgroup: 91, slot: 2 }, &Apis { bm: base, tgif: String::new() }).unwrap();
        let (_, _, body) = h.join().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({"slot":0,"group":91}));
    }

    #[test]
    fn without_an_api_the_session_does_it() {
        let a = Apis::default();
        let k = ctx(DmrNetwork::VKDMR);
        assert_eq!(execute(&k, &Request::DropAll { slot: 2 }, &a).unwrap(), Effect::Session(Command::UnlinkSlot { slot: 2 }));
        assert!(execute(&k, &Request::Link { talkgroup: 505, slot: 2 }, &a).unwrap_err().contains("key-up"));
        assert!(execute(&k, &Request::DropAll { slot: 1 }, &a).unwrap_err().contains("simplex"));
        let o = Context { options: Some(OptionStatics { ts1: vec![], ts2: vec![505], live: true }), duplex: true, ..ctx(DmrNetwork::FREEDMR) };
        assert_eq!(
            execute(&o, &Request::Link { talkgroup: 3100, slot: 1 }, &a).unwrap(),
            Effect::Session(Command::NetworkLinkTalkgroup { talkgroup: 3100, slot: 1 })
        );
        let p = panel(&o, &a);
        assert_eq!(p.rows.len(), 1);
        assert!(!p.actions[0].transmits);
        // BrandMeister without a key: Disconnect all falls back to a short call.
        let b = ctx(DmrNetwork::BM);
        assert_eq!(execute(&b, &Request::DropAll { slot: 2 }, &a).unwrap(), Effect::Session(Command::UnlinkSlot { slot: 2 }));
    }

    #[test]
    fn requests_read_from_json() {
        assert_eq!(Request::from_json(&json!({"type":"tgLink","talkgroup":91,"slot":2})).unwrap(), Request::Link { talkgroup: 91, slot: 2 });
        assert!(Request::from_json(&json!({"type":"tgLink","talkgroup":0,"slot":2})).is_err());
        assert!(Request::from_json(&json!({"type":"tgDropAll","slot":0})).is_err());
        assert!(!Request::Refresh.changes());
    }
}
