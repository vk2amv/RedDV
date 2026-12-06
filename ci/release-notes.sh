#!/bin/bash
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

# The release notes for a version (Forgejo and GitHub releases).
#
#   ci/release-notes.sh VERSION > notes.md     e.g. 0.2.0 or 0.2.0-rc1
#
# The file names are as the releases show them: "~" in a Debian version
# becomes "." (reddv_0.2.0-1.deb13_amd64.deb).
set -euo pipefail
cd "$(dirname "$0")/.."
v=${1:?usage: ci/release-notes.sh VERSION}
deb=${v/-/.}-1   # 0.2.0-rc1 -> 0.2.0.rc1-1 (0.2.0~rc1-1 renamed)

dists=
while read -r dist suffix _; do
    case $dist in '#'* | '') continue ;; esac
    s=${suffix#\~}
    case $s in
        deb*) name="Debian ${s#deb}" ;;
        ubuntu*) name="Ubuntu ${s#ubuntu}" ;;
        *) name=$dist ;;
    esac
    dists+="| $name | \`reddv_${deb}.${s}_amd64.deb\` |"$'\n'
done < ci/build-images.txt

cat << EOF
RedDV $v.

**Windows:** \`RedDV-$v-windows-x64-setup.exe\` installs RedDV for every user of the PC (it needs administrator rights). \`RedDV-$v-windows-x64.zip\` is the portable version: unzip it anywhere and run \`reddv.exe\`. Neither is code-signed yet, so Windows SmartScreen may warn about an unknown publisher: choose *More info*, then *Run anyway*.

**Linux:** the package for your distribution. Install it with \`sudo apt install ./reddv_<version>_amd64.deb\`.

| Distribution | Package |
| --- | --- |
$dists
\`SHA256SUMS\` lists every file's checksum. User guide: https://reddv.harveylabs.net/guide/
EOF
