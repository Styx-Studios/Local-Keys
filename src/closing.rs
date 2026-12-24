//! What the app does with work that is not saved when something other than the person closes it: an update, which
//! waits, and the end of the Windows session, which does not.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use craft_update::updater::{Action, Updater};

use crate::KeysApp;

/// How long each phase of the end of the Windows session waits for the vault to be written. There are two phases and
/// Windows gives the app about 5 seconds in all.
const SESSION_END_WAIT: Duration = Duration::from_secs(2);

impl KeysApp {
    /// The update card for this frame (`show` is [`Updater::show_if`]), and what it asks for. The close it asks for
    /// asks the person nothing, so it waits while [`Self::holds_open_work`]. It then goes by the way of Exit, which
    /// writes what is left and keeps the app open when that fails (`frame`).
    pub(crate) fn update_step(&mut self, ctx: &egui::Context, show: impl FnOnce(&mut Updater, &egui::Context, bool) -> Action) {
        let can_close = !self.holds_open_work();
        match show(&mut self.updater, ctx, can_close) {
            Action::None => {}
            Action::OpenUrl(url) => self.system.open_url(&url),
            Action::Close => self.quit.store(true, Ordering::Relaxed),
        }
    }

    /// Whether closing the app now would lose something the person started or typed: an update waits for it.
    ///
    /// Everything here ends by itself or by the person's hand. What is only on the screen doesn't count: the search,
    /// the filters, the marked items, a question still to be answered, the settings (saved at each change).
    pub(crate) fn holds_open_work(&self) -> bool {
        self.vault_is_being_saved() || self.is_working() || self.has_a_draft()
    }

    /// The vault in memory is not all on disk: a change not saved (or whose save failed), a save running or in the
    /// queue, a password change, a sync or a copy.
    fn vault_is_being_saved(&self) -> bool {
        self.is_dirty() || self.save_busy_now() || self.write_wait.is_some()
    }

    /// Something runs, or waits for an answer, outside the window: a job (import, attachment, export, merge, unlock),
    /// a file still being written after the vault was locked, a native file dialog. Not a copied password: whatever
    /// closes the app clears it.
    fn is_working(&self) -> bool {
        self.job_label.is_some() || Arc::strong_count(&self.file_jobs) > 1 || self.pickers.pending()
    }

    /// Text typed, or a result not used yet, in a form or dialog.
    fn has_a_draft(&self) -> bool {
        let typed = |text: &str| !text.trim().is_empty();
        // The item form counts while it is open, changed or not: telling the two apart, field by field, could take a
        // change for none.
        self.form_open
            || self.attach_warn.is_some()
            || (self.attach_item.is_some() && typed(&self.attach_path))
            || ((self.folders_open || self.folder_new_open) && typed(&self.folder_new))
            || (self.folders_open && self.folder_edit_id.is_some())
            || (self.gen_open && !self.gen_result.is_empty())
            || (self.import_open && (typed(&self.import_path) || !self.import_password.is_empty()))
            || (self.export_open && typed(&self.export_path))
            // These open with a file already chosen.
            || self.export_vault_open
            || self.merge_open
            || self.merge_plan.is_some()
            || self.sync_open
            || (self.change_open && [&self.chg_old, &self.chg_new, &self.chg_confirm].into_iter().any(|text| !text.is_empty()))
            // The lock screen: the password of a new vault. Not the one that unlocks, which is quick to type again and,
            // forgotten there, would hold the update for days.
            || [&self.new_master, &self.new_confirm].into_iter().any(|text| !text.is_empty())
    }

    /// Windows is signing out or shutting down, and ends the process without closing the window. The vault's last
    /// changes may still be on their way to the disk: this waits for them, for a moment, and tries once more a save
    /// that had failed.
    ///
    /// The save is the ordinary one, on its thread (the key is in memory: no key derivation), and it replaces the
    /// file whole, so running out of time leaves the previous vault. A form being filled in is not saved: half an
    /// edit must not take the place of a good entry.
    ///
    /// The copied password goes only when the end is certain: at `Query` the session may still go on.
    pub(crate) fn session_ending(&mut self, phase: eframe::SessionEndPhase) {
        match phase {
            eframe::SessionEndPhase::Query => self.save_within(SESSION_END_WAIT),
            eframe::SessionEndPhase::Ending => {
                self.system.clear_copied_secret();
                self.save_within(SESSION_END_WAIT);
            }
            eframe::SessionEndPhase::Cancelled => {}
        }
    }

    /// Sends what the vault still has to save and waits for it. `limit` is for the waiting, on the save thread's sealing
    /// and writing. What this thread does itself has no limit: the copy of the vault a save starts from, and, when the
    /// file changed on disk, reading that version and joining it. No panic is allowed here.
    pub(crate) fn save_within(&mut self, limit: Duration) {
        // "Quit without saving" was chosen.
        if self.force_quit {
            return;
        }
        let started = Instant::now();
        let mut retry = true;
        loop {
            self.pump_writes();
            if !self.save_busy_now() && std::mem::take(&mut retry) && self.is_dirty() {
                self.request_save();
            }
            let Some(done) = self.writer.wait_for(limit.saturating_sub(started.elapsed())) else {
                return;
            };
            self.inflight_write = None;
            self.on_write_done(done);
        }
    }
}

/// Whether the X only hides the window. It takes a tray to bring the window back: without one the X closes the app, by
/// the way of Exit.
#[cfg(windows)]
pub(crate) fn the_x_hides(has_tray: bool, quitting: bool) -> bool {
    has_tray && !quitting
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_x_hides_only_where_a_tray_brings_the_window_back() {
        assert!(super::the_x_hides(true, false));
        assert!(!super::the_x_hides(true, true), "Exit closes the window");
        assert!(!super::the_x_hides(false, false), "hidden with no way back");
        assert!(!super::the_x_hides(false, true));
    }
}
