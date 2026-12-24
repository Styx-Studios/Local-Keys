//! What the app touches in the system of whoever uses it: the clipboard, the credential store (quick unlock), the
//! browser, the native file dialogs and the settings folder. All of it goes through here.
//!
//! The tests get `double.rs` in the place of `real.rs`: the same functions, kept in the memory of each app. The real
//! ones are not even compiled there, so no test can take the place of what the person copied, read a stored key or
//! open a window (`ui_tests/system.rs` refuses a use of the system anywhere else).

use std::sync::{Mutex, PoisonError};

use zeroize::Zeroizing;

#[cfg(test)]
mod double;
#[cfg(not(test))]
mod real;

#[cfg(test)]
pub use double::{System, settings_folder};
#[cfg(not(test))]
pub use real::{System, settings_folder, show_dialog};

/// The copied password that is still to be cleared from the clipboard. It is kept here and nowhere else, from the copy
/// until the first of: its 30 seconds, another copied password, the end of the app.
#[derive(Default)]
struct Copied(Mutex<Last>);

#[derive(Default)]
struct Last {
    /// How many were copied: tells the last one from those before it.
    count: u64,
    secret: Option<Zeroizing<String>>,
}

impl Copied {
    /// Keeps `secret` in the place of the one before it, and returns its number.
    fn put(&self, secret: Zeroizing<String>) -> u64 {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        last.count += 1;
        last.secret = Some(secret);
        last.count
    }

    /// Forgets the secret (only when it is still the one numbered `which`, if given), and hands it to `clear`, which
    /// clears the clipboard if that is what it holds. `clear` runs under the lock: an app that is closing waits for the
    /// thread that is already clearing.
    fn forget(&self, which: Option<u64>, clear: impl FnOnce(&str)) {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if which.is_none_or(|which| which == last.count)
            && let Some(secret) = last.secret.take()
        {
            clear(&secret);
        }
    }
}
