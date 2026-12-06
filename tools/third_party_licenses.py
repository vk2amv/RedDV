#!/usr/bin/env python3
# SPDX-License-Identifier: CPAL-1.0
# Copyright (c) 2026 Lindsay Harvey VK2AMV
#
# The contents of this file are subject to the Common Public Attribution
# License Version 1.0 (the "License"); you may not use this file except in
# compliance with the License. You may obtain a copy of the License at
# https://opensource.org/license/cpal-1-0 or in the LICENSE file distributed
# with RedDV. The License is based on the Mozilla Public License Version 1.1
# but Sections 14 and 15 have been added to cover use of software over a
# computer network and provide for limited attribution for the Original
# Developer. In addition, Exhibit A has been modified to be consistent with
# Exhibit B.
#
# Software distributed under the License is distributed on an "AS IS" basis,
# WITHOUT WARRANTY OF ANY KIND, either express or implied. See the License
# for the specific language governing rights and limitations under the
# License.
#
# The Original Code is RedDV. The Original Developer is the Initial
# Developer. The Initial Developer of the Original Code is Lindsay Harvey
# VK2AMV. All portions of the code written by Lindsay Harvey VK2AMV are
# Copyright (c) 2026. All Rights Reserved.
# Contributor(s): none.
#
# Attribution (Exhibit B): Based on RedDV by Lindsay Harvey VK2AMV,
# https://reddv.harveylabs.net. It must be shown as the License requires.

"""Write THIRD-PARTY-LICENSES.txt for a RedDV release.

Walks the dependency graph Cargo resolves for the target (normal dependencies
of reddv-app, which is what ends up in reddv.exe) and copies each crate's
licence, copyright and notice files.

Usage: tools/third_party_licenses.py OUT_FILE [TARGET]
       TARGET defaults to x86_64-pc-windows-gnu.
"""
import json
import pathlib
import subprocess
import sys

LICENSE_NAMES = ("license", "licence", "copying", "notice", "copyright", "authors")

# Files shipped beside reddv.exe that do not come from Cargo.
EXTRA = """\
================================================================================
WebView2Loader.dll
Microsoft Edge WebView2 SDK loader, redistributed under the Microsoft WebView2
SDK licence: https://www.nuget.org/packages/Microsoft.Web.WebView2/ (License).
Copyright (C) Microsoft Corporation.
"""


def main():
    out = pathlib.Path(sys.argv[1])
    target = sys.argv[2] if len(sys.argv) > 2 else "x86_64-pc-windows-gnu"
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]
        )
    )
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    members = set(meta["workspace_members"])
    root = next(i for i in members if pkgs[i]["name"] == "reddv-app")

    seen, stack = set(), [root]
    while stack:
        nid = stack.pop()
        if nid in seen:
            continue
        seen.add(nid)
        for d in nodes[nid]["deps"]:
            # Normal dependencies only: build scripts and dev tools are not shipped.
            if any(k["kind"] is None for k in d["dep_kinds"]):
                stack.append(d["pkg"])

    third = sorted((pkgs[i] for i in seen if i not in members), key=lambda p: (p["name"], p["version"]))
    parts = [
        "RedDV third-party licences\n",
        "RedDV includes the open-source components listed below. Each is used under\n"
        "its own licence, reproduced here as its authors ship it. RedDV's own code\n"
        "is not covered by these licences: it is licensed under the Common Public\n"
        "Attribution License 1.0 (CPAL-1.0), in the LICENSE file.\n\n",
        "Summary\n-------\n",
    ]
    for p in third:
        parts.append(f"{p['name']} {p['version']}: {p.get('license') or 'see licence text'}\n")
    parts.append("\n")
    missing = []
    for p in third:
        d = pathlib.Path(p["manifest_path"]).parent
        files = sorted(f for f in d.iterdir() if f.is_file() and f.name.lower().startswith(LICENSE_NAMES))
        parts.append("=" * 80 + "\n")
        parts.append(f"{p['name']} {p['version']}\n")
        parts.append(f"Licence: {p.get('license') or '(see text)'}\n")
        if p.get("repository"):
            parts.append(f"Source: {p['repository']}\n")
        if not files:
            missing.append(p["name"])
            parts.append("(No licence file in the published crate; the licence named above applies.)\n")
        for f in files:
            parts.append(f"\n--- {f.name} ---\n")
            parts.append(f.read_text(encoding="utf-8", errors="replace").rstrip() + "\n")
        parts.append("\n")
    parts.append(EXTRA)
    out.write_text("".join(parts), encoding="utf-8")
    print(f"{out}: {len(third)} crates, {out.stat().st_size // 1024} KB; no licence file: {', '.join(missing) or 'none'}")


if __name__ == "__main__":
    main()
