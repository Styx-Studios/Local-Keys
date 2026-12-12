use super::*;
use crate::crypto::KdfParams;
use serde_json::json;

const FAST: KdfParams = KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };

fn session(password: &str) -> SessionKey {
    crypto::create_vault_with(password, b"{}", FAST).expect("test vault").1
}

fn item(id: &str, name: &str, updated: i64) -> Value {
    json!({"id": id, "kind": "login", "name": name, "updatedAt": updated})
}

fn vault(items: Vec<Value>, folders: Vec<Value>) -> Value {
    json!({"version": 1, "folders": folders, "items": items})
}

fn ids(vault: &Value, key: &str) -> Vec<String> {
    let mut ids: Vec<String> = vault[key].as_array().expect("list").iter().filter_map(|it| it["id"].as_str().map(str::to_string)).collect();
    ids.sort();
    ids
}

fn by_id(vault: &Value, key: &str, id: &str) -> Value {
    vault[key].as_array().expect("list").iter().find(|it| it["id"] == id).cloned().expect("entry")
}

/// An item deleted for good here stays deleted while the other copy edits another item.
#[test]
fn an_item_purged_here_stays_purged() {
    let opened = vault(vec![item("a", "A", 10), item("b", "B", 10)], vec![]);
    let memory = vault(vec![item("b", "B", 10)], vec![]);
    let disk = vault(vec![item("a", "A", 10), item("b", "B on the phone", 20)], vec![]);
    let joined = join(&memory, &Base::of(&opened), &disk);
    assert_eq!(ids(&joined.vault, "items"), ["b"], "the purged item came back");
    assert_eq!(by_id(&joined.vault, "items", "b")["name"], json!("B on the phone"));
    assert_eq!(joined.summary, DiskSummary { updated: 1, ..DiskSummary::default() });
}

/// Restoring from the trash only clears `deletedAt`: the older `deletedAt` on disk must not undo it.
#[test]
fn a_restore_here_is_not_undone() {
    let mut trashed = item("a", "A", 10);
    trashed["deletedAt"] = json!(50);
    let opened = vault(vec![trashed.clone()], vec![]);
    let memory = vault(vec![item("a", "A", 10)], vec![]);
    let joined = join(&memory, &Base::of(&opened), &opened);
    assert_eq!(by_id(&joined.vault, "items", "a").get("deletedAt"), None, "the restore was undone");
    assert!(joined.summary.nothing());
}

/// A folder deleted here (its items unlinked, without a time) stays deleted.
#[test]
fn a_folder_deleted_here_stays_deleted() {
    let mut filed = item("a", "A", 10);
    filed["folderId"] = json!("f");
    let opened = vault(vec![filed], vec![json!({"id": "f", "name": "Work"})]);
    let memory = vault(vec![item("a", "A", 10)], vec![]);
    let joined = join(&memory, &Base::of(&opened), &opened);
    assert!(ids(&joined.vault, "folders").is_empty(), "the deleted folder came back");
    assert_eq!(by_id(&joined.vault, "items", "a").get("folderId"), None, "the item went back into the folder");
}

/// An attachment deleted for good here (no time) is not brought back by the unchanged copy on disk.
#[test]
fn an_attachment_purged_here_stays_purged() {
    let mut with_file = item("a", "A", 10);
    with_file["attachments"] = json!([{"id": "x", "name": "scan.pdf", "dataB64": "AAAA"}]);
    let opened = vault(vec![with_file], vec![]);
    let mut without = item("a", "A", 10);
    without["attachments"] = json!([]);
    let memory = vault(vec![without.clone()], vec![]);
    let joined = join(&memory, &Base::of(&opened), &opened);
    assert_eq!(by_id(&joined.vault, "items", "a"), without);
}

/// Changes without a time made on the other copy (a favourite, a folder rename) come in.
#[test]
fn changes_without_a_time_from_the_disk_come_in() {
    let opened = vault(vec![item("a", "A", 10)], vec![json!({"id": "f", "name": "Work"})]);
    let mut favourite = item("a", "A", 10);
    favourite["favorite"] = json!(true);
    let disk = vault(vec![favourite], vec![json!({"id": "f", "name": "Office"})]);
    let joined = join(&opened, &Base::of(&opened), &disk);
    assert_eq!(by_id(&joined.vault, "items", "a")["favorite"], json!(true), "the favourite was lost");
    assert_eq!(by_id(&joined.vault, "folders", "f")["name"], json!("Office"), "the rename was lost");
    assert_eq!(joined.summary, DiskSummary { updated: 1, folders: 1, ..DiskSummary::default() });
}

/// Both sides edited the same item: the newer one wins and it counts as a conflict.
#[test]
fn an_item_edited_on_both_sides_follows_the_time_rule() {
    let opened = vault(vec![item("a", "A", 10)], vec![]);
    let newer_on_disk = join(&vault(vec![item("a", "here", 20)], vec![]), &Base::of(&opened), &vault(vec![item("a", "phone", 30)], vec![]));
    assert_eq!(by_id(&newer_on_disk.vault, "items", "a")["name"], json!("phone"));
    assert_eq!(newer_on_disk.summary.conflicts, 1);
    let newer_here = join(&vault(vec![item("a", "here", 40)], vec![]), &Base::of(&opened), &vault(vec![item("a", "phone", 30)], vec![]));
    assert_eq!(by_id(&newer_here.vault, "items", "a")["name"], json!("here"));
    assert_eq!(newer_here.summary.conflicts, 1);
}

