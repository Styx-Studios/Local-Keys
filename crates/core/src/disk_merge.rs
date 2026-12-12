//! The open vault's file changed on disk since this session read or wrote it (a sync client delivered the
//! copy another device saved, or another window of the app saved it): bring that version in instead of
//! refusing the save.
//!
//! This is a **three-way** join. The session keeps a [`Base`]: a fingerprint of every item and folder of the
//! vault as it was last read from or written to the file (the common ancestor of the memory and the disk).
//! Against it, each side's change is known for what it is:
//!
//! - present in the base and on disk, gone from memory, unchanged on disk: deleted here, stays deleted (and
//!   the other way round);
//! - absent from the base, present on one side: added there, it comes in;
//! - equal to the base on one side and different on the other: the side that changed wins, whatever the times
//!   (so changes without a time - a favourite, a restore, a folder rename - are not lost);
//! - changed on both sides: the "Sync with another copy" time rule (`docs/sync-merge.md`; for folders, which
//!   have no time, the memory) and it counts as a conflict; changed on one side and deleted on the other: the
//!   changed one is kept, also a conflict.
//!
//! The manual "Sync with another copy" stays the two-way [`crate::merge::merge`]: there is no common base
//! between two files the person picks.
//!
//! The version on disk is opened with the open vault's key (no Argon2 run) and must carry the same salt and
//! Argon2 parameters as the session: the joined vault is sealed with the session's, so a file with other key
//! settings is refused rather than silently rewritten with different ones.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::crypto::{self, CryptoError, SessionKey};
use crate::merge::effective_time;
use crate::vault::vault_shaped;

type Hash = [u8; 32];

/// What the vault held when this session last read it from the file or wrote it there: the fingerprint
/// (SHA-256 of the canonical JSON) of each item and folder, by id. Holds no secret; lives in memory only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Base {
    items: BTreeMap<String, Hash>,
    folders: BTreeMap<String, Hash>,
}

impl Base {
    /// The fingerprint of `vault`.
    pub fn of(vault: &Value) -> Self {
        Base { items: fingerprints(vault, "items"), folders: fingerprints(vault, "folders") }
    }
}

/// What the join took from the file on disk (the point of view of the vault in memory).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskSummary {
    /// Items that only the other copy had added.
    pub added: u64,
    /// Items the other copy changed (moving to or out of the trash included, unless counted in `restored`).
    pub updated: u64,
    /// Items the other copy deleted for good.
    pub deleted: u64,
    /// Items the other copy took out of the trash.
    pub restored: u64,
    /// Items or folders changed on both sides, or changed on one and deleted on the other.
    pub conflicts: u64,
    /// Folders the other copy added, renamed or deleted.
    pub folders: u64,
}

impl DiskSummary {
    /// The join took nothing from the disk: the vault in memory is what it was.
    pub fn nothing(&self) -> bool {
        *self == DiskSummary::default()
    }

    /// Adds the counts of a later join (a file that changed twice before a save went through).
    pub fn add(&mut self, other: DiskSummary) {
        self.added += other.added;
        self.updated += other.updated;
        self.deleted += other.deleted;
        self.restored += other.restored;
        self.conflicts += other.conflicts;
        self.folders += other.folders;
    }
}

/// The join: the vault to adopt and save, the base it starts from (the version found on disk) and what came in.
pub struct Joined {
    pub vault: Value,
    pub disk_base: Base,
    pub summary: DiskSummary,
}

/// Why the version on disk could not be joined with the vault in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskMergeError {
    /// The file is not a `.tkeys` vault (damaged, truncated or another kind of file).
    NotAVault,
    /// The file uses a format version this build does not know (a newer app wrote it).
    NewerFormat,
    /// The file does not open with this vault's key: another password, or a damaged or incomplete file (the
    /// two cannot be told apart, on purpose).
    OtherKey,
    /// The file opens with this key but its header names another salt or other Argon2 parameters.
    OtherKeySettings,
    /// The file opens but what is inside is not a vault.
    Invalid,
}

impl std::fmt::Display for DiskMergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DiskMergeError::NotAVault => "the file on disk is not a .tkeys vault",
            DiskMergeError::NewerFormat => "the file on disk uses a newer format version",
            DiskMergeError::OtherKey => "the file on disk does not open with this vault's key",
            DiskMergeError::OtherKeySettings => "the file on disk was sealed with other key settings",
            DiskMergeError::Invalid => "the file on disk is not a valid vault",
        })
    }
}

