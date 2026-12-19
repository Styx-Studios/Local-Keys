//! Writing the `.tkeys` file: atomic replacement, the `.bak` of the last good state, and the check that
//! no other program changed the file since this session read or wrote it.
//!
//! - [`atomic_write`] stages the bytes in a temp file of its own beside the target (unique name), forces
//!   them to disk (`sync_all`), then renames it over the target. A failure is an error and the target is
//!   left as it was; the temp file is removed. On Windows a rename refused because another program (a
//!   sync client, an antivirus) holds the target for a moment is tried again a few times.
//! - [`save_vault`] is the save of the OPEN vault. Before writing it reads the file on disk and compares it
//!   with what this session last read (and decrypted) or wrote there ([`Known`]). If it differs, another
//!   program changed it: nothing is written ([`SaveError::ChangedOnDisk`]) and the caller keeps its
//!   changes in memory (the app then joins that version with its own through [`crate::disk_merge`] and
//!   saves the joined vault, with the version it read as the known state). If it is the same, those bytes are known to be a good vault, and only then they
//!   become `<file>.bak`; a corrupt current file can therefore never replace a good backup. A `.bak` that
//!   cannot be written fails the save: a save that would silently run without its backup is not done.
//! - [`save_rekeyed`] is the save of a master-password change. The old file is NOT kept: a `.bak` that opens
//!   with the old password would undo the change. Once the re-encrypted vault is written and read back, the
//!   `.bak` becomes a copy of it (or is deleted when it cannot be rewritten).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// What this session knows the vault file holds: its length and SHA-256.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Known {
    len: u64,
    digest: [u8; 32],
}

impl Known {
    /// The fingerprint of `bytes` (the file as read, or as just written).
    pub fn of(bytes: &[u8]) -> Self {
        Known { len: bytes.len() as u64, digest: Sha256::digest(bytes).into() }
    }
}

/// Why [`save_vault`] did not write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The file on disk is not what this session last read or wrote: another program changed it.
    ChangedOnDisk,
    /// The filesystem refused (the message says what); the file on disk was left as it was.
    Io(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::ChangedOnDisk => f.write_str("the vault file changed on disk"),
            SaveError::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SaveError {}

/// Where the backup of `path` lives: `<file>.bak` beside it.
pub fn backup_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", path.display()))
}

/// Saves the open vault: `bytes` replace the file at `path`, the previous good state goes to `.bak`.
///
/// `expect` is what this session last read or wrote at `path`. With it, a file that differs is not
/// overwritten ([`SaveError::ChangedOnDisk`]) and a file that matches becomes the `.bak`. Without it
/// (nothing known about the file) no `.bak` is made: an unverified file must not replace a good backup.
/// A file that is gone is written again (there is nothing on disk to lose). Returns the fingerprint of
/// what is now on disk, for the next save.
pub fn save_vault(path: &Path, bytes: &[u8], expect: Option<&Known>) -> Result<Known, SaveError> {
    let current = match fs::read(path) {
        Ok(current) => Some(current),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(SaveError::Io(format!("cannot read '{}' before saving: {error}", path.display()))),
    };
    if let (Some(expect), Some(current)) = (expect, current) {
        if Known::of(&current) != *expect {
            return Err(SaveError::ChangedOnDisk);
        }
        let backup = backup_path(path);
        atomic_write(&backup, &current).map_err(|error| SaveError::Io(format!("cannot write the backup '{}': {error}", backup.display())))?;
    }
    atomic_write(path, bytes).map_err(SaveError::Io)?;
    Ok(Known::of(bytes))
}

/// What became of `<file>.bak` after [`save_rekeyed`] wrote the vault under its new password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RekeyBackup {
    /// The `.bak` holds the re-encrypted vault (the same bytes as the vault): it opens with the new password.
    Replaced,
    /// The `.bak` could not be rewritten and was deleted instead (or there was none to delete).
    Removed,
    /// The `.bak` could be neither rewritten nor deleted: a file that opens with the OLD password is still
    /// beside the vault. The message says why; the caller must tell the person.
    Stale(String),
}

