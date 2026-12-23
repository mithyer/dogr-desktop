//! The settings of the commander of a machine: which models each role may use, in which order, and the limits.
//!
//! They belong to dogr-pi-commander. The window never touches its file: `dgrm settings` prints the settings and
//! `dgrm settings set` changes them, so the rules of the file are in one place and it works for a remote machine as well.
// TEST:commander_settings::tests (this file)
use dogr_hc::agents::once_argv;
use dogr_hc::exec::{ExecResult, exec, exec_with_input};
use dogr_shell::ScopedMachineId;
use dogr_shell::commands::Terminals;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

/// The form of the answer this Dogr can read (`settings` in `bin/dgrm.ts` of dogr-pi-commander).
const SCHEMA: &str = "dogr-pi-commander.settings/1";

/// How long `dgrm settings` may take: it asks pi for its models, which starts pi once.
const LIMIT: Duration = Duration::from_secs(40);

/// The exit status of a shell that did not find the program.
const NOT_FOUND: i32 = 127;

/// Whose models can be set, in the order of the page: the commander itself and the roles of its agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    /// The commander itself.
    Commander,
    /// Writes a plan before the work starts.
    Planner,
    /// Changes the project.
    Coder,
    /// Checks the work.
    Debugger,
}

impl Seat {
    /// Every seat, in the order of the page.
    pub const ALL: [Seat; 4] = [Seat::Commander, Seat::Planner, Seat::Coder, Seat::Debugger];

    /// The name in the settings, also the end of the text key of its label.
    pub fn name(self) -> &'static str {
        match self {
            Seat::Commander => "commander",
            Seat::Planner => "planner",
            Seat::Coder => "coder",
            Seat::Debugger => "debugger",
        }
    }
}

/// One model of a seat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoice {
    /// The model, as `provider/id`.
    pub model: String,
    /// The thinking level; without it pi uses its own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
}

/// The models of every seat, the preferred one first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Roles {
    /// Of the commander itself; empty means the model pi uses anyway.
    commander: Vec<ModelChoice>,
    /// Of the planner; empty means the model of the commander, as for the next two.
    planner: Vec<ModelChoice>,
    /// Of the coder.
    coder: Vec<ModelChoice>,
    /// Of the debugger.
    debugger: Vec<ModelChoice>,
}

impl Roles {
    /// The models of one seat, the preferred one first.
    pub fn of(&self, seat: Seat) -> &[ModelChoice] {
        match seat {
            Seat::Commander => &self.commander,
            Seat::Planner => &self.planner,
            Seat::Coder => &self.coder,
            Seat::Debugger => &self.debugger,
        }
    }
}

/// One of the limits plain code holds, whatever the commander decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// How many agents may be open at once.
    Agents,
    /// How many reports may say "failed" before the person is asked.
    Rounds,
    /// How many minutes an agent may work on one instruction before the person is told.
    Minutes,
}

impl Limit {
    /// Every limit, in the order of the page.
    pub const ALL: [Limit; 3] = [Limit::Agents, Limit::Rounds, Limit::Minutes];

    /// The name in the settings, also the end of the text key of its label.
    pub fn name(self) -> &'static str {
        match self {
            Limit::Agents => "agents",
            Limit::Rounds => "rounds",
            Limit::Minutes => "minutes",
        }
    }

    /// The value after a press on minus or plus.
    ///
    /// # Parameters
    /// - `now`: the value now.
    /// - `up`: plus.
    ///
    /// # Returns
    /// The next value, or `None` at the end of what the page offers. A value set by hand beyond it can be stepped back.
    // TEST:commander_settings::tests[a_limit_steps_and_stops]
    pub fn step(self, now: u32, up: bool) -> Option<u32> {
        let (step, max) = match self {
            Limit::Agents | Limit::Rounds => (1, 10),
            Limit::Minutes => (5, 240),
        };
        if up {
            (now < max).then(|| (now + step).min(max))
        } else {
            (now > step).then(|| now - step)
        }
    }
}

/// The values of the limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Limits {
    /// See [`Limit::Agents`].
    agents: u32,
    /// See [`Limit::Rounds`].
    rounds: u32,
    /// See [`Limit::Minutes`].
    minutes: u32,
}

impl Limits {
    /// The value of one limit.
    pub fn of(&self, limit: Limit) -> u32 {
        match limit {
            Limit::Agents => self.agents,
            Limit::Rounds => self.rounds,
            Limit::Minutes => self.minutes,
        }
    }
}

