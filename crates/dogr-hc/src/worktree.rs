//! Making a git worktree on a machine (`git worktree add`), the one write the app does to a repository.
//!
//! The rules follow Collie (`bridge/worktree-add.ts`, `worktree-folder.ts`, `worktree-branch.ts`, `worktree-base.ts`) so
//! that a worktree made here and one made on the phone look the same: the folder is `<parent>/<slug of the branch>`,
//! the default parent is `~/.dogr/worktrees/<name of the repository folder>` (Dogr's own place since 2026-12-04; herdr-app
//! and Collie use `~/.herdr/worktrees`), and a branch that is created is never tracked. Names are checked here first
//! (a refusal costs no call), then the machine runs one fixed script that gets its values as arguments, never pasted
//! into the text.
//!
//! There are two ways to make one, and the person chooses ([`Source`]): a new branch started from a base
//! (`git worktree add -b <branch> <folder> <base>`), or a branch that exists already
//! (`git worktree add <folder> <branch>`). Mixing them up is refused, never guessed: a new branch whose name is taken
//! says [`AddError::BranchExists`], and an existing branch that is gone says [`AddError::BranchMissing`]. [`branch_state`]
//! lets the screen tell which branches are free before the button is pressed.
//!
//! A parent folder that is typed and does not exist is refused ([`AddError::ParentMissing`]) so the screen can ask the person
//! whether to make it; the same call with `create_parent` set makes it (every step, `mkdir -p`), after checking that it
//! would not lie inside the repository, so nothing is made that would be refused anyway.
//!
//! Closing a space never removes the folder, and nothing here deletes anything.
// TEST:worktree::tests (this file), live[a_worktree_is_added_on_the_machine_that_owns_the_repository] (crates/dogr-hc/tests/live.rs)
use crate::exec::{ExecResult, exec};
use crate::git::{CALL_LIMIT, Worktree, askable, list_worktrees};
use anyhow::{Result, bail};
use dogr_shell::ScopedMachineId;
use dogr_shell::commands::Terminals;
use std::time::Duration;

/// How long the add may run (a big repository needs time to check out its files).
const ADD_LIMIT: Duration = Duration::from_secs(60);

/// The longest folder text a machine's file system takes.
const PARENT_MAX: usize = 4096;

/// The longest branch or base name accepted.
const REF_MAX: usize = 200;

/// The folder, as typed with `~` for the machine's home, that holds the worktree folders of every repository when the
/// parent field is left empty. The script ([`SCRIPT`]) spells the same place as `$HOME/.dogr/worktrees`; a test keeps
/// the two together. The create page shows it ([`default_parent`]).
// TEST:worktree::tests[the_default_parent_is_shown_as_the_script_makes_it]
pub const DEFAULT_PARENTS: &str = "~/.dogr/worktrees";

/// The folder a worktree goes into when the parent field is left empty: [`DEFAULT_PARENTS`] and the name of the
/// repository's folder, as the create page shows it.
///
/// # Parameters
/// - `top`: the main checkout of the repository.
///
/// # Returns
/// `~/.dogr/worktrees/<name of the repository folder>`; only the first part when the folder has no name.
// TEST:worktree::tests[the_default_parent_is_shown_as_the_script_makes_it]
pub fn default_parent(top: &str) -> String {
    let name = crate::facts::folder_name(top);
    if name.is_empty() {
        DEFAULT_PARENTS.to_owned()
    } else {
        format!("{DEFAULT_PARENTS}/{name}")
    }
}

/// The first line of the answer: the folder the worktree has (or would have), as the machine spells it.
const FOLDER_MARK: &str = "dogr-worktree:";

/// Where the branch of a new worktree comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source<'a> {
    /// A new branch, started from this commit or branch (empty: the repository's current commit).
    New(&'a str),
    /// A branch that exists already, checked out as it is.
    Existing,
}

/// What the typed branch name means for the repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchState {
    /// No such branch: a new one will be made (from the base).
    New,
    /// The branch exists and no work tree has it: the worktree will use it as it is.
    Existing,
    /// The branch exists and a work tree has it checked out (the text is that folder): git refuses a second one.
    InUse(String),
}

/// What the typed branch name means, from the repository's local branches and work trees.
///
/// # Parameters
/// - `name`: the branch name as typed (trimmed).
/// - `branches`: the local branch names ([`crate::git::list_branches`]).
/// - `trees`: the repository's work trees, the main checkout included.
///
/// # Returns
/// [`BranchState::New`] for a name that is not a branch (or is empty), [`BranchState::InUse`] when a work tree has it
/// checked out, else [`BranchState::Existing`].
// TEST:worktree::tests[a_typed_branch_is_new_existing_or_in_use]
pub fn branch_state(name: &str, branches: &[String], trees: &[Worktree]) -> BranchState {
    if name.is_empty() || !branches.iter().any(|b| b == name) {
        return BranchState::New;
    }
    match trees
        .iter()
        .find(|t| !t.prunable && t.branch.as_deref() == Some(name))
    {
        Some(tree) => BranchState::InUse(tree.path.clone()),
        None => BranchState::Existing,
    }
}

/// Why a worktree was not made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddError {
    /// The branch name is not one git takes (or is "@").
    Branch,
    /// The base is not a name git takes.
    Base,
    /// The parent folder text is not acceptable (a `..` step after a normal step, `~name/...`, a control character,
    /// too long).
    Parent,
    /// The branch name has no letter or digit to make a folder name from.
    NoFolderName,
    /// The folder is not a git repository on that machine.
    NotRepository,
    /// The parent folder does not exist there (and was not to be made: ask the person, then call again with
    /// `create_parent`).
    ParentMissing,
    /// The parent folder was to be made (or is the default place) and the machine could not make it (the text is the
    /// machine's own sentence, for example "Permission denied").
    ParentNotMade(String),
    /// The folder would be inside the repository itself.
    InsideRepository,
    /// The folder exists already (the text is its path).
    TargetExists(String),
    /// A new branch was asked for, but a branch of that name exists (use it as an existing branch, or pick a name).
    BranchExists,
    /// An existing branch was asked for, but there is no branch of that name any more.
    BranchMissing,
    /// Git refused; the text is git's own sentence.
    Git(String),
    /// The call failed or ran out of time: the worktree may or may not exist (the text says what went wrong).
    Unknown(String),
}

