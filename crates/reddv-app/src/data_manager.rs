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

//! The Data manager window: browse, search, delete and
//! export the call log; browse the downloaded lists and add, edit or hide
//! entries of your own; view and edit raw settings; export and import
//! settings. Opened from the Menu, or on its own with `reddv --data`.

use crate::Shared;
use reddv_core::calllog::{CallEntry, Filter};
use reddv_core::hosts::{self, OwnEntry};
use reddv_core::session::SaveOutcome;
use reddv_core::settings_db::SettingsExport;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

pub const LABEL: &str = "data";

/// Show the Data manager, opening it if needed.
pub fn open_window(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    tauri::WebviewWindowBuilder::new(app, LABEL, tauri::WebviewUrl::App("data.html".into()))
        .title("RedDV Data manager")
        .inner_size(1120.0, 760.0)
        .min_inner_size(840.0, 560.0)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Async: on Windows a window built inside a synchronous command deadlocks
/// WebView2 and stays white (Tauri's documented limitation).
#[tauri::command(async)]
pub fn open_data_manager(app: AppHandle) -> Result<(), String> {
    open_window(&app)
}

// ------------------------------------------------------------- call log

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallsPage {
    rows: Vec<CallEntry>,
    total: usize,
}

#[tauri::command]
pub fn dm_calls(state: State<'_, Shared>, filter: Filter, offset: usize, limit: usize) -> CallsPage {
    let s = state.session.lock().unwrap();
    let log = s.call_log();
    CallsPage { rows: log.query(&filter, offset, limit.clamp(1, 2_000)), total: log.count_matching(&filter) }
}

#[tauri::command]
pub fn dm_delete_calls(state: State<'_, Shared>, ids: Vec<i64>) -> Result<usize, String> {
    state.session.lock().unwrap().call_log().delete(&ids)
}

/// `format`: `csv` or `adif`. `which`: `all` (everything in the filter),
/// `likely` (likely contacts in the filter) or `selected` (`ids`).
/// Returns where the file was saved, or nothing if the operator cancelled.
#[tauri::command]
pub async fn dm_export_calls(
    app: AppHandle,
    state: State<'_, Shared>,
    filter: Filter,
    format: String,
    which: String,
    ids: Vec<i64>,
) -> Result<Option<String>, String> {
    let (rows, call, freq) = {
        let s = state.session.lock().unwrap();
        let log = s.call_log();
        let mut rows = if which == "selected" { log.by_ids(&ids) } else { log.all_matching(&filter) };
        if which == "likely" {
            rows = log.likely_contacts(&rows);
        }
        let cfg = s.saved_config();
        (rows, cfg.my_call.trim().to_owned(), cfg.frequency_hz())
    };
    if rows.is_empty() {
        return Err(match which.as_str() {
            "likely" => "No likely contacts in this view: heard calls count when you transmitted on the same path within 10 minutes.".into(),
            "selected" => "Tick the calls to export first.".into(),
            _ => "No calls in this view.".into(),
        });
    }
    let adif = format == "adif";
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M");
    let (ext, label) = if adif { ("adi", "ADIF") } else { ("csv", "CSV") };
    let Some(path) = app
        .dialog()
        .file()
        .add_filter(label, &[ext])
        .set_file_name(format!("reddv-calls-{stamp}.{ext}"))
        .set_title("Export calls")
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let text = if adif {
        reddv_core::calllog::to_adif(&rows, &call, freq, env!("CARGO_PKG_VERSION"))
    } else {
        reddv_core::calllog::to_csv(&rows)
    };
    let records = if adif { rows.iter().filter(|c| c.direction == "rx").count() } else { rows.len() };
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(format!("{records} call{} saved to {}", if records == 1 { "" } else { "s" }, path.display())))
}

// ------------------------------------------------------------------ lists

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRow {
    #[serde(flatten)]
    info: hosts::ListInfo,
    /// Downloaded entries.
    rows: usize,
    /// Your own entries and hidden ones.
    own: usize,
    /// Unix seconds of the last download.
    fetched_at: Option<i64>,
}

