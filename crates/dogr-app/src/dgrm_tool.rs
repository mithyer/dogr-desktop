//! `dgrm`, the start command of the commander, in the components table of the settings: which version is on this computer,
//! whether a newer one is published, and the install or update behind its button.
//!
//! Dogr names no version of `dgrm` but the oldest it works with ([`DGRM_OLDEST`]). The newest one is the highest version tag of
//! dogr-pi-commander, which is asked for now and then; so a new `dgrm` needs no new Dogr.
//!
//! The looking and the installing are jobs of the setup script that also starts a commander
//! ([`crate::commander::setup_argv`]), so the settings speak about the same `dgrm` that a start would run. Only `dgrm` itself is
//! installed from here: pi and Node.js are named when they are missing, and a start of a commander offers them in its terminal.
//!
//! A commander lives in its core and goes on when Dogr is started again, so an update before the next start of one can be a long
//! way off, and a `dgrm` that will do is not updated by a start at all. The window therefore looks by itself, too, and [`toast`]
//! says when a newer version is out. The person decides; nothing is installed without the button.
// TEST:dgrm_tool::tests (this file); commander::tests (the script)
use crate::app_update::parse_version;
use crate::backends::{Current, Step, Update};
use crate::commander::{DGRM_OLDEST, setup_argv};
use crate::setup::{Failure, failure_of};
use dogr_hc::install::{InstallError, RUN_LIMIT, run_within};
use dogr_shell::tested::{Relation, relation};
use std::time::Duration;

/// The name of the program, which is not translated.
pub const NAME: &str = "dgrm";

/// Its project page, which its name in the table opens.
pub const URL: &str = "https://github.com/mithyer/dogr-pi-commander";

/// How long a look may take. It starts the person's login shell and asks three programs for their versions.
const LOOK_LIMIT: Duration = Duration::from_secs(30);

/// How long the question for the newest version may take: the login shell, and `curl` with a limit of its own (30 seconds).
const NEWEST_LIMIT: Duration = Duration::from_secs(45);

/// How long after its start the window looks by itself: the look starts a login shell, and the start is busy enough. The next
/// looks follow every [`crate::app_update::CHECK_EVERY`], as those for a newer Dogr.
pub const FIRST_LOOK_DELAY: Duration = Duration::from_secs(5);

/// What a look at this computer found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    /// The version; empty when nothing tells it, `None` when there is no `dgrm`.
    pub version: Option<String>,
    /// Whether it is the one its installer put there, the only one that may be replaced.
    pub ours: bool,
    /// Whether the Node.js that `dgrm` and its installer need is there.
    pub node: bool,
    /// What a commander needs and this computer lacks, as the script names it (`pi 1.11.0`); empty when nothing.
    pub needs: String,
}

/// What the window is doing about `dgrm`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Work {
    /// Nothing.
    #[default]
    Idle,
    /// It is being installed or updated.
    Running(Step),
    /// The last try did not work.
    Failed(Step, Failure),
}

/// All the window keeps about `dgrm`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DgrmState {
    /// The last look: `None` until it ended, `Some(None)` when it gave no answer.
    pub look: Option<Option<Look>>,
    /// Whether a look is running now.
    pub looking: bool,
    /// The newest published version, as the last question that got an answer told it. One without an answer changes nothing:
    /// being offline for a while makes no version older.
    pub newest: Option<String>,
    /// Whether that question is running now.
    pub asking: bool,
    /// The install or update the person asked for.
    pub work: Work,
}

/// The line of `dgrm` in the table, and what is said under the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DgrmRow {
    /// The newest published version; while that is not known, the oldest that will do, with a sign that says so.
    pub recommended: String,
    /// What the "current version" cell shows.
    pub current: Current,
    /// The update button beside an older version.
    pub update: Option<Update>,
    /// What a commander needs besides and this computer lacks.
    pub needs: Option<String>,
    /// Why the last install or update did not work.
    pub failure: Option<(Step, Failure)>,
}

