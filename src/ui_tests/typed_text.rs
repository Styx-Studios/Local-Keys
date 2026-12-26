//! What was typed in a field stays with what it was typed for: the editing history of the text fields (undo, redo)
//! goes when the vault is locked or opened, and when a form or a dialog opens or closes.

use super::*;

use egui::{Key, Modifiers};
use egui_kittest::Node;

const ENGLISH: fn() -> Prefs = || Prefs::new("en", ThemeMode::Dark);
/// The password of the vaults [`saved`] writes.
const VAULT_PASSWORD: &str = "qa";
/// A second and a half at the harness's 60 frames per second: egui makes an undo point of a text that stays the same
/// for one second in the field with the keyboard.
const PAUSE: usize = 90;
/// The fields of the lock screen named "Master password": the one that unlocks and the new vault's.
const UNLOCK: (&str, usize) = ("Master password", 0);
const NEW_VAULT: (&str, usize) = ("Master password", 1);
const NEW_VAULT_AGAIN: (&str, usize) = ("Confirm password", 0);

type Screen = Harness<'static, KeysApp>;
/// A text field: its name, and which one of that name.
type Field = (&'static str, usize);
/// A way of seeing that the vault was written, and the name of its test vault.
type Wait = (&'static str, fn(&mut Screen));

fn node<'a>(harness: &'a Screen, (name, nth): Field) -> Node<'a> {
    let is_field = |node: &Node<'_>| matches!(node.accesskit_node().role(), Role::TextInput | Role::PasswordInput | Role::MultilineTextInput);
    harness.get_all_by_label(name).filter(is_field).nth(nth).unwrap_or_else(|| panic!("no field {name} ({nth})"))
}

/// What the field shows (a dot for each character of a hidden one).
fn shown(harness: &Screen, field: Field) -> String {
    node(harness, field).accesskit_node().data().value().unwrap_or_default().to_string()
}

fn focus(harness: &mut Screen, field: Field) {
    node(harness, field).focus();
    harness.run_steps(2);
    assert!(node(harness, field).accesskit_node().is_focused(), "{field:?} has the keyboard");
}

