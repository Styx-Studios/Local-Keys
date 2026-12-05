//! The suite's tray icon and its start-with-the-system switch, the same API on every desktop.
//!
//! ```ignore
//! #[derive(Clone, Copy)]
//! enum Cmd { Open, Quit }
//!
//! let (tx, rx) = std::sync::mpsc::channel();
//! let tray = craft_tray::spawn(
//!     craft_tray::Spec {
//!         id: "local-utils",
//!         tooltip: "Local Utils".into(),
//!         art: craft_tray::art!("../icons/tray"),
//!         click: Some(Cmd::Open),
//!         menu: vec![craft_tray::Item::new("Open", Cmd::Open), craft_tray::Item::new("Quit", Cmd::Quit)],
//!     },
//!     tx,
//! );
//! // `rx` receives the commands; dropping `tray` removes the icon.
//! ```
//!
//! - **Windows:** the notification area, through `tray-icon`, on a thread of its own that also
//!   follows the taskbar's theme and scale. A left click sends [`Spec::click`]; the menu opens on
//!   the right click only.
//! - **Linux:** a StatusNotifierItem through `ksni` over `zbus`, pure Rust. KDE Plasma shows it
//!   natively; GNOME needs the AppIndicator extension. Where the desktop has no tray host the item
//!   simply never shows: the app keeps running and nothing panics. Which gesture reaches
//!   [`Spec::click`] is the host's choice (some open the menu on every click), so the menu must
//!   carry every command.
//! - **Elsewhere:** [`spawn`] returns `None`.
//!
//! A live [`Tray`] is not a promise that the user can see an icon. **Never make the tray the only
//! way to reach the app or to quit it.**
//!
//! One tray per process: on Windows the handlers of `tray-icon` are global.
//!
//! [`autostart`] is the other half of an app that lives in the tray: an entry that starts it at
//! sign-in.

pub mod art;
pub mod autostart;
pub mod menu;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod win32;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(windows)]
use win32 as imp;

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    /// No tray on this system: never built.
    pub enum Host {}

    pub fn spawn<C>(_spec: crate::Spec<C>, _to: std::sync::mpsc::Sender<C>) -> Option<Host> {
        None
    }
}

pub use art::{Art, Bar};
pub use menu::Item;

/// What an app puts in the tray. `C` is the app's own command type: the tray only carries it.
pub struct Spec<C> {
    /// The app's stable name, ASCII with no spaces (`"local-keys"`): the item's id on Linux, the
    /// name of the icon's thread on Windows.
    pub id: &'static str,
    /// The text shown over the icon, in the user's language.
    pub tooltip: String,
    /// The glyph, see [`art!`].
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