/// Whether a text is a name git accepts for a branch or a base (the checks of Collie's `isValidWorktreeBranch` and
/// `isValidBaseRef`, which are git's `check-ref-format` rules in the strictest form).
///
/// # Parameters
/// - `name`: the text typed.
///
/// # Returns
/// `true` when git would take it as a ref name.
// TEST:worktree::tests[ref_names_follow_git]
pub fn ref_ok(name: &str) -> bool {
    if name.is_empty() || name == "@" || name.len() > REF_MAX {
        return false;
    }
    if name.starts_with(['-', '/']) || name.ends_with(['/', '.']) || name.ends_with(".lock") {
        return false;
    }
    if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if ["..", "@{", "\\", "~", "^", ":", "?", "*", "[", "//"]
        .iter()
        .any(|bad| name.contains(bad))
    {
        return false;
    }
    // A step of the name that starts with a dot or ends with `.lock` is refused by git as well.
    name.split('/')
        .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

/// Whether a parent folder text is acceptable. It is not checked against the machine's disk here.
///
/// Three spellings are taken: with `~` for the machine's home, absolute, and relative to the repository's main checkout
/// (`../trees` is a folder beside the repository). A relative text may start with `.` and `..` steps (they say where
/// it starts from); after the first normal step no `..` is taken, in any spelling, so a text cannot climb back out of a
/// folder it just went into. Whether the result lies inside the repository is the script's check ([`SCRIPT`], exit 15).
///
/// # Parameters
/// - `parent`: the text typed; empty means "the default place" and is accepted.
///
/// # Returns
/// `true` for an empty text, `~`, `~/...`, an absolute path and a relative path, without a control character and
/// without a `..` step where it is not allowed. `~name/...` is refused (it would be a relative folder with an odd name).
// TEST:worktree::tests[parent_rules]
pub fn parent_ok(parent: &str) -> bool {
    if parent.is_empty() {
        return true;
    }
    if parent.len() > PARENT_MAX || parent.chars().any(char::is_control) {
        return false;
    }
    let rest = if parent == "~" {
        ""
    } else if let Some(rest) = parent.strip_prefix("~/") {
        rest
    } else if parent.starts_with('/') {
        parent
    } else if parent.starts_with('~') {
        return false;
    } else {
        // A relative text: the leading `.` and `..` steps only choose where it starts, the steps after them are checked.
        // A text of such steps alone (`../..`) has no step left to check.
        let first_normal = parent
            .split('/')
            .position(|step| step != "." && step != "..")
            .unwrap_or(usize::MAX);
        return !parent
            .split('/')
            .skip(first_normal)
            .any(|step| step == "..");
    };
    !rest.split('/').any(|step| step == "..")
}

/// The folder name made of a branch name: lower case, every run of characters that are not a letter or digit becomes
/// one `-`, and no `-` at either end (`Feat/Login Page` is `feat-login-page`).
///
/// # Parameters
/// - `branch`: the branch name.
///
/// # Returns
/// The slug; empty when the name has no ASCII letter or digit.
// TEST:worktree::tests[slugs_make_folder_names]
pub fn slug(branch: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in branch.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

/// The script the machine runs. Arguments: `$1` the main checkout, `$2` the branch, `$3` the folder name, `$4` the
/// base (empty: the repository's current commit; used only by `new`), `$5` the parent folder (empty: the default
/// place; `~/...` from the home, `/...` as it is, anything else relative to `$1`, the main checkout), `$6` the way: `new` (make the branch) or `existing` (check the branch out as it is), `$7` `1` when a typed
/// parent folder that does not exist may be made (else it is refused with 13).
///
/// The exit code says which check failed, so the app can show its own sentence in the person's language:
/// 11 not a repository, 12 no folder name, 13 the typed parent is missing (and `$7` is not `1`), 14 the folder exists,
/// 15 the folder would be in the repository, 16 git refused (its sentence is on the error output), 17 `existing` but
/// no such branch, 18 `new` but the branch exists, 19 the parent folder could not be made (`mkdir`'s sentence is on the
/// error output). The line `dogr-worktree:<folder>` is printed before git runs; the folder is spelled with every
/// link resolved, as `git worktree list` prints it.
///
/// A parent that is to be made is checked against the repository first: the script walks up to the nearest folder that
/// exists, resolves its links, puts the missing steps back and refuses (15) when the result lies inside the
/// repository, so a refused request leaves no new folder behind.
const SCRIPT: &str = r#"top=$1; branch=$2; slug=$3; base=$4; parent=$5; mode=$6; create=$7
[ -d "$top" ] && git -C "$top" rev-parse --git-dir >/dev/null 2>&1 || exit 11
[ -n "$slug" ] || exit 12
real_top=$(cd "$top" && pwd -P)
if [ -z "$parent" ]; then
  dir=$HOME/.dogr/worktrees/$(basename "$top")
  mkdir -p "$dir" || exit 19
else
  case "$parent" in
    "~") dir=$HOME ;;
    "~/"*) dir=$HOME/${parent#"~/"} ;;
    /*) dir=$parent ;;
    *) dir=$top/$parent ;;
  esac
  if [ ! -d "$dir" ]; then
    [ "$create" = 1 ] || exit 13
    near=$dir; rest=
    while [ ! -d "$near" ]; do rest=/$(basename "$near")$rest; near=$(dirname "$near"); done
    wanted=$(cd "$near" && pwd -P)$rest
    case "$wanted/" in "$real_top"/*) exit 15 ;; esac
    mkdir -p "$dir" || exit 19
  fi
fi
dir=$(cd "$dir" && pwd -P) || exit 13
case "$dir/" in "$real_top"/*) exit 15 ;; esac
target=$dir/$slug
printf 'dogr-worktree:%s\n' "$target"
[ -e "$target" ] && exit 14
if git -C "$top" show-ref --verify --quiet "refs/heads/$branch"; then have=1; else have=0; fi
if [ "$mode" = existing ]; then
  [ "$have" = 1 ] || exit 17
  git -C "$top" worktree add --quiet -- "$target" "$branch" || exit 16
else
  [ "$have" = 0 ] || exit 18
  git -C "$top" worktree add --quiet --no-track -b "$branch" -- "$target" ${base:+"$base"} || exit 16
fi
"#;

/// The argument list that runs [`SCRIPT`].
///
/// # Parameters
/// - `top`: the main checkout of the repository.
/// - `branch`: the branch (new, or the existing one).
/// - `slug`: the folder name ([`slug`]).
/// - `from`: where the branch comes from; a new branch's base is empty for the current commit.
/// - `parent`: the parent folder; empty for the default place.
/// - `create_parent`: whether a typed parent folder that does not exist may be made.
///
/// # Returns
/// The argument list for `machine.exec`.
// TEST:worktree::tests[a_missing_parent_is_made_only_when_asked]
pub fn script_argv(
    top: &str,
    branch: &str,
    slug: &str,
    from: Source<'_>,
    parent: &str,
    create_parent: bool,
) -> Vec<String> {
    let (base, mode) = match from {
        Source::New(base) => (base, "new"),
        Source::Existing => ("", "existing"),
    };
    [
        "sh",
        "-c",
        SCRIPT,
        "dogr-worktree",
        top,
        branch,
        slug,
        base,
        parent,
        mode,
        if create_parent { "1" } else { "" },
    ]
    .map(String::from)
    .to_vec()
}

/// Reads how the script ended.
///
/// # Parameters
/// - `result`: what the machine returned.
///
/// # Returns
/// The new worktree's folder, or the reason it was not made.
// TEST:worktree::tests[every_exit_code_has_its_error]
pub fn read_outcome(result: &ExecResult) -> Result<String, AddError> {
    let folder = result
        .stdout
        .lines()
        .find_map(|l| l.strip_prefix(FOLDER_MARK))
        .unwrap_or_default()
        .to_owned();
    if result.timed_out {
        return Err(AddError::Unknown(
            "the machine did not answer in time".into(),
        ));
    }
    match result.code {
        Some(0) if !folder.is_empty() => Ok(folder),
        Some(11) => Err(AddError::NotRepository),
        Some(12) => Err(AddError::NoFolderName),
        Some(13) => Err(AddError::ParentMissing),
        Some(19) => Err(AddError::ParentNotMade(result.stderr.trim().to_owned())),
        Some(14) => Err(AddError::TargetExists(folder)),
        Some(15) => Err(AddError::InsideRepository),
        Some(16) => Err(AddError::Git(result.stderr.trim().to_owned())),
        Some(17) => Err(AddError::BranchMissing),
        Some(18) => Err(AddError::BranchExists),
        other => Err(AddError::Unknown(format!(
            "unexpected end of the script (exit {})",
            other.map_or_else(|| "none".into(), |c| c.to_string())
        ))),
    }
}

/// Makes a worktree on the machine that owns the repository: `git worktree add --no-track -b <branch> <folder>
/// [<base>]` for [`Source::New`], `git worktree add <folder> <branch>` for [`Source::Existing`].
///
/// A retry after a lost answer is safe: when the folder exists and git lists it with this branch, the earlier try had
/// finished and the folder is returned as a success.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine that owns the repository.
/// - `top`: the main checkout of the repository (never a worktree folder).
/// - `branch`: the branch's name (to make, or the existing one to use).
/// - `from`: a new branch with its base (empty: the repository's current commit), or an existing branch.
/// - `parent`: the parent folder; empty for `~/.dogr/worktrees/<repository folder name>` ([`default_parent`]); a
///   relative text starts at `top` (`../trees` is beside the repository).
/// - `create_parent`: whether a typed parent folder that does not exist may be made. `false` refuses it with
///   [`AddError::ParentMissing`] (the screen then asks the person); `true` makes it first.
///
/// # Returns
/// The worktree's folder as the machine spells it, or why it was not made.
// TEST:worktree::tests[a_missing_parent_is_made_only_when_asked], live[a_worktree_is_added_on_the_machine_that_owns_the_repository]
pub fn add(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    top: &str,
    branch: &str,
    from: Source<'_>,
    parent: &str,
    create_parent: bool,
) -> Result<String, AddError> {
    if !ref_ok(branch) {
        return Err(AddError::Branch);
    }
    if matches!(from, Source::New(base) if !base.is_empty() && !ref_ok(base)) {
        return Err(AddError::Base);
    }
    if !parent_ok(parent) {
        return Err(AddError::Parent);
    }
    let name = slug(branch);
    if name.is_empty() {
        return Err(AddError::NoFolderName);
    }
    let argv = script_argv(top, branch, &name, from, parent, create_parent);
    let result = exec(terminals, machine, &argv, None, ADD_LIMIT)
        .map_err(|e| AddError::Unknown(format!("{e:#}")))?;
    match read_outcome(&result) {
        Err(AddError::TargetExists(folder)) => {
            // The folder is there: our own earlier try may have finished before its answer was lost.
            let ours = list_worktrees(terminals, machine, top).is_ok_and(|trees| {
                trees
                    .iter()
                    .any(|t| t.path == folder && t.branch.as_deref() == Some(branch))
            });
            if ours {
                Ok(folder)
            } else {
                Err(AddError::TargetExists(folder))
            }
        }
        other => other,
    }
}

/// The script that makes a worktree whose folder was deleted outside Dogr again, from its branch. Arguments: `$1` the main
/// checkout, `$2` the branch, `$3` the folder the worktree had.
///
/// Exit codes are those of [`SCRIPT`] that can happen here: 11 not a repository, 14 the folder exists (it is there
/// again; nothing is touched), 16 git refused (its sentence is on the error output), 17 no such branch (it was deleted
/// too), 19 the parent folder could not be made. The line `dogr-worktree:<folder>` is printed before anything changes.
///
/// Git still lists a worktree whose folder was deleted by hand (as "prunable"), and with it holds the branch, so a plain
/// `add` would be refused. The script first drops the registration of this one folder with `git worktree remove` (the
/// folder does not exist, so no file is touched, and git refuses a locked one). It does not `prune`: that would drop the
/// registrations of every other missing worktree too, including one on a disk that is only unplugged, and it does not
/// use `add -f`, which would also let a second work tree take a branch that a living one has checked out. If the
/// registration cannot be dropped, `add` is refused by git and its sentence is shown.
const RESTORE_SCRIPT: &str = r#"top=$1; branch=$2; target=$3
[ -d "$top" ] && git -C "$top" rev-parse --git-dir >/dev/null 2>&1 || exit 11
printf 'dogr-worktree:%s\n' "$target"
[ -e "$target" ] && exit 14
git -C "$top" show-ref --verify --quiet "refs/heads/$branch" || exit 17
git -C "$top" worktree remove -- "$target" >/dev/null 2>&1
mkdir -p -- "$(dirname -- "$target")" || exit 19
git -C "$top" worktree add --quiet -- "$target" "$branch" || exit 16
"#;

/// The argument list that runs [`RESTORE_SCRIPT`].
///
/// # Parameters
/// - `top`: the main checkout of the repository.
/// - `branch`: the branch the worktree had.
/// - `folder`: the folder the worktree had.
///
/// # Returns
/// The argument list for `machine.exec`.
// TEST:worktree::tests[a_deleted_worktree_is_made_again_from_its_branch]
pub fn restore_argv(top: &str, branch: &str, folder: &str) -> Vec<String> {
    [
        "sh",
        "-c",
        RESTORE_SCRIPT,
        "dogr-worktree-restore",
        top,
        branch,
        folder,
    ]
    .map(String::from)
    .to_vec()
}

/// Makes a worktree again whose folder was deleted outside Dogr (`git worktree add <folder> <branch>`, after dropping the
/// stale registration of that folder). Nothing is forced and no file of the person is touched: the folder does not exist
/// when it runs, and when it does exist the call stops with [`AddError::TargetExists`].
///
/// A retry after a lost answer is safe: when the folder exists and git lists it with this branch, the earlier try had
/// finished and the folder is returned as a success.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine that owns the repository.
/// - `top`: the main checkout of the repository (never a worktree folder).
/// - `branch`: the branch the worktree had.
/// - `folder`: the folder the worktree had (an absolute path).
///
/// # Returns
/// The worktree's folder as the machine spells it, or why it was not made again ([`AddError::BranchMissing`] when the
/// branch was deleted too, [`AddError::Git`] with git's sentence when it refused, for example a branch that another
/// work tree has checked out).
// TEST:worktree::tests[a_deleted_worktree_is_made_again_from_its_branch, a_restore_is_refused_when_the_branch_is_gone_or_taken]
pub fn restore(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    top: &str,
    branch: &str,
    folder: &str,
) -> Result<String, AddError> {
    if !ref_ok(branch) {
        return Err(AddError::Branch);
    }
    if !crate::git::askable(top) {
        return Err(AddError::NotRepository);
    }
    if !crate::git::askable(folder) {
        return Err(AddError::Parent);
    }
    let result = exec(
        terminals,
        machine,
        &restore_argv(top, branch, folder),
        None,
        ADD_LIMIT,
    )
    .map_err(|e| AddError::Unknown(format!("{e:#}")))?;
    match read_outcome(&result) {
        Err(AddError::TargetExists(found)) => {
            // The folder is there: our own earlier try may have finished before its answer was lost.
            let ours = list_worktrees(terminals, machine, top).is_ok_and(|trees| {
                trees
                    .iter()
                    .any(|t| t.path == found && t.branch.as_deref() == Some(branch))
            });
            if ours {
                Ok(found)
            } else {
                Err(AddError::TargetExists(found))
            }
        }
        other => other,
    }
}

/// What a machine reported when probed about a remembered linked worktree whose folder may have been deleted
/// outside Dogr.
// TEST:worktree::tests[missing_probe_checks_folder_branch_and_submodule_main, read_missing_probe_handles_errors_and_partial_output]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingProbe {
    /// Whether the remembered worktree folder still exists as a directory.
    pub folder_exists: bool,
    /// Whether the remembered `common_dir` still exists and is a valid git directory.
    ///
    /// Only when `true` can Dogr trust a missing branch or auto-clean a detached-HEAD empty card (an unplugged disk
    /// hides both the worktree and `common_dir`, leaving `repo_exists` false).
    pub repo_exists: bool,
    /// Whether `refs/heads/<branch>` exists in `common_dir`: `Some(true)` if present, `Some(false)` if confirmed
    /// absent, or `None` when no branch was checked, `repo_exists` is `false`, or `git show-ref` errored.
    pub branch_exists: Option<bool>,
    /// The main checkout working-tree folder resolved from `common_dir` when known (handles both normal `<main>/.git`
    /// repositories and git submodules whose `common_dir` lives under `.git/modules/...`).
    pub main_checkout: Option<String>,
}

/// Checks a remembered worktree folder in one shell call: whether the folder still exists, and when it does not,
/// whether the repository's `common_dir` is still a valid git directory, whether `refs/heads/<branch>` still exists,
/// and where the main checkout working tree lives (including for git submodules via `core.worktree`).
///
/// Every value arrives as a positional argument (`$1`, `$2`, `$3`), never interpolated into the script text.
const PROBE_MISSING_SCRIPT: &str = r#"top=$1; common=$2; branch=$3
if [ -d "$top" ]; then
  printf 'folder\t1\n'
  exit 0
fi
printf 'folder\t0\n'
[ -n "$common" ] && [ -d "$common" ] && git --git-dir "$common" rev-parse --git-dir >/dev/null 2>&1 || exit 0
printf 'repo\t1\n'
if [ -n "$branch" ]; then
  git --git-dir "$common" show-ref --verify --quiet "refs/heads/$branch"
  rc=$?
  if [ "$rc" -eq 0 ]; then
    printf 'branch\t1\n'
  elif [ "$rc" -eq 1 ]; then
    printf 'branch\t0\n'
  fi
fi
main=''
case "$common" in
  */.git)
    cand=${common%/.git}
    [ -n "$cand" ] && [ -d "$cand" ] && main=$cand
    ;;
