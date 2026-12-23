//! Which session of its agent a pane shows, as the agent itself reported it to the pane's backend.
//!
//! An agent can tell its terminal how it would be started again (the escape sequence OSC 7577); pi reports
//! `pi --session <id>` and reports anew when the person starts, resumes or forks a session. A dogr-backend keeps that
//! command and answers questions about single arguments of it (the `ResumeArgs` ability), so the conversation panel knows
//! the pane's session without guessing from its folder. While a new session has no file yet, pi takes its report back.
//!
//! This module has no GPUI code: the question, the reading of the answer and the rules for what the panel does with it are
//! plain data. See `docs/design.md`, "Conversation panel".
// TEST:session_ask::tests (this file)
use crate::backend::Handle;
use crate::conversation;
use crate::session_files::Files;
use dogr_shell::commands::Terminals;
use dogr_shell::live::Terminal;
use dogr_shell::{CallOptions, Capability, Error, ResumeArgs};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long one question may take. The panel goes on with what it has when no answer comes.
const LIMIT: Duration = Duration::from_secs(5);

/// What the pane's backend knows of the session in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    /// No usable answer: the backend cannot tell, the call failed, or the reported session has no file here.
    Unknown,
    /// No agent in the pane has a session that could be opened again: a new session in which nothing was said yet, or an
    /// agent that does not report.
    Nothing,
    /// The session's file.
    File(PathBuf),
}

/// Whether a connection can be asked.
///
/// # Parameters
/// - `terminals`: the connection's terminal commands.
pub fn can_ask(terminals: &dyn Terminals) -> bool {
    terminals.info().supports(Capability::ResumeArgs)
}

/// Asks a pane's backend which session the pane shows. The call blocks, so it is made in the background.
///
/// # Parameters
/// - `handle`: the pane's connection.
/// - `terminal`: the pane, as its backend addresses it.
/// - `files`: where the pane's session files are.
pub fn ask(handle: &Handle, terminal: &Terminal, files: &Files) -> Told {
    let answer = handle.resume_args(
        terminal,
        &conversation::SESSION_ARGS,
        CallOptions::with_timeout(LIMIT),
    );
    told_of(answer, files)
}

/// Reads the backend's answer.
///
/// # Parameters
/// - `answer`: the answer.
/// - `files`: where the pane's session files are.
// TEST:session_ask::tests[an_answer_names_the_file_or_says_why_not]
fn told_of(answer: Result<Option<ResumeArgs>, Error>, files: &Files) -> Told {
    let args = match answer {
        Err(_) => return Told::Unknown,
        Ok(None) => return Told::Nothing,
        Ok(Some(args)) => args,
    };
    // The program is a name or a path. Another program's `--session` means something else.
    let program = Path::new(&args.program).file_name();
    if !program.is_some_and(|name| conversation::is_known(&name.to_string_lossy())) {
        return Told::Unknown;
    }
    files
        .reported(args.cwd.as_deref(), &args.values)
        .map_or(Told::Unknown, Told::File)
}

/// What the panel does after an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing: what is on show stays, also when the person chose it from the list.
    Stay,
    /// The backend cannot tell: open the folder's only session, or let the person choose.
    Guess,
    /// The pane has no session that is known: let the person choose, and open nothing by itself.
    List,
    /// The pane's session was left for a new one in which nothing was said yet.
    Fresh,
    /// Show this session.
    Show(PathBuf),
}

/// Turns the answers of one pane into steps. Only a change is a step, so a session the person chose from the list stays on
/// show until the agent goes to another one.
#[derive(Debug, Default)]
pub struct Follower {
    /// The last answer that counted; `None` before the first.
    told: Option<Told>,
    /// The last answer took the session away, and the next one has to confirm it.
    leaving: bool,
}

impl Follower {
    /// Takes an answer in.
    ///
    /// # Parameters
    /// - `now`: the answer.
    ///
    /// # Returns
    /// What to do.
    // TEST:session_ask::tests[only_a_change_is_a_step, a_failed_call_changes_nothing, a_lost_session_is_confirmed_first, a_silent_agent_gives_the_list]
    pub fn hear(&mut self, now: Told) -> Step {
        let step = match (&self.told, &now) {
            (None, Told::Unknown) => Step::Guess,
            // A call that failed says nothing about the session.
            (Some(_), Told::Unknown) => return Step::Stay,
            // An agent that ends takes its report back too, a moment before the window hears that it is gone. Its
            // conversation must stay readable then, so one such answer is not enough.
            (Some(Told::File(_)), Told::Nothing) if !self.leaving => {
                self.leaving = true;
                return Step::Stay;
            }
            (Some(Told::File(_)), Told::Nothing) => Step::Fresh,
            (None | Some(Told::Unknown), Told::Nothing) => Step::List,
            (Some(before), now) if before == now => Step::Stay,
            (_, Told::File(path)) => Step::Show(path.clone()),
            (Some(Told::Nothing), Told::Nothing) => Step::Stay,
        };
        self.told = Some(now);
        self.leaving = false;
        step
    }

