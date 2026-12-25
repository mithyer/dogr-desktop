//! `dgrm`, the start command of the commander, in the components table of the settings: which version is on this computer,
//! whether it is older than the one this Dogr was made for, and the install or update behind its button.
//!
//! The looking and the installing are jobs of the setup script that also starts a commander
//! ([`crate::commander::setup_argv`]), so the settings speak about the same `dgrm` that a start would run. Only `dgrm` itself is
//! installed from here: pi and Node.js are named when they are missing, and a start of a commander offers them in its terminal.
// TEST:dgrm_tool::tests (this file); commander::tests (the script)
use crate::backends::{Current, Step, Update};
use crate::commander::{DGRM_VERSION, setup_argv};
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
    /// The install or update the person asked for.
    pub work: Work,
}

/// The line of `dgrm` in the table, and what is said under the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DgrmRow {
    /// The version this Dogr was made for.
    pub recommended: &'static str,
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

/// The line of the table.
///
/// # Parameters
/// - `state`: what the window keeps.
// TEST:dgrm_tool::tests[an_older_dgrm_offers_its_update, a_missing_dgrm_offers_its_install, a_dgrm_of_somebody_else_has_no_button, without_node_the_buttons_wait, a_look_without_an_answer_offers_nothing]
pub fn row(state: &DgrmState) -> DgrmRow {
    let running = |step| state.work == Work::Running(step);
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
                let older =
                    version.is_empty() || relation(version, DGRM_VERSION) == Relation::Older;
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
        recommended: DGRM_VERSION,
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

/// Runs a job of the setup script without a terminal. It blocks.
///
/// # Parameters
/// - `job`: `look` or `install`.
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

/// Installs or updates `dgrm`. It blocks: call it off the window's thread. A commander that runs is not touched: it keeps the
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

    /// A state in which a look found this.
    fn found(version: Option<&str>, ours: bool, node: bool) -> DgrmState {
        let look = Look {
            version: version.map(str::to_owned),
            ours,
            node,
            needs: String::new(),
        };
        DgrmState {
            look: Some(Some(look)),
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
        for version in [DGRM_VERSION, "99.0.0"] {
            let row = row(&found(Some(version), true, true));
            assert_eq!(row.update, None, "{version}");
            assert!(matches!(row.current, Current::Version { older: false, .. }));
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
