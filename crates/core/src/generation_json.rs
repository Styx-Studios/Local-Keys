//! The vault's generation ([`crate::generation`]) for a writer that keeps the vault in its own model rather than as
//! a `serde_json::Value`: Keys for Android, through the FFI (`crates/ffi`). It hands over the JSON text it read or is
//! about to write and gets back the root fields; the items and folders never change here.
//!
//! Both functions run the desktop's own code ([`Base::of`], [`generation::stamp`], [`seal_digest`]), so the `digest`
//! and `parentDigest` an Android write carries are, byte for byte, the ones a desktop write of the same content
//! carries. The shared vector in `testdata/generation/` pins it on both sides.

use serde_json::Value;

use crate::disk_merge::{Base, seal_digest};
use crate::generation::{self, Generation};
use crate::vault::vault_shaped;

/// The generation of a version as read (its JSON text), checked against its content: the base the next write
/// starts from. `None` if the text is not a vault.
pub fn read(json: &[u8]) -> Option<Generation> {
    let vault: Value = serde_json::from_slice(json).ok()?;
    vault_shaped(&vault).then(|| Base::of(&vault).generation().clone())
}

/// The generation of a write of the vault in `json` from `base` (the version last read or written; `None` if
/// unknown), stamped and sealed as every desktop write is: `rev` one more than the highest of the base's and the
/// vault's own (saturating), a new `revId`, `parent` and `parentDigest` from the base (absent if unknown), and
/// `digest` = the digest of the content of `json`. The root fields to write; the caller puts them into its copy of
/// the root, removing `parent` and `parentDigest` when absent. `None` if the text is not a vault.
pub fn stamp(json: &[u8], base: Option<&Generation>) -> Option<Generation> {
    let mut vault: Value = serde_json::from_slice(json).ok()?;
    if !vault_shaped(&vault) {
        return None;
    }
    generation::stamp(&mut vault, base);
    Some(seal_digest(&mut vault).generation().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// The digest of the content of `testdata/generation/desktop.json` and `android.json` (the same vault as the
    /// desktop writes it and as Keys for Android writes it back). `GenerationTest.kt` asserts the same value.
    const GOLDEN_DIGEST: &str = "b7c2cb50d1682548bcfc44239186e193091c5f4ee5fd09feb39a608b2d52a182";

    fn testdata(name: &str) -> Vec<u8> {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir: PathBuf = [manifest.join("../../testdata/generation"), manifest.join("../testdata/generation")]
            .into_iter()
            .find(|dir| dir.is_dir())
            .unwrap_or_else(|| panic!("testdata/generation not found from {}", manifest.display()));
        std::fs::read(dir.join(name)).unwrap_or_else(|error| panic!("read {name}: {error}"))
    }

    #[test]
    fn the_shared_vector_digests_the_same_on_both_forms() {
        for name in ["desktop.json", "android.json"] {
            let read = read(&testdata(name)).expect("a vault");
            assert_eq!(read.content(), Some(GOLDEN_DIGEST), "{name}");
            let stamped = stamp(&testdata(name), None).expect("a vault");
            assert_eq!(stamped.digest(), Some(GOLDEN_DIGEST), "{name}: the digest written");
        }
    }

    #[test]
    fn a_write_chains_to_the_version_read() {
        let text = br#"{"version": 1, "rev": 41, "revId": "r41", "folders": [], "items": [{"id": "a", "name": "A"}]}"#;
        let base = read(text).expect("a vault");
        let written = stamp(text, Some(&base)).expect("a vault");
        assert_eq!(written.rev(), Some(42));
        assert_eq!(written.parent(), Some("r41"));
        assert_eq!(written.parent_digest(), base.content());
        assert_eq!(written.digest(), base.content(), "the same content");
        assert_eq!(written.rev_id().map(str::len), Some(32));
        assert_ne!(written.rev_id(), Some("r41"));
        // The memory's own `rev` counts too (a sync that kept the higher of two copies).
        let ahead = br#"{"rev": 90, "folders": [], "items": []}"#;
        assert_eq!(stamp(ahead, Some(&base)).and_then(|stamped| stamped.rev()), Some(91));
    }

    #[test]
    fn a_write_without_a_base_has_no_parent() {
        let written = stamp(br#"{"version": 1, "parent": "old", "parentDigest": "d", "digest": "x", "items": []}"#, None).expect("a vault");
        assert_eq!(written.rev(), Some(1));
        assert_eq!(written.parent(), None);
        assert_eq!(written.parent_digest(), None);
        assert_ne!(written.digest(), Some("x"));
    }

    #[test]
    fn a_base_known_by_its_fields_stamps_like_the_one_read() {
        let text = br#"{"rev": 7, "revId": "r7", "items": [{"id": "a"}]}"#;
        let read = read(text).expect("a vault");
        let known = Generation::known(read.rev(), read.rev_id().map(str::to_string), read.content().map(str::to_string));
        let written = stamp(text, Some(&known)).expect("a vault");
        assert_eq!((written.rev(), written.parent(), written.parent_digest()), (Some(8), Some("r7"), read.content()));
        assert_eq!(read.relation(&written), generation::Relation::Descends);
    }

    #[test]
    fn the_counter_saturates() {
        let text = format!(r#"{{"rev": {}, "revId": "top", "items": []}}"#, u64::MAX);
        let base = read(text.as_bytes()).expect("a vault");
        assert_eq!(stamp(text.as_bytes(), Some(&base)).and_then(|stamped| stamped.rev()), Some(u64::MAX));
    }

    #[test]
    fn not_a_vault_is_refused() {
        for text in [&b"[1, 2]"[..], b"{\"items\": 3}", b"not json"] {
            assert!(read(text).is_none());
            assert!(stamp(text, None).is_none());
        }
    }
}