/// What `dgrm settings` printed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct CommanderSettings {
    /// Names the form.
    schema: String,
    /// The models of every seat.
    pub roles: Roles,
    /// The limits.
    pub limits: Limits,
    /// The thinking levels to choose from.
    pub levels: Vec<String>,
    /// The models to choose from; empty when pi could not be asked.
    pub models: Vec<String>,
}

/// One change the person made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The new list of models of a seat.
    Models(Seat, Vec<ModelChoice>),
    /// The new value of a limit.
    Limit(Limit, u32),
}

impl Change {
    /// The change in the form `dgrm settings set` reads.
    // TEST:commander_settings::tests[a_change_names_only_what_changes]
    fn input(&self) -> String {
        match self {
            Change::Models(seat, choices) => json!({ "roles": { seat.name(): choices } }),
            Change::Limit(limit, value) => json!({ "limits": { limit.name(): value } }),
        }
        .to_string()
    }
}

/// What the page knows about the settings of a machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Found {
    /// The machine was not asked yet, or its answer is on its way.
    #[default]
    Waiting,
    /// The machine has no `dgrm`.
    Missing,
    /// The question or the change did not work, with the reason.
    Failed(String),
    /// The settings.
    Ready(CommanderSettings),
}

/// What the settings page shows about the commander.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommanderPage {
    /// The name of the machine the settings belong to; `None` when no machine is chosen that can run a program for the window.
    pub machine: Option<String>,
    /// Its settings.
    pub found: Found,
    /// A change is on its way; the controls wait for it, because the next change starts from its result.
    pub saving: bool,
}

/// The list of a seat with one more model at its end. A model that is there already only gets the new thinking level, because the
/// same model twice would be tried twice.
///
/// # Parameters
/// - `choices`: the list now.
/// - `added`: the model to add.
///
/// # Returns
/// The new list.
// TEST:commander_settings::tests[the_lists_are_edited_by_whole_rows]
pub fn with_model(choices: &[ModelChoice], added: ModelChoice) -> Vec<ModelChoice> {
    let mut next = choices.to_vec();
    match next.iter_mut().find(|choice| choice.model == added.model) {
        Some(there) => *there = added,
        None => next.push(added),
    }
    next
}

/// The list of a seat without one of its models.
// TEST:commander_settings::tests[the_lists_are_edited_by_whole_rows]
pub fn without(choices: &[ModelChoice], at: usize) -> Vec<ModelChoice> {
    let rows = choices.iter().enumerate();
    rows.filter(|(i, _)| *i != at)
        .map(|(_, c)| c.clone())
        .collect()
}

/// The list of a seat with one of its models one place earlier; the first one stays where it is.
// TEST:commander_settings::tests[the_lists_are_edited_by_whole_rows]
pub fn raised(choices: &[ModelChoice], at: usize) -> Vec<ModelChoice> {
    let mut next = choices.to_vec();
    if at > 0 && at < next.len() {
        next.swap(at - 1, at);
    }
    next
}

/// Reads the settings of a machine, or changes them first (blocks up to [`LIMIT`]).
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine.
/// - `change`: what to change before reading.
///
/// # Returns
/// What the page shows from now on.
// TEST:commander_settings::tests[an_answer_is_read_behind_a_greeting, a_missing_program_is_not_a_failure]
pub fn ask(terminals: &dyn Terminals, machine: &ScopedMachineId, change: Option<&Change>) -> Found {
    let result = match change {
        None => exec(
            terminals,
            machine,
            &once_argv(&["dgrm", "settings"]),
            None,
            LIMIT,
        ),
        Some(change) => exec_with_input(
            terminals,
            machine,
            &once_argv(&["dgrm", "settings", "set"]),
            change.input().as_bytes(),
            LIMIT,
        ),
    };
    result.map_or_else(|why| Found::Failed(why.to_string()), |done| read(&done))
}

/// Turns the end of `dgrm settings` into what the page shows.
fn read(done: &ExecResult) -> Found {
    if done.code == Some(NOT_FOUND) {
        return Found::Missing;
    }
    parse(done).map_or_else(Found::Failed, Found::Ready)
}

