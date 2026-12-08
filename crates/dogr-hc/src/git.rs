//! Git facts about the folders of panes, read on the machine that owns them (`machine.exec`, no terminal).
//!
//! One call per machine per refresh runs a small POSIX script that takes every distinct folder as a separate argument
//! and prints one record per folder; [`parse_facts`] reads the records. [`GitBook`] keeps the answers for ten seconds
//! and lets only one refresh run per machine. A failed or timed-out call, a machine without git, a folder that is not
//! a repository and a Windows machine (no `sh`) all give the same thing: no facts, so no git line on a screen.
//!
//! Everything here only reads. Making a worktree is a separate action of the screen that asks for it.
// TEST:git::tests (this file), live[git_facts_come_from_the_machine_that_owns_the_folders] (crates/dogr-hc/tests/live.rs)
use crate::exec::{ExecResult, exec};
use anyhow::{Result, bail};
use dogr_shell::ScopedMachineId;
use dogr_shell::herdr::Connection;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long an answer is trusted before the folder is asked again.
pub const LIFE: Duration = Duration::from_secs(10);

/// How long one call may run on the machine (the whole batch, not one folder).
pub const CALL_LIMIT: Duration = Duration::from_secs(5);

/// The script that reads the facts. It is run as `sh -c <SCRIPT> dogr-git <folder>...`, so the folders arrive as
/// arguments (`"$@"`) and are never part of a shell line: a folder name cannot inject a command.
///
/// For each folder that is a work tree of a repository it prints one record of tab-separated lines:
/// `@@<TAB>folder`, `top`, `git`, `common`, and `branch` or `detached`. The git directory and the common directory are
/// made absolute and physical so that they can be compared: they differ in a linked worktree and are the same in a
/// main checkout. A folder that cannot be entered or is not a work tree prints nothing.
const SCRIPT: &str = r#"for d in "$@"; do
  (
    cd -- "$d" 2>/dev/null || exit 0
    info=$(git rev-parse --show-toplevel --absolute-git-dir --git-common-dir 2>/dev/null) || exit 0
    { IFS= read -r top; IFS= read -r gitdir; IFS= read -r common; } <<EOF
$info
EOF
    [ -n "$top" ] && [ -n "$gitdir" ] && [ -n "$common" ] || exit 0
    case $common in /*) ;; *) common=$PWD/$common ;; esac
    gitdir=$(cd -- "$gitdir" 2>/dev/null && pwd -P) || exit 0
    common=$(cd -- "$common" 2>/dev/null && pwd -P) || exit 0
    branch=$(git symbolic-ref --short -q HEAD 2>/dev/null)
    if [ -n "$branch" ]; then kind=branch; else kind=detached; branch=$(git rev-parse --short HEAD 2>/dev/null); fi
    printf '@@\t%s\ntop\t%s\ngit\t%s\ncommon\t%s\n%s\t%s\n' "$d" "$top" "$gitdir" "$common" "$kind" "$branch"
  )
done
exit 0"#;

/// What git says about one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitFacts {
    /// The folder as it was asked (a pane's folder), the key of the answer.
    pub folder: String,
    /// The top of the work tree the folder is in.
    pub top: String,
    /// The branch, or the short commit when the head is detached (or empty in a repository without a commit).
    pub branch: String,
    /// The head is not on a branch.
    pub detached: bool,
    /// The git directory of this work tree (inside the common directory for a linked worktree).
    pub git_dir: String,
    /// The common git directory, the one place a repository and all of its worktrees share.
    pub common_dir: String,
}

impl GitFacts {
    /// Whether the folder is in a linked worktree (made by `git worktree add`) and not in the main checkout.
    pub fn is_worktree(&self) -> bool {
        self.git_dir != self.common_dir
    }

    /// Whether another folder belongs to the same repository (main checkout or any worktree of it).
    ///
    /// # Parameters
    /// - `other`: the facts of the other folder.
    pub fn same_repository(&self, other: &GitFacts) -> bool {
        self.common_dir == other.common_dir
    }

    /// The folder of the main checkout when this is a linked worktree, derived from the common directory
    /// (`<main>/.git`); `None` for a main checkout and for a repository whose common directory is not named `.git`.
    pub fn main_checkout(&self) -> Option<String> {
        if !self.is_worktree() {
            return None;
        }
        self.common_dir
            .strip_suffix("/.git")
            .filter(|main| !main.is_empty())
            .map(str::to_owned)
    }

    /// The repository's name: the last part of the main checkout's folder. For a linked worktree that is the main
    /// checkout (not the worktree's own folder), so every worktree of one repository gives the same name.
    pub fn repository_name(&self) -> String {
        let folder = self.main_checkout().unwrap_or_else(|| self.top.clone());
        last_part(&folder).to_owned()
    }
}

/// The last part of a folder path (`/a/b/` gives `b`).
fn last_part(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// Whether a folder can be given to the script: it must be an absolute path and must not contain a line break (the
/// records are lines). Other folders are not asked and have no facts.
///
/// # Parameters
/// - `folder`: a pane's folder as the core reports it.
// TEST:git::tests[only_plain_absolute_folders_are_asked]
pub fn askable(folder: &str) -> bool {
    folder.starts_with('/') && !folder.contains(['\n', '\r'])
}

/// Reads the script's output.
///
/// A record starts at a line `@@<TAB>folder`; a record that lacks a part (the script was cut off by the time limit, or
/// a line was not understood) is dropped rather than guessed. Lines outside a record (a shell's own noise) are ignored.
///
/// # Parameters
/// - `output`: the script's standard output.
///
/// # Returns
/// The facts, in the order the script printed them.
// TEST:git::tests[a_main_checkout_and_a_worktree_are_read, a_cut_off_record_is_dropped, noise_outside_records_is_ignored, a_detached_head_is_marked]
pub fn parse_facts(output: &str) -> Vec<GitFacts> {
    let mut facts = Vec::new();
    // The record being read: (folder, top, branch, detached, git, common).
    let mut current: Option<Draft> = None;
    for line in output.lines() {
        let Some((key, value)) = line.split_once('\t') else {
            continue;
        };
        if key == "@@" {
            if let Some(done) = current.take().and_then(Draft::finish) {
                facts.push(done);
            }
            current = Some(Draft {
                folder: value.to_owned(),
                ..Draft::default()
            });
            continue;
        }
        let Some(draft) = current.as_mut() else {
            continue;
        };
        match key {
            "top" => draft.top = Some(value.to_owned()),
            "git" => draft.git_dir = Some(value.to_owned()),
            "common" => draft.common_dir = Some(value.to_owned()),
            "branch" => draft.branch = Some((value.to_owned(), false)),
            "detached" => draft.branch = Some((value.to_owned(), true)),
            _ => {}
        }
    }
    if let Some(done) = current.and_then(Draft::finish) {
        facts.push(done);
    }
    facts
}

/// A record while its lines are being read.
#[derive(Default)]
struct Draft {
    folder: String,
    top: Option<String>,
    git_dir: Option<String>,
    common_dir: Option<String>,
    /// The branch or short commit, and whether the head is detached.
    branch: Option<(String, bool)>,
}

impl Draft {
    /// The facts, when every part arrived.
    fn finish(self) -> Option<GitFacts> {
        let (branch, detached) = self.branch?;
        Some(GitFacts {
            folder: self.folder,
            top: self.top?,
            branch,
            detached,
            git_dir: self.git_dir?,
            common_dir: self.common_dir?,
        })
    }
}

/// The argument list that runs the script on the given folders.
///
/// # Parameters
/// - `folders`: the folders to ask about (callers pass only [`askable`] ones).
///
/// # Returns
/// `["sh", "-c", SCRIPT, "dogr-git", folder...]`; the fourth entry is the script's `$0`.
// TEST:git::tests[the_folders_are_arguments_not_part_of_the_script]
pub fn script_argv(folders: &[String]) -> Vec<String> {
    let mut argv = vec![
        "sh".to_owned(),
        "-c".to_owned(),
        SCRIPT.to_owned(),
        "dogr-git".to_owned(),
    ];
    argv.extend(folders.iter().cloned());
    argv
}

/// Reads the git facts of some folders of one machine, in one call.
///
/// # Parameters
/// - `connection`: the connection to herdr-core.
/// - `machine`: the machine that owns the folders.
/// - `folders`: the folders to ask about; those that are not [`askable`] are left out.
///
/// # Returns
/// The facts of the folders that are work trees of a repository; a folder that is not one simply has no entry. An
/// error means the whole call failed (unreachable machine, no `sh`, time ran out); the caller shows no git line then.
pub fn fetch(
    connection: &Connection,
    machine: &ScopedMachineId,
    folders: &[String],
) -> Result<Vec<GitFacts>> {
    let folders: Vec<String> = folders.iter().filter(|f| askable(f)).cloned().collect();
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    let result = exec(
        connection,
        machine,
        &script_argv(&folders),
        None,
        CALL_LIMIT,
    )?;
    facts_of(&result)
}

/// The facts in a finished call, or the reason there are none.
///
/// # Parameters
/// - `result`: how the script ended.
// TEST:git::tests[a_timeout_and_a_failed_script_are_errors]
pub fn facts_of(result: &ExecResult) -> Result<Vec<GitFacts>> {
    if result.timed_out {
        bail!("git facts: the call ran out of time");
    }
    if result.code != Some(0) {
        bail!("git facts: the script ended with {:?}", result.code);
    }
    Ok(parse_facts(&result.stdout_text()))
}

/// One linked or main work tree of a repository, from `git worktree list --porcelain`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// The folder of the work tree.
    pub path: String,
    /// The branch (without `refs/heads/`), when the head is on one.
    pub branch: Option<String>,
    /// The head is detached.
    pub detached: bool,
    /// This is the bare repository entry, which has no files to open.
    pub bare: bool,
    /// The folder is gone and `git worktree prune` would remove the entry.
    pub prunable: bool,
}

/// Reads `git worktree list --porcelain`: blocks of `key value` lines separated by an empty line.
///
/// # Parameters
/// - `output`: the standard output of the command.
///
/// # Returns
/// Every work tree, the main checkout first as git prints them.
// TEST:git::tests[the_worktree_list_is_read]
pub fn parse_worktrees(output: &str) -> Vec<Worktree> {
    let mut trees = Vec::new();
    for block in output.split("\n\n") {
        let mut tree = Worktree {
            path: String::new(),
            branch: None,
            detached: false,
            bare: false,
            prunable: false,
        };
        for line in block.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "worktree" => tree.path = value.to_owned(),
                "branch" => {
                    tree.branch = Some(
                        value
                            .strip_prefix("refs/heads/")
                            .unwrap_or(value)
                            .to_owned(),
                    )
                }
                "detached" => tree.detached = true,
                "bare" => tree.bare = true,
                "prunable" => tree.prunable = true,
                _ => {}
            }
        }
        if !tree.path.is_empty() {
            trees.push(tree);
        }
    }
    trees
}

/// Lists the work trees of the repository that holds a folder.
///
/// # Parameters
/// - `connection`: the connection to herdr-core.
/// - `machine`: the machine that owns the folder.
/// - `folder`: a folder inside the repository (an [`askable`] one).
///
/// # Returns
/// The work trees, or an error when the call failed or the folder is not in a repository.
pub fn list_worktrees(
    connection: &Connection,
    machine: &ScopedMachineId,
    folder: &str,
) -> Result<Vec<Worktree>> {
    if !askable(folder) {
        bail!("worktrees: the folder cannot be asked");
    }
    let argv: Vec<String> = ["git", "worktree", "list", "--porcelain"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let result = exec(connection, machine, &argv, Some(folder), CALL_LIMIT)?;
    if !result.success() {
        bail!("worktrees: git ended with {:?}", result.code);
    }
    Ok(parse_worktrees(&result.stdout_text()))
}

/// Reads the output of `git for-each-ref --format=%(refname:lstrip=2) refs/heads`: one branch name a line.
///
/// # Parameters
/// - `output`: the standard output of the command.
///
/// # Returns
/// The local branch names, in git's order, without empty lines.
// TEST:git::tests[the_branch_list_is_read]
pub fn parse_branches(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Lists the local branches of the repository that holds a folder.
///
/// # Parameters
/// - `connection`: the connection to herdr-core.
/// - `machine`: the machine that owns the folder.
/// - `folder`: a folder inside the repository (an [`askable`] one).
///
/// # Returns
/// The branch names, or an error when the call failed or the folder is not in a repository.
pub fn list_branches(
    connection: &Connection,
    machine: &ScopedMachineId,
    folder: &str,
) -> Result<Vec<String>> {
    if !askable(folder) {
        bail!("branches: the folder cannot be asked");
    }
    let argv: Vec<String> = [
        "git",
        "for-each-ref",
        "--format=%(refname:lstrip=2)",
        "refs/heads",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let result = exec(connection, machine, &argv, Some(folder), CALL_LIMIT)?;
    if !result.success() {
        bail!("branches: git ended with {:?}", result.code);
    }
    Ok(parse_branches(&result.stdout_text()))
}

/// What is remembered about one folder of one machine.
struct Entry {
    /// The facts; `None` when the folder is not a repository, or the call failed.
    facts: Option<GitFacts>,
    /// When the answer (or the failed try) was recorded.
    at: Instant,
}

/// The answers of the last refreshes, by machine and folder, and which machines are being refreshed now.
///
/// It never calls anything itself: the caller asks [`GitBook::due`] what to fetch, [`GitBook::begin`]s the refresh,
/// runs [`fetch`] on its own thread and hands the outcome to [`GitBook::finish`]. All times are given in, so the rules
/// are tested without waiting.
// TEST:git::tests[a_fresh_answer_is_not_asked_again, one_refresh_runs_per_machine, a_failed_call_leaves_no_facts_and_waits_for_the_life, a_folder_that_is_not_a_repository_is_remembered_too, forgetting_drops_what_is_gone]
#[derive(Default)]
pub struct GitBook {
    /// The answers, keyed by machine name (empty for this computer) and folder.
    entries: HashMap<(String, String), Entry>,
    /// The machines with a refresh in progress.
    running: HashSet<String>,
}

impl GitBook {
    /// An empty book.
    pub fn new() -> Self {
        Self::default()
    }

    /// Which of the folders must be asked now: those that are askable, not asked before, or older than [`LIFE`].
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    /// - `folders`: the folders on screen (duplicates are fine).
    /// - `now`: the current time.
    ///
    /// # Returns
    /// The distinct folders to fetch, in the order given.
    pub fn due(&self, machine: &str, folders: &[String], now: Instant) -> Vec<String> {
        let mut seen = HashSet::new();
        folders
            .iter()
            .filter(|f| askable(f) && seen.insert(f.as_str()))
            .filter(|f| {
                self.entries
                    .get(&(machine.to_owned(), (*f).clone()))
                    .is_none_or(|e| now.saturating_duration_since(e.at) >= LIFE)
            })
            .cloned()
            .collect()
    }

    /// Takes the one refresh slot of a machine.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    ///
    /// # Returns
    /// `false` when a refresh of that machine is already running (the caller does nothing); `true` otherwise, and the
    /// caller must call [`GitBook::finish`] when its call ends, whatever the outcome.
    pub fn begin(&mut self, machine: &str) -> bool {
        self.running.insert(machine.to_owned())
    }

    /// Records the end of a refresh and frees the machine's slot.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    /// - `asked`: the folders that were fetched.
    /// - `outcome`: the facts the call returned, or `None` when the call failed; the failure shows no git line and the
    ///   same folders are tried again after [`LIFE`].
    /// - `now`: the current time.
    pub fn finish(
        &mut self,
        machine: &str,
        asked: &[String],
        outcome: Option<Vec<GitFacts>>,
        now: Instant,
    ) {
        self.running.remove(machine);
        let mut found: HashMap<String, GitFacts> = outcome
            .unwrap_or_default()
            .into_iter()
            .map(|f| (f.folder.clone(), f))
            .collect();
        for folder in asked {
            self.entries.insert(
                (machine.to_owned(), folder.clone()),
                Entry {
                    facts: found.remove(folder),
                    at: now,
                },
            );
        }
    }

    /// The facts of a folder, if it is a repository and the answer is known.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    /// - `folder`: the folder as a pane reports it.
    pub fn get(&self, machine: &str, folder: &str) -> Option<&GitFacts> {
        self.entries
            .get(&(machine.to_owned(), folder.to_owned()))
            .and_then(|e| e.facts.as_ref())
    }

    /// Whether the folder has been asked and answered (the answer may be "not a repository"). A folder that was never
    /// asked, or whose call failed, is not answered, so "no facts" can be told from "not known yet".
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    /// - `folder`: the folder as a pane reports it.
    // TEST:git::tests[an_answer_is_told_from_not_knowing_yet]
    pub fn answered(&self, machine: &str, folder: &str) -> bool {
        self.entries
            .contains_key(&(machine.to_owned(), folder.to_owned()))
    }

    /// Drops what is kept for folders of a machine that are no longer on screen, so the book does not grow.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    /// - `keep`: the folders that are still shown.
    pub fn retain(&mut self, machine: &str, keep: &[String]) {
        let keep: HashSet<&str> = keep.iter().map(String::as_str).collect();
        self.entries
            .retain(|(m, f), _| m != machine || keep.contains(f.as_str()));
    }

    /// Forgets a machine completely (it was removed, or it went offline).
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    pub fn forget_machine(&mut self, machine: &str) {
        self.entries.retain(|(m, _), _| m != machine);
        self.running.remove(machine);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ExecResult, GitBook, GitFacts, LIFE, askable, facts_of, parse_branches, parse_facts,
        parse_worktrees, script_argv,
    };
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// One record as the script prints it.
    fn record(folder: &str, top: &str, git: &str, common: &str, head: &str) -> String {
        format!("@@\t{folder}\ntop\t{top}\ngit\t{git}\ncommon\t{common}\n{head}\n")
    }

    #[test]
    fn a_main_checkout_and_a_worktree_are_read() {
        let output = [
            record(
                "/p/app/src",
                "/p/app",
                "/p/app/.git",
                "/p/app/.git",
                "branch\tmain",
            ),
            record(
                "/p/app-fix",
                "/p/app-fix",
                "/p/app/.git/worktrees/app-fix",
                "/p/app/.git",
                "branch\tfix/login",
            ),
        ]
        .concat();
        let facts = parse_facts(&output);
        assert_eq!(facts.len(), 2);
        let main = &facts[0];
        assert_eq!(main.folder, "/p/app/src");
        assert_eq!(main.branch, "main");
        assert!(!main.detached && !main.is_worktree());
        assert_eq!(main.repository_name(), "app");
        assert_eq!(main.main_checkout(), None);
        let tree = &facts[1];
        assert!(tree.is_worktree() && tree.same_repository(main));
        assert_eq!(tree.main_checkout().as_deref(), Some("/p/app"));
        // The worktree's own folder is `app-fix`, but the repository is still `app`.
        assert_eq!(tree.repository_name(), "app");
    }

    #[test]
    fn a_detached_head_is_marked() {
        let output = record(
            "/p/a",
            "/p/a",
            "/p/a/.git",
            "/p/a/.git",
            "detached\t1a2b3c4",
        );
        let facts = parse_facts(&output);
        assert_eq!(facts[0].branch, "1a2b3c4");
        assert!(facts[0].detached);
    }

    #[test]
    fn a_cut_off_record_is_dropped() {
        // The time limit ended the script in the middle of the second record.
        let output = format!(
            "{}@@\t/p/b\ntop\t/p/b\n",
            record("/p/a", "/p/a", "/p/a/.git", "/p/a/.git", "branch\tmain")
        );
        let facts = parse_facts(&output);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].folder, "/p/a");
        assert!(parse_facts("").is_empty());
    }

    #[test]
    fn noise_outside_records_is_ignored() {
        // A shell that prints a banner, a line without a tab, and an unknown key inside a record.
        let output = format!(
            "Welcome\nlast login: today\n{}future\tvalue\nnot a pair\n",
            record("/p/a", "/p/a", "/p/a/.git", "/p/a/.git", "branch\tmain")
        );
        let facts = parse_facts(&output);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].branch, "main");
    }

    #[test]
    fn only_plain_absolute_folders_are_asked() {
        assert!(askable("/Users/ray/project"));
        assert!(!askable("project"));
        assert!(!askable("~/project"));
        assert!(!askable(""));
        assert!(!askable("/tmp/a\nb"));
        assert!(!askable("C:\\Users\\ray"));
    }

    #[test]
    fn the_folders_are_arguments_not_part_of_the_script() {
        let folders = vec![
            "/tmp/a b".to_owned(),
            "/tmp/$(touch x)".to_owned(),
            "/tmp/-rf".to_owned(),
        ];
        let argv = script_argv(&folders);
        assert_eq!(&argv[..2], ["sh", "-c"]);
        assert_eq!(argv[3], "dogr-git");
        assert_eq!(&argv[4..], folders.as_slice());
        // The script text does not contain any of the folders.
        assert!(!argv[2].contains("touch x"));
    }

    #[test]
    fn a_timeout_and_a_failed_script_are_errors() {
        let ok = ExecResult {
            code: Some(0),
            stdout: b"".to_vec(),
            ..Default::default()
        };
        assert!(facts_of(&ok).unwrap().is_empty());
        let late = ExecResult {
            code: None,
            timed_out: true,
            ..Default::default()
        };
        assert!(facts_of(&late).is_err());
        let failed = ExecResult {
            code: Some(127),
            ..Default::default()
        };
        assert!(facts_of(&failed).is_err());
    }

    #[test]
    fn the_branch_list_is_read() {
        assert_eq!(
            parse_branches("main\nfeat/login\n\n  release \n"),
            vec!["main", "feat/login", "release"]
        );
        assert!(parse_branches("").is_empty());
    }

    #[test]
    fn the_worktree_list_is_read() {
        let output = "worktree /p/app\nHEAD aaaa\nbranch refs/heads/main\n\n\
                      worktree /p/app-fix\nHEAD bbbb\nbranch refs/heads/fix/login\n\n\
                      worktree /p/app-old\nHEAD cccc\ndetached\nprunable gitdir file points to non-existent location\n\n\
                      worktree /p/bare.git\nbare\n";
        let trees = parse_worktrees(output);
        assert_eq!(trees.len(), 4);
        assert_eq!(trees[0].path, "/p/app");
        assert_eq!(trees[0].branch.as_deref(), Some("main"));
        assert_eq!(trees[1].branch.as_deref(), Some("fix/login"));
        assert!(trees[2].detached && trees[2].prunable && trees[2].branch.is_none());
        assert!(trees[3].bare);
        assert!(parse_worktrees("").is_empty());
    }

    /// The facts of a folder, as the book stores them.
    fn facts(folder: &str) -> GitFacts {
        GitFacts {
            folder: folder.to_owned(),
            top: folder.to_owned(),
            branch: "main".to_owned(),
            detached: false,
            git_dir: format!("{folder}/.git"),
            common_dir: format!("{folder}/.git"),
        }
    }

    /// Folder names as owned strings.
    fn folders(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_fresh_answer_is_not_asked_again() {
        let t0 = Instant::now();
        let mut book = GitBook::new();
        let asked = folders(&["/a", "/b", "/a", "relative"]);
        // Duplicates and folders that cannot be asked are left out.
        assert_eq!(book.due("m", &asked, t0), folders(&["/a", "/b"]));
        assert!(book.begin("m"));
        book.finish("m", &folders(&["/a", "/b"]), Some(vec![facts("/a")]), t0);
        assert!(
            book.due("m", &asked, t0 + Duration::from_secs(9))
                .is_empty()
        );
        assert_eq!(book.due("m", &asked, t0 + LIFE), folders(&["/a", "/b"]));
        // Another machine has its own answers.
        assert_eq!(book.due("other", &folders(&["/a"]), t0), folders(&["/a"]));
        assert_eq!(book.get("m", "/a").map(|f| f.branch.as_str()), Some("main"));
        assert_eq!(book.get("other", "/a"), None);
    }

    #[test]
    fn one_refresh_runs_per_machine() {
        let t0 = Instant::now();
        let mut book = GitBook::new();
        assert!(book.begin("m"));
        assert!(
            !book.begin("m"),
            "a second refresh of the same machine must wait"
        );
        assert!(book.begin("n"), "another machine is independent");
        book.finish("m", &[], Some(Vec::new()), t0);
        assert!(book.begin("m"), "the slot is free again after finish");
    }

    #[test]
    fn a_failed_call_leaves_no_facts_and_waits_for_the_life() {
        let t0 = Instant::now();
        let mut book = GitBook::new();
        book.begin("m");
        book.finish("m", &folders(&["/a"]), Some(vec![facts("/a")]), t0);
        assert!(book.get("m", "/a").is_some());
        // The next refresh fails: the old line goes away, and nothing is asked again before the life is over.
        book.begin("m");
        book.finish("m", &folders(&["/a"]), None, t0 + LIFE);
        assert!(book.get("m", "/a").is_none());
        assert!(
            book.due("m", &folders(&["/a"]), t0 + LIFE + Duration::from_secs(1))
                .is_empty()
        );
        assert_eq!(
            book.due("m", &folders(&["/a"]), t0 + LIFE * 2),
            folders(&["/a"])
        );
    }

    #[test]
    fn a_folder_that_is_not_a_repository_is_remembered_too() {
        let t0 = Instant::now();
        let mut book = GitBook::new();
        book.begin("m");
        // The script printed nothing for `/plain`: the answer is "no facts", and it is not asked every second.
        book.finish("m", &folders(&["/plain"]), Some(Vec::new()), t0);
        assert!(book.get("m", "/plain").is_none());
        assert!(
            book.due("m", &folders(&["/plain"]), t0 + Duration::from_secs(1))
                .is_empty()
        );
    }

    #[test]
    fn an_answer_is_told_from_not_knowing_yet() {
        let t0 = Instant::now();
        let mut book = GitBook::new();
        assert!(!book.answered("m", "/plain"));
        book.begin("m");
        book.finish("m", &folders(&["/plain"]), Some(Vec::new()), t0);
        // "Not a repository" is an answer; another folder and another machine were not asked.
        assert!(book.answered("m", "/plain"));
        assert!(!book.answered("m", "/other"));
        assert!(!book.answered("n", "/plain"));
    }

    #[test]
    fn forgetting_drops_what_is_gone() {
        let t0 = Instant::now();
        let mut book = GitBook::new();
        book.begin("m");
        book.finish(
            "m",
            &folders(&["/a", "/b"]),
            Some(vec![facts("/a"), facts("/b")]),
            t0,
        );
        book.begin("n");
        book.finish("n", &folders(&["/a"]), Some(vec![facts("/a")]), t0);
        book.retain("m", &folders(&["/a"]));
        assert!(book.get("m", "/a").is_some());
        assert!(book.get("m", "/b").is_none());
        assert!(
            book.get("n", "/a").is_some(),
            "another machine is not touched"
        );
        book.forget_machine("n");
        assert!(book.get("n", "/a").is_none());
        // A machine that is forgotten while a refresh runs can be refreshed again.
        book.begin("n");
        book.forget_machine("n");
        assert!(book.begin("n"));
    }

    /// Runs `git` in a folder with no user or system configuration; panics when it fails.
    fn git(home: &Path, folder: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(folder)
            .env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed in {folder:?}");
    }

    /// The script, run by plain `sh` on real repositories: a main checkout (asked from a subfolder), a linked worktree,
    /// a detached head, a repository without a commit, a folder that is not a repository, one that does not exist, and
    /// folder names that would be dangerous in a shell line. Skipped when `git` or `sh` is missing.
    #[test]
    fn the_script_reads_real_repositories() {
        if !Command::new("git")
            .arg("--version")
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
            || !Path::new("/bin/sh").exists()
        {
            eprintln!("skipped: no git or no sh");
            return;
        }
        // `canonicalize`: on macOS /tmp is a link, and git prints the real folder.
        let base = std::env::temp_dir().join(format!("dogr-git-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let name = |n: &str| base.join(n);
        let app = name("my app $(touch pwned)");
        std::fs::create_dir_all(app.join("src")).unwrap();
        git(&base, &app, &["init", "-q", "-b", "main"]);
        git(&base, &app, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let wt = name("app-fix");
        git(
            &base,
            &app,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "fix/login",
                wt.to_str().unwrap(),
            ],
        );
        let det = name("det");
        std::fs::create_dir_all(&det).unwrap();
        git(&base, &det, &["init", "-q", "-b", "main"]);
        git(&base, &det, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&base, &det, &["checkout", "-q", "--detach"]);
        let unborn = name("unborn");
        std::fs::create_dir_all(&unborn).unwrap();
        git(&base, &unborn, &["init", "-q", "-b", "trunk"]);
        let plain = name("plain");
        std::fs::create_dir_all(&plain).unwrap();

        let ask = |p: &Path| p.to_str().unwrap().to_owned();
        let folders = vec![
            ask(&app.join("src")),
            ask(&wt),
            ask(&det),
            ask(&unborn),
            ask(&plain),
            ask(&name("missing")),
        ];
        let argv = script_argv(&folders);
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .env("HOME", &base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .expect("run the script");
        assert!(out.status.success());
        let facts = parse_facts(&String::from_utf8_lossy(&out.stdout));
        let by = |f: &Path| facts.iter().find(|x| x.folder == ask(f)).cloned();

        let main = by(&app.join("src")).expect("the main checkout, asked from a subfolder");
        assert_eq!(main.branch, "main");
        assert_eq!(main.top, ask(&app));
        assert!(!main.is_worktree());
        assert_eq!(main.repository_name(), "my app $(touch pwned)");
        let tree = by(&wt).expect("the linked worktree");
        assert_eq!(tree.branch, "fix/login");
        assert!(tree.is_worktree() && tree.same_repository(&main));
        assert_eq!(tree.main_checkout(), Some(ask(&app)));
        assert_eq!(tree.repository_name(), "my app $(touch pwned)");
        let head = by(&det).expect("the detached head");
        assert!(head.detached && head.branch.len() >= 7, "{head:?}");
        let empty = by(&unborn).expect("a repository without a commit still has a branch");
        assert_eq!(empty.branch, "trunk");
        assert!(by(&plain).is_none() && by(&name("missing")).is_none());
        assert_eq!(facts.len(), 4);
        assert!(
            !app.join("pwned").exists() && !base.join("pwned").exists(),
            "a folder name ran as a command"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
