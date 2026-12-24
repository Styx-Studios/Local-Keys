//! The system as the tests see it: in memory, one for each app, so tests running side by side never meet.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// A folder of the test, in the place of the person's settings folder.
pub fn settings_folder() -> PathBuf {
    crate::scratch::root().join("profile")
}

/// What the app did to the system, for the tests to look at.
#[derive(Default)]
struct State {
    clipboard: String,
    /// The copied password that waits for its 30 seconds.
    clearing: Option<String>,
    image: Option<image::RgbaImage>,
    keys: HashMap<String, String>,
    forgotten: Vec<String>,
    opened: Vec<String>,
}

/// A clone is the same system: what a test keeps to look at after the app is gone.
#[derive(Clone, Default)]
pub struct System(Rc<RefCell<State>>);

impl System {
    pub fn copy_text(&self, text: String) -> Result<(), String> {
        self.0.borrow_mut().clipboard = text;
        Ok(())
    }

    pub fn copy_secret(&self, text: String) -> Result<(), String> {
        let mut state = self.0.borrow_mut();
        state.clearing = Some(text.clone());
        state.clipboard = text;
        Ok(())
    }

    pub fn clearing_clipboard(&self) -> bool {
        self.0.borrow().clearing.is_some()
    }

    pub fn clipboard_image(&self) -> Option<image::RgbaImage> {
        self.0.borrow().image.clone()
    }

    pub fn stored_key(&self, path: &str) -> Option<String> {
        self.0.borrow().keys.get(path).cloned()
    }

    pub fn store_key(&self, path: &str, key: &str) {
        self.0.borrow_mut().keys.insert(path.into(), key.into());
    }

    pub fn forget_key(&self, path: &str) {
        let mut state = self.0.borrow_mut();
        state.keys.remove(path);
        state.forgotten.push(path.into());
    }

    pub fn open_url(&self, url: &str) {
        self.0.borrow_mut().opened.push(url.into());
    }

    // ── what only the tests ask ──

    /// What a paste would bring.
    pub fn clipboard(&self) -> String {
        self.0.borrow().clipboard.clone()
    }

    /// The 30 seconds of the last copied password are over: it is cleared, unless something else was copied since.
    pub fn let_the_copy_expire(&self) {
        let mut state = self.0.borrow_mut();
        if state.clearing.take().is_some_and(|secret| secret == state.clipboard) {
            state.clipboard.clear();
        }
    }

    pub fn put_image(&self, image: image::RgbaImage) {
        self.0.borrow_mut().image = Some(image);
    }

    /// The vaults whose stored key was forgotten, in order.
    pub fn forgotten(&self) -> Vec<String> {
        self.0.borrow().forgotten.clone()
    }

    /// The addresses opened in the browser, in order.
    pub fn opened(&self) -> Vec<String> {
        self.0.borrow().opened.clone()
    }
}
