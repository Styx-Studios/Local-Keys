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

/// A sync client put an older copy back (the phone's V0' over this V1): the edit made since and the item added
/// since are not undone, nothing is deleted, and the summary says the disk was an older copy.
#[test]
fn an_older_copy_put_back_on_disk_undoes_nothing() {
    let v1 = vault(vec![item("a", "A edited here", 20), item("b", "B", 10), item("c", "C added here", 15)], vec![]);
    let mut memory = v1.clone();
    memory["items"][1]["favorite"] = json!(true);
    let older = vault(vec![item("a", "A", 10), item("b", "B", 10)], vec![]);
    let joined = join(&memory, &Base::of(&v1), &older);
    assert_eq!(ids(&joined.vault, "items"), ["a", "b", "c"], "an item added here was deleted");
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A edited here"), "the edit was undone");
    assert_eq!(by_id(&joined.vault, "items", "b")["favorite"], json!(true));
    assert!(joined.summary.older_copy);
    assert_eq!(joined.summary.deleted, 0);
}

/// Deleted here, changed on the other copy: the change comes back, as a conflict.
#[test]
fn an_item_deleted_here_and_changed_there_comes_back() {
    let opened = vault(vec![item("a", "A", 10)], vec![]);
    let joined = join(&vault(vec![], vec![]), &Base::of(&opened), &vault(vec![item("a", "A on the phone", 20)], vec![]));
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A on the phone"));
    assert_eq!(joined.summary, DiskSummary { conflicts: 1, ..DiskSummary::default() });
}

/// A folder renamed on both sides (folders have no time): the memory's name stays, as a conflict.
#[test]
fn a_folder_changed_on_both_sides_keeps_the_memory_and_counts_a_conflict() {
    let opened = vault(vec![], vec![json!({"id": "f", "name": "Work"})]);
    let memory = vault(vec![], vec![json!({"id": "f", "name": "Job"})]);
    let disk = vault(vec![], vec![json!({"id": "f", "name": "Office"})]);
    let joined = join(&memory, &Base::of(&opened), &disk);
    assert_eq!(by_id(&joined.vault, "folders", "f")["name"], json!("Job"));
    assert_eq!(joined.summary, DiskSummary { conflicts: 1, ..DiskSummary::default() });
}

/// The other copy took an item out of the trash (only `deletedAt` cleared): it comes in and counts as restored.
#[test]
fn a_restore_on_the_other_copy_comes_in_and_is_counted() {
    let mut trashed = item("a", "A", 10);
    trashed["deletedAt"] = json!(50);
    let opened = vault(vec![trashed], vec![]);
    let mut restored = item("a", "A", 10);
    restored["deletedAt"] = Value::Null;
    let joined = join(&opened, &Base::of(&opened), &vault(vec![restored], vec![]));
    assert!(!in_trash(&by_id(&joined.vault, "items", "a")), "the restore was lost");
    assert_eq!(joined.summary, DiskSummary { restored: 1, ..DiskSummary::default() });
}

/// The other copy is Keys for Android, which writes an untouched item back with its defaults (`favorite: false`,
/// `notes: ""`, `uris: []`, nulls): that is not a change, so the edit made here is not a conflict.
#[test]
fn the_android_form_of_an_untouched_item_is_not_a_change() {
    let desktop = json!({"id": "a", "kind": "login", "name": "Mail", "updatedAt": 9, "login": {"username": "joao", "password": "x"}});
    let android = json!({
        "id": "a", "kind": "login", "name": "Mail", "favorite": false, "folderId": null, "notes": "",
        "createdAt": 0, "updatedAt": 9, "deletedAt": null,
        "login": {"username": "joao", "password": "x", "uris": [], "totp": ""}
    });
    let opened = vault(vec![desktop.clone()], vec![]);
    let mut edited = desktop;
    edited["name"] = json!("Mail (edited here)");
    let joined = join(&vault(vec![edited.clone()], vec![]), &Base::of(&opened), &vault(vec![android], vec![]));
    assert_eq!(by_id(&joined.vault, "items", "a"), edited);
    assert!(joined.summary.nothing(), "{:?}", joined.summary);
}

fn with_rev(mut vault: Value, rev: u64) -> Value {
    vault["rev"] = json!(rev);
    vault
}

