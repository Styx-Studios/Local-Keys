# AGENTS.md — LocalKeys

Local password manager (vault = a user file), part of João's Local suite.
Pure Rust + egui: the app (`src/`) and the UI-less core (`crates/core`, `localkeys-core`). No account, no cloud, no telemetry; the only network access is the update check against the GitHub releases (desktop: on open; Android: opt-in).

## How work reaches `main` (common to every Local app)

This repository is one of the Local apps. The suite-wide rules live in the maintainer's private
`dev-notes` repository (`AGENTS.md`, `MEMORY.md`, `docs/git-protocol.md`, `docs/planos/padrao-craft.md`).
**If you are an agent and that repository is not on this machine, stop and ask the maintainer before
changing anything:** the rules below are the summary, not the whole.

- **Never in the main checkout.** Work in a worktree `<root>/worktree-claude/<repo>-<topic>` on a
  branch `claude/<topic>`, created from an up-to-date `origin/main`; push the branch. The main
  checkout stays clean on `main`. Nothing is committed directly to `main`.
- **Commits:** in Portuguese, one intent per commit, no `Co-Authored-By`. Everything published in the
  repository (README, ROADMAP, docs, code comments, this file) is in English.
- **Local gate before every push:** `cargo xtask ci` (format, clippy with `-D warnings` over the whole
  workspace, build, the layering gate, unit and kittest tests, the app's own checks, `cargo deny`,
  the `local-libs` mirror check). Never
  `cargo fmt --all`: it reformats the vendored code in `libs/`. Changed `packaging/`? The gate still
  runs: tests read the `.wxs`, `.desktop` and metainfo files.
- **Release only through `release.sh`** (`Styx-Studios-Crates/scripts/release.sh <app> <branch> <X.Y.Z>`
  in `dev-notes`): it merges the green branch, bumps the version, waits for CI on `main` and pushes
  the tag; GitHub Actions builds and publishes. Never create a tag or a release by hand. Changes that
  do not alter the binary (docs, this file, README, workflows, `deny.toml`) need no release: open a
  pull request from the `claude/<topic>` branch, wait for green CI and merge it; no version bump, no tag.
- **Delivery standard** for code and UI:
  - a clean-context review of each unit before the next one;
  - a test that fails without the change for every bug, and a test for every new function;
    `cargo test` never reads or writes the user's real settings, files or AI connections;
  - UI: a visual pass in light and dark, at the window's minimum width and at about 1100 px, using
    mouse **and** keyboard;
  - accessibility: every new or touched control has a name, the right role and works from the
    keyboard (visible focus, Tab order, Enter/Space, Esc), with an automatic kittest check on the
    AccessKit tree;
  - docs that the change made false (README, ROADMAP, this file) fixed in the same change.
- **Dependencies:** every added, removed or updated dependency needs the committed `Cargo.lock` and a
  line in the suite's dependency inventory (kept in a private repository of the organization). No git dependencies.
- **Shared code** (`craft-a11y`, `craft-desktop-theme`, `craft-i18n`, `craft-icons`, `craft-palette`,
  `craft-platform`, `craft-tray`, `craft-update`, under `libs/craft-libs/crates/`): these are mirrors
  of `Styx-Studios/local-libs`. Change them at the source and sync; `scripts/check-mirror.sh` fails
  otherwise.
- **Secrets:** never read, copy or print keys, keystores, passphrases or `.env` files.

## Rules
- **No git sources:** no dependency may point to `git+` (CI checks it).
  Everything comes from crates.io (pinned by the lock).
- **Disk:** on the maintainer's workstation the `target/` policy of `dev-notes` (`MEMORY.md` §4) applies; elsewhere, `cargo clean` when done.

## Structure
- `crates/core` — `localkeys-core`, the UI-less core: the `.tkeys` format (`crypto.rs`), vault as raw JSON with
  conservative writes (`vault.rs`), importers, export, TOTP and generator. Keys for Android uses it through UniFFI
  (`crates/ffi`); no UI or i18n goes in here.
- `crates/ffi` — `localkeys-ffi`, the UniFFI bridge from the core to Kotlin (today: the `.tkeys` format, the crypto, the save
  session, converting an item's type, the trash/folder batch, the new vault from a selection,
  merging another vault and the generation each write stamps on the root). **Its own workspace** (outside the desktop's `Cargo.lock` and `cargo-deny`: UniFFI is MPL-2.0 and only goes
  into the Android `.so`). Gradle builds it on its own (`cargoBuildHost`, `generateUniffi`, `cargoNdk` in
  `android/app/build.gradle.kts`); it needs Rust with the `*-linux-android` targets, `cargo install cargo-ndk` and the NDK.
  The Kotlin bindings and the `.so` files stay out of git. `cargo test` in that folder tests the bridge.
- `android/` — Keys for Android (Kotlin + Compose; history of the former `LocalKeysAndroid` brought in with `git subtree`).
  It belongs to Claude (`AGENTS.md` in dev-notes). CI in `.github/workflows/android-ci.yml`. It ships in every
  release, on the desktop's tag `vX.Y.Z`: the `android` job of `release.yml` builds `LocalKeys-Android-vX.Y.Z.apk`,
  signed with the secrets `KEYSTORE_B64` and `KEYSTORE_PROPERTIES_B64`, and fails the release when the tag is not the
  `versionName`, the secrets are missing or the certificate is the debug one. `cargo xtask version set` writes
  `versionName` (the same X.Y.Z) and raises `versionCode` by one in `android/app/build.gradle.kts`; never edit them by
  hand. The in-app updater (`android/.../data/update/`) and Obtainium both take the APK from the newest `vX.Y.Z`
  release; the `android-vX.Y.Z` tags (up to 0.16.0) are history and no new one is created. Local build:
  `android/local.properties` with `sdk.dir=<the Android SDK>` (outside git).