esac
if [ -z "$main" ]; then
  cand=$(git -C "$common" rev-parse --show-toplevel 2>/dev/null)
  [ -n "$cand" ] && [ -d "$cand" ] && main=$cand
fi
[ -n "$main" ] && printf 'main\t%s\n' "$main"
exit 0
"#;

/// The argument list that runs [`PROBE_MISSING_SCRIPT`].
///
/// # Parameters
/// - `folder`: the remembered worktree top folder (must be [`askable`]).
/// - `common_dir`: the remembered repository common git directory (empty string if not [`askable`]).
/// - `branch`: the remembered local branch name, or `None` for detached HEAD / invalid ref.
///
/// # Returns
/// The argument list for `machine.exec`.
// TEST:worktree::tests[missing_probe_checks_folder_branch_and_submodule_main]
pub fn probe_missing_argv(folder: &str, common_dir: &str, branch: Option<&str>) -> Vec<String> {
    let common = if askable(common_dir) { common_dir } else { "" };
    let branch = branch.filter(|b| ref_ok(b)).unwrap_or("");
    [
        "sh",
        "-c",
        PROBE_MISSING_SCRIPT,
        "dogr-worktree-probe",
        folder,
        common,
        branch,
    ]
    .map(String::from)
    .to_vec()
}

