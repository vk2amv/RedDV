# Packaging

How the Windows zip and the Linux .deb are put together. The files here are the templates; `{VERSION}` and `{DATE}` are filled in for each release. A release workflow (installer, signed builds) will take this over.

Every build needs the list service token at compile time: export `REDDV_LISTS_TOKEN` before `cargo build`. It is never stored in the repository. To check it was built in, search the binary's bytes; `grep` on the exe gives false misses.

## Windows zip (`RedDV-<version>-windows.zip`)

1. Build: `touch crates/reddv-app/src/main.rs && cargo build --release --target x86_64-pc-windows-gnu -p reddv-app`. The touch is needed because the UI is embedded at compile time.
2. Stage a folder `RedDV/` containing:
   - `reddv.exe`;
   - `WebView2Loader.dll`;
   - `README.txt` from `windows/`, with `{VERSION}` and `{DATE}` filled in;
   - `Data manager.cmd` from `windows/`;
   - `LICENSE.txt` (`LICENSE` with CRLF line endings);
   - `THIRD-PARTY-LICENSES.txt`, from `tools/third_party_licenses.py RedDV/THIRD-PARTY-LICENSES.txt`;
   - `voice/` (`assets/voice/`: `en_gb.pcm`, `en_gb.ambe`, `en_GB.indx`, `README.md`);
   - `plugins/`;
3. Zip the `RedDV/` folder.

## Linux .deb (`reddv_<version>_amd64.deb`)

Built on Debian 13 with `cargo build --release -p reddv-app`. Stage this tree under `reddv/`, then run `dpkg-deb --root-owner-group --build reddv`:

| Path | From |
|---|---|
| `DEBIAN/control` | `debian/DEBIAN/control`. Version `{VERSION}`; `Depends` from `dpkg-shlibdeps` |
| `opt/reddv/reddv` | the built binary, stripped |
| `opt/reddv/voice/`, `opt/reddv/plugins/` | as for Windows |
| `usr/bin/reddv` | `debian/usr/bin/reddv`, a wrapper (`REDDV_SAFE_GRAPHICS=1` turns off WebKit's GPU paths) |
| `usr/share/applications/reddv.desktop`, `reddv-data.desktop` | `debian/usr/share/applications/` |
| `usr/share/icons/hicolor/{32x32,128x128,256x256}/apps/reddv.png` | `crates/reddv-app/icons/` |
| `usr/share/doc/reddv/README.txt` | `debian/README.txt` |
| `usr/share/doc/reddv/THIRD-PARTY-LICENSES.txt` | `tools/third_party_licenses.py` (target `x86_64-unknown-linux-gnu`) |
| `usr/share/doc/reddv/copyright` | `LICENSE` (from the next build on) |

There is no `download-cache`: an installed copy fetches its lists online.
