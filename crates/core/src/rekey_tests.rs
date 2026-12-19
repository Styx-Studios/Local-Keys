//! Tests of [`super`]: the save of a password change, the clean-up at unlock and what the disk says.

use super::*;
use crate::vault_file::testing::{Scratch, disk_full, refused, rename_refused};

const CHEAP: crypto::KdfParams = crypto::KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };

fn sealed(password: &str) -> Vec<u8> {
    crypto::create_vault_with(password, b"{}", CHEAP).expect("test vault").0
}

fn opens(path: &Path, password: &str) -> bool {
    fs::read(path).is_ok_and(|bytes| crypto::decrypt_vault(password, &bytes).is_ok())
}

/// What the test's vault left in the folder: exactly `expected` among its files (vault, `.bak`, mark, temp files
/// of any format), and, with `old`, none of them opens with that password. Other files are ignored: an antivirus
/// or an indexer may drop one for a moment.
fn assert_left(scratch: &Scratch, expected: &[&str], old: Option<&str>) {
    let ours = scratch.ours();
    assert_eq!(ours, expected, "the vault's files");
    if let Some(old) = old {
        let opening: Vec<&String> = ours.iter().filter(|name| opens(&scratch.0.join(name), old)).collect();
        assert!(opening.is_empty(), "{opening:?} still open with the old password");
    }
}

/// Two states of one vault under `password`, sealed by one session (one salt), as two ordinary saves are.
fn two_states(password: &str) -> (Vec<u8>, Vec<u8>) {
    let (first, session) = crypto::create_vault_with(password, b"{}", CHEAP).expect("test vault");
    (first, session.seal(br#"{"items":[]}"#).expect("second state"))
}

/// The proven case: "Replace" in the create dialog kept the old vault X, the only copy of it, as `.bak`; a
/// damaged mark (cut by a sync client, or planted) sits beside the new vault Y. Unlocking Y touches nothing.
#[test]
fn a_damaged_mark_never_overwrites_a_backup_of_another_vault() {
    let scratch = Scratch::new("rekey-damaged-other");
    let y = sealed("y");
    let path = scratch.vault(&y);
    let x = sealed("x");
    fs::write(vault_file::backup_path(&path), &x).expect("the replaced vault");
    fs::write(marker_path(&path), b"12345").expect("damaged mark");
    let result = resolve_pending(&path, &y);
    assert!(matches!(&result, Some(RekeyCleanup::Pending(reasons)) if reasons.len() == 1), "{result:?}");
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), x, "the only copy of X is kept");
    assert_eq!(fs::read(marker_path(&path)).expect("mark"), b"12345", "nothing is touched");
}

/// A damaged mark with a backup of this very vault (its salt): nothing old is there, so the mark goes.
#[test]
fn a_damaged_mark_beside_a_backup_of_this_vault_is_removed() {
    let scratch = Scratch::new("rekey-damaged-same");
    let (older, current) = two_states("y");
    let path = scratch.vault(&current);
    fs::write(vault_file::backup_path(&path), &older).expect("bak of an ordinary save");
    fs::write(marker_path(&path), b"12345").expect("damaged mark");
    assert_eq!(resolve_pending(&path, &current), Some(RekeyCleanup::Done));
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), older, "the previous good state is kept");
    assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], None);
}

/// A mark larger than any real one (a few salts) is not read whole at every unlock: it counts as damaged,
/// even when it would list this vault's salt, and so touches nothing.
#[test]
fn an_oversized_mark_is_damaged_and_not_read() {
    let (_scratch, path, _) = old_vault("rekey-huge-mark");
    let new = sealed("new");
    fs::write(&path, &new).expect("vault rewritten");
    let mut listed = vec![0; 64 * 1024];
    listed.extend_from_slice(&crypto::read_salt(&new).expect("salt"));
    fs::write(marker_path(&path), &listed).expect("huge mark");
    let bak = fs::read(vault_file::backup_path(&path)).expect("bak");
    assert!(matches!(resolve_pending(&path, &new), Some(RekeyCleanup::Pending(_))));
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), bak, "nothing is touched");
}