/// Types `text` in place of what the field has and waits until it is an undo point. The undo and the redo that prove it
/// is one are part of the test: without them a pause too short would let everything below pass.
fn type_and_pause(harness: &mut Screen, field: Field, text: &str) {
    focus(harness, field);
    harness.run_steps(PAUSE);
    let before = shown(harness, field);
    press_with(harness, Key::A, Modifiers::COMMAND);
    harness.input_mut().events.push(egui::Event::Text(text.into()));
    harness.run_steps(PAUSE);
    let after = shown(harness, field);
    assert_ne!(before, after, "{field:?} took the text");
    press_with(harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(shown(harness, field), before, "{field:?}: there is something to undo");
    press_with(harness, Key::Y, Modifiers::COMMAND);
    assert_eq!(shown(harness, field), after, "{field:?}: and to redo");
}

/// Undo and redo, by each of their keys, leave the field as it is.
#[track_caller]
fn has_no_past(harness: &mut Screen, field: Field, told: &str) {
    let now = shown(harness, field);
    focus(harness, field);
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    for (key, modifiers) in [(Key::Z, Modifiers::COMMAND), (Key::Y, Modifiers::COMMAND), (Key::Z, shift)] {
        press_with(harness, key, modifiers);
        assert_eq!(shown(harness, field), now, "{told}: {key:?} brought back a text in {field:?}");
    }
}

/// A saved vault opened by hand: the password typed on the lock screen, a pause, Enter.
fn opened_by_hand(name: &str) -> (Screen, PathBuf) {
    let (mut app, dir) = saved(name);
    app.lock();
    let mut harness = harness(app);
    harness.run_steps(2);
    type_and_pause(&mut harness, UNLOCK, VAULT_PASSWORD);
    press(&mut harness, Key::Enter, Modifiers::NONE);
    wait_for_job(&mut harness);
    assert!(!harness.state().locked(), "{:?}", harness.state().err);
    (harness, dir)
}

/// Locked, and nothing on the lock screen leads back in without the password.
#[track_caller]
fn stays_locked(mut harness: Screen, dir: &Path, told: &str) {
    harness.run_steps(2);
    assert!(harness.state().locked(), "{told}: locked");
    has_no_past(&mut harness, UNLOCK, told);
    press(&mut harness, Key::Enter, Modifiers::NONE);
    assert!(harness.state().job_label.is_none() && harness.state().master.is_empty(), "{told}: something was there to unlock with");
    wait_for_job(&mut harness);
    assert!(harness.state().locked(), "{told}: the vault opened again");
    harness.state_mut().force_quit = true;
    drop(harness);
    let _ = std::fs::remove_dir_all(dir);
}

// ── every way of locking ─────────────────────────────────────────────────────────────────────────────────────

#[test]
fn the_lock_button_forgets_the_typed_password() {
    let (mut harness, dir) = opened_by_hand("typed-lock-button");
    click_labelled_button(&mut harness, "Lock");
    stays_locked(harness, &dir, "the button");
}

#[test]
fn the_lock_command_forgets_the_typed_password() {
    let (mut harness, dir) = opened_by_hand("typed-lock-command");
    press_with(&mut harness, Key::K, Modifiers::COMMAND);
    harness.input_mut().events.push(egui::Event::Text("lock".into()));
    harness.run_steps(2);
    press(&mut harness, Key::Enter, Modifiers::NONE);
    stays_locked(harness, &dir, "the palette");
}

#[test]
fn locking_without_saving_forgets_the_typed_password() {
    let (mut harness, dir) = opened_by_hand("typed-lock-unsaved");
    let path = PathBuf::from(&harness.state().path);
    let writable = vault_read_only(&path);
    let id = item_id(harness.state(), "1lib.sk");
    harness.state_mut().toggle_favorite(&id);
    wait_writes_in(&mut harness);
    click_labelled_button(&mut harness, "Lock");
    assert!(!harness.state().locked(), "the save failed");
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Lock without saving");
    vault_writable(&path, writable);
    stays_locked(harness, &dir, "without saving");
}

/// The change of the master password locks when its write is done, which can be seen by a frame, by whatever waits for
/// the saves, or at the end of the Windows session (that one may be called off).
#[test]
fn changing_the_master_password_forgets_the_typed_one() {
    let waits: [Wait; 3] = [
        ("typed-rekey-frame", |harness| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !harness.state().locked() {
                assert!(std::time::Instant::now() < deadline, "the write did not end");
                std::thread::sleep(std::time::Duration::from_millis(5));
                harness.run_steps(1);
            }
        }),
        ("typed-rekey-flush", wait_writes_in),
        ("typed-rekey-session-end", |harness| harness.state_mut().session_ending(eframe::SessionEndPhase::Query)),
    ];
    for (name, wait) in waits {
        let (mut harness, dir) = opened_by_hand(name);
        let path = PathBuf::from(&harness.state().path);
        finish_rekey(&mut harness, &path);
        wait(&mut harness);
        stays_locked(harness, &dir, name);
    }
}

/// A way of losing the session that nobody wrote yet, and that forgets to call `lock`.
#[test]
fn a_session_lost_in_any_other_way_forgets_the_typed_password() {
    let (mut harness, dir) = opened_by_hand("typed-session-lost");
    harness.state_mut().session = None;
    harness.state_mut().raw = None;
    stays_locked(harness, &dir, "no session");
}

/// Opened and locked again with no frame in between: the screen looks the same as before.
#[test]
fn a_vault_locked_before_the_next_frame_forgets_the_typed_password() {
    let (mut app, dir) = saved("typed-no-frame");
    let raw = app.raw.clone().expect("a vault");
    app.lock();
    let mut harness = harness(app);
    harness.run_steps(2);
    type_and_pause(&mut harness, UNLOCK, VAULT_PASSWORD);
    harness.state_mut().adopt(crate::crypto::test_session(), raw);
    harness.state_mut().lock();
    stays_locked(harness, &dir, "no frame");
}

