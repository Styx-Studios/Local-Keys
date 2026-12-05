//! The tray's policy, apart from any backend so it is tested on every system: what a click on the
//! icon does and which command a menu item sends.
//!
//! The menu belongs to the right click only. The left click sends the app's [`crate::Spec::click`]
//! command (open, or show/hide). `tray-icon` comes with the menu on the left click too, which on
//! Windows opens it on `WM_LBUTTONUP`: the window appears and the menu flashes over it.

/// One line of the tray's menu: its words and the command it sends to the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item<C> {
    pub label: String,
    pub command: C,
}

impl<C> Item<C> {
    pub fn new(label: impl Into<String>, command: C) -> Self {
        Self { label: label.into(), command }
    }
}

/// `true` would open the menu on a left click (the default of `tray-icon`).
pub const MENU_ON_LEFT_CLICK: bool = false;
// The menu would flash over the window being opened.
const _: () = assert!(!MENU_ON_LEFT_CLICK);

/// A mouse button on the icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// A click on the icon → the command. Only the left button, released, does something; the right one
/// (and the middle one) send nothing: the menu is the system's.
pub fn click<C: Clone>(on_click: Option<&C>, button: Button, released: bool) -> Option<C> {
    match (button, released) {
        (Button::Left, true) => on_click.cloned(),
        _ => None,
    }
}

/// The id a backend gives the item at `index`.
pub fn id(index: usize) -> String {
    index.to_string()
}

/// A menu item's id → its command.
pub fn command<C: Clone>(items: &[Item<C>], id: &str) -> Option<C> {
    // Only what `id` writes: "+1" and " 1" parse as numbers too.
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    items.get(id.parse::<usize>().ok()?).map(|item| item.command.clone())
}

/// A label as DBusMenu wants it: there a lone `_` marks the access key and is not shown, `__` is
/// one underscore.
pub fn dbusmenu_label(label: &str) -> String {
    label.replace('_', "__")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Cmd {
        Open,
        Quit,
    }

    fn items() -> Vec<Item<Cmd>> {
        vec![Item::new("Open", Cmd::Open), Item::new("Quit", Cmd::Quit)]
    }

    #[test]
    fn the_windows_backend_takes_the_policy_from_here() {
        // The backend only compiles on Windows; reading its text is what can be tested everywhere.
        // Comments are cut, so a commented-out call does not pass for the real one.
        let code: String = include_str!("win32.rs").lines().map(|line| line.split_once("//").map_or(line, |(code, _)| code)).collect();
        assert_eq!(code.matches("TrayIconBuilder::new()").count(), 1, "the tray is built in one place");
        assert_eq!(code.matches("with_menu_on_left_click(").count(), 1, "the left click is decided once");
        assert!(code.contains("with_menu_on_left_click(menu::MENU_ON_LEFT_CLICK)"), "the builder leaves without the policy");
    }

    #[test]
    fn a_released_left_click_sends_the_click_command() {
        assert_eq!(click(Some(&Cmd::Open), Button::Left, true), Some(Cmd::Open));
        assert_eq!(click(Some(&Cmd::Open), Button::Left, false), None, "the release is what counts");
        assert_eq!(click(None::<&Cmd>, Button::Left, true), None, "an app with no click command");
    }

    #[test]
    fn other_buttons_send_no_command() {
        for button in [Button::Right, Button::Middle] {
            for released in [true, false] {
                assert_eq!(click(Some(&Cmd::Open), button, released), None, "the menu is the system's");
            }
        }
    }

    #[test]
    fn menu_items_map_to_commands_by_position() {
        let items = items();
        assert_eq!(command(&items, &id(0)), Some(Cmd::Open));
        assert_eq!(command(&items, &id(1)), Some(Cmd::Quit));
        assert_eq!(command(&items, &id(2)), None);
        assert_eq!(command(&items, ""), None);
        assert_eq!(command(&items, "Open"), None);
        assert_eq!(command(&items, "+1"), None);
        assert_eq!(command(&items, "-1"), None);
    }

    #[test]
    fn an_underscore_in_a_label_survives_dbusmenu() {
        assert_eq!(dbusmenu_label("Open Local Keys"), "Open Local Keys");
        assert_eq!(dbusmenu_label("a_b"), "a__b");
    }
}
