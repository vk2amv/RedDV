RedDV {VERSION} ({DATE})

Start RedDV from the menu (Ham Radio / Other), or run: reddv
Data manager only: reddv --data
Settings, lists and the call log live in ~/.local/share/RedDV. On first
start RedDV downloads the host lists and the caller database, then the
setup wizard runs.

USB serial devices (ThumbDV, DVstick, hotspots) need your user in the
dialout group: sudo adduser $USER dialout, then log out and in again.

If the window stays blank (some VMs, RDP), use "RedDV (safe graphics)"
from the menu, or REDDV_SAFE_GRAPHICS=1 reddv.

P25 needs the IMBE plugin, in /opt/reddv/plugins/ (every user) or
~/.local/share/RedDV/plugins/ (one user).
Copyright (c) 2026 Lindsay Harvey VK2AMV. RedDV is licensed under the
Common Public Attribution License 1.0 (CPAL-1.0), in the copyright file.
https://reddv.harveylabs.net

THIRD-PARTY-LICENSES.txt lists the open-source components and licences.
