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
//! - The save of a master-password change is [`crate::rekey::save_rekeyed`]: it keeps no old-password file.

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
pub(crate) struct Steps {
    pub(crate) create: fn(&Path) -> io::Result<File>,
    pub(crate) fill: fn(&mut File, &[u8]) -> io::Result<()>,
    pub(crate) rename: fn(&Path, &Path) -> io::Result<()>,
    /// Reading a file back (the check after a master-password change, crate::rekey).
    pub(crate) read: fn(&Path) -> io::Result<Vec<u8>>,
}

pub(crate) const SYSTEM: Steps =
    Steps { create: create_new, fill: fill_and_sync, rename: |from, to| fs::rename(from, to), read: |path| fs::read(path) };

fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn fill_and_sync(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    // On disk before the rename makes them the vault: a power cut right after must not leave a file
    // that names blocks never written.
    file.sync_all()
}

pub(crate) fn write_with(path: &Path, bytes: &[u8], steps: &Steps) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file path"))?.to_string_lossy().to_string();
    let mut staged = Staged::create(path, &name, steps)?;
    let file = staged.file.as_mut().ok_or_else(|| io::Error::other("the temporary file is closed"))?;
    (steps.fill)(file, bytes)?;
    staged.commit(path, steps)?;
    sync_parent(path);
    Ok(())
}

/// How many characters of the target's name a temp file name carries: the temp name must still fit when the
/// target's name is near the length limit of a file name.
const STEM_CHARS: usize = 40;

pub(crate) fn temp_stem(name: &str) -> String {
    name.chars().take(STEM_CHARS).collect()
}

/// What tells the target apart when its name is cut: the first 8 bytes of the SHA-256 of the whole name, in hex.
fn target_tag(name: &str) -> String {
    Sha256::digest(name.as_bytes()).iter().take(8).map(|byte| format!("{byte:02x}")).collect()
}

/// The name of a temp file of a write to `target_name`: `.<stem>.<tag>.<pid>-<n>.tmp`.
pub(crate) fn temp_name(target_name: &str, id: u64) -> String {
    format!(".{}.{}.{}-{id}.tmp", temp_stem(target_name), target_tag(target_name), std::process::id())
}

/// Whether a file name is a temp file of a write to a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TempOf {
    No,
    /// Of this target and of no other.
    Yes,
    /// Of this target, or of another whose name starts with the same 40 characters: an untagged name of
    /// 0.17.x (`.<stem>.<pid>-<n>.tmp`) for a name of 40 characters or more, cut to the same stem.
    Ambiguous,
}

/// Whether `candidate` is, exactly, the name of a temp file of a write to `target_name`: `.<stem>.<tag>.<pid>-<n>.tmp`
/// (today's), or `.<stem>.<pid>-<n>.tmp` (0.17.x, before the tag), which is this target's alone only when its name
/// is shorter than the cut.
pub(crate) fn temp_of(candidate: &str, target_name: &str) -> TempOf {
    let stem = temp_stem(target_name);
    let Some(rest) = candidate.strip_prefix('.').and_then(|rest| rest.strip_prefix(stem.as_str())).and_then(|rest| rest.strip_prefix('.')) else {
        return TempOf::No;
    };
    let pid_and_count = |rest: &str| {
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        rest.strip_suffix(".tmp").and_then(|rest| rest.split_once('-')).is_some_and(|(pid, id)| digits(pid) && digits(id))
    };
    if let Some(rest) = rest.strip_prefix(target_tag(target_name).as_str()).and_then(|rest| rest.strip_prefix('.')) {
        return if pid_and_count(rest) { TempOf::Yes } else { TempOf::No };
    }
    match pid_and_count(rest) {
        false => TempOf::No,
        true if target_name.chars().count() < STEM_CHARS => TempOf::Yes,
        true => TempOf::Ambiguous,
    }
}

/// The temp files writes of this process hold right now, by file name. A name is unique within the process
/// (the counter in [`Staged::create`] is shared by every thread), so the name alone tells a live temp file from
/// a dead one, wherever the folder is and however its path is spelled.
static LIVE_TEMPS: std::sync::Mutex<std::collections::BTreeSet<std::ffi::OsString>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