/// The vault with a full generation: `rev`, `revId` and, when given, `parent`.
fn with_generation(mut vault: Value, rev: u64, id: &str, parent: Option<&str>) -> Value {
    vault["rev"] = json!(rev);
    vault["revId"] = json!(id);
    if let Some(parent) = parent {
        vault["parent"] = json!(parent);
    }
    vault
}

/// An older copy that differs only by missing an item added here: the generation tells it, nothing is deleted.
#[test]
fn an_older_copy_missing_only_an_item_added_here_deletes_nothing() {
    let v1 = with_rev(vault(vec![item("a", "A", 10), item("c", "C added here", 15)], vec![]), 6);
    let older = with_rev(vault(vec![item("a", "A", 10)], vec![]), 5);
    let joined = join(&v1, &Base::of(&v1), &older);
    assert_eq!(ids(&joined.vault, "items"), ["a", "c"], "the item added here was deleted");
    assert!(joined.summary.older_copy);
    assert_eq!(joined.vault["rev"], json!(6), "the generation went back");
}

/// A desktop write (faithful: its digest is its content's), and the phone's rewrite of it: the phone keeps the root
/// as it read it, so its content no longer matches the digest.
fn written_and_rewritten(items: Vec<Value>, rewrite: impl FnOnce(&mut Value)) -> (Value, Value) {
    let mut written = with_generation(vault(items, vec![]), 5, "r5", Some("r4"));
    seal_digest(&mut written);
    let mut rewritten = written.clone();
    rewrite(&mut rewritten);
    (written, rewritten)
}

/// This computer's clock is ahead: the phone's later edit has a smaller `updatedAt`, but the phone rewrote the base
/// (same `revId`, base faithful, disk rewritten), which proves the file descends from it, so the edit comes in.
#[test]
fn a_clock_ahead_here_does_not_hold_back_the_phone_edit() {
    let (opened, phone) = written_and_rewritten(vec![item("a", "A", 100)], |raw| raw["items"][0] = item("a", "A edited on the phone", 50));
    let joined = join(&opened, &Base::of(&opened), &phone);
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A edited on the phone"));
    assert_eq!(joined.summary, DiskSummary { updated: 1, ..DiskSummary::default() });
}

/// Without `rev` (a file from before the field) the heuristic decides: the same phone edit, older than the
/// base's, marks an older copy and the version here stays.
#[test]
fn without_a_generation_the_heuristic_decides() {
    let opened = vault(vec![item("a", "A", 100)], vec![]);
    let phone = vault(vec![item("a", "A edited on the phone", 50)], vec![]);
    let joined = join(&opened, &Base::of(&opened), &phone);
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A"));
    assert!(joined.summary.older_copy);
}

/// Purged here after the base, and the disk is an older copy that still has it unedited: it does not come back.
/// Edited there after the base, it does (a change is never thrown away).
#[test]
fn an_item_purged_here_does_not_come_back_from_an_older_copy() {
    let v1 = with_rev(vault(vec![item("a", "A", 10), item("c", "C", 10)], vec![json!({"id": "f", "name": "Work"})]), 6);
    let memory = with_rev(vault(vec![item("a", "A", 10)], vec![]), 6);
    let older = with_rev(vault(vec![item("a", "A", 10), item("c", "C", 10)], vec![json!({"id": "f", "name": "Work"})]), 5);
    let joined = join(&memory, &Base::of(&v1), &older);
    assert_eq!(ids(&joined.vault, "items"), ["a"], "the purged item came back");
    assert!(ids(&joined.vault, "folders").is_empty(), "the deleted folder came back");
    let edited = with_rev(vault(vec![item("a", "A", 10), item("c", "C edited there", 30)], vec![]), 5);
    let joined = join(&memory, &Base::of(&v1), &edited);
    assert_eq!(ids(&joined.vault, "items"), ["a", "c"]);
}

/// Each write carries one more than the highest generation seen; a vault without one starts at 1.
#[test]
fn the_next_write_carries_a_higher_generation() {
    let opened = with_rev(vault(vec![], vec![]), 4);
    let mut next = opened.clone();
    stamp_rev(&mut next, Some(&Base::of(&opened)));
    assert_eq!(next["rev"], json!(5));
    let mut synced = with_rev(vault(vec![], vec![]), 9);
    stamp_rev(&mut synced, Some(&Base::of(&opened)));
    assert_eq!(synced["rev"], json!(10), "a sync result holding a higher generation goes past it");
    let mut fresh = vault(vec![], vec![]);
    stamp_rev(&mut fresh, None);
    assert_eq!(fresh["rev"], json!(1));
}