/// The other copy deleted an item nobody changed here: it goes. Changed here and deleted there: it stays.
#[test]
fn deletions_on_disk_apply_unless_changed_here() {
    let opened = vault(vec![item("a", "A", 10), item("b", "B", 10)], vec![]);
    let memory = vault(vec![item("a", "A", 10), item("b", "B edited here", 20)], vec![]);
    let joined = join(&memory, &Base::of(&opened), &vault(vec![], vec![]));
    assert_eq!(ids(&joined.vault, "items"), ["b"]);
    assert_eq!(joined.summary, DiskSummary { deleted: 1, conflicts: 1, ..DiskSummary::default() });
}

/// Items added on either side come in; the counts say what came from the disk.
#[test]
fn additions_on_both_sides_come_in() {
    let opened = vault(vec![item("a", "A", 10)], vec![]);
    let memory = vault(vec![item("a", "A", 10), item("m", "M", 20)], vec![]);
    let disk = vault(vec![item("a", "A", 10), item("d", "D", 20)], vec![json!({"id": "g", "name": "New"})]);
    let joined = join(&memory, &Base::of(&opened), &disk);
    assert_eq!(ids(&joined.vault, "items"), ["a", "d", "m"]);
    assert_eq!(ids(&joined.vault, "folders"), ["g"]);
    assert_eq!(joined.summary, DiskSummary { added: 1, folders: 1, ..DiskSummary::default() });
    assert_eq!(joined.disk_base, Base::of(&disk), "the next base is the version found on disk");
}

/// Through the file: the memory's favourite and the disk's later edit and new item all survive.
#[test]
fn both_sides_survive_the_join_through_the_file() {
    let session = session("qa");
    let opened = vault(vec![item("a", "A", 10), item("b", "B", 10)], vec![]);
    let mut memory = opened.clone();
    memory["items"][0]["favorite"] = json!(true);
    let disk = vault(vec![item("a", "A", 10), item("b", "B edited on the phone", 20), item("c", "C", 30)], vec![]);
    let file = session.seal(&serde_json::to_vec(&disk).expect("json")).expect("seal");
    let joined = merge_disk_version(&memory, &Base::of(&opened), &file, &session).expect("joins");
    assert_eq!(ids(&joined.vault, "items"), ["a", "b", "c"]);
    assert_eq!(by_id(&joined.vault, "items", "a")["favorite"], json!(true));
    assert_eq!(by_id(&joined.vault, "items", "b")["name"], json!("B edited on the phone"));
}

#[test]
fn a_file_sealed_with_another_password_is_not_joined() {
    let file = session("another password").seal(br#"{"items": [], "folders": []}"#).expect("seal");
    let result = merge_disk_version(&json!({"items": []}), &Base::default(), &file, &session("qa"));
    assert_eq!(result.err(), Some(DiskMergeError::OtherKey));
}

/// Same key, other salt or parameters in the header: refused, never rewritten with the session's settings.
#[test]
fn a_file_with_other_key_settings_is_not_joined() {
    let session = session("qa");
    let plain = br#"{"items": [], "folders": []}"#;
    for (salt, params) in [([7u8; 16], FAST), (session_salt_of(&session), KdfParams { m_cost: 16, ..FAST })] {
        let file = crypto::seal_with_settings(&session.key_bytes(), &salt, params, plain).expect("seal");
        let result = merge_disk_version(&json!({"items": []}), &Base::default(), &file, &session);
        assert_eq!(result.err(), Some(DiskMergeError::OtherKeySettings));
    }
}

/// The salt the session seals with (read back from a file it sealed).
fn session_salt_of(session: &SessionKey) -> [u8; 16] {
    let file = session.seal(b"{}").expect("seal");
    file[20..36].try_into().expect("salt")
}

#[test]
fn a_file_that_is_not_a_vault_is_not_joined() {
    let session = session("qa");
    for file in [&b"written by another program"[..], b""] {
        assert_eq!(merge_disk_version(&json!({"items": []}), &Base::default(), file, &session).err(), Some(DiskMergeError::NotAVault));
    }
}

#[test]
fn a_decrypted_file_that_is_not_a_vault_is_not_joined() {
    let session = session("qa");
    for plain in [&b"not json"[..], b"[1, 2]", br#"{"items": "nope"}"#] {
        let file = session.seal(plain).expect("seal");
        assert_eq!(merge_disk_version(&json!({"items": []}), &Base::default(), &file, &session).err(), Some(DiskMergeError::Invalid));
    }
}

#[test]
fn a_newer_format_is_not_joined() {
    let session = session("qa");
    let mut file = session.seal(b"{}").expect("seal");
    file[6] = 99;
    assert_eq!(merge_disk_version(&json!({"items": []}), &Base::default(), &file, &session).err(), Some(DiskMergeError::NewerFormat));
}

/// The fingerprint does not depend on the order of an object's keys.
#[test]
fn the_fingerprint_ignores_key_order() {
    let one: Value = serde_json::from_str(r#"{"id": "a", "name": "A", "updatedAt": 1}"#).expect("json");
    let other: Value = serde_json::from_str(r#"{"updatedAt": 1, "name": "A", "id": "a"}"#).expect("json");
    assert_eq!(digest(&one), digest(&other));
    assert_ne!(digest(&one), digest(&json!({"id": "a", "name": "B", "updatedAt": 1})));
}
