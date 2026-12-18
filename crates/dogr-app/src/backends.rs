//! The backends table of the settings page: for each program that can run terminals (herdr-core, dogr-backend, Rex) the
//! version the app recommends, the version found on this computer, and, when there is none, what the person can do about
//! it (install it, or get it from its site).
//!
//! The recommended version is the one the library was tested with (`dogr_shell::tested::TESTED`); the comparison is the
//! library's own (`dogr_shell::tested::relation`), the same as the reminder of [`crate::version_note`]. This module has
//! no GPUI code and runs no program: the looking and the installing are in `ui/backends_area.rs`, which hands the
//! results here, so the rules are unit tested without a window.
// TEST:backends::tests (this file)
use dogr_shell::BackendKind;
use dogr_shell::tested::{Relation, relation, tested_for};

use crate::setup::Failure;

/// The backends the table lists, in the order the library lists them.
pub const KINDS: [BackendKind; 3] = [
    BackendKind::Herdr,
    BackendKind::DogrBackend,
    BackendKind::Rex,
];

/// What a look at this computer found of one backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presence {
    /// No program of this kind was found.
    Missing,
    /// A program is here and runs. The text is its version number (`0.1.23`), empty when it did not say.
    Found(String),
}

/// The three looks the window makes when the settings open and after an install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    /// herdr-core (`hc`).
    pub herdr: Presence,
    /// dogr-backend (`dgrn`).
    pub dogr_backend: Presence,
    /// Rex (`rex`).
    pub rex: Presence,
}

impl Probe {
    /// The look at one kind.
    ///
    /// # Parameters
    /// - `kind`: the backend.
    ///
    /// # Returns
    /// What was found; a kind that the table does not list counts as missing.
    // TEST:backends::tests[a_look_is_read_by_kind]
    pub fn of(&self, kind: BackendKind) -> &Presence {
        match kind {
            BackendKind::Herdr => &self.herdr,
            BackendKind::DogrBackend => &self.dogr_backend,
            BackendKind::Rex => &self.rex,
            _ => &Presence::Missing,
        }
    }
}

/// The version number inside the line a program prints for its version.
///
/// # Parameters
/// - `line`: what the program said (`hc 0.1.23`, `dgrn 0.1.23-d1`).
///
/// # Returns
/// The second word (`0.1.23`), or an empty text when the line has only one word.
// TEST:backends::tests[the_version_is_the_second_word_of_the_line]
pub fn bare_version(line: &str) -> String {
    line.split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned()
}

/// What this system can do about a backend that is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Can {
    /// Whether the official install script of herdr-core can run here (a shell script: macOS and Linux).
    pub script: bool,
    /// Whether the official install script of dogr-backend can run here (the shell script on macOS and Linux, a
    /// PowerShell script on Windows).
    pub dgrn_script: bool,
    /// Whether Dogr can download and place the Rex program by itself ([`crate::rex_install::SUPPORTED`]).
    pub rex_download: bool,
    /// Whether Rex has a program for this system at all ([`crate::rex_probe::SUPPORTED`]): where Dogr cannot install it,
    /// the person is sent to its site.
    pub rex_program: bool,
}

impl Can {
    /// What this system can do.
    ///
    /// # Returns
    /// The answers of the running system.
    pub fn here() -> Can {
        Can {
            script: dogr_hc::install::can_run_here(),
            dgrn_script: dogr_hc::install::can_install_dgrn_here(),
            rex_download: crate::rex_install::SUPPORTED,
            rex_program: crate::rex_probe::SUPPORTED,
        }
    }
}

/// What the window is doing about the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Work {
    /// Nothing is running.
    #[default]
    Idle,
    /// The install of this backend is running (its button waits, the others are held).
    Installing(BackendKind),
    /// The last install of this backend did not work.
    Failed(BackendKind, Failure),
}

/// All the window keeps for the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackendsState {
    /// The last look; `None` until the first one has ended.
    pub probe: Option<Probe>,
    /// Whether a look is running now (a second one is not started beside it).
    pub looking: bool,
    /// The install the person asked for.
    pub work: Work,
}

/// What the "current version" cell of a row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Current {
    /// The first look has not ended yet.
    Checking,
    /// A program is here.
    Version {
        /// The version number as the program wrote it (an empty text when it did not say).
        shown: String,
        /// Whether it is older than the recommended one (drawn as a warning).
        older: bool,
    },
    /// No program is here and the app can install it: a button.
    Install {
        /// This backend's install is running now.
        busy: bool,
        /// Another backend's install is running, so this button waits.
        held: bool,
    },
    /// No program is here and the app cannot install it: a link to the site of the program.
    Get,
    /// No program is here and this system has none to install.
    Unavailable,
}

/// One line of the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The backend.
    pub kind: BackendKind,
    /// The version the app recommends (the one the library was tested with); empty when the library lists none.
    pub recommended: String,
    /// What the "current version" cell shows.
    pub current: Current,
}

