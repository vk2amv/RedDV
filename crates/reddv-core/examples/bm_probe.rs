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

//! BrandMeister API probe for the configured hotspot. Never transmits.
//! Usage: bm_probe DATA_DIR [profile | add SLOT TG | remove SLOT TG | drop SLOT]
//! The API key and hotspot ID come from settings.db in DATA_DIR.
use reddv_core::bm_api::BmApi;
use reddv_core::session::DataStore;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = a.get(1).expect("data dir");
    let cfg = DataStore::new(dir, None).load_config();
    let api = BmApi::new(Some(cfg.bm_api_key.clone()));
    let id = cfg.dmr_id as u64;
    let n = |i: usize| a.get(i).and_then(|s| s.parse::<u32>().ok()).expect("number");
    let r = match a.get(2).map(String::as_str).unwrap_or("profile") {
        "profile" => Ok(()),
        "add" => api.add_static(id, n(3) as u8, n(4)),
        "remove" => api.remove_static(id, n(3) as u8, n(4)),
        "drop" => api.drop_dynamic(id, n(3) as u8),
        other => Err(format!("unknown action {other}")),
    };
    println!("action: {r:?}");
    match api.device(id) {
        Ok(d) => println!("device: {} {} status={} master={:?} default slot {}", d.callsign, d.hardware, d.status_text, d.last_known_master, d.default_slot()),
        Err(e) => println!("device: {e}"),
    }
    match api.profile(id) {
        Ok(p) => println!("profile: {p:?}"),
        Err(e) => println!("profile: {e}"),
    }
}
