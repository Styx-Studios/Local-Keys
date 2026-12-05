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
//! **One tray per process, for the life of the process.** On Windows `tray-icon` keeps its event
//! handlers in a set-once global: a second `spawn` could not replace them, and its icon's clicks would
//! go to the first tray's channel. So there the second `spawn` (even after the first [`Tray`] was
//! dropped) puts no icon, logs a warning and returns `None`.
//!
//! [`autostart`] is the other half of an app that lives in the tray: an entry that starts it at
//! sign-in. It needs no tray backend: with the default `tray` feature off the crate is `autostart`
//! alone, with no `tray-icon`, `ksni` or `zbus` behind it.

pub mod autostart;

#[cfg(feature = "tray")]
pub mod art;
#[cfg(feature = "tray")]
pub mod menu;
#[cfg(feature = "tray")]
mod tray;

#[cfg(feature = "tray")]
pub use art::{Art, Bar};
#[cfg(feature = "tray")]
pub use menu::Item;
#[cfg(feature = "tray")]
pub use tray::{SUPPORTED, Spec, Tray, spawn};
