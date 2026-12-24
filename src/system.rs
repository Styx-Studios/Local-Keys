//! What the app touches in the system of whoever uses it: the clipboard, the credential store (quick unlock), the
//! browser, the native file dialogs and the settings folder. All of it goes through here.
//!
//! The tests get `double.rs` in the place of `real.rs`: the same functions, kept in the memory of each app. The real
//! ones are not even compiled there, so no test can take the place of what the person copied, read a stored key or
//! open a window (`ui_tests/system.rs` refuses a use of the system anywhere else).

#[cfg(test)]
mod double;
#[cfg(not(test))]
mod real;

#[cfg(test)]
pub use double::{System, settings_folder};
#[cfg(not(test))]
pub use real::{System, settings_folder, show_dialog};
