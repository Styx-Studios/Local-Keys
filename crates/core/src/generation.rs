//! The vault's generation, at its root: `rev` (a counter), `revId` (this write's random id, 128 bits in hex) and
//! `parent` (the `revId` of the version this write was based on). They tell the save's join with a file changed
//! on disk (`disk_merge`) whether that file was written after the version this session holds.
//!
//! - Every desktop write stores `rev` = the highest known + 1 (saturating), a new `revId`, and `parent` = the
//!   `revId` of the session's base (the version last read from or written to the file; absent if it had none).
//! - Keys for Android writes them the same way, through the FFI over this code (`crate::generation_json`). Android
//!   up to 0.17.7, and desktop versions before these fields, keep the root's keys they do not know
//!   (`Extra.unknownKeys` in `Vault.kt`; the desktop's raw JSON): they write the fields back as they read them.
//!
//! - Next to them the desktop writes `digest`: the SHA-256 of the content it wrote (the fingerprints of the items
//!   and folders, `disk_merge::Base::content_digest`), and `parentDigest`: the same digest of its base's content
//!   as it was read. A writer that keeps the root without recomputing it (old Androids and desktops) leaves the digest
//!   of the content it read. So any version read tells whether it is a **faithful** desktop write (the digest
//!   matches its content) or a **rewrite** by such a writer (it does not), and a `parent` says which content the
//!   write started from: the original X and its rewrite A' share a `revId`, but not a content digest.
//!
//! The decision ([`Generation::relation`]) is exact only by ids and digests:
//!
//! | disk against base | result |
//! |---|---|
//! | `parent` = base's `revId` and `parentDigest` = the base's content digest | descends (a desktop wrote from it) |
//! | `parent` = base's `revId`, `parentDigest` other or missing | not known (written from another content under that id) |
//! | same `revId`, base faithful, disk rewritten | descends (written over the base keeping the root) |
//! | same `revId`, base rewritten, disk faithful | older (the disk is the original the base was rewritten from) |
//! | same `revId`, both faithful | the same write: descends (same content, nothing to join) |
//! | same `revId`, both rewritten, or a digest missing | not known (two rewrites of one original) |
//! | lower `rev` | older |
//! | same `rev`, other `revId` | older (a sibling written apart from the same ancestor) |
//! | anything else (a higher `rev` on another line, fields missing) | not known |
//!
//! "Not known" goes to the caller's heuristic.

use rand::RngCore;
use serde_json::Value;

/// The three fields as read from a vault's root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Generation {
    rev: Option<u64>,
    rev_id: Option<String>,
    parent: Option<String>,
    parent_digest: Option<String>,
    digest: Option<String>,
    /// The digest of the content this generation was read with ([`Self::check_content`]).
    content: Option<String>,
    /// Whether `digest` is the digest of the content it was read with ([`Self::check_content`]); `None` without a
    /// digest or before the check.
    faithful: Option<bool>,
}

/// How a file relates to the base, as far as the generation tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    /// Written after the base (see the module's table).
    Descends,
    /// A lower `rev`, or the same `rev` under another `revId` (a sibling): not a descendant.
    Older,
    /// The generation does not say.
    Unknown,
}

