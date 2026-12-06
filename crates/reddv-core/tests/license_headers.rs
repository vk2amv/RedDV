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

//! CPAL-1.0 housekeeping: every source file carries the
//! Exhibit A notice, and RedDV itself shows the Exhibit B attribution where
//! forks must keep showing it.

use std::fs;
use std::path::{Path, PathBuf};

const EXTENSIONS: &[&str] = &["rs", "js", "css", "html", "py", "sh", "toml"];
const PHRASE: &str = "Based on RedDV by Lindsay Harvey VK2AMV";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !(name.starts_with('.') || name == "target" || name == "gen" || name == "node_modules") {
                walk(&p, out);
            }
        } else if p.extension().is_some_and(|x| EXTENSIONS.contains(&x.to_string_lossy().as_ref())) {
            out.push(p);
        }
    }
}

#[test]
fn every_source_file_carries_the_cpal_notice() {
    let r = root();
    let mut files = vec![r.join("Cargo.toml")];
    for d in ["crates", "ui", "tools"] {
        walk(&r.join(d), &mut files);
    }
    assert!(files.len() > 50, "found only {} files under {}", files.len(), r.display());
    let missing: Vec<String> = files
        .iter()
        .filter(|f| {
            let s = fs::read_to_string(f).unwrap_or_default();
            let head: String = s.lines().take(40).collect::<Vec<_>>().join("\n");
            !(head.contains("SPDX-License-Identifier: CPAL-1.0")
                && head.contains("The Original Code is RedDV")
                && head.contains("Lindsay Harvey VK2AMV"))
        })
        .map(|f| f.strip_prefix(&r).unwrap_or(f).display().to_string())
        .collect();
    assert!(missing.is_empty(), "add the CPAL Exhibit A header (copy it from any other file) to: {missing:?}");
}

#[test]
fn licence_and_attribution_are_in_place() {
    let r = root();
    let lic = fs::read_to_string(r.join("LICENSE")).expect("LICENSE at the repository root");
    assert!(lic.starts_with("Common Public Attribution License Version 1.0 (CPAL)"));
    assert!(lic.contains("Attribution Copyright Notice: Copyright (c) 2026 Lindsay Harvey VK2AMV"));
    assert!(lic.contains(&format!("Attribution Phrase (not exceeding 10 words): {PHRASE}")));
    assert!(lic.contains("Attribution URL: https://reddv.harveylabs.net"));
    // Where RedDV shows its copyright (the main window's status bar and
    // About, the Data manager and the browser console), with the note telling
    // a fork to show the full credit there. The phrase itself is for forks.
    for f in ["ui/index.html", "ui/data.html", "crates/reddv-web/assets/console.html"] {
        let s = fs::read_to_string(r.join(f)).unwrap();
        assert!(s.contains("© 2026 Lindsay Harvey VK2AMV") && s.contains("https://reddv.harveylabs.net"), "{f} lost the copyright");
        assert!(s.contains("A fork or other copy must show the full"), "{f} lost the note for forks");
    }
}
