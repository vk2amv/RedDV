#!/bin/sh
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

# Expose a serial device on a remote Linux host as a local pseudo-terminal.
#   tools/serial-bridge.sh root@HOST /dev/serial/by-id/... LINK [BAUD]
# Needs socat on both hosts. The baud rate is applied on the remote side.
# Ctrl+C (or killing it) closes the remote port.
set -e
[ $# -ge 3 ] || { sed -n '2,5p' "$0"; exit 2; }
target=$1 device=$2 link=$3 baud=${4:-460800}
exec socat PTY,link="$link",rawer \
  EXEC:"ssh -o BatchMode=yes $target socat - $device\\,b$baud\\,rawer\\,cs8\\,clocal\\,crtscts=0"