/// The lines of the table.
///
/// # Parameters
/// - `state`: what the window keeps (the last look and the install in progress).
/// - `can`: what this system can do about a missing backend.
/// - `herdr_running`: the version of the herdr-core the window is connected to (empty when it did not say or there is
///   none). A core that runs counts as installed, even where the look did not find its program on `PATH`.
///
/// # Returns
/// One row for each of [`KINDS`].
// TEST:backends::tests[a_missing_backend_offers_what_the_system_can_do, an_older_version_is_marked, a_running_core_counts_as_found, only_one_install_runs_at_a_time, no_look_yet_says_checking]
pub fn rows(state: &BackendsState, can: Can, herdr_running: &str) -> Vec<Row> {
    KINDS
        .iter()
        .map(|&kind| {
            let recommended = tested_for(kind)
                .map(|entry| entry.version.to_owned())
                .unwrap_or_default();
            let found = match (kind, state.probe.as_ref()) {
                // The connected core is the most certain answer there is.
                (BackendKind::Herdr, _) if !herdr_running.is_empty() => {
                    Some(Presence::Found(herdr_running.to_owned()))
                }
                (_, Some(probe)) => Some(probe.of(kind).clone()),
                (_, None) => None,
            };
            let current = match (&state.work, found) {
                (Work::Installing(now), _) if *now == kind => Current::Install {
                    busy: true,
                    held: false,
                },
                (_, Some(Presence::Found(shown))) => Current::Version {
                    older: !shown.is_empty() && relation(&shown, &recommended) == Relation::Older,
                    shown,
                },
                (_, None) => Current::Checking,
                (work, Some(Presence::Missing)) => missing(kind, can, work),
            };
            Row {
                kind,
                recommended,
                current,
            }
        })
        .collect()
}

/// The cell of a backend that is not on this computer.
///
/// # Parameters
/// - `kind`: the backend.
/// - `can`: what this system can do.
/// - `work`: the install in progress, if any (another backend's holds the button).
///
/// # Returns
/// The install button, the link to the site, or the note that this system has none.
fn missing(kind: BackendKind, can: Can, work: &Work) -> Current {
    let held = matches!(work, Work::Installing(_));
    match kind {
        BackendKind::Rex if can.rex_download => Current::Install { busy: false, held },
        BackendKind::Rex if can.rex_program => Current::Get,
        BackendKind::Rex => Current::Unavailable,
        // dogr-backend has its own script for Windows, so it can be offered where herdr-core's cannot.
        BackendKind::DogrBackend if can.dgrn_script => Current::Install { busy: false, held },
        BackendKind::DogrBackend => Current::Unavailable,
        _ if can.script => Current::Install { busy: false, held },
        _ => Current::Unavailable,
    }
}

