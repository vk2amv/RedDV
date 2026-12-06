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

# Build the RedDV Debian package for the distribution this runs on, into dist/.
#
#   packaging/build-deb.sh VERSION
#
# VERSION is the Debian package version, e.g. 0.1.0-1~deb13 (the tooling's
# package-version.sh --dist <codename>). Run it inside that distribution, after
#   cargo build --release -p reddv-app --features tauri/custom-protocol
# so that target/release/reddv exists (REDDV_BIN overrides the path). Needs
# dpkg-dev (dpkg-shlibdeps), binutils (strip), python3 and cargo (for the
# third-party licence list). SOURCE_DATE_EPOCH (default: the last commit's
# time) dates every file, so rebuilding the same commit gives the same package.
set -euo pipefail

VERSION=${1:?usage: packaging/build-deb.sh VERSION}
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
: "${SOURCE_DATE_EPOCH:=$(git log -1 --format=%ct)}"
export SOURCE_DATE_EPOCH
bin=${REDDV_BIN:-target/release/reddv}
[ -x "$bin" ] || { echo "build-deb.sh: $bin is missing; run cargo build --release -p reddv-app --features tauri/custom-protocol first" >&2; exit 1; }

upstream=${VERSION%-*}                       # 0.1.0 from 0.1.0-1~deb13
date=$(LC_ALL=C date -u -d "@$SOURCE_DATE_EPOCH" '+%-d %b %Y')
arch=$(dpkg --print-architecture)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pkg=$work/reddv
doc=$pkg/usr/share/doc/reddv

install -d -m 0755 "$pkg/DEBIAN" "$pkg/opt/reddv/voice" "$pkg/opt/reddv/plugins" "$pkg/usr/bin" \
    "$pkg/usr/share/applications" "$doc"
install -m 0755 "$bin" "$pkg/opt/reddv/reddv"
strip --strip-unneeded "$pkg/opt/reddv/reddv"
install -m 0644 assets/voice/en_gb.pcm assets/voice/en_gb.ambe assets/voice/en_GB.indx assets/voice/README.md \
    "$pkg/opt/reddv/voice/"
install -m 0755 packaging/debian/usr/bin/reddv "$pkg/usr/bin/reddv"
install -m 0644 packaging/debian/usr/share/applications/*.desktop "$pkg/usr/share/applications/"
for icon in 32x32:32x32.png 128x128:128x128.png 256x256:128x128@2x.png; do
    size=${icon%%:*}
    install -d -m 0755 "$pkg/usr/share/icons/hicolor/$size/apps"
    install -m 0644 "crates/reddv-app/icons/${icon#*:}" "$pkg/usr/share/icons/hicolor/$size/apps/reddv.png"
done
sed -e "s/{VERSION}/$upstream/" -e "s/{DATE}/$date/" packaging/debian/README.txt > "$doc/README.txt"
install -m 0644 LICENSE "$doc/copyright"
python3 tools/third_party_licenses.py "$doc/THIRD-PARTY-LICENSES.txt" "$(rustc -vV | sed -n 's/^host: //p')"
chmod 0644 "$doc"/*

# Runtime dependencies of the binary on this distribution
install -d "$work/debian"
printf 'Source: reddv\n\nPackage: reddv\nArchitecture: any\n' > "$work/debian/control"
depends=$(cd "$work" && dpkg-shlibdeps -O -e reddv/opt/reddv/reddv 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
[ -n "$depends" ] || { echo "build-deb.sh: dpkg-shlibdeps found no dependencies" >&2; exit 1; }
size=$(du -sk --apparent-size --exclude=DEBIAN "$pkg" | cut -f1)
sed -e "s/{VERSION}/$VERSION/" -e "s/{INSTALLED_SIZE}/$size/" -e "s/{DEPENDS}/$depends/" \
    -e "s/^Architecture: .*/Architecture: $arch/" packaging/debian/DEBIAN/control > "$pkg/DEBIAN/control"

find "$pkg" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
mkdir -p dist
out=dist/reddv_${VERSION}_${arch}.deb
dpkg-deb --root-owner-group -Zxz --build "$pkg" "$out" > /dev/null
echo "$out"
dpkg-deb -f "$out" Package Version Architecture Depends
