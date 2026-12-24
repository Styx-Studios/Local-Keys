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
        }
    }
    assert!(found.is_empty(), "reaches the system outside {REAL}:\n{}", found.join("\n"));
    let declared = std::fs::read_to_string(src.join("system.rs")).expect("system.rs").replace('\r', "");
    assert!(declared.contains(LEFT_OUT) && declared.matches("mod real;").count() == 1, "{REAL} is compiled in the tests");
}
