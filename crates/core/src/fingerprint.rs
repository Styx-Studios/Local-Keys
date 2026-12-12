//! The fingerprint of a vault entry (item or folder): SHA-256 of a canonical form of its JSON, so the same
//! meaning always gives the same fingerprint, whichever app wrote it.
//!
//! The canonical form:
//! - object keys in sorted order, whatever the map type;
//! - a member whose value carries no information is left out, so it equals a missing key: `null` (the
//!   normalisation `merge_other` already uses), and the defaults Keys for Android writes back for a key that was
//!   missing (`Item.toJson` / `Login.toJson` in `android/.../data/vault/Vault.kt`): `""`, `[]`, `false` and `0`.
//!   Every reader of the format treats those the same as an absent key (`optString("")`, `optBoolean(false)`,
//!   `optLong(0)`, an absent list is empty), so leaving them out never hides a change of meaning. Array elements
//!   are never left out: their position is part of the content.

use serde_json::Value;
use sha2::{Digest, Sha256};

pub type Hash = [u8; 32];

/// The fingerprint of `value`.
pub fn digest(value: &Value) -> Hash {
    let mut hasher = Sha256::new();
    feed(&mut hasher, value);
    hasher.finalize().into()
}

/// A member value that means the same as a missing key.
fn means_absent(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(list) => list.is_empty(),
        Value::Object(_) => false,
    }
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
            let mut members: Vec<(&String, &Value)> = map.iter().filter(|(_, member)| !means_absent(member)).collect();
            members.sort_by(|a, b| a.0.cmp(b.0));
            hasher.update(b"{");
            hasher.update((members.len() as u64).to_le_bytes());
            for (key, member) in members {
                feed_text(hasher, key);
                feed(hasher, member);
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
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_order_does_not_matter() {
        let one: Value = serde_json::from_str(r#"{"id": "a", "name": "A", "updatedAt": 1}"#).expect("json");
        let other: Value = serde_json::from_str(r#"{"updatedAt": 1, "name": "A", "id": "a"}"#).expect("json");
        assert_eq!(digest(&one), digest(&other));
        assert_ne!(digest(&one), digest(&json!({"id": "a", "name": "B", "updatedAt": 1})));
    }

    /// A login as the desktop writes it and as Keys for Android writes it back (`Item.toJson`), unchanged.
    #[test]
    fn the_android_form_of_a_desktop_item_is_the_same_item() {
        let desktop = json!({
            "id": "a", "kind": "login", "name": "Mail", "createdAt": 5, "updatedAt": 9,
            "login": {"username": "joao", "password": "x"}
        });
        let android = json!({
            "id": "a", "kind": "login", "name": "Mail", "favorite": false, "folderId": null, "notes": "",
            "createdAt": 5, "updatedAt": 9, "deletedAt": null,
            "login": {"username": "joao", "password": "x", "uris": [], "totp": ""}
        });
        assert_eq!(digest(&desktop), digest(&android));
    }

    #[test]
    fn a_change_of_meaning_still_shows() {
        let base = json!({"id": "a", "favorite": false, "login": {"uris": [], "totp": ""}});
        for changed in [
            json!({"id": "a", "favorite": true, "login": {"uris": [], "totp": ""}}),
            json!({"id": "a", "favorite": false, "login": {"uris": ["https://x"], "totp": ""}}),
            json!({"id": "a", "favorite": false, "login": {"uris": [], "totp": "JBSWY3DP"}}),
            json!({"id": "a", "deletedAt": 7}),
        ] {
            assert_ne!(digest(&base), digest(&changed), "{changed}");
        }
        // Elements of a list are content: an empty string in a list is not dropped.
        assert_ne!(digest(&json!({"uris": ["", "a"]})), digest(&json!({"uris": ["a"]})));
    }
}