/// Two desktops wrote apart from the same ancestor and both reached `rev` 6; the sync client kept the other one.
/// Same `rev`, another `revId`: a sibling for sure, joined as an older copy - the newer edit here is not undone and
/// the item added here is not deleted.
#[test]
fn a_sibling_with_the_same_rev_undoes_nothing() {
    let here =
        with_generation(vault(vec![item("a", "A edited here", 30), item("b", "B", 10), item("c", "C added here", 25)], vec![]), 6, "a6", Some("r5"));
    let sibling = with_generation(vault(vec![item("a", "A edited there", 20), item("b", "B", 10)], vec![]), 6, "b6", Some("r5"));
    let joined = join(&here, &Base::of(&here), &sibling);
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A edited here"), "the newer edit was undone");
    assert_eq!(ids(&joined.vault, "items"), ["a", "b", "c"], "the item added here was deleted");
    assert!(joined.summary.older_copy);
}

/// A sibling one write further (`rev` 7) whose `parent` is not this base: still not proven; the heuristic.
#[test]
fn a_sibling_with_a_higher_rev_and_another_parent_goes_to_the_heuristic() {
    let here = with_generation(vault(vec![item("a", "A edited here", 30), item("c", "C added here", 25)], vec![]), 6, "a6", Some("r5"));
    let sibling = with_generation(vault(vec![item("a", "A edited there", 20)], vec![]), 7, "b7", Some("b6"));
    let joined = join(&here, &Base::of(&here), &sibling);
    assert_eq!(ids(&joined.vault, "items"), ["a", "c"]);
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A edited here"));
    // The same sibling with no item older than the base: taken as a descendant (Likely), its new item comes in.
    let newer =
        with_generation(vault(vec![item("a", "A edited here", 30), item("c", "C added here", 25), item("d", "D", 40)], vec![]), 7, "b7", Some("b6"));
    assert_eq!(ids(&join(&here, &Base::of(&here), &newer).vault, "items"), ["a", "c", "d"]);
}

/// Another desktop wrote from this base (`parent` = the base's `revId`): proven, its change comes in whatever its
/// clock, and what it deleted goes.
#[test]
fn a_desktop_write_from_the_base_is_proven() {
    let here = with_generation(vault(vec![item("a", "A", 100), item("b", "B", 100)], vec![]), 6, "a6", Some("r5"));
    let mut child = vault(vec![item("a", "A edited there", 60)], vec![]);
    stamp_rev(&mut child, Some(&Base::of(&here)));
    seal_digest(&mut child);
    let joined = join(&here, &Base::of(&here), &child);
    assert_eq!(ids(&joined.vault, "items"), ["a"]);
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A edited there"));
    assert_eq!(joined.summary, DiskSummary { updated: 1, deleted: 1, ..DiskSummary::default() });
    assert_eq!(joined.vault["rev"], json!(7), "the counter holds the highest seen");
}

/// The joined vault, once written, names the version found on disk as its parent: a copy that read that version
/// sees the write as its descendant.
#[test]
fn the_write_after_a_join_chains_to_the_disk_version() {
    let here = with_generation(vault(vec![item("a", "A", 10)], vec![]), 6, "a6", Some("r5"));
    let child = with_generation(vault(vec![item("a", "A", 10), item("d", "D", 20)], vec![]), 7, "c7", Some("a6"));
    let mut joined = join(&here, &Base::of(&here), &child);
    stamp_rev(&mut joined.vault, Some(&joined.disk_base));
    assert_eq!(joined.vault["parent"], json!("c7"));
    assert_eq!(joined.vault["rev"], json!(8));
    let reader = Base::of(&child);
    let after = join(&child, &reader, &joined.vault);
    assert!(!after.summary.older_copy);
}

