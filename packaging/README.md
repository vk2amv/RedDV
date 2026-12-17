# Packaging and releases

## Releasing

**Every tag is published to users.** A pushed tag goes straight to the Harvey Labs APT repository, and machines with RedDV installed get it with their next `apt upgrade`.

1. Set the version in the workspace `Cargo.toml` (`[workspace.package] version`), for example `0.2.0`. Refresh the built-in BrandMeister master list, which the setup wizard uses until the first download: `curl -fsS https://api.brandmeister.network/v2/master -o assets/bm-masters.json`. Merge that to `master`.
2. Test before tagging: the Forgejo workflow runs only on a tag, and every tag publishes. Test builds locally (`ci/build.sh windows 0.2.0`, or `ci/build.sh deb 0.2.0-1~deb13` in the distribution's image; see below). A CI dry run is a manual run of GitHub's workflow on `master` (Actions › Release › Run workflow), which builds and tests and publishes nothing.
3. Tag the commit `v0.2.0` and push the tag.

A pre-release is tagged `v0.2.0-rc1` (or `-beta.2`, …). It goes through the same steps as version `0.2.0~rc1` and makes Forgejo and GitHub pre-releases. It reaches users too, because `0.2.0~rc1` is newer than `0.1.0`; `0.2.0` replaces it later.

On Forgejo, `.forgejo/workflows/release.yml`:

1. **Windows:** cross-builds `reddv.exe`, the NSIS installer and the portable zip.
2. **Linux:** builds a `.deb` per distribution (Debian 12 and 13, Ubuntu 22.04, 24.04 and 26.04), each in that release's own build image, and publishes it to that distribution (`publish.sh` validates it first).
3. **The Forgejo release:** publishes the release with every file and `SHA256SUMS`.

The push mirror sends the tag to GitHub, where `.github/workflows/release.yml` builds its own copies of the files and publishes the GitHub release.

**What is checked:**
- The workflows refuse any other tag, and a tag that doesn't match the `Cargo.toml` version (`ci/version.sh`).
- Only a tag runs the Forgejo workflow; pushes to `master` run nothing. It runs no tests: run them before tagging (`ci/build.sh test`).

**A published version is used up.** A re-run of the tag builds the same files again, but a fixed commit makes different ones, which the repository refuses. If a run fails after publishing, or a published package turns out broken, fix it in a new version. Only the repository administrator can remove or roll back a package.

**Build images:** `ci/build-images.txt` pins them by digest. Forgejo builds in the prebuilt Harvey Labs images (`hub.harvey.id.au/build/gtk-<codename>`, and `build/win-rust` for Windows), which already have the build tools and Rust. GitHub builds in the stock distribution images and installs the tools on each run. Both use `ci/build.sh` and the Rust toolchain in `rust-toolchain.toml`, but the two releases' files are built separately, so their checksums differ: each release's `SHA256SUMS` is for its own files.

**Builds are reproducible:** `ci/build.sh` dates every packed file from the commit and remaps build paths, so the same commit in the same image gives the same files, and a re-run uploads identical packages. **Changing an image or the toolchain changes the files,** so change them only for a new version. Release file names have `~` replaced by `.`, as GitHub requires.

**Repository secrets.**

On Forgejo:

| Secret | For |
|---|---|
| `REDDV_LISTS_TOKEN` | the RedDV list service token, compiled into official builds |
| `PUBLISHING_TOOLS_TOKEN` | reading the APT publishing tooling |
| `PACKAGES_KEY` | the `reddv` publisher (publishing to the APT repository) |

On GitHub: `REDDV_LISTS_TOKEN` only.

Both releases use the workflow's automatic token.

## Building the packages by hand

`ci/build.sh` runs the same builds as the release workflows (`ci/build.sh windows 0.2.0`, `ci/build.sh deb 0.2.0-1~deb13`). Underneath it are two scripts, which run from anywhere in the repository and write to `dist/`. They date every file from `SOURCE_DATE_EPOCH`, which defaults to the last commit's time, so the same commit always gives the same files. Without `REDDV_LISTS_TOKEN` in the environment, the build simply makes its lists from the public sources.

**Windows** (cross-built on Linux with `mingw-w64`, `nsis` and `cargo install tauri-cli`):

```sh
(cd crates/reddv-app && cargo tauri build --target x86_64-pc-windows-gnu --bundles nsis)
packaging/build-windows.sh 0.2.0      # RedDV-0.2.0-windows-x64.zip and -setup.exe
```

The installer installs for every user into `Program Files\RedDV`. It records `HKLM\Software\RedDV InstallDir` for plugin installers and creates an empty `plugins\` folder, which the uninstaller removes only when it is empty. It also adds a *RedDV Data manager* shortcut (`crates/reddv-app/windows/installer-hooks.nsh`).

**Linux** (on the target distribution, with the WebKitGTK, GTK, libsoup and ALSA development packages):

```sh
cargo build --release -p reddv-app --features tauri/custom-protocol
packaging/build-deb.sh 0.2.0-1~deb13
```

The package installs the program to `/opt/reddv`, with the `/usr/bin/reddv` wrapper (`REDDV_SAFE_GRAPHICS=1` turns off WebKit's GPU paths), menu entries, icons, the voice prompts, and `/usr/share/doc/reddv` holding `copyright` (the CPAL), `README.txt` and `THIRD-PARTY-LICENSES.txt`. `dpkg-shlibdeps` works out `Depends` on each distribution.

Templates: `windows/` (zip `README.txt`, `Data manager.cmd`) and `debian/` (control file, wrapper, desktop entries, `README.txt`). `{VERSION}`, `{DATE}`, `{INSTALLED_SIZE}` and `{DEPENDS}` are filled in by the scripts.
