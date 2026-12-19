//! The save of a master-password change, and the clean-up that keeps no file beside the vault opening with
//! the old password.
//!
//! A password change alters the key, not the content: the "previous good state" is the same vault, so the
//! `.bak` becomes a copy of the re-encrypted file instead of the old-password file
//! [`crate::vault_file::save_vault`] would keep.
//!
//! The change is recorded in a mark beside the vault, `<file>.rekey`, before the vault is rewritten, and the
//! mark is removed only once the clean-up is done. The mark lists the salts of the vaults written by changes
//! whose clean-up is not finished (every change draws a new salt; a salt is not secret, it is in every
//! header; every save of a session keeps the session's salt). A crash, or a file that cannot be replaced or
//! deleted, leaves the mark; every unlock that opens a vault whose salt is listed finishes the clean-up
//! ([`resolve_pending`]). A vault whose salt is not listed is still under a password from before the change
//! (the change never reached the vault, or another copy synced the mark before the vault): nothing is done and
//! the mark stays for the copy that has the new vault. The window learns from the disk alone whether a
//! clean-up is pending ([`cleanup_pending`]).
//!
//! The clean-up replaces a backup only when a valid mark lists the vault's salt and the backup is not of this
//! vault (another salt, or a header that cannot be read): a backup with the vault's salt is the previous good
//! state under the new password and stays. A damaged mark (not a list of salts, a folder, unreadable, larger
//! than 64 KiB) proves nothing, so it touches no backup: the backup may be the only copy of another vault (the
//! create dialog's "Replace" keeps one). It goes when there is no backup or one of this vault, and after the
//! temp files of dead writes (step 6) are gone; otherwise the clean-up stays pending and the person decides.
//!
//! Order of [`save_rekeyed`], and what is on disk if it stops at each point:
//!
//! 1. the vault on disk is checked against what this session knows (as in `save_vault`): changed, nothing is
//!    written;
//! 2. the salt of the new vault is added to the mark (atomic write; a damaged mark is replaced): failing,
//!    nothing is written; stopped after it, the mark names a salt no vault has yet, and nothing else changed;
//! 3. the new vault replaces the old one (atomic write): failing, the vault and `.bak` are as they were and the
//!    mark is put back as it was; stopped after it, the vault opens with the new password, the `.bak` with the
//!    old one, and the mark makes the next unlock finish the job;
//! 4. the vault is read back and compared: failing or different, the vault is not known to be good, so the
//!    old-password `.bak` (the only file known to be good) and the mark stay ([`RekeyCleanup::Unverified`]);
//! 5. the `.bak` is replaced by the new vault (atomic write), or deleted when it cannot be;
//! 6. temp files that earlier writes of the vault or of its `.bak` left behind are deleted: they may hold the
//!    vault under the old password. Names are matched exactly and never deleted when they may be another
//!    target's: `.<stem>.<tag>.<pid>-<n>.tmp` (today's, the tag tells the whole name), `<vault>.tmp` (versions
//!    up to 0.16 wrote the vault through it) and `.<stem>.<pid>-<n>.tmp` (0.17.x, before the tag). That last one
//!    is ours alone for a name shorter than 40 characters; for a longer one, cut to the same stem as any name
//!    that starts alike, it goes only when no other file in the folder starts with those 40 characters (this
//!    vault, its `.bak`, its mark, its legacy `<vault>.tmp` and temp files aside), and is otherwise left and
//!    reported (`Pending`). Only the temp files a write of this process holds right now are skipped
//!    (`vault_file::is_live_temp`), whatever the pid in the name: a dead process's pid can come back, and a temp
//!    file whose removal failed is dead too. Another process still writing one would be a second copy of the
//!    app saving the same vault with the old key at that very moment; its save then fails, as it should;
//! 7. the mark is removed, once 5 and 6 left nothing behind.
//!
//! Not handled: a `.bak` that is a symbolic or hard link (the rename replaces the name in this folder, not the
//! file it pointed to, which keeps the old content; Local Keys never makes such links), and a change made on
//! another device and received through sync, which brings no mark: this device's `.bak` keeps the old password
//! until its next save here replaces it.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::crypto;
use crate::vault_file::{self, Known, SYSTEM, SaveError, Steps, TempOf};

