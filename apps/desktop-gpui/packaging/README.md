# Packaging the native client

`build.mjs` stages the app folder Electron's packages would hold, then has electron-builder pack
it as a prepackaged app with the Electron build's own configuration
(`scripts/build-desktop-artifact.ts`). The installers, their file names, the .deb's control
data and scripts, the desktop entry, the protocol handlers and the `latest*.yml` update manifests
therefore match the Electron app's, and the same signing hooks apply.

```sh
vp run build:desktop:bundle            # apps/server/dist with its web client
cargo build --release
node packaging/build.mjs                # this host: AppImage + .deb, dmg + zip, or NSIS
node packaging/build.mjs --help
```

Linux also needs `patchelf` (Node links `libatomic.so.1`, which ships beside it, as in the CLI
archive) and `readelf`. The workflow in `workflows/` belongs in `.github/workflows/` and runs
only on dispatch with the `T3CODE_GPUI_RELEASE` variable set.

## What ships

Beside the client binary, `resources/` (`Contents/Resources` on macOS) holds what the Electron
app runs its server with:

- `node/`: the Node release `engines.node` pins, checked against nodejs.org's `SHASUMS256.txt`.
  Electron runs the server as Node; this client has to ship one.
- `server/`: `apps/server/dist` (with the web client, branded for the track) and the runtime
  packages the CLI archive installs beside it, plus the resource monitor.
- The Linux capture helpers and GNOME extension, when built (`--helpers-dir`, `--require-helpers`).
- `app-update.yml`, written by electron-builder only when a feed is configured.

`src/update/package.rs` finds this layout from the binary's path; a checkout falls back to the
workspace's server source.

## Identity

`product.json` is the one place for the product's names, ids, description, protocols, icons
and macOS usage descriptions. `build.rs` hands the ids the app needs to the code
(`T3_APP_ID`, `T3_DESKTOP_NAME`, …), and `build.mjs` builds every package from it. The values
are the Electron app's, so both clients install as the same app; installing one replaces the
other. The T3 Code name and logos are trademarks (see `TRADEMARK.md`): replace them in
`product.json` and the icons it names before distributing builds outside the team.

## Updates

The updater is electron-updater's generic provider: it reads `<feed>/<channel>.yml`
(`latest-linux.yml`, `nightly-mac.yml`, `latest.yml`, …), compares versions as electron-updater
does, downloads to the same `<cache>/t3code-updater/pending` folder, checks the file's SHA-512,
and installs once the app has quit and stopped its server: the AppImage is replaced in place, the
.deb goes through `dpkg` with the desktop's sudo helper, NSIS runs `--updated /S --force-run`,
and a macOS bundle is swapped from the release zip.

The feed is configured in one place: `--update-url` (or `T3CODE_DESKTOP_UPDATE_URL`) at build
time, which becomes `resources/app-update.yml`. Without it, as on this fork, the updater stays
off and About says no update feed is configured. `T3CODE_DESKTOP_MOCK_UPDATES=1` points a
packaged build at `scripts/mock-update-server.ts`, as for Electron.

The native artifacts reuse the Electron file names, so they need a feed of their own (their own
release repository, or a static mirror holding the manifests and installers). The release
pipeline can publish to it unchanged: the manifests have the same format, and
`scripts/merge-release-update-manifests.ts` merges the per-arch macOS and Windows ones.

## Unverified

Only the Linux AppImage and .deb have been built and inspected so far. The macOS steps (bundle
and Info.plist, `sips`/`iconutil` icons, DMG background, Developer ID signing through
`scripts/sign-macos.ts` and notarization from the `APPLE_API_*` secrets) and the Windows steps
(NSIS with `apps/desktop/resources/installer.nsh`, Azure Trusted Signing or jsign through
`scripts/lib/windows-jsign.ts`) have not run, and neither has any install path of the updater
outside its tests.