/// Parses the output of [`PROBE_MISSING_SCRIPT`].
///
/// # Parameters
/// - `result`: what `machine.exec` returned.
///
/// # Returns
/// The parsed [`MissingProbe`], or an error when the call failed, timed out, or did not emit the `folder` marker.
// TEST:worktree::tests[read_missing_probe_handles_errors_and_partial_output]
pub fn read_missing_probe(result: &ExecResult) -> Result<MissingProbe> {
    if result.timed_out {
        bail!("worktree probe: timed out");
    }
    if !result.success() {
        bail!("worktree probe: ended with {:?}", result.code);
    }
    let mut folder_exists = None;
    let mut repo_exists = false;
    let mut branch_exists = None;
    let mut main_checkout = None;
    for line in result.stdout.lines() {
        let Some((key, value)) = line.split_once('\t') else {
            continue;
        };
        match key {
            "folder" => match value {
                "1" => folder_exists = Some(true),
                "0" => folder_exists = Some(false),
                _ => {}
            },
            "repo" if value == "1" => repo_exists = true,
            "branch" => match value {
                "1" => branch_exists = Some(true),
                "0" => branch_exists = Some(false),
                _ => {}
            },
            "main" if askable(value) => main_checkout = Some(value.to_owned()),
            _ => {}
        }
    }
    let Some(folder_exists) = folder_exists else {
        bail!("worktree probe: missing folder line");
    };
    Ok(MissingProbe {
        folder_exists,
        repo_exists: !folder_exists && repo_exists,
        branch_exists: if !folder_exists && repo_exists {
            branch_exists
        } else {
            None
        },
        main_checkout: if !folder_exists && repo_exists {
            main_checkout
        } else {
            None
        },
    })
}

/// Probes a machine for a remembered worktree whose folder git no longer answers for: whether the folder still
/// exists, and if not, whether its repository's `common_dir` is intact, whether its branch still exists, and where
/// its main checkout lives (including git submodules).
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine that owns the worktree.
/// - `folder`: the remembered worktree top folder (must be [`askable`]).
/// - `common_dir`: the remembered repository common git directory.
/// - `branch`: the remembered local branch name, or `None` when detached.
///
/// # Returns
/// The [`MissingProbe`], or an error when the folder is not askable or the machine did not answer cleanly.
// TEST:worktree::tests[missing_probe_checks_folder_branch_and_submodule_main]
pub fn probe_missing(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    folder: &str,
    common_dir: &str,
    branch: Option<&str>,
) -> Result<MissingProbe> {
    if !askable(folder) {
        bail!("worktree probe: folder cannot be checked");
    }
    let argv = probe_missing_argv(folder, common_dir, branch);
    read_missing_probe(&exec(terminals, machine, &argv, None, CALL_LIMIT)?)
}

/// The longest `git worktree remove` may run (a large work tree is deleted file by file).
const REMOVE_LIMIT: Duration = Duration::from_secs(120);

/// Why a worktree was not removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveError {
    /// The folder is not a linked worktree of its repository: it is the main checkout, or git does not list it.
    NotWorktree,
    /// Git refused (changed or untracked files, a lock, a submodule); the text is git's own sentence.
    Git(String),
    /// The call failed or ran out of time: the worktree may or may not be gone (the text says what went wrong).
    Unknown(String),
}

/// The argument list of `git worktree remove` for one folder. There is no `--force`: git refuses a work tree that has
/// changed or untracked files, or is locked, and that refusal is what protects the person's work.
///
/// # Parameters
/// - `folder`: the worktree's folder (the top of the work tree).
///
/// # Returns
/// The argument list for `machine.exec`; the folder comes after `--`, so it is never read as an option.
// TEST:worktree::tests[a_clean_worktree_is_removed_and_a_changed_one_is_refused]
pub fn remove_argv(folder: &str) -> Vec<String> {
    ["git", "worktree", "remove", "--", folder]
        .map(String::from)
        .to_vec()
}

/// Finds the folder `git worktree remove` has to run in: the main checkout, which git lists first. The call runs there
/// and not inside the folder that goes away, so the machine's own working folder never disappears under it.
///
/// # Parameters
/// - `trees`: `git worktree list` of the repository, the main checkout first.
/// - `folder`: the worktree to remove.
///
/// # Returns
/// The main checkout's folder, or [`RemoveError::NotWorktree`] when `folder` is the main checkout itself or is not in
/// the list (a text the machine spells differently is never guessed).
// TEST:worktree::tests[the_main_checkout_is_never_removed]
pub fn main_checkout<'a>(trees: &'a [Worktree], folder: &str) -> Result<&'a str, RemoveError> {
    let main = trees.first().ok_or(RemoveError::NotWorktree)?;
    let listed = trees.iter().skip(1).any(|t| t.path == folder);
    if main.path == folder || !listed {
        return Err(RemoveError::NotWorktree);
    }
    Ok(main.path.as_str())
}

/// Reads how `git worktree remove` ended.
///
/// # Parameters
/// - `result`: what the machine returned.
///
/// # Returns
/// `Ok` when git removed the worktree, else why not.
// TEST:worktree::tests[a_clean_worktree_is_removed_and_a_changed_one_is_refused]
pub fn read_remove(result: &ExecResult) -> Result<(), RemoveError> {
    if result.timed_out {
        return Err(RemoveError::Unknown(
            "the machine did not answer in time".into(),
        ));
    }
    match result.code {
        Some(0) => Ok(()),
        Some(_) => Err(RemoveError::Git(result.stderr.trim().to_owned())),
        None => Err(RemoveError::Unknown(
            "git ended without an exit status".into(),
        )),
    }
}