/// Where the mark of an unfinished master-password change lives: `<file>.rekey` beside the vault.
pub fn marker_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.rekey", path.display()))
}

/// How far the clean-up after a master-password change got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RekeyCleanup {
    /// The `.bak` holds the new vault (or is gone) and the mark is removed.
    Done,
    /// Something beside the vault may still open with the old password; the mark stays and the next unlock
    /// tries again. The reasons are for the window.
    Pending(Vec<String>),
    /// The new vault was written but reading it back failed or gave other bytes: it is not known to be good,
    /// so the old-password backup, the only file known to be good, was kept, and so was the mark (the next
    /// unlock with the new password, which proves the vault good, finishes the clean-up). The reason is for
    /// the window.
    Unverified(String),
}

/// The result of [`save_rekeyed`]: the fingerprint of the vault now on disk and how far the clean-up got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rekeyed {
    pub known: Known,
    pub cleanup: RekeyCleanup,
}

/// The filesystem steps of the mark, of the vault and of its backup (a test makes one of them fail).
struct RekeySteps<'a> {
    mark: &'a Steps,
    vault: &'a Steps,
    backup: &'a Steps,
}

const REAL: RekeySteps<'static> = RekeySteps { mark: &SYSTEM, vault: &SYSTEM, backup: &SYSTEM };

/// Saves the vault re-encrypted under a NEW master password (`bytes`, a whole `.tkeys` file) and cleans up
/// what beside it opens with the old one (the order is in the module's notes). `expect` is what this session
/// knows the file holds (`None`: nothing, no check). Err: nothing changed on disk.
pub fn save_rekeyed(path: &Path, bytes: &[u8], expect: Option<&Known>) -> Result<Rekeyed, SaveError> {
    rekey_with(path, bytes, expect, &REAL)
}

/// After an unlock: `opened` are the bytes of the vault at `path` that just decrypted. When a change of the
/// master password that wrote this vault left its clean-up unfinished (its mark lists this vault's salt), the
/// clean-up is done now, with `opened` as the backup; a `.bak` that already has this vault's salt (an ordinary
/// save wrote it) is kept as it is. A damaged mark replaces no backup (see `damaged_mark`). `None`: no mark, or
/// the vault on disk no longer has the salt of `opened` (it changed since the unlock), so nothing was touched.
pub fn resolve_pending(path: &Path, opened: &[u8]) -> Option<RekeyCleanup> {
    resolve_with(path, opened, &REAL)
}

fn rekey_with(path: &Path, bytes: &[u8], expect: Option<&Known>, steps: &RekeySteps<'_>) -> Result<Rekeyed, SaveError> {
    let salt = crypto::read_salt(bytes).map_err(|error| SaveError::Io(format!("the re-encrypted vault is not a vault file: {error}")))?;
    if let Some(expect) = expect {
        match fs::read(path) {
            Ok(current) if Known::of(&current) != *expect => return Err(SaveError::ChangedOnDisk),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(SaveError::Io(format!("cannot read '{}' before saving: {error}", path.display()))),
        }
    }
    let marker = marker_path(path);
    // A damaged mark is replaced by a list of this change's salt: this change cleans up whatever is beside the
    // vault (a mark that cannot be replaced, a folder, stops the change here).
    // What to put back if the vault cannot be written: the mark as it was (a damaged one too, when it is small).
    let before = match read_mark(path) {
        Mark::Listed(listed) => Some(listed),
        Mark::Absent => None,
        Mark::Damaged(_) => fs::metadata(&marker).ok().filter(|meta| meta.is_file() && meta.len() <= MARK_CAP).and_then(|_| fs::read(&marker).ok()),
    };
    vault_file::write_with(&marker, &with_salt(before.as_deref(), &salt), steps.mark)
        .map_err(|error| SaveError::Io(format!("cannot write '{}': {error}; nothing was written", marker.display())))?;
    if let Err(error) = vault_file::write_with(path, bytes, steps.vault) {
        let mut message = format!("cannot save '{}': {error}; the file on disk was left unchanged", path.display());
        if let Err(undo) = put_back(&marker, before.as_deref()) {
            message.push_str(&format!("; {undo}"));
        }
        return Err(SaveError::Io(message));
    }
    let known = Known::of(bytes);
    let checked = match (steps.vault.read)(path) {
        Ok(written) if written == bytes => Ok(()),
        Ok(_) => Err(format!("'{}' changed right after it was written", path.display())),
        Err(error) => Err(format!("cannot read '{}' back: {error}", path.display())),
    };
    if let Err(reason) = checked {
        return Ok(Rekeyed { known, cleanup: RekeyCleanup::Unverified(reason) });
    }
    Ok(Rekeyed { known, cleanup: clean_up(path, bytes, steps) })
}

