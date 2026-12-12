//! The open vault's file changed on disk since this session read or wrote it (a sync client delivered the
//! copy another device saved, or another window of the app saved it): bring that version in instead of
//! refusing the save.
//!
//! The version on disk is opened with the open vault's key (the same password: no Argon2 run) and joined
//! with the vault in memory by the "Sync with another copy" rule ([`crate::merge::merge`], `docs/sync-merge.md`):
//! the memory is the current copy, the file is the other one. Nothing is lost on either side within that
//! rule's limits. A file that does not open with this key, or that opens but is not a vault, is not joined:
//! the caller keeps refusing the save and says why ([`DiskMergeError`]).

use serde_json::Value;

use crate::crypto::{self, CryptoError};
use crate::merge::{self, MergeResult};

/// Why the version on disk could not be joined with the vault in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskMergeError {
    /// The file is not a `.tkeys` vault (damaged, truncated or another kind of file).
    NotAVault,
    /// The file uses a format version this build does not know (a newer app wrote it).
    NewerFormat,
    /// The file does not open with this vault's key: the master password was changed on the other copy, or the
    /// file was damaged (the two cannot be told apart, on purpose).
    OtherKey,
    /// The file opens but what is inside is not a vault.
    Invalid,
}

impl std::fmt::Display for DiskMergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DiskMergeError::NotAVault => "the file on disk is not a .tkeys vault",
            DiskMergeError::NewerFormat => "the file on disk uses a newer format version",
            DiskMergeError::OtherKey => "the file on disk does not open with this vault's password",
            DiskMergeError::Invalid => "the file on disk is not a valid vault",
        })
    }
}

impl std::error::Error for DiskMergeError {}

/// Joins `disk_file` (the bytes now at the vault's path) with `memory` (the open vault), `memory` being the
/// current copy. `key` is the open vault's raw key.
///
/// # Errors
/// [`DiskMergeError`]: the file does not open with `key` or is not a vault; nothing is joined.
pub fn merge_disk_version(memory: &Value, disk_file: &[u8], key: &[u8; 32]) -> Result<MergeResult, DiskMergeError> {
    let plain = match crypto::open_with_key(key, disk_file) {
        Ok((plain, _)) => plain,
        Err(CryptoError::BadFormat | CryptoError::Kdf) => return Err(DiskMergeError::NotAVault),
        Err(CryptoError::UnsupportedVersion(_)) => return Err(DiskMergeError::NewerFormat),
        Err(CryptoError::Decrypt) => return Err(DiskMergeError::OtherKey),
    };
    let disk: Value = serde_json::from_slice(&plain).map_err(|_| DiskMergeError::Invalid)?;
    // A decrypted JSON that is not a vault would join as an empty vault and say nothing came in: refused.
    if !vault_shaped(&disk) {
        return Err(DiskMergeError::Invalid);
    }
    Ok(merge::merge(memory, &disk))
}

/// An object whose `items` and `folders`, when present, are lists.
fn vault_shaped(value: &Value) -> bool {
    value.is_object() && value.get("items").is_none_or(Value::is_array) && value.get("folders").is_none_or(Value::is_array)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{KdfParams, SessionKey};
    use serde_json::json;

    const FAST: KdfParams = KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };

    fn session(password: &str) -> SessionKey {
        crypto::create_vault_with(password, b"{}", FAST).expect("test vault").1
    }

    fn item(id: &str, name: &str, updated: i64) -> Value {
        json!({"id": id, "kind": "login", "name": name, "updatedAt": updated})
    }

    fn ids(vault: &Value) -> Vec<String> {
        let mut ids: Vec<String> = vault["items"].as_array().expect("items").iter().filter_map(|it| it["id"].as_str().map(str::to_string)).collect();
        ids.sort();
        ids
    }

    /// The memory changed one item, the other copy added one and edited another later: all three survive.
    #[test]
    fn both_sides_survive_the_join() {
        let session = session("qa");
        let opened = json!({"version": 1, "folders": [], "items": [item("a", "A", 10), item("b", "B", 10)]});
        let mut memory = opened.clone();
        memory["items"][0]["favorite"] = json!(true);
        let mut disk = opened.clone();
        disk["items"][1] = item("b", "B edited on the phone", 20);
        disk["items"].as_array_mut().expect("items").push(item("c", "C", 30));
        let file = session.seal(&serde_json::to_vec(&disk).expect("json")).expect("seal");

        let joined = merge_disk_version(&memory, &file, &session.key_bytes()).expect("joins");

        assert_eq!(ids(&joined.vault), ["a", "b", "c"]);
        let by_id = |id: &str| joined.vault["items"].as_array().expect("items").iter().find(|it| it["id"] == id).cloned().expect("item");
        assert_eq!(by_id("a")["favorite"], json!(true), "the change in memory was lost");
        assert_eq!(by_id("b")["name"], json!("B edited on the phone"), "the newer edit on disk was lost");
        assert_eq!(joined.summary.added, 1);
        assert_eq!(joined.summary.updated, 1);
    }

    #[test]
    fn a_file_sealed_with_another_password_is_not_joined() {
        let other = session("another password");
        let file = other.seal(br#"{"items": [], "folders": []}"#).expect("seal");
        let result = merge_disk_version(&json!({"items": []}), &file, &session("qa").key_bytes());
        assert_eq!(result.err(), Some(DiskMergeError::OtherKey));
    }

    #[test]
    fn a_file_that_is_not_a_vault_is_not_joined() {
        let key = session("qa").key_bytes();
        assert_eq!(merge_disk_version(&json!({"items": []}), b"written by another program", &key).err(), Some(DiskMergeError::NotAVault));
        assert_eq!(merge_disk_version(&json!({"items": []}), b"", &key).err(), Some(DiskMergeError::NotAVault));
    }

    #[test]
    fn a_decrypted_file_that_is_not_a_vault_is_not_joined() {
        let session = session("qa");
        for plain in [&b"not json"[..], b"[1, 2]", br#"{"items": "nope"}"#] {
            let file = session.seal(plain).expect("seal");
            assert_eq!(merge_disk_version(&json!({"items": []}), &file, &session.key_bytes()).err(), Some(DiskMergeError::Invalid));
        }
    }

    #[test]
    fn a_newer_format_is_not_joined() {
        let session = session("qa");
        let mut file = session.seal(b"{}").expect("seal");
        file[6] = 99;
        assert_eq!(merge_disk_version(&json!({"items": []}), &file, &session.key_bytes()).err(), Some(DiskMergeError::NewerFormat));
    }
}