/// What was undone before the vault opened doesn't come back by a redo after it is locked.
#[test]
fn a_password_taken_back_before_opening_is_forgotten_too() {
    let (mut app, dir) = saved("typed-redo");
    let raw = app.raw.clone().expect("a vault");
    app.lock();
    let mut harness = harness(app);
    harness.run_steps(2);
    type_and_pause(&mut harness, UNLOCK, VAULT_PASSWORD);
    press_with(&mut harness, Key::Z, Modifiers::COMMAND);
    // The stored key opens the vault with the field empty.
    harness.state_mut().adopt(crate::crypto::test_session(), raw);
    harness.run_steps(2);
    harness.state_mut().lock();
    harness.run_steps(2);
    focus(&mut harness, UNLOCK);
    press_with(&mut harness, Key::Y, Modifiers::COMMAND);
    assert!(harness.state().master.is_empty(), "the redo brought the password back");
    stays_locked(harness, &dir, "redo");
}

/// A password that did not open the vault is often the right one of another: it leaves the field for good.
#[test]
fn a_refused_password_does_not_come_back() {
    let (mut app, dir) = saved("typed-refused");
    app.lock();
    let mut harness = harness(app);
    harness.run_steps(2);
    type_and_pause(&mut harness, UNLOCK, "not this one");
    press(&mut harness, Key::Enter, Modifiers::NONE);
    wait_for_job(&mut harness);
    assert!(harness.state().err.is_some(), "refused");
    stays_locked(harness, &dir, "refused");
}

