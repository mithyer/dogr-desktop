//! The wiring of the backends table of the settings page (the rules and the plain data are in [`crate::backends`]).
//!
//! Two jobs, both off the window's thread because they run programs: **looking** at this computer for herdr-core,
//! dogr-backend and Rex (when the settings open and after each install), and **installing** the one whose button the
//! person pressed. Nothing is installed without that press.
//!
//! A third job, **updating Rex**: Rex has no update call, so Dogr downloads the newest stable program again and puts it over the
//! plain file it installed itself ([`rex_install::update`]); herdr-core and dogr-backend update through their own calls
//! (`core_update_area.rs`).
//!
//! The installs are the same steps the other pages use: the official script for herdr-core
//! (`dogr_hc::install::Installer::official`, as the setup page does) and for dogr-backend (`official_dgrn`, as the add page
//! does), and Dogr's own download for Rex ([`crate::rex_install`], which places the program and does not start a server).
// TEST:backends::tests (the rules); install::tests, rex_install::tests (the installs); the buttons are checked in a real window.
use super::*;
use crate::backends::{self, Presence, Probe, Step, Work, bare_version};
use crate::rex_install::{self, Problem};
use crate::setup::{self, Failure};
use dogr_hc::install::{InstallError, Installer};
use dogr_hc::{core_bin, dgrn_bin};
use dogr_shell::BackendKind;
use std::path::{Path, PathBuf};

/// What an install that worked leaves for the window to take over.
struct Installed {
    /// The program that was installed.
    bin: PathBuf,
    /// Whether the program is somewhere the usual places do not include, so the window must remember its path (only for
    /// herdr-core, as the setup page does).
    remember: bool,
}

/// Looks for the three backends on this computer. Runs programs (`--version`, and for dogr-backend the login shell), so it
/// blocks: call it off the window's thread.
///
/// # Parameters
/// - `configured`: the herdr-core program the person chose in the setup page, if any.
///
/// # Returns
/// What was found of each.
// TEST:backends::tests[a_look_is_read_by_kind]
fn look_here(configured: Option<&str>) -> Probe {
    // A line such as `hc 0.1.23` becomes the number; a program that did not answer is missing.
    let presence = |line: Option<String>| match line {
        Some(line) => Presence::Found(bare_version(&line)),
        None => Presence::Missing,
    };
    let herdr = core_bin::found()
        .or_else(|| core_bin::find(configured))
        .and_then(|bin| core_bin::version(&bin));
    let dogr_backend = dgrn_bin::ensure().and_then(|bin| dgrn_bin::version(&bin));
    // `version_of` already gives the number alone.
    let rex_program = crate::rex_probe::locate_program();
    let rex = match rex_program.as_deref().and_then(rex_install::version_of) {
        Some(version) => Presence::Found(version),
        None => Presence::Missing,
    };
    // Only the plain file at `~/.local/bin/rex` is Dogr's to replace: a copy that sits somewhere else on the path, a link
    // or the program inside Rex's own app is updated the way it was installed.
    let ours = super::setup_area::home_dir().join(".local/bin/rex");
    let rex_ours = matches!(rex, Presence::Found(_))
        && rex_program.as_deref() == Some(ours.as_path())
        && rex_install::is_replaceable(&ours);
    Probe {
        herdr: presence(herdr),
        dogr_backend: presence(dogr_backend),
        rex,
        rex_ours,
    }
}

/// Installs one backend. Runs the installer, so it blocks: call it off the window's thread.
///
/// # Parameters
/// - `kind`: the backend.
/// - `home`: the person's home folder.
///
/// # Returns
/// The program that was installed, or the words for what went wrong.
// TEST:install::tests[a_script_that_installs_is_run_and_checked], rex_install::tests[a_program_is_installed_into_local_bin]
fn install_here(kind: BackendKind, home: &Path) -> Result<Installed, Failure> {
    match kind {
        BackendKind::DogrBackend => {
            let bin = Installer::official_dgrn(home)
                .run()
                .map_err(|error| setup::dgrn_failure_of(&error))?;
            // The installer checked that the program runs; the table reads its number on the next look.
            dgrn_bin::version(&bin)
                .ok_or(InstallError::NotFound)
                .map_err(|error| setup::dgrn_failure_of(&error))?;
            Ok(Installed {
                bin,
                remember: false,
            })
        }
        BackendKind::Rex => {
            let source = rex_install::Source::official().ok_or(Problem::Download);
            let bin = source
                .and_then(|source| rex_install::install(home, &source))
                .map_err(|problem| Failure {
                    key: problem.key(),
                    detail: None,
                })?;
            Ok(Installed {
                bin,
                remember: false,
            })
        }
        _ => {
            let bin = Installer::official(home)
                .run()
                .map_err(|error| setup::failure_of(&error))?;
            // A core in a folder that the usual places do not include (an own `HC_INSTALL_DIR`) is remembered, or the
            // next start would not find what was just installed.
            let remember = core_bin::find(None).is_none();
            Ok(Installed { bin, remember })
        }
    }
}