/// Removes a worktree on the machine that owns the repository: `git worktree remove -- <folder>`, run in the main
/// checkout. The branch stays (git never deletes it). Nothing is forced: a worktree with changes is refused.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine that owns the repository.
/// - `folder`: the worktree's folder (the top of its work tree, as `git rev-parse --show-toplevel` tells it).
///
/// # Returns
/// `Ok` when the worktree is gone, or why it is not.
// TEST:worktree::tests[a_clean_worktree_is_removed_and_a_changed_one_is_refused, the_main_checkout_is_never_removed]
pub fn remove(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    folder: &str,
) -> Result<(), RemoveError> {
    let trees = list_worktrees(terminals, machine, folder)
        .map_err(|e| RemoveError::Unknown(format!("{e:#}")))?;
    let main = main_checkout(&trees, folder)?;
    let result = exec(
        terminals,
        machine,
        &remove_argv(folder),
        Some(main),
        REMOVE_LIMIT,
    )
    .map_err(|e| RemoveError::Unknown(format!("{e:#}")))?;
    read_remove(&result)
}

#[cfg(all(test, unix))]
mod tests {
    use super::{
        AddError, BranchState, DEFAULT_PARENTS, MissingProbe, RemoveError, SCRIPT, Source,
        branch_state, default_parent, main_checkout, parent_ok, probe_missing_argv,
        read_missing_probe, read_outcome, read_remove, ref_ok, remove_argv, restore_argv,
        script_argv, slug,
    };
    use crate::exec::ExecResult;
    use crate::git::Worktree;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A scratch area with a fake home and a repository, removed when dropped.
    struct Area {
        /// The folder everything lives in, with every link resolved (macOS `/tmp` is a link).
        base: PathBuf,
    }

    impl Area {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let base = std::env::temp_dir().join(format!(
                "dogr-worktree-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("home")).unwrap();
            let base = base.canonicalize().unwrap();
            let area = Self { base };
            std::fs::create_dir_all(area.repo()).unwrap();
            area.git(&["init", "-q", "-b", "main"]);
            area.git(&["commit", "-q", "--allow-empty", "-m", "one"]);
            area.git(&["branch", "release"]);
            area
        }

        /// The commit a branch of the repository points at.
        fn head_of(&self, branch: &str) -> String {
            self.rev(&self.repo(), branch)
        }

        /// The commit a work tree folder has checked out.
        fn head_in(&self, folder: &str) -> String {
            self.rev(Path::new(folder), "HEAD")
        }

        /// `git rev-parse <name>` in a folder.
        fn rev(&self, folder: &Path, name: &str) -> String {
            let out = Command::new("git")
                .args(["-C", folder.to_str().unwrap(), "rev-parse", name])
                .env("HOME", self.home())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        }

        fn home(&self) -> PathBuf {
            self.base.join("home")
        }

        fn repo(&self) -> PathBuf {
            self.base.join("app")
        }

        /// Runs `git` in the repository with no user or system configuration.
        fn git(&self, args: &[&str]) {
            let status = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(self.repo())
                .env("HOME", self.home())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }

        /// Makes a new branch the way the script does (from `base`, empty for the current commit). A parent that is
        /// missing is refused.
        fn add(
            &self,
            branch: &str,
            base: &str,
            parent: &str,
        ) -> (ExecResult, Result<String, AddError>) {
            self.run(branch, Source::New(base), parent, false)
        }

        /// The same, with a missing parent folder made on the way.
        fn add_making(&self, branch: &str, parent: &str) -> (ExecResult, Result<String, AddError>) {
            self.run(branch, Source::New(""), parent, true)
        }

        /// Checks an existing branch out the way the script does.
        fn add_existing(&self, branch: &str) -> (ExecResult, Result<String, AddError>) {
            self.run(branch, Source::Existing, "", false)
        }

        /// Runs the script as the machine would and reads the outcome.
        fn run(
            &self,
            branch: &str,
            from: Source<'_>,
            parent: &str,
            create_parent: bool,
        ) -> (ExecResult, Result<String, AddError>) {
            let argv = script_argv(
                self.repo().to_str().unwrap(),
                branch,
                &slug(branch),
                from,
                parent,
                create_parent,
            );
            let out = Command::new(&argv[0])
                .args(&argv[1..])
                .env_clear()
                .env("HOME", self.home())
                .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .output()
                .unwrap();
            let result = ExecResult {
                code: out.status.code(),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                timed_out: false,
                ..ExecResult::default()
            };
            let outcome = read_outcome(&result);
            (result, outcome)
        }
    }

