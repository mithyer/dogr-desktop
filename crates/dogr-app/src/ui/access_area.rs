//! The reminder about the questions macOS asks on behalf of a dogr-backend (the rules are in `crate::access_toast`).
//!
//! Every few seconds each open connection that announces the report (`Capability::FolderAccess`: a dogr-backend run from
//! its Mac app) is asked for it, in the background and one ask per connection at a time. The latest report of each
//! connection is kept, and the card in the bottom right corner is made from them. The window never answers a question for
//! the person and never asks macOS anything itself: the card names the folders, opens System Settings on the Full Disk
//! Access page and shows the app in Finder.
use super::*;
use crate::access_toast::{self, CALL_TIMEOUT, FULL_DISK_ACCESS_URL, POLL_EVERY};
use dogr_shell::{Capability, ConnectionId, FolderAccess};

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
                cx.notify();
            }
            return;
        }
        match result {
            Ok(Some(report)) => {
                access_toast::forget_answered(&mut self.access_dismissed, &id, &report);
                if self.access_reports.get(&id) != Some(&report) {
                    self.access_reports.insert(id, report);
                    cx.notify();
                }
            }
            // The core leaves the report out at this moment (it does not run from the app any more): nothing to tell.
            Ok(None) => {
                if self.access_reports.remove(&id).is_some() {
                    cx.notify();
                }
            }
            // A failed ask (a timeout, a connection that is closing): the last report stands. The loss of the connection
            // removes its handle and, at the next look, its report; a card that went away at every slow answer would blink.
            Err(_) => {}
        }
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
        let mut buttons = h_flex().gap_2().flex_wrap().items_center().child(
            Button::new("toast-access-settings")
                .primary()
                .small()
                .label(t("desktop.access.openSettings"))
                .on_click(cx.listener(|_, _, _, _| {
                    dogr_term::links::open(&dogr_term::links::Target::Url(
                        FULL_DISK_ACCESS_URL.to_owned(),
                    ));
                })),
        );
        // A core that did not say where its app is leaves nothing to show.
        if !toast.app.is_empty() {
            let app = toast.app;
            buttons = buttons.child(
                Button::new("toast-access-app")
                    .outline()
                    .small()
                    .label(t("desktop.access.showApp"))
                    .on_click(cx.listener(move |_, _, _, _| {
                        // A failed start of Finder has no place to be told here, and the other button still works.
                        let _ = dogr_platform::reveal::reveal(std::path::Path::new(&app));
                    })),
            );
        }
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
