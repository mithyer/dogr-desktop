//! Looking for a newer Dogr: the timer, the look itself and the release page (docs/design.md, "Looking for a newer Dogr").
//!
//! The rules are in `crate::app_update` (plain data, tested on its own). This file only wires them to the window: it
//! asks the app update module to read the small update file off the window's thread, keeps the answer in
//! `DogrApp::app_update`, hands it to the settings panel when that is open, and draws a dot on the gear (see
//! `chrome_area.rs`) when a newer version exists.
//!
//! The install (docs/design.md, "Installing a newer Dogr") is wired here too: "Update now" downloads and checks the new
//! app off the window's thread (`crate::app_install::fetch`, then `check`) and keeps the result in
//! `DogrApp::app_install`; "Restart now" swaps the app and starts it again (`crate::app_install::finish`).
//!
//! The reminder in the bottom right corner of the window ([`DogrApp::update_toast`]) is drawn here; what it says and
//! which buttons it has is decided by `crate::update_toast` (plain data, tested on its own).
use super::*;
use crate::app_install::{self, Install, Step};
use crate::app_update::{self, Status};
use crate::update_toast::{self, Action};

/// The height of a line of a reminder's sentence, in rem: 26 pixels at a scale of 100 %. The dot and the close cross are centred in
/// boxes of the same height, so the three stay on one line at every scale.
const TOAST_LINE: f32 = 1.625;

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
        // What an earlier run of the install left (an unpacked package nobody finished, the replaced app:
        // `.Dogr-previous` or the older `.Dogr-previous.app` on macOS, `.Dogr-previous.exe` on Windows) goes now, before a
        // new one starts.
        if let Some(target) = Self::running_install() {
            let work = app_install::work_dir(self.config_dir.as_deref());
            cx.background_executor()
                .spawn(async move { app_install::clean_up(&target, &work) })
                .detach();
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
        self.start_update_check(manual, false, cx);
    }

    /// Starts an update check against the stable feed (and the preview feed when [`Settings::update_preview`] is on).
    ///
    /// # Parameters
    /// - `manual`: whether the person requested the check (shows errors and runs even when `update_check` is off).
    /// - `supersede`: when `true` (channel toggle changed), replaces any in-flight check and ignores the previous
    ///   channel's cached answer.
    /// - `cx`: the view context.
    pub(super) fn start_update_check(
        &mut self,
        manual: bool,
        supersede: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = app_update::target_name() else {
            return;
        };
        if !manual && !self.settings.update_check {
            return;
        }
        let before = if supersede {
            Status::Idle
        } else {
            self.app_update.clone().unwrap_or_default()
        };
        // One look at a time unless a channel switch supersedes the in-flight look.
        if !supersede && before == Status::Checking {
            return;
        }
        self.update_generation += 1;
        let generation = self.update_generation;
        self.set_app_update(Some(Status::Checking), cx);
        let stable_url = app_update::feed_url(
            target,
            std::env::var(app_update::FEED_OVERRIDE).ok().as_deref(),
        );
        let preview_url = self.settings.update_preview.then(|| {
            app_update::preview_feed_url(
                target,
                std::env::var(app_update::PREVIEW_FEED_OVERRIDE)
                    .ok()
                    .as_deref(),
            )
        });
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    app_update::check_channel(
                        &stable_url,
                        preview_url.as_deref(),
                        target,
                        app_update::RunningBuild::current(),
                    )
                })
                .await;
            let shown = app_update::after_check(&before, found, manual);
            let _ = this.update(cx, |app, cx| {
                if app.update_generation == generation {
                    app.set_app_update(Some(shown), cx);
                }
            });
        })
        .detach();
    }

    /// Clears a previous failed install state (used when switching update channels so an old failure does not mask
    /// the new channel's status).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn clear_failed_install(&mut self, cx: &mut Context<Self>) {
        if matches!(self.app_install, Some(Install::Failed(_))) {
            self.set_app_install(None, cx);
        }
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

    /// Opens the direct package download URL of the newer Dogr in the browser and dismisses the corner toast.
    // TEST:app_update::tests[a_good_feed_is_read]
    pub(super) fn download_update(&mut self, cx: &mut Context<Self>) {
        if let Some(Status::Available(offer)) = &self.app_update {
            dogr_term::links::open(&dogr_term::links::Target::Url(offer.download_url()));
            // Hide the corner toast once download starts; the Settings Updates section keeps the button available.
            self.update_dismissed = Some(offer.identity());
            cx.notify();
        }
    }

    /// Opens the "What's new" page of the desktop app on the web site, in the language of the app, in the browser.
    // TEST:app_update::tests[the_whats_new_page_is_named_by_language]
    pub(super) fn open_whats_new(&self) {
        dogr_term::links::open(&dogr_term::links::Target::Url(app_update::whats_new_url(
            crate::i18n::language(),
        )));
    }

    /// The update reminder in the bottom right corner of the window: the sentence of the settings page (a newer Dogr, the
    /// progress of the install, "ready", or why it failed) with the buttons that fit ("Update now", "Restart now", the
    /// release page) and a close button that silences it for that version until the next start.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The reminder; `None` when no newer version is known or the person closed it.
    // TEST:update_toast::tests (what shows and which buttons); the drawing is checked in a real window
    pub(super) fn update_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = update_toast::plan(
            self.app_update.as_ref(),
            self.app_install.as_ref(),
            self.can_install,
            self.update_dismissed.as_deref(),
            crate::i18n::language(),
        )?;
        let (key, value, failed) = toast.note;
        let text = match value {
            Some(value) => tf(key, &[&value]),
            None => t(key),
        };
        let version = toast.version;
        let mut buttons = h_flex().gap_2().items_center();
        for action in toast.actions {
            buttons = match action {
                Action::Install => buttons.child(
                    Button::new("toast-update-install")
                        .primary()
                        .small()
                        .label(t("desktop.settings.update.install"))
                        .on_click(cx.listener(|this, _, _, cx| this.install_update(cx))),
                ),
                Action::Download => buttons.child(
                    Button::new("toast-update-download")
                        .primary()
                        .small()
                        .label(t("desktop.settings.update.download"))
                        .on_click(cx.listener(|this, _, _, cx| this.download_update(cx))),
                ),
                Action::Restart => buttons.child(
                    Button::new("toast-update-restart")
                        .primary()
                        .small()
                        .label(t("desktop.settings.restart.action"))
                        .on_click(cx.listener(|this, _, _, cx| this.finish_update(cx))),
                ),
                Action::Page => buttons.child(
                    Button::new("toast-update-page")
                        .outline()
                        .small()
                        .label(t("desktop.settings.update.page"))
                        .on_click(cx.listener(|this, _, _, _| this.open_release())),
                ),
                // The close button is the small cross in the corner of the card, drawn below, not a button of the row.
                Action::Close => buttons,
            };
        }
        // Closing silences the reminder for this version until the next start.
        let close = self.toast_close("toast-update-close", cx, move |this| {
            this.update_dismissed = Some(version.clone());
        });
        Some(self.toast_card("update-toast", text, failed, toast.summary, close, buttons))
    }

    /// The close cross of a card of the bottom right corner: a small square with a cross, a hint "Close" on hover, and a
    /// click that runs `on_close` and redraws the window. Each reminder passes what its own closing means (a version
    /// that stays hidden, a flag, the questions that were shown).
    ///
    /// # Parameters
    /// - `id`: the element id of the cross; it also keys its hover hint, so it must differ between the cards.
    /// - `cx`: the view context (the click handler and the hint).
    /// - `on_close`: what closing does to the window's state.
    ///
    /// # Returns
    /// The cross, for the `close` parameter of [`DogrApp::toast_card`].
    // The drawing is checked in a real window; what each closing sets is tested with the rules of that card
    // (access_toast::tests, core_toast::tests, app_update::tests).
    pub(super) fn toast_close(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
        on_close: impl Fn(&mut Self) + 'static,
    ) -> AnyElement {
        let p = &self.palette;
        div()
            .id(id)
            .size(self.ui(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .tip(self, cx, id, t("common.close"))
            .on_click(cx.listener(move |this, _, _, cx| {
                on_close(this);
                cx.notify();
            }))
            .child(Icon::new(IconName::Close).size_3p5())
            // Returned as `AnyElement`: an `impl IntoElement` would keep `cx` borrowed for as long as the caller holds it.
            .into_any_element()
    }

    /// One card of the bottom right corner: a dot, a sentence, a close cross, an optional small text and a row of buttons.
    /// The dot and the cross stand in the middle of the sentence's first line, however many lines it has.
    /// The reminders of this window ([`DogrApp::update_toast`], [`DogrApp::core_toast`], [`DogrApp::access_toast`]) share
    /// it so they look alike; the corner itself ([`DogrApp::toasts`]) stacks them.
    ///
    /// # Parameters
    /// - `id`: the element id of the card (its small text gets `<id>-summary`).
    /// - `text`: the sentence.
    /// - `failed`: whether the sentence reports a failure (red dot and text instead of the accent).
    /// - `summary`: a short extra text under the sentence (four lines at most), if any.
    /// - `close`: the close cross, already wired by the caller.
    /// - `buttons`: the row of buttons, already wired by the caller.
    ///
    /// # Returns
    /// The card, not placed: the corner decides where it stands.
    pub(super) fn toast_card(
        &self,
        id: &'static str,
        text: SharedString,
        failed: bool,
        summary: Option<String>,
        close: impl IntoElement,
        buttons: impl IntoElement,
    ) -> AnyElement {
        let p = &self.palette;
        // As high as one line of the sentence.
        let beside = || div().h(rems(TOAST_LINE)).flex_none().flex().items_center();
        let line = div()
            .flex_1()
            .min_w_0()
            .line_height(rems(TOAST_LINE))
            .text_color(if failed { p.blocked } else { p.foreground })
            .child(text);
        div()
            .id(id)
            .w_full()
            .p_3()
            .gap_2()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.chrome)
            .shadow_lg()
            // The card takes the clicks on it; the window below must not get them (it would end a swap's wait, and so on).
            .occlude()
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        beside().child(
                            div()
                                .size(self.ui(7.0))
                                .flex_none()
                                .rounded_full()
                                .bg(if failed { p.blocked } else { p.accent }),
                        ),
                    )
                    .child(line)
                    .child(beside().child(close)),
            )
            // Keep the small plain text separate from the status line and the linked full notes.
            .children(summary.map(|summary| {
                div()
                    .id(SharedString::from(format!("{id}-summary")))
                    .text_sm()
                    .text_color(p.muted)
                    .text_ellipsis()
                    .line_clamp(4)
                    .child(summary)
            }))
            .child(buttons)
            .into_any_element()
    }

    /// The packaged app bundle, Windows executable, or Linux binary this copy runs from, when it can replace itself
    /// in place.
    ///
    /// # Returns
    /// `.../Dogr.app` on macOS, `.../Dogr.exe` (with sibling `build-info.json`) on Windows, or `.../dogr-app` (with
    /// sibling `build-info.json` or offline notices) on Linux; `None` for plain `cargo run` binaries or other targets.
    pub(super) fn running_install() -> Option<std::path::PathBuf> {
        let exe = std::env::current_exe().ok()?;
        if cfg!(target_os = "macos") {
            app_install::running_bundle(&exe)
        } else if cfg!(target_os = "windows") {
            app_install::running_windows_exe(&exe)
        } else if cfg!(target_os = "linux") {
            app_install::running_linux_exe(&exe)
        } else {
            None
        }
    }

    /// Keeps a new install state, hands it to the settings panel when that is open and draws the window again.
    ///
    /// # Parameters
    /// - `install`: the new state.
    /// - `cx`: the view context.
    fn set_app_install(&mut self, install: Option<Install>, cx: &mut Context<Self>) {
        // An answer that needs the person (ready to restart, or failed) must not stay hidden behind an old "close".
        if matches!(install, Some(Install::Ready(_) | Install::Failed(_))) {
            self.update_dismissed = None;
        }
        self.app_install = install.clone();
        if let Some(panel) = &self.settings_panel {
            panel.update(cx, |panel, cx| panel.set_app_install(install, cx));
        }
        cx.notify();
    }

    /// Downloads the newer Dogr and checks it: "Update now". Both steps run off the window's thread; the panel shows
    /// which one. The result waits for "Restart now" ([`DogrApp::finish_update`]); the installed app is not touched.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:app_install::tests (the steps); the wiring is checked in a real window
    pub(super) fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(Status::Available(offer)) = self.app_update.clone() else {
            return;
        };
        // One install at a time, and not again while a checked package waits.
        if matches!(
            self.app_install,
            Some(Install::Working(..) | Install::Ready(_))
        ) {
            return;
        }
        let Some(bundle) = Self::running_install() else {
            self.set_app_install(Some(Install::Failed(app_install::Problem::NotHere)), cx);
            return;
        };
        // Pressing "Update now" shows the progress again, also for a version whose reminder was closed.
        self.update_dismissed = None;
        let work = app_install::work_dir(self.config_dir.as_deref());
        let options = app_install::Options::from_env(
            &|name| std::env::var(name).ok(),
            cfg!(debug_assertions),
        );
        let version = offer.identity();
        self.set_app_install(
            Some(Install::Working(Step::Downloading, version.clone())),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let (offer_a, options_a) = (offer.clone(), options.clone());
            let fetched = cx
                .background_executor()
                .spawn(async move { app_install::fetch(&offer_a, &bundle, &work, &options_a) })
                .await;
            let fetched = match fetched {
                Ok(fetched) => fetched,
                Err(problem) => {
                    let _ = this.update(cx, |app, cx| {
                        app.set_app_install(Some(Install::Failed(problem)), cx)
                    });
                    return;
                }
            };
            let _ = this.update(cx, |app, cx| {
                app.set_app_install(Some(Install::Working(Step::Checking, version)), cx)
            });
            let staged = cx
                .background_executor()
                .spawn(async move { app_install::check(&offer, fetched, &options) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let state = match staged {
                    Ok(staged) => Install::Ready(staged),
                    Err(problem) => Install::Failed(problem),
                };
                app.set_app_install(Some(state), cx);
            });
        })
        .detach();
    }

    /// Replaces the app with the checked one and starts it again: "Restart now" of the updates section. A failure leaves
    /// the old app in its place and says why.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:app_install::tests[the_swap_keeps_the_old_app_aside, the_swap_puts_the_old_app_back_when_it_fails]
    pub(super) fn finish_update(&mut self, cx: &mut Context<Self>) {
        let Some(Install::Ready(staged)) = self.app_install.clone() else {
            return;
        };
        let launch = staged.launch_path().map(std::path::Path::to_path_buf);
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { app_install::finish(&staged) })
                .await;
            let _ = this.update(cx, |app, cx| match done {
                // The executable path now leads to the new app, so the restart starts the new version.
                Ok(()) => app.restart_exe(launch.as_deref(), cx),
                Err(problem) => app.set_app_install(Some(Install::Failed(problem)), cx),
            });
        })
        .detach();
    }
}
