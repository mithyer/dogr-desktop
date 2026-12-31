//! Worktrees whose folder was deleted outside Dogr: the rules, as plain data.
//!
//! A linked worktree hangs inside the card of its main checkout because git says so (`GitFacts::is_worktree`). When someone
//! runs `git worktree remove` in a terminal, the folder is gone and git has nothing to say about it, so the space used to turn
//! into a first-level card (owner, 2026-12-17: it must not). Dogr now
//!
//! 1. remembers every linked worktree it has seen (`Store::set_worktree_memory`, written by [`memories`]);
//! 2. asks the machine, for a space that git no longer answers for, whether the remembered folder still exists,
//!    whether the remembered branch still exists in its `common_dir`, and where the main checkout lives (covering git
//!    submodules as well as `<main>/.git` repos) ([`candidates`] says which, [`GoneBook`] keeps the answers and the
//!    rules of asking);
//! 3. automatically cleans up empty ("No panes") missing worktree cards whose repository confirms there is no branch
//!    left to restore from (branch deleted or detached head, [`auto_cleanable`]), while never killing live panes or
//!    dropping cards on an unknown/offline check;
//! 4. draws remaining spaces whose folder is gone from what it remembered: still inside its main checkout's card,
//!    grey, and a click on it asks what to do (restore it from its branch, remove the card, or leave it).
//!
//! An unknown answer (the machine does not answer, the check fails) never greys or deletes a card: only a clear "it is
//! not a folder" greys it, and only a confirmed missing folder with a live `common_dir` and no branch left cleans an
//! empty card. This module touches neither the store nor the window; the wiring is in `ui/missing_area.rs`.
// TEST:missing::tests (this file)
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use dogr_hc::git::{GitFacts, askable};
use dogr_hc::worktree::MissingProbe;
use dogr_shell::Machine;

use crate::store::{Store, WorktreeMemory};
use crate::workspaces::{space_folder, worktree_memory_of};
use crate::world_view::WorkspaceView as _;

/// How long an answer of "the folder is there" or "it is gone" is trusted before the machine is asked again.
pub const LIFE: Duration = Duration::from_secs(10);

/// A space that may have lost its worktree folder, and what Dogr remembers of it to probe the machine.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Candidate {
    /// The space id.
    pub space: String,
    /// The worktree's own folder as it was last seen (the top of the worktree), the one to check.
    pub top: String,
    /// The repository's common git directory (checked for branch existence and submodule main checkout).
    pub common_dir: String,
    /// The remembered branch name, or empty when detached / unknown.
    pub branch: String,
    /// Whether the head was detached (no branch to restore from).
    pub detached: bool,
}

impl Candidate {
    /// The local branch name to check on the machine, or `None` when detached or empty.
    pub fn branch_to_check(&self) -> Option<&str> {
        (!self.detached && !self.branch.is_empty()).then_some(self.branch.as_str())
    }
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
                    common_dir: memory.common_dir.clone(),
                    branch: memory.branch.clone(),
                    detached: memory.detached,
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

/// What is remembered about one space from the latest probe.
struct Entry {
    /// The folder that was checked; an answer for another folder says nothing.
    top: String,
    /// The common git directory that was checked.
    common_dir: String,
    /// The branch that was checked.
    branch: String,
    /// Whether the head was detached.
    detached: bool,
    /// Whether the machine said the folder does not exist.
    gone: bool,
    /// Whether the machine confirmed `common_dir` still exists and is a valid git directory.
    repo_exists: bool,
    /// Whether `refs/heads/<branch>` still exists (`Some(true)`), is confirmed deleted (`Some(false)`), or is unknown
    /// / not applicable (`None`).
    branch_exists: Option<bool>,
    /// The main checkout working-tree folder resolved from `common_dir` on the machine (covers git submodules too).
    main_checkout: Option<String>,
    /// When the answer (or the failed try) was recorded.
    at: Instant,
}

impl Entry {
    /// Whether this cached answer describes the same candidate target (folder, repo, and branch).
    fn matches(&self, candidate: &Candidate) -> bool {
        self.top == candidate.top
            && self.common_dir == candidate.common_dir
            && self.branch == candidate.branch
            && self.detached == candidate.detached
    }
}

/// The answers of the last checks, by machine and space, and which machines are being asked now.
///
/// Like `GitBook` it never calls anything itself: the caller asks [`GoneBook::due`] what to check, [`GoneBook::begin`]s
/// the round, runs the checks on its own thread and hands the outcome to [`GoneBook::finish`]. All times are given in.
// TEST:missing::tests[a_fresh_answer_is_not_asked_again, one_round_runs_per_machine, a_failed_check_keeps_the_last_answer, a_space_that_is_no_candidate_is_forgotten, auto_clean_picks_only_empty_unrestorable_missing_worktrees, main_checkout_is_found_for_submodules_from_probe_or_live_space]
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