/// A sibling with the same `rev` that differs only by missing the item added here (no item older than the base,
/// so the heuristic alone would take it as a descendant): the item is not deleted.
#[test]
fn a_sibling_with_the_same_rev_missing_an_item_added_here_does_not_delete_it() {
    let here = with_generation(vault(vec![item("a", "A", 10), item("x", "X added here", 20)], vec![]), 6, "a6", Some("r5"));
    let sibling = with_generation(vault(vec![item("a", "A", 10)], vec![]), 6, "b6", Some("r5"));
    let joined = join(&here, &Base::of(&here), &sibling);
    assert_eq!(ids(&joined.vault, "items"), ["a", "x"], "the item added here was deleted");
    assert!(joined.summary.older_copy);
}

/// The phone rewrote the base and deleted an item: proven, the deletion applies.
#[test]
fn a_phone_rewrite_of_the_base_is_proven() {
    let (opened, phone) = written_and_rewritten(vec![item("a", "A", 10), item("b", "B", 10)], |raw| {
        raw["items"].as_array_mut().expect("items").retain(|it| it["id"] != "b");
    });
    let joined = join(&opened, &Base::of(&opened), &phone);
    assert_eq!(ids(&joined.vault, "items"), ["a"]);
    assert_eq!(joined.summary.deleted, 1);
}

/// X (desktop) -> A' (the phone's rewrite, adding an item) is what this session read; then the sync client puts the
/// original X back. Same `revId`, but the base is a rewrite and the disk the faithful original: an older copy, and
/// nothing the phone added is lost.
#[test]
fn the_original_put_back_over_its_rewrite_loses_nothing() {
    let (original, rewrite) = written_and_rewritten(vec![item("a", "A", 10)], |raw| {
        raw["items"].as_array_mut().expect("items").push(item("p", "added on the phone", 20));
    });
    let joined = join(&rewrite, &Base::of(&rewrite), &original);
    assert_eq!(ids(&joined.vault, "items"), ["a", "p"], "the phone's item was lost");
    assert!(joined.summary.older_copy);
}

/// Same `revId` and no digest (a file from before the field): not proven; the heuristic decides.
#[test]
fn the_same_rev_id_without_a_digest_is_not_proven() {
    let opened = with_generation(vault(vec![item("a", "A", 100)], vec![]), 5, "r5", None);
    let phone = with_generation(vault(vec![item("a", "A edited on the phone", 50)], vec![]), 5, "r5", None);
    let joined = join(&opened, &Base::of(&opened), &phone);
    assert_eq!(by_id(&joined.vault, "items", "a")["name"], json!("A"), "the heuristic sees an older edit");
    assert!(joined.summary.older_copy);
}

/// X (desktop) -> A' (the phone's rewrite: adds p, edits q) is what this session read. Another desktop wrote Y from
/// the original X (its own, earlier edit of q). Y's `parent` is X's `revId`, which A' kept, but its `parentDigest`
/// is X's content, not A''s: not proven, so the heuristic decides - p is not deleted and q follows the time rule.
/// A desktop write Z from A' itself is still proven.
#[test]
fn a_write_from_the_original_is_not_proven_against_its_rewrite() {
    let (original, rewrite) = written_and_rewritten(vec![item("a", "A", 10), item("q", "Q", 10)], |raw| {
        raw["items"][1] = item("q", "Q edited on the phone", 40);
        raw["items"].as_array_mut().expect("items").push(item("p", "added on the phone", 40));
    });
    let mut from_original = original.clone();
    from_original["items"][1] = item("q", "Q edited on the other desktop", 30);
    stamp_rev(&mut from_original, Some(&Base::of(&original)));
    seal_digest(&mut from_original);
    let joined = join(&rewrite, &Base::of(&rewrite), &from_original);
    assert_eq!(ids(&joined.vault, "items"), ["a", "p", "q"], "the phone's item was lost");
    assert_eq!(by_id(&joined.vault, "items", "q")["name"], json!("Q edited on the phone"), "the newer edit lost");

    let mut from_rewrite = rewrite.clone();
    from_rewrite["items"].as_array_mut().expect("items").retain(|it| it["id"] != "p");
    stamp_rev(&mut from_rewrite, Some(&Base::of(&rewrite)));
    seal_digest(&mut from_rewrite);
    let joined = join(&rewrite, &Base::of(&rewrite), &from_rewrite);
    assert_eq!(ids(&joined.vault, "items"), ["a", "q"], "a write from the rewrite is proven: its deletion applies");
}