/// Without a mark the vault itself is never opened: on a cloud-only or offline folder that would hang the
/// window, and the check runs at every start.
#[test]
fn without_a_mark_the_vault_is_not_read() {
    fn must_not_read(file: &Path) -> Option<HeaderSalt> {
        panic!("'{}' was opened although there is no mark", file.display())
    }
    let scratch = Scratch::new("rekey-no-read");
    let path = scratch.vault(&sealed("new"));
    assert!(!pending_with(&path, must_not_read));
}

/// What the window is told from the disk alone, case by case.
#[test]
fn a_pending_clean_up_is_read_from_the_disk() {
    let scratch = Scratch::new("rekey-pending");
    let (older, current) = two_states("new");
    let path = scratch.vault(&current);
    let backup = vault_file::backup_path(&path);
    assert!(!cleanup_pending(&path), "no mark");
    fs::write(marker_path(&path), crypto::read_salt(&current).expect("salt")).expect("mark");
    assert!(cleanup_pending(&path), "the mark lists this vault");
    fs::write(marker_path(&path), [9; crypto::SALT_BYTES]).expect("mark");
    assert!(!cleanup_pending(&path), "the mark lists another vault (the change has not reached this one)");
    fs::write(marker_path(&path), b"12345").expect("damaged mark");
    assert!(!cleanup_pending(&path), "damaged, no backup");
    fs::write(&backup, &older).expect("bak of this vault");
    assert!(!cleanup_pending(&path), "damaged, backup of this vault");
    fs::write(&backup, sealed("old")).expect("bak of another password");
    assert!(cleanup_pending(&path), "damaged, backup of another salt");
}

/// A damaged mark and no backup: nothing old is there, so the mark goes.
#[test]
fn a_damaged_mark_without_a_backup_is_removed() {
    let scratch = Scratch::new("rekey-damaged-none");
    let y = sealed("y");
    let path = scratch.vault(&y);
    fs::write(marker_path(&path), b"12345").expect("damaged mark");
    assert_eq!(resolve_pending(&path, &y), Some(RekeyCleanup::Done));
    assert_left(&scratch, &["v.tkeys"], None);
}

/// A damaged mark is not removed while a temp file of a dead write of the vault is still there: that file may
/// hold the vault under the old password, and the mark is what brings the clean-up back.
#[test]
fn a_damaged_mark_first_deletes_the_temp_files_dead_writes_left() {
    let scratch = Scratch::new("rekey-damaged-temps");
    let y = sealed("y");
    let path = scratch.vault(&y);
    fs::write(marker_path(&path), b"12345").expect("damaged mark");
    let left = scratch.0.join(format!(".v.tkeys.{}-3.tmp", std::process::id().wrapping_add(1)));
    fs::write(&left, sealed("old")).expect("a temp of a dead write");
    assert_eq!(resolve_pending(&path, &y), Some(RekeyCleanup::Done));
    assert!(!left.exists(), "the temp file went first");
    assert!(!marker_path(&path).exists());
}

/// ... and when one cannot be deleted, the damaged mark stays and the clean-up is reported as pending.
#[test]
fn a_damaged_mark_stays_while_a_temp_file_cannot_be_deleted() {
    let scratch = Scratch::new("rekey-damaged-stuck");
    let y = sealed("y");
    let path = scratch.vault(&y);
    fs::write(marker_path(&path), b"12345").expect("damaged mark");
    let stuck = scratch.0.join(format!(".v.tkeys.{}-3.tmp", std::process::id().wrapping_add(1)));
    fs::create_dir(&stuck).expect("folder in the way");
    fs::write(stuck.join("inside"), b"keeps the folder").expect("fill folder");
    assert!(cleanup_pending(&path), "the window is told before any unlock");
    let cleanup = resolve_pending(&path, &y);
    assert!(matches!(&cleanup, Some(RekeyCleanup::Pending(reasons)) if reasons.len() == 1), "{cleanup:?}");
    assert!(marker_path(&path).exists(), "the mark stays");
    assert!(cleanup_pending(&path), "and the window still warns");
}

