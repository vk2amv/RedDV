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

"""Check that every commit author in a pull request has agreed to the CLA.

    tools/check_cla.py BASE [HEAD]

BASE is the branch the pull request goes into (for example origin/master);
HEAD defaults to HEAD. Each commit's author name and email are matched
(ignoring case) against the "Commit identities" column of CLA-SIGNATURES.md
as it stands at HEAD, so a first-time contributor's own signing commit counts.
Exits 1 and names the authors who have not signed.

This is a convenience, not proof: git author names can be set to anything.
Before merging, check that the signing commit really comes from the person
who opened the pull request. Co-authored-by trailers (for example an AI
assistant) are not checked; under section 6.2 of the CLA the commit author
answers for the whole commit.
"""

import pathlib
import subprocess
import sys


def identities(text):
    """Every commit identity listed in the Owner and Contributors tables."""
    found = set()
    for line in text.splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) < 3 or set(cells[0]) <= set("-: ") or cells[0] in ("Name", "Full name"):
            continue
        for ident in cells[2].split(","):
            ident = ident.strip().strip("`").strip("<>").lower()
            if ident:
                found.add(ident)
    return found


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    base, head = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "HEAD"
    root = pathlib.Path(__file__).resolve().parent.parent
    sigs = subprocess.run(
        ["git", "show", f"{head}:CLA-SIGNATURES.md"], cwd=root, capture_output=True, text=True
    )
    if sigs.returncode != 0:
        sys.exit("CLA-SIGNATURES.md not found at " + head)
    signed = identities(sigs.stdout)
    log = subprocess.run(
        ["git", "log", "--format=%H%x09%an%x09%ae", f"{base}..{head}"],
        cwd=root, capture_output=True, text=True, check=True,
    ).stdout
    missing = {}
    count = 0
    for line in log.splitlines():
        sha, name, email = line.split("\t")
        count += 1
        if name.lower() not in signed and email.lower() not in signed:
            missing.setdefault(f"{name} <{email}>", []).append(sha[:9])
    if missing:
        print("These commit authors have not agreed to the RedDV CLA (see CLA.md, section 12):")
        for who, shas in sorted(missing.items()):
            print(f"  {who}: {', '.join(shas)}")
        sys.exit(1)
    print(f"CLA check passed: {count} commit(s), every author has signed.")


if __name__ == "__main__":
    main()
