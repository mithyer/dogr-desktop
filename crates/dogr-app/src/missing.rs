//! Worktrees whose folder was deleted outside Dogr: the rules, as plain data.
//!
//! A linked worktree hangs inside the card of its main checkout because git says so (`GitFacts::is_worktree`). When someone
//! runs `git worktree remove` in a terminal, the folder is gone and git has nothing to say about it, so the space used to turn
//! into a first-level card (owner, 2026-12-17: it must not). Dogr now
//!
//! 1. remembers every linked worktree it has seen (`Store::set_worktree_memory`, written by [`memories`]);
//! 2. asks the machine, for a space that git no longer answers for, whether the remembered folder still exists
//!    ([`candidates`] says which, [`GoneBook`] keeps the answers and the rules of asking);
//! 3. draws a space whose folder is gone from what it remembered: still inside its main checkout's card, grey, and a click on
//!    it asks what to do (restore it from its branch, remove the card, or leave it).
//!
//! An unknown answer (the machine does not answer, the check fails) never greys a card: only a clear "it is not a folder" does.
//! This module touches neither the store nor the window; the wiring is in `ui/missing_area.rs`.
// TEST:missing::tests (this file)
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use dogr_hc::git::{GitFacts, askable};
use dogr_shell::Machine;

use crate::store::{Store, WorktreeMemory};
use crate::workspaces::{space_folder, worktree_memory_of};
use crate::world_view::WorkspaceView as _;

/// How long an answer of "the folder is there" or "it is gone" is trusted before the machine is asked again.
pub const LIFE: Duration = Duration::from_secs(10);

/// A space that may have lost its worktree folder, and the folder to look for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Candidate {
    /// The space id.
    pub space: String,
    /// The worktree's own folder as it was last seen (the top of the worktree), the one to check.
    pub top: String,
}

/// Whether a folder is the worktree's top or lies inside it.
///
/// # Parameters
/// - `folder`: the folder of the space.
/// - `top`: the worktree's top.
// TEST:missing::tests[a_folder_inside_the_worktree_counts_as_the_worktree]
fn inside(folder: &str, top: &str) -> bool {
    folder == top
        || folder
            .strip_prefix(top)
            .is_some_and(|rest| top.ends_with('/') || rest.starts_with('/'))
}

/// The spaces of a machine that may have lost their worktree folder: git does not answer for their folder, they were seen
/// as a linked worktree, and their folder is that worktree or inside it.
///
/// # Parameters
/// - `machine`: the machine.
/// - `key`: the machine's key in the store.
/// - `store`: what Dogr remembers.
/// - `git`: git's answers (what the cards use).
///
/// # Returns
/// The spaces to ask about, in the machine's order.
// TEST:missing::tests[only_a_remembered_worktree_without_a_git_answer_is_asked_about]
pub fn candidates(
    machine: &Machine,
    key: &str,
    store: &Store,
    git: &dyn Fn(&str) -> Option<GitFacts>,
) -> Vec<Candidate> {
    machine
        .workspaces
        .iter()
        .filter_map(|space| {
            let memory = store.worktree_memory(key, space.space_id())?;
            let folder = space_folder(space);
            (askable(&memory.top) && inside(&folder, &memory.top) && git(&folder).is_none()).then(
                || Candidate {
                    space: space.space_id().to_owned(),
                    top: memory.top.clone(),
                },
            )
        })
        .collect()
}

/// What to remember or forget about the worktrees of a machine from what git says now.
///
/// # Parameters
/// - `machine`: the machine.
/// - `git`: git's answers.
///
/// # Returns
/// For each space git answers for: `Some(memory)` when it is a linked worktree, `None` when it is a main checkout (so a
/// folder that stopped being a worktree is forgotten). A space git does not answer for is left out: its memory stays.
// TEST:missing::tests[a_git_answer_makes_or_clears_the_memory]
pub fn memories(
    machine: &Machine,
    git: &dyn Fn(&str) -> Option<GitFacts>,
) -> Vec<(String, Option<WorktreeMemory>)> {
    machine
        .workspaces
        .iter()
        .filter_map(|space| {
            let facts = git(&space_folder(space))?;
            Some((space.space_id().to_owned(), worktree_memory_of(&facts)))
        })
        .collect()
}

/// What is remembered about one space.
struct Entry {
    /// The folder that was checked; an answer for another folder says nothing.
    top: String,
    /// Whether the machine said the folder does not exist.
    gone: bool,
    /// When the answer (or the failed try) was recorded.
    at: Instant,
}

/// The answers of the last checks, by machine and space, and which machines are being asked now.
///
/// Like `GitBook` it never calls anything itself: the caller asks [`GoneBook::due`] what to check, [`GoneBook::begin`]s
/// the round, runs the checks on its own thread and hands the outcome to [`GoneBook::finish`]. All times are given in.
// TEST:missing::tests[a_fresh_answer_is_not_asked_again, one_round_runs_per_machine, a_failed_check_keeps_the_last_answer, a_space_that_is_no_candidate_is_forgotten]
#[derive(Default)]
pub struct GoneBook {
    /// The answers, keyed by machine key and space id.
    entries: HashMap<(String, String), Entry>,
    /// The machines with a round in progress.
    running: HashSet<String>,
}

