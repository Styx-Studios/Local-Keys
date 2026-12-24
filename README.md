<p align="center">
  <img src="assets/app-icon/hicolor/128x128/apps/local-keys.png" width="96" height="96" alt="Local Keys icon">
</p>

<h1 align="center">Local Keys</h1>

<p align="center">
  A password manager for Windows, Linux and Android. Your vault is one encrypted file that you keep; no account, no cloud.<br>
  <a href="https://github.com/Styx-Studios/Local-Keys/releases/latest">Download</a> ·
  <a href="#how-your-vault-is-protected">How the vault is protected</a> ·
  <a href="#where-it-comes-from">Where it comes from</a> ·
  <a href="#how-it-is-made">How it is made</a>
</p>

<!-- README-SHOT: a demo vault (fake entries only) with the list and one login open; dark and light -->
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/main-dark.png">
    <img src="docs/images/readme/main-light.png" width="820" alt="Local Keys with a demo vault open">
  </picture>
</p>

## How it works

Your passwords live in one `.tkeys` file, wherever you put it: a local folder, a USB stick, or a
folder that OneDrive, Syncthing or similar keeps in sync. Local Keys never talks to a server of its
own; to have the vault on two devices, you sync the file yourself and the app merges the two copies
when you ask (it shows a summary before writing anything).

## What it does

- Entries of several kinds: logins (with TOTP codes and passkeys), cards, identities, secure notes and
  free-form items, with custom fields, attachments, folders, favorites and a trash.
- TOTP from an `otpauth://` link or a QR code (from an image, the clipboard or, on Android, the camera).
- Password and passphrase generator with a strength meter.
- Import from KeePass (`.kdbx`), Bitwarden (encrypted or plain export) and CSV (Chrome/Edge and
  Google Password Manager, LastPass, 1Password, or any CSV with a column mapping). Export to JSON or CSV, **unencrypted**: the app warns you, and the file
  is then yours to protect.
- Merge with another copy of the vault (manual, with a summary first).
- Desktop: quick unlock with the OS key store on Windows, a tray icon, and copying that stays out of
  the clipboard history.
- Android: autofill in apps and browsers, the Android 14+ credential provider (passwords and passkeys),
  and fingerprint unlock.

### Keyboard only and screen readers

On the desktop, `Tab` and `Shift+Tab` walk every control of each screen and dialog, and `Space` or `Enter`
activates the focused one; a test walks them on every change, so a control that Tab cannot reach fails the
build. Controls announce a name and a role to screen readers through AccessKit (UI Automation on Windows,
AT-SPI on Linux). We have not yet run the app end to end with NVDA, Narrator or Orca: if something reads wrong
or cannot be reached, please open an issue.

What is planned or missing is in the [roadmap](ROADMAP.md).

## How your vault is protected

- **Key derivation:** Argon2id from your master password and a random salt (64 MiB of memory,
  3 iterations by default). The parameters are stored in the file, so stronger defaults later do not
  lock out older vaults; a file asking for more than 1 GiB, 32 iterations or 16 lanes is refused before
  any memory is allocated.
- **Encryption:** XChaCha20-Poly1305 over the whole vault. The file header (format version, KDF
  parameters, salt, nonce) is authenticated as associated data, so tampering with any of it makes the
  vault refuse to open. A wrong password and a modified file give the same error on purpose.
- **No homemade cryptography.** Only audited RustCrypto crates are used, and the vault code has no
  `unsafe` blocks. The desktop app uses `unsafe` only to call the Windows API (window control; the
  tray icon's own calls live in the suite's `craft-tray`).
- **Same code on every platform.** The Android app runs the same Rust core as the desktop (through
  UniFFI), so the file format and the cryptography are one implementation, tested against shared
  test vaults.