    impl Drop for Area {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    /// The branch a worktree folder has checked out.
    fn branch_of(folder: &str) -> String {
        let out = Command::new("git")
            .args(["-C", folder, "rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[test]
    fn ref_names_follow_git() {
        for good in ["feat/login", "fix-1", "v1.2", "a", "release/2026-11"] {
            assert!(ref_ok(good), "{good}");
        }
        for bad in [
            "",
            "@",
            "-x",
            "/x",
            "x/",
            "x.",
            "a..b",
            "a b",
            "a~b",
            "a^b",
            "a:b",
            "a?b",
            "a*b",
            "a[b",
            "a\\b",
            "a@{b",
            "a//b",
            "x.lock",
            "a/.hidden",
            "a/b.lock/c",
            "tab\tx",
        ] {
            assert!(!ref_ok(bad), "{bad:?}");
        }
        assert!(!ref_ok(&"a".repeat(201)));
    }

    #[test]
    fn parent_rules() {
        for good in [
            "",
            "~",
            "~/work",
            "/srv/trees",
            "/a b/c",
            "work",
            "./x",
            "../trees",
            "../../x/y",
            "..",
            "../..",
        ] {
            assert!(parent_ok(good), "{good:?}");
        }
        for bad in [
            "~bob/x",
            "/a/../b",
            "~/../x",
            "/a\nb",
            "a/../b",
            "../a/../b",
            "./a/..",
        ] {
            assert!(!parent_ok(bad), "{bad:?}");
        }
        assert!(!parent_ok(&format!("/{}", "a".repeat(4100))));
    }

    #[test]
    fn slugs_make_folder_names() {
        assert_eq!(slug("feat/login"), "feat-login");
        assert_eq!(slug("Feat/Login Page"), "feat-login-page");
        assert_eq!(slug("--x__y--"), "x-y");
        assert_eq!(slug("v1.2.3"), "v1-2-3");
        assert_eq!(slug("日本語"), "");
    }

    #[test]
    fn the_default_parent_is_shown_as_the_script_makes_it() {
        // What the page shows is what the script makes: the same place under the home folder.
        let place = DEFAULT_PARENTS.strip_prefix("~/").expect("starts at home");
        assert!(SCRIPT.contains(&format!("dir=$HOME/{place}/$(basename \"$top\")")));
        assert_eq!(default_parent("/w/app"), "~/.dogr/worktrees/app");
        // A trailing slash does not make the name empty; a folder without a name shows the root of the place only.
        assert_eq!(default_parent("/w/app/"), "~/.dogr/worktrees/app");
        assert_eq!(default_parent("/"), DEFAULT_PARENTS);
        assert_eq!(default_parent(""), DEFAULT_PARENTS);
    }

    #[test]
    fn every_exit_code_has_its_error() {
        let ended = |code: i32, out: &str, err: &str| ExecResult {
            code: Some(code),
            stdout: out.to_owned(),
            stderr: err.to_owned(),
            timed_out: false,
            ..ExecResult::default()
        };
        assert_eq!(
            read_outcome(&ended(0, "dogr-worktree:/w/x\n", "")),
            Ok("/w/x".to_owned())
        );
        // The two refusals that say the way and the branch do not fit.
        assert_eq!(
            read_outcome(&ended(17, "dogr-worktree:/w/x\n", "")),
            Err(AddError::BranchMissing)
        );
        assert_eq!(
            read_outcome(&ended(18, "dogr-worktree:/w/x\n", "")),
            Err(AddError::BranchExists)
        );
        assert_eq!(
            read_outcome(&ended(11, "", "")),
            Err(AddError::NotRepository)
        );
        assert_eq!(
            read_outcome(&ended(12, "", "")),
            Err(AddError::NoFolderName)
        );
        assert_eq!(
            read_outcome(&ended(13, "", "")),
            Err(AddError::ParentMissing)
        );
        assert_eq!(
            read_outcome(&ended(19, "", "mkdir: /w: Permission denied\n")),
            Err(AddError::ParentNotMade(
                "mkdir: /w: Permission denied".into()
            ))
        );
        assert_eq!(
            read_outcome(&ended(14, "dogr-worktree:/w/x\n", "")),
            Err(AddError::TargetExists("/w/x".into()))
        );
        assert_eq!(
            read_outcome(&ended(15, "", "")),
            Err(AddError::InsideRepository)
        );
        assert_eq!(
            read_outcome(&ended(
                16,
                "dogr-worktree:/w/x\n",
                "fatal: a branch named 'x' already exists\n"
            )),
            Err(AddError::Git(
                "fatal: a branch named 'x' already exists".into()
            ))
        );
        assert!(matches!(
            read_outcome(&ended(7, "", "")),
            Err(AddError::Unknown(_))
        ));
        // Success with no folder line is not a success we can use.
        assert!(matches!(
            read_outcome(&ended(0, "", "")),
            Err(AddError::Unknown(_))
        ));
        let timed = ExecResult {
            timed_out: true,
            ..Default::default()
        };
        assert!(matches!(read_outcome(&timed), Err(AddError::Unknown(_))));
    }

    #[test]
    fn a_worktree_goes_to_the_default_place() {
        let area = Area::new();
        let (_, outcome) = area.add("feat/login", "", "");
        let folder = outcome.expect("added");
        let expected = area.home().join(".dogr/worktrees/app/feat-login");
        assert_eq!(Path::new(&folder), expected.canonicalize().unwrap());
        assert_eq!(branch_of(&folder), "feat/login");
    }

    #[test]
    fn a_worktree_goes_under_an_explicit_parent_and_starts_at_the_base() {
        let area = Area::new();
        let parent = area.base.join("trees");
        std::fs::create_dir_all(&parent).unwrap();
        let (_, outcome) = area.add("hotfix", "release", parent.to_str().unwrap());
        let folder = outcome.expect("added");
        assert_eq!(Path::new(&folder), parent.join("hotfix"));
        assert_eq!(branch_of(&folder), "hotfix");
        // `~` is the machine's home.
        std::fs::create_dir_all(area.home().join("t")).unwrap();
        let (_, outcome) = area.add("second", "", "~/t");
        assert_eq!(
            Path::new(&outcome.expect("added")),
            area.home().canonicalize().unwrap().join("t/second")
        );
    }

    #[test]
    fn a_relative_parent_starts_at_the_main_checkout() {
        let area = Area::new();
        // `../trees` is beside the repository; missing, it is asked about first and then made.
        let beside = area.base.join("trees");
        assert_eq!(
            area.add("rel-one", "", "../trees").1,
            Err(AddError::ParentMissing)
        );
        assert!(!beside.exists());
        let made = area.add_making("rel-one", "../trees").1.expect("made");
        assert_eq!(
            Path::new(&made),
            beside.canonicalize().unwrap().join("rel-one")
        );
        // Once it is there it is used without the flag.
        let used = area.add("rel-two", "", "../trees").1.expect("used");
        assert_eq!(
            Path::new(&used),
            beside.canonicalize().unwrap().join("rel-two")
        );
        // A relative folder inside the repository is refused, made or not, and leaves nothing behind.
        for text in ["inside", "./inside/deep", "."] {
            assert_eq!(
                area.add_making("rel-in", text).1,
                Err(AddError::InsideRepository),
                "{text:?}"
            );
        }
        assert!(!area.repo().join("inside").exists());
    }

    #[test]
    fn the_script_refuses_what_cannot_work() {
        let area = Area::new();
        // The folder exists already.
        assert!(area.add("same", "", "").1.is_ok());
        area.git(&["branch", "same-again"]);
        let first = area.add("same", "", "").1;
        assert!(matches!(first, Err(AddError::TargetExists(_))), "{first:?}");
        // A new branch whose name is taken is refused, not silently used.
        let (_, taken) = area.add("same-again", "", "");
        assert_eq!(taken, Err(AddError::BranchExists));
        // An existing branch is used as it is.
        let (_, exists) = area.add_existing("same-again");
        let folder = exists.expect("an existing branch is used");
        assert_eq!(branch_of(&folder), "same-again");
        // An existing branch that is not there is refused.
        let (_, missing_branch) = area.add_existing("no-such");
        assert_eq!(missing_branch, Err(AddError::BranchMissing));
        // Git refuses a second worktree on a branch that is checked out (the main checkout's own, here).
        let (_, in_use) = area.add_existing("main");
        match in_use {
            Err(AddError::Git(why)) => assert!(!why.is_empty(), "git's sentence is kept"),
            other => panic!("expected git's refusal, got {other:?}"),
        }
        // A base that is not a ref.
        let (_, no_base) = area.add("fresh", "no-such-branch", "");
        assert!(matches!(no_base, Err(AddError::Git(_))), "{no_base:?}");
        // A parent that is missing, and one inside the repository.
        let missing = area
            .add("m", "", area.base.join("nope").to_str().unwrap())
            .1;
        assert_eq!(missing, Err(AddError::ParentMissing));
        let inside = area.add("i", "", area.repo().to_str().unwrap()).1;
        assert_eq!(inside, Err(AddError::InsideRepository));
        // Not a repository: the plain folder.
        let plain = area.base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let argv = script_argv(
            plain.to_str().unwrap(),
            "x",
            "x",
            Source::New(""),
            "",
            false,
        );
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .env("HOME", area.home())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(11));
    }

    #[test]
    fn a_missing_parent_is_made_only_when_asked() {
        let area = Area::new();
        let parent = area.base.join("deep/er/trees");
        let text = parent.to_str().unwrap();
        // Not asked: refused, and nothing is made.
        assert_eq!(area.add("one", "", text).1, Err(AddError::ParentMissing));
        assert!(!area.base.join("deep").exists());
        // Asked: every missing step is made and the worktree goes inside.
        let folder = area.add_making("one", text).1.expect("parent made");
        assert_eq!(Path::new(&folder), parent.join("one"));
        assert_eq!(branch_of(&folder), "one");
        // A parent that is there is used as it is (the flag changes nothing).
        let again = area.add_making("two", text).1.expect("parent used");
        assert_eq!(Path::new(&again), parent.join("two"));
        // `~` steps are made under the machine's home.
        let home_made = area
            .add_making("three", "~/made/here")
            .1
            .expect("under home");
        assert_eq!(
            Path::new(&home_made),
            area.home().canonicalize().unwrap().join("made/here/three")
        );
    }

    #[test]
    fn a_parent_to_make_inside_the_repository_is_refused_before_anything_is_made() {
        let area = Area::new();
        let inside = area.repo().join("new/sub");
        let refused = area.add_making("i", inside.to_str().unwrap()).1;
        assert_eq!(refused, Err(AddError::InsideRepository));
        assert!(
            !area.repo().join("new").exists(),
            "no folder was left behind"
        );
        // Also through a link that leads into the repository.
        let link = area.base.join("link");
        std::os::unix::fs::symlink(area.repo(), &link).unwrap();
        let through = link.join("other/deep");
        let refused = area.add_making("j", through.to_str().unwrap()).1;
        assert_eq!(refused, Err(AddError::InsideRepository));
        assert!(!area.repo().join("other").exists());
    }

    #[test]
    fn a_parent_that_cannot_be_made_says_why() {
        let area = Area::new();
        // A step of the path is a file, so `mkdir -p` cannot go on.
        let blocker = area.base.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let wanted = blocker.join("sub");
        match area.add_making("k", wanted.to_str().unwrap()).1 {
            Err(AddError::ParentNotMade(why)) => {
                assert!(!why.is_empty(), "the machine's sentence is kept")
            }
            other => panic!("expected ParentNotMade, got {other:?}"),
        }
    }

    #[test]
    fn an_existing_branch_keeps_its_own_commit() {
        let area = Area::new();
        // `release` is one commit behind main after one more commit on main.
        area.git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        let release = area.head_of("release");
        let (_, outcome) = area.add_existing("release");
        let folder = outcome.expect("added");
        assert_eq!(branch_of(&folder), "release");
        assert_eq!(area.head_in(&folder), release);
        assert_ne!(area.head_of("main"), release);
    }

    #[test]
    fn a_typed_branch_is_new_existing_or_in_use() {
        let tree = |path: &str, branch: Option<&str>, prunable: bool| Worktree {
            path: path.into(),
            branch: branch.map(str::to_owned),
            detached: branch.is_none(),
            bare: false,
            prunable,
        };
        let branches = vec!["main".to_owned(), "release".to_owned(), "gone".to_owned()];
        let trees = vec![
            tree("/w/app", Some("main"), false),
            tree("/w/lost", Some("gone"), true),
        ];
        assert_eq!(branch_state("", &branches, &trees), BranchState::New);
        assert_eq!(branch_state("fresh", &branches, &trees), BranchState::New);
        assert_eq!(
            branch_state("release", &branches, &trees),
            BranchState::Existing
        );
        assert_eq!(
            branch_state("main", &branches, &trees),
            BranchState::InUse("/w/app".into())
        );
        // A work tree whose folder is gone no longer holds its branch.
        assert_eq!(
            branch_state("gone", &branches, &trees),
            BranchState::Existing
        );
        // The check is by whole name: a prefix is not the branch.
        assert_eq!(branch_state("rel", &branches, &trees), BranchState::New);
    }

    /// What the machine would do for [`super::remove`], with a real git: list, choose the main checkout, run the
    /// removal there and read how it ended.
    fn run_remove(area: &Area, folder: &str) -> Result<(), RemoveError> {
        let git = |args: &[&str], dir: &str| {
            Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("HOME", area.home())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .output()
                .unwrap()
        };
        let list = git(&["worktree", "list", "--porcelain"], folder);
        let trees = crate::git::parse_worktrees(&String::from_utf8_lossy(&list.stdout));
        let main = main_checkout(&trees, folder)?.to_owned();
        let argv = remove_argv(folder);
        let args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        let out = git(&args, &main);
        read_remove(&ExecResult {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            timed_out: false,
            ..ExecResult::default()
        })
    }

    /// Runs the restore script as the machine would and reads the outcome.
    fn run_restore(area: &Area, branch: &str, folder: &str) -> Result<String, AddError> {
        let argv = restore_argv(area.repo().to_str().unwrap(), branch, folder);
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .env_clear()
            .env("HOME", area.home())
            .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        read_outcome(&ExecResult {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            timed_out: false,
            ..ExecResult::default()
        })
    }

    #[test]
    fn a_deleted_worktree_is_made_again_from_its_branch() {
        let area = Area::new();
        let first = area.add("feat/one", "", "").1.expect("added");
        let other = area.add("feat/two", "", "").1.expect("added");
        // Both folders are deleted by hand: git still lists them (as prunable) and holds their branches.
        std::fs::remove_dir_all(&first).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
        assert_eq!(
            run_restore(&area, "feat/one", &first).expect("restored"),
            first
        );
        assert!(Path::new(&first).is_dir());
        assert_eq!(branch_of(&first), "feat/one");
        // Only that one folder's registration was dropped: the other missing worktree is still listed, untouched.
        let listed = Command::new("git")
            .args(["-C", area.repo().to_str().unwrap(), "worktree", "list"])
            .env("HOME", area.home())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
        assert!(
            listed.contains(&other),
            "the other registration stays: {listed}"
        );
        // A parent folder that is gone too is made again.
        let parent = area.base.join("gone/dir");
        let third = area
            .add_making("feat/three", parent.to_str().unwrap())
            .1
            .expect("added");
        std::fs::remove_dir_all(area.base.join("gone")).unwrap();
        assert_eq!(
            run_restore(&area, "feat/three", &third).expect("restored with its parent"),
            third
        );
        assert_eq!(branch_of(&third), "feat/three");
        // The folder is there again (somebody restored it first): nothing is touched and the answer says so.
        assert_eq!(
            run_restore(&area, "feat/one", &first),
            Err(AddError::TargetExists(first.clone()))
        );
        assert_eq!(branch_of(&first), "feat/one");
    }

    #[test]
    fn a_restore_is_refused_when_the_branch_is_gone_or_taken() {
        let area = Area::new();
        let folder = area.add("feat/one", "", "").1.expect("added");
        std::fs::remove_dir_all(&folder).unwrap();
        // The branch was deleted too (after the registration was dropped): nothing can be made again.
        let target = area.base.join("nowhere");
        let target = target.to_str().unwrap();
        assert_eq!(
            run_restore(&area, "never-was", target),
            Err(AddError::BranchMissing)
        );
        assert!(!Path::new(target).exists());
        // A living work tree has the branch: git refuses a second one and says so, and no folder is made.
        area.git(&["worktree", "remove", "--force", "--", &folder]);
        let living = area.add_existing("feat/one").1.expect("checked out");
        match run_restore(&area, "feat/one", target) {
            Err(AddError::Git(why)) => assert!(!why.is_empty(), "git says why"),
            other => panic!("expected git's refusal, got {other:?}"),
        }
        assert!(!Path::new(target).exists());
        assert!(Path::new(&living).is_dir(), "the living one is untouched");
        // A main checkout that is not a repository is refused first.
        let argv = restore_argv("/nonexistent", "feat/one", target);
        assert_eq!(argv[4], "/nonexistent");
        let out = Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
        assert_eq!(out.status.code(), Some(11));
    }

    #[test]
    fn a_clean_worktree_is_removed_and_a_changed_one_is_refused() {
        let area = Area::new();
        let (_, made) = area.add("feat/one", "", "");
        let clean = made.expect("added");
        assert!(Path::new(&clean).is_dir());
        assert_eq!(run_remove(&area, &clean), Ok(()));
        assert!(!Path::new(&clean).exists(), "the folder is gone");
        // The branch is not deleted: only the work tree goes.
        assert_eq!(branch_of(area.repo().to_str().unwrap()), "main");
        assert!(!area.head_of("feat/one").is_empty());

        // A file git does not know makes git refuse: nothing is forced, so the person's work stays.
        let (_, made) = area.add("feat/two", "", "");
        let dirty = made.expect("added");
        std::fs::write(Path::new(&dirty).join("notes.txt"), "work").unwrap();
        match run_remove(&area, &dirty) {
            Err(RemoveError::Git(why)) => assert!(!why.is_empty(), "git says why"),
            other => panic!("expected git's refusal, got {other:?}"),
        }
        assert!(Path::new(&dirty).join("notes.txt").is_file());
    }

    #[test]
    fn the_main_checkout_is_never_removed() {
        let area = Area::new();
        let (_, made) = area.add("feat/one", "", "");
        let linked = made.expect("added");
        let main = area.repo().to_str().unwrap().to_owned();
        assert_eq!(
            run_remove(&area, &main),
            Err(RemoveError::NotWorktree),
            "the main checkout"
        );
        assert!(Path::new(&main).join(".git").exists());
        // A folder that git does not list is not guessed at.
        let trees = vec![
            Worktree {
                path: main.clone(),
                branch: Some("main".into()),
                detached: false,
                bare: false,
                prunable: false,
            },
            Worktree {
                path: linked.clone(),
                branch: Some("feat/one".into()),
                detached: false,
                bare: false,
                prunable: false,
            },
        ];
        assert_eq!(main_checkout(&trees, &linked), Ok(main.as_str()));
        assert_eq!(
            main_checkout(&trees, "/somewhere/else"),
            Err(RemoveError::NotWorktree)
        );
        assert_eq!(main_checkout(&[], &linked), Err(RemoveError::NotWorktree));
    }

    #[test]
    fn the_folder_is_an_argument_after_the_double_dash() {
        let argv = remove_argv("-rf");
        assert_eq!(argv, ["git", "worktree", "remove", "--", "-rf"]);
        assert_eq!(
            read_remove(&ExecResult {
                timed_out: true,
                ..ExecResult::default()
            }),
            Err(RemoveError::Unknown(
                "the machine did not answer in time".into()
            ))
        );
    }

    #[test]
    fn values_are_arguments_not_script() {
        // A branch name with a quote or a dollar is refused by the name check, and even a value that reached the
        // script would be one argument; the script text has no place a value is pasted into.
        assert!(
            SCRIPT.contains("top=$1; branch=$2; slug=$3; base=$4; parent=$5; mode=$6; create=$7")
        );
        let argv = script_argv(
            "/r",
            "b'; touch /tmp/dogr-never; '",
            "s",
            Source::New(""),
            "",
            false,
        );
        assert_eq!(argv[4], "/r");
        assert_eq!(argv[5], "b'; touch /tmp/dogr-never; '");
        assert!(!argv[2].contains("dogr-never"));
    }

    /// Runs [`super::PROBE_MISSING_SCRIPT`] locally with a clean environment and parses its output.
    fn run_probe(
        area: &Area,
        folder: &str,
        common_dir: &str,
        branch: Option<&str>,
    ) -> anyhow::Result<MissingProbe> {
        let argv = probe_missing_argv(folder, common_dir, branch);
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .env_clear()
            .env("HOME", area.home())
            .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        read_missing_probe(&ExecResult {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            timed_out: false,
            ..ExecResult::default()
        })
    }

    #[test]
    fn missing_probe_checks_folder_branch_and_submodule_main() {
        let area = Area::new();
        let wt = area.add("feat/one", "", "").1.expect("added");
        let common = area.repo().join(".git");
        let common_str = common.to_str().unwrap();
        let repo_path = area.repo();
        let repo_str = repo_path.to_str().unwrap();

        // 1. Folder still exists -> fast path reports folder_exists = true.
        let alive = run_probe(&area, &wt, common_str, Some("feat/one")).expect("probe alive");
        assert_eq!(
            alive,
            MissingProbe {
                folder_exists: true,
                repo_exists: false,
                branch_exists: None,
                main_checkout: None,
            }
        );

        // 2. Folder removed, branch kept -> folder gone, repo intact, branch exists, main checkout resolved.
        std::fs::remove_dir_all(&wt).unwrap();
        let kept = run_probe(&area, &wt, common_str, Some("feat/one")).expect("probe kept");
        assert_eq!(
            kept,
            MissingProbe {
                folder_exists: false,
                repo_exists: true,
                branch_exists: Some(true),
                main_checkout: Some(repo_str.to_owned()),
            }
        );

        // 3. Branch also deleted -> branch_exists = Some(false).
        area.git(&["worktree", "remove", "--", &wt]);
        area.git(&["branch", "-D", "feat/one"]);
        let gone = run_probe(&area, &wt, common_str, Some("feat/one")).expect("probe gone");
        assert_eq!(
            gone,
            MissingProbe {
                folder_exists: false,
                repo_exists: true,
                branch_exists: Some(false),
                main_checkout: Some(repo_str.to_owned()),
            }
        );

        // 4. Detached HEAD (branch = None) -> repo_exists = true, branch_exists = None.
        let detached = run_probe(&area, &wt, common_str, None).expect("probe detached");
        assert_eq!(
            detached,
            MissingProbe {
                folder_exists: false,
                repo_exists: true,
                branch_exists: None,
                main_checkout: Some(repo_str.to_owned()),
            }
        );

        // 5. Common dir missing too (e.g. unplugged disk) -> repo_exists = false, branch_exists = None.
        let unplugged =
            run_probe(&area, &wt, "/nonexistent/repo/.git", Some("feat/one")).expect("unplugged");
        assert_eq!(
            unplugged,
            MissingProbe {
                folder_exists: false,
                repo_exists: false,
                branch_exists: None,
                main_checkout: None,
            }
        );

        // 6. Git submodule whose common_dir lives under `.git/modules/...`: resolves main checkout and restores!
        let super_repo = area.base.join("super");
        std::fs::create_dir_all(&super_repo).unwrap();
        let run_git = |dir: &Path, args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("HOME", area.home())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        run_git(&super_repo, &["init", "-q", "-b", "main"]);
        run_git(
            &super_repo,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "-q",
                "add",
                repo_str,
                "sub",
            ],
        );
        let sub_dir = super_repo.join("sub");
        let sub_wt = area.base.join("wt-sub");
        run_git(
            &sub_dir,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/sub",
                sub_wt.to_str().unwrap(),
            ],
        );
        let sub_common = run_git(&sub_wt, &["rev-parse", "--git-common-dir"]);
        assert!(
            !sub_common.ends_with("/.git"),
            "submodule common_dir should be under .git/modules: {sub_common}"
        );
        run_git(&sub_dir, &["worktree", "remove", sub_wt.to_str().unwrap()]);
        let sub_probe = run_probe(
            &area,
            sub_wt.to_str().unwrap(),
            &sub_common,
            Some("feat/sub"),
        )
        .expect("probe sub");
        assert!(!sub_probe.folder_exists);
        assert!(sub_probe.repo_exists);
        assert_eq!(sub_probe.branch_exists, Some(true));
        let resolved_main = sub_probe
            .main_checkout
            .as_deref()
            .expect("submodule main checkout resolved");
        assert_eq!(Path::new(resolved_main), sub_dir.as_path());
        // Restoring with the resolved submodule main checkout succeeds.
        let restore_argv = restore_argv(resolved_main, "feat/sub", sub_wt.to_str().unwrap());
        let out = Command::new(&restore_argv[0])
            .args(&restore_argv[1..])
            .env_clear()
            .env("HOME", area.home())
            .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        let restored = read_outcome(&ExecResult {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            timed_out: false,
            ..ExecResult::default()
        })
        .expect("submodule restore");
        assert_eq!(restored, sub_wt.to_str().unwrap());
        assert!(sub_wt.is_dir());
    }

    #[test]
    fn read_missing_probe_handles_errors_and_partial_output() {
        assert!(
            read_missing_probe(&ExecResult {
                timed_out: true,
                ..ExecResult::default()
            })
            .is_err()
        );
        assert!(
            read_missing_probe(&ExecResult {
                code: Some(1),
                stdout: "folder\t0\n".into(),
                ..ExecResult::default()
            })
            .is_err()
        );
        assert!(
            read_missing_probe(&ExecResult {
                code: Some(0),
                stdout: "repo\t1\n".into(),
                ..ExecResult::default()
            })
            .is_err()
        );
        // Noise lines and unaskable main paths are ignored cleanly.
        let parsed = read_missing_probe(&ExecResult {
            code: Some(0),
            stdout: "banner\nfolder\t0\nrepo\t1\nbranch\t0\nmain\trelative/path\n".into(),
            ..ExecResult::default()
        })
        .expect("parsed");
        assert_eq!(
            parsed,
            MissingProbe {
                folder_exists: false,
                repo_exists: true,
                branch_exists: Some(false),
                main_checkout: None,
            }
        );
    }
}