/// The result of [`save_rekeyed`]: the fingerprint of the vault now on disk and what became of the backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rekeyed {
    pub known: Known,
    pub backup: RekeyBackup,
}

/// Saves the vault re-encrypted under a NEW master password (`bytes`) and makes sure no backup encrypted with
/// the old one stays beside it.
///
/// A password change alters the key, not the content: the "previous good state" is the same vault, so the
/// `.bak` becomes a copy of the re-encrypted file instead of the old-password file [`save_vault`] would keep.
/// The order keeps one good file on disk at every point:
///
/// 1. the file on disk is checked against `expect` (as in [`save_vault`]; nothing known, no check);
/// 2. `bytes` replace the vault atomically (on failure the vault and the old `.bak` are as they were);
/// 3. the vault is read back and compared with `bytes`;
/// 4. only then the `.bak` is replaced atomically by `bytes`; if that fails it is deleted; if that fails too,
///    [`RekeyBackup::Stale`] says so. A read-back that fails or differs leaves the `.bak` as it was (Stale).
///
/// A crash between 2 and 4 leaves the vault under the new password and the old `.bak`; the next ordinary
/// save replaces that `.bak` with the new-password file.
pub fn save_rekeyed(path: &Path, bytes: &[u8], expect: Option<&Known>) -> Result<Rekeyed, SaveError> {
    rekey_with(path, bytes, expect, &SYSTEM, &SYSTEM)
}

fn rekey_with(path: &Path, bytes: &[u8], expect: Option<&Known>, vault_steps: &Steps, backup_steps: &Steps) -> Result<Rekeyed, SaveError> {
    if let Some(expect) = expect {
        match fs::read(path) {
            Ok(current) if Known::of(&current) != *expect => return Err(SaveError::ChangedOnDisk),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(SaveError::Io(format!("cannot read '{}' before saving: {error}", path.display()))),
        }
    }
    write_with(path, bytes, vault_steps)
        .map_err(|error| SaveError::Io(format!("cannot save '{}': {error}; the file on disk was left unchanged", path.display())))?;
    let known = Known::of(bytes);
    let backup = backup_path(path);
    let checked = match fs::read(path) {
        Ok(written) if written == bytes => Ok(()),
        Ok(_) => Err(format!("'{}' changed right after it was written", path.display())),
        Err(error) => Err(format!("cannot read '{}' back: {error}", path.display())),
    };
    if let Err(reason) = checked {
        return Ok(Rekeyed { known, backup: RekeyBackup::Stale(format!("{reason}; the backup '{}' was left as it was", backup.display())) });
    }
    let backup_state = match write_with(&backup, bytes, backup_steps) {
        Ok(()) => RekeyBackup::Replaced,
        Err(write_error) => match fs::remove_file(&backup) {
            Ok(()) => RekeyBackup::Removed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => RekeyBackup::Removed,
            Err(remove_error) => {
                RekeyBackup::Stale(format!("the backup '{}' could not be replaced ({write_error}) nor deleted ({remove_error})", backup.display()))
            }
        },
    };
    Ok(Rekeyed { known, backup: backup_state })
}

/// Writes `bytes` to `path` through a synced temp file and a rename. On error the file that was at
/// `path` is untouched and no temp file is left behind.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_with(path, bytes, &SYSTEM).map_err(|error| format!("cannot save '{}': {error}; the file on disk was left unchanged", path.display()))
}

/// How many times a rename refused by a busy target is tried again, and the base pause between tries
/// (it grows with each one: 40, 80, 120, 160 ms).
const RENAME_RETRIES: u32 = 4;
const RENAME_PAUSE: Duration = Duration::from_millis(40);

/// The filesystem steps of a write, as plain function pointers so a test can make one fail.
struct Steps {
    create: fn(&Path) -> io::Result<File>,
    fill: fn(&mut File, &[u8]) -> io::Result<()>,
    rename: fn(&Path, &Path) -> io::Result<()>,
}

const SYSTEM: Steps = Steps { create: create_new, fill: fill_and_sync, rename: |from, to| fs::rename(from, to) };

fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn fill_and_sync(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    // On disk before the rename makes them the vault: a power cut right after must not leave a file
    // that names blocks never written.
    file.sync_all()
}

fn write_with(path: &Path, bytes: &[u8], steps: &Steps) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file path"))?.to_string_lossy().to_string();
    let mut staged = Staged::create(path, &name, steps)?;
    let file = staged.file.as_mut().ok_or_else(|| io::Error::other("the temporary file is closed"))?;
    (steps.fill)(file, bytes)?;
    staged.commit(path, steps)?;
    sync_parent(path);
    Ok(())
}

/// A temp file this write owns. Dropped before the rename succeeded, it is removed.
struct Staged {
    path: PathBuf,
    file: Option<File>,
    committed: bool,
}

impl Staged {
    fn create(target: &Path, name: &str, steps: &Steps) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A short stem: the temp name must still fit when the target's name is near the limit.
        let stem: String = name.chars().take(40).collect();
        let mut last = io::Error::new(io::ErrorKind::AlreadyExists, "no free temporary file name");
        for _ in 0..64 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = target.with_file_name(format!(".{stem}.{}-{id}.tmp", std::process::id()));
            match (steps.create)(&path) {
                Ok(file) => return Ok(Self { path, file: Some(file), committed: false }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
                Err(error) => return Err(error),
            }
        }
        Err(last)
    }

    fn commit(&mut self, target: &Path, steps: &Steps) -> io::Result<()> {
        // Closed first: Windows refuses to rename a file that is still open.
        drop(self.file.take());
        let mut attempt = 0;
        loop {
            match (steps.rename)(&self.path, target) {
                Ok(()) => {
                    self.committed = true;
                    return Ok(());
                }
                Err(error) if attempt < RENAME_RETRIES && busy(&error) => {
                    attempt += 1;
                    std::thread::sleep(RENAME_PAUSE * attempt);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.committed {
            // Best effort: a folder that refused the write may refuse this too, and the caller already has
            // the error that matters. Only our own temp file is ever removed, never the target.
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Errors a second try can fix: on Windows a sync client, an indexer or an antivirus holds the target
/// for a moment and the replace fails with access denied (5), a sharing violation (32) or a lock
/// violation (33).
fn busy(error: &io::Error) -> bool {
    const WINDOWS_BUSY: [i32; 3] = [5, 32, 33];
    if cfg!(windows) && error.raw_os_error().is_some_and(|code| WINDOWS_BUSY.contains(&code)) {
        return true;
    }
    matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ResourceBusy | io::ErrorKind::WouldBlock)
}

/// On Unix the rename lives in the folder's table: syncing the folder makes it survive a power cut. Best
/// effort - some filesystems refuse to open or sync a folder, and the file's own bytes are already on disk.
fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        if let Ok(folder) = File::open(parent) {
            let _ = folder.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory of this test, removed when the guard drops.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            let path = std::env::temp_dir().join(format!("localkeys-vault-file-{tag}-{nanos}"));
            fs::create_dir_all(&path).expect("scratch dir");
            Self(path)
        }

        fn vault(&self, bytes: &[u8]) -> PathBuf {
            let path = self.0.join("v.tkeys");
            fs::write(&path, bytes).expect("seed");
            path
        }

        fn entries(&self) -> Vec<String> {
            let mut names: Vec<String> =
                fs::read_dir(&self.0).expect("list").filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().to_string()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn refused(_: &Path) -> io::Result<File> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "read-only folder"))
    }

    fn disk_full(file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(&bytes[..bytes.len() / 2])?;
        Err(io::Error::new(io::ErrorKind::StorageFull, "no space left on device"))
    }

    fn held(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "held by another program"))
    }

    #[test]
    fn a_temp_file_that_cannot_be_written_leaves_the_vault_intact() {
        for steps in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: held, ..SYSTEM }] {
            let scratch = Scratch::new("unwritable");
            let path = scratch.vault(b"original");
            assert!(write_with(&path, b"novo cofre", &steps).is_err());
            assert_eq!(fs::read(&path).expect("read"), b"original");
            assert_eq!(scratch.entries(), ["v.tkeys"], "a temp file stayed behind");
        }
    }

    /// Another program holds the vault without letting it be replaced: the save fails, nothing changes.
    #[cfg(windows)]
    #[test]
    fn a_vault_held_by_another_program_is_left_intact() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        let scratch = Scratch::new("held");
        let path = scratch.vault(b"original");
        let holder = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&path).expect("hold");
        let result = atomic_write(&path, b"novo");
        drop(holder);
        assert!(result.is_err());
        assert_eq!(fs::read(&path).expect("read"), b"original");
        assert_eq!(scratch.entries(), ["v.tkeys"]);
    }

    #[test]
    fn the_backup_keeps_the_last_good_state_across_two_saves() {
        let scratch = Scratch::new("bak");
        let path = scratch.vault(b"aberto");
        let known = save_vault(&path, b"primeiro", Some(&Known::of(b"aberto"))).expect("first save");
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"aberto");
        let known = save_vault(&path, b"segundo", Some(&known)).expect("second save");
        assert_eq!(fs::read(&path).expect("read"), b"segundo");
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"primeiro");
        assert_eq!(known, Known::of(b"segundo"));
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"]);
    }

    /// The file was damaged or replaced outside: the save refuses, the file stays as it is and the good
    /// backup is not replaced by the damaged file.
    #[test]
    fn an_outside_change_is_never_overwritten_nor_backed_up() {
        let scratch = Scratch::new("outside");
        let path = scratch.vault(b"aberto");
        let known = save_vault(&path, b"primeiro", Some(&Known::of(b"aberto"))).expect("first save");
        fs::write(&path, b"gravado por outro programa").expect("outside write");
        assert_eq!(save_vault(&path, b"segundo", Some(&known)), Err(SaveError::ChangedOnDisk));
        assert_eq!(fs::read(&path).expect("read"), b"gravado por outro programa");
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"aberto");
    }

    /// Nothing known about the file: written, but the unverified old file is not made the backup.
    #[test]
    fn an_unverified_file_never_becomes_the_backup() {
        let scratch = Scratch::new("unverified");
        let path = scratch.vault(b"desconhecido");
        fs::write(backup_path(&path), b"bom").expect("seed bak");
        save_vault(&path, b"novo", None).expect("save");
        assert_eq!(fs::read(&path).expect("read"), b"novo");
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"bom");
    }

    /// The backup cannot be written: the save fails and the vault is untouched.
    #[test]
    fn a_backup_that_cannot_be_written_fails_the_save() {
        let scratch = Scratch::new("bak-fails");
        let path = scratch.vault(b"aberto");
        // A folder where the backup goes: the rename over it fails on every platform.
        fs::create_dir(backup_path(&path)).expect("folder in the way");
        let result = save_vault(&path, b"novo", Some(&Known::of(b"aberto")));
        assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
        assert_eq!(fs::read(&path).expect("read"), b"aberto");
    }

    /// A vault with an older state in `.bak`, both under the old password.
    fn rekey_scratch(tag: &str) -> (Scratch, PathBuf) {
        let scratch = Scratch::new(tag);
        let path = scratch.vault(b"old password, current");
        fs::write(backup_path(&path), b"old password, previous").expect("seed bak");
        (scratch, path)
    }

    #[test]
    fn a_password_change_makes_the_backup_a_copy_of_the_new_vault() {
        let (scratch, path) = rekey_scratch("rekey");
        let rekeyed = save_rekeyed(&path, b"new password", Some(&Known::of(b"old password, current"))).expect("rekey");
        assert_eq!(rekeyed, Rekeyed { known: Known::of(b"new password"), backup: RekeyBackup::Replaced });
        assert_eq!(fs::read(&path).expect("read"), b"new password");
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"new password");
        assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"]);
    }

    /// Nothing known about the file (a change finishing after the vault was locked): the old `.bak` still goes.
    #[test]
    fn a_password_change_without_a_known_state_still_replaces_the_backup() {
        let (_scratch, path) = rekey_scratch("rekey-unknown");
        let rekeyed = save_rekeyed(&path, b"new password", None).expect("rekey");
        assert_eq!(rekeyed.backup, RekeyBackup::Replaced);
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"new password");
    }

    #[test]
    fn a_password_change_over_an_outside_change_writes_nothing() {
        let (_scratch, path) = rekey_scratch("rekey-outside");
        fs::write(&path, b"written by another program").expect("outside write");
        assert_eq!(save_rekeyed(&path, b"new password", Some(&Known::of(b"old password, current"))), Err(SaveError::ChangedOnDisk));
        assert_eq!(fs::read(&path).expect("read"), b"written by another program");
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"old password, previous");
    }

    /// The vault's own write fails at any step (read-only folder, disk full, rename refused): the vault and
    /// the old `.bak` stay as they were, both opening with the old password, and no temp file is left.
    #[test]
    fn a_password_change_whose_vault_write_fails_leaves_both_files_as_they_were() {
        for steps in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: held, ..SYSTEM }] {
            let (scratch, path) = rekey_scratch("rekey-vault-fails");
            let result = rekey_with(&path, b"new password", Some(&Known::of(b"old password, current")), &steps, &SYSTEM);
            assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
            assert_eq!(fs::read(&path).expect("read"), b"old password, current");
            assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"old password, previous");
            assert_eq!(scratch.entries(), ["v.tkeys", "v.tkeys.bak"], "a temp file stayed behind");
        }
    }

    /// The vault was written but its backup cannot be (any step): the old-password `.bak` is deleted.
    #[test]
    fn a_backup_that_cannot_be_rewritten_after_a_password_change_is_deleted() {
        for steps in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: held, ..SYSTEM }] {
            let (scratch, path) = rekey_scratch("rekey-bak-fails");
            let rekeyed = rekey_with(&path, b"new password", Some(&Known::of(b"old password, current")), &SYSTEM, &steps).expect("rekey");
            assert_eq!(rekeyed.backup, RekeyBackup::Removed);
            assert_eq!(fs::read(&path).expect("read"), b"new password");
            assert_eq!(scratch.entries(), ["v.tkeys"]);
        }
    }

    /// Neither rewritten nor deleted (a folder in the way): the vault is changed and the result says the
    /// backup is stale, so the caller can tell the person.
    #[test]
    fn a_backup_that_can_be_neither_rewritten_nor_deleted_is_reported() {
        let scratch = Scratch::new("rekey-bak-stuck");
        let path = scratch.vault(b"old password, current");
        fs::create_dir(backup_path(&path)).expect("folder in the way");
        fs::write(backup_path(&path).join("inside"), b"keeps the folder from being removed").expect("fill folder");
        let rekeyed = save_rekeyed(&path, b"new password", Some(&Known::of(b"old password, current"))).expect("rekey");
        assert!(matches!(rekeyed.backup, RekeyBackup::Stale(_)), "{rekeyed:?}");
        assert_eq!(fs::read(&path).expect("read"), b"new password");
    }

    /// A crash after the vault was rewritten but before its `.bak` was: the next ordinary save turns the
    /// old-password `.bak` into the new-password vault it found on disk.
    #[test]
    fn the_next_save_replaces_a_backup_left_by_a_crash_in_a_password_change() {
        let (_scratch, path) = rekey_scratch("rekey-crash");
        fs::write(&path, b"new password").expect("vault rewritten, then the crash");
        save_vault(&path, b"new password, edited", Some(&Known::of(b"new password"))).expect("save");
        assert_eq!(fs::read(backup_path(&path)).expect("bak"), b"new password");
    }

    #[test]
    fn a_vault_deleted_outside_is_written_again() {
        let scratch = Scratch::new("gone");
        let path = scratch.0.join("v.tkeys");
        save_vault(&path, b"novo", Some(&Known::of(b"aberto"))).expect("save");
        assert_eq!(fs::read(&path).expect("read"), b"novo");
    }
}
