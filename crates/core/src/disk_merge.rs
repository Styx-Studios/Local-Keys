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
//! - equal to the base on one side and different on the other: the side that changed wins (so changes without a
//!   time - a favourite, a restore, a folder rename - are not lost), except a disk version whose effective time
//!   is older than the memory's, which goes to the time rule as a conflict;
//! - changed on both sides: the "Sync with another copy" time rule (`docs/sync-merge.md`; for folders, which
//!   have no time, the memory) and it counts as a conflict; changed on one side and deleted on the other: the
//!   changed one is kept, also a conflict.
//!
//! **A disk that does not descend from the base.** A sync client that resolves a conflict by putting an older
//! copy back (the phone's V0' replacing this V1) makes every change since look undone. When any item on disk is
//! older than the same item in the base (an earlier `updatedAt`), the disk is not taken as a descendant: the join falls back to the
//! two-way rule of the sync, which never deletes, and the summary says so. A copy that is older only by missing
//! the items added since cannot be told from one that deleted them (the format keeps no tombstones).
//!
//! The manual "Sync with another copy" stays the two-way [`crate::merge::merge`]: there is no common base
//! between two files the person picks.
//!
//! The version on disk is opened with the open vault's key (no Argon2 run) and must carry the same salt and
//! Argon2 parameters as the session: the joined vault is sealed with the session's, so a file with other key
//! settings is refused rather than silently rewritten with different ones.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::crypto::{self, CryptoError, SessionKey};
use crate::fingerprint::{Hash, digest};
use crate::merge::{self, effective_time};
use crate::vault::vault_shaped;

/// One entry of the base: its `updatedAt` and effective time (items; 0 for folders) and its fingerprint.
///
/// Two times on purpose. The effective time (`updatedAt`, and the `deletedAt` of the item and its attachments)
/// is the sync rule's "newer". But a restore from the trash clears `deletedAt` and lowers it, so it would read
/// a restore as an older copy; `updatedAt` only grows with edits, and it is what tells an older copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    updated: i64,
    time: i64,
    hash: Hash,
}

/// What the vault held when this session last read it from the file or wrote it there: the effective time and
/// fingerprint ([`crate::fingerprint`]) of each item and folder, by id. Holds no secret; lives in memory only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Base {
    items: BTreeMap<String, Mark>,
    folders: BTreeMap<String, Mark>,
}

impl Base {
    /// The fingerprint of `vault`.
    pub fn of(vault: &Value) -> Self {
        Base { items: marks(vault, "items", true), folders: marks(vault, "folders", false) }
    }

    /// No item of `disk` was edited before the same item here (`updatedAt`): `disk` can have been written after
    /// this base.
    fn descends_to(&self, disk: &Base) -> bool {
        disk.items.iter().all(|(id, mark)| self.items.get(id).is_none_or(|base| mark.updated >= base.updated))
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
    /// The file on disk was an older copy (not a descendant of the base): joined by the two-way rule, nothing
    /// deleted.
    pub older_copy: bool,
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
        self.older_copy |= other.older_copy;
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

/// The join of `memory` and `disk` over `base` (see the module's rules).
pub fn join(memory: &Value, base: &Base, disk: &Value) -> Joined {
    let disk_base = Base::of(disk);
    if !base.descends_to(&disk_base) {
        return two_way(memory, disk, disk_base);
    }
    let mut summary = DiskSummary::default();
    let items = join_list(Side::of(memory, "items"), Side::of(disk, "items"), &disk_base.items, &base.items, true, &mut |taken, m, d| {
        count_item(&mut summary, taken, m, d)
    });
    let folders =
        join_list(Side::of(memory, "folders"), Side::of(disk, "folders"), &disk_base.folders, &base.folders, false, &mut |taken, _, _| match taken {
            Taken::Conflict => summary.conflicts += 1,
            Taken::FromDisk | Taken::DeletedOnDisk => summary.folders += 1,
            Taken::Kept => {}
        });
    Joined { vault: with_lists(memory, items, folders), disk_base, summary }
}

/// The disk is an older copy: the sync's two-way rule (union by id, the newer wins), which never deletes.
fn two_way(memory: &Value, disk: &Value, disk_base: Base) -> Joined {
    let result = merge::merge(memory, disk);
    let from = result.summary;
    let summary = DiskSummary {
        added: from.added,
        updated: from.updated + from.trashed,
        deleted: 0,
        restored: from.restored,
        conflicts: from.conflicts,
        folders: from.folders_added,
        older_copy: true,
    };
    Joined { vault: result.vault, disk_base, summary }
}

/// The memory's root (version, keys the app does not know) with the joined lists, as in the sync rule.
fn with_lists(memory: &Value, items: Vec<Value>, folders: Vec<Value>) -> Value {
    let mut root = memory.as_object().cloned().unwrap_or_default();
    root.insert("items".into(), Value::Array(items));
    root.insert("folders".into(), Value::Array(folders));
    Value::Object(root)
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

/// One side's list (`items` or `folders`).
struct Side<'a>(&'a [Value]);

impl<'a> Side<'a> {
    fn of(vault: &'a Value, key: &str) -> Self {
        Side(vault.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice))
    }
}

/// One version of an entry with its mark.
#[derive(Clone, Copy)]
struct Seen<'a> {
    value: &'a Value,
    mark: Mark,
}

