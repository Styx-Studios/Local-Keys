//! Closing the app with something unsaved in it: by an update, by Exit and at the end of the Windows session.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use craft_update::updater::Action;
use eframe::SessionEndPhase;

use super::*;

/// Longer than any save of a test takes.
const LONG: std::time::Duration = std::time::Duration::from_secs(20);

/// A job (or a write) that no thread will ever answer: what is left when its thread could not start.
fn job_without_an_answer(app: &mut KeysApp, label: &'static str) {
    let (_, silent) = std::sync::mpsc::channel();
    app.job_rx = Some(silent);
    app.job_label = Some(label);
}

/// The commands the window got in one frame of the app.
fn frame_commands(app: &mut KeysApp) -> Vec<egui::ViewportCommand> {
    let ctx = egui::Context::default();
    egui_extras::install_image_loaders(&ctx);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.frame(ui));
    // Nothing paints here.
    output.textures_delta.clear();
    output.viewport_output.into_values().flat_map(|view| view.commands).collect()
}

/// The change of the master password holds the saves until its job answers. A job whose thread never started
/// answers nothing: the vault goes back to taking changes, instead of refusing them until it is locked.
#[test]
fn a_password_change_that_never_ran_frees_the_vault() {
    let (mut app, dir) = saved("change-never-ran");
    app.write_wait = Some(crate::WriteWait::Rekey);
    job_without_an_answer(&mut app, "changing the master password…");
    let mut harness = harness(app);
    harness.run_steps(2);
    let app = harness.state_mut();
    assert!(app.job_label.is_none());
    assert!(app.write_wait.is_none(), "the vault still waits for a password change that is not running");
    let id = item_id(app, "1lib.sk");
    app.toggle_favorite(&id);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Exit with a vault that can't be saved: the window stays, says so, and the offer of an update leaves the front
/// of that warning.
#[test]
fn an_exit_that_is_held_back_takes_the_offer_off_the_warning() {
    let (mut app, dir) = saved("exit-held-back");
    let path = PathBuf::from(&app.path);
    let writable = vault_read_only(&path);
    let id = item_id(&app, "1lib.sk");
    app.toggle_favorite(&id);
    app.updater.offer_without_a_pause(fake_release());
    app.quit.store(true, Ordering::Relaxed);
    let commands = frame_commands(&mut app);
    vault_writable(&path, writable);
    assert!(commands.contains(&egui::ViewportCommand::CancelClose), "{commands:?}");
    assert!(!commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
    assert!(app.quit_blocked && app.is_dirty());
    assert!(!app.updater.prompt_open(), "the offer covers the warning");
    app.force_quit = true;
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An update that waits for the app to close is a strip in the corner, and the app stays usable: the bar of the
/// selection stays in the footer and its keys act.
#[test]
fn an_update_that_waits_leaves_the_list_usable() {
    let mut app = unlocked("update-strip", Prefs::new("en", ThemeMode::Dark));
    let paths = craft_update::Paths::under(&scratch("update-strip-updater"));
    // As another window of the app would leave it: the window lock held, and the update scheduled.
    let other_window = craft_update::self_update::hold_window_lock(&paths).expect("the lock of the other window");
    std::fs::write(paths.cache.join("update-pending.txt"), "99999999999\n").expect("the update that waits");
    app.updater = KeysApp::new_updater().with_paths(paths).with_source(Arc::new(|| Ok(Some(fake_release()))));
    let mut harness = harness(app);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    harness.state_mut().updater.check_now(&ctx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !harness.state().updater.prompt_open() {
        assert!(std::time::Instant::now() < deadline, "the check did not answer");
        std::thread::sleep(std::time::Duration::from_millis(5));
        harness.run_steps(1);
    }
    harness.run_steps(2);
    assert!(harness.query_by_label("Call off the update").is_some(), "the strip is there");
    assert!(!harness.state().any_modal_open(), "the strip counts as a dialog over the app");
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    shot(&mut harness, "update-strip");
    press(&mut harness, egui::Key::Delete, egui::Modifiers::NONE);
    assert!(harness.state().batch_delete_ask.is_some(), "the keys of the selection are dead under the strip");
    drop(other_window);
}

/// Settings that can't be written say so: the choice holds until the app closes and is gone after that.
#[test]
fn settings_that_could_not_be_saved_say_so() {
    let mut app = app("prefs-refused", Prefs::new("en", ThemeMode::Dark));
    // A folder where the file goes.
    std::fs::create_dir_all(&app.config_file).expect("temp dir");
    app.set_folder_filter(None);
    let toast = app.toast.as_ref().map(|(message, _)| message.as_str()).unwrap_or_default();
    assert!(toast.starts_with("the settings could not be saved"), "{toast:?}");
}

// ── An update waits for what is open ─────────────────────────────────────────────────────────────────────────

/// One turn of the update card, with `answer` in the place of the real card's. Returns what the card was told
/// about closing the app.
fn update_step(app: &mut KeysApp, answer: Action) -> bool {
    let ctx = egui::Context::default();
    let mut answer = Some(answer);
    let mut told = None;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        if let Some(answer) = answer.take() {
            app.update_step(ui.ctx(), |_, _, can_close| {
                told = Some(can_close);
                answer
            });
        }
    });
    // Nothing paints here.
    output.textures_delta.clear();
    told.expect("the card was asked")
}

/// With `open` done to an unlocked vault that had nothing unsaved, the card is told to wait.
fn holds(name: &str, open: impl FnOnce(&mut KeysApp)) {
    let mut app = unlocked(name, Prefs::new("en", ThemeMode::Dark));
    app.saved_version = app.state_version;
    assert!(update_step(&mut app, Action::None), "{name}: something held the app before");
    open(&mut app);
    assert!(!update_step(&mut app, Action::None), "{name}: an update would close over it");
    assert!(!app.quit.load(Ordering::Relaxed));
    app.force_quit = true;
}

/// One test for each thing an update waits for.
macro_rules! an_update_waits_for {
    ($($name:ident: $open:expr;)+) => {
        mod an_update_waits_for {
            use super::*;
            $(
                #[test]
                fn $name() {
                    holds(concat!("waits-", stringify!($name)), $open);
                }
            )+
        }
    };
}

an_update_waits_for! {
    a_new_item: |app| app.form_open = true;
    an_item_being_edited: |app| {
        app.form_open = true;
        app.form_edit_id = Some(item_id(app, "1lib.sk"));
    };
    a_change_not_saved: |app| app.state_version += 1;
    a_save_in_the_queue: |app| app.queue_rekey_cleanup(String::new(), Vec::new());
    a_password_change_being_written: |app| app.write_wait = Some(crate::WriteWait::Rekey);
    a_job: |app| job_without_an_answer(app, "importing…");
    a_file_still_written_after_the_lock: |app| {
        let writing = app.file_jobs.clone();
        app.lock();
        app.app_ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, writing));
    };
    a_file_dialog: |app| {
        assert!(app.pickers.ask(&egui::Context::default(), crate::pickers::Ask::File(app.file_dialog()), Box::new(|_, _| {})));
    };
    the_answer_of_a_file_dialog: |app| app.pickers.push_for_test(crate::pickers::Picked { paths: Vec::new(), then: Box::new(|_, _| {}) });
    an_attachment_waiting_for_a_yes: |app| {
        let read = crate::jobs::AttachmentRead { item_id: "a".into(), name: "a.txt".into(), mime: "text/plain", size: 1, data_b64: "QQ==".into() };
        app.attach_warn = Some(crate::AttachWarning { read, predicted: 1 });
    };
    the_path_of_an_attachment: |app| {
        app.attach_item = Some(item_id(app, "1lib.sk"));
        app.attach_path = "a.txt".into();
    };
    the_name_of_a_new_folder: |app| {
        app.folder_new_open = true;
        app.folder_new = "Bank".into();
    };
    a_folder_being_renamed: |app| {
        app.folders_open = true;
        app.folder_edit_id = Some("a".into());
    };
    a_generated_password: |app| {
        app.gen_open = true;
        app.gen_result = "x".into();
    };
    the_file_to_import: |app| {
        app.import_open = true;
        app.import_path = "a.json".into();
    };
    the_file_to_export: |app| {
        app.export_open = true;
        app.export_path = "a.csv".into();
    };
    a_vault_to_export: |app| app.export_vault_open = true;
    a_vault_to_merge: |app| app.merge_open = true;
    the_summary_of_a_merge: |app| {
        let (merged, summary) = (serde_json::Value::Null, Default::default());
        app.merge_plan = Some(crate::MergePlan { other_path: String::new(), merged, summary, version: 0 });
    };
    the_summary_of_a_sync: |app| app.sync_open = true;
    a_new_master_password: |app| {
        app.change_open = true;
        app.chg_new = "x".into();
    };
    the_password_of_a_new_vault: |app| {
        app.lock();
        app.new_master = "x".into();
    };
    the_password_of_a_new_vault_confirmed: |app| {
        app.lock();
        app.new_confirm = "x".into();
    };
    the_password_of_the_file_to_import: |app| {
        app.import_open = true;
        app.import_password = "x".into();
    };
    the_old_master_password: |app| {
        app.change_open = true;
        app.chg_old = "x".into();
    };
    the_new_master_password_confirmed: |app| {
        app.change_open = true;
        app.chg_confirm = "x".into();
    };
}