    /// Notes that the pane is not asked any more (its agent ended, or its connection is gone), so that an answer from before
    /// does not confirm one from after.
    pub fn pause(&mut self) {
        self.leaving = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{Follower, Step, Told, told_of};
    use crate::session_files::Files;
    use dogr_shell::{Error, ErrorKind, ResumeArgs};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    /// The answer that names a session file.
    fn file(name: &str) -> Told {
        Told::File(PathBuf::from(name))
    }

    #[test]
    fn an_answer_names_the_file_or_says_why_not() {
        let home = std::env::temp_dir().join(format!("dogr-session-ask-{}", std::process::id()));
        let folder = home.join(".pi/agent/sessions/--work-app--");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("2026-12-22T10-00-00-000Z_made-up-id.jsonl");
        std::fs::write(&path, "").unwrap();
        let args = |program: &str, id: &str| ResumeArgs {
            program: program.to_owned(),
            cwd: Some("/work/app".to_owned()),
            values: BTreeMap::from([("--session".to_owned(), id.to_owned())]),
        };
        let files = Files::Here(home.clone());
        let told = |answer| told_of(answer, &files);
        assert_eq!(
            told(Ok(Some(args("pi", "made-up-id")))),
            Told::File(path.clone())
        );
        assert_eq!(
            told(Ok(Some(args("/opt/bin/pi", "made-up-id")))),
            Told::File(path)
        );
        // Another program, a session without a file, no report, and a failed call.
        assert_eq!(told(Ok(Some(args("other", "made-up-id")))), Told::Unknown);
        assert_eq!(told(Ok(Some(args("pi", "gone")))), Told::Unknown);
        assert_eq!(told(Ok(None)), Told::Nothing);
        let failed = Error::new(ErrorKind::Timeout, "no answer");
        assert_eq!(told(Err(failed)), Told::Unknown);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn only_a_change_is_a_step() {
        let mut follower = Follower::default();
        assert_eq!(follower.hear(file("a")), Step::Show("a".into()));
        // The person may have chosen another session meanwhile: the same answer does not take it away.
        assert_eq!(follower.hear(file("a")), Step::Stay);
        assert_eq!(follower.hear(file("b")), Step::Show("b".into()));
    }

    #[test]
    fn a_failed_call_changes_nothing() {
        let mut follower = Follower::default();
        assert_eq!(follower.hear(Told::Unknown), Step::Guess);
        assert_eq!(follower.hear(Told::Unknown), Step::Stay);
        assert_eq!(follower.hear(file("a")), Step::Show("a".into()));
        assert_eq!(follower.hear(Told::Unknown), Step::Stay);
        assert_eq!(follower.hear(file("a")), Step::Stay);
    }

    #[test]
    fn a_lost_session_is_confirmed_first() {
        let mut follower = Follower::default();
        follower.hear(file("a"));
        assert_eq!(follower.hear(Told::Nothing), Step::Stay);
        // It was only a moment between two reports.
        assert_eq!(follower.hear(file("a")), Step::Stay);
        assert_eq!(follower.hear(Told::Nothing), Step::Stay);
        // The agent ended: the answers after its next start do not count with the one before.
        follower.pause();
        assert_eq!(follower.hear(Told::Nothing), Step::Stay);
        assert_eq!(follower.hear(Told::Nothing), Step::Fresh);
        assert_eq!(follower.hear(Told::Nothing), Step::Stay);
        assert_eq!(follower.hear(file("b")), Step::Show("b".into()));
    }

    #[test]
    fn a_silent_agent_gives_the_list() {
        let mut follower = Follower::default();
        assert_eq!(follower.hear(Told::Nothing), Step::List);
        assert_eq!(follower.hear(Told::Nothing), Step::Stay);
        assert_eq!(follower.hear(file("a")), Step::Show("a".into()));
    }
}