/// A valid mark whose clean-up stays pending (a temp file that cannot go): the backup already has this
/// vault's salt (an ordinary save wrote it under the new password), so every unlock leaves it as it is
/// instead of rewriting the previous good state with the current one.
#[test]
fn an_unlock_keeps_a_backup_that_already_has_the_new_password() {
    let scratch = Scratch::new("rekey-same-salt");
    let (older, current) = two_states("new");
    let path = scratch.vault(&current);
    fs::write(vault_file::backup_path(&path), &older).expect("bak of an ordinary save");
    fs::write(marker_path(&path), crypto::read_salt(&current).expect("salt")).expect("mark");
    let stuck = scratch.0.join(format!(".v.tkeys.{}-3.tmp", std::process::id().wrapping_add(1)));
    fs::create_dir(&stuck).expect("folder in the way");
    fs::write(stuck.join("inside"), b"keeps the folder").expect("fill folder");
    assert!(matches!(resolve_pending(&path, &current), Some(RekeyCleanup::Pending(_))));
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), older, "the previous good state is kept");
}

/// A vault under "old" with an older state, also under "old", in `.bak`.
fn old_vault(tag: &str) -> (Scratch, PathBuf, Vec<u8>) {
    let scratch = Scratch::new(tag);
    let current = sealed("old");
    let path = scratch.vault(&current);
    fs::write(vault_file::backup_path(&path), sealed("old")).expect("seed bak");
    (scratch, path, current)
}

#[test]
fn a_password_change_makes_the_backup_a_copy_of_the_new_vault() {
    let (scratch, path, current) = old_vault("rekey");
    let new = sealed("new");
    let rekeyed = save_rekeyed(&path, &new, Some(&Known::of(&current))).expect("rekey");
    assert_eq!(rekeyed, Rekeyed { known: Known::of(&new), cleanup: RekeyCleanup::Done });
    assert_eq!(fs::read(&path).expect("read"), new);
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), new);
    assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], Some("old"));
}

/// Nothing known about the file (a change finishing after the vault was locked): the old `.bak` still goes.
#[test]
fn a_password_change_without_a_known_state_still_replaces_the_backup() {
    let (_scratch, path, _) = old_vault("rekey-unknown");
    let rekeyed = save_rekeyed(&path, &sealed("new"), None).expect("rekey");
    assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
    assert!(opens(&vault_file::backup_path(&path), "new"));
}

#[test]
fn a_password_change_over_an_outside_change_writes_nothing() {
    let (scratch, path, current) = old_vault("rekey-outside");
    fs::write(&path, b"written by another program").expect("outside write");
    assert_eq!(save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))), Err(SaveError::ChangedOnDisk));
    assert_eq!(fs::read(&path).expect("read"), b"written by another program");
    assert!(opens(&vault_file::backup_path(&path), "old"));
    assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], None);
}

/// The mark cannot be written: the change does not start.
#[test]
fn a_mark_that_cannot_be_written_stops_the_change_before_anything_is_written() {
    for mark in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: rename_refused, ..SYSTEM }] {
        let (scratch, path, current) = old_vault("rekey-mark-fails");
        let steps = RekeySteps { mark: &mark, ..REAL };
        let result = rekey_with(&path, &sealed("new"), Some(&Known::of(&current)), &steps);
        assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
        assert_eq!(fs::read(&path).expect("read"), current);
        assert!(opens(&vault_file::backup_path(&path), "old"));
        assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], None);
    }
}

/// The vault's own write fails at any step (read-only folder, disk full, rename refused): the vault and the
/// old `.bak` stay as they were, the mark is taken back and no temp file is left.
#[test]
fn a_password_change_whose_vault_write_fails_leaves_both_files_as_they_were() {
    for vault in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: rename_refused, ..SYSTEM }] {
        let (scratch, path, current) = old_vault("rekey-vault-fails");
        let steps = RekeySteps { vault: &vault, ..REAL };
        let result = rekey_with(&path, &sealed("new"), Some(&Known::of(&current)), &steps);
        assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
        assert_eq!(fs::read(&path).expect("read"), current);
        assert!(opens(&vault_file::backup_path(&path), "old"));
        assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], None);
    }
}