/// What is only on the screen holds nothing: an update that waited for it could wait for ever.
#[test]
fn an_update_does_not_wait_for_what_loses_nothing() {
    let mut app = unlocked("update-free", Prefs::new("en", ThemeMode::Dark));
    app.saved_version = app.state_version;
    app.search = "lib".into();
    app.folder_filter = Some("a".into());
    app.settings_open = true;
    app.trash_open = true;
    app.new_kind_open = true;
    app.gen_open = true;
    app.folders_open = true;
    app.import_open = true;
    app.export_open = true;
    app.change_open = true;
    app.attach_item = Some(item_id(&app, "1lib.sk"));
    app.delete_ask = Some((String::new(), String::new()));
    assert!(update_step(&mut app, Action::None));
    app.lock();
    // Quick to type again, and forgotten there it would hold the update for days.
    app.master = "x".into();
    assert!(update_step(&mut app, Action::None), "the password that unlocks");
}

/// The real card, as each frame shows it: with a form open, UPDATE AND RESTART is refused and nothing is installed.
///
/// A program run by cargo is offered only the download, unless a variable says otherwise, and a debug build alone
/// reads it: the test runs itself again with that variable. The release it offers has no file for any system, so not
/// even an app that forgets to refuse gets to the network or to a file.
#[cfg(debug_assertions)]
#[test]
fn the_update_card_of_the_frame_refuses_over_an_open_form() {
    const NAME: &str = "ui_tests::closing::the_update_card_of_the_frame_refuses_over_an_open_form";
    if std::env::var_os(craft_update::self_update::DEV_VAR).is_none() {
        let again = std::process::Command::new(std::env::current_exe().expect("this program"))
            .args(["--exact", NAME, "--nocapture"])
            .env(craft_update::self_update::DEV_VAR, "1")
            .output()
            .expect("the program starts");
        let said = String::from_utf8_lossy(&again.stdout);
        assert!(again.status.success() && said.contains("1 passed"), "{said}\n{}", String::from_utf8_lossy(&again.stderr));
        return;
    }
    let mut app = unlocked("update-refused", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Login);
    app.add_name = "half".into();
    let mut harness = harness_wh(app, 900.0, 900.0);
    harness.run_steps(2);
    let nothing = craft_update::Asset { name: "nothing.txt".into(), size: 0, url: String::new(), sha256: None };
    harness.state_mut().updater.offer_without_a_pause(craft_update::Release { assets: vec![nothing], ..fake_release() });
    harness.run_steps(3);
    harness.get_by_label("UPDATE AND RESTART").click();
    harness.run_steps(3);
    harness.get_by_label_contains("Save or close your open work first");
    assert!(harness.state().form_open && !harness.state().quit.load(Ordering::Relaxed));
}

