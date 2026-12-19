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
//! header). A crash, or a backup that cannot be replaced or deleted, leaves the mark; every unlock that opens
//! a vault whose salt is listed finishes the clean-up ([`resolve_pending`]). A vault whose salt is not listed
//! is still under a password from before the change (the change never reached the vault, or another copy
//! synced the mark before the vault): nothing is done and the mark stays for the copy that has the new vault.
//!
//! Order of [`save_rekeyed`], and what is on disk if it stops at each point:
//!
//! 1. the vault on disk is checked against what this session knows (as in `save_vault`): changed, nothing is
//!    written;
//! 2. the salt of the new vault is added to the mark (atomic write): failing, nothing is written; stopped
//!    after it, the mark names a salt no vault has yet, and nothing else changed;
//! 3. the new vault replaces the old one (atomic write): failing, the vault and `.bak` are as they were and the
//!    mark is put back as it was; stopped after it, the vault opens with the new password, the `.bak` with the
//!    old one, and the mark makes the next unlock finish the job;
//! 4. the vault is read back and compared: failing or different, the vault is not known to be good, so the
//!    old-password `.bak` (the only file known to be good) and the mark stay ([`RekeyCleanup::Unverified`]);
//! 5. the `.bak` is replaced by the new vault (atomic write), or deleted when it cannot be;
//! 6. temp files that earlier writes of the vault or of its `.bak` left behind are deleted: they may hold the
//!    vault under the old password. The names are matched exactly: `.<name>.<pid>-<n>.tmp` for the vault and
//!    its `.bak`, and `<vault>.tmp`, which versions up to 0.17.0 wrote the vault through. Only the temp files a
//!    write of this process holds right now are skipped (`vault_file::is_live_temp`), whatever the pid in the
//!    name: a dead process's pid can come back, and a temp file whose removal failed is dead too. Another
//!    process still writing one would be a second copy of the app saving the same vault with the old key at
//!    that very moment; its save then fails, which is what it should do;
//! 7. the mark is removed, once 5 and 6 left nothing behind.
//!
//! Not handled: a `.bak` that is a symbolic or hard link. The rename replaces the name in this folder, not the
//! file it pointed to, which keeps the old content; Local Keys never makes such links.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::crypto;
use crate::vault_file::{self, Known, SYSTEM, SaveError, Steps};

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
/// clean-up is done now, with `opened` as the backup. `None`: nothing pending for this vault.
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
/// lists the vault's salt, or a damaged mark sits beside a backup that is not of this vault. For the window,
/// when the vault's path is set or changes and after each clean-up, never at every frame.
pub fn cleanup_pending(path: &Path) -> bool {
    let current = header_salt(path).and_then(|found| match found {
        HeaderSalt::Salt(salt) => Some(salt),
        HeaderSalt::Unreadable => None,
    });
    match read_mark(path) {
        Mark::Absent => false,
        Mark::Listed(listed) => current.is_some_and(|salt| lists(&listed, &salt)),
        Mark::Damaged(_) => match header_salt(&vault_file::backup_path(path)) {
            None => false,
            Some(HeaderSalt::Salt(salt)) => current != Some(salt),
            Some(HeaderSalt::Unreadable) => true,
        },
    }
}

