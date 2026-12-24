//! Starting an app with the system, for the signed-in user only (no elevation, nothing the
//! installer has to write):
//!
//! - Windows: a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`;
//! - Linux and the BSDs: an XDG autostart entry, `~/.config/autostart/<file>.desktop`.
//!
//! The system is the source of truth: [`Entry::enabled`] always reads it again.

use std::io;
use std::path::{Path, PathBuf};

/// What starts with the system. A `const` in the app: the names are how the app finds its own entry
/// (and removes it) later, so they never change once released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Windows: the name of the value under the Run key.
    pub run_value: &'static str,
    /// Linux: the file name in the autostart folder, ending in `.desktop`.
    pub desktop_file: &'static str,
    /// Linux: `Name=` of the entry (what a "startup applications" screen lists).
    pub name: &'static str,
    /// Linux: `Icon=` of the entry, the app's icon name.
    pub icon: &'static str,
    /// The arguments after the program (`--agent`, or none).
    pub args: &'static [&'static str],
}

/// The program to start: the AppImage when this runs from one (its mount path changes each run),
/// else this executable.
///
/// On Linux a program replaced on disk while it runs (an update) reports its own path as
/// `<path> (deleted)`: that is refused, since an entry written with it would start nothing.
pub fn program() -> io::Result<PathBuf> {
    program_from(std::env::var_os("APPIMAGE"), std::env::current_exe, cfg!(target_os = "linux"))
}

fn program_from(appimage: Option<std::ffi::OsString>, current_exe: impl FnOnce() -> io::Result<PathBuf>, linux: bool) -> io::Result<PathBuf> {
    if let Some(appimage) = appimage.filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(appimage));
    }
    let exe = current_exe()?;
    if linux && replaced_on_disk(&exe) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("this program was replaced on disk while running ({}); restart the app and try again", exe.display()),
        ));
    }
    Ok(exe)
}

/// The mark the Linux kernel appends to `/proc/self/exe` when the file was unlinked.
fn replaced_on_disk(exe: &Path) -> bool {
    exe.as_os_str().to_string_lossy().ends_with(" (deleted)")
}

/// The same error with what was being done in front of it: a bare "Access is denied." tells the user
/// nothing.
fn context(what: impl std::fmt::Display, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{what}: {e}"))
}

/// The Windows command line: the program in quotes (its path may have spaces), then the arguments.
pub fn command_line(program: &Path, args: &[&str]) -> String {
    let mut line = format!("\"{}\"", program.display());
    for arg in args {
        line.push(' ');
        if arg.is_empty() || arg.contains([' ', '\t', '"']) {
            line.push('"');
            line.push_str(&arg.replace('"', "\\\""));
            line.push('"');
        } else {
            line.push_str(arg);
        }
    }
    line
}

impl Entry {
    /// Is the app set to start with the system?
    pub fn enabled(&self) -> bool {
        imp::enabled(self)
    }

    /// Turns starting with the system on or off, for [`program`]. Off is idempotent.
    pub fn set(&self, on: bool) -> io::Result<()> {
        // Turning it off needs no program: a build that cannot find itself can still be removed.
        if on { self.set_for(true, &program()?) } else { imp::set(self, false, Path::new("")) }
    }

    /// Like [`Entry::set`], for the program given.
    pub fn set_for(&self, on: bool, program: &Path) -> io::Result<()> {
        imp::set(self, on, program)
    }
}

/// The XDG autostart entry. Plain files: compiled on every system so its tests run on all of them.
pub mod xdg {
    use std::io;
    use std::path::{Path, PathBuf};

    use super::{Entry, context};

    /// The user's autostart folder: `$XDG_CONFIG_HOME/autostart`, else `$HOME/.config/autostart`.
    /// The spec ignores a relative `XDG_CONFIG_HOME`.
    pub fn dir_from(xdg_config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
        let set = |v: Option<PathBuf>| v.filter(|p| !p.as_os_str().is_empty());
        let config = set(xdg_config_home).filter(|p| p.is_absolute()).or_else(|| set(home).map(|h| h.join(".config")))?;
        Some(config.join("autostart"))
    }