/// The failure of the last install, with the backend it was for.
///
/// # Parameters
/// - `state`: what the window keeps.
///
/// # Returns
/// The backend and what went wrong, or `None` when the last install worked or none was tried.
// TEST:backends::tests[a_failed_install_is_told_with_its_backend]
pub fn failure(state: &BackendsState) -> Option<(BackendKind, &Failure)> {
    match &state.work {
        Work::Failed(kind, failure) => Some((*kind, failure)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A system that can do everything.
    const ALL: Can = Can {
        script: true,
        dgrn_script: true,
        rex_download: true,
        rex_program: true,
    };

    /// A state with a finished look.
    fn looked(herdr: Presence, dogr_backend: Presence, rex: Presence) -> BackendsState {
        BackendsState {
            probe: Some(Probe {
                herdr,
                dogr_backend,
                rex,
            }),
            ..BackendsState::default()
        }
    }

    /// The row of one kind.
    fn of(rows: &[Row], kind: BackendKind) -> &Row {
        rows.iter().find(|row| row.kind == kind).unwrap()
    }

    #[test]
    fn a_look_is_read_by_kind() {
        let probe = Probe {
            herdr: Presence::Found("1".into()),
            dogr_backend: Presence::Missing,
            rex: Presence::Found("3".into()),
        };
        assert_eq!(probe.of(BackendKind::Herdr), &Presence::Found("1".into()));
        assert_eq!(probe.of(BackendKind::DogrBackend), &Presence::Missing);
        assert_eq!(probe.of(BackendKind::Rex), &Presence::Found("3".into()));
    }

    #[test]
    fn the_version_is_the_second_word_of_the_line() {
        assert_eq!(bare_version("hc 0.1.23"), "0.1.23");
        assert_eq!(bare_version("dgrn 0.1.23-d1\n"), "0.1.23-d1");
        assert_eq!(bare_version("rex"), "");
        assert_eq!(bare_version(""), "");
    }

    #[test]
    fn no_look_yet_says_checking() {
        let rows = rows(&BackendsState::default(), ALL, "");
        assert_eq!(rows.len(), KINDS.len());
        assert!(rows.iter().all(|row| row.current == Current::Checking));
        // The recommended versions are the library's own, whatever the look says.
        assert_eq!(of(&rows, BackendKind::Herdr).recommended, "0.1.23");
        assert_eq!(of(&rows, BackendKind::Rex).recommended, "1.0.1");
        // The first dogr-backend build with the regular expression search of the find page.
        assert_eq!(of(&rows, BackendKind::DogrBackend).recommended, "0.1.23-d3");
    }

    #[test]
    fn a_running_core_counts_as_found() {
        // The look did not find `hc` (not on the short `PATH` of an app started from the Dock), but a core runs.
        let state = looked(Presence::Missing, Presence::Missing, Presence::Missing);
        let rows = rows(&state, ALL, "0.1.23");
        assert_eq!(
            of(&rows, BackendKind::Herdr).current,
            Current::Version {
                shown: "0.1.23".into(),
                older: false
            }
        );
        // And before the first look ended, too.
        let rows = super::rows(&BackendsState::default(), ALL, "0.1.23");
        assert!(matches!(
            of(&rows, BackendKind::Herdr).current,
            Current::Version { .. }
        ));
    }

    #[test]
    fn an_older_version_is_marked() {
        let state = looked(
            Presence::Found("0.1.20".into()),
            Presence::Found("0.1.23-d3".into()),
            Presence::Found("0.9.0".into()),
        );
        let rows = rows(&state, ALL, "");
        let older = |kind| match &of(&rows, kind).current {
            Current::Version { older, .. } => *older,
            other => panic!("{other:?}"),
        };
        assert!(older(BackendKind::Herdr));
        assert!(!older(BackendKind::DogrBackend));
        assert!(older(BackendKind::Rex));
        // A program that did not say its version is not called old.
        let state = looked(
            Presence::Found(String::new()),
            Presence::Missing,
            Presence::Missing,
        );
        let rows = super::rows(&state, ALL, "");
        assert_eq!(
            of(&rows, BackendKind::Herdr).current,
            Current::Version {
                shown: String::new(),
                older: false
            }
        );
    }

    #[test]
    fn a_missing_backend_offers_what_the_system_can_do() {
        let state = looked(Presence::Missing, Presence::Missing, Presence::Missing);
        let idle = Current::Install {
            busy: false,
            held: false,
        };
        let rows_all = rows(&state, ALL, "");
        for kind in KINDS {
            assert_eq!(of(&rows_all, kind).current, idle);
        }
        // A system with the scripts but no Rex download sends the person to Rex's site.
        let linked = Can {
            rex_download: false,
            ..ALL
        };
        let rows_linked = rows(&state, linked, "");
        assert_eq!(of(&rows_linked, BackendKind::Rex).current, Current::Get);
        assert_eq!(of(&rows_linked, BackendKind::Herdr).current, idle);
        // A system with none of it has nothing to offer.
        let none = Can {
            script: false,
            dgrn_script: false,
            rex_download: false,
            rex_program: false,
        };
        for kind in KINDS {
            assert_eq!(
                of(&rows(&state, none, ""), kind).current,
                Current::Unavailable
            );
        }
    }

    /// Windows has a script for dogr-backend but none for herdr-core: only dogr-backend gets its install button.
    // TEST:backends[missing]
    #[test]
    fn a_system_with_only_the_dogr_backend_script_offers_only_that_install() {
        let state = looked(Presence::Missing, Presence::Missing, Presence::Missing);
        let windows = Can {
            script: false,
            rex_download: false,
            rex_program: false,
            ..ALL
        };
        let rows = rows(&state, windows, "");
        assert_eq!(
            of(&rows, BackendKind::DogrBackend).current,
            Current::Install {
                busy: false,
                held: false
            }
        );
        assert_eq!(of(&rows, BackendKind::Herdr).current, Current::Unavailable);
    }

    #[test]
    fn only_one_install_runs_at_a_time() {
        let mut state = looked(Presence::Missing, Presence::Missing, Presence::Missing);
        state.work = Work::Installing(BackendKind::DogrBackend);
        let rows = rows(&state, ALL, "");
        assert_eq!(
            of(&rows, BackendKind::DogrBackend).current,
            Current::Install {
                busy: true,
                held: false
            }
        );
        // The other buttons wait.
        assert_eq!(
            of(&rows, BackendKind::Herdr).current,
            Current::Install {
                busy: false,
                held: true
            }
        );
        assert_eq!(
            of(&rows, BackendKind::Rex).current,
            Current::Install {
                busy: false,
                held: true
            }
        );
    }

    #[test]
    fn a_failed_install_is_told_with_its_backend() {
        let mut state = looked(Presence::Missing, Presence::Missing, Presence::Missing);
        assert_eq!(failure(&state), None);
        let why = Failure {
            key: "desktop.setup.error.download",
            detail: None,
        };
        state.work = Work::Failed(BackendKind::Rex, why.clone());
        assert_eq!(failure(&state), Some((BackendKind::Rex, &why)));
        // Nothing is held after a failure: the button is there to try again.
        let rows = rows(&state, ALL, "");
        assert_eq!(
            of(&rows, BackendKind::Rex).current,
            Current::Install {
                busy: false,
                held: false
            }
        );
    }
}
