# Local Keys roadmap

The honest state of the app: what is known to be missing or weak, and what is planned. Release notes
list what changed in each version.

## Before 1.0

- **Merge two vaults into one.** Today the app merges two copies of the *same* vault; joining a
  different vault into yours is planned.
- **Select several entries at once** (to delete them after a bad or duplicated import).
- **Attachments panel in a narrow window:** on the desktop, at about 500 px wide, the panel opens
  shifted to the left and its title, file names and "Add attachment" button are cut off.
- A security review round (signing, release keys, the Android developer verification) and an
  interface round on desktop and Android.

## Known gaps

- **A vault changed on disk is noticed only at the next save** on the desktop: until you change something,
  the window keeps showing the version it opened (the save then merges the two).
- **What closing the desktop app still loses:**
  - An update waits for open forms, dialogs, jobs and saves. A password typed to unlock the vault doesn't hold it.
  - Exit (tray or command palette) saves the vault first, and keeps the app open if that fails. It doesn't ask about
    an open form: what was typed in it is lost.
  - When Windows signs out or shuts down, the app waits for the vault's last changes to be written, up to 2 seconds each
    of the two times Windows asks. That limit is for the writing. Copying the vault before it, and joining a version
    that changed on disk, have none, and with a very large vault Windows may end the app first. A save cut short is
    lost, and the vault on disk is then the previous one. An open form is lost, and so is a job that had not finished
    (an export, a change of the master password not written yet).
  - Each of these clears a copied password from the clipboard, if it is still there. A crash, or the app ended from the
    Task Manager, doesn't.
- **Error messages from the core** (wrong password, unreadable file) are still in Portuguese inside the
  code instead of going through the translation catalog.
- **"Delete"** on the desktop actually moves the entry to the trash; the label should say so, as
  Android's does.
- **Android, not yet verified on real devices in every case:** passkeys on real websites, the import
  from another password manager through Credential Exchange, and the minified release build with the
  native core.
- **Android still has Kotlin copies** of the generator, the merge, TOTP and the importers; only the
  vault format and cryptography run on the shared Rust core so far.
- **Android target SDK and AndroidX** are behind the current versions.
- **Languages:** English and Portuguese on Android; English, Portuguese and Spanish on the desktop.

## Planned

- Move the rest of the Android logic (generator, merge, TOTP, importers) to the Rust core.
- Receive passkeys exported by other managers (the Credential Exchange protocol), which needs Local
  Keys to become a full passkey provider on Android.