/// Reads what the script printed for a look.
///
/// # Parameters
/// - `printed`: everything the login shell and the script printed.
///
/// # Returns
/// What is there, or `None` when the answer is missing.
// TEST:dgrm_tool::tests[a_look_is_read_between_noise]
pub fn read_look(printed: &str) -> Option<Look> {
    let (_, rest) = printed.split_once("dogr-look[")?;
    let (answer, _) = rest.split_once(']')?;
    let mut parts = answer.splitn(4, '|');
    let mut next = || parts.next();
    let (version, ours, node, needs) = (next()?, next()?, next()?, next()?);
    Some(Look {
        version: (version != "none").then(|| version.to_owned()),
        ours: ours == "yes",
        node: node == "yes",
        needs: needs.to_owned(),
    })
}

/// Reads what the script printed for the newest version.
///
/// # Parameters
/// - `printed`: everything the login shell and the script printed.
///
/// # Returns
/// The version, or `None` when the answer is missing or is no version.
// TEST:dgrm_tool::tests[the_newest_version_is_read_between_noise]
pub fn read_newest(printed: &str) -> Option<String> {
    let (_, rest) = printed.split_once("dogr-newest[")?;
    let (version, _) = rest.split_once(']')?;
    parse_version(version).map(|_| version.to_owned())
}

/// The line of the table.
///
/// # Parameters
/// - `state`: what the window keeps.
// TEST:dgrm_tool::tests[an_older_dgrm_offers_its_update, without_the_newest_version_the_oldest_that_will_do_counts, a_missing_dgrm_offers_its_install, a_dgrm_of_somebody_else_has_no_button, without_node_the_buttons_wait, a_look_without_an_answer_offers_nothing]
pub fn row(state: &DgrmState) -> DgrmRow {
    let running = |step| state.work == Work::Running(step);
    let wanted = state.newest.as_deref().unwrap_or(DGRM_OLDEST);
    let (current, update) = match &state.look {
        _ if running(Step::Install) => {
            let (busy, held) = (true, false);
            (Current::Install { busy, held }, None)
        }
        None => (Current::Checking, None),
        Some(None) => (Current::Unavailable, None),
        Some(Some(look)) => match &look.version {
            None => {
                let (busy, held) = (false, !look.node);
                (Current::Install { busy, held }, None)
            }
            Some(version) => {
                // Only 0.1.0 cannot tell its version, so one without it is older.
                let older = version.is_empty() || relation(version, wanted) == Relation::Older;
                let shown = version.clone();
                let update = (older && look.ours).then(|| Update {
                    busy: running(Step::Update),
                    held: !look.node,
                });
                (Current::Version { shown, older }, update)
            }
        },
    };
    DgrmRow {
        recommended: match &state.newest {
            Some(newest) => newest.clone(),
            None => format!("≥ {DGRM_OLDEST}"),
        },
        current,
        update,
        needs: (state.look.iter().flatten())
            .map(|look| look.needs.clone())
            .find(|needs| !needs.is_empty()),
        failure: match &state.work {
            Work::Failed(step, why) => Some((*step, why.clone())),
            _ => None,
        },
    }
}

/// What the reminder in the bottom right corner of the window shows (`ui/dgrm_area.rs` draws it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// The version that is on this computer; a dash when nothing tells it.
    pub current: String,
    /// The newest published version, which "Update now" installs and the cross silences.
    pub newest: String,
    /// Whether the update is running now (the button waits).
    pub busy: bool,
    /// Why the last try did not work.
    pub failure: Option<Failure>,
}

/// Decides whether the reminder shows. It follows the table: only a `dgrm` with an update button there has one, so nobody
/// without `dgrm` is told about it, and nobody whose own copy Dogr would not replace. While the newest version is not known,
/// there is nothing to offer (a `dgrm` that is too old is updated by the next start of a commander all the same).
///
/// # Parameters
/// - `state`: what the window keeps.
/// - `closed`: the version whose reminder the person closed last; empty when none. A later version has a reminder again.
///
/// # Returns
/// The reminder when an older `dgrm` can be updated now and the person has not closed it; `None` otherwise.
// TEST:dgrm_tool::tests[an_older_dgrm_has_a_reminder, a_closed_reminder_comes_back_for_a_later_version, no_reminder_where_nothing_can_be_updated]
pub fn toast(state: &DgrmState, closed: &str) -> Option<Toast> {
    let newest = state.newest.clone().filter(|newest| newest != closed)?;
    let row = row(state);
    // Without Node.js the button could do nothing; the settings say what is missing.
    let update = row.update.filter(|update| !update.held)?;
    let Current::Version { shown, .. } = row.current else {
        return None;
    };
    Some(Toast {
        current: if shown.is_empty() {
            "—".to_owned()
        } else {
            shown
        },
        newest,
        busy: update.busy,
        failure: row.failure.map(|(_, why)| why),
    })
}

