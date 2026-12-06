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

//! Run the Update batch from the command line.
//! `cargo run -p reddv-core --example update_run -- DATA_DIR [CACHE_DIR] [group…]`
//! Without CACHE_DIR (or with `-`) it downloads online. `REDDV_CALLSIGN` is the
//! callsign sent to the RedDV list service.
use reddv_core::update::{run, Group, UpdateSource};

fn main() {
    let mut args = std::env::args().skip(1);
    let data = args.next().expect("DATA_DIR");
    let source = match args.next().as_deref() {
        None | Some("-") => UpdateSource::Online,
        Some(c) => UpdateSource::Cache(c.into()),
    };
    let wanted: Vec<String> = args.collect();
    let groups: Vec<Group> = Group::ALL
        .into_iter()
        .filter(|g| wanted.is_empty() || wanted.iter().any(|w| format!("{g:?}").eq_ignore_ascii_case(w)))
        .collect();
    let call = std::env::var("REDDV_CALLSIGN").unwrap_or_default();
    let p = run(&groups, &source, std::path::Path::new(&data), &call, |_| {});
    for r in &p.rows {
        println!("{:<24} {:?}", r.file, r.status);
    }
    println!("{} ({})", p.summary, p.source);
}