#[tauri::command]
pub fn dm_lists(state: State<'_, Shared>) -> Vec<ListRow> {
    let settings = state.session.lock().unwrap().store().settings_path();
    let db = reddv_core::lists_db::ListsDb::open(&state.data_dir).ok();
    let own = hosts::own_entries(&settings, None);
    hosts::LISTS
        .iter()
        .map(|i| ListRow {
            info: *i,
            rows: db.as_ref().map(|d| hosts::downloaded(d, i.file).len()).unwrap_or(0),
            own: own.iter().filter(|o| o.list == i.file).count(),
            fetched_at: db.as_ref().and_then(|d| d.fetched_at(hosts::stored_as(i.file))),
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryRow {
    name: String,
    host: String,
    port: Option<u16>,
    password: Option<String>,
    modules: String,
    /// One of yours (added, or replacing a downloaded entry).
    own: bool,
    /// A downloaded entry you replaced with your own.
    replaces: bool,
    /// A downloaded entry you hid.
    hidden: bool,
}

#[tauri::command]
pub fn dm_list_entries(state: State<'_, Shared>, list: String) -> Vec<EntryRow> {
    let settings = state.session.lock().unwrap().store().settings_path();
    let downloaded = reddv_core::lists_db::ListsDb::open(&state.data_dir).map(|d| hosts::downloaded(&d, &list)).unwrap_or_default();
    let own = hosts::own_entries(&settings, Some(&list));
    let mut out: Vec<EntryRow> = downloaded
        .into_iter()
        .map(|h| {
            let mine = own.iter().find(|o| o.name.eq_ignore_ascii_case(&h.name));
            match mine {
                Some(o) if !o.hidden => EntryRow {
                    name: o.name.clone(),
                    host: o.host.clone(),
                    port: o.port,
                    password: o.password.clone(),
                    modules: o.modules.clone(),
                    own: true,
                    replaces: true,
                    hidden: false,
                },
                _ => EntryRow {
                    hidden: mine.is_some(),
                    name: h.name,
                    host: h.host,
                    port: h.port,
                    password: h.password,
                    modules: h.modules,
                    own: false,
                    replaces: false,
                },
            }
        })
        .collect();
    let added: Vec<&OwnEntry> = own.iter().filter(|o| !o.hidden && !out.iter().any(|r| r.name.eq_ignore_ascii_case(&o.name))).collect();
    for o in added {
        out.push(EntryRow {
            name: o.name.clone(),
            host: o.host.clone(),
            port: o.port,
            password: o.password.clone(),
            modules: o.modules.clone(),
            own: true,
            replaces: false,
            hidden: false,
        });
    }
    out
}

/// Add or change one of your entries, or (with `hidden`) hide a downloaded one.
#[tauri::command]
pub fn dm_save_entry(state: State<'_, Shared>, entry: OwnEntry) -> Result<(), String> {
    let mut s = state.session.lock().unwrap();
    hosts::save_own(&s.store().settings_path(), &entry)?;
    s.reload_lists();
    Ok(())
}

/// Remove one of your entries, or show a hidden downloaded one again.
#[tauri::command]
pub fn dm_delete_entry(state: State<'_, Shared>, list: String, name: String) -> Result<(), String> {
    let mut s = state.session.lock().unwrap();
    hosts::delete_own(&s.store().settings_path(), &list, &name)?;
    s.reload_lists();
    Ok(())
}

// --------------------------------------------------------------- settings

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsRows {
    /// Setup's settings as saved: key and JSON value.
    config: Vec<(String, String)>,
    /// The operator's selections (read only here).
    state: Vec<(String, String)>,
    path: String,
}

fn rows_of<T: Serialize>(v: &T) -> Vec<(String, String)> {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::Object(m)) => {
            let mut r: Vec<(String, String)> = m.into_iter().map(|(k, v)| (k, v.to_string())).collect();
            r.sort();
            r
        }
        _ => Vec::new(),
    }
}

#[tauri::command]
pub fn dm_settings(state: State<'_, Shared>) -> SettingsRows {
    let s = state.session.lock().unwrap();
    SettingsRows { config: rows_of(&s.saved_config()), state: rows_of(s.user()), path: s.store().settings_path().display().to_string() }
}

/// Change one Setup setting, checked the way Setup's Save checks it.
#[tauri::command]
pub fn dm_set_setting(app: AppHandle, state: State<'_, Shared>, key: String, value: String) -> Result<SaveOutcome, String> {
    let v: serde_json::Value = serde_json::from_str(&value).map_err(|_| "Not a valid value: text needs \"quotes\"; numbers and true/false do not.".to_string())?;
    let mut s = state.session.lock().unwrap();
    let mut cfg = serde_json::to_value(s.saved_config()).map_err(|e| e.to_string())?;
    let obj = cfg.as_object_mut().ok_or("settings")?;
    if !obj.contains_key(&key) {
        return Err(format!("{key} is not a setting."));
    }
    obj.insert(key.clone(), v);
    let cfg = serde_json::from_value(cfg).map_err(|e| format!("{key}: {e}"))?;
    let out = s.save_config(cfg);
    drop(s);
    if out.saved {
        crate::settings_saved(&app, &state);
    }
    Ok(out)
}

#[tauri::command]
pub async fn dm_export_settings(app: AppHandle, state: State<'_, Shared>) -> Result<Option<String>, String> {
    let export = {
        let s = state.session.lock().unwrap();
        SettingsExport::new(s.saved_config(), s.user().clone(), hosts::own_entries(&s.store().settings_path(), None))
    };
    let stamp = chrono::Local::now().format("%Y%m%d");
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("RedDV settings", &["json"])
        .set_file_name(format!("reddv-settings-{stamp}.json"))
        .set_title("Export settings")
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, export.to_json()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(format!("Settings saved to {}. The file holds your passwords and BM API key: keep it private.", path.display())))
}

#[tauri::command]
pub async fn dm_import_settings(app: AppHandle, state: State<'_, Shared>) -> Result<Option<String>, String> {
    let Some(path) = app.dialog().file().add_filter("RedDV settings", &["json"]).set_title("Import settings").blocking_pick_file() else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let import = SettingsExport::from_json(&text)?;
    let mut s = state.session.lock().unwrap();
    let out = s.save_config(import.config);
    if !out.saved {
        return Err(format!("Not imported: {}", out.errors.join(" ")));
    }
    s.replace_user(import.state);
    let settings = s.store().settings_path();
    for e in hosts::own_entries(&settings, None) {
        let _ = hosts::delete_own(&settings, &e.list, &e.name);
    }
    let mut skipped = 0;
    for e in &import.hosts {
        if hosts::save_own(&settings, e).is_err() {
            skipped += 1;
        }
    }
    s.reload_lists();
    drop(s);
    crate::settings_saved(&app, &state);
    let mut msg = format!("Settings imported from {}.", path.display());
    if !out.reconnect.is_empty() {
        msg += &format!(" {} take effect when you reconnect.", out.reconnect.join(", "));
    }
    if skipped > 0 {
        msg += &format!(" {skipped} list entries could not be read.");
    }
    Ok(Some(msg))
}