impl std::error::Error for DiskMergeError {}

/// Joins `disk_file` (the bytes now at the vault's path) with `memory` (the open vault), `base` being what both
/// started from. `session` is the open vault's key.
///
/// # Errors
/// [`DiskMergeError`]: the file does not open with the session's key and settings or is not a vault; nothing
/// is joined.
pub fn merge_disk_version(memory: &Value, base: &Base, disk_file: &[u8], session: &SessionKey) -> Result<Joined, DiskMergeError> {
    let key = zeroize::Zeroizing::new(session.key_bytes());
    let (plain, file_key) = match crypto::open_with_key(&key, disk_file) {
        Ok(opened) => opened,
        Err(CryptoError::BadFormat | CryptoError::Kdf) => return Err(DiskMergeError::NotAVault),
        Err(CryptoError::UnsupportedVersion(_)) => return Err(DiskMergeError::NewerFormat),
        Err(CryptoError::Decrypt) => return Err(DiskMergeError::OtherKey),
    };
    if !session.same_key_settings(&file_key) {
        return Err(DiskMergeError::OtherKeySettings);
    }
    let disk: Value = serde_json::from_slice(&plain).map_err(|_| DiskMergeError::Invalid)?;
    // A decrypted JSON that is not a vault would join as an empty vault: every item would look deleted there.
    if !vault_shaped(&disk) {
        return Err(DiskMergeError::Invalid);
    }
    Ok(join(memory, base, &disk))
}

/// The three-way join of `memory` and `disk` over `base` (see the module's rules).
pub fn join(memory: &Value, base: &Base, disk: &Value) -> Joined {
    let mut summary = DiskSummary::default();
    let items = join_list(memory, disk, "items", &base.items, &mut |taken: Taken, m: Option<&Value>, d: Option<&Value>| {
        count_item(&mut summary, taken, m, d)
    });
    let folders = join_list(memory, disk, "folders", &base.folders, &mut |taken: Taken, _: Option<&Value>, _: Option<&Value>| match taken {
        Taken::Conflict => summary.conflicts += 1,
        Taken::FromDisk | Taken::DeletedOnDisk => summary.folders += 1,
        Taken::Kept => {}
    });
    // The root (version, keys the app does not know) is the memory's, as in the sync rule.
    let mut root = memory.as_object().cloned().unwrap_or_default();
    root.insert("items".into(), Value::Array(items));
    root.insert("folders".into(), Value::Array(folders));
    Joined { vault: Value::Object(root), disk_base: Base::of(disk), summary }
}

/// What the join did with one entry, for the summary.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// The memory's version stays, or the entry stays gone: nothing came from the disk.
    Kept,
    /// The disk's version came in (added or changed there).
    FromDisk,
    /// The disk deleted it and the memory had not changed it: it goes.
    DeletedOnDisk,
    /// Both sides changed it (or one changed and the other deleted it).
    Conflict,
}

/// Records what the join did with one entry (the memory's and the disk's versions, when present).
type Counter<'c> = dyn FnMut(Taken, Option<&Value>, Option<&Value>) + 'c;

/// Which version of one entry the joined vault holds.
enum Pick<'a> {
    This(&'a Value),
    None,
}

fn join_list(memory: &Value, disk: &Value, key: &str, base: &BTreeMap<String, Hash>, count: &mut Counter<'_>) -> Vec<Value> {
    let empty = Vec::new();
    let mine = memory.get(key).and_then(Value::as_array).unwrap_or(&empty);
    let theirs = disk.get(key).and_then(Value::as_array).unwrap_or(&empty);
    let theirs_by_id: BTreeMap<&str, &Value> = theirs.iter().filter_map(|entry| id_of(entry).map(|id| (id, entry))).collect();
    let mine_ids: BTreeSet<&str> = mine.iter().filter_map(id_of).collect();
    let timed = key == "items";

    let mut out = Vec::with_capacity(mine.len().max(theirs.len()));
    for entry in mine {
        let Some(id) = id_of(entry) else {
            // No id (damaged JSON): kept from memory, as the sync rule does.
            out.push(entry.clone());
            continue;
        };
        let (pick, taken) = decide(Some(entry), theirs_by_id.get(id).copied(), base.get(id), timed);
        count(taken, Some(entry), theirs_by_id.get(id).copied());
        if let Pick::This(value) = pick {
            out.push(value.clone());
        }
    }
    for entry in theirs {
        let Some(id) = id_of(entry) else { continue };
        if mine_ids.contains(id) {
            continue;
        }
        let (pick, taken) = decide(None, Some(entry), base.get(id), timed);
        count(taken, None, Some(entry));
        if let Pick::This(value) = pick {
            out.push(value.clone());
        }
    }
    out
}

