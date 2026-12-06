RedDV {VERSION} for Windows ({DATE})

1. Unzip this folder anywhere (keep reddv.exe and WebView2Loader.dll
   together).
2. Run reddv.exe. On first start it downloads the host lists and the
   caller database into %LOCALAPPDATA%\RedDV\lists.db, then the setup
   wizard asks for your callsign, IDs and hardware. Settings are kept in
   %LOCALAPPDATA%\RedDV\settings.db and the call log in
   %LOCALAPPDATA%\RedDV\calllog.db.
3. Menu > Data manager... (or "Data manager.cmd" here, which runs
   reddv.exe --data on its own) searches, deletes and exports the call log
   (CSV, ADIF), lets you add or hide list entries, and exports/imports
   your settings.
4. Setup > Remote control lets browsers on your network listen (HTTPS;
   accept the certificate warning once, or Export certificate and
   install it). Renewal tools can install a certificate with
   reddv.exe --install-cert fullchain.pem privkey.pem

Needs the Microsoft Edge WebView2 Runtime (already on Windows 10/11 in
most cases). P25 also needs the IMBE plugin, in either RedDV\plugins\ beside reddv.exe
(for every user of the PC) or %LOCALAPPDATA%\RedDV\plugins\ (for one user).

Copyright (c) 2026 Lindsay Harvey VK2AMV. RedDV is licensed under the
Common Public Attribution License 1.0 (CPAL-1.0), in LICENSE.txt.
https://reddv.harveylabs.net

THIRD-PARTY-LICENSES.txt lists the open-source components built into
reddv.exe (including RNNoise for noise reduction) and their licences.
