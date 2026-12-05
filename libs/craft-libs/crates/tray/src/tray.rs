//! The tray icon itself (the `tray` feature): the backend for this system behind one `spawn`.

use crate::art::Art;
use crate::menu::Item;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod linux;
#[cfg(windows)]
#[path = "win32.rs"]
mod win32;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(windows)]
use win32 as imp;

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    /// No tray on this system: never built.
    pub enum Host {}

    pub fn spawn<C>(_spec: super::Spec<C>, _to: std::sync::mpsc::Sender<C>) -> Option<Host> {
        None
    }
}

/// A claim that can be taken once and never given back.
#[cfg(any(windows, test))]
pub(crate) struct Once(std::sync::atomic::AtomicBool);

#[cfg(any(windows, test))]
impl Once {
    pub(crate) const fn new() -> Self {
        Self(std::sync::atomic::AtomicBool::new(false))
    }

    /// `true` for the first caller only.
    pub(crate) fn claim(&self) -> bool {
        !self.0.swap(true, std::sync::atomic::Ordering::SeqCst)
    }
}

/// What an app puts in the tray. `C` is the app's own command type: the tray only carries it.
pub struct Spec<C> {
    /// The app's stable name, ASCII with no spaces (`"local-keys"`): the item's id on Linux, the
    /// name of the icon's thread on Windows.
    pub id: &'static str,
    /// The text shown over the icon, in the user's language.
    pub tooltip: String,
    /// The glyph, see [`crate::art!`].
    pub art: Art,
    /// What a left click on the icon sends; `None`: nothing.
    pub click: Option<C>,
    /// The menu, top to bottom.
    pub menu: Vec<Item<C>>,
}

/// The live tray icon. Dropping it removes the icon (drop it before `std::process::exit`, which
/// runs no destructor: on Windows the icon would stay until the mouse passes over it).
pub struct Tray {
    _host: imp::Host,
}

/// Is there a tray backend for this system at all? (Whether the desktop shows the icon is another
/// matter, see the crate's notes.)
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));

/// Puts the icon in the tray. Its clicks and menu send commands to `to`, from a thread of the tray.
/// `None`: the tray did not come up (no backend, no session bus, the system refused the icon); the
/// reason goes to the log and the app carries on without it.
pub fn spawn<C>(spec: Spec<C>, to: std::sync::mpsc::Sender<C>) -> Option<Tray>
where
    C: Clone + Send + Sync + 'static,
{
    imp::spawn(spec, to).map(|host| Tray { _host: host })
}

#[cfg(test)]
mod tests {
    use super::Once;

    #[test]
    fn the_process_tray_is_claimed_once() {
        let once = Once::new();
        assert!(once.claim());
        assert!(!once.claim(), "a second tray would send its clicks to the first one's channel");
        assert!(!once.claim());
    }
}