    /// Which candidates must be asked now: no answer yet, an answer for another target, or one older than [`LIFE`].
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
                    .is_none_or(|e| !e.matches(c) || now.saturating_duration_since(e.at) >= LIFE)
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
    /// - `answers`: for each candidate asked, the [`MissingProbe`] outcome (`Some(...)`) or `None` when the machine
    ///   could not tell (the last answer for the same target stays, and the next try is after [`LIFE`]).
    /// - `now`: the current time.
    pub fn finish(
        &mut self,
        machine: &str,
        answers: &[(Candidate, Option<MissingProbe>)],
        now: Instant,
    ) {
        self.running.remove(machine);
        for (candidate, probe) in answers {
            let slot = (machine.to_owned(), candidate.space.clone());
            let entry = match probe {
                Some(probe) => Entry {
                    top: candidate.top.clone(),
                    common_dir: candidate.common_dir.clone(),
                    branch: candidate.branch.clone(),
                    detached: candidate.detached,
                    gone: !probe.folder_exists,
                    repo_exists: probe.repo_exists,
                    branch_exists: probe.branch_exists,
                    main_checkout: probe.main_checkout.clone(),
                    at: now,
                },
                None => {
                    // An unknown answer keeps what was known for the same target; for another target it knows nothing.
                    let prev = self.entries.get(&slot).filter(|e| e.matches(candidate));
                    Entry {
                        top: candidate.top.clone(),
                        common_dir: candidate.common_dir.clone(),
                        branch: candidate.branch.clone(),
                        detached: candidate.detached,
                        gone: prev.is_some_and(|e| e.gone),
                        repo_exists: prev.is_some_and(|e| e.repo_exists),
                        branch_exists: prev.and_then(|e| e.branch_exists),
                        main_checkout: prev.and_then(|e| e.main_checkout.clone()),
                        at: now,
                    }
                }
            };
            self.entries.insert(slot, entry);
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

    /// Whether the machine confirmed that both the worktree folder and its git branch are gone (while the repository's
    /// `common_dir` is still intact).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    // TEST:missing::tests[auto_clean_picks_only_empty_unrestorable_missing_worktrees]
    pub fn is_branch_gone(&self, machine: &str, space: &str) -> bool {
        self.entries
            .get(&(machine.to_owned(), space.to_owned()))
            .is_some_and(|e| e.gone && e.repo_exists && e.branch_exists == Some(false))
    }

    /// Whether the machine confirmed that a space's worktree folder is gone and cannot be restored from a branch:
    /// `common_dir` is still a valid git directory (ruling out an unplugged disk), and either the remembered branch is
    /// confirmed deleted or the worktree had no branch (detached head / empty branch).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    // TEST:missing::tests[auto_clean_picks_only_empty_unrestorable_missing_worktrees]
    pub fn is_unrestorable(&self, machine: &str, space: &str) -> bool {
        self.entries
            .get(&(machine.to_owned(), space.to_owned()))
            .is_some_and(|e| {
                e.gone
                    && e.repo_exists
                    && (e.branch_exists == Some(false) || e.detached || e.branch.is_empty())
            })
    }

    /// The main checkout folder last reported by the machine for a missing worktree, if any (covers git submodules).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    // TEST:missing::tests[main_checkout_is_found_for_submodules_from_probe_or_live_space]
    pub fn main_checkout(&self, machine: &str, space: &str) -> Option<&str> {
        self.entries
            .get(&(machine.to_owned(), space.to_owned()))
            .and_then(|e| e.main_checkout.as_deref())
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

/// The empty ("No panes") missing worktree spaces of a machine that should be cleaned up automatically.
///
/// Only spaces with zero open panes (`tabs.is_empty()`), a matching worktree memory, and a confirmed un-restorable
/// probe ([`GoneBook::is_unrestorable`]) are returned. Spaces with live panes, spaces mid-restore, and spaces whose
/// repository could not be verified are never auto-cleaned.
///
/// # Parameters
/// - `machine`: the machine.
/// - `key`: the machine's key in the store.
/// - `store`: what Dogr remembers.
/// - `gone`: the latest probe answers.
/// - `restoring`: the space id currently running `git worktree add` on this machine, if any.
///
/// # Returns
/// The space ids to clean up, in the machine's order.
// TEST:missing::tests[auto_clean_picks_only_empty_unrestorable_missing_worktrees]
pub fn auto_cleanable(
    machine: &Machine,
    key: &str,
    store: &Store,
    gone: &GoneBook,
    restoring: Option<&str>,
) -> Vec<String> {
    machine
        .workspaces
        .iter()
        .filter(|space| space.tabs.is_empty())
        .filter(|space| restoring != Some(space.space_id()))
        .filter(|space| {
            let Some(memory) = store.worktree_memory(key, space.space_id()) else {
                return false;
            };
            let folder = space_folder(space);
            inside(&folder, &memory.top) && gone.is_unrestorable(key, space.space_id())
        })
        .map(|space| space.space_id().to_owned())
        .collect()
}

/// Resolves the main checkout folder for a missing worktree so `git worktree add` can restore it.
///
/// Checks, in order:
/// 1. `common_dir` ending in `/.git` (normal repositories);
/// 2. the main checkout reported by the machine's probe (handles git submodules via `core.worktree`);
/// 3. any live main-checkout space on the same machine sharing `common_dir` (handles git submodules immediately).
///
/// # Parameters
/// - `machine`: the machine, if present.
/// - `key`: the machine's key.
/// - `space`: the missing worktree's space id.
/// - `memory`: what Dogr remembers of the worktree.
/// - `gone`: the latest probe answers.
/// - `git`: git facts currently known for folders on the machine.
///
/// # Returns
/// The main checkout folder, or `None` when it is not known (for example a bare repository).
// TEST:missing::tests[main_checkout_is_found_for_submodules_from_probe_or_live_space]
pub fn resolve_main_checkout(
    machine: Option<&Machine>,
    key: &str,
    space: &str,
    memory: &WorktreeMemory,
    gone: &GoneBook,
    git: &dyn Fn(&str) -> Option<GitFacts>,
) -> Option<String> {
    if let Some(main) = crate::workspaces::remembered_facts(memory).main_checkout() {
        return Some(main);
    }
    if let Some(main) = gone.main_checkout(key, space) {
        return Some(main.to_owned());
    }
    let machine = machine?;
    machine.workspaces.iter().find_map(|other| {
        if other.space_id() == space {
            return None;
        }
        let facts = git(&space_folder(other))?;
        (!facts.is_worktree() && facts.common_dir == memory.common_dir).then_some(facts.top)
    })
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
            common_dir: "/w/repo/.git".to_owned(),
            branch: "fix-1".to_owned(),
            detached: false,
        }
    }

    fn probe_exists() -> MissingProbe {
        MissingProbe {
            folder_exists: true,
            repo_exists: false,
            branch_exists: None,
            main_checkout: None,
        }
    }

    fn probe_gone(
        repo_exists: bool,
        branch_exists: Option<bool>,
        main: Option<&str>,
    ) -> MissingProbe {
        MissingProbe {
            folder_exists: false,
            repo_exists,
            branch_exists,
            main_checkout: main.map(str::to_owned),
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
        book.finish(
            "m",
            &[(
                c.clone(),
                Some(probe_gone(true, Some(true), Some("/w/repo"))),
            )],
            now,
        );
        assert!(book.is_gone("m", "fix"));
        assert!(!book.is_branch_gone("m", "fix"));
        assert!(!book.is_unrestorable("m", "fix"));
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
        book.finish(
            "m",
            &[(
                c.clone(),
                Some(probe_gone(true, Some(false), Some("/w/repo"))),
            )],
            now,
        );
        // The machine does not answer the next time: the last answer stays, and the next try waits for the life.
        book.finish("m", &[(c.clone(), None)], now + LIFE);
        assert!(book.is_gone("m", "fix"));
        assert!(book.is_branch_gone("m", "fix"));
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
        book.finish("m", &[(c2, Some(probe_exists()))], now + LIFE * 2);
        assert!(!book.is_gone("m", "fix"));
        assert!(!book.is_branch_gone("m", "fix"));
    }

    #[test]
    fn a_space_that_is_no_candidate_is_forgotten() {
        let mut book = GoneBook::new();
        let now = Instant::now();
        let a = candidate("a", "/w/a");
        let b = candidate("b", "/w/b");
        let gone = probe_gone(true, Some(true), Some("/w/repo"));
        book.finish(
            "m",
            &[
                (a.clone(), Some(gone.clone())),
                (b.clone(), Some(gone.clone())),
            ],
            now,
        );
        book.finish("n", &[(a.clone(), Some(gone))], now);
        book.retain("m", std::slice::from_ref(&a));
        assert!(book.is_gone("m", "a") && !book.is_gone("m", "b"));
        assert!(book.is_gone("n", "a"), "another machine is not touched");
        book.forget("m", "a");
        assert!(!book.is_gone("m", "a"));
        book.forget_machine("n");
        assert!(!book.is_gone("n", "a"));
    }

    #[test]
    fn auto_clean_picks_only_empty_unrestorable_missing_worktrees() {
        let key = t::machine_key("here");
        let empty = |id: &str, folder: &str| t::space(id, folder, Vec::new());
        let with_pane = |id: &str, folder: &str| {
            let pane: Pane = t::pane(
                "here",
                &format!("{id}-p"),
                "pi",
                dogr_hc::facts::AgentStatus::Idle,
                folder,
            );
            t::space(id, folder, vec![t::tab(&format!("{id}-t"), vec![pane])])
        };
        let m = t::machine(
            "here",
            vec![
                empty("branch-gone", "/w/branch-gone"),
                empty("detached-gone", "/w/detached-gone"),
                empty("branch-alive", "/w/branch-alive"),
                with_pane("live-branch-gone", "/w/live-branch-gone"),
                empty("unplugged", "/w/unplugged"),
                empty("unknown-branch", "/w/unknown-branch"),
                empty("folder-back", "/w/folder-back"),
                empty("mid-restore", "/w/mid-restore"),
            ],
        );
        let mut store = Store::empty(None);
        let mut book = GoneBook::new();
        let now = Instant::now();
        let mut add = |id: &str, detached: bool, probe: MissingProbe| {
            let mut mem = memory(&format!("/w/{id}"));
            mem.detached = detached;
            if detached {
                mem.branch = "1a2b3c4".into();
            }
            let cand = Candidate {
                space: id.to_owned(),
                top: mem.top.clone(),
                common_dir: mem.common_dir.clone(),
                branch: mem.branch.clone(),
                detached,
            };
            store.set_worktree_memory(&key, id, Some(mem), 1);
            book.finish(&key, &[(cand, Some(probe))], now);
        };
        add(
            "branch-gone",
            false,
            probe_gone(true, Some(false), Some("/w/repo")),
        );
        add(
            "detached-gone",
            true,
            probe_gone(true, None, Some("/w/repo")),
        );
        add(
            "branch-alive",
            false,
            probe_gone(true, Some(true), Some("/w/repo")),
        );
        add(
            "live-branch-gone",
            false,
            probe_gone(true, Some(false), Some("/w/repo")),
        );
        // Unplugged disk: common_dir is missing too (`repo_exists == false`), so even detached stays safe.
        add("unplugged", true, probe_gone(false, None, None));
        // `git show-ref` errored (`branch_exists == None`) on a non-detached worktree: do not auto-clean.
        add(
            "unknown-branch",
            false,
            probe_gone(true, None, Some("/w/repo")),
        );
        add("folder-back", false, probe_exists());
        add(
            "mid-restore",
            false,
            probe_gone(true, Some(false), Some("/w/repo")),
        );

        assert_eq!(
            auto_cleanable(&m, &key, &store, &book, Some("mid-restore")),
            vec!["branch-gone".to_owned(), "detached-gone".to_owned()]
        );
        // Once the restore finishes (no longer restoring), `mid-restore` would also qualify if still empty & gone.
        assert_eq!(
            auto_cleanable(&m, &key, &store, &book, None),
            vec![
                "branch-gone".to_owned(),
                "detached-gone".to_owned(),
                "mid-restore".to_owned(),
            ]
        );
        // Live pane card is still marked branch-gone for the dialog, just never auto-cleaned while panes are open.
        assert!(book.is_branch_gone(&key, "live-branch-gone"));
    }

    #[test]
    fn main_checkout_is_found_for_submodules_from_probe_or_live_space() {
        let key = t::machine_key("here");
        let sub_common = "/super/.git/modules/sub";
        let sub_mem = WorktreeMemory {
            top: "/wt/sub-feat".into(),
            git_dir: "/super/.git/modules/sub/worktrees/sub-feat".into(),
            common_dir: sub_common.into(),
            branch: "feat/sub".into(),
            detached: false,
        };
        let empty_git = |_: &str| None;
        let mut book = GoneBook::new();
        // 1. Normal repo resolves straight from common_dir (`<main>/.git`).
        assert_eq!(
            resolve_main_checkout(None, &key, "fix", &memory("/w/fix"), &book, &empty_git)
                .as_deref(),
            Some("/w/repo")
        );
        // 2. Submodule with no probe and no live main space: unknown.
        assert_eq!(
            resolve_main_checkout(None, &key, "sub-wt", &sub_mem, &book, &empty_git),
            None
        );
        // 3. Submodule with live main space sharing common_dir: resolved even before probe finishes.
        let m = machine(&[("sub-main", "/super/sub"), ("sub-wt", "/wt/sub-feat")]);
        let live_git = |folder: &str| {
            (folder == "/super/sub").then(|| GitFacts {
                folder: "/super/sub".into(),
                top: "/super/sub".into(),
                branch: "main".into(),
                detached: false,
                git_dir: sub_common.into(),
                common_dir: sub_common.into(),
            })
        };
        assert_eq!(
            resolve_main_checkout(Some(&m), &key, "sub-wt", &sub_mem, &book, &live_git).as_deref(),
            Some("/super/sub")
        );
        // 4. Submodule resolved from probe even when the main space is NOT open on screen.
        let cand = Candidate {
            space: "sub-wt".into(),
            top: sub_mem.top.clone(),
            common_dir: sub_mem.common_dir.clone(),
            branch: sub_mem.branch.clone(),
            detached: false,
        };
        book.finish(
            &key,
            &[(cand, Some(probe_gone(true, Some(true), Some("/super/sub"))))],
            Instant::now(),
        );
        assert_eq!(
            resolve_main_checkout(None, &key, "sub-wt", &sub_mem, &book, &empty_git).as_deref(),
            Some("/super/sub")
        );
    }
}