/// The three-way rule for one entry. `timed`: items have an effective time for the both-changed case;
/// folders do not (the memory's stays).
fn decide<'a>(mine: Option<&'a Value>, theirs: Option<&'a Value>, base: Option<&Hash>, timed: bool) -> (Pick<'a>, Taken) {
    match (mine, theirs) {
        (Some(m), Some(d)) => {
            let (hm, hd) = (digest(m), digest(d));
            if hm == hd {
                return (Pick::This(m), Taken::Kept);
            }
            match base {
                Some(b) if hm == *b => (Pick::This(d), Taken::FromDisk),
                Some(b) if hd == *b => (Pick::This(m), Taken::Kept),
                // Both changed (or both added the same id differently): the newer wins, a tie keeps the memory's.
                _ if timed && effective_time(d) > effective_time(m) => (Pick::This(d), Taken::Conflict),
                _ => (Pick::This(m), Taken::Conflict),
            }
        }
        (Some(m), None) => match base {
            None => (Pick::This(m), Taken::Kept),
            Some(b) if digest(m) == *b => (Pick::None, Taken::DeletedOnDisk),
            // Changed here, deleted there: the change is not thrown away.
            Some(_) => (Pick::This(m), Taken::Conflict),
        },
        (None, Some(d)) => match base {
            None => (Pick::This(d), Taken::FromDisk),
            // Deleted here and untouched there: stays deleted.
            Some(b) if digest(d) == *b => (Pick::None, Taken::Kept),
            // Deleted here, changed there: the change comes back.
            Some(_) => (Pick::This(d), Taken::Conflict),
        },
        (None, None) => (Pick::None, Taken::Kept),
    }
}

fn count_item(summary: &mut DiskSummary, taken: Taken, mine: Option<&Value>, theirs: Option<&Value>) {
    match taken {
        Taken::Kept => {}
        Taken::Conflict => summary.conflicts += 1,
        Taken::DeletedOnDisk => summary.deleted += 1,
        Taken::FromDisk => match (mine, theirs) {
            (None, _) => summary.added += 1,
            (Some(m), Some(d)) if in_trash(m) && !in_trash(d) => summary.restored += 1,
            _ => summary.updated += 1,
        },
    }
}

fn in_trash(item: &Value) -> bool {
    item.get("deletedAt").and_then(Value::as_i64).unwrap_or(0) != 0
}

fn id_of(entry: &Value) -> Option<&str> {
    entry.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())
}

fn fingerprints(vault: &Value, key: &str) -> BTreeMap<String, Hash> {
    vault
        .get(key)
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(|entry| id_of(entry).map(|id| (id.to_string(), digest(entry)))).collect())
        .unwrap_or_default()
}

/// SHA-256 of the canonical form of `value`: object keys in sorted order whatever the map type, so the same
/// content always gives the same fingerprint.
fn digest(value: &Value) -> Hash {
    let mut hasher = Sha256::new();
    feed(&mut hasher, value);
    hasher.finalize().into()
}

fn feed(hasher: &mut Sha256, value: &Value) {
    match value {
        Value::Null => hasher.update(b"n"),
        Value::Bool(flag) => hasher.update(if *flag { b"t" } else { b"f" }),
        Value::Number(number) => {
            hasher.update(b"#");
            feed_text(hasher, &number.to_string());
        }
        Value::String(text) => {
            hasher.update(b"s");
            feed_text(hasher, text);
        }
        Value::Array(list) => {
            hasher.update(b"[");
            hasher.update((list.len() as u64).to_le_bytes());
            for entry in list {
                feed(hasher, entry);
            }
        }
        Value::Object(map) => {
            hasher.update(b"{");
            hasher.update((map.len() as u64).to_le_bytes());
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                feed_text(hasher, key);
                if let Some(entry) = map.get(key) {
                    feed(hasher, entry);
                }
            }
        }
    }
}

/// A string with its length first, so two strings never run into each other.
fn feed_text(hasher: &mut Sha256, text: &str) {
    hasher.update((text.len() as u64).to_le_bytes());
    hasher.update(text.as_bytes());
}

#[cfg(test)]
#[path = "disk_merge_tests.rs"]
mod tests;