impl DogrApp {
    /// Looks at this computer for the backends of the table, off the window's thread, and shows what it found. A look that
    /// is already running, or an install that is, is not joined by another.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    // TEST:backends::tests (what the answer becomes); the look itself is checked in a real window
    pub(super) fn look_for_backends(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backends.looking || self.backends.work.running() {
            return;
        }
        self.backends.looking = true;
        let configured = self.settings.core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let probe = cx
                .background_executor()
                .spawn(async move { look_here(configured.as_deref()) })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.backends.looking = false;
                app.backends.probe = Some(probe);
                app.refresh_settings(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Installs the backend whose button was pressed, off the window's thread. Only one install runs at a time; when it
    /// ends the table looks again, so the button turns into the version that is there now.
    ///
    /// # Parameters
    /// - `kind`: the backend.
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    // TEST:backends::tests[only_one_install_runs_at_a_time]
    pub(super) fn install_backend(
        &mut self,
        kind: BackendKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.backends.work.running() {
            return;
        }
        self.backends.work = Work::Installing(kind);
        self.refresh_settings(window, cx);
        cx.notify();
        let home = super::setup_area::home_dir();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { install_here(kind, &home) })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.finish_backend_install(kind, result, window, cx);
            });
        })
        .detach();
    }

    /// Takes the end of an install: the program is used from now on and the table looks again, or the failure is kept for
    /// the panel to show under the table.
    ///
    /// # Parameters
    /// - `kind`: the backend that was installed.
    /// - `result`: what the install made, or why it did not work.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn finish_backend_install(
        &mut self,
        kind: BackendKind,
        result: Result<Installed, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(done) => {
                self.backends.work = Work::Idle;
                // The look before the install is stale now: show the wait until the new one answers.
                self.backends.probe = None;
                match kind {
                    BackendKind::DogrBackend => dgrn_bin::use_program(done.bin),
                    BackendKind::Rex => {}
                    _ => {
                        core_bin::use_core(done.bin.clone());
                        if done.remember {
                            self.settings.core = Some(done.bin.to_string_lossy().into_owned());
                            self.save_settings();
                        }
                        // The page that stands in for the terminal while there is no core: it can be left now.
                        if self.setup.is_some() {
                            self.restart(cx);
                            return;
                        }
                    }
                }
                self.look_for_backends(window, cx);
            }
            // The look before the install stands: nothing counts as installed.
            Err(failure) => self.backends.work = Work::Failed(kind, Step::Install, failure),
        }
        self.refresh_settings(window, cx);
        cx.notify();
    }

    /// Updates the Rex program that Dogr installed, because its button was pressed, off the window's thread. Only one install
    /// or update runs at a time. A Rex server that runs keeps the old program until it is restarted: nothing is stopped
    /// here, so the person's sessions stay as they are.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    // TEST:rex_install::tests[a_plain_file_is_updated_and_a_link_is_not]; backends::tests[a_rex_update_is_offered_for_dogrs_own_program_only]
    pub(super) fn update_rex_program(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backends.work.running() {
            return;
        }
        self.backends.work = Work::Updating(BackendKind::Rex);
        self.refresh_settings(window, cx);
        cx.notify();
        let home = super::setup_area::home_dir();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    rex_install::Source::official()
                        .ok_or(Problem::Download)
                        .and_then(|source| rex_install::update(&home, &source))
                })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.finish_rex_update(result, window, cx);
            });
        })
        .detach();
    }

    /// Takes the end of the Rex update: the table looks again so that the new version shows, or the failure is kept for the
    /// panel to show under the table (the old program is still in place and runs).
    ///
    /// # Parameters
    /// - `result`: the updated program, or why it did not work.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn finish_rex_update(
        &mut self,
        result: Result<PathBuf, Problem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(_) => {
                self.backends.work = Work::Idle;
                // The look before the update is stale now: show the wait until the new one answers.
                self.backends.probe = None;
                self.look_for_backends(window, cx);
            }
            Err(problem) => {
                self.backends.work = Work::Failed(
                    BackendKind::Rex,
                    Step::Update,
                    Failure {
                        key: problem.key(),
                        detail: None,
                    },
                );
            }
        }
        self.refresh_settings(window, cx);
        cx.notify();
    }

    /// What the backends table shows now.
    ///
    /// # Returns
    /// The lines of the table and, when the last install or update failed, its words with the backend it was for.
    // TEST:backends::tests (the rules of the lines)
    pub(super) fn backends_view(
        &self,
    ) -> (Vec<backends::Row>, Option<(BackendKind, Step, Failure)>) {
        let core = self.core_versions();
        let offer = |busy: bool| {
            if busy {
                backends::Offer::Busy
            } else {
                backends::Offer::Ready
            }
        };
        let live = backends::Live {
            herdr: core.current.clone(),
            dogr_backend: self.dgrn_running(),
            // A scratch core runs from the installed `hc`: updating that program would change the person's own
            // installation, so the app never offers it (`session::can_update`).
            herdr_update: if session::can_update(&core, self.scratch) {
                offer(self.core_update == session::CoreUpdate::Busy)
            } else {
                backends::Offer::No
            },
            // The button stands beside a version that is older than recommended (the table decides which), and `dgrn
            // update` is always the person's own program.
            dogr_backend_update: offer(self.backend_update == session::CoreUpdate::Busy),
            // Rex has no update call: the button is Dogr's own download over its own program, so it stands only where the
            // look found that program (`Probe::rex_ours`).
            rex_update: if self
                .backends
                .probe
                .as_ref()
                .is_some_and(|probe| probe.rex_ours)
            {
                offer(self.backends.work == Work::Updating(BackendKind::Rex))
            } else {
                backends::Offer::No
            },
        };
        let rows = backends::rows(&self.backends, backends::Can::here(), &live);
        let failure =
            backends::failure(&self.backends).map(|(kind, step, why)| (kind, step, why.clone()));
        (rows, failure)
    }
}