/// Whether the clean-up after a master-password change of the vault at `path` is unfinished, from what is on
/// disk only (the vault's header, the mark, the backup's header; nothing is decrypted or written): the mark
/// lists the vault's salt, or a damaged mark sits beside a backup that is not of this vault or beside temp files of
/// dead writes. The mark is read first; with none, nothing else is. For the window, off its thread, when the
/// vault's path is set or changes and after each clean-up, never at every frame.
pub fn cleanup_pending(path: &Path) -> bool {
    pending_with(path, header_salt)
}

/// Whether a mark sits beside the vault at `path`, damaged or not (only the mark is read): then the vault that just
/// opened goes to [`resolve_pending`], which settles every case, a damaged mark included.
pub fn has_mark(path: &Path) -> bool {
    !matches!(read_mark(path), Mark::Absent)
}

/// [`cleanup_pending`] with the header reader as a parameter (a test proves the vault is not read).
fn pending_with(path: &Path, header_salt: fn(&Path) -> Option<HeaderSalt>) -> bool {
    // The mark first: with none, nothing else is read (the vault may sit in a folder that hangs on access).
    let mark = read_mark(path);
    if matches!(mark, Mark::Absent) {
        return false;
    }
    let current = header_salt(path).and_then(|found| match found {
        HeaderSalt::Salt(salt) => Some(salt),
        HeaderSalt::Unreadable => None,
    });
    match mark {
        Mark::Absent => false,
        Mark::Listed(listed) => current.is_some_and(|salt| lists(&listed, &salt)),
        // What the clean-up of a damaged mark would leave: a backup of another vault, or temp files of dead writes.
        Mark::Damaged(_) => match header_salt(&vault_file::backup_path(path)) {
            None => has_orphan_temps(path),
            Some(HeaderSalt::Salt(salt)) => current != Some(salt) || has_orphan_temps(path),
            Some(HeaderSalt::Unreadable) => true,
        },
    }
}

fn resolve_with(path: &Path, opened: &[u8], steps: &RekeySteps<'_>) -> Option<RekeyCleanup> {
    let salt = crypto::read_salt(opened).ok()?;
    let mark = read_mark(path);
    if matches!(mark, Mark::Absent) {
        return None;
    }
    // The clean-up may run a while after the unlock (it waits its turn on the write thread): when the vault on
    // disk is no longer the one that opened (another salt, or gone), `opened` proves nothing and nothing is touched.
    if header_salt(path) != Some(HeaderSalt::Salt(salt)) {
        return None;
    }
    match mark {
        Mark::Absent => None,
        Mark::Listed(listed) => lists(&listed, &salt).then(|| clean_up(path, opened, steps)),
        Mark::Damaged(reason) => Some(damaged_mark(path, &salt, &reason)),
    }
}

/// What the mark beside a vault holds.
enum Mark {
    Absent,
    /// A list of salts.
    Listed(Vec<u8>),
    /// Not a list of salts, or unreadable (the reason says which): it proves nothing about the backup.
    Damaged(String),
}

/// The largest mark read: thousands of salts, far more than any real one. A larger file is damaged and is not
/// read (it would be read at every unlock).
const MARK_CAP: u64 = 64 * 1024;