- **Writes are careful.** The vault is written to a temporary file, flushed to disk and then renamed, and
  fields the app does not know are kept as they are. On the desktop, before each save the previous state,
  checked to be the vault this session opened or wrote, is kept as `<vault>.tkeys.bak`. Changing the master
  password on the desktop replaces that backup with a copy of the re-encrypted vault once it is written and read
  back (a backup already under the new password is kept), and deletes the temporary files that interrupted saves
  of this vault or of its backup left beside it (never one that could belong to another file). Until that is
  done (the app was closed midway, or a file could not be removed) a `<vault>.tkeys.rekey` file marks the change,
  the app warns, and every unlock of the vault tries again. A change made on another device and received through
  sync does not clean up this device's backup: it keeps the old password until the next save here. Copies kept
  elsewhere (a synced folder, another device, a sync client's version history) still open with the old password
  until they are replaced. A change made to
  the file by another program or device is detected before saving instead of being overwritten silently.
  On the desktop, when the file is another copy of the same vault (for example the phone's copy delivered
  by a sync client), the save merges it with your changes, keeps the version it found as the backup and
  says what came in. The merge knows what both sides started from, so what you delete, restore or move here
  is not undone by the other copy's unchanged entries; an entry changed on both sides follows the newer one.
  Each save stores a generation (a counter, its own id and the id it started from) in the vault. When the ids
  do not prove that the file on disk comes after yours (a sync client put back an older copy, or kept a copy
  written elsewhere at the same time), the save treats it carefully and, when it looks older, deletes nothing
  from yours. The limits are in [docs/sync-merge.md](docs/sync-merge.md). When the file does not open with the vault's
  password or is not a vault, nothing is written: your changes stay in the window, unsaved, with the reason,
  and you can save a copy elsewhere and merge the other file in.
- **Copying a password** marks it so Windows keeps it out of the clipboard history (Win+V) and cloud
  clipboard, and clears it after 30 seconds if it is still there.

The vault format is documented in [`crates/core/src/crypto.rs`](crates/core/src/crypto.rs), and the
merge rules in [docs/sync-merge.md](docs/sync-merge.md).

**What it does not protect against:** malware running on your computer or phone while the vault is
open, a weak master password, and the unencrypted files you export. If you forget the master
password, the vault cannot be recovered; that is the point.

## Network and privacy

- The vault's content never leaves your device through the app.
- The desktop app asks GitHub for a newer version when it starts; "Check for updates at startup" in
  Settings turns that off (the manual check stays). On Android the update check is off until you turn it on.
- No account, analytics or crash reporting.

## Download

Windows: `.msi` installer or portable `.zip`. Linux (x86_64): `.AppImage`, `.tar.gz`,
`.deb`, `.rpm` or Arch package. Android: `.apk`. All in
[Releases](https://github.com/Styx-Studios/Local-Keys/releases). macOS is not published.

On Windows it needs Windows 10 version 1709 or later, 64-bit; without DirectX 12 and without OpenGL 3.3 the
window is drawn by the CPU.

Each release has a `SHA256SUMS.txt` with the SHA-256 of every file. To check a download, compare
its hash with the file's line there (`sha256sum <file>` on Linux, `Get-FileHash <file>` in
PowerShell). The in-app updater makes the same check and refuses a file that doesn't match.
The Android `.apk` is signed with the app's release key.

### Updating on Android

Every release carries one APK, `LocalKeys-Android-vX.Y.Z.apk`, signed with the same key and with a
higher version code than the one before, so it installs over the copy you have and keeps your
settings. The vault is your own file and is never touched by an update. Two ways to get it:

- **In the app:** Settings → Updates. Off until you turn it on; then the app asks GitHub at most once
  a day, shows the new version and downloads and installs it only when you tap Update.
- **[Obtainium](https://github.com/ImranR98/Obtainium):** add the app with the source URL
  `https://github.com/Styx-Studios/Local-Keys`. No filter is needed: the APK is the only one in the
  release, and the tag `vX.Y.Z` is the app's version.

Pick one of the two for each app. Both install the same file, but Android lets only the app that
installed the current version update it without asking; if the in-app updater and Obtainium take
turns, each one has to ask for confirmation every time, and Obtainium's background updates can stay
pending until you open it and confirm.

Versions up to 0.16.0 looked for updates under the
old `android-vX.Y.Z` tags and do not see the newer releases: install the current APK once, by hand
or with Obtainium, and the in-app update works from there on.

## Where it comes from

Local Keys is our own app, written in Rust with an egui interface. The vault format has not changed
since the first version, so a vault made by any version opens in any other. The Android app began as a separate Kotlin project and
moved into [`android/`](android/), where it now uses the shared Rust core.

## How the app is built

| Part | What it holds |
|---|---|
| `crates/core` | the vault: file format and cryptography, entries, importers, export, TOTP, generator, merge. No UI |
| `crates/ffi` | the bridge that exposes the core to Kotlin (UniFFI); built only for Android |
| `src/` | the desktop app (egui) |
| `android/` | the Android app (Kotlin and Jetpack Compose) on top of the core |
| `testdata/` | vaults and merge cases that both platforms must read and produce the same way |

## Build from source

```sh
git clone https://github.com/Styx-Studios/Local-Keys
cd Local-Keys
cargo run --release      # the desktop app
cargo xtask ci           # all local checks
```

The Android build needs the Android SDK and NDK, Rust's `*-linux-android` targets and
`cargo-ndk`; Gradle builds the Rust core by itself (`android/`).

## How it is made

Local Keys follows the same rules as every Local app: local files and no account, Rust only
(including the UI and the cryptography), one self-contained repository per app, governed
dependencies and releases built from a tag. Most of the code is written by AI coding agents from written plans, reviewed by the maintainer and held to the same checks
and CI. For a password manager we think you should know that, and judge it by what you can check:
the format, the crates it uses and the tests are all here. The reasons for each decision:
[How we make the Local apps](https://github.com/Styx-Studios/.github/blob/main/profile/README.md#how-we-make-the-local-apps).

## License

MIT or Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).
Other Local apps: [the full list](https://github.com/Styx-Studios).