/// The vault was written but its backup cannot be (any step): the old-password `.bak` is deleted.
#[test]
fn a_backup_that_cannot_be_rewritten_after_a_password_change_is_deleted() {
    for backup in [Steps { create: refused, ..SYSTEM }, Steps { fill: disk_full, ..SYSTEM }, Steps { rename: rename_refused, ..SYSTEM }] {
        let (scratch, path, current) = old_vault("rekey-bak-fails");
        let steps = RekeySteps { backup: &backup, ..REAL };
        let rekeyed = rekey_with(&path, &sealed("new"), Some(&Known::of(&current)), &steps).expect("rekey");
        assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
        assert!(opens(&path, "new"));
        assert_left(&scratch, &["v.tkeys"], Some("old"));
    }
}

/// Neither rewritten nor deleted: the vault is changed, the result says what is left and the mark stays.
#[test]
fn a_backup_that_can_be_neither_rewritten_nor_deleted_keeps_the_mark() {
    let scratch = Scratch::new("rekey-bak-stuck");
    let current = sealed("old");
    let path = scratch.vault(&current);
    // A folder holding a file where the `.bak` goes: on Windows the practical stand-in for a backup that can
    // be neither rewritten (the rename onto a folder fails) nor deleted (`remove_file` refuses a folder).
    fs::create_dir(vault_file::backup_path(&path)).expect("folder in the way");
    fs::write(vault_file::backup_path(&path).join("inside"), b"keeps the folder from being removed").expect("fill folder");
    let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
    assert!(matches!(&rekeyed.cleanup, RekeyCleanup::Pending(reasons) if reasons.len() == 1), "{rekeyed:?}");
    assert!(opens(&path, "new"));
    assert!(marker_path(&path).exists(), "the mark stays for the next unlock");
}

fn unreadable(_: &Path) -> io::Result<Vec<u8>> {
    Err(io::Error::new(io::ErrorKind::PermissionDenied, "held by another program"))
}

fn other_bytes(_: &Path) -> io::Result<Vec<u8>> {
    Ok(b"written by another program right after".to_vec())
}

/// The vault was written but cannot be read back, or reads back other bytes: the result says so apart from a
/// stuck backup, and the old-password backup (the only file known to be good) and the mark are kept.
#[test]
fn a_vault_that_cannot_be_checked_after_a_password_change_keeps_the_backup_and_the_mark() {
    for vault in [Steps { read: unreadable, ..SYSTEM }, Steps { read: other_bytes, ..SYSTEM }] {
        let (_scratch, path, current) = old_vault("rekey-unverified");
        let new = sealed("new");
        let steps = RekeySteps { vault: &vault, ..REAL };
        let rekeyed = rekey_with(&path, &new, Some(&Known::of(&current)), &steps).expect("the vault was written");
        assert!(matches!(rekeyed.cleanup, RekeyCleanup::Unverified(_)), "{rekeyed:?}");
        assert_eq!(fs::read(&path).expect("read"), new);
        assert!(opens(&vault_file::backup_path(&path), "old"), "the backup known to be good is kept");
        assert!(marker_path(&path).exists(), "the next unlock finishes the clean-up");
        assert_eq!(resolve_pending(&path, &new), Some(RekeyCleanup::Done));
        assert!(opens(&vault_file::backup_path(&path), "new"));
    }
}

/// Stopped after the mark, before the vault was rewritten: the vault is still under the old password, so an
/// unlock (with the old password) does nothing: the backup of the older state stays, and so does the mark.
#[test]
fn an_unlock_after_a_change_cut_before_the_vault_was_rewritten_changes_nothing() {
    let (_scratch, path, current) = old_vault("rekey-cut-1");
    let new = sealed("new");
    fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&new).expect("salt"))).expect("mark");
    let bak = fs::read(vault_file::backup_path(&path)).expect("bak");
    assert_eq!(resolve_pending(&path, &current), None);
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), bak);
    assert!(marker_path(&path).exists());
}