fn live_temps() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<std::ffi::OsString>> {
    LIVE_TEMPS.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Whether a write of this process is still using the temp file called `name`.
pub(crate) fn is_live_temp(name: &std::ffi::OsStr) -> bool {
    live_temps().contains(name)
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
        let mut last = io::Error::new(io::ErrorKind::AlreadyExists, "no free temporary file name");
        for _ in 0..64 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = target.with_file_name(temp_name(name, id));
            // Registered BEFORE the file exists: a clean-up listing the folder in between must not take it for
            // an orphan. Taken back out when the create fails.
            let registered = path.file_name().map(std::ffi::OsStr::to_os_string);
            if let Some(name) = &registered {
                live_temps().insert(name.clone());
            }
            match (steps.create)(&path) {
                Ok(file) => return Ok(Self { path, file: Some(file), committed: false }),
                Err(error) => {
                    if let Some(name) = &registered {
                        live_temps().remove(name);
                    }
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        last = error;
                    } else {
                        return Err(error);
                    }
                }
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
        // Done with: a temp file still there (the removal above failed) is an orphan now, for the clean-up of a
        // password change to take.
        if let Some(name) = self.path.file_name() {
            live_temps().remove(name);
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

/// Scratch folders and failing filesystem steps, shared by the tests of this module and of [crate::rekey].
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A temp file of a write to the target that is still going on (it goes when this drops).
    pub(crate) struct LiveTemp(Staged);

    impl LiveTemp {
        pub(crate) fn name(&self) -> String {
            self.0.path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()
        }
    }

    pub(crate) fn live_temp(target: &Path) -> LiveTemp {
        let name = target.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        LiveTemp(Staged::create(target, &name, &SYSTEM).expect("a temp file of a write in progress"))
    }

    /// A scratch directory of this test, removed when the guard drops.
    pub(crate) struct Scratch(pub(crate) PathBuf);

    impl Scratch {
        pub(crate) fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            let path = std::env::temp_dir().join(format!("localkeys-vault-file-{tag}-{nanos}"));
            fs::create_dir_all(&path).expect("scratch dir");
            Self(path)
        }

        pub(crate) fn vault(&self, bytes: &[u8]) -> PathBuf {
            let path = self.0.join("v.tkeys");
            fs::write(&path, bytes).expect("seed");
            path
        }

        pub(crate) fn entries(&self) -> Vec<String> {
            let mut names: Vec<String> =
                fs::read_dir(&self.0).expect("list").filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().to_string()).collect();
            names.sort();
            names
        }

        /// The files of the test's vault `v.tkeys` in the folder: the vault, its `.bak`, its mark, and any temp file
        /// of a write to one of them, in any format (today's, 0.17.x's, `v.tkeys.tmp` of 0.16). Anything else
        /// (a file an antivirus or an indexer drops for a moment) is not the test's business.
        pub(crate) fn ours(&self) -> Vec<String> {
            const TARGETS: [&str; 3] = ["v.tkeys", "v.tkeys.bak", "v.tkeys.rekey"];
            let ours =
                |name: &str| TARGETS.contains(&name) || name == "v.tkeys.tmp" || TARGETS.iter().any(|target| temp_of(name, target) != TempOf::No);
            self.entries().into_iter().filter(|name| ours(name)).collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn refused(_: &Path) -> io::Result<File> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "read-only folder"))
    }

    pub(crate) fn disk_full(file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(&bytes[..bytes.len() / 2])?;
        Err(io::Error::new(io::ErrorKind::StorageFull, "no space left on device"))
    }

    /// A rename that fails at once, with an error that is not worth waiting out (no retries).
    pub(crate) fn rename_refused(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::InvalidFilename, "the name is refused"))
    }

    /// A rename refused as "busy": the write retries for a while before it gives up.
    pub(crate) fn held(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "held by another program"))
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn a_temp_file_that_cannot_be_written_leaves_the_vault_intact() {
        for steps in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: held, ..SYSTEM }] {
            let scratch = Scratch::new("unwritable");
            let path = scratch.vault(b"original");
            assert!(write_with(&path, b"novo cofre", &steps).is_err());
            assert_eq!(fs::read(&path).expect("read"), b"original");
            assert_eq!(scratch.ours(), ["v.tkeys"], "a temp file stayed behind");
        }
    }

    /// A temp file's name is registered as live before the file exists, so a clean-up that lists the folder
    /// between the create and the registration never takes it for a dead write's; a failed create takes it back.
    #[test]
    fn a_temp_name_is_live_before_its_file_exists() {
        fn create_seeing_live(path: &Path) -> io::Result<File> {
            let name = path.file_name().expect("name");
            assert!(is_live_temp(name), "'{}' is not live while being created", path.display());
            create_new(path)
        }
        static REFUSED: std::sync::Mutex<Option<std::ffi::OsString>> = std::sync::Mutex::new(None);
        fn create_refused_seeing_live(path: &Path) -> io::Result<File> {
            let name = path.file_name().expect("name");
            assert!(is_live_temp(name));
            *REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(name.to_os_string());
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "refused"))
        }
        let scratch = Scratch::new("live-before-create");
        let path = scratch.vault(b"original");
        write_with(&path, b"novo", &Steps { create: create_seeing_live, ..SYSTEM }).expect("write");
        assert!(write_with(&path, b"outro", &Steps { create: create_refused_seeing_live, ..SYSTEM }).is_err());
        let refused = REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone().expect("the create ran");
        assert!(!is_live_temp(&refused), "the name of the failed create is not left registered");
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
        assert_eq!(scratch.ours(), ["v.tkeys"]);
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
        assert_eq!(scratch.ours(), ["v.tkeys", "v.tkeys.bak"]);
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

    #[test]
    fn a_vault_deleted_outside_is_written_again() {
        let scratch = Scratch::new("gone");
        let path = scratch.0.join("v.tkeys");
        save_vault(&path, b"novo", Some(&Known::of(b"aberto"))).expect("save");
        assert_eq!(fs::read(&path).expect("read"), b"novo");
    }
}
