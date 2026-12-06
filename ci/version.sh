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

# Which version a release build is, from a git ref. Used by both the Forgejo
# and the GitHub release workflows.
#
#   ci/version.sh REF        e.g. refs/tags/v0.2.0, refs/heads/master
#
# Prints key=value lines (for $GITHUB_OUTPUT):
#   release      true for a release tag, else false
#   tag          the tag (releases only)
#   version      the release version: 0.2.0, or 0.2.0-rc1 for a pre-release
#   deb_version  the Debian version before the distribution suffix: 0.2.0-1,
#                or 0.2.0~rc1-1 (the builds add ~deb13, ~ubuntu24.04, ...)
#   prerelease   true for a pre-release
#
# There are two kinds of tag, as in the publishing tooling's package-version.sh:
#   vX.Y.Z         a release
#   vX.Y.Z-<pre>   a pre-release: v0.2.0-rc1, v0.2.0-beta.2
# Both are published to the APT repository and make Forgejo and GitHub
# releases (marked as pre-releases for the second kind). X.Y.Z must be the
# workspace version in Cargo.toml, so the version RedDV shows is the version
# released. Anything else is refused.
set -euo pipefail
cd "$(dirname "$0")/.."

ref=${1:?usage: ci/version.sh REF}
tag=${ref#refs/tags/}
if [ "$tag" = "$ref" ]; then
    echo "release=false"
    echo "prerelease=false"
    exit 0
fi

if [[ ! $tag =~ ^v([0-9]+\.[0-9]+\.[0-9]+)(-([0-9A-Za-z]+(\.[0-9A-Za-z]+)*))?$ ]]; then
    echo "version.sh: tag $tag must be vX.Y.Z (release) or vX.Y.Z-<pre> (pre-release, e.g. v$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)-rc1)" >&2
    exit 4
fi
base=${BASH_REMATCH[1]} pre=${BASH_REMATCH[3]}

cargo_version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ "$base" != "$cargo_version" ]; then
    echo "version.sh: $tag is version $base, but Cargo.toml says $cargo_version." >&2
    echo "version.sh: set [workspace.package] version to $base, commit, then tag that commit." >&2
    exit 4
fi

if [ -n "$pre" ]; then
    deb_version="$base~$pre-1" prerelease=true
else
    deb_version="$base-1" prerelease=false
fi
echo "release=true"
echo "tag=$tag"
echo "version=${tag#v}"
echo "deb_version=$deb_version"
echo "prerelease=$prerelease"