/// Stopped after the vault was rewritten, before the backup: the unlock (with the new password) replaces the
/// old-password backup and removes the mark.
#[test]
fn an_unlock_after_a_change_cut_after_the_vault_was_rewritten_finishes_it() {
    let (scratch, path, _) = old_vault("rekey-cut-2");
    let new = sealed("new");
    fs::write(&path, &new).expect("vault rewritten");
    fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&new).expect("salt"))).expect("mark");
    assert_eq!(resolve_pending(&path, &new), Some(RekeyCleanup::Done));
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), new);
    assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], Some("old"));
}

/// Stopped after the backup, before the mark went: the unlock only removes the mark.
#[test]
fn an_unlock_after_a_change_cut_before_the_mark_was_removed_removes_it() {
    let scratch = Scratch::new("rekey-cut-3");
    let new = sealed("new");
    let path = scratch.vault(&new);
    fs::write(vault_file::backup_path(&path), &new).expect("bak");
    fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&new).expect("salt"))).expect("mark");
    assert_eq!(resolve_pending(&path, &new), Some(RekeyCleanup::Done));
    assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], None);
}

/// Two changes in a row, the first left pending: the second lists both salts and finishing it clears all.
#[test]
fn a_second_change_finishes_what_the_first_left() {
    let (scratch, path, _) = old_vault("rekey-twice");
    let first = sealed("first");
    fs::write(&path, &first).expect("first change wrote the vault");
    fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&first).expect("salt"))).expect("mark");
    let listed = with_salt(Some(&fs::read(marker_path(&path)).expect("mark")), &[7; crypto::SALT_BYTES]);
    assert_eq!(listed.len(), 2 * crypto::SALT_BYTES, "a second salt is added");
    assert_eq!(with_salt(Some(&listed), &[7; crypto::SALT_BYTES]), listed, "a salt is listed once");
    let second = sealed("second");
    let rekeyed = save_rekeyed(&path, &second, Some(&Known::of(&first))).expect("second change");
    assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
    assert_eq!(fs::read(vault_file::backup_path(&path)).expect("bak"), second);
    assert_left(&scratch, &["v.tkeys", "v.tkeys.bak"], Some("first"));
}

/// Temp files a dead write left beside the vault may hold the old password: the change deletes them, in
/// today's format (`.<name>.<pid>-<n>.tmp`, of the vault or of its `.bak`, from any process, this one's pid
/// included: a dead process's pid can come back) and in the one up to 0.17.0 (`<vault>.tmp`). A temp file a
/// write of this process still holds, and names that only look alike, stay.
#[test]
fn a_password_change_deletes_the_temp_files_dead_writes_left() {
    let (scratch, path, current) = old_vault("rekey-temps");
    let other = std::process::id().wrapping_add(1);
    let mine = std::process::id();
    let left =
        [format!(".v.tkeys.{other}-3.tmp"), format!(".v.tkeys.bak.{other}-0.tmp"), format!(".v.tkeys.{mine}-999999.tmp"), "v.tkeys.tmp".into()];
    let kept = [format!(".v.tkeys.{other}-3.tmp.keep"), format!(".w.tkeys.{other}-1.tmp"), "v.tkeys.bak.tmp".into(), "w.tkeys.tmp".into()];
    for name in left.iter().chain(&kept) {
        fs::write(scratch.0.join(name), sealed("old")).expect("seed temp");
    }
    let live = vault_file::testing::live_temp(&path);
    let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
    assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
    assert!(kept.iter().all(|name| scratch.0.join(name).exists()), "names that only look alike stay");
    let mut expected = vec!["v.tkeys".to_string(), "v.tkeys.bak".to_string(), live.name()];
    expected.sort();
    assert_eq!(scratch.ours(), expected, "the live temp file stays");
}
/// A left-over temp file that cannot be deleted (a folder with that name stands in for it) keeps the mark
/// and is reported, so the window warns and the next unlock tries again.
#[test]
fn a_temp_file_that_cannot_be_deleted_keeps_the_mark() {
    let (scratch, path, current) = old_vault("rekey-temp-stuck");
    let stuck = scratch.0.join(format!(".v.tkeys.{}-3.tmp", std::process::id().wrapping_add(1)));
    fs::create_dir(&stuck).expect("folder in the way");
    fs::write(stuck.join("inside"), b"keeps the folder").expect("fill folder");
    let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
    assert!(matches!(&rekeyed.cleanup, RekeyCleanup::Pending(reasons) if reasons.len() == 1), "{rekeyed:?}");
    assert!(opens(&vault_file::backup_path(&path), "new"), "the backup was still replaced");
    assert!(marker_path(&path).exists());
}