impl GoneBook {
    /// An empty book.
    pub fn new() -> Self {
        Self::default()
    }

    /// Which candidates must be asked now: no answer yet, an answer for another folder, or one older than [`LIFE`].
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `candidates`: the spaces that may have lost their folder ([`candidates`]).
    /// - `now`: the current time.
    pub fn due(&self, machine: &str, candidates: &[Candidate], now: Instant) -> Vec<Candidate> {
        candidates
            .iter()
            .filter(|c| {
                self.entries
                    .get(&(machine.to_owned(), c.space.clone()))
                    .is_none_or(|e| e.top != c.top || now.saturating_duration_since(e.at) >= LIFE)
            })
            .cloned()
            .collect()
    }

    /// Takes the one round of a machine.
    ///
    /// # Returns
    /// `false` when a round of that machine already runs; otherwise `true`, and [`GoneBook::finish`] must follow.
    pub fn begin(&mut self, machine: &str) -> bool {
        self.running.insert(machine.to_owned())
    }

    /// Records the end of a round and frees the machine.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `answers`: for each candidate asked, whether its folder exists (`Some(true)`), does not (`Some(false)`), or the
    ///   machine could not tell (`None`: the last answer stays, and the next try is after [`LIFE`]).
    /// - `now`: the current time.
    pub fn finish(&mut self, machine: &str, answers: &[(Candidate, Option<bool>)], now: Instant) {
        self.running.remove(machine);
        for (candidate, exists) in answers {
            let slot = (machine.to_owned(), candidate.space.clone());
            // An unknown answer keeps what was known for the same folder; for another folder it knows nothing.
            let before = self
                .entries
                .get(&slot)
                .filter(|e| e.top == candidate.top)
                .is_some_and(|e| e.gone);
            self.entries.insert(
                slot,
                Entry {
                    top: candidate.top.clone(),
                    gone: exists.map_or(before, |exists| !exists),
                    at: now,
                },
            );
        }
    }