/// Finds the settings in what the program printed.
fn parse(done: &ExecResult) -> Result<CommanderSettings, String> {
    if !done.success() {
        // The last line is the program's own; a shell profile may have complained before it.
        let why = done.stderr.trim().lines().last().unwrap_or_default();
        return Err(if why.is_empty() { "dgrm settings" } else { why }.to_owned());
    }
    // A greeting of the shell may stand before the answer, which is one line.
    let found = done
        .stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<CommanderSettings>(&line[line.find('{')?..]).ok())
        .ok_or("dgrm settings: no answer this Dogr can read")?;
    if found.schema != SCHEMA {
        return Err(format!("dgrm settings: {}", found.schema));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer as `dgrm settings` prints it (`test/settings.test.ts` of dogr-pi-commander holds the same form).
    const ANSWER: &str = r#"{"schema":"dogr-pi-commander.settings/1","roles":{"commander":[],"planner":[],"coder":[{"model":"a/one:x","thinking":"high"},{"model":"b/two"}],"debugger":[]},"limits":{"agents":3,"rounds":3,"minutes":30},"levels":["off","high"],"models":["a/one:x","b/two"]}"#;

    /// The end of a program.
    fn done(code: i32, stdout: &str, stderr: &str) -> ExecResult {
        ExecResult {
            code: Some(code),
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            ..ExecResult::default()
        }
    }

    /// A model without a thinking level.
    fn model(name: &str) -> ModelChoice {
        ModelChoice {
            model: name.to_owned(),
            thinking: None,
        }
    }

    #[test]
    fn an_answer_is_read_behind_a_greeting() {
        let Found::Ready(found) = read(&done(
            0,
            &format!("Welcome {{you}}\n\u{1b}[0m{ANSWER}\n"),
            "",
        )) else {
            panic!("not read");
        };
        assert_eq!(
            found.roles.of(Seat::Coder)[0].thinking.as_deref(),
            Some("high")
        );
        assert_eq!(found.roles.of(Seat::Coder)[1], model("b/two"));
        assert!(found.roles.of(Seat::Commander).is_empty());
        assert_eq!(Limit::ALL.map(|limit| found.limits.of(limit)), [3, 3, 30]);
        assert_eq!(found.models, ["a/one:x", "b/two"]);
    }

    #[test]
    fn a_missing_program_is_not_a_failure() {
        assert_eq!(
            read(&done(127, "", "zsh: command not found: dgrm")),
            Found::Missing
        );
        let refused = read(&done(1, "", "profile: noise\ndgrm: the change: no\n"));
        assert_eq!(refused, Found::Failed("dgrm: the change: no".to_owned()));
        for text in ["", "hello", &ANSWER.replace("settings/1", "settings/2")] {
            assert!(
                matches!(read(&done(0, text, "")), Found::Failed(_)),
                "{text}"
            );
        }
    }

    #[test]
    fn a_change_names_only_what_changes() {
        let high = ModelChoice {
            thinking: Some("high".to_owned()),
            ..model("a/b")
        };
        assert_eq!(
            Change::Models(Seat::Planner, vec![high, model("c/d")]).input(),
            r#"{"roles":{"planner":[{"model":"a/b","thinking":"high"},{"model":"c/d"}]}}"#
        );
        assert_eq!(
            Change::Limit(Limit::Agents, 2).input(),
            r#"{"limits":{"agents":2}}"#
        );
    }

    #[test]
    fn the_lists_are_edited_by_whole_rows() {
        let list = [model("a/a"), model("b/b")];
        assert_eq!(with_model(&list, model("c/c")).len(), 3);
        let high = ModelChoice {
            thinking: Some("high".to_owned()),
            ..model("a/a")
        };
        assert_eq!(with_model(&list, high.clone()), [high, model("b/b")]);
        assert_eq!(without(&list, 0), [model("b/b")]);
        assert_eq!(raised(&list, 1), [model("b/b"), model("a/a")]);
        assert_eq!(
            (raised(&list, 0), raised(&list, 2)),
            (list.to_vec(), list.to_vec())
        );
    }

    #[test]
    fn a_limit_steps_and_stops() {
        assert_eq!(Limit::Agents.step(1, false), None);
        assert_eq!(Limit::Agents.step(10, true), None);
        assert_eq!(Limit::Minutes.step(30, true), Some(35));
        assert_eq!(Limit::Minutes.step(5, false), None);
        assert_eq!(Limit::Minutes.step(500, false), Some(495));
    }
}