fn read_mark(path: &Path) -> Mark {
    let marker = marker_path(path);
    match fs::metadata(&marker) {
        Ok(meta) if !meta.is_file() => return Mark::Damaged(format!("'{}' is not a file", marker.display())),
        Ok(meta) if meta.len() > MARK_CAP => return Mark::Damaged(format!("'{}' is larger than any mark", marker.display())),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Mark::Absent,
        Err(error) => return Mark::Damaged(format!("cannot read '{}': {error}", marker.display())),
    }
    match fs::read(&marker) {
        Ok(listed) if listed.len() % crypto::SALT_BYTES == 0 => Mark::Listed(listed),
        Ok(_) => Mark::Damaged(format!("'{}' is not a list of salts", marker.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Mark::Absent,
        Err(error) => Mark::Damaged(format!("cannot read '{}': {error}", marker.display())),
    }
}

/// A damaged mark proves nothing, so the backup is not touched: it may as well be the only copy of another vault
/// (the create dialog's "Replace" keeps one). With no backup, or one of this very vault (its salt), the temp files
/// of dead writes go and then the mark; whatever is left keeps the mark and the person decides.
fn damaged_mark(path: &Path, salt: &[u8; crypto::SALT_BYTES], reason: &str) -> RekeyCleanup {
    let backup = vault_file::backup_path(path);
    if header_salt(&backup).is_some_and(|found| found != HeaderSalt::Salt(*salt)) {
        return RekeyCleanup::Pending(vec![format!(
            "the mark of an unfinished password change is damaged ({reason}), so the backup '{}' was left as it is; it may open with an older password: if you do not need that backup, delete it and the mark",
            backup.display()
        )]);
    }
    // Temp files of dead writes may hold the vault under the old password: the mark goes only after them.
    let left = remove_orphan_temps(path);
    if !left.is_empty() {
        return RekeyCleanup::Pending(left);
    }
    let marker = marker_path(path);
    match fs::remove_file(&marker) {
        Ok(()) => RekeyCleanup::Done,
        Err(error) if error.kind() == io::ErrorKind::NotFound => RekeyCleanup::Done,
        Err(error) => RekeyCleanup::Pending(vec![format!("the damaged mark '{}' could not be removed ({reason}): {error}", marker.display())]),
    }
}

/// The salt in the header of the file at `file`: `None` when there is no file.
#[derive(Debug, PartialEq, Eq)]
enum HeaderSalt {
    Salt([u8; crypto::SALT_BYTES]),
    /// A header that cannot be read (not a vault, a folder, refused).
    Unreadable,
}

fn header_salt(file: &Path) -> Option<HeaderSalt> {
    use std::io::Read;
    // The header is at the start: no need to read a large vault whole.
    let mut header = Vec::with_capacity(HEADER_BYTES);
    let read = fs::File::open(file).and_then(|file| file.take(HEADER_BYTES as u64).read_to_end(&mut header));
    match read {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(HeaderSalt::Unreadable),
        Ok(_) => Some(crypto::read_salt(&header).map_or(HeaderSalt::Unreadable, HeaderSalt::Salt)),
    }
}

/// Enough of a `.tkeys` file to hold its header.
const HEADER_BYTES: usize = 64;

/// The mark's list with `salt` in it (once). A damaged list is replaced.
fn with_salt(before: Option<&[u8]>, salt: &[u8]) -> Vec<u8> {
    let mut listed = before.filter(|listed| listed.len() % crypto::SALT_BYTES == 0).map(<[u8]>::to_vec).unwrap_or_default();
    if !lists(&listed, salt) {
        listed.extend_from_slice(salt);
    }
    listed
}

/// Whether the mark's list holds salt.
fn lists(listed: &[u8], salt: &[u8]) -> bool {
    listed.as_chunks::<{ crypto::SALT_BYTES }>().0.iter().any(|listed| listed.as_slice() == salt)
}

/// The vault write failed: the mark goes back to what it was (or away). Err: what could not be undone.
fn put_back(marker: &Path, before: Option<&[u8]>) -> Result<(), String> {
    let undone = match before {
        Some(listed) => vault_file::write_with(marker, listed, &SYSTEM),
        None => fs::remove_file(marker).or_else(|error| if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }),
    };
    undone.map_err(|error| format!("the mark '{}' could not be put back: {error}", marker.display()))
}

/// The vault at `path` holds `good` (checked): the `.bak` becomes a copy of it, or is deleted, and then the mark
/// goes.
fn clean_up(path: &Path, good: &[u8], steps: &RekeySteps<'_>) -> RekeyCleanup {
    let mut problems = Vec::new();
    let backup = vault_file::backup_path(path);
    // A backup with the salt of the vault was written under the new password (every save of a session keeps the
    // session's salt): it is the previous good state and stays. Any other backup, or none, is replaced.
    let current = crypto::read_salt(good).ok().map(HeaderSalt::Salt);
    let keep = current.is_some() && header_salt(&backup) == current;
    if !keep && let Err(write_error) = vault_file::write_with(&backup, good, steps.backup) {
        match fs::remove_file(&backup) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(remove_error) => {
                problems.push(format!("the backup '{}' could not be replaced ({write_error}) nor deleted ({remove_error})", backup.display()));
            }
        }
    }
    problems.extend(remove_orphan_temps(path));
    if problems.is_empty() {
        let marker = marker_path(path);
        match fs::remove_file(&marker) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => problems.push(format!("the mark '{}' could not be removed: {error}", marker.display())),
        }
    }
    if problems.is_empty() { RekeyCleanup::Done } else { RekeyCleanup::Pending(problems) }
}