impl Generation {
    pub fn of(vault: &Value) -> Self {
        let text = |key: &str| vault.get(key).and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_string);
        Generation {
            rev: vault.get("rev").and_then(Value::as_u64),
            rev_id: text("revId"),
            parent: text("parent"),
            parent_digest: text("parentDigest"),
            digest: text("digest"),
            faithful: None,
            content: None,
        }
    }

    /// A generation known only by its fields, as read by a writer that keeps the vault in its own model (Keys for
    /// Android, through the FFI): its `rev`, its `revId` and the digest of the content it was read with. Enough to
    /// [`stamp`] a write from it.
    pub fn known(rev: Option<u64>, rev_id: Option<String>, content: Option<String>) -> Self {
        Generation { rev, rev_id: rev_id.filter(|id| !id.is_empty()), content, ..Generation::default() }
    }

    pub fn rev_id(&self) -> Option<&str> {
        self.rev_id.as_deref()
    }

    pub fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }

    pub fn parent_digest(&self) -> Option<&str> {
        self.parent_digest.as_deref()
    }

    pub fn digest(&self) -> Option<&str> {
        self.digest.as_deref()
    }

    /// The digest of the content this generation was read with (after [`Self::check_content`]).
    pub fn content(&self) -> Option<&str> {
        self.content.as_deref()
    }

    /// Compares the stored digest with `content` (the digest of the version's items and folders).
    pub fn check_content(&mut self, content: &str) {
        self.faithful = self.digest.as_ref().map(|digest| digest == content);
        self.content = Some(content.to_string());
    }

    pub fn rev(&self) -> Option<u64> {
        self.rev
    }

    /// How `disk` relates to `self` (the base).
    pub fn relation(&self, disk: &Generation) -> Relation {
        if let Some(base_id) = &self.rev_id {
            if disk.parent.as_ref() == Some(base_id) {
                // The id alone is not enough: a rewrite keeps the original's `revId`, so the parent's content must
                // be the base's.
                let from_this_content = self.content.is_some() && disk.parent_digest == self.content;
                return if from_this_content { Relation::Descends } else { Relation::Unknown };
            }
            if disk.rev_id.as_ref() == Some(base_id) {
                return match (self.faithful, disk.faithful) {
                    (Some(true), Some(_)) => Relation::Descends,
                    (Some(false), Some(true)) => Relation::Older,
                    _ => Relation::Unknown,
                };
            }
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
/// highest of `base`'s and the vault's own, a new `revId`, `parent` = `base`'s `revId` and `parentDigest` = the
/// digest of `base`'s content as read (each removed if unknown).
pub fn stamp(vault: &mut Value, base: Option<&Generation>) {
    let own = Generation::of(vault);
    let highest = base.and_then(|base| base.rev).unwrap_or(0).max(own.rev.unwrap_or(0));
    let parent = base.and_then(|base| base.rev_id.clone());
    let parent_digest = base.and_then(|base| base.content.clone());
    if let Some(root) = vault.as_object_mut() {
        root.insert("rev".into(), Value::from(highest.saturating_add(1)));
        root.insert("revId".into(), Value::from(new_id()));
        match parent {
            Some(parent) => root.insert("parent".into(), Value::from(parent)),
            None => root.remove("parent"),
        };
        match parent_digest {
            Some(content) => root.insert("parentDigest".into(), Value::from(content)),
            None => root.remove("parentDigest"),
        };
        // The digest is of the content as written: it is set when the write is sealed (`disk_merge::seal_digest`).
        // Until then none, so a stamped vault never carries a digest of other content.
        root.remove("digest");
    }
}

/// The root's generation keys, copied from `from` to `to` (the memory follows the generation of what it just
/// handed to a write, so the next write chains to it).
pub fn copy_fields(from: &Value, to: &mut Value) {
    let Some(target) = to.as_object_mut() else { return };
    for key in ["rev", "revId", "parent", "parentDigest", "digest"] {
        match from.get(key) {
            Some(value) => target.insert(key.to_string(), value.clone()),
            None => target.remove(key),
        };
    }
}

/// The newer of two generations by `rev` (`a` on a tie).
pub fn newer<'a>(a: &'a Generation, b: &'a Generation) -> &'a Generation {
    if b.rev.unwrap_or(0) > a.rev.unwrap_or(0) { b } else { a }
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
        Generation { rev: Some(rev), rev_id: Some(id.into()), parent: parent.map(str::to_string), ..Generation::default() }
    }

    /// A version as the join reads it: its generation, checked against its content (here a stand-in digest).
    fn read(vault: &Value) -> Generation {
        let mut generation = Generation::of(vault);
        generation.check_content("content");
        generation
    }

    /// A desktop write from `base` (stamped), as read back.
    fn written_from(base: &Generation) -> Generation {
        let mut vault = json!({"items": []});
        stamp(&mut vault, Some(base));
        read(&vault)
    }

    #[test]
    fn a_parent_proves_descent_only_with_the_content_it_started_from() {
        let mut original = generation(6, "x6", Some("r5"));
        original.check_content("x content");
        let mut rewrite = generation(6, "x6", Some("r5"));
        rewrite.check_content("rewritten content");
        assert_eq!(original.relation(&written_from(&original)), Relation::Descends, "written from the original");
        assert_eq!(rewrite.relation(&written_from(&rewrite)), Relation::Descends, "written from the rewrite");
        assert_eq!(rewrite.relation(&written_from(&original)), Relation::Unknown, "written from the original, read against its rewrite");
        assert_eq!(original.relation(&generation(7, "y7", Some("x6"))), Relation::Unknown, "no parentDigest");
    }

    fn checked(mut generation: Generation, faithful: bool) -> Generation {
        generation.digest = Some("d".into());
        generation.check_content(if faithful { "d" } else { "other" });
        generation
    }

    #[test]
    fn only_the_ids_prove_descent() {
        let mut base = generation(6, "a6", Some("r5"));
        base.check_content("a6 content");
        assert_eq!(base.relation(&generation(6, "a6", Some("r5"))), Relation::Unknown, "same revId, no digest: not known");
        assert_eq!(base.relation(&written_from(&base)), Relation::Descends, "a desktop write from the base");
        assert_eq!(base.relation(&generation(6, "b6", Some("r5"))), Relation::Older, "a sibling with the same rev");
        assert_eq!(base.relation(&Generation { rev: Some(6), ..Generation::default() }), Relation::Unknown, "no revId: not known");
        assert_eq!(base.relation(&generation(9, "b9", Some("b8"))), Relation::Unknown, "a higher rev on another line");
        assert_eq!(base.relation(&generation(5, "r5", None)), Relation::Older);
        assert_eq!(base.relation(&Generation::default()), Relation::Unknown);
        assert_eq!(Generation::default().relation(&generation(1, "x", None)), Relation::Unknown);
    }

    /// Same `revId`: the digests tell the original desktop write from a rewrite that kept the root.
    #[test]
    fn the_digest_tells_the_original_from_a_rewrite() {
        let original = || checked(generation(6, "x6", Some("r5")), true);
        let rewrite = || checked(generation(6, "x6", Some("r5")), false);
        assert_eq!(original().relation(&rewrite()), Relation::Descends, "a rewrite over the base");
        assert_eq!(rewrite().relation(&original()), Relation::Older, "the original back over its rewrite");
        assert_eq!(original().relation(&original()), Relation::Descends, "the same write");
        assert_eq!(rewrite().relation(&rewrite()), Relation::Unknown, "two rewrites of one original");
        assert_eq!(original().relation(&generation(6, "x6", Some("r5"))), Relation::Unknown, "a digest missing");
    }

    #[test]
    fn a_write_chains_to_its_base() {
        let mut vault = json!({"rev": 4, "revId": "old", "items": []});
        let base = read(&vault);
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
        assert_eq!(fresh.get("parentDigest"), None);
    }

    /// The counter at its ceiling stays there (no overflow), and two writes there are told apart only by id.
    #[test]
    fn the_counter_saturates() {
        let mut vault = json!({"rev": u64::MAX, "revId": "top"});
        let base = read(&vault);
        stamp(&mut vault, Some(&base));
        assert_eq!(vault["rev"], json!(u64::MAX));
        assert_eq!(base.relation(&Generation::of(&vault)), Relation::Descends, "chained by parent");
        assert_eq!(base.relation(&generation(u64::MAX, "other", None)), Relation::Older, "a sibling at the ceiling");
    }
}