/// The commands the window got when its X is clicked.
fn click_the_x(app: &mut KeysApp) -> Vec<egui::ViewportCommand> {
    let ctx = egui::Context::default();
    egui_extras::install_image_loaders(&ctx);
    let mut input = egui::RawInput::default();
    input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    let mut output = ctx.run_ui(input, |ui| app.frame(ui));
    output.textures_delta.clear();
    output.viewport_output.into_values().flat_map(|view| view.commands).collect()
}

/// Without a tray (it could not start) a hidden window would have no way back: the X closes the app, by the way of
/// Exit, and the vault is saved.
#[test]
fn without_a_tray_the_x_saves_and_closes() {
    let (mut app, dir) = saved("x-no-tray");
    let id = item_id(&app, "1lib.sk");
    app.toggle_favorite(&id);
    let commands = click_the_x(&mut app);
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose), "the window was only hidden: {commands:?}");
    assert!(commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
    assert!(favorite_on_disk(&app, "1lib.sk"));
    let _ = std::fs::remove_dir_all(&dir);
}

// ── A copied password doesn't outlive the app ────────────────────────────────────────────────────────────────

/// Only this process clears a copied password. It takes it away when it closes, so an update doesn't wait for it.
#[test]
fn closing_the_app_clears_the_copied_password() {
    let (mut app, _dir) = saved("copy-close");
    app.system.copy_secret("x".into()).expect("a copy");
    assert!(update_step(&mut app, Action::None), "an update waits for the clipboard");
    app.quit.store(true, Ordering::Relaxed);
    let commands = frame_commands(&mut app);
    assert!(commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
    assert_eq!(app.system.clipboard(), "");
    assert!(!app.system.clearing_clipboard());
}

/// The same when the app ends some other way, and after "Quit without saving".
#[test]
fn an_app_that_ends_clears_the_copied_password() {
    let mut app = unlocked("copy-drop", Prefs::new("en", ThemeMode::Dark));
    app.force_quit = true;
    let system = app.system.clone();
    system.copy_secret("x".into()).expect("a copy");
    drop(app);
    assert_eq!(system.clipboard(), "");
}

/// What the person copied after the password is not the app's to clear, nor is a user name.
#[test]
fn closing_the_app_leaves_what_was_copied_since() {
    for secret_first in [true, false] {
        let mut app = unlocked("copy-since", Prefs::new("en", ThemeMode::Dark));
        app.force_quit = true;
        let system = app.system.clone();
        if secret_first {
            system.copy_secret("x".into()).expect("a copy");
        }
        system.copy_text("mine".into()).expect("a copy");
        drop(app);
        assert_eq!(system.clipboard(), "mine");
    }
}

/// An exit that is held back clears nothing: the app goes on, and so do the 30 seconds.
#[test]
fn an_exit_that_is_held_back_leaves_the_copied_password() {
    let (mut app, _dir) = saved("copy-held-back");
    let path = PathBuf::from(&app.path);
    let writable = vault_read_only(&path);
    let id = item_id(&app, "1lib.sk");
    app.toggle_favorite(&id);
    app.system.copy_secret("x".into()).expect("a copy");
    app.quit.store(true, Ordering::Relaxed);
    let commands = frame_commands(&mut app);
    vault_writable(&path, writable);
    assert!(commands.contains(&egui::ViewportCommand::CancelClose), "{commands:?}");
    assert_eq!(app.system.clipboard(), "x");
    app.force_quit = true;
}

/// The end of the Windows session clears it only when it is certain: at `Query` the session may still go on.
#[test]
fn the_end_of_the_session_clears_the_copied_password() {
    for force_quit in [false, true] {
        let mut app = app("copy-session", Prefs::new("en", ThemeMode::Dark));
        app.force_quit = force_quit;
        app.system.copy_secret("x".into()).expect("a copy");
        session(&mut app, SessionEndPhase::Query);
        session(&mut app, SessionEndPhase::Cancelled);
        assert_eq!(app.system.clipboard(), "x");
        session(&mut app, SessionEndPhase::Ending);
        assert_eq!(app.system.clipboard(), "");
    }
}

/// A job that writes a file holds the app until the file is there, also with the vault locked meanwhile.
#[test]
fn an_export_holds_the_app_until_its_file_is_written() {
    let (mut app, dir) = saved("export-holds");
    let target = dir.join("new.tkeys");
    let job = crate::jobs::Job::ExportVault {
        target: target.display().to_string(),
        raw: app.raw.clone().expect("an open vault"),
        ids: vec![item_id(&app, "1lib.sk")],
        password: zeroize::Zeroizing::new("x".into()),
        params: crate::crypto::KdfParams { m_cost: 19 * 1024, t_cost: 4, p_cost: 1 },
    };
    app.start_job(&egui::Context::default(), "creating the new vault…", job);
    app.lock();
    let deadline = std::time::Instant::now() + LONG;
    // Asked before looking for the file: once nothing holds the app, it has to be there.
    while app.holds_open_work() {
        assert!(std::time::Instant::now() < deadline, "the job never let the app go");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(target.exists(), "the app was free to close before the file was written");
}

/// Only `Close` closes the app, by the way of Exit: the vault is saved on the way.
#[test]
fn the_close_of_an_update_goes_by_the_way_of_exit() {
    let (mut app, dir) = saved("update-close");
    assert!(update_step(&mut app, Action::None));
    assert!(!app.quit.load(Ordering::Relaxed));
    let hold = app.writer.hold_next(1);
    let id = item_id(&app, "1lib.sk");
    app.toggle_favorite(&id);
    hold.wait_until_held();
    assert!(!update_step(&mut app, Action::None), "a save on its way");
    update_step(&mut app, Action::Close);
    assert!(app.quit.load(Ordering::Relaxed), "the app was asked to close");
    hold.release();
    let commands = frame_commands(&mut app);
    assert!(commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
    assert_eq!(item_named(&vault_on_disk(&app), "1lib.sk").expect("the item")["favorite"], true);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

// ── The end of the Windows session ───────────────────────────────────────────────────────────────────────────

fn session(app: &mut KeysApp, phase: SessionEndPhase) {
    eframe::App::on_session_end(app, &eframe::SessionEnding::new(phase));
}

fn favorite_on_disk(app: &KeysApp, name: &str) -> bool {
    item_named(&vault_on_disk(app), name).expect("the item")["favorite"] == true
}

/// Windows ends the process without closing the window: the save on its way and the change that waited for its turn
/// are on disk when the system is answered, at both phases.
#[test]
fn the_end_of_the_session_waits_for_the_vault() {
    let (mut app, dir) = saved("session-end");
    let hold = app.writer.hold_next(1);
    let (first, second) = (item_id(&app, "1lib.sk"), item_id(&app, "account.matrix.org"));
    app.toggle_favorite(&first);
    hold.wait_until_held();
    app.toggle_favorite(&second);
    hold.release();
    session(&mut app, SessionEndPhase::Query);
    assert!(!app.is_dirty() && !app.save_busy_now());
    assert!(favorite_on_disk(&app, "1lib.sk") && favorite_on_disk(&app, "account.matrix.org"));
    app.toggle_favorite(&second);
    session(&mut app, SessionEndPhase::Ending);
    assert!(!app.is_dirty() && !favorite_on_disk(&app, "account.matrix.org"));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A save that had failed is tried once more: the file may be writable again. A session that goes on tries nothing.
#[test]
fn the_end_of_the_session_tries_a_failed_save_again() {
    let (mut app, dir) = saved("session-end-retry");
    let path = PathBuf::from(&app.path);
    let writable = vault_read_only(&path);
    let id = item_id(&app, "1lib.sk");
    app.toggle_favorite(&id);
    app.save_within(LONG);
    assert!(app.save_err.is_some() && app.is_dirty());
    // Refused again: it answers and doesn't insist.
    session(&mut app, SessionEndPhase::Query);
    assert!(app.is_dirty() && !app.save_busy_now());
    vault_writable(&path, writable);
    session(&mut app, SessionEndPhase::Cancelled);
    assert!(app.is_dirty() && !favorite_on_disk(&app, "1lib.sk"));
    session(&mut app, SessionEndPhase::Ending);
    assert!(!app.is_dirty() && favorite_on_disk(&app, "1lib.sk"));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A write that takes too long doesn't hold Windows, no second one starts beside it, and the vault on disk stays the
/// previous one, whole, until the write ends.
#[test]
fn the_end_of_the_session_does_not_wait_for_ever() {
    let (mut app, dir) = saved("session-end-slow");
    let hold = app.writer.hold_next(1);
    let id = item_id(&app, "1lib.sk");
    app.toggle_favorite(&id);
    hold.wait_until_held();
    let started = std::time::Instant::now();
    app.save_within(std::time::Duration::from_millis(50));
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(app.is_dirty() && app.writer.is_busy() && app.write_queue.is_empty());
    assert!(!favorite_on_disk(&app, "1lib.sk"));
    hold.release();
    app.save_within(LONG);
    assert!(!app.is_dirty() && favorite_on_disk(&app, "1lib.sk"));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A form being filled in is not written: half an edit doesn't take the place of a good entry. And nothing is written
/// after "Quit without saving".
#[test]
fn the_end_of_the_session_writes_no_draft() {
    let (mut app, dir) = saved("session-end-draft");
    let path = PathBuf::from(&app.path);
    let before = std::fs::read(&path).expect("the vault");
    app.form_open = true;
    app.form_edit_id = Some(item_id(&app, "1lib.sk"));
    app.add_name = "half".into();
    session(&mut app, SessionEndPhase::Query);
    session(&mut app, SessionEndPhase::Ending);
    assert!(app.form_open && std::fs::read(&path).expect("the vault") == before);
    app.state_version += 1;
    app.force_quit = true;
    session(&mut app, SessionEndPhase::Ending);
    assert!(std::fs::read(&path).expect("the vault") == before);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
