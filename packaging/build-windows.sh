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

# Assemble the Windows release files from a finished cross-build, into dist/.
#
#   packaging/build-windows.sh VERSION
#
# VERSION is the release version, e.g. 0.1.0 or 0.1.0-rc1. Run it after
#   (cd crates/reddv-app && cargo tauri build --target x86_64-pc-windows-gnu --bundles nsis)
# which builds reddv.exe, WebView2Loader.dll and the NSIS installer. Writes
#   dist/RedDV-VERSION-windows-x64.zip         the portable zip
#   dist/RedDV-VERSION-windows-x64-setup.exe   the installer
# Set NO_INSTALLER=1 to make only the zip. Needs python3 and cargo (for the
# third-party licence list). SOURCE_DATE_EPOCH (default: the last commit's
# time) dates the zip entries.
set -euo pipefail

VERSION=${1:?usage: packaging/build-windows.sh VERSION}
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
: "${SOURCE_DATE_EPOCH:=$(git log -1 --format=%ct)}"
export SOURCE_DATE_EPOCH
rel=${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-gnu/release
for f in "$rel/reddv.exe" "$rel/WebView2Loader.dll"; do
    [ -f "$f" ] || { echo "build-windows.sh: $f is missing; build first" >&2; exit 1; }
done
name=RedDV-$VERSION-windows-x64
date=$(LC_ALL=C date -u -d "@$SOURCE_DATE_EPOCH" '+%-d %b %Y')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 tools/third_party_licenses.py "$work/THIRD-PARTY-LICENSES.txt" x86_64-pc-windows-gnu > /dev/null
mkdir -p dist
python3 - "$VERSION" "$date" "$rel" "$work/THIRD-PARTY-LICENSES.txt" "dist/$name.zip" <<'PY'
import os, sys, zipfile
version, date, rel, licences, out = sys.argv[1:]
stamp = max(int(os.environ['SOURCE_DATE_EPOCH']), 315532800)   # zip cannot go before 1980
import time
when = time.gmtime(stamp)[:6]

def crlf(text):
    return text.replace('\r\n', '\n').replace('\n', '\r\n').encode('utf-8')

def add(z, arcname, data, executable=False):
    info = zipfile.ZipInfo('RedDV/' + arcname, when)
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = (0o755 if executable else 0o644) << 16
    z.writestr(info, data)

readme = open('packaging/windows/README.txt', encoding='utf-8').read()
readme = readme.replace('{VERSION}', version).replace('{DATE}', date)
with zipfile.ZipFile(out, 'w') as z:
    add(z, 'reddv.exe', open(os.path.join(rel, 'reddv.exe'), 'rb').read(), True)
    add(z, 'WebView2Loader.dll', open(os.path.join(rel, 'WebView2Loader.dll'), 'rb').read())
    add(z, 'README.txt', crlf(readme))
    add(z, 'Data manager.cmd', crlf(open('packaging/windows/Data manager.cmd', encoding='utf-8').read()))
    add(z, 'LICENSE.txt', crlf(open('LICENSE', encoding='utf-8').read()))
    add(z, 'THIRD-PARTY-LICENSES.txt', crlf(open(licences, encoding='utf-8').read()))
    for f in ('en_gb.pcm', 'en_gb.ambe', 'en_GB.indx', 'README.md'):
        add(z, 'voice/' + f, open('assets/voice/' + f, 'rb').read())
    info = zipfile.ZipInfo('RedDV/plugins/', when)
    info.external_attr = (0o40755 << 16) | 0x10
    z.writestr(info, b'')
print(out)
PY

if [ "${NO_INSTALLER:-0}" != 1 ]; then
    setup=$(find "$rel/bundle/nsis" -maxdepth 1 -name '*-setup.exe' 2>/dev/null | head -n 1 || true)
    [ -n "$setup" ] || { echo "build-windows.sh: no NSIS installer in $rel/bundle/nsis" >&2; exit 1; }
    cp "$setup" "dist/$name-setup.exe"
    echo "dist/$name-setup.exe"
fi