- `src/` — the app (`src/pickers.rs`: async native picker via rfd + pollster,
  XDG portal on Linux; also `src/i18n.rs`, `src/prefs.rs`, `src/theme.rs`, `src/shell.rs` and
  `i18n/locales/<code>/*.tsv`)
- `src/main.rs`, start: the first statement of `main` is `let opengl = craft_platform::graphics::answer_opengl_probe();`,
  and nothing goes before it: to try the OpenGL driver, the app starts a copy of itself, and that copy runs whatever
  comes first (the single-instance lock would call the window of the open app).
  `main_answers_the_opengl_probe_first` refuses anything else there, and `tests/opengl_probe_copy.rs` (Windows) runs
  the program as that copy, always with the instance lock of a temporary profile taken: with a broken guard the
  program would open its window, so no test runs it in any other way (`single_instance` is tested as a function). The
  window opens through `craft_platform::graphics::Launch` (`launch()`), never `eframe::run_native`: backends, second
  start, translated message when nothing opens, and `graphics.log` in the settings folder. The interface language is
  set there, before the window exists
- `src/closing.rs` — closing over unsaved work. The updater closes the app without asking, so it is drawn with
  `show_if`, through `update_step`, and waits while `holds_open_work`: a change of the vault not on disk; a job, a file
  still being written, a native file dialog; an open item form and what is typed or generated in the other dialogs and
  for a new vault on the lock screen (not the password that unlocks: forgotten there it would hold the update for days).
  A new form, dialog or job that a close would lose goes in that function, with its line in `src/ui_tests/closing.rs`;
  whatever goes there must end by itself or by the person's hand, or no update ever installs. `on_session_end` (Windows
  signing out or shutting down) saves the vault's last changes, waiting for the save thread up to 2 s in each of its two
  phases; it writes no form draft, opens no dialog and must not panic (release builds abort). Whatever closes the app
  calls `System::clear_copied_secret`: a copied password is cleared by a thread that ends with the process. The X hides
  the window only when the tray started (`the_x_hides`); without one it is Exit. What each close still loses is in
  `ROADMAP.md`, Known gaps
- Text fields: egui keeps the editing history (undo, redo, cursor) of each one by its place on the screen.
  `KeysApp::forget_typed_text`, called by `frame` before the first field and after the last one, drops it whenever
  `typing_place_now` changes: the vault locked or opened, the item form or a dialog opened or closed. Nothing else
  clears it. A new dialog with a text field goes in `typing_place_now`; the session ends in `lock` only; a text that
  may hold a secret is emptied with `zeroize`, not `clear`. `src/ui_tests/typed_text.rs` checks the first two
- `src/system.rs` — tests never touch the system clipboard, the credential store, the browser, a native file dialog, the
  network or the person's settings folder. The app reaches the first four only through `System` (one per app) and
  `show_dialog`: `system/real.rs`, which is not compiled in the tests, or `system/double.rs`, the same functions kept in
  the memory of each app, where a test reads what was copied (`app.system.clipboard()`). `src/ui_tests/system.rs` fails
  when anything else in `src/` reaches the system. Temporary folders come from `src/scratch.rs`, which removes them
  when the test ends
- `config.json`, `state.json`, a saved attachment and an export are written with the vault's `atomic_write` (temporary
  file and rename), never in place
- `docs/sync-merge.md` — the rules for merging two copies of the vault ("Sync with another copy") and for merging a
  different vault into the open one ("Merge another vault"), the same on Android and desktop; the shared cases (plain JSON)
  live in `testdata/sync-merge/` and both sides run them.
- Suite shell = `src/shell.rs` + craft-icons + craft-palette + craft-desktop-theme
  (mirrors of local-libs)
- Tray icon (Windows only: the app lives in the tray by hiding its window, which Wayland does not allow) =
  `spawn_tray` in `src/main.rs` over craft-tray (mirror of local-libs), with the glyph in `icons/tray/`;
  `src/winctl.rs` shows and hides the window
- `icons/` — app icons (1024 PNG master)
- `assets/app-icon/hicolor/` — committed icon tree (generated by `packaging/icons.sh`)
- `packaging/windows/package.ps1` + `local-keys.wxs` — per-machine MSI (WiX v5, Program
  Files\Local Keys) and portable zip
- `packaging/linux/` — `package.sh` (AppImage + FHS tar + install.sh + deb/rpm),
  `local-keys.desktop`, `local-keys.metainfo.xml.in`, `nfpm.yaml`, `postinst.sh`
- `packaging/arch/PKGBUILD` — Arch package built from the release's FHS tarball

## Build
```
cargo build --locked                       # debug
cargo test --locked                        # tests
cargo xtask ci                             # the local gate: the same as CI (fmt, clippy, build, assets, layers, tests, cargo-deny,
                                           # local-libs mirrors)
cargo xtask assets                         # every image/icon/font file is attributed in assets/ATTRIBUTION.md; no Adobe assets
cargo xtask layers                         # the crate layering rule (xtask/src/layers.rs)
cargo xtask version set X.Y.Z              # bump (Cargo.toml, Android versionName/versionCode, lock); release.sh runs it
cargo xtask check                          # checks that the versions are in sync
```


## Upstream and the `<root>/storytold` folder

Mentions of `storytold/*` in code, docs and attributions (NOTICE/ATTRIBUTION) are historical reference and
a license obligation — nothing is read from that folder in build, test or release.
