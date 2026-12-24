//! The temporary folders of the tests, removed when the test ends, also when it fails.
//!
//! Each test runs in a thread of its own, and everything it makes is under one folder of that thread,
//! `%TEMP%/local-keys-test-<process>-<n>`, which goes with the thread. (With `--test-threads=1` all of them run in the
//! main thread, whose folder may stay.)

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        // A thread of the app may still be closing a file.
        for _ in 0..20 {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(25)),
            }
        }
        eprintln!("left behind: {}", self.0.display());
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn next() -> usize {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

thread_local! {
    static ROOT: Root = Root(std::env::temp_dir().join(format!("local-keys-test-{}-{}", std::process::id(), next())));
}

/// The folder of this test: the same at each call.
pub fn root() -> PathBuf {
    ROOT.with(|root| root.0.clone())
}

/// A folder no other call gets. Not made yet: whoever writes in it makes it.
pub fn folder(name: &str) -> PathBuf {
    root().join(format!("{name}-{}", next()))
}

/// What a test leaves goes with it: a file it can't overwrite, and a test that fails.
#[test]
fn what_a_test_makes_goes_with_it() {
    let made = std::thread::spawn(|| {
        let file = folder("gone").join("read-only.txt");
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("temp dir");
        std::fs::write(&file, b"x").expect("a file");
        let mut permissions = std::fs::metadata(&file).expect("the file").permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).expect("read-only");
        root()
    });
    let left = made.join().expect("the thread");
    assert!(!left.exists(), "{}", left.display());
}
