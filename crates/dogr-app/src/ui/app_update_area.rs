//! Looking for a newer Dogr: the timer, the look itself and the release page (docs/design.md, "Looking for a newer Dogr").
//!
//! The rules are in `crate::app_update` (plain data, tested on its own). This file only wires them to the window: it
//! asks the app update module to read the small update file off the window's thread, keeps the answer in
//! `DogrApp::app_update`, hands it to the settings panel when that is open, and draws a dot on the gear (see
//! `chrome_area.rs`) when a newer version exists. Nothing is downloaded or installed.
use super::*;
use crate::app_update::{self, Status};

impl DogrApp {
    /// Starts the timer of the automatic look: the first one [`app_update::FIRST_CHECK_DELAY`] after the start (the start
    /// is busy enough), then one every [`app_update::CHECK_EVERY`]. A system with no update file starts nothing.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn start_update_timer(&mut self, cx: &mut Context<Self>) {
        if app_update::target_name().is_none() {
            return;
        }
        self._update_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(app_update::FIRST_CHECK_DELAY)
                .await;
            loop {
                // The look itself decides whether the person wants it (the setting can change between two rounds).
                if this
                    .update(cx, |app, cx| app.check_for_update(false, cx))
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(app_update::CHECK_EVERY)
                    .await;
            }
        }));
    }

    /// Looks for a newer Dogr: reads the update file off the window's thread and keeps the answer.
    ///
    /// # Parameters
    /// - `manual`: whether the person asked ("Check now"). An automatic look does nothing while the setting is off, and
    ///   when it fails after a good answer it keeps that answer ([`app_update::after_check`]).
    /// - `cx`: the view context.
    // TEST:app_update::tests[an_automatic_failure_keeps_the_earlier_answer]; the timer and the panel are checked in a real window
    pub(super) fn check_for_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        let Some(target) = app_update::target_name() else {
            return;
        };
        if !manual && !self.settings.update_check {
            return;
        }
        let before = self.app_update.clone().unwrap_or_default();
        // One look at a time: a second click or a timer round during a look changes nothing.
        if before == Status::Checking {
            return;
        }
        self.set_app_update(Some(Status::Checking), cx);
        let url = app_update::feed_url(
            target,
            std::env::var(app_update::FEED_OVERRIDE).ok().as_deref(),
        );
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { app_update::check(&url, target, crate::about::VERSION) })
                .await;
            let shown = app_update::after_check(&before, found, manual);
            let _ = this.update(cx, |app, cx| app.set_app_update(Some(shown), cx));
        })
        .detach();
    }

    /// Keeps a new status, hands it to the settings panel when that is open and draws the window again.
    ///
    /// # Parameters
    /// - `status`: the new status.
    /// - `cx`: the view context.
    fn set_app_update(&mut self, status: Option<Status>, cx: &mut Context<Self>) {
        self.app_update = status.clone();
        if let Some(panel) = &self.settings_panel {
            panel.update(cx, |panel, cx| panel.set_app_update(status, cx));
        }
        cx.notify();
    }

    /// Opens the release page of the newer Dogr in the browser. Does nothing when no newer version was found.
    // TEST:app_update::tests[the_release_page_comes_from_the_tag_and_not_from_the_file]
    pub(super) fn open_release(&self) {
        if let Some(Status::Available(offer)) = &self.app_update {
            dogr_term::links::open(&dogr_term::links::Target::Url(offer.release_url()));
        }
    }
}