    /// [`dir_from`] over this process's environment.
    pub fn dir() -> Option<PathBuf> {
        dir_from(std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from), std::env::var_os("HOME").map(PathBuf::from))
    }

    /// One argument of an `Exec=` line, always quoted. Inside the quotes the spec escapes `"`,
    /// `` ` ``, `$` and `\` with a backslash; then, as in every string value of a desktop file, a
    /// backslash is written twice; and a literal `%` is `%%` (a single one starts a field code).
    pub fn exec_arg(arg: &str) -> String {
        let mut quoted = String::with_capacity(arg.len() + 2);
        for c in arg.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                quoted.push('\\');
            }
            quoted.push(c);
        }
        format!("\"{}\"", quoted.replace('\\', "\\\\").replace('%', "%%"))
    }

    /// The `Exec=` line: the program quoted, then the arguments (quoted only when they need it).
    pub fn exec(program: &Path, args: &[&str]) -> String {
        let mut line = exec_arg(&program.to_string_lossy());
        for arg in args {
            line.push(' ');
            let plain = !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '=' | ':' | ','));
            if plain { line.push_str(arg) } else { line.push_str(&exec_arg(arg)) }
        }
        line
    }

    /// A value on one line: a line break would start a new key.
    fn one_line(value: &str) -> String {
        value.replace(['\n', '\r'], " ")
    }

    /// The entry's text. `NoDisplay`: it exists to start the app, not to add a second launcher.
    pub fn desktop_entry(entry: &Entry, program: &Path) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\nIcon={}\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
            one_line(entry.name),
            one_line(&exec(program, entry.args)),
            one_line(entry.icon),
        )
    }

    /// Writes `file` whole or not at all: the text goes to a temporary file next to it, which is then
    /// renamed over it. A crash or a full disk mid-write leaves the old entry (or none), never half of
    /// one for the session manager to read at the next sign-in.
    fn write_atomic(file: &Path, contents: &[u8]) -> io::Result<()> {
        use std::io::Write as _;
        let mut name = std::ffi::OsString::from(".");
        name.push(file.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the entry has no file name"))?);
        name.push(format!(".{}.tmp", std::process::id()));
        let tmp = file.with_file_name(name);
        let written = std::fs::File::create(&tmp).and_then(|mut f| {
            f.write_all(contents)?;
            f.sync_all()
        });
        let done = written.and_then(|()| std::fs::rename(&tmp, file));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    }

    /// Is the entry in `dir`?
    pub fn enabled_in(dir: &Path, entry: &Entry) -> bool {
        dir.join(entry.desktop_file).is_file()
    }

    /// Writes the entry into `dir` (created when missing) or removes it; removing what is not there
    /// is not an error.
    pub fn set_in(dir: &Path, entry: &Entry, on: bool, program: &Path) -> io::Result<()> {
        let file = dir.join(entry.desktop_file);
        if on {
            std::fs::create_dir_all(dir).map_err(|e| context(format_args!("create the autostart folder {}", dir.display()), e))?;
            write_atomic(&file, desktop_entry(entry, program).as_bytes())
                .map_err(|e| context(format_args!("write the autostart entry {}", file.display()), e))
        } else {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(context(format_args!("remove the autostart entry {}", file.display()), e)),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;

    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

    use super::{Entry, command_line, context};

    /// The Run key of the current user.
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub fn enabled(entry: &Entry) -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(RUN_KEY, KEY_READ)
            .and_then(|key| key.get_value::<String, _>(entry.run_value))
            .is_ok()
    }

    pub fn set(entry: &Entry, on: bool, program: &Path) -> io::Result<()> {
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
            .map_err(|e| context(format_args!(r"open HKCU\{RUN_KEY}"), e))?;
        if on {
            key.set_value(entry.run_value, &command_line(program, entry.args))
                .map_err(|e| context(format_args!("write the Run value \"{}\"", entry.run_value), e))
        } else {
            match key.delete_value(entry.run_value) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(context(format_args!("remove the Run value \"{}\"", entry.run_value), e)),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::io;
    use std::path::Path;

    use super::{Entry, xdg};

    fn dir() -> io::Result<std::path::PathBuf> {
        xdg::dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no HOME to keep the autostart entry in"))
    }

    pub fn enabled(entry: &Entry) -> bool {
        xdg::dir().is_some_and(|dir| xdg::enabled_in(&dir, entry))
    }

    pub fn set(entry: &Entry, on: bool, program: &Path) -> io::Result<()> {
        xdg::set_in(&dir()?, entry, on, program)
    }
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
mod imp {
    use std::io;
    use std::path::Path;

    use super::Entry;

    pub fn enabled(_entry: &Entry) -> bool {
        false
    }

    pub fn set(_entry: &Entry, _on: bool, _program: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "starting with the system is not supported here"))
    }
}

/// Does this system have a way to start an app at sign-in that this crate knows?
pub const SUPPORTED: bool = cfg!(any(windows, all(unix, not(target_os = "macos"))));

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT: Entry = Entry {
        run_value: "Local Agenda reminders",
        desktop_file: "com.localagenda.app-agent.desktop",
        name: "Local Agenda reminders",
        icon: "com.localagenda.app",
        args: &["--agent"],
    };
    const PLAIN: Entry =
        Entry { run_value: "LocalUtils", desktop_file: "com.localutils.app.desktop", name: "Local Utils", icon: "com.localutils.app", args: &[] };

    #[test]
    fn the_command_quotes_the_program_and_keeps_the_arguments() {
        let program = Path::new(r"C:\Program Files\Local Agenda\localagenda.exe");
        assert_eq!(command_line(program, AGENT.args), r#""C:\Program Files\Local Agenda\localagenda.exe" --agent"#);
        assert_eq!(command_line(program, PLAIN.args), r#""C:\Program Files\Local Agenda\localagenda.exe""#);
        assert_eq!(command_line(Path::new("a"), &["two words", ""]), r#""a" "two words" """#);
    }

    #[test]
    fn an_appimage_starts_the_appimage_not_its_mount() {
        let exe = || Ok(PathBuf::from("/tmp/.mount_x/usr/bin/app"));
        assert_eq!(program_from(Some("/home/u/App.AppImage".into()), exe, true).unwrap(), PathBuf::from("/home/u/App.AppImage"));
        assert_eq!(program_from(Some("".into()), exe, true).unwrap(), PathBuf::from("/tmp/.mount_x/usr/bin/app"));
        assert_eq!(program_from(None, exe, true).unwrap(), PathBuf::from("/tmp/.mount_x/usr/bin/app"));
        assert!(program_from(None, || Err(io::Error::other("gone")), true).is_err());
    }

    #[test]
    fn a_program_replaced_while_running_is_refused_on_linux() {
        let gone = || Ok(PathBuf::from("/usr/bin/local-utils (deleted)"));
        let err = program_from(None, gone, true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(err.to_string().contains("replaced on disk") && err.to_string().contains("/usr/bin/local-utils (deleted)"), "{err}");
        // The AppImage's own path is not the mount's: it survives the replaced mount.
        assert_eq!(program_from(Some("/home/u/App.AppImage".into()), gone, true).unwrap(), PathBuf::from("/home/u/App.AppImage"));
        // Elsewhere the words are just a file name.
        assert_eq!(program_from(None, gone, false).unwrap(), PathBuf::from("/usr/bin/local-utils (deleted)"));
        assert!(!replaced_on_disk(Path::new("/opt/deleted/app")));
    }

    #[test]
    fn the_autostart_folder_follows_the_xdg_rules() {
        let p = |s: &str| Some(PathBuf::from(s));
        // An absolute path on the system the test runs on.
        let abs = std::env::temp_dir();
        assert_eq!(xdg::dir_from(Some(abs.clone()), p("/home/u")), Some(abs.join("autostart")));
        assert_eq!(xdg::dir_from(None, p("/home/u")), Some(PathBuf::from("/home/u").join(".config").join("autostart")));
        assert_eq!(xdg::dir_from(p(""), p("/home/u")), Some(PathBuf::from("/home/u").join(".config").join("autostart")), "empty counts as unset");
        assert_eq!(
            xdg::dir_from(p("relative"), p("/home/u")),
            Some(PathBuf::from("/home/u").join(".config").join("autostart")),
            "a relative one is ignored"
        );
        assert_eq!(xdg::dir_from(None, None), None);
        assert_eq!(xdg::dir_from(None, p("")), None);
    }

    #[test]
    fn the_exec_line_quotes_and_escapes_by_the_spec() {
        assert_eq!(xdg::exec(Path::new("/opt/la"), &["--agent"]), "\"/opt/la\" --agent");
        assert_eq!(xdg::exec(Path::new("/home/u/My Apps/Local Agenda.AppImage"), &[]), "\"/home/u/My Apps/Local Agenda.AppImage\"");
        assert_eq!(xdg::exec_arg("a\"b"), r#""a\\"b""#, "quote: backslash-escaped, the backslash doubled");
        assert_eq!(xdg::exec_arg("a$b`c"), r#""a\\$b\\`c""#);
        assert_eq!(xdg::exec_arg(r"a\b"), r#""a\\\\b""#);
        assert_eq!(xdg::exec_arg("100%"), "\"100%%\"", "a lone % would start a field code");
        assert_eq!(xdg::exec(Path::new("/a"), &["two words", ""]), "\"/a\" \"two words\" \"\"");
    }

    #[test]
    fn the_entry_runs_the_program_hidden_from_the_menus() {
        let text = xdg::desktop_entry(&AGENT, Path::new("/opt/la"));
        assert_eq!(
            text,
            "[Desktop Entry]\nType=Application\nName=Local Agenda reminders\nExec=\"/opt/la\" --agent\nIcon=com.localagenda.app\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
        );
    }

    #[test]
    fn a_line_break_cannot_add_a_key_to_the_entry() {
        let text = xdg::desktop_entry(&PLAIN, Path::new("/opt/x\nExec=evil"));
        assert_eq!(text.lines().filter(|l| l.starts_with("Exec=")).count(), 1);
        assert_eq!(text.lines().count(), 7);
    }

    #[test]
    fn the_switch_writes_and_removes_the_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("autostart");
        assert!(!xdg::enabled_in(&dir, &PLAIN));
        // Off before it ever was on: nothing to remove, no error, no folder made.
        xdg::set_in(&dir, &PLAIN, false, Path::new("/opt/lu")).unwrap();
        assert!(!dir.exists());

        xdg::set_in(&dir, &PLAIN, true, Path::new("/opt/lu")).unwrap();
        assert!(xdg::enabled_in(&dir, &PLAIN));
        assert_eq!(std::fs::read_to_string(dir.join("com.localutils.app.desktop")).unwrap(), xdg::desktop_entry(&PLAIN, Path::new("/opt/lu")));
        assert!(!xdg::enabled_in(&dir, &AGENT), "another app's entry is not this one");

        // On again with another program: the entry follows it.
        xdg::set_in(&dir, &PLAIN, true, Path::new("/opt/new")).unwrap();
        assert!(std::fs::read_to_string(dir.join("com.localutils.app.desktop")).unwrap().contains("Exec=\"/opt/new\"\n"));

        xdg::set_in(&dir, &PLAIN, false, Path::new("/opt/lu")).unwrap();
        assert!(!xdg::enabled_in(&dir, &PLAIN));
        xdg::set_in(&dir, &PLAIN, false, Path::new("/opt/lu")).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn the_entry_is_written_through_a_temporary_file_that_does_not_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("autostart");
        xdg::set_in(&dir, &PLAIN, true, Path::new("/opt/lu")).unwrap();
        xdg::set_in(&dir, &PLAIN, true, Path::new("/opt/new")).unwrap();
        assert_eq!(names(&dir), [PLAIN.desktop_file], "the entry alone, no temporary file left");
    }

    #[test]
    fn a_write_that_fails_keeps_the_entry_that_was_there() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("autostart");
        xdg::set_in(&dir, &PLAIN, true, Path::new("/opt/lu")).unwrap();
        let before = std::fs::read_to_string(dir.join(PLAIN.desktop_file)).unwrap();
        // The rename cannot replace a directory: the new text never lands, and the old one is whole.
        let blocked = Entry { desktop_file: "blocked.desktop", ..PLAIN };
        std::fs::create_dir(dir.join("blocked.desktop")).unwrap();
        std::fs::write(dir.join("blocked.desktop").join("keep"), "x").unwrap();
        let err = xdg::set_in(&dir, &blocked, true, Path::new("/opt/lu")).unwrap_err();
        assert!(err.to_string().starts_with("write the autostart entry ") && err.to_string().contains("blocked.desktop"), "{err}");
        assert_eq!(names(&dir), ["blocked.desktop", PLAIN.desktop_file], "the failed write cleans its temporary file");
        assert_eq!(std::fs::read_to_string(dir.join(PLAIN.desktop_file)).unwrap(), before);
    }
}
