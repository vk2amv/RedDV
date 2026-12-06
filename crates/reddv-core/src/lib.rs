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

//! RedDV core: session state, settings and protocol codecs, independent of
//! any user interface. See `docs/ARCHITECTURE.md`.

pub mod denoise;
pub mod level;
pub mod lists;
pub mod lists_db;
/// The User-Agent on every HTTP request RedDV makes: the version and the
/// website, so a list or API operator can find out who we are.
pub const USER_AGENT: &str = concat!("RedDV/", env!("CARGO_PKG_VERSION"), " (+https://reddv.harveylabs.net)");

pub mod ambe;
pub mod analog_link;
pub mod announce;
pub mod aprs;
pub mod asl;
pub mod ber;
pub mod bm_api;
pub mod calllog;
pub mod catalog;
pub mod config;
pub mod dmr;
pub mod dmr_coding;
pub mod dstar;
pub mod homebrew;
pub mod hosts;
pub mod iax2;
pub mod imbe_fec;
pub mod m17;
pub mod model;
pub mod net;
pub mod nxdn;
pub mod p25;
pub mod plugin;
pub mod prefix;
pub mod radioid;
pub mod reflector;
pub mod reflist;
pub mod reflector_link;
pub mod serial;
pub mod remote_store;
pub mod security;
pub mod session;
pub mod settings_db;
pub mod selfbuild;
pub mod sim;
pub mod talkgroups;
pub mod tgif_api;
pub mod transport;
pub mod update;
pub mod urf;
pub mod user_settings;
pub mod vafm;
pub mod vex;
pub mod ysf;

pub use config::Config;
pub use session::{Command, DataStore, Session, Snapshot};
