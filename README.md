# RedDV

RedDV is a digital voice station for licensed amateur radio operators, for Windows and Linux. It puts DMR, D-STAR, System Fusion, NXDN, P25 and M17 on your computer through an AMBE vocoder or vocoder plugins, with analogue FM linking (beta) as well. You can listen to and operate the station from a browser or from the RedDV Remote app for Android.

**Website and user guide:** <https://reddv.harveylabs.net>

> RedDV is newly released. Expect rough edges, and please report problems in this repository's issues. Report security problems privately, as [SECURITY.md](SECURITY.md) explains.

## What it does

- **Six digital voice modes:** DMR (BrandMeister, TGIF, FreeDMR, DMR+, VK-DMR, SystemX, ADN Systems, XLX, URF and custom HomeBrew servers), D-STAR (REF, DCS, XRF, XLX, URF), System Fusion (YSF, FCS, XLX, URF), NXDN, P25 and M17.
- **Analogue FM linking (beta):** AllStarLink nodes and VAFM servers. This needs no vocoder. It is built from the published protocol documents and is not yet tested against live nodes, so reports are welcome.
- **Several networks at once:** stay connected in more than one mode, hear them all, and **Reply** answers the last call on its own path. Lastheard and a searchable call log record every call.
- **DMR talkgroups:** link and drop statics from the Talkgroups tab (BrandMeister and TGIF APIs, or each network's options), with both time slots on duplex sign-in.
- **Safe transmitting:** a muted mode cannot transmit, and on DMR RedDV warns before you key up on a private call or an unknown talkgroup.
- **Remote operation:** a browser console and the Android app listen to the station, or control it with PTT, over your network, a VPN or a reverse proxy.
- **The rest:** caller details on every mode, link announcements, APRS-IS chat, noise reduction, per-mode gains and VOX, and a Data manager for the call log, lists and settings.

## What you need

- **Windows 10 or 11 (64-bit), or Linux** (Debian 13 or a derivative, x86-64).
- **A vocoder** for the digital modes, any of:
  - an AMBE-3000 vocoder on a USB serial port (ThumbDV, DVstick, BAO3000 or similar);
  - an AMBEserver on your network;
  - the vocoder plugins alone.

  P25 and Fusion VW need the IMBE plugin, and M17 needs the Codec2 plugin. Both are at <https://github.com/vk2amv/reddv-codec-plugins>.
- **The usual network accounts:** for example a BrandMeister hotspot password, and an API key if you want to link talkgroups without transmitting.

## Install

Download the latest release from this repository's **Releases** page:

- **Windows:** a zip. Unzip it anywhere and run `reddv.exe`.
- **Linux:** a `.deb`. Install it with `sudo apt install ./reddv_<version>_amd64.deb`.

The first start downloads the host lists and caller database, then a short wizard asks for your callsign, IDs and hardware. The [user guide](https://reddv.harveylabs.net/guide/) covers the rest.

## Building from source

You need Rust (stable) from <https://rustup.rs>.

**Windows:** use the MSVC toolchain, with the *Desktop development with C++* workload from the Visual Studio Build Tools. WebView2 ships with Windows 10 and 11.

```powershell
cargo run -p reddv-app            # debug build, opens the RedDV window
cargo test --workspace            # tests
```

**Linux:**

```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev \
  libayatana-appindicator3-dev librsvg2-dev libasound2-dev build-essential pkg-config libssl-dev cmake
cargo run -p reddv-app
cargo test --workspace
```

**What a source build can't do:** it cannot use the RedDV list service, which only official builds can read. It builds the same lists from their public sources instead, so everything still works.

**Trying it without hardware:** set **Setup › RedDV › Backend** to *Simulated*. The **Simulate** menu then plays incoming calls and network faults, so you can explore without a vocoder or going on air.

## Repository layout

| Path | What it is |
| --- | --- |
| `crates/reddv-core` | Session state machine, settings and SQLite stores, protocol codecs and links, lists and the simulated backend. It has no UI dependency, so it is tested headlessly. |
| `crates/reddv-app` | Tauri 2 desktop shell. It ticks the session every 20 ms and bridges commands and snapshots to the UI. |
| `crates/reddv-web` | Remote access: the HTTPS/WebSocket server, the browser console and the remote API. |
| `ui/` | HTML, CSS and JavaScript front end, with no build step. |
| `docs/` | Architecture, design decisions, the plugin protocol and the remote API. |
| `packaging/` | The Windows zip and installer and Linux `.deb` scripts, and how releases are made. |
| `ci/` | The release builds and version checks shared by the Forgejo and GitHub release workflows. |

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for how the pieces fit together, and [`docs/DECISIONS.md`](docs/DECISIONS.md) for why things work the way they do.

## Data location and options

- **The data folder** is `%LOCALAPPDATA%\RedDV\` on Windows and `~/.local/share/RedDV/` on Linux. It holds:
  - `settings.db`: Setup and your selections;
  - `lists.db`: everything Update downloads, rebuilt by Update when needed;
  - `calllog.db`: every call heard and sent.
- **`REDDV_DATA_DIR=/some/dir`** uses a different folder; `reddv portable.db` uses a different settings file.
- **`reddv --data`** opens only the Data manager.
- **`reddv --install-cert <fullchain.pem> <privkey.pem>`** installs a certificate for remote access, for renewal tools. It exits 0 when installed, 1 if the certificate is invalid, and 2 if it could not be written.

## Licence

Copyright (c) 2026 Lindsay Harvey VK2AMV.

RedDV is licensed under the [Common Public Attribution License Version 1.0](LICENSE) (CPAL-1.0), an OSI-approved open-source licence. You may use, study, change and share RedDV. If you distribute a changed version, or offer one for others to use over a network, its source must be available under the CPAL too.

**Attribution.** Every fork or other copy, including works that build RedDV into something larger, must show the attribution in Exhibit B of the licence where its users will see it each time it starts or a session opens:

> Copyright (c) 2026 Lindsay Harvey VK2AMV
> Based on RedDV by Lindsay Harvey VK2AMV
> https://reddv.harveylabs.net

RedDV itself shows its copyright and URL in the status bar, in About, in the Data manager and at the foot of the browser console. A fork meets the licence by showing the full credit above in those same places; a comment at each one in the source says so.

Every source file carries the licence notice from Exhibit A; copy it into any new file (a test checks this). The open-source components RedDV uses keep their own licences, listed in `THIRD-PARTY-LICENSES.txt` in each release.

## Contributing

Contributions are accepted only under the [RedDV Contributor License Agreement](CLA.md): contributors keep their copyright and give the Owner a broad licence, including the right to relicense, so the Project's licence can change later without tracing every contributor. Sign it by adding yourself to [CLA-SIGNATURES.md](CLA-SIGNATURES.md) in your first pull request. Contributions must be original work, with no code copied from other projects. See [CONTRIBUTING.md](CONTRIBUTING.md).