/// Two vaults whose names share more than 40 characters, side by side: cleaning up after a password change of
/// one never deletes a temp file that may be the other's. A tagged one is plainly the other's and is left; an
/// untagged one of 0.17.x (its name cut at 40 characters) may be either's, so it is left and reported.
#[test]
fn a_temp_file_that_may_be_another_vaults_is_never_deleted() {
    let scratch = Scratch::new("rekey-long-names");
    let prefix = "a-vault-with-a-name-longer-than-forty-characters";
    let path = scratch.0.join(format!("{prefix}-one.tkeys"));
    let current = sealed("old");
    fs::write(&path, &current).expect("vault");
    let other = scratch.0.join(format!("{prefix}-two.tkeys"));
    fs::write(&other, sealed("other")).expect("the other vault");
    let other_temp = vault_file::testing::live_temp(&other).name();
    let stem: String = prefix.chars().take(40).collect();
    let ambiguous = format!(".{stem}.{}-7.tmp", std::process::id().wrapping_add(1));
    for name in [&other_temp, &ambiguous] {
        fs::write(scratch.0.join(name), sealed("old")).expect("seed temp");
    }
    let mine = vault_file::testing::live_temp(&path).name();
    fs::write(scratch.0.join(&mine), sealed("old")).expect("a temp of this vault, left by a dead write");
    let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
    assert!(matches!(&rekeyed.cleanup, RekeyCleanup::Pending(reasons) if reasons.len() == 1 && reasons[0].contains(&ambiguous)), "{rekeyed:?}");
    assert!(scratch.0.join(&other_temp).exists() && scratch.0.join(&ambiguous).exists(), "neither is deleted");
    assert!(!scratch.0.join(&mine).exists(), "this vault's own temp file goes");
    assert!(marker_path(&path).exists(), "the clean-up stays pending");
}

/// An untagged temp file of 0.17.x for a name cut at 40 characters, with no other file in the folder whose name
/// starts the same: no other target is possible, so it goes.
#[test]
fn a_cut_temp_name_with_no_other_target_beside_it_is_deleted() {
    let scratch = Scratch::new("rekey-cut-alone");
    let path = scratch.0.join("a-vault-with-a-name-longer-than-forty-characters.tkeys");
    let current = sealed("old");
    fs::write(&path, &current).expect("vault");
    let stem: String = "a-vault-with-a-name-longer-than-forty-characters".chars().take(40).collect();
    let cut = scratch.0.join(format!(".{stem}.{}-7.tmp", std::process::id().wrapping_add(1)));
    fs::write(&cut, sealed("old")).expect("seed temp");
    let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
    assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
    assert!(!cut.exists());
}

/// A long name with both its legacy `<vault>.tmp` and an untagged 0.17.x temp file beside it: the legacy file
/// is the vault's own, not a neighbour the cut name may belong to, so both go in one pass.
#[test]
fn a_legacy_temp_is_not_a_neighbour_of_a_cut_temp_name() {
    let scratch = Scratch::new("rekey-cut-legacy");
    let name = "a-vault-with-a-name-longer-than-forty-characters.tkeys";
    let path = scratch.0.join(name);
    let current = sealed("old");
    fs::write(&path, &current).expect("vault");
    let legacy = scratch.0.join(format!("{name}.tmp"));
    let stem: String = name.chars().take(40).collect();
    let cut = scratch.0.join(format!(".{stem}.{}-7.tmp", std::process::id().wrapping_add(1)));
    for file in [&legacy, &cut] {
        fs::write(file, sealed("old")).expect("seed temp");
    }
    let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
    assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
    assert!(!legacy.exists() && !cut.exists());
}

