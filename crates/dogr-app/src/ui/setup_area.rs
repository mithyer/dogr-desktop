//! The page that stands in the terminal column while there is no herdr-core the window can use (what it is for and the plain
//! data are in [`crate::setup`]).
//!
//! It offers, as herdr-app's setup window does:
//! - "Install it for me": the official installer of herdr-core runs (`dogr_hc::install::Installer`, off the window's thread)
//!   and Dogr starts again, because every program that starts `hc` finds it when the app begins;
//! - "I have it somewhere…": a file chooser; the program must answer `--version` with `hc ...`, and it is remembered
//!   (`core` in `settings.json`) so that the next start looks there first;
//! - the official line to run by hand, with a Copy button (the only way on Windows);
//! - "Try again": Dogr starts again and looks once more (after a manual installation, or when the connection failed).
//!
//! Nothing here touches a core, so a check can see the page on a computer that has one by pointing `DOGR_CORE_DIRS` at an
//! empty folder (see `dogr_hc::core_bin`).
// TEST:setup::tests (the plain data), install::tests and core_bin::tests (the work); the page itself is checked in a real window.
use super::*;
use crate::setup::{self, Failure, Need, Stage};
use dogr_hc::core_bin;
use dogr_hc::install::{self, Installer};
use gpui_kit::component::Disableable as _;

/// What the page keeps while it is shown.
pub(super) struct SetupPage {
    /// Why it is shown.
    pub(super) need: Need,
    /// What it is doing now.
    pub(super) stage: Stage,
}

/// The person's home folder (empty when the system gives none).
pub(super) fn home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
}

impl DogrApp {
    /// Shows the page for a start that failed.
    ///
    /// # Parameters
    /// - `why`: what the start said (shown as it is when a core exists but did not answer).
    pub(super) fn open_setup(&mut self, why: &str) {
        self.setup = Some(SetupPage {
            need: Need::of(core_bin::found().is_some(), why),
            stage: Stage::Offer,
        });
    }

    /// Runs the official installer and, when it worked, starts Dogr again.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it).
    /// - `cx`: the view context.
    // TEST:install::tests[a_script_that_installs_is_run_and_checked]
    fn install_core(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.setup.as_mut() else {
            return;
        };
        if page.stage == Stage::Installing {
            return;
        }
        page.stage = Stage::Installing;
        cx.notify();
        let home = home_dir();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bin = Installer::official(&home).run()?;
                    // A core in a folder that the usual places do not include (an own `HC_INSTALL_DIR`) is remembered,
                    // or the next start would not find what was just installed.
                    let remember = core_bin::find(None).is_none();
                    Ok::<_, install::InstallError>((bin, remember))
                })
                .await;
            let _ = this.update_in(cx, |app, _window, cx| match result {
                Ok((bin, remember)) => {
                    if remember {
                        app.settings.core = Some(bin.to_string_lossy().into_owned());
                        app.save_settings();
                    }
                    app.restart(cx);
                }
                Err(error) => {
                    if let Some(page) = app.setup.as_mut() {
                        page.stage = Stage::Failed(setup::failure_of(&error));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Lets the person point at a herdr-core that is somewhere the app does not look, checks it, remembers it and starts
    /// Dogr again.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it).
    /// - `cx`: the view context.
    // TEST:core_bin::tests[only_an_answer_that_says_hc_counts]
    fn choose_core(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .setup
            .as_ref()
            .is_none_or(|page| page.stage == Stage::Installing)
        {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("desktop.setup.choosePrompt")),
        });
        cx.spawn_in(window, async move |this, cx| {
            // The person closed the chooser: nothing to do.
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(bin) = paths.into_iter().next() else {
                return;
            };
            let asked = bin.clone();
            let runs = cx
                .background_executor()
                .spawn(async move { core_bin::version(&asked).is_some() })
                .await;
            let _ = this.update_in(cx, |app, _window, cx| {
                if !runs {
                    if let Some(page) = app.setup.as_mut() {
                        page.stage = Stage::Failed(setup::not_a_core(&bin.display().to_string()));
                    }
                    cx.notify();
                    return;
                }
                app.settings.core = Some(bin.to_string_lossy().into_owned());
                app.save_settings();
                app.restart(cx);
            });
        })
        .detach();
    }

    /// The words of a failure: its sentence and, under it, what the computer said.
    ///
    /// # Parameters
    /// - `failure`: what went wrong.
    fn setup_failure(&self, failure: &Failure) -> Div {
        v_flex()
            .gap_0p5()
            .text_xs()
            .text_color(self.palette.blocked)
            .child(t(failure.key))
            // A program name, a path, curl's or the script's own lines: data, shown as it is.
            .children(
                failure
                    .detail
                    .clone()
                    .map(|detail| div().min_w_0().child(detail)),
            )
    }

    /// The page, or `None` when it is not shown.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn setup_page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = &self.palette;
        let page = self.setup.as_ref()?;
        let busy = page.stage == Stage::Installing;
        let can_install = install::can_run_here();
        let (title, body): (&str, SharedString) = match &page.need {
            Need::Install => ("desktop.setup.title", t("desktop.setup.body")),
            // What the connection said: data, shown as it is.
            Need::Connect(why) => ("desktop.setup.connectTitle", why.clone().into()),
        };
        let installing = matches!(page.need, Need::Install);
        let mut buttons = h_flex().gap_2().flex_wrap();
        if installing && can_install {
            buttons = buttons.child(
                Button::new("setup-install")
                    .primary()
                    .disabled(busy)
                    .label(t("desktop.setup.install"))
                    .on_click(cx.listener(|this, _, window, cx| this.install_core(window, cx))),
            );
        }
        let retry = Button::new("setup-retry")
            .disabled(busy)
            .label(t("desktop.setup.retry"))
            .on_click(cx.listener(|this, _, _, cx| this.restart(cx)));
        // After a failed connection "Try again" is the main button; after "not installed" it follows the installation done
        // by hand.
        buttons = buttons.child(if installing && can_install {
            retry.outline()
        } else {
            retry.primary()
        });
        buttons = buttons.child(
            Button::new("setup-choose")
                .outline()
                .disabled(busy)
                .label(t("desktop.setup.choose"))
                .on_click(cx.listener(|this, _, window, cx| this.choose_core(window, cx))),
        );
        let mut column = v_flex()
            .w(self.ui(480.0))
            .max_w_full()
            .gap_3()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(title)),
            )
            .child(div().text_sm().text_color(p.muted).min_w_0().child(body))
            .child(buttons);
        if installing && can_install {
            let place = setup::place_text(
                &install::install_dir(&home_dir(), std::env::var_os("HC_INSTALL_DIR")),
                &home_dir(),
            );
            column = column.child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(tf("desktop.setup.what", &[&place])),
            );
        }
        if installing {
            let line = install::command_line();
            column = column.child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.setup.manual")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(p.border)
                                    .bg(p.chrome)
                                    .text_xs()
                                    // The official line, exactly as the installer's page gives it.
                                    .child(line),
                            )
                            .child(
                                Button::new("setup-copy")
                                    .outline()
                                    .small()
                                    .icon(IconName::Copy)
                                    .label(t("common.copy"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            line.to_owned(),
                                        ));
                                    })),
                            ),
                    ),
            );
        }
        match &page.stage {
            Stage::Offer => {}
            Stage::Installing => {
                column = column.child(
                    div()
                        .text_xs()
                        .text_color(p.accent)
                        .child(t("desktop.setup.installing")),
                );
            }
            Stage::Failed(failure) => column = column.child(self.setup_failure(failure)),
        }
        Some(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .child(column)
                .into_any_element(),
        )
    }
}
