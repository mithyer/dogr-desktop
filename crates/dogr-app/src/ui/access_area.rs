//! The reminder about the questions macOS asks on behalf of a dogr-backend (the rules are in `crate::access_toast`).
//!
//! Every few seconds each open connection that announces the report (`Capability::FolderAccess`: a dogr-backend run from
//! its Mac app) is asked for it, in the background and one ask per connection at a time. The latest report of each
//! connection is kept, and the card in the bottom right corner is made from them. The window never answers a question for
//! the person and never asks macOS anything itself: the card names the folders, opens System Settings on the Full Disk
//! Access page and shows the app in Finder.
//!
//! The same reports also say whether Full Disk Access is on, which gives the guidance that does not wait for a question: a
//! one-time card while it is off ([`DogrApp::advice_toast`]) and the state in the settings (pushed to the open panel when
//! a report changes).
use super::*;
use crate::access_buttons::access_buttons;
use crate::access_toast::{self, CALL_TIMEOUT, POLL_EVERY};
use dogr_shell::{BackendKind, Capability, ConnectionId, FolderAccess};

impl DogrApp {
    /// Starts the clock of the look at the folder questions. It runs for as long as the window lives; a connection that
    /// does not announce the report is skipped without a call, so it costs nothing on a computer without such a core.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn start_access_timer(&mut self, cx: &mut Context<Self>) {
        self._access_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_EVERY).await;
                if this
                    .update(cx, |app, cx| app.look_for_folder_questions(cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    /// Asks every open connection that reports folder questions for its report, off the window's thread, and lets go of the
    /// reports of connections that have closed.
    ///
    /// # Parameters
    /// - `cx`: the view context (schedules the asks and receives their answers).
    // TEST:backend::tests[every_connection_is_listed_in_the_order_of_its_id]; the asks are checked in a real window and by the library's access_wire tests
    fn look_for_folder_questions(&mut self, cx: &mut Context<Self>) {
        let open = self.handles.entries();
        // A connection that closed takes its report with it, so a question of a core that is gone cannot stay on the screen.
        let before = self.access_reports.len();
        self.access_reports
            .retain(|id, _| open.iter().any(|(live, _)| live == id));
        if self.access_reports.len() != before {
            self.push_disk_standing(cx);
            cx.notify();
        }
        for (id, handle) in open {
            // Only a dogr-backend that runs from its Mac app announces the report; no other core is asked.
            if !handle.info().supports(Capability::FolderAccess) {
                continue;
            }
            // One ask per connection at a time, so a core that answers slowly is never asked twice at once.
            if !self.access_asking.insert(id.clone()) {
                continue;
            }
            let work = cx.background_spawn(async move {
                handle.folder_access(CallOptions::with_timeout(CALL_TIMEOUT))
            });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |app, cx| app.take_folder_report(id, result, cx));
            })
            .detach();
        }
    }

    /// Keeps what a connection answered to the ask of [`DogrApp::look_for_folder_questions`].
    ///
    /// # Parameters
    /// - `id`: the connection that was asked.
    /// - `result`: what the ask gave: the report, no report at this moment, or the error of the call.
    /// - `cx`: the view context (redraws the corner when the report changed).
    // TEST:access_toast::tests[an_answered_question_is_forgotten] (what is forgotten when a report comes in)
    fn take_folder_report(
        &mut self,
        id: ConnectionId,
        result: Result<Option<FolderAccess>, dogr_shell::Error>,
        cx: &mut Context<Self>,
    ) {
        self.access_asking.remove(&id);
        if self.handles.get(&id).is_none() {
            // The connection closed while the ask was out: its report must not come back.
            if self.access_reports.remove(&id).is_some() {
                self.push_disk_standing(cx);
                cx.notify();
            }
            return;
        }
        match result {
            Ok(Some(report)) => {
                access_toast::forget_answered(&mut self.access_dismissed, &id, &report);
                if self.access_reports.get(&id) != Some(&report) {
                    self.access_reports.insert(id, report);
                    self.push_disk_standing(cx);
                    cx.notify();
                }
            }
            // The core leaves the report out at this moment (it does not run from the app any more): nothing to tell.
            Ok(None) => {
                if self.access_reports.remove(&id).is_some() {
                    self.push_disk_standing(cx);
                    cx.notify();
                }
            }
            // A failed ask (a timeout, a connection that is closing): the last report stands. The loss of the connection
            // removes its handle and, at the next look, its report; a card that went away at every slow answer would blink.
            Err(_) => {}
        }
    }

    /// Where Full Disk Access stands for the cores of this window, read from their latest reports.
    ///
    /// # Returns
    /// The state ([`access_toast::standing`]); `None` while no core on this computer has said (the settings row is then
    /// left out and the card does not show).
    // TEST:access_toast::tests[standing_is_nothing_until_a_report_knows, a_report_of_another_computer_is_left_out]
    pub(super) fn disk_standing(&self) -> Option<access_toast::Standing> {
        // A path that exists here is an app this computer's System Settings can grant. A core reached through a machine
        // reports a path of that machine, usually absent here, and a switch on this computer would do nothing for it.
        access_toast::standing(&self.access_reports, &|app| {
            std::path::Path::new(app).exists()
        })
    }

    /// Hands the state of Full Disk Access to the open settings panel, so that its row follows a report that came in while
    /// the panel is open (the reports change on a timer that has no window to hand over, like the look for an update).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn push_disk_standing(&self, cx: &mut Context<Self>) {
        let Some(panel) = self.settings_panel.clone() else {
            return;
        };
        let rows = self.disk_rows();
        panel.update(cx, |panel, cx| panel.set_disk_access(rows, cx));
    }

    /// The backends of the Full Disk Access section of the settings, each with what is known of it.
    ///
    /// # Returns
    /// One row for each backend ([`access_toast::disk_rows`]); none off macOS, where no program is held up by such a
    /// question and the section is left out.
    // TEST:access_toast::tests[a_row_has_the_state_only_a_dogr_backend_can_report]; the section is checked in a real window
    pub(super) fn disk_rows(&self) -> Vec<access_toast::DiskRow> {
        // Only macOS has these questions; one `cfg!` here keeps the other systems from showing a section that does nothing.
        if !cfg!(target_os = "macos") {
            return Vec::new();
        }
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let installed = |kind: BackendKind| -> Option<String> {
            let found = match kind {
                // Rex's program is found by the Rex probe (the same search the Rex page makes), as a bare program.
                BackendKind::Rex => crate::rex_probe::locate_program(),
                _ => access_toast::app_candidates(kind, home.as_deref()?)
                    .into_iter()
                    .find(|path| path.exists()),
            };
            found.map(|path| path.to_string_lossy().into_owned())
        };
        access_toast::disk_rows(self.disk_standing(), &installed)
    }

    /// The one-time card that suggests Full Disk Access before any question comes: what it ends (the one-by-one questions),
    /// the steps, and the same three buttons as the question card. A close cross hides it for good (kept in the settings
    /// file); the state stays visible in the settings.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The card; `None` while Full Disk Access is on or unknown, after it was closed, and while the card about an open
    /// question shows (that one has the same buttons).
    // TEST:access_toast::tests[the_advice_shows_only_while_it_is_off_and_neither_closed_nor_hidden_behind_a_question]; the drawing is checked in a real window
    pub(super) fn advice_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let question_shown =
            access_toast::plan(&self.access_reports, &self.access_dismissed).is_some();
        let standing = self.disk_standing();
        let app = access_toast::advice(
            standing.as_ref(),
            self.settings.disk_advice_closed,
            question_shown,
        )?
        .to_owned();
        let close = self.toast_close("toast-advice-close", cx, |this| {
            // Final: the settings row keeps telling the state, so the person is never left without a way back to the steps.
            this.settings.disk_advice_closed = true;
            this.save_settings();
        });
        let buttons = access_buttons(
            [
                "toast-advice-settings",
                "toast-advice-app",
                "toast-advice-copy",
            ],
            &app,
            cx,
        );
        Some(
            self.toast_card(
                "advice-toast",
                t("desktop.access.advice"),
                false,
                Some(
                    tf(
                        "desktop.access.steps",
                        &[&access_toast::app_name(BackendKind::DogrBackend)],
                    )
                    .to_string(),
                ),
                close,
                buttons,
            ),
        )
    }

    /// The reminder about the questions macOS asks for a dogr-backend: the folders it asks about, a short text on how to
    /// end the questions, "Open Full Disk Access" (System Settings on that page), "Show app in Finder" (the app to add there)
    /// and a close cross that hides the questions shown until a new one comes.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The card; `None` when no core reports a question that is still open.
    // TEST:access_toast::tests (what shows and what closing hides); the drawing is checked in a real window
    pub(super) fn access_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = access_toast::plan(&self.access_reports, &self.access_dismissed)?;
        let separator = t("desktop.access.separator");
        let names: Vec<String> = toast
            .folders
            .iter()
            .map(|folder| t(access_toast::folder_key(*folder)).to_string())
            .collect();
        let text = tf("desktop.access.asking", &[&names.join(&*separator)]);
        let questions = toast.questions;
        let close = self.toast_close("toast-access-close", cx, move |this| {
            // The questions the card showed stay hidden; one that comes later has a later time and shows the card again.
            this.access_dismissed.extend(questions.iter().cloned());
        });
        // A core that did not say where its app is leaves only the button that opens System Settings.
        let buttons = access_buttons(
            [
                "toast-access-settings",
                "toast-access-app",
                "toast-access-copy",
            ],
            &toast.app,
            cx,
        );
        Some(self.toast_card(
            "access-toast",
            text,
            // The red of "waits for the person": a terminal is held up until the question is answered.
            true,
            Some(t("desktop.access.hint").to_string()),
            close,
            buttons,
        ))
    }
}
