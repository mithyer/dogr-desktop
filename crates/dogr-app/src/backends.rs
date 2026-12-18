//! The backends table of the settings page: for each program that can run terminals (herdr-core, dogr-backend, Rex) the
//! version the app recommends, the version found on this computer, and what the person can do about it: install it when
//! there is none, get it from its site, or update it when it is older than the recommended one (herdr-core and
//! dogr-backend have an update call of their own; Rex has none, so Dogr downloads the newest stable program again, but only
//! over the plain file it put into `~/.local/bin` itself).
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
    /// Whether the Rex that was found is the plain file in `~/.local/bin`, the one place Dogr may replace
    /// ([`crate::rex_install::update`]). A link, a package manager's copy or the program inside Rex's own app is not,
    /// and has no update button.
    pub rex_ours: bool,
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
    /// The update of this backend is running with Dogr's own download (only Rex: the other two have their own update
    /// calls, which the window follows elsewhere). Its button waits, the others are held.
    Updating(BackendKind),
    /// The last install or update of this backend did not work.
    Failed(BackendKind, Step, Failure),
}

impl Work {
    /// Whether an install or an update runs now, which holds every other button of the table.
    ///
    /// # Returns
    /// `true` while [`Work::Installing`] or [`Work::Updating`].
    // TEST:backends::tests[only_one_install_runs_at_a_time, a_rex_update_is_offered_for_dogrs_own_program_only]
    pub fn running(&self) -> bool {
        matches!(self, Work::Installing(_) | Work::Updating(_))
    }
}

/// What the person asked for when something went wrong, so that the words say "install" or "update".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The program was being installed.
    Install,
    /// The program was being updated.
    Update,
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

/// Whether the window offers the update of one backend now (the window decides: a scratch core is never updated, and a
/// backend the window is not connected to has no running version to compare).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Offer {
    /// No update button for this backend.
    #[default]
    No,
    /// The button is there and can be pressed.
    Ready,
    /// The update of this backend is running (the button waits).
    Busy,
}

/// What the window knows of the cores it is connected to, for the table: the versions that really run, which are a surer
/// answer than a look at the programs on `PATH`, and which updates it offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    /// The version of the herdr-core the window is connected to (empty when it did not say or there is none). A core that
    /// runs counts as installed, even where the look did not find its program.
    pub herdr: String,
    /// The oldest version among the dogr-backend cores the window is connected to (empty when there is none). A core
    /// started before the program was replaced runs an older build than the program on disk, and that is the one worth
    /// a warning, so it replaces the program's own version when it is older.
    pub dogr_backend: String,
    /// Whether the window offers to update herdr-core.
    pub herdr_update: Offer,
    /// Whether the window offers to update dogr-backend.
    pub dogr_backend_update: Offer,
    /// Whether the window offers to update Rex (the program that Dogr put into `~/.local/bin`; see [`Probe::rex_ours`]).
    pub rex_update: Offer,
}

impl Live {
    /// The versions of a herdr-core that runs, with nothing else known (what the first version of the table passed).
    ///
    /// # Parameters
    /// - `version`: what the core says it runs.
    pub fn herdr_running(version: &str) -> Live {
        Live {
            herdr: version.to_owned(),
            ..Live::default()
        }
    }

    /// The offer for one backend.
    fn offer_of(&self, kind: BackendKind) -> Offer {
        match kind {
            BackendKind::Herdr => self.herdr_update,
            BackendKind::DogrBackend => self.dogr_backend_update,
            BackendKind::Rex => self.rex_update,
            _ => Offer::No,
        }
    }
}

/// The update button next to an older version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Update {
    /// This backend's update is running now.
    pub busy: bool,
    /// Another install or update is running, so this button waits.
    pub held: bool,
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
    /// The update button beside an older version; `None` when the version is not older or the window offers no update for
    /// this backend.
    pub update: Option<Update>,
}

