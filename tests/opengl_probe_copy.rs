//! The program started as `craft_platform::graphics::Launch` starts it to try the OpenGL driver: a copy with
//! `--probe-opengl-driver` alone on its command line. It has to answer in one line and end, having done nothing
//! else of `main`.
//!
//! No window may ever open here, not even with a `main` that forgets the probe. So the program always finds the
//! single-instance lock already taken, in a profile of its own: such a `main` stops there, as any second
//! instance does, and leaves the `show.flag` this looks for. It is never run with the lock free.
#![cfg(windows)]

use std::{
    fs::{self, File},
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// `craft_platform` doesn't publish the text of its answers, only what every one of them begins with.
const ANSWER: &str = "craft-opengl-probe:";
/// The copy ends by itself in 15 s, with a driver that hangs.
const DEADLINE: Duration = Duration::from_secs(20);
/// The folder of the app's settings, under `%APPDATA%`.
const SETTINGS: &str = "local-keys";

/// The copy, ended whatever becomes of the test.
struct Copy(Child);

impl Drop for Copy {
    fn drop(&mut self) {
        if let Err(why) = self.0.kill().and_then(|()| self.0.wait().map(|_| ())) {
            eprintln!("the copy could not be ended: {why}");
        }
    }
}

/// An empty profile, inside `target/`, removed whatever becomes of the test.
struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("opengl-probe-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a profile for the test");
        Self(folder)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        if let Err(why) = fs::remove_dir_all(&self.0) {
            eprintln!("the profile stays in {}: {why}", self.0.display());
        }
    }
}

/// Runs the copy on `profile` until it ends, and returns what it wrote to stdout.
fn run_copy(profile: &Path) -> String {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(env!("CARGO_BIN_EXE_local-keys"));
    command.arg("--probe-opengl-driver").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    for folder in ["APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
        command.env(folder, profile);
    }
    // As in the copy that `Launch` starts; and, should the program go past the probe, no update check.
    command.env("CRAFT_OPENGL_PROBE", "1").env("CRAFT_UPDATE_TEST_DIR", profile);
    let mut copy = Copy(command.spawn().expect("the program starts"));
    let mut stdout = copy.0.stdout.take().expect("stdout is a pipe");
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let mut said = Vec::new();
        let read = stdout.read_to_end(&mut said).map(|_| String::from_utf8_lossy(&said).into_owned());
        // Nobody listens any more when the test already failed for the time.
        let _ = tell.send(read);
    });
    let started = Instant::now();
    while copy.0.try_wait().expect("the copy").is_none() {
        assert!(started.elapsed() < DEADLINE, "the copy did not end in {DEADLINE:?}");
        thread::sleep(Duration::from_millis(20));
    }
    told.recv_timeout(Duration::from_secs(5)).expect("the pipe closes with the copy").expect("the pipe is read")
}

#[test]
fn the_copy_that_tries_the_opengl_driver_answers_and_does_nothing_else() {
    // Dropped last: nothing may hold a file in it by then.
    let profile = Profile::new();
    let settings = profile.0.join(SETTINGS);
    fs::create_dir_all(&settings).expect("the settings folder");
    let lock = File::create(settings.join("instance.lock")).expect("the lock file");
    lock.try_lock().expect("the lock is free");
    let said = run_copy(&profile.0);
    assert!(!settings.join("show.flag").exists(), "`main` got to the single-instance lock before the probe, and called the window of the app");
    assert!(said.lines().any(|line| line.starts_with(ANSWER)), "no answer: {said:?}");
    let left: Vec<_> = fs::read_dir(&settings).expect("the settings folder").flatten().map(|file| file.file_name()).collect();
    assert_eq!(left, ["instance.lock"], "the copy wrote in the settings folder");
    drop(lock);
}
