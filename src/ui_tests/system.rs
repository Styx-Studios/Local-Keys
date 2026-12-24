//! The tests stay out of the system of whoever runs them: its clipboard, its credential store, its settings, its
//! browser and its file dialogs.

use super::*;

/// The one file that reaches the system, and the declaration that leaves it out of the test program.
const REAL: &str = "system/real.rs";
const LEFT_OUT: &str = "#[cfg(not(test))]\nmod real;";

/// What reaches the system, as it is written in Rust: the crates of the clipboard and of the credential store, what
/// opens an address, the native dialogs and the person's settings folder.
const REACHES: [&str; 11] = [
    "arboard::",
    "clipboard_win::",
    "keyring::",
    "ShellExecute",
    "xdg-open",
    "winreg::",
    ".pick_file()",
    ".pick_files()",
    ".save_file()",
    "config_dir(",
    "\"APPDATA\"",
];

/// What a test must not start by itself: another program, the tray, the app as `main` makes it, an updater with the
/// person's folders; and the temporary folders that nobody removes. A test may only run itself again.
const NOT_IN_TESTS: [&str; 5] = ["Command::new(", "craft_tray::spawn", "KeysApp::new(", "Updater::new(", "temp_dir()"];

/// Whatever reaches the system is in one file, which is not compiled in the tests: a test can't get there, not even
/// by mistake. Said of the text of the sources, so nothing of the system is read to prove it.
#[test]
fn the_code_that_reaches_the_system_is_not_in_the_test_program() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    let mut found = Vec::new();
    for path in &files {
        let name = path.strip_prefix(&src).expect("inside src").to_string_lossy().replace('\\', "/");
        // This list, and the function that reads the variable (the last test here says who calls it).
        if name == REAL || name == "ui_tests/system.rs" || name == "prefs.rs" {
            continue;
        }
        let text = std::fs::read_to_string(path).expect("a source file");
        for (number, line) in text.lines().enumerate().filter(|(_, line)| !line.trim_start().starts_with("//")) {
            found.extend(REACHES.iter().filter(|what| line.contains(**what)).map(|what| format!("{name}:{}: {what}", number + 1)));
            // An alias would hide the crate from the list.
            let import = line.trim_start().trim_start_matches("pub ").strip_prefix("use ").unwrap_or_default();
            if ["arboard", "clipboard_win", "keyring", "winreg"].iter().any(|krate| import.trim_start_matches("::").starts_with(krate)) {
                found.push(format!("{name}:{}: {line}", number + 1));
            }
        }
        if name != "scratch.rs" {
            // The test files, and the tests at the end of the others.
            let tests = if name.starts_with("ui_tests") { text.as_str() } else { text.split_once("mod tests {").map_or("", |(_, tests)| tests) };
            for line in tests.lines().filter(|line| !line.trim_start().starts_with("//") && !line.contains("Command::new(std::env::current_exe()")) {
                found.extend(NOT_IN_TESTS.iter().filter(|what| line.contains(**what)).map(|what| format!("the tests of {name}: {what}")));
            }
        }
    }
    assert!(found.is_empty(), "reaches the system outside {REAL}:\n{}", found.join("\n"));
    let declared = std::fs::read_to_string(src.join("system.rs")).expect("system.rs").replace('\r', "");
    assert!(declared.contains(LEFT_OUT) && declared.matches("mod real;").count() == 1, "{REAL} is compiled in the tests");
}

/// The settings of an app made by a test are not the person's, whichever way it was made.
#[test]
fn the_settings_of_a_test_are_not_the_persons() {
    let fresh = KeysApp::bare(Prefs::new("en", ThemeMode::Dark));
    let theirs = crate::prefs::config_dir(crate::APP_ID);
    for file in [&fresh.config_file, &fresh.state_file, &crate::state_path()] {
        assert!(file.starts_with(std::env::temp_dir()) && !file.starts_with(&theirs), "{file:?}");
    }
}