/// The older of the running versions of several cores.
///
/// # Parameters
/// - `versions`: the versions the connected cores say they run (an empty text, a version with no number, is skipped:
///   it cannot be compared).
///
/// # Returns
/// The oldest one, or an empty text when there is none to compare.
// TEST:backends::tests[the_oldest_running_version_is_the_one_shown]
pub fn oldest_of<'a>(versions: impl IntoIterator<Item = &'a str>) -> String {
    let mut oldest: Option<&str> = None;
    for version in versions {
        if relation(version, "0") == Relation::Unknown {
            continue;
        }
        oldest = match oldest {
            Some(kept) if relation(version, kept) != Relation::Older => Some(kept),
            _ => Some(version),
        };
    }
    oldest.unwrap_or_default().to_owned()
}

/// The lines of the table.
///
/// # Parameters
/// - `state`: what the window keeps (the last look and the install in progress).
/// - `can`: what this system can do about a missing backend.
/// - `live`: the versions of the cores the window is connected to and the updates it offers.
///
/// # Returns
/// One row for each of [`KINDS`].
// TEST:backends::tests[a_missing_backend_offers_what_the_system_can_do, an_older_version_is_marked, a_running_core_counts_as_found, only_one_install_runs_at_a_time, no_look_yet_says_checking, an_older_version_offers_its_update, a_core_older_than_its_program_is_the_version_shown]
pub fn rows(state: &BackendsState, can: Can, live: &Live) -> Vec<Row> {
    // An update that runs holds every other button, as an install does.
    let updating =
        [live.herdr_update, live.dogr_backend_update, live.rex_update].contains(&Offer::Busy);
    KINDS
        .iter()
        .map(|&kind| {
            let recommended = tested_for(kind)
                .map(|entry| entry.version.to_owned())
                .unwrap_or_default();
            let probed = state.probe.as_ref().map(|probe| probe.of(kind).clone());
            let found = match (kind, probed) {
                // The connected core is the most certain answer there is.
                (BackendKind::Herdr, _) if !live.herdr.is_empty() => {
                    Some(Presence::Found(live.herdr.clone()))
                }
                // The oldest of the dogr-backend cores, unless the program on disk is older still.
                (BackendKind::DogrBackend, probed) if !live.dogr_backend.is_empty() => {
                    Some(match probed {
                        Some(Presence::Found(have))
                            if !have.is_empty()
                                && relation(&live.dogr_backend, &have) != Relation::Older =>
                        {
                            Presence::Found(have)
                        }
                        _ => Presence::Found(live.dogr_backend.clone()),
                    })
                }
                (_, probed) => probed,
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
            // The update button stands beside a version that is older than the recommended one.
            let update = match (&current, live.offer_of(kind)) {
                (Current::Version { older: true, .. }, Offer::Ready) => Some(Update {
                    busy: false,
                    held: updating || state.work.running(),
                }),
                (Current::Version { older: true, .. }, Offer::Busy) => Some(Update {
                    busy: true,
                    held: false,
                }),
                _ => None,
            };
            Row {
                kind,
                recommended,
                current,
                update,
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
    let held = work.running();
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

/// The failure of the last install or update, with the backend it was for.
///
/// # Parameters
/// - `state`: what the window keeps.
///
/// # Returns
/// The backend, whether it was an install or an update, and what went wrong; `None` when the last try worked or none was made.
// TEST:backends::tests[a_failed_install_is_told_with_its_backend, a_failed_update_is_told_as_an_update]
pub fn failure(state: &BackendsState) -> Option<(BackendKind, Step, &Failure)> {
    match &state.work {
        Work::Failed(kind, step, failure) => Some((*kind, *step, failure)),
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
                rex_ours: true,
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
            rex_ours: false,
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
        let rows = rows(&BackendsState::default(), ALL, &Live::default());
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
        let rows = rows(&state, ALL, &Live::herdr_running("0.1.23"));
        assert_eq!(
            of(&rows, BackendKind::Herdr).current,
            Current::Version {
                shown: "0.1.23".into(),
                older: false
            }
        );
        // And before the first look ended, too.
        let rows = super::rows(
            &BackendsState::default(),
            ALL,
            &Live::herdr_running("0.1.23"),
        );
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
        let rows = rows(&state, ALL, &Live::default());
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
        let rows = super::rows(&state, ALL, &Live::default());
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
        let rows_all = rows(&state, ALL, &Live::default());
        for kind in KINDS {
            assert_eq!(of(&rows_all, kind).current, idle);
        }
        // A system with the scripts but no Rex download sends the person to Rex's site.
        let linked = Can {
            rex_download: false,
            ..ALL
        };
        let rows_linked = rows(&state, linked, &Live::default());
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
                of(&rows(&state, none, &Live::default()), kind).current,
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
        let rows = rows(&state, windows, &Live::default());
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
        let rows = rows(&state, ALL, &Live::default());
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
        state.work = Work::Failed(BackendKind::Rex, Step::Install, why.clone());
        assert_eq!(
            failure(&state),
            Some((BackendKind::Rex, Step::Install, &why))
        );
        // Nothing is held after a failure: the button is there to try again.
        let rows = rows(&state, ALL, &Live::default());
        assert_eq!(
            of(&rows, BackendKind::Rex).current,
            Current::Install {
                busy: false,
                held: false
            }
        );
    }

    #[test]
    fn an_older_version_offers_its_update() {
        let state = looked(
            Presence::Found("0.1.20".into()),
            Presence::Found("0.1.23-d2".into()),
            Presence::Found("0.9.0".into()),
        );
        let ready = Live {
            herdr_update: Offer::Ready,
            dogr_backend_update: Offer::Ready,
            ..Live::default()
        };
        let rows = rows(&state, ALL, &ready);
        let idle = Some(Update {
            busy: false,
            held: false,
        });
        assert_eq!(of(&rows, BackendKind::Herdr).update, idle);
        assert_eq!(of(&rows, BackendKind::DogrBackend).update, idle);
        // Rex has its button only when the window offers it (the program is Dogr's own, see `Probe::rex_ours`).
        assert_eq!(of(&rows, BackendKind::Rex).update, None);
        // The window offers nothing: no button.
        let rows_none = super::rows(&state, ALL, &Live::default());
        assert!(rows_none.iter().all(|row| row.update.is_none()));
        // A version that is not older has no button, offered or not.
        let current = looked(
            Presence::Found("0.1.23".into()),
            Presence::Found("0.1.23-d3".into()),
            Presence::Missing,
        );
        let rows_current = super::rows(&current, ALL, &ready);
        assert!(rows_current.iter().all(|row| row.update.is_none()));
        // One update that runs waits its own button and holds the other.
        let busy = Live {
            herdr_update: Offer::Ready,
            dogr_backend_update: Offer::Busy,
            ..Live::default()
        };
        let rows_busy = super::rows(&state, ALL, &busy);
        assert_eq!(
            of(&rows_busy, BackendKind::DogrBackend).update,
            Some(Update {
                busy: true,
                held: false
            })
        );
        assert_eq!(
            of(&rows_busy, BackendKind::Herdr).update,
            Some(Update {
                busy: false,
                held: true
            })
        );
        // An install that runs holds the update buttons too.
        let mut installing = looked(
            Presence::Found("0.1.20".into()),
            Presence::Missing,
            Presence::Missing,
        );
        installing.work = Work::Installing(BackendKind::DogrBackend);
        let rows_installing = super::rows(&installing, ALL, &ready);
        assert_eq!(
            of(&rows_installing, BackendKind::Herdr).update,
            Some(Update {
                busy: false,
                held: true
            })
        );
    }

    #[test]
    fn a_core_older_than_its_program_is_the_version_shown() {
        // The program on disk was replaced (d3) but the core that runs was started before it (d2): the core is the one that
        // is behind, so the table shows it and offers the update.
        let state = looked(
            Presence::Missing,
            Presence::Found("0.1.23-d3".into()),
            Presence::Missing,
        );
        let live = Live {
            dogr_backend: "0.1.23-d2".into(),
            dogr_backend_update: Offer::Ready,
            ..Live::default()
        };
        let rows = rows(&state, ALL, &live);
        let row = of(&rows, BackendKind::DogrBackend);
        assert_eq!(
            row.current,
            Current::Version {
                shown: "0.1.23-d2".into(),
                older: true
            }
        );
        assert!(row.update.is_some());
        // A program that is older than the core (a copy found first on the path) is shown as it is.
        let program_older = looked(
            Presence::Missing,
            Presence::Found("0.1.23-d1".into()),
            Presence::Missing,
        );
        let rows_older = super::rows(&program_older, ALL, &live);
        assert_eq!(
            of(&rows_older, BackendKind::DogrBackend).current,
            Current::Version {
                shown: "0.1.23-d1".into(),
                older: true
            }
        );
        // A running core counts as installed where the look found no program, as for herdr-core.
        let rows_missing = super::rows(
            &looked(Presence::Missing, Presence::Missing, Presence::Missing),
            ALL,
            &live,
        );
        assert!(matches!(
            of(&rows_missing, BackendKind::DogrBackend).current,
            Current::Version { .. }
        ));
    }

    #[test]
    fn a_failed_update_is_told_as_an_update() {
        let mut state = looked(
            Presence::Missing,
            Presence::Missing,
            Presence::Found("0.9.0".into()),
        );
        let why = Failure {
            key: "desktop.add.rex.install.error.damaged",
            detail: None,
        };
        state.work = Work::Failed(BackendKind::Rex, Step::Update, why.clone());
        assert_eq!(
            failure(&state),
            Some((BackendKind::Rex, Step::Update, &why))
        );
        // The old version is still there, with its button to try again.
        let ready = Live {
            rex_update: Offer::Ready,
            ..Live::default()
        };
        let rows = rows(&state, ALL, &ready);
        assert_eq!(
            of(&rows, BackendKind::Rex).update,
            Some(Update {
                busy: false,
                held: false
            })
        );
    }

    #[test]
    fn a_rex_update_is_offered_for_dogrs_own_program_only() {
        let state = looked(
            Presence::Found("0.1.23".into()),
            Presence::Found("0.1.23-d3".into()),
            Presence::Found("0.9.0".into()),
        );
        // The window offers it: the button is there, and an older version is what makes it appear.
        let ready = Live {
            rex_update: Offer::Ready,
            ..Live::default()
        };
        let rows_ready = rows(&state, ALL, &ready);
        assert_eq!(
            of(&rows_ready, BackendKind::Rex).update,
            Some(Update {
                busy: false,
                held: false
            })
        );
        // A Rex that is not older than the recommended one has none, offered or not.
        let current = looked(
            Presence::Missing,
            Presence::Missing,
            Presence::Found("1.0.1".into()),
        );
        assert_eq!(
            of(&super::rows(&current, ALL, &ready), BackendKind::Rex).update,
            None
        );
        // While it runs its button waits, and the other buttons wait for it.
        let busy = Live {
            rex_update: Offer::Busy,
            herdr_update: Offer::Ready,
            ..Live::default()
        };
        let mut updating = state.clone();
        updating.work = Work::Updating(BackendKind::Rex);
        let held = Live {
            herdr: "0.1.20".into(),
            ..busy
        };
        let rows_busy = super::rows(&updating, ALL, &held);
        assert_eq!(
            of(&rows_busy, BackendKind::Rex).update,
            Some(Update {
                busy: true,
                held: false
            })
        );
        assert_eq!(
            of(&rows_busy, BackendKind::Herdr).update,
            Some(Update {
                busy: false,
                held: true
            })
        );
        // An update that runs holds the install buttons too.
        let mut missing = looked(Presence::Missing, Presence::Missing, Presence::Missing);
        missing.work = Work::Updating(BackendKind::Rex);
        let rows_missing = super::rows(&missing, ALL, &Live::default());
        assert_eq!(
            of(&rows_missing, BackendKind::Herdr).current,
            Current::Install {
                busy: false,
                held: true
            }
        );
        assert!(Work::Updating(BackendKind::Rex).running());
        assert!(!Work::Idle.running());
    }

    #[test]
    fn the_oldest_running_version_is_the_one_shown() {
        assert_eq!(
            oldest_of(["0.1.23-d3", "0.1.23-d2", "0.1.23-d4"]),
            "0.1.23-d2"
        );
        assert_eq!(oldest_of(["0.1.23-d3"]), "0.1.23-d3");
        // A version that says nothing cannot be compared and is skipped.
        assert_eq!(oldest_of(["", "0.1.23-d3"]), "0.1.23-d3");
        assert_eq!(oldest_of([]), "");
        assert_eq!(oldest_of([""]), "");
    }
}
