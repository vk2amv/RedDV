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

# The release builds, the same on Forgejo and GitHub, so both make the same
# files from the same commit. Writes into dist/.
#
#   ci/build.sh test                    cargo test (the whole workspace)
#   ci/build.sh deb DEB_VERSION         dist/reddv_DEB_VERSION_amd64.deb, for the
#                                       distribution this runs on
#   ci/build.sh windows VERSION         dist/RedDV-VERSION-windows-x64.zip and
#                                       dist/RedDV-VERSION-windows-x64-setup.exe
#
# DEB_VERSION and VERSION come from ci/version.sh (and on Forgejo the tooling's
# package-version.sh). Needs the toolchain in rust-toolchain.toml, and for
# windows the x86_64-pc-windows-gnu target, mingw-w64, nsis and tauri-cli.
# REDDV_LISTS_TOKEN is compiled in when set.
#
# Reproducible: SOURCE_DATE_EPOCH (default: the last commit's time) dates every
# packed file, and the paths of the checkout and of CARGO_HOME are remapped, so
# the output doesn't depend on where the build runs.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD

: "${SOURCE_DATE_EPOCH:=$(git log -1 --format=%ct)}"
export SOURCE_DATE_EPOCH
export CARGO_INCREMENTAL=0
cargo_home=${CARGO_HOME:-$HOME/.cargo}
export RUSTFLAGS="--remap-path-prefix=$root=. --remap-path-prefix=$cargo_home=/cargo"
# The same for C code compiled by build scripts (Opus and others)
export CFLAGS="-ffile-prefix-map=$root=. -ffile-prefix-map=$cargo_home=/cargo"
export CXXFLAGS=$CFLAGS

stamp() {   # stamp FILE...: date files to SOURCE_DATE_EPOCH
    touch -h -d "@$SOURCE_DATE_EPOCH" "$@"
}

case ${1:-} in
    test)
        cargo test --locked --workspace
        ;;
    deb)
        version=${2:?usage: ci/build.sh deb DEB_VERSION}
        # tauri/custom-protocol makes it a production build, as `tauri build` does
        # for Windows (without it Tauri builds a development app)
        cargo build --locked --release -p reddv-app --features tauri/custom-protocol
        packaging/build-deb.sh "$version"
        ;;
    windows)
        version=${2:?usage: ci/build.sh windows VERSION}
        target=x86_64-pc-windows-gnu
        rel=${CARGO_TARGET_DIR:-target}/$target/release
        (cd crates/reddv-app && cargo tauri build --ci --target "$target" --no-bundle -- --locked)
        (cd crates/reddv-app && cargo tauri bundle --ci --target "$target" --bundles nsis)
        # NSIS stores each packed file's time, and the bundler rewrites
        # reddv.exe, and writes the resource folders in a random order. So date
        # the files, sort the resources, and compile Tauri's installer script again.
        stamp "$rel/reddv.exe" "$rel/WebView2Loader.dll" assets/voice/*
        python3 - "$rel/nsis/x64/installer.nsi" << 'PY'
import sys
path = sys.argv[1]
lines = open(path, encoding='utf-8').read().split('\n')
start = lines.index('  ; Copy resources') + 1
end = start
while end < len(lines) and lines[end].strip().startswith(('CreateDirectory ', 'File ')):
    end += 1
block = lines[start:end]
dirs = sorted(l for l in block if l.strip().startswith('CreateDirectory '))
files = sorted(l for l in block if l.strip().startswith('File '))
lines[start:end] = dirs + files
open(path, 'w', encoding='utf-8').write('\n'.join(lines))
PY
        setup=$(find "$rel/bundle/nsis" -name '*-setup.exe' | head -n 1)
        (cd "$rel/nsis/x64" && makensis -INPUTCHARSET UTF8 -OUTPUTCHARSET UTF8 -V2 installer.nsi)
        mv "$rel/nsis/x64/nsis-output.exe" "$setup"
        packaging/build-windows.sh "$version"
        ;;
    *)
        sed -n '/^# The release builds/,/^set -e/p' "$0" | sed '$d; s/^# \{0,1\}//'
        exit 2
        ;;
esac