/// Runs a job of the setup script without a terminal. It blocks.
///
/// # Parameters
/// - `job`: `look`, `newest` or `install`.
/// - `limit`: how long it may take.
///
/// # Returns
/// What it printed, or why it did not work.
fn run(job: &str, limit: Duration) -> Result<String, InstallError> {
    // The setup is a POSIX script.
    if !cfg!(unix) {
        return Err(InstallError::Unsupported);
    }
    let argv = setup_argv(job);
    // The login shell is an interactive one and must not reach for a terminal of the app.
    let mut command = dogr_platform::spawn::detached_command(&argv[0]);
    run_within(command.args(&argv[1..]), limit)
}

/// Looks for `dgrm` on this computer. It blocks: call it off the window's thread.
///
/// # Returns
/// What is there, or `None` when the look gave no answer.
pub fn look_here() -> Option<Look> {
    read_look(&run("look", LOOK_LIMIT).ok()?)
}

/// Asks GitHub for the newest published version of `dgrm`. It blocks: call it off the window's thread. The question goes through
/// the person's login shell like the install, so that both follow the same proxy settings.
///
/// # Returns
/// The version, or `None` when there was no answer.
pub fn newest_here() -> Option<String> {
    read_newest(&run("newest", NEWEST_LIMIT).ok()?)
}