/// Deletes the temp files of writes of the vault at `path` and of its `.bak` that another process left (see
/// step 6 in the module's notes). Returns what could not be deleted or listed.
fn remove_orphan_temps(path: &Path) -> Vec<String> {
    sweep_temps(path, |file| fs::remove_file(file))
}

/// Whether such temp files are there (or the folder cannot be listed), deleting nothing: for the window's check.
fn has_orphan_temps(path: &Path) -> bool {
    !sweep_temps(path, |_| Err(io::Error::other("left for the clean-up"))).is_empty()
}

fn sweep_temps(path: &Path, remove: fn(&Path) -> io::Result<()>) -> Vec<String> {
    let names: Vec<String> = [path.to_path_buf(), vault_file::backup_path(path)]
        .iter()
        .filter_map(|target| target.file_name().map(|name| name.to_string_lossy().to_string()))
        .collect();
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let mut listed = Vec::new();
    let mut problems = Vec::new();
    match fs::read_dir(&folder) {
        Ok(entries) => {
            for entry in entries {
                match entry {
                    Ok(entry) => listed.push(entry.file_name().to_string_lossy().to_string()),
                    Err(error) => problems.push(format!("cannot list '{}' for left-over temporary files: {error}", folder.display())),
                }
            }
        }
        Err(error) => return vec![format!("cannot list '{}' for left-over temporary files: {error}", folder.display())],
    }
    // This vault's own files, never taken for the other target of a cut temp name: the vault, its `.bak`, its mark
    // and its legacy `<vault>.tmp` (gone in this same pass, but listed before it went).
    let ours: Vec<String> = names
        .iter()
        .cloned()
        .chain(marker_path(path).file_name().map(|name| name.to_string_lossy().to_string()))
        .chain(names.first().map(|vault| format!("{vault}.tmp")))
        .collect();
    for candidate in &listed {
        // Up to 0.16 the vault was written through `<vault>.tmp` (and its `.bak` copied with no temp file).
        let legacy = names.first().is_some_and(|vault| candidate.strip_suffix(".tmp") == Some(vault.as_str()));
        let found = names.iter().map(|name| vault_file::temp_of(candidate, name)).fold(TempOf::No, |best, next| match (best, next) {
            (TempOf::Yes, _) | (_, TempOf::Yes) => TempOf::Yes,
            (TempOf::Ambiguous, _) | (_, TempOf::Ambiguous) => TempOf::Ambiguous,
            _ => TempOf::No,
        });
        let found = if legacy { TempOf::Yes } else { found };
        if found == TempOf::No || vault_file::is_live_temp(std::ffi::OsStr::new(candidate)) {
            continue;
        }
        let file = folder.join(candidate);
        // A cut name: another file whose name starts with the same 40 characters (not this vault, its backup, its
        // mark or a temp file) may be the target it was written for.
        if found == TempOf::Ambiguous
            && let Some(target) = names.iter().find(|name| vault_file::temp_of(candidate, name) == TempOf::Ambiguous)
        {
            let stem = vault_file::temp_stem(target);
            let is_temp = |name: &str| name.starts_with('.') && name.ends_with(".tmp");
            if let Some(other) = listed.iter().find(|name| name.starts_with(&stem) && !ours.contains(name) && !is_temp(name)) {
                problems.push(format!(
                    "the left-over temporary file '{}' may be of '{other}' (both names start with the same 40 characters), so it was left: if it is not that file's, delete it",
                    file.display()
                ));
                continue;
            }
        }
        match remove(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => problems.push(format!("the left-over temporary file '{}' could not be deleted: {error}", file.display())),
        }
    }
    problems
}

#[cfg(test)]
#[path = "rekey_tests.rs"]
mod tests;