    /// Whether the machine said a space's worktree folder does not exist.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    pub fn is_gone(&self, machine: &str, space: &str) -> bool {
        self.entries
            .get(&(machine.to_owned(), space.to_owned()))
            .is_some_and(|e| e.gone)
    }

    /// Drops what is kept for spaces that are no candidates any more (their folder is back, or they are closed), so the
    /// book does not grow and a card whose folder came back stops being grey at once.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `keep`: the candidates now.
    pub fn retain(&mut self, machine: &str, keep: &[Candidate]) {
        let keep: HashSet<&str> = keep.iter().map(|c| c.space.as_str()).collect();
        self.entries
            .retain(|(m, s), _| m != machine || keep.contains(s.as_str()));
    }

    /// Forgets one space's answer, so the next round asks again at once (the folder was just restored).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    pub fn forget(&mut self, machine: &str, space: &str) {
        self.entries.remove(&(machine.to_owned(), space.to_owned()));
    }

    /// Forgets a machine completely (it was removed, or it went offline).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    pub fn forget_machine(&mut self, machine: &str) {
        self.entries.retain(|(m, _), _| m != machine);
        self.running.remove(machine);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_shell::{Pane, Tab, Workspace};

    fn memory(top: &str) -> WorktreeMemory {
        WorktreeMemory {
            top: top.to_owned(),
            git_dir: "/w/repo/.git/worktrees/fix".to_owned(),
            common_dir: "/w/repo/.git".to_owned(),
            branch: "fix-1".to_owned(),
            detached: false,
        }
    }

    fn facts(folder: &str, worktree: bool) -> GitFacts {
        GitFacts {
            folder: folder.to_owned(),
            top: if worktree { "/w/fix" } else { "/w/repo" }.to_owned(),
            branch: "main".to_owned(),
            detached: false,
            git_dir: if worktree {
                "/w/repo/.git/worktrees/fix"
            } else {
                "/w/repo/.git"
            }
            .to_owned(),
            common_dir: "/w/repo/.git".to_owned(),
        }
    }

    fn candidate(space: &str, top: &str) -> Candidate {
        Candidate {
            space: space.to_owned(),
            top: top.to_owned(),
        }
    }

    /// A machine with one space per `(id, folder)`.
    fn machine(spaces: &[(&str, &str)]) -> Machine {
        let spaces: Vec<Workspace> = spaces
            .iter()
            .map(|(id, folder)| {
                let pane: Pane = t::pane(
                    "here",
                    &format!("{id}-p"),
                    "pi",
                    dogr_hc::facts::AgentStatus::Idle,
                    folder,
                );
                let tab: Tab = t::tab(&format!("{id}-t"), vec![pane]);
                t::space(id, folder, vec![tab])
            })
            .collect();
        t::machine("here", spaces)
    }

    #[test]
    fn a_folder_inside_the_worktree_counts_as_the_worktree() {
        assert!(inside("/w/fix", "/w/fix"));
        assert!(inside("/w/fix/src/ui", "/w/fix"));
        // A folder that only starts with the same letters is another folder.
        assert!(!inside("/w/fix-2", "/w/fix"));
        assert!(!inside("/w", "/w/fix"));
        assert!(!inside("", "/w/fix"));
    }

    #[test]
    fn only_a_remembered_worktree_without_a_git_answer_is_asked_about() {
        let m = machine(&[
            ("repo", "/w/repo"),
            ("fix", "/w/fix"),
            ("other", "/w/other"),
        ]);
        let key = t::machine_key("here");
        let mut store = Store::empty(None);
        store.set_worktree_memory(&key, "fix", Some(memory("/w/fix")), 1);
        store.set_worktree_memory(&key, "repo", Some(memory("/w/gone-too")), 1);
        // Git answers for the main checkout only: `fix` is asked about; `repo` is remembered under another top, so its
        // folder is not that worktree; `other` was never a worktree.
        let git = |folder: &str| (folder == "/w/repo").then(|| facts(folder, false));
        assert_eq!(
            candidates(&m, &key, &store, &git),
            [candidate("fix", "/w/fix")]
        );
        // Once git answers for the folder it is not asked about.
        let all = |folder: &str| Some(facts(folder, true));
        assert!(candidates(&m, &key, &store, &all).is_empty());
    }

    #[test]
    fn a_git_answer_makes_or_clears_the_memory() {
        let m = machine(&[("repo", "/w/repo"), ("fix", "/w/fix"), ("lost", "/w/lost")]);
        let git = |folder: &str| match folder {
            "/w/repo" => Some(facts(folder, false)),
            "/w/fix" => Some(facts(folder, true)),
            _ => None,
        };
        let found = memories(&m, &git);
        assert_eq!(
            found.len(),
            2,
            "a space git does not answer for is left out"
        );
        assert_eq!(found[0], ("repo".to_owned(), None));
        assert_eq!(found[1].0, "fix");
        assert_eq!(found[1].1.as_ref().map(|w| w.top.as_str()), Some("/w/fix"));
    }

    #[test]
    fn a_fresh_answer_is_not_asked_again() {
        let mut book = GoneBook::new();
        let now = Instant::now();
        let c = candidate("fix", "/w/fix");
        assert_eq!(
            book.due("m", std::slice::from_ref(&c), now),
            std::slice::from_ref(&c)
        );
        assert!(book.begin("m"));
        book.finish("m", &[(c.clone(), Some(false))], now);
        assert!(book.is_gone("m", "fix"));
        assert!(
            book.due("m", std::slice::from_ref(&c), now + LIFE / 2)
                .is_empty()
        );
        assert_eq!(
            book.due("m", std::slice::from_ref(&c), now + LIFE),
            std::slice::from_ref(&c)
        );
        // The folder is another one now: the old answer says nothing about it.
        let moved = candidate("fix", "/w/fix2");
        assert_eq!(
            book.due("m", std::slice::from_ref(&moved), now),
            std::slice::from_ref(&moved)
        );
    }

    #[test]
    fn one_round_runs_per_machine() {
        let mut book = GoneBook::new();
        assert!(book.begin("m"));
        assert!(!book.begin("m"));
        assert!(book.begin("other"));
        book.finish("m", &[], Instant::now());
        assert!(book.begin("m"));
    }

    #[test]
    fn a_failed_check_keeps_the_last_answer() {
        let mut book = GoneBook::new();
        let now = Instant::now();
        let c = candidate("fix", "/w/fix");
        book.finish("m", &[(c.clone(), Some(false))], now);
        // The machine does not answer the next time: the card stays grey, and the next try waits for the life.
        book.finish("m", &[(c.clone(), None)], now + LIFE);
        assert!(book.is_gone("m", "fix"));
        assert!(
            book.due("m", std::slice::from_ref(&c), now + LIFE)
                .is_empty()
        );
        // With no answer ever, nothing is gone.
        let mut fresh = GoneBook::new();
        fresh.finish("m", &[(c, None)], now);
        assert!(!fresh.is_gone("m", "fix"));
        // The folder is back.
        let c2 = candidate("fix", "/w/fix");
        book.finish("m", &[(c2, Some(true))], now + LIFE * 2);
        assert!(!book.is_gone("m", "fix"));
    }

    #[test]
    fn a_space_that_is_no_candidate_is_forgotten() {
        let mut book = GoneBook::new();
        let now = Instant::now();
        let a = candidate("a", "/w/a");
        let b = candidate("b", "/w/b");
        book.finish(
            "m",
            &[(a.clone(), Some(false)), (b.clone(), Some(false))],
            now,
        );
        book.finish("n", &[(a.clone(), Some(false))], now);
        book.retain("m", std::slice::from_ref(&a));
        assert!(book.is_gone("m", "a") && !book.is_gone("m", "b"));
        assert!(book.is_gone("n", "a"), "another machine is not touched");
        book.forget("m", "a");
        assert!(!book.is_gone("m", "a"));
        book.forget_machine("n");
        assert!(!book.is_gone("n", "a"));
    }
}