/// While the vault is open, the password that opened it is in no field's history either.
#[test]
fn an_open_vault_keeps_no_history_of_the_lock_screen() {
    let (harness, dir) = opened_by_hand("typed-open");
    let left = harness.ctx.data(|data| data.count::<egui::text_edit::TextEditState>());
    // The search is the only text field of the open vault.
    assert!(left <= 1, "{left} fields with a history");
    drop(harness);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_passwords_of_a_new_vault_are_forgotten() {
    let mut app = app("typed-new-vault", ENGLISH());
    app.path = scratch("typed-new-vault").join("novo.tkeys").display().to_string();
    let mut harness = harness(app);
    harness.run_steps(2);
    for field in [NEW_VAULT, NEW_VAULT_AGAIN] {
        type_and_pause(&mut harness, field, "new vault");
    }
    // What the job that creates the vault ends with (its key derivation is too slow here).
    let raw = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("an empty vault");
    harness.state_mut().adopt(crate::crypto::test_session(), raw);
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Lock");
    assert!(harness.state().locked());
    for field in [UNLOCK, NEW_VAULT, NEW_VAULT_AGAIN] {
        has_no_past(&mut harness, field, "a new vault");
    }
}

/// Forgetting the history takes neither the keyboard nor the text from who is typing.
#[test]
fn who_is_typing_keeps_the_field() {
    let mut app = app("typed-keeps", ENGLISH());
    app.path = "C:\\tmp\\cofre.tkeys".into();
    // The line of the error is there from the start: a line that comes up moves what is below it.
    app.err = Some("an error".into());
    let mut harness = harness(app);
    harness.run_steps(2);
    // A vault being opened, for as long as `answer` is there.
    let (answer, waiting) = std::sync::mpsc::channel();
    harness.state_mut().job_rx = Some(waiting);
    harness.state_mut().job_label = Some("unlocking…");
    type_and_pause(&mut harness, NEW_VAULT, "abc");
    drop(answer);
    harness.run_steps(2);
    assert!(harness.state().job_label.is_none(), "the job ended while the person typed");
    harness.input_mut().events.push(egui::Event::Text("d".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().new_master, "abcd");
    assert!(node(&harness, NEW_VAULT).accesskit_node().is_focused());
}

// ── the open vault: one item, one dialog, never the next ─────────────────────────────────────────────────────

/// Every text of the item form.
fn form_texts(app: &KeysApp) -> Vec<String> {
    let fixed = [
        &app.add_name,
        &app.add_user,
        &app.add_pass,
        &app.add_totp,
        &app.add_url,
        &app.add_notes,
        &app.add_cardholder,
        &app.add_brand,
        &app.add_number,
        &app.add_exp,
        &app.add_code,
        &app.add_first,
        &app.add_last,
        &app.add_email,
        &app.add_phone,
        &app.add_address,
    ];
    fixed.into_iter().chain(app.form_custom.iter().flat_map(|field| [&field.name, &field.value])).cloned().collect()
}

fn hidden_field(value: &str) -> FormCustomField {
    FormCustomField { id: String::new(), name: "PIN".into(), value: value.into(), hidden: true, revealed: false }
}

/// Types in each of `fields` of one item's form, leaves it by Cancel and opens the next item's: undo gives nothing.
fn next_form_is_clean(mut harness: Screen, fields: &[(Field, &str)], open: fn(&mut KeysApp), open_next: fn(&mut KeysApp)) {
    harness.run_steps(2);
    for &(field, text) in fields {
        open(harness.state_mut());
        harness.run_steps(12);
        type_and_pause(&mut harness, field, text);
        click_labelled_button(&mut harness, "Cancel");
        assert!(!harness.state().form_open);
        open_next(harness.state_mut());
        harness.run_steps(12);
        let own = form_texts(harness.state());
        has_no_past(&mut harness, field, "the next item");
        assert_eq!(form_texts(harness.state()), own, "{field:?}: the next item has something of the one before");
        click_labelled_button(&mut harness, "Cancel");
    }
}

#[test]
fn a_login_does_not_reach_the_next_item() {
    let harness = harness_wh(unlocked("typed-login", ENGLISH()), 900.0, 1000.0);
    let fields = [
        (("Title", 0), "Bank"),
        (("Username", 0), "someone"),
        (("Password", 0), "first secret"),
        (("URL", 0), "https://bank.example"),
        (("TOTP", 0), "GEZDGNBVGY3TQOJQ"),
        (("Notes", 0), "the answer is blue"),
        (("Value", 0), "4321"),
    ];
    next_form_is_clean(
        harness,
        &fields,
        |app| {
            app.open_edit_form(&item_id(app, "1lib.sk"));
            app.form_custom.push(hidden_field(""));
        },
        |app| {
            app.open_edit_form(&item_id(app, "account.matrix.org"));
            app.form_custom.push(hidden_field("99"));
        },
    );
}

#[test]
fn a_card_does_not_reach_the_next_item() {
    let harness = harness_wh(unlocked_kinds("typed-card", ENGLISH()), 900.0, 1000.0);
    let fields = [(("Number", 0), "4111111111111111"), (("Security code", 0), "9876")];
    next_form_is_clean(harness, &fields, |app| app.open_edit_form(&item_id(app, "Nubank")), |app| app.open_add_form(NewKind::Card));
}

/// By the buttons, and with Save in the place of Cancel: the form of the next item opens in the middle of a frame.
#[test]
fn a_saved_password_does_not_reach_the_next_item_opened_by_its_button() {
    let mut app = unlocked("typed-saved", ENGLISH());
    app.path = scratch("typed-saved-vault").join("vault.tkeys").display().to_string();
    let (first, next) = (item_id(&app, "1lib.sk"), item_id(&app, "account.matrix.org"));
    app.open_edit_form(&first);
    let mut harness = harness_wh(app, 900.0, 900.0);
    harness.run_steps(12);
    type_and_pause(&mut harness, ("Password", 0), "first secret");
    click_labelled_button(&mut harness, "Save");
    assert!(!harness.state().form_open);
    harness.state_mut().search = "account".into();
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Edit");
    harness.run_steps(12);
    assert_eq!(harness.state().form_edit_id.as_deref(), Some(next.as_str()));
    has_no_past(&mut harness, ("Password", 0), "the next item");
    assert_eq!(harness.state().add_pass, "x");
    harness.state_mut().force_quit = true;
}

/// Removing a custom field moves the ones below it up, into the places of the fields before.
#[test]
fn a_removed_field_does_not_reach_the_one_that_takes_its_place() {
    let mut app = unlocked("typed-custom", ENGLISH());
    let id = item_id(&app, "1lib.sk");
    app.open_edit_form(&id);
    app.form_custom.extend([hidden_field(""), hidden_field("99")]);
    let mut harness = harness_wh(app, 900.0, 1000.0);
    harness.run_steps(12);
    type_and_pause(&mut harness, ("Value", 0), "4321");
    harness.get_all_by_label("Remove field").next().expect("the button of the first").click();
    harness.run_steps(4);
    assert_eq!(harness.state().form_custom.len(), 1);
    has_no_past(&mut harness, ("Value", 0), "the field that is left");
    assert_eq!(harness.state().form_custom[0].value, "99");
}

/// A dialog with a password closed by Cancel and opened again.
fn reopened_dialog_is_clean(name: &str, fields: &[Field], open: fn(&mut KeysApp)) {
    let mut harness = harness_wh(unlocked(name, ENGLISH()), 900.0, 900.0);
    harness.run_steps(2);
    for &field in fields {
        open(harness.state_mut());
        harness.run_steps(12);
        type_and_pause(&mut harness, field, "dialog secret");
        click_labelled_button(&mut harness, "Cancel");
        harness.run_steps(2);
        open(harness.state_mut());
        harness.run_steps(12);
        assert_eq!(shown(&harness, field), "", "{field:?} opens empty");
        has_no_past(&mut harness, field, "opened again");
        click_labelled_button(&mut harness, "Cancel");
    }
}

#[test]
fn the_import_password_is_forgotten() {
    reopened_dialog_is_clean("typed-import", &[("File password", 0)], |app| app.import_open = true);
}

#[test]
fn the_passwords_of_a_change_are_forgotten() {
    let fields = [("Current password", 0), ("New password", 0), ("Confirm new password", 0)];
    reopened_dialog_is_clean("typed-change", &fields, |app| app.change_open = true);
}

#[test]
fn the_password_of_the_other_vault_is_forgotten() {
    reopened_dialog_is_clean("typed-merge", &[("Password", 0)], |app| app.merge_open = true);
}

#[test]
fn the_passwords_of_an_exported_vault_are_forgotten() {
    let fields = [("Password", 0), ("Confirm password", 0)];
    reopened_dialog_is_clean("typed-export", &fields, |app| app.export_vault_chosen("C:\\tmp\\novo.tkeys".into()));
}

#[test]
fn a_generated_password_is_forgotten() {
    let mut harness = harness_wh(unlocked("typed-generator", ENGLISH()), 900.0, 900.0);
    harness.run_steps(2);
    let mut made = Vec::new();
    for _ in 0..2 {
        harness.state_mut().gen_open = true;
        harness.run_steps(12);
        click_labelled_button(&mut harness, "Generate");
        focus(&mut harness, ("Password", 0));
        harness.run_steps(PAUSE);
        made.push(harness.state().gen_result.clone());
        has_no_past(&mut harness, ("Password", 0), "generated");
        click_labelled_button(&mut harness, "Close");
        assert!(!harness.state().gen_open);
    }
    assert_ne!(made[0], made[1]);
}

// ── what else keeps a text ───────────────────────────────────────────────────────────────────────────────────

/// Locking empties every text of the item form, whatever its kind.
#[test]
fn locking_empties_the_whole_item_form() {
    let mut app = unlocked("typed-form-lock", ENGLISH());
    let id = item_id(&app, "account.matrix.org");
    app.open_edit_form(&id);
    app.form_custom.push(hidden_field("4321"));
    app.totp_pending = Some("otpauth://totp/x?secret=GEZDGNBVGY3TQOJQ".into());
    assert!(!app.add_name.is_empty() && !app.add_user.is_empty() && !app.add_totp.is_empty());
    app.lock();
    let left: Vec<String> = form_texts(&app).into_iter().filter(|text| !text.is_empty()).collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(app.totp_pending.is_none());
}

/// The image chosen for a TOTP key arrives after its form is gone: it goes nowhere.
#[test]
fn an_image_chosen_for_a_form_that_is_gone_is_not_read() {
    let folder = scratch("typed-late-image");
    std::fs::create_dir_all(&folder).expect("temp dir");
    let image = folder.join("no-image.png");
    std::fs::write(&image, "not an image").expect("the file");
    let mut app = unlocked("typed-late-image-app", ENGLISH());
    let id = item_id(&app, "1lib.sk");
    app.open_edit_form(&id);
    app.totp_file_then()(&mut app, vec![image.clone()]);
    assert!(app.toast.take().is_some(), "with the form open it is read, and refused");
    let asked_by_this_form = app.totp_file_then();
    app.close_form_buffers();
    app.form_open = false;
    let other = item_id(&app, "account.matrix.org");
    app.open_edit_form(&other);
    asked_by_this_form(&mut app, vec![image.clone()]);
    assert!(app.toast.is_none(), "read for another form");
    let asked_before_locking = app.totp_file_then();
    app.lock();
    asked_before_locking(&mut app, vec![image]);
    assert!(app.toast.is_none() && app.add_totp.is_empty(), "read with the vault locked");
}

// ── the rule, in the text of the sources ─────────────────────────────────────────────────────────────────────

/// `main.rs` without its tests, and the bodies of its methods by name.
fn methods() -> (String, Vec<(String, String)>) {
    let source = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs")).expect("main.rs").replace('\r', "");
    let code = source.split_once("\nmod tests {").expect("the tests are at the end").0.to_string();
    let methods = code
        .split("\n    fn ")
        .skip(1)
        .map(|method| {
            (method.split(['(', '<']).next().unwrap_or_default().to_string(), method.split("\n    }\n").next().unwrap_or_default().to_string())
        })
        .collect();
    (code, methods)
}

/// The session ends in `lock` and nowhere else, and one function forgets what was typed.
#[test]
fn only_lock_ends_the_session() {
    let (code, methods) = methods();
    let sets = |what: &str| -> Vec<&str> { methods.iter().filter(|(_, body)| body.contains(what)).map(|(name, _)| name.as_str()).collect() };
    assert_eq!(sets("self.session = "), ["lock", "adopt"]);
    assert_eq!(code.matches("self.session = ").count(), 2);
    for other in ["self.session.take()", "mem::take(&mut self.session)", "mem::replace(&mut self.session,"] {
        assert!(!code.contains(other), "{other}: the vault is locked by `lock`");
    }
    assert_eq!(sets("remove_by_type::<egui::text_edit::TextEditState>"), ["forget_typed_text"]);
    let frame = &methods.iter().find(|(name, _)| name == "frame").expect("frame").1;
    let (before, after) = frame.split_once("Panel::top(").expect("the first thing drawn");
    assert!(before.contains("self.forget_typed_text(ctx);"), "before the first field");
    assert!(after.trim_end().ends_with("self.forget_typed_text(ctx);"), "after the last field");
}

/// Each dialog with a text field is one of the places `forget_typed_text` tells apart.
#[test]
fn every_dialog_with_a_text_field_is_a_typing_place() {
    let (_, methods) = methods();
    let places = &methods.iter().find(|(name, _)| name == "typing_place_now").expect("typing_place_now").1;
    let mut seen = 0;
    for (name, body) in methods.iter().filter(|(name, _)| name.ends_with("_modal")) {
        if !["line(", "block(", "TextEdit::"].iter().any(|field| body.contains(&format!("ui.add({field}")) || body.contains(&format!(".add({field}")))
        {
            continue;
        }
        seen += 1;
        // The state the dialog opens by is the first one it reads.
        let start = body.find("self.").expect("a dialog reads its state") + "self.".len();
        let start = if body[start..].starts_with("job_label") { body[start..].find("self.").map_or(start, |next| start + next + 5) } else { start };
        let opens_by: String = body[start..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        assert!(places.contains(&format!("self.{opens_by}")), "{name} opens by {opens_by}, which typing_place_now leaves out");
    }
    assert!(seen >= 9, "{seen} dialogs with a text field: the search no longer finds them");
}