/// Each app of a test has a clipboard of its own, and a password that expires takes only itself away.
#[test]
fn a_copy_stays_in_the_app_that_made_it() {
    let make = |name| app(name, Prefs::new("en", ThemeMode::Dark));
    let (one, other) = (make("copy-one"), make("copy-other"));
    one.system.copy_secret("a".into()).expect("a copy");
    assert_eq!((one.system.clipboard(), other.system.clipboard()), ("a".into(), String::new()));
    assert!(one.system.clearing_clipboard() && !other.system.clearing_clipboard());
    one.system.copy_text("b".into()).expect("a copy");
    one.system.let_the_copy_expire(one.system.last_copy());
    assert_eq!(one.system.clipboard(), "b", "what was copied since stays");
    one.system.copy_secret("c".into()).expect("a copy");
    let first = one.system.last_copy();
    // The same password again: it has its own 30 seconds, which the end of the first ones doesn't cut short.
    one.system.copy_secret("c".into()).expect("a copy");
    one.system.let_the_copy_expire(first);
    assert_eq!(one.system.clipboard(), "c");
    one.system.let_the_copy_expire(one.system.last_copy());
    assert!(one.system.clipboard().is_empty() && !one.system.clearing_clipboard());
}

/// The buttons of the list copy what they say; only the password is one to clear.
#[test]
fn the_buttons_of_the_list_copy_the_user_and_the_password() {
    let mut app = unlocked("copy-list", Prefs::new("en", ThemeMode::Dark));
    app.search = "1lib".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label("Username").click();
    harness.run_steps(2);
    assert_eq!(harness.state().system.clipboard(), "hades");
    assert!(!harness.state().system.clearing_clipboard());
    harness.get_by_label("Password").click();
    harness.run_steps(2);
    assert_eq!(harness.state().system.clipboard(), "x");
    assert!(harness.state().system.clearing_clipboard());
}

/// "Paste image" with no image, and with one that has no QR code.
#[test]
fn pasting_an_image_reads_the_clipboard_of_the_app() {
    let mut app = app("paste-image", Prefs::new("en", ThemeMode::Dark));
    let said = |app: &KeysApp| app.toast.as_ref().map(|(text, _)| text.clone()).unwrap_or_default();
    app.paste_totp_image();
    assert_eq!(said(&app), "the clipboard has no image");
    app.system.put_image(image::RgbaImage::new(32, 32));
    app.paste_totp_image();
    assert_eq!(said(&app), "no QR code found in the image");
}

/// Quick unlock: the stored key opens the vault without the password; one that no longer fits is forgotten.
#[test]
fn the_stored_key_opens_the_vault_and_is_forgotten_when_it_no_longer_fits() {
    let (mut app, dir) = saved("quick-key");
    let path = app.path.clone();
    let session = app.session.take().expect("an open vault");
    app.store_quick_key(&session);
    app.session = Some(session);
    app.lock();
    app.path = path.clone();
    app.try_quick_unlock();
    assert!(!app.locked() && app.quick_ativa, "{:?}", app.err);
    app.lock();
    app.path = path.clone();
    app.system.store_key(&path, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
    app.try_quick_unlock();
    assert!(app.locked() && !app.quick_ativa);
    assert_eq!(app.system.forgotten(), [path]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The page of a release opens in the browser through the app's system.
#[test]
fn the_page_of_a_release_opens_through_the_system() {
    let mut app = app("open-page", Prefs::new("en", ThemeMode::Dark));
    let page = fake_release().html_url;
    let mut answer = Some(craft_update::updater::Action::OpenUrl(page.clone()));
    app.update_step(&egui::Context::default(), |_, _, _| answer.take().expect("asked once"));
    assert_eq!(app.system.opened(), [page]);
}

/// A generated password and a one-time code are secrets too: cleared after a while, and kept out of the history.
#[test]
fn the_generator_and_the_code_copy_as_secrets() {
    let mut app = unlocked("copy-generated", Prefs::new("en", ThemeMode::Dark));
    app.gen_open = true;
    app.gen_result = "generated".into();
    let mut harness = harness(app);
    harness.run_steps(3);
    harness.get_by_label("Copy").click();
    harness.run_steps(2);
    assert_eq!(harness.state().system.clipboard(), "generated");
    assert!(harness.state().system.clearing_clipboard(), "copied as plain text");

    let mut harness = harness_wh(unlocked("copy-code", Prefs::new("en", ThemeMode::Dark)), 480.0, 640.0);
    harness.run_steps(2);
    harness.get_by_label("TOTP").click();
    harness.run_steps(2);
    let code = harness.state().system.clipboard();
    assert!(code.len() == 6 && code.bytes().all(|digit| digit.is_ascii_digit()), "not a code");
    assert!(harness.state().system.clearing_clipboard(), "copied as plain text");
}