fn join_list(
    mine: Side<'_>,
    theirs: Side<'_>,
    theirs_marks: &BTreeMap<String, Mark>,
    base: &BTreeMap<String, Mark>,
    timed: bool,
    count: &mut Counter<'_>,
) -> Vec<Value> {
    // The disk's marks were computed once (they are the next base); the memory's are computed here, once each.
    let theirs_by_id: BTreeMap<&str, Seen<'_>> = theirs
        .0
        .iter()
        .filter_map(|entry| {
            let id = id_of(entry)?;
            theirs_marks.get(id).map(|mark| (id, Seen { value: entry, mark: *mark }))
        })
        .collect();
    let mut mine_ids = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(mine.0.len().max(theirs.0.len()));
    for entry in mine.0 {
        let Some(id) = id_of(entry) else {
            // No id (damaged JSON): kept from memory, as the sync rule does.
            out.push(entry.clone());
            continue;
        };
        mine_ids.insert(id);
        let seen = Seen { value: entry, mark: mark_of(entry, timed) };
        let disk = theirs_by_id.get(id).copied();
        let (pick, taken) = decide(Some(seen), disk, base.get(id), timed);
        count(taken, Some(entry), disk.map(|d| d.value));
        out.extend(pick.cloned());
    }
    for entry in theirs.0 {
        let Some(id) = id_of(entry) else { continue };
        if mine_ids.contains(id) {
            continue;
        }
        let Some(disk) = theirs_by_id.get(id).copied() else { continue };
        let (pick, taken) = decide(None, Some(disk), base.get(id), timed);
        count(taken, None, Some(entry));
        out.extend(pick.cloned());
    }
    out
}

/// The three-way rule for one entry. `timed`: items have an effective time; folders do not (the memory's stays
/// when both changed).
fn decide<'a>(mine: Option<Seen<'a>>, theirs: Option<Seen<'a>>, base: Option<&Mark>, timed: bool) -> (Option<&'a Value>, Taken) {
    let by_time = |m: Seen<'a>, d: Seen<'a>| {
        // The newer wins; a tie keeps the memory's.
        if timed && d.mark.time > m.mark.time { (Some(d.value), Taken::Conflict) } else { (Some(m.value), Taken::Conflict) }
    };
    match (mine, theirs) {
        (Some(m), Some(d)) => {
            if m.mark.hash == d.mark.hash {
                return (Some(m.value), Taken::Kept);
            }
            match base {
                // Only the disk changed: it comes in, unless it was edited before the memory's (then the time rule).
                Some(b) if m.mark.hash == b.hash => {
                    if !timed || d.mark.updated >= m.mark.updated {
                        (Some(d.value), Taken::FromDisk)
                    } else {
                        by_time(m, d)
                    }
                }
                Some(b) if d.mark.hash == b.hash => (Some(m.value), Taken::Kept),
                // Both changed (or both added the same id differently).
                _ => by_time(m, d),
            }
        }
        (Some(m), None) => match base {
            None => (Some(m.value), Taken::Kept),
            Some(b) if m.mark.hash == b.hash => (None, Taken::DeletedOnDisk),
            // Changed here, deleted there: the change is not thrown away.
            Some(_) => (Some(m.value), Taken::Conflict),
        },
        (None, Some(d)) => match base {
            None => (Some(d.value), Taken::FromDisk),
            // Deleted here and untouched there: stays deleted.
            Some(b) if d.mark.hash == b.hash => (None, Taken::Kept),
            // Deleted here, changed there: the change comes back.
            Some(_) => (Some(d.value), Taken::Conflict),
        },
        (None, None) => (None, Taken::Kept),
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

fn mark_of(entry: &Value, timed: bool) -> Mark {
    let updated = if timed { entry.get("updatedAt").and_then(Value::as_i64).unwrap_or(0) } else { 0 };
    Mark { updated, time: if timed { effective_time(entry) } else { 0 }, hash: digest(entry) }
}

fn marks(vault: &Value, key: &str, timed: bool) -> BTreeMap<String, Mark> {
    Side::of(vault, key).0.iter().filter_map(|entry| id_of(entry).map(|id| (id.to_string(), mark_of(entry, timed)))).collect()
}

#[cfg(test)]
#[path = "disk_merge_tests.rs"]
mod tests;