/// Installs `dgrm` or updates it to the newest version. It blocks: call it off the window's thread. A commander that runs is not touched: it keeps the
/// files of its version and offers the new one in its own window.
///
/// # Returns
/// Nothing, or the words for what went wrong.
pub fn install_here() -> Result<(), Failure> {
    run("install", RUN_LIMIT)
        .map(|_| ())
        .map_err(|error| failure_of(&error))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The newest version of these tests.
    const NEWEST: &str = "0.10.0";

    /// A state in which a look found this, and the newest version is known.
    fn found(version: Option<&str>, ours: bool, node: bool) -> DgrmState {
        let look = Look {
            version: version.map(str::to_owned),
            ours,
            node,
            needs: String::new(),
        };
        DgrmState {
            look: Some(Some(look)),
            newest: Some(NEWEST.to_owned()),
            ..DgrmState::default()
        }
    }

    #[test]
    fn a_look_is_read_between_noise() {
        let printed = "hello\n% \ndogr-look[0.1.9|yes|no|Node.js 22.19, pi 1.11.0]\nbye";
        let look = read_look(printed).unwrap();
        assert_eq!(look.version.as_deref(), Some("0.1.9"));
        assert!(look.ours && !look.node);
        assert_eq!(look.needs, "Node.js 22.19, pi 1.11.0");
        assert_eq!(read_look("dogr-look[none|no|yes|]").unwrap().version, None);
        assert_eq!(
            read_look("dogr-look[|yes|yes|]").unwrap().version,
            Some(String::new())
        );
        assert_eq!(read_look("dogr-look[0.2.0|yes]"), None);
        assert_eq!(read_look("command not found"), None);
    }

    #[test]
    fn the_newest_version_is_read_between_noise() {
        let printed = "hello\n% \ndogr-newest[0.10.0]\nbye";
        assert_eq!(read_newest(printed).as_deref(), Some("0.10.0"));
        for wrong in ["dogr-newest[]", "dogr-newest[main]", "dogr-newest[1.2", ""] {
            assert_eq!(read_newest(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn without_the_newest_version_the_oldest_that_will_do_counts() {
        let offline = |version| {
            let mut state = found(Some(version), true, true);
            state.newest = None;
            state
        };
        let enough = row(&offline(DGRM_OLDEST));
        assert_eq!(enough.recommended, format!("≥ {DGRM_OLDEST}"));
        assert_eq!(enough.update, None);
        assert!(row(&offline("0.1.9")).update.is_some());
        // There is no version to name, and the network that an update needs is most likely missing.
        assert_eq!(toast(&offline("0.1.9"), ""), None);
        // With an answer the same version is an older one.
        let row = row(&found(Some(DGRM_OLDEST), true, true));
        assert_eq!(row.recommended, NEWEST);
        assert!(row.update.is_some());
    }

    #[test]
    fn an_older_dgrm_offers_its_update() {
        let ready = Some(Update {
            busy: false,
            held: false,
        });
        for version in ["0.1.9", ""] {
            let mut state = found(Some(version), true, true);
            assert_eq!(row(&state).update, ready, "{version}");
            state.work = Work::Running(Step::Update);
            assert!(row(&state).update.unwrap().busy);
        }
        for version in [NEWEST, "99.0.0"] {
            let row = row(&found(Some(version), true, true));
            assert_eq!(row.update, None, "{version}");
            assert!(matches!(row.current, Current::Version { older: false, .. }));
        }
    }

    #[test]
    fn an_older_dgrm_has_a_reminder() {
        let mut state = found(Some("0.1.9"), true, true);
        let shown = toast(&state, "").unwrap();
        assert_eq!((shown.current.as_str(), shown.busy), ("0.1.9", false));
        assert_eq!((shown.newest.as_str(), shown.failure), (NEWEST, None));
        // Closed is closed, also while the settings update it.
        assert_eq!(toast(&state, NEWEST), None);
        state.work = Work::Running(Step::Update);
        assert!(toast(&state, "").unwrap().busy);
        assert_eq!(toast(&state, NEWEST), None);
        let why = Failure::plain("desktop.setup.error.script", None);
        state.work = Work::Failed(Step::Update, why.clone());
        assert_eq!(toast(&state, "").unwrap().failure, Some(why));
        let untold = toast(&found(Some(""), true, true), "").unwrap();
        assert_eq!(untold.current, "—");
    }

    #[test]
    fn a_closed_reminder_comes_back_for_a_later_version() {
        let mut state = found(Some("0.9.4"), true, true);
        assert_eq!(toast(&state, NEWEST), None);
        state.newest = Some("0.10.1".to_owned());
        assert_eq!(toast(&state, NEWEST).unwrap().newest, "0.10.1");
    }

    #[test]
    fn no_reminder_where_nothing_can_be_updated() {
        for (state, why) in [
            (DgrmState::default(), "not looked yet"),
            (found(None, false, true), "no dgrm"),
            (found(Some(NEWEST), true, true), "current"),
            (found(Some("99.0.0"), true, true), "newer"),
            (found(Some("0.1.9"), false, true), "of somebody else"),
            (found(Some("0.1.9"), true, false), "no Node.js"),
        ] {
            assert_eq!(toast(&state, ""), None, "{why}");
        }
    }

    #[test]
    fn a_missing_dgrm_offers_its_install() {
        let mut state = found(None, false, true);
        let install = |busy| Current::Install { busy, held: false };
        assert_eq!(row(&state).current, install(false));
        state.work = Work::Running(Step::Install);
        assert_eq!(row(&state).current, install(true));
        let why = Failure::plain("desktop.setup.error.script", None);
        state.work = Work::Failed(Step::Install, why.clone());
        assert_eq!(row(&state).current, install(false));
        assert_eq!(row(&state).failure, Some((Step::Install, why)));
    }

    #[test]
    fn a_dgrm_of_somebody_else_has_no_button() {
        let row = row(&found(Some("0.1.9"), false, true));
        assert_eq!(row.update, None);
        assert!(matches!(row.current, Current::Version { older: true, .. }));
    }

    #[test]
    fn without_node_the_buttons_wait() {
        assert!(row(&found(Some("0.1.9"), true, false)).update.unwrap().held);
        let missing = row(&found(None, false, false)).current;
        assert!(matches!(missing, Current::Install { held: true, .. }));
    }

    #[test]
    fn a_look_without_an_answer_offers_nothing() {
        let mut state = DgrmState::default();
        assert_eq!(row(&state).current, Current::Checking);
        state.look = Some(None);
        assert_eq!(row(&state).current, Current::Unavailable);
    }
}
