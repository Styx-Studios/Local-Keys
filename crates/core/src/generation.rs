//! The vault's generation, at its root: `rev` (a counter), `revId` (this write's random id, 128 bits in hex) and
//! `parent` (the `revId` of the version this write was based on). They tell the save's join with a file changed
//! on disk (`disk_merge`) whether that file was written after the version this session holds.
//!
//! - Every desktop write stores `rev` = the highest known + 1 (saturating), a new `revId`, and `parent` = the
//!   `revId` of the session's base (the version last read from or written to the file; absent if it had none).
//! - Keys for Android, and desktop versions before these fields, keep the root's keys they do not know
//!   (`Extra.unknownKeys` in `Vault.kt`; the desktop's raw JSON): they write the three fields back as they read
//!   them.
//!
//! So the only exact answers are by id: a file whose `revId` is the base's was written over the base by a writer
//! that keeps the fields (Android), and one whose `parent` is the base's `revId` was written by a desktop starting
//! from the base. A lower `rev` is an older copy, and so is an equal `rev` with another `revId` (a sibling: two
//! copies written apart from the same ancestor). Anything else - a higher `rev` whose `parent` is not the base,
//! missing fields - is not known, and the caller falls back to its heuristic.

use rand::RngCore;
use serde_json::Value;

/// The three fields as read from a vault's root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Generation {
    rev: Option<u64>,
    rev_id: Option<String>,
    parent: Option<String>,
}

/// How a file relates to the base, as far as the generation tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    /// Written after the base: same `revId` (kept by a writer over the base) or `parent` = the base's `revId`.
    Descends,
    /// A lower `rev`, or the same `rev` under another `revId` (a sibling): not a descendant.
    Older,
    /// The generation does not say.
    Unknown,
}

impl Generation {
    pub fn of(vault: &Value) -> Self {
        let text = |key: &str| vault.get(key).and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_string);
        Generation { rev: vault.get("rev").and_then(Value::as_u64), rev_id: text("revId"), parent: text("parent") }
    }

    pub fn rev(&self) -> Option<u64> {
        self.rev
    }

    /// How `disk` relates to `self` (the base).
    pub fn relation(&self, disk: &Generation) -> Relation {
        if let Some(base_id) = &self.rev_id
            && (disk.rev_id.as_ref() == Some(base_id) || disk.parent.as_ref() == Some(base_id))
        {
            return Relation::Descends;
        }
        match (self.rev, disk.rev) {
            (Some(base), Some(disk)) if disk < base => Relation::Older,
            // The same `rev` under another `revId` is a sibling for sure: a writer over the base would have kept its
            // `revId`, and a desktop descending from it would have a higher `rev`.
            (Some(base), Some(disk_rev)) if disk_rev == base && self.rev_id.is_some() && disk.rev_id.is_some() => Relation::Older,
            _ => Relation::Unknown,
        }
    }
}

/// Writes the generation of the next write of `vault` into its root: `rev` one more (saturating) than the
/// highest of `base`'s and the vault's own, a new `revId`, and `parent` = `base`'s `revId` (removed if none).
pub fn stamp(vault: &mut Value, base: Option<&Generation>) {
    let own = Generation::of(vault);
    let highest = base.and_then(|base| base.rev).unwrap_or(0).max(own.rev.unwrap_or(0));
    let parent = base.and_then(|base| base.rev_id.clone());
    if let Some(root) = vault.as_object_mut() {
        root.insert("rev".into(), Value::from(highest.saturating_add(1)));
        root.insert("revId".into(), Value::from(new_id()));
        match parent {
            Some(parent) => root.insert("parent".into(), Value::from(parent)),
            None => root.remove("parent"),
        };
    }
}

/// Puts `rev` = the highest of `revs` into `vault`'s root (a join or a sync never moves the counter back).
pub fn keep_highest(vault: &mut Value, revs: impl IntoIterator<Item = Option<u64>>) {
    if let (Some(rev), Some(root)) = (revs.into_iter().flatten().max(), vault.as_object_mut()) {
        root.insert("rev".into(), Value::from(rev));
    }
}

/// 128 random bits in hex.
fn new_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn generation(rev: u64, id: &str, parent: Option<&str>) -> Generation {
        Generation { rev: Some(rev), rev_id: Some(id.into()), parent: parent.map(str::to_string) }
    }

    #[test]
    fn only_the_ids_prove_descent() {
        let base = generation(6, "a6", Some("r5"));
        assert_eq!(base.relation(&generation(6, "a6", Some("r5"))), Relation::Descends, "written over the base, fields kept");
        assert_eq!(base.relation(&generation(7, "x7", Some("a6"))), Relation::Descends, "a desktop write from the base");
        assert_eq!(base.relation(&generation(6, "b6", Some("r5"))), Relation::Older, "a sibling with the same rev");
        assert_eq!(base.relation(&Generation { rev: Some(6), rev_id: None, parent: None }), Relation::Unknown, "no revId: not known");
        assert_eq!(base.relation(&generation(9, "b9", Some("b8"))), Relation::Unknown, "a higher rev on another line");
        assert_eq!(base.relation(&generation(5, "r5", None)), Relation::Older);
        assert_eq!(base.relation(&Generation::default()), Relation::Unknown);
        assert_eq!(Generation::default().relation(&generation(1, "x", None)), Relation::Unknown);
    }

    #[test]
    fn a_write_chains_to_its_base() {
        let mut vault = json!({"rev": 4, "revId": "old", "items": []});
        let base = Generation::of(&vault);
        stamp(&mut vault, Some(&base));
        let written = Generation::of(&vault);
        assert_eq!(written.rev, Some(5));
        assert_eq!(written.parent.as_deref(), Some("old"));
        assert_eq!(written.rev_id.as_ref().map(String::len), Some(32));
        assert_ne!(written.rev_id.as_deref(), Some("old"));
        assert_eq!(base.relation(&written), Relation::Descends);
        let mut fresh = json!({"items": []});
        stamp(&mut fresh, None);
        assert_eq!(fresh["rev"], json!(1));
        assert_eq!(fresh.get("parent"), None);
    }

    /// The counter at its ceiling stays there (no overflow), and two writes there are told apart only by id.
    #[test]
    fn the_counter_saturates() {
        let mut vault = json!({"rev": u64::MAX, "revId": "top"});
        let base = Generation::of(&vault);
        stamp(&mut vault, Some(&base));
        assert_eq!(vault["rev"], json!(u64::MAX));
        assert_eq!(base.relation(&Generation::of(&vault)), Relation::Descends);
        assert_eq!(base.relation(&generation(u64::MAX, "other", None)), Relation::Older, "a sibling at the ceiling");
    }
}
