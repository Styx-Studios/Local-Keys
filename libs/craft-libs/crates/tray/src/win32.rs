//! Windows: the icon in the notification area, through `tray-icon`.
//!
//! The icon lives on a thread of its own with a message loop. An app whose window is hidden runs no
//! frame (no `WM_PAINT`), and that is exactly when only the icon shows and the taskbar's theme or
//! scale can change: the thread checks both every second and swaps the picture when either does.

#![allow(unsafe_code)]

use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowW, GetMessageW, KillTimer, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SM_CXSMICON, SetTimer,
    TranslateMessage, WM_QUIT, WM_TIMER, WM_USER,
};
use windows::core::w;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

use crate::art::{Art, Bar, bar_from_registry, small_icon_px};
use crate::{Spec, menu};

/// How often the thread checks the taskbar's theme and scale.
const CHECK_MS: u32 = 1000;

/// The taskbar's theme, read from the registry at each check (the user switches it live).
fn taskbar() -> Bar {
    let value: Option<u32> = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value("SystemUsesLightTheme"))
        .ok();
    bar_from_registry(value)
}

/// The small-icon size at the scale of the taskbar's monitor (it changes when the taskbar moves or
/// the scale changes).
fn target_px() -> u32 {
    // SAFETY: reads a shell window and a system metric; no pointer of ours is passed.
    unsafe {
        let dpi = FindWindowW(w!("Shell_TrayWnd"), None).map(|h| GetDpiForWindow(h)).unwrap_or(0);
        let dpi = if dpi == 0 { 96 } else { dpi };
        match u32::try_from(GetSystemMetricsForDpi(SM_CXSMICON, dpi)) {
            Ok(px) if px > 0 => px,
            _ => small_icon_px(dpi),
        }
    }
}

fn icon(art: &Art, bar: Bar, target: u32) -> Option<Icon> {
    let px = art.pixels(bar, target)?;
    Icon::from_rgba(px.rgba, px.width, px.height).ok()
}

impl From<MouseButton> for menu::Button {
    fn from(button: MouseButton) -> Self {
        match button {
            MouseButton::Left => Self::Left,
            MouseButton::Right => Self::Right,
            MouseButton::Middle => Self::Middle,
        }
    }
}

/// The live icon on its thread. Dropping it ends the thread, which removes the icon.
pub struct Host {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: a message without pointers to a thread of ours, which has had a queue since it started.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub fn spawn<C>(spec: Spec<C>, to: Sender<C>) -> Option<Host>
where
    C: Clone + Send + Sync + 'static,
{
    // tray-icon's handlers are set once for the process: a second tray could not have its own.
    static CLAIMED: crate::tray::Once = crate::tray::Once::new();
    if !CLAIMED.claim() {
        log::warn!("tray: this process already put an icon in the tray; a second one is not supported");
        return None;
    }
    let Spec { id, tooltip, art, click, menu: items } = spec;
    let labels: Vec<String> = items.iter().map(|item| item.label.clone()).collect();

    // The handlers are global to tray-icon: they serve the icon of the other thread.
    let tx = to.clone();
    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        if let TrayIconEvent::Click { button, button_state, .. } = ev
            && let Some(cmd) = menu::click(click.as_ref(), button.into(), button_state == MouseButtonState::Up)
        {
            let _ = tx.send(cmd);
        }
    }));
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        if let Some(cmd) = menu::command(&items, ev.id.0.as_str()) {
            let _ = to.send(cmd);
        }
    }));

    let (ready_tx, ready_rx) = channel::<Option<u32>>();
    let join = std::thread::Builder::new()
        .name(format!("{id}-tray"))
        .spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: `msg` is ours; this only creates the thread's queue (the drop's `PostThreadMessageW` needs it).
            let _ = unsafe { PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE) };
            let mut shown = (taskbar(), target_px());
            // The menu and the icon are not `Send`: they are made on this thread.
            let tray_menu = Menu::new();
            for (index, label) in labels.iter().enumerate() {
                let _ = tray_menu.append(&MenuItem::with_id(menu::id(index), label.as_str(), true, None));
            }
            let mut builder =
                TrayIconBuilder::new().with_menu_on_left_click(menu::MENU_ON_LEFT_CLICK).with_menu(Box::new(tray_menu)).with_tooltip(tooltip);
            if let Some(icon) = icon(&art, shown.0, shown.1) {
                builder = builder.with_icon(icon);
            }
            let tray = match builder.build() {
                Ok(tray) => tray,
                Err(e) => {
                    log::warn!("tray: cannot create the icon: {e}");
                    let _ = ready_tx.send(None);
                    return;
                }
            };
            // SAFETY: no pointers.
            let _ = ready_tx.send(Some(unsafe { GetCurrentThreadId() }));
            // SAFETY: a thread timer (no window, no callback): it arrives as WM_TIMER in the queue.
            let timer = unsafe { SetTimer(None, 0, CHECK_MS, None) };
            loop {
                // SAFETY: `msg` is ours; this loop serves tray-icon's hidden window.
                let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if got.0 <= 0 {
                    break;
                }
                if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                    let now = (taskbar(), target_px());
                    if now != shown {
                        if let Some(icon) = icon(&art, now.0, now.1) {
                            let _ = tray.set_icon(Some(icon));
                        }
                        shown = now;
                    }
                    continue;
                }
                // SAFETY: a message from the `GetMessageW` above.
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            // SAFETY: this thread's timer, made above.
            let _ = unsafe { KillTimer(None, timer) };
            drop(tray);
        })
        .ok()?;
    match ready_rx.recv() {
        Ok(Some(thread_id)) => Some(Host { thread_id, join: Some(join) }),
        _ => {
            let _ = join.join();
            None
        }
    }
}