/// A clean-up queued at unlock runs later: if the vault on disk changed meanwhile (another salt), the bytes
/// that opened prove nothing and nothing is touched.
#[test]
fn a_clean_up_with_bytes_the_disk_no_longer_holds_touches_nothing() {
    let (_scratch, path, _) = old_vault("rekey-stale-bytes");
    let opened = sealed("new");
    fs::write(marker_path(&path), with_salt(None, &crypto::read_salt(&opened).expect("salt"))).expect("mark");
    let later = sealed("later");
    fs::write(&path, &later).expect("the vault changed since the unlock");
    assert_eq!(resolve_pending(&path, &opened), None);
    assert_eq!(fs::read(&path).expect("vault"), later);
    assert!(opens(&vault_file::backup_path(&path), "old"), "the backup is not touched");
    assert!(marker_path(&path).exists(), "the mark stays");
}

/// A name of exactly 40 characters is not cut, but a longer name starting with it would have been cut to the same
/// untagged temp name in 0.17.x: with no such file beside it (its own `.bak` and mark do not count), the temp
/// file is its own and goes.
#[test]
fn an_untagged_temp_of_a_forty_character_name_is_deleted() {
    let scratch = Scratch::new("rekey-forty");
    let name = format!("{}.tkeys", "v".repeat(34));
    assert_eq!(name.chars().count(), 40);
    let path = scratch.0.join(&name);
    let current = sealed("old");
    fs::write(&path, &current).expect("vault");
    fs::write(vault_file::backup_path(&path), sealed("old")).expect("its own backup");
    let untagged = scratch.0.join(format!(".{name}.{}-7.tmp", std::process::id().wrapping_add(1)));
    fs::write(&untagged, sealed("old")).expect("seed temp");
    let rekeyed = save_rekeyed(&path, &sealed("new"), Some(&Known::of(&current))).expect("rekey");
    assert_eq!(rekeyed.cleanup, RekeyCleanup::Done);
    assert!(!untagged.exists());
}
/// The temp name pattern is matched exactly: today's names with the target's tag, and the older untagged ones
/// only when the name was not cut.
#[test]
fn only_exact_temp_names_are_taken_for_a_write_of_the_vault() {
    let tagged = vault_file::temp_name("v.tkeys", 1);
    assert_eq!(vault_file::temp_of(&tagged, "v.tkeys"), TempOf::Yes);
    assert_eq!(vault_file::temp_of(&tagged, "w.tkeys"), TempOf::No);
    assert_eq!(vault_file::temp_of(".v.tkeys.12-3.tmp", "v.tkeys"), TempOf::Yes);
    assert_eq!(vault_file::temp_of(".v.tkeys.bak.12-3.tmp", "v.tkeys"), TempOf::No);
    assert_eq!(vault_file::temp_of(".v.tkeys.12-.tmp", "v.tkeys"), TempOf::No);
    assert_eq!(vault_file::temp_of(".v.tkeys.a2-3.tmp", "v.tkeys"), TempOf::No);
    assert_eq!(vault_file::temp_of("v.tkeys.12-3.tmp", "v.tkeys"), TempOf::No);
    let long = "a-vault-with-a-name-longer-than-forty-characters.tkeys";
    let stem: String = long.chars().take(40).collect();
    assert_eq!(vault_file::temp_of(&format!(".{stem}.7-1.tmp"), long), TempOf::Ambiguous, "a cut untagged name may be another target's");
}

/// No mark: an unlock does nothing (the `.bak` of a vault replaced from the create dialog is kept).
#[test]
fn an_unlock_without_a_mark_leaves_the_backup_alone() {
    let (_scratch, path, current) = old_vault("rekey-none");
    fs::write(vault_file::backup_path(&path), sealed("another vault")).expect("bak of a replaced vault");
    assert_eq!(resolve_pending(&path, &current), None);
    assert!(opens(&vault_file::backup_path(&path), "another vault"));
}
