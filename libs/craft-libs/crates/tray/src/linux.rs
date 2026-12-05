//! Linux: a StatusNotifierItem with its DBusMenu, through `ksni` over `zbus`. Pure Rust: no GTK, no
//! glib, no libappindicator, at build or at run time.
//!
//! The item is registered even when the desktop has no tray host yet (an app started at sign-in is
//! often up before the panel): it shows when a host appears, and never where there is none (GNOME
//! without the AppIndicator extension). The glyph follows the panel's theme: the desktop's colour
//! preference from the XDG Settings portal, re-read when it changes.

use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use craft_platform::appearance::{Theme, Watcher};
use ksni::blocking::TrayMethods as _;

use crate::art::{Art, Bar, SIZES, Scheme, bar_for_desktop};
use crate::{Spec, menu};

struct Sni<C> {
    id: &'static str,
    tooltip: String,
    art: Art,
    bar: Bar,
    click: Option<C>,
    menu: Vec<menu::Item<C>>,
    to: Sender<C>,
}

impl<C> ksni::Tray for Sni<C>
where
    C: Clone + Send + Sync + 'static,
{
    fn id(&self) -> String {
        self.id.to_owned()
    }

    fn title(&self) -> String {
        self.tooltip.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: self.tooltip.clone(), ..Default::default() }
    }

    /// Every size drawn: the host picks the one for its panel.
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut icons = Vec::with_capacity(SIZES.len());
        for size in SIZES {
            let Some(px) = self.art.pixels(self.bar, size) else { continue };
            let (Ok(width), Ok(height)) = (i32::try_from(px.width), i32::try_from(px.height)) else { continue };
            icons.push(ksni::Icon { width, height, data: px.into_argb() });
        }
        icons
    }

    /// The left click (where the host sends one: some open the menu instead, so the menu always
    /// carries the same command).
    fn activate(&mut self, _x: i32, _y: i32) {
        if let Some(cmd) = menu::click(self.click.as_ref(), menu::Button::Left, true) {
            let _ = self.to.send(cmd);
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        self.menu
            .iter()
            .map(|item| {
                let command = item.command.clone();
                ksni::menu::StandardItem {
                    label: menu::dbusmenu_label(&item.label),
                    activate: Box::new(move |this: &mut Self| {
                        let _ = this.to.send(command.clone());
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect()
    }

    fn watcher_online(&self) {
        log::info!("tray: the desktop's tray host is back");
    }

    /// No host (yet, or any more): keep the item, it shows when one appears.
    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        log::info!("tray: no tray host on this desktop for now: {reason:?}");
        true
    }
}

enum Wake {
    Theme,
    Stop,
}

/// The live item. Dropping it stops the theme follower and takes the item off the bus.
pub struct Host {
    stop: Sender<Wake>,
    follower: Option<JoinHandle<()>>,
    shutdown: Option<Box<dyn FnOnce() + Send>>,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.stop.send(Wake::Stop);
        if let Some(follower) = self.follower.take() {
            let _ = follower.join();
        }
        if let Some(shutdown) = self.shutdown.take() {
            shutdown();
        }
    }
}

fn scheme(theme: Theme) -> Scheme {
    match theme {
        Theme::Dark => Scheme::Dark,
        Theme::Light => Scheme::Light,
    }
}

pub fn spawn<C>(spec: Spec<C>, to: Sender<C>) -> Option<Host>
where
    C: Clone + Send + Sync + 'static,
{
    let Spec { id, tooltip, art, click, menu } = spec;
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let sni = Sni { id, tooltip, art, bar: bar_for_desktop(desktop.as_deref(), None), click, menu, to };
    let handle = match sni.assume_sni_available(true).spawn() {
        Ok(handle) => handle,
        Err(e) => {
            log::info!("tray: not available on this session: {e}");
            return None;
        }
    };

    // The portal's answer arrives on its own thread, whose callback must not block: it only wakes
    // this one, which repaints the item.
    let (stop, wakes) = channel::<Wake>();
    let wake = stop.clone();
    let item = handle.clone();
    let follower = std::thread::Builder::new()
        .name(format!("{id}-tray-theme"))
        .spawn(move || {
            let watcher = Watcher::start(move || {
                let _ = wake.send(Wake::Theme);
            });
            while let Ok(Wake::Theme) = wakes.recv() {
                let bar = bar_for_desktop(desktop.as_deref(), watcher.as_ref().and_then(Watcher::current).map(scheme));
                if item.update(|sni| sni.bar = bar).is_none() {
                    break;
                }
            }
        })
        .ok();
    Some(Host {
        stop,
        follower,
        shutdown: Some(Box::new(move || {
            handle.shutdown().wait();
        })),
    })
}