fn resolve_with(path: &Path, opened: &[u8], steps: &RekeySteps<'_>) -> Option<RekeyCleanup> {
    let salt = crypto::read_salt(opened).ok()?;
    match read_mark(path) {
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

/// A damaged mark proves nothing, so no file is touched: the backup may as well be the only copy of another
/// vault (the create dialog's "Replace" keeps one). With no backup, or one of this very vault (its salt), there
/// is nothing old beside the vault and the mark goes; otherwise the person decides.
fn damaged_mark(path: &Path, salt: &[u8; crypto::SALT_BYTES], reason: &str) -> RekeyCleanup {
    let backup = vault_file::backup_path(path);
    if header_salt(&backup).is_some_and(|found| found != HeaderSalt::Salt(*salt)) {
        return RekeyCleanup::Pending(vec![format!(
            "the mark of an unfinished password change is damaged ({reason}), so the backup '{}' was left as it is; it may open with an older password: if you do not need that backup, delete it and the mark",
            backup.display()
        )]);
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
    let names: Vec<String> = [path.to_path_buf(), vault_file::backup_path(path)]
        .iter()
        .filter_map(|target| target.file_name().map(|name| name.to_string_lossy().to_string()))
        .collect();
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => return vec![format!("cannot list '{}' for left-over temporary files: {error}", folder.display())],
    };
    let mut problems = Vec::new();

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                problems.push(format!("cannot list '{}' for left-over temporary files: {error}", folder.display()));
                continue;
            }
        };
        let candidate = entry.file_name().to_string_lossy().to_string();
        // Up to 0.17.0 the vault was written through `<vault>.tmp` (and its `.bak` copied with no temp file).
        let legacy = names.first().is_some_and(|vault| candidate.strip_suffix(".tmp") == Some(vault.as_str()));
        let orphan = (legacy || names.iter().any(|name| vault_file::is_temp_of(&candidate, name))) && !vault_file::is_live_temp(&entry.file_name());
        if !orphan {
            continue;
        }
        match fs::remove_file(entry.path()) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => problems.push(format!("the left-over temporary file '{}' could not be deleted: {error}", entry.path().display())),
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault_file::testing::{Scratch, disk_full, held, refused};

    const CHEAP: crypto::KdfParams = crypto::KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };

    fn sealed(password: &str) -> Vec<u8> {
        crypto::create_vault_with(password, b"{}", CHEAP).expect("test vault").0
    }

    fn opens(path: &Path, password: &str) -> bool {
        fs::read(path).is_ok_and(|bytes| crypto::decrypt_vault(password, &bytes).is_ok())
    }

    /// Two states of one vault under `password`, sealed by one session (one salt), as two ordinary saves are.
    fn two_states(password: &str) -> (Vec<u8>, Vec<u8>) {
        let (first, session) = crypto::create_vault_with(password, b"{}", CHEAP).expect("test vault");
        (first, session.seal(br#"{"items":[]}"#).expect("second state"))
    }

    /// The proven case: "Replace" in the create dialog kept the old vault X, the only copy of it, as `.bak`; a
    /// damaged mark (cut by a sync client, or planted) sits beside the new vault Y. Unlocking Y touches nothing.
    #[test]
    fn a_damaged_mark_never_overwrites_a_backup_of_another_vault() {
        let scratch = Scratch::new("rekey-damaged-other");
        let y = sealed("y");
        let path = scratch.vault(&y);
        let x = sealed("x");
        fs::write(vault_file::backup_path(&path), &x).expect("the replaced vault");
        fs::write(marker_path(&path), b"12345").expect("damaged mark");
        let result = resolve_pending(&path, &y);
        assert!(matches!(&result, Some(RekeyCleanup::Pending(reasons)) if reasons.len() == 1), "{result:?}");
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), x, "the only copy of X is kept");
        assert_eq!(fs::read(marker_path(&path)).expect("mark"), b"12345", "nothing is touched");
    }

    /// A damaged mark with a backup of this very vault (its salt): nothing old is there, so the mark goes.
    #[test]
    fn a_damaged_mark_beside_a_backup_of_this_vault_is_removed() {
        let scratch = Scratch::new("rekey-damaged-same");
        let (older, current) = two_states("y");
        let path = scratch.vault(&current);
        fs::write(vault_file::backup_path(&path), &older).expect("bak of an ordinary save");
        fs::write(marker_path(&path), b"12345").expect("damaged mark");
        assert_eq!(resolve_pending(&path, &current), Some(RekeyCleanup::Done));
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), older, "the previous good state is kept");
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"]);
    }

    /// A mark larger than any real one (a few salts) is not read whole at every unlock: it counts as damaged,
    /// even when it would list this vault's salt, and so touches nothing.
    #[test]
    fn an_oversized_mark_is_damaged_and_not_read() {
        let (_scratch, path, _) = old_vault("rekey-huge-mark");
        let new = sealed("new");
        fs::write(&path, &new).expect("vault rewritten");
        let mut listed = vec![0; 64 * 1024];
        listed.extend_from_slice(&crypto::read_salt(&new).expect("salt"));
        fs::write(marker_path(&path), &listed).expect("huge mark");
        let bak = fs::read(vault_file::backup_path(&path)).expect("bak");
        assert!(matches!(resolve_pending(&path, &new), Some(RekeyCleanup::Pending(_))));
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), bak, "nothing is touched");
    }

    /// What the window is told from the disk alone, case by case.
    #[test]
    fn a_pending_clean_up_is_read_from_the_disk() {
        let scratch = Scratch::new("rekey-pending");
        let (older, current) = two_states("new");
        let path = scratch.vault(&current);
        let backup = vault_file::backup_path(&path);
        assert!(!cleanup_pending(&path), "no mark");
        fs::write(marker_path(&path), crypto::read_salt(&current).expect("salt")).expect("mark");
        assert!(cleanup_pending(&path), "the mark lists this vault");
        fs::write(marker_path(&path), [9; crypto::SALT_BYTES]).expect("mark");
        assert!(!cleanup_pending(&path), "the mark lists another vault (the change has not reached this one)");
        fs::write(marker_path(&path), b"12345").expect("damaged mark");
        assert!(!cleanup_pending(&path), "damaged, no backup");
        fs::write(&backup, &older).expect("bak of this vault");
        assert!(!cleanup_pending(&path), "damaged, backup of this vault");
        fs::write(&backup, sealed("old")).expect("bak of another password");
        assert!(cleanup_pending(&path), "damaged, backup of another salt");
    }

    /// A damaged mark and no backup: nothing old is there, so the mark goes.
    #[test]
    fn a_damaged_mark_without_a_backup_is_removed() {
        let scratch = Scratch::new("rekey-damaged-none");
        let y = sealed("y");
        let path = scratch.vault(&y);
        fs::write(marker_path(&path), b"12345").expect("damaged mark");
        assert_eq!(resolve_pending(&path, &y), Some(RekeyCleanup::Done));
        assert_eq!(scratch.entries(), ["v.tkeys"]);
    }

    /// A valid mark whose clean-up stays pending (a temp file that cannot go): the backup already has this
    /// vault's salt (an ordinary save wrote it under the new password), so every unlock leaves it as it is
    /// instead of rewriting the previous good state with the current one.
    #[test]
    fn an_unlock_keeps_a_backup_that_already_has_the_new_password() {
        let scratch = Scratch::new("rekey-same-salt");
        let (older, current) = two_states("new");
        let path = scratch.vault(&current);
        fs::write(vault_file::backup_path(&path), &older).expect("bak of an ordinary save");
        fs::write(marker_path(&path), crypto::read_salt(&current).expect("salt")).expect("mark");
        let stuck = scratch.0.join(format!(".v.tkeys.{}-3.tmp", std::process::id().wrapping_add(1)));
        fs::create_dir(&stuck).expect("folder in the way");
        fs::write(stuck.join("inside"), b"keeps the folder").expect("fill folder");
        assert!(matches!(resolve_pending(&path, &current), Some(RekeyCleanup::Pending(_))));
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), older, "the previous good state is kept");
    }

    /// A vault under "old" with an older state, also under "old", in `.bak`.
    fn old_vault(tag: &str) -> (Scratch, PathBuf, Vec<u8>) {
        let scratch = Scratch::new(tag);
        let current = sealed("old");
        let path = scratch.vault(&current);
        fs::write(vault_file::backup_path(&path), sealed("old")).expect("seed bak");
        (scratch, path, current)
    }

    #[test]
    fn a_password_change_makes_the_backup_a_copy_of_the_new_vault() {
        let (scratch, path, current) = old_vault("rekey");
        let new = sealed("new");
        let rekeyed = save_rekeyed(&path, &new, Some(&Known::of(&current))).expect("rekey");
        assert_eq!(rekeyed, Rekeyed { known: Known::of(&new), cleanup: RekeyCleanup::Done });
        assert_eq!(fs::read(&path).expect("read"), new);
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), new);
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"], "the mark is gone");
    }

    /// Nothing known about the file (a change finishing after the vault was locked): the old `.bak` still goes.
    #[test]
    fn a_password_change_without_a_known_state_still_replaces_the_backup() {
        let (_scratch, path, _) = old_vault("rekey-unknown");
        let rekeyed = save_rekeyed(&path, &sealed("new"), None).expect("rekey");
        assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
        assert!(opens(&vault_file::backup_path(&path), "new"));
    }

    #[test]
    fn a_password_change_over_an_outside_change_writes_nothing() {
        let (scratch, path, current) = old_vault("rekey-outside");
        fs::write(&path, b"written by another program").expect("outside write");
        assert_eq!(save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))), Err(SaveError::ChangedOnDisk));
        assert_eq!(fs::read(&path).expect("read"), b"written by another program");
        assert!(opens(&vault_file::backup_path(&path), "old"));
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"], "no mark was made");
    }

    /// The mark cannot be written: the change does not start.
    #[test]
    fn a_mark_that_cannot_be_written_stops_the_change_before_anything_is_written() {
        for mark in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: held, ..SYSTEM }] {
            let (scratch, path, current) = old_vault("rekey-mark-fails");
            let steps = RekeySteps { mark: &mark, ..REAL };
            let result = rekey_with(&path, &sealed("new"), Some(&Known::of(&current)), &steps);
            assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
            assert_eq!(fs::read(&path).expect("read"), current);
            assert!(opens(&vault_file::backup_path(&path), "old"));
            assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"]);
        }
    }

    /// The vault's own write fails at any step (read-only folder, disk full, rename refused): the vault and the
    /// old `.bak` stay as they were, the mark is taken back and no temp file is left.
    #[test]
    fn a_password_change_whose_vault_write_fails_leaves_both_files_as_they_were() {
        for vault in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: held, ..SYSTEM }] {
            let (scratch, path, current) = old_vault("rekey-vault-fails");
            let steps = RekeySteps { vault: &vault, ..REAL };
            let result = rekey_with(&path, &sealed("new"), Some(&Known::of(&current)), &steps);
            assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
            assert_eq!(fs::read(&path).expect("read"), current);
            assert!(opens(&vault_file::backup_path(&path), "old"));
            assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"], "a temp file or the mark stayed behind");
        }
    }

    /// The vault was written but its backup cannot be (any step): the old-password `.bak` is deleted.
    #[test]
    fn a_backup_that_cannot_be_rewritten_after_a_password_change_is_deleted() {
        for backup in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: held, ..SYSTEM }] {
            let (scratch, path, current) = old_vault("rekey-bak-fails");
            let steps = RekeySteps { backup: &backup, ..REAL };
            let rekeyed = rekey_with(&path, &sealed("new"), Some(&Known::of(&current)), &steps).expect("rekey");
            assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
            assert!(opens(&path, "new"));
            assert_eq!(scratch.entries(), ["v.tkeys"]);
        }
    }

    /// Neither rewritten nor deleted: the vault is changed, the result says what is left and the mark stays.
    #[test]
    fn a_backup_that_can_be_neither_rewritten_nor_deleted_keeps_the_mark() {
        let scratch = Scratch::new("rekey-bak-stuck");
        let current = sealed("old");
        let path = scratch.vault(&current);
        // A folder holding a file where the `.bak` goes: on Windows the practical stand-in for a backup that can
        // be neither rewritten (the rename onto a folder fails) nor deleted (`remove_file` refuses a folder).
        fs::create_dir(vault_file::backup_path(&path)).expect("folder in the way");
        fs::write(vault_file::backup_path(&path).join("inside"), b"keeps the folder from being removed").expect("fill folder");
        let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
        assert!(matches!(&rekeyed.cleanup, RekeyCleanup::Pending(reasons) if reasons.len() == 1), "{rekeyed:?}");
        assert!(opens(&path, "new"));
        assert!(marker_path(&path).exists(), "the mark stays for the next unlock");
    }

    fn unreadable(_: &Path) -> io::Result<Vec<u8>> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "held by another program"))
    }

    fn other_bytes(_: &Path) -> io::Result<Vec<u8>> {
        Ok(b"written by another program right after".to_vec())
    }

    /// The vault was written but cannot be read back, or reads back other bytes: the result says so apart from a
    /// stuck backup, and the old-password backup (the only file known to be good) and the mark are kept.
    #[test]
    fn a_vault_that_cannot_be_checked_after_a_password_change_keeps_the_backup_and_the_mark() {
        for vault in [Steps { read: unreadable, ..SYSTEM }, Steps { read: other_bytes, ..SYSTEM }] {
            let (_scratch, path, current) = old_vault("rekey-unverified");
            let new = sealed("new");
            let steps = RekeySteps { vault: &vault, ..REAL };
            let rekeyed = rekey_with(&path, &new, Some(&Known::of(&current)), &steps).expect("the vault was written");
            assert!(matches!(rekeyed.cleanup, RekeyCleanup::Unverified(_)), "{rekeyed:?}");
            assert_eq!(fs::read(&path).expect("read"), new);
            assert!(opens(&vault_file::backup_path(&path), "old"), "the backup known to be good is kept");
            assert!(marker_path(&path).exists(), "the next unlock finishes the clean-up");
            assert_eq!(resolve_pending(&path, &new), Some(RekeyCleanup::Done));
            assert!(opens(&vault_file::backup_path(&path), "new"));
        }
    }

    /// Stopped after the mark, before the vault was rewritten: the vault is still under the old password, so an
    /// unlock (with the old password) does nothing: the backup of the older state stays, and so does the mark.
    #[test]
    fn an_unlock_after_a_change_cut_before_the_vault_was_rewritten_changes_nothing() {
        let (_scratch, path, current) = old_vault("rekey-cut-1");
        let new = sealed("new");
        fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&new).expect("salt"))).expect("mark");
        let bak = fs::read(vault_file::backup_path(&path)).expect("bak");
        assert_eq!(resolve_pending(&path, &current), None);
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), bak);
        assert!(marker_path(&path).exists());
    }

    /// Stopped after the vault was rewritten, before the backup: the unlock (with the new password) replaces the
    /// old-password backup and removes the mark.
    #[test]
    fn an_unlock_after_a_change_cut_after_the_vault_was_rewritten_finishes_it() {
        let (scratch, path, _) = old_vault("rekey-cut-2");
        let new = sealed("new");
        fs::write(&path, &new).expect("vault rewritten");
        fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&new).expect("salt"))).expect("mark");
        assert_eq!(resolve_pending(&path, &new), Some(RekeyCleanup::Done));
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), new);
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"]);
    }

    /// Stopped after the backup, before the mark went: the unlock only removes the mark.
    #[test]
    fn an_unlock_after_a_change_cut_before_the_mark_was_removed_removes_it() {
        let scratch = Scratch::new("rekey-cut-3");
        let new = sealed("new");
        let path = scratch.vault(&new);
        fs::write(vault_file::backup_path(&path), &new).expect("bak");
        fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&new).expect("salt"))).expect("mark");
        assert_eq!(resolve_pending(&path, &new), Some(RekeyCleanup::Done));
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"]);
    }

    /// Two changes in a row, the first left pending: the second lists both salts and finishing it clears all.
    #[test]
    fn a_second_change_finishes_what_the_first_left() {
        let (scratch, path, _) = old_vault("rekey-twice");
        let first = sealed("first");
        fs::write(&path, &first).expect("first change wrote the vault");
        fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&first).expect("salt"))).expect("mark");
        let listed = with_salt(Some(&fs::read(marker_path(&path)).expect("mark")), &[7; crypto::SALT_BYTES]);
        assert_eq!(listed.len(), 2 * crypto::SALT_BYTES, "a second salt is added");
        assert_eq!(with_salt(Some(&listed), &[7; crypto::SALT_BYTES]), listed, "a salt is listed once");
        let second = sealed("second");
        let rekeyed = save_rekeyed(&path, &second, Some(&Known::of(&first))).expect("second change");
        assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
        assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), second);
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"]);
    }

    /// Temp files a dead write left beside the vault may hold the old password: the change deletes them, in
    /// today's format (`.<name>.<pid>-<n>.tmp`, of the vault or of its `.bak`, from any process, this one's pid
    /// included: a dead process's pid can come back) and in the one up to 0.17.0 (`<vault>.tmp`). A temp file a
    /// write of this process still holds, and names that only look alike, stay.
    #[test]
    fn a_password_change_deletes_the_temp_files_dead_writes_left() {
        let (scratch, path, current) = old_vault("rekey-temps");
        let other = std::process::id().wrapping_add(1);
        let mine = std::process::id();
        let left =
            [format!(".v.tkeys.{other}-3.tmp"), format!(".v.tkeys.bak.{other}-0.tmp"), format!(".v.tkeys.{mine}-999999.tmp"), "v.tkeys.tmp".into()];
        let kept = [format!(".v.tkeys.{other}-3.tmp.keep"), format!(".w.tkeys.{other}-1.tmp"), "v.tkeys.bak.tmp".into(), "w.tkeys.tmp".into()];
        for name in left.iter().chain(&kept) {
            fs::write(scratch.0.join(name), sealed("old")).expect("seed temp");
        }
        let live = vault_file::testing::live_temp(&path);
        let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
        assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
        let mut expected: Vec<String> = kept.to_vec();
        expected.extend(["v.tkeys".to_string(), "v.tkeys.bak".to_string(), live.name()]);
        expected.sort();
        assert_eq!(scratch.entries(), expected, "the live temp file stays");
    }
    /// A left-over temp file that cannot be deleted (a folder with that name stands in for it) keeps the mark
    /// and is reported, so the window warns and the next unlock tries again.
    #[test]
    fn a_temp_file_that_cannot_be_deleted_keeps_the_mark() {
        let (scratch, path, current) = old_vault("rekey-temp-stuck");
        let stuck = scratch.0.join(format!(".v.tkeys.{}-3.tmp", std::process::id().wrapping_add(1)));
        fs::create_dir(&stuck).expect("folder in the way");
        fs::write(stuck.join("inside"), b"keeps the folder").expect("fill folder");
        let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
        assert!(matches!(&rekeyed.cleanup, RekeyCleanup::Pending(reasons) if reasons.len() == 1), "{rekeyed:?}");
        assert!(opens(&vault_file::backup_path(&path), "new"), "the backup was still replaced");
        assert!(marker_path(&path).exists());
    }

    /// Two vaults whose names share more than 40 characters, side by side: cleaning up after a password change of
    /// one never deletes a temp file that may be the other's, in the name format of the version that wrote it.
    #[test]
    fn a_temp_file_that_may_be_another_vaults_is_never_deleted() {
        let scratch = Scratch::new("rekey-long-names");
        let prefix = "a-vault-with-a-name-longer-than-forty-characters";
        let path = scratch.0.join(format!("{prefix}-one.tkeys"));
        let current = sealed("old");
        fs::write(&path, &current).expect("vault");
        let other = scratch.0.join(format!("{prefix}-two.tkeys"));
        let other_temp = vault_file::testing::live_temp(&other).name();
        let stem: String = prefix.chars().take(40).collect();
        // The format of 0.17.0 up to this change: the name cut at 40 characters, so it may be either vault's.
        let ambiguous = format!(".{stem}.{}-7.tmp", std::process::id().wrapping_add(1));
        for name in [&other_temp, &ambiguous] {
            fs::write(scratch.0.join(name), sealed("old")).expect("seed temp");
        }
        let mine = vault_file::testing::live_temp(&path).name();
        fs::write(scratch.0.join(&mine), sealed("old")).expect("a temp of this vault, left by a dead write");
        let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
        assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
        let entries = scratch.entries();
        assert!(entries.contains(&other_temp) && entries.contains(&ambiguous), "{entries:?}");
        assert!(!entries.contains(&mine), "this vault's own temp file goes: {entries:?}");
    }

    /// The temp name pattern is matched exactly: today's names with the target's tag, and the older untagged ones
    /// only when the name was not cut.
    #[test]
    fn only_exact_temp_names_are_taken_for_a_write_of_the_vault() {
        let tagged = vault_file::temp_name("v.tkeys", 1);
        assert!(vault_file::is_temp_of(&tagged, "v.tkeys"));
        assert!(!vault_file::is_temp_of(&tagged, "w.tkeys"));
        assert!(vault_file::is_temp_of(".v.tkeys.12-3.tmp", "v.tkeys"));
        assert!(!vault_file::is_temp_of(".v.tkeys.bak.12-3.tmp", "v.tkeys"));
        assert!(!vault_file::is_temp_of(".v.tkeys.12-.tmp", "v.tkeys"));
        assert!(!vault_file::is_temp_of(".v.tkeys.a2-3.tmp", "v.tkeys"));
        assert!(!vault_file::is_temp_of("v.tkeys.12-3.tmp", "v.tkeys"));
        let long = "a-vault-with-a-name-longer-than-forty-characters.tkeys";
        let stem: String = long.chars().take(40).collect();
        assert!(!vault_file::is_temp_of(&format!(".{stem}.7-1.tmp"), long), "a cut untagged name may be another target's");
    }

    /// No mark: an unlock does nothing (the `.bak` of a vault replaced from the create dialog is kept).
    #[test]
    fn an_unlock_without_a_mark_leaves_the_backup_alone() {
        let (_scratch, path, current) = old_vault("rekey-none");
        fs::write(vault_file::backup_path(&path), sealed("another vault")).expect("bak of a replaced vault");
        assert_eq!(resolve_pending(&path, &current), None);
        assert!(opens(&vault_file::backup_path(&path), "another vault"));
    }
}
