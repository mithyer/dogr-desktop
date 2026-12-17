//! What the two "new" pop-ups offer (step G6 of `docs/design.md`): the header's "new workspace" page and the card's
//! "add to workspace" menu. Pure decisions only, no drawing, so that they are tested without a window; the drawing is
//! in `ui/new_area.rs`.
// TEST:menu::tests (this file)
use crate::folder::Refused;
use crate::workspaces::space_folder;
use dogr_hc::agents::Agent;
use dogr_hc::git::{GitFacts, Worktree};
use dogr_hc::worktree::{AddError, BranchState, RemoveError, branch_state};
use dogr_shell::Workspace;
use std::cmp::Reverse;
use std::collections::BTreeMap;

use crate::world_view::WorkspaceView;

/// Whether, and how, a workspace may start or open a worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gate {
    /// The workspace is in a main checkout: worktrees can be made from it.
    Ready {
        /// The main checkout (the repository's work tree top), where `git worktree add` runs.
        top: String,
        /// The branch checked out there (or the short commit): what "no base" starts from.
        branch: String,
    },
    /// The folder is not known to be in a Git repository (not one, or the answer is not in yet).
    NoRepo,
    /// The workspace already is a worktree; a new one starts from its main checkout.
    IsWorktree,
}

/// Puts the coding agents a machine has in the order of the "add to workspace" menu: the most started first.
///
/// The sort is stable, so agents with the same count (every agent of a person who never used the menu, or two that were
/// started equally often) keep the order the check found them in, which is the built-in order of `agents::AGENTS`.
///
/// # Parameters
/// - `found`: the agents the machine has, in the order of the check.
/// - `uses`: how often each agent was started, by table key (an agent that is not in the map was never started).
///
/// # Returns
/// The same agents, the most started first.
// TEST:menu::tests[agents_are_listed_by_how_often_they_were_started]
pub fn agents_by_use<'a>(found: &[&'a Agent], uses: &BTreeMap<String, u64>) -> Vec<&'a Agent> {
    let mut list = found.to_vec();
    list.sort_by_key(|agent| Reverse(uses.get(agent.key).copied().unwrap_or(0)));
    list
}

/// Decides the state of the two worktree rows of a workspace's menu.
///
/// # Parameters
/// - `facts`: what git said about the workspace's folder, if anything.
///
/// # Returns
/// [`Gate::Ready`] for a main checkout, [`Gate::IsWorktree`] for a linked worktree and [`Gate::NoRepo`] otherwise.
// TEST:menu::tests[the_gate_follows_the_git_facts]
pub fn gate(facts: Option<&GitFacts>) -> Gate {
    match facts {
        None => Gate::NoRepo,
        Some(f) if f.is_worktree() => Gate::IsWorktree,
        Some(f) => Gate::Ready {
            top: f.top.clone(),
            branch: f.branch.clone(),
        },
    }
}

/// The folders the header's page offers: the folders of the machine's workspaces, each once, sorted.
///
/// # Parameters
/// - `spaces`: the machine's workspaces.
///
/// # Returns
/// The distinct folders git could be asked about, in alphabetical order.
// TEST:menu::tests[known_folders_are_distinct_and_sorted]
pub fn known_folders(spaces: &[Workspace]) -> Vec<String> {
    let mut folders: Vec<String> = spaces
        .iter()
        .map(space_folder)
        .filter(|f| !f.is_empty())
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

/// How many recently closed workspaces the header's page lists under the folders that are open.
pub const RECENT_SHOWN: usize = 5;

/// The folders of the workspaces that left a machine's world between two worlds: the ones the old world had and the new
/// one has not (by id). The store keeps them for the header's page ([`crate::store::Store::update_closed`]).
///
/// # Parameters
/// - `old`: the machine's workspaces in the world before.
/// - `new`: the machine's workspaces in the world that arrived.
///
/// # Returns
/// The folder of each workspace that left (empty ones skipped), in the old world's order, each once.
// TEST:menu::tests[workspaces_that_left_are_told_by_their_folders]
pub fn left_folders(old: &[Workspace], new: &[Workspace]) -> Vec<String> {
    let mut folders: Vec<String> = Vec::new();
    for space in old
        .iter()
        .filter(|s| !new.iter().any(|n| n.space_id() == s.space_id()))
    {
        let folder = space_folder(space);
        if !folder.is_empty() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// The recently closed folders the header's page lists: the ones kept as closed that no workspace is in now, the
/// latest first, a few of them.
///
/// # Parameters
/// - `closed`: the folders kept as closed, latest first ([`crate::store::Store::closed_folders`]).
/// - `open`: the folders the machine's workspaces are in now ([`known_folders`]); those are listed above already.
/// - `limit`: how many to list ([`RECENT_SHOWN`]).
///
/// # Returns
/// At most `limit` folders, in the order given.
// TEST:menu::tests[recent_folders_skip_the_open_ones_and_stop_at_the_limit]
pub fn recent_closed(closed: &[String], open: &[String], limit: usize) -> Vec<String> {
    closed
        .iter()
        .filter(|f| !open.contains(f))
        .take(limit)
        .cloned()
        .collect()
}

/// The worktrees the "open" page lists: every work tree of the repository except the main checkout, bare entries and
/// entries whose folder is gone.
///
/// # Parameters
/// - `trees`: `git worktree list` (the main checkout first).
/// - `top`: the main checkout's folder.
///
/// # Returns
/// The ones that can be opened, in git's order.
// TEST:menu::tests[the_open_page_lists_only_what_can_be_opened]
pub fn openable<'a>(trees: &'a [Worktree], top: &str) -> Vec<&'a Worktree> {
    trees
        .iter()
        .filter(|t| t.path != top && !t.bare && !t.prunable)
        .collect()
}

/// The rows of the "existing branch" way of the create page: the local branches whose name has the typed words in it
/// (any case), the ones a worktree can use first and the ones a work tree has checked out last (those are shown but
/// cannot be picked: git refuses a second worktree on a branch).
///
/// # Parameters
/// - `filter`: the words typed above the list (trimmed here); empty keeps every branch.
/// - `branches`: the local branch names, in git's order ([`dogr_hc::git::list_branches`]).
/// - `trees`: the repository's work trees, the main checkout included.
///
/// # Returns
/// Each shown branch with its state ([`BranchState::Existing`] or [`BranchState::InUse`] with the folder).
// TEST:menu::tests[the_existing_branch_list_filters_and_puts_the_used_ones_last]
pub fn branch_rows(
    filter: &str,
    branches: &[String],
    trees: &[Worktree],
) -> Vec<(String, BranchState)> {
    let needle = filter.trim().to_lowercase();
    let (mut free, used): (Vec<_>, Vec<_>) = branches
        .iter()
        .filter(|b| needle.is_empty() || b.to_lowercase().contains(&needle))
        .map(|b| (b.clone(), branch_state(b, branches, trees)))
        .partition(|(_, state)| !matches!(state, BranchState::InUse(_)));
    free.extend(used);
    free
}

/// The branches offered under the base field of the new-branch way: the local branches whose name has the typed words
/// in it (any case). Unlike [`branch_rows`] a branch that a work tree has checked out is offered too, because a base
/// is only where the new branch starts from; git has no objection to that.
///
/// # Parameters
/// - `typed`: the words in the base field (trimmed here); empty offers every branch.
/// - `branches`: the local branch names, in git's order ([`dogr_hc::git::list_branches`]).
///
/// # Returns
/// The names to show. Empty when nothing matches, and also when the only match is the very name that is typed (the
/// base is chosen then, there is nothing left to pick).
// TEST:menu::tests[the_base_list_offers_the_branches_that_match_what_is_typed]
pub fn base_choices(typed: &str, branches: &[String]) -> Vec<String> {
    let typed = typed.trim();
    let needle = typed.to_lowercase();
    let shown: Vec<String> = branches
        .iter()
        .filter(|b| needle.is_empty() || b.to_lowercase().contains(&needle))
        .cloned()
        .collect();
    if shown.len() == 1 && shown[0] == typed {
        return Vec::new();
    }
    shown
}

/// The branch the "existing branch" way will use: the one that was clicked while it is still in the list, else the
/// only one in the list that can be used (so typing a name and pressing Enter works), else none.
///
/// # Parameters
/// - `picked`: the branch that was clicked, if any.
/// - `rows`: what [`branch_rows`] returned for the words typed now.
///
/// # Returns
/// The branch's name, or `None` when nothing is chosen (the Create button waits).
// TEST:menu::tests[the_existing_branch_list_filters_and_puts_the_used_ones_last]
pub fn chosen_branch<'a>(
    picked: Option<&str>,
    rows: &'a [(String, BranchState)],
) -> Option<&'a str> {
    let mut free = rows
        .iter()
        .filter(|(_, state)| !matches!(state, BranchState::InUse(_)));
    // A click counts only while its row is still shown: a name filtered away must not be created unseen.
    if let Some((name, _)) = picked.and_then(|picked| free.clone().find(|(name, _)| name == picked))
    {
        return Some(name);
    }
    match (free.next(), free.next()) {
        (Some((name, _)), None) => Some(name),
        _ => None,
    }
}

/// The workspace of a machine that is already in a folder.
///
/// # Parameters
/// - `spaces`: the machine's workspaces.
/// - `folder`: the folder.
///
/// # Returns
/// The id of the first workspace whose folder is exactly that one.
// TEST:menu::tests[a_folder_that_is_open_is_found]
pub fn space_in<'a>(spaces: &'a [Workspace], folder: &str) -> Option<&'a Workspace> {
    spaces.iter().find(|s| space_folder(s) == folder)
}

/// What went wrong in one of the two pop-ups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// `git worktree add` was refused, or the call did not end well.
    Add(AddError),
    /// A terminal could not be started (the text is what the core said).
    StartFailed(String),
    /// The worktree was made but the terminal in it did not start (the text is what the core said).
    CreatedNoShell(String),
    /// The path typed is not one of the repository's worktrees.
    NotWorktree,
    /// The list of worktrees could not be read.
    LoadFailed,
    /// The folder typed on the page that changes a workspace's folder cannot be used.
    Folder(Refused),
    /// The worktree could not be removed together with its workspace (the card and its programs are still there).
    Remove(RemoveError),
}

/// The words for a problem: the first line, an optional second line, and a value shown as it is (a path, git's own
/// sentence), which is data and not language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
    /// The key of the first line.
    pub key: &'static str,
    /// The key of a second line, if there is one.
    pub more: Option<&'static str>,
    /// A value shown under the lines as it is.
    pub detail: Option<String>,
}

impl Words {
    /// Words that are just one key.
    fn key(key: &'static str) -> Self {
        Self {
            key,
            more: None,
            detail: None,
        }
    }
}

/// Whether a refused worktree should turn into the question "create this parent folder?" instead of an error line.
///
/// Only a typed parent folder that does not exist asks, and only the first time: when the owner has already said yes
/// (`creating`), a second "missing" is a real problem and is shown as one, so the page can never loop.
///
/// # Parameters
/// - `error`: what the script answered.
/// - `creating`: whether this try already asked the script to make the parent.
///
/// # Returns
/// `true` when the page should ask the owner.
// TEST:menu::tests[a_missing_parent_asks_once]
pub fn asks_for_parent(error: &AddError, creating: bool) -> bool {
    matches!(error, AddError::ParentMissing) && !creating
}

/// The parent folder a new worktree really goes into: the typed one, else the person's default from the settings.
///
/// # Parameters
/// - `typed`: the text of the create page's folder field (trimmed).
/// - `saved`: the default parent folder of the settings (already cleaned; empty: none chosen).
///
/// # Returns
/// `typed` when it is not empty, else `saved`; empty when both are, which the script reads as the built-in place
/// (`~/.dogr/worktrees/<repository folder name>`).
// TEST:menu::tests[a_typed_parent_wins_over_the_saved_default]
pub fn effective_parent(typed: &str, saved: &str) -> String {
    if typed.is_empty() { saved } else { typed }.to_owned()
}

/// The default parent folder as the create page shows it under the field.
///
/// # Parameters
/// - `saved`: the default parent folder of the settings (empty: none chosen).
/// - `top`: the main checkout of the repository.
///
/// # Returns
/// The saved text as it was typed (a relative text stays relative: it starts at the main checkout), else the
/// built-in place for this repository ([`dogr_hc::worktree::default_parent`]).
// TEST:menu::tests[a_typed_parent_wins_over_the_saved_default]
pub fn shown_default_parent(saved: &str, top: &str) -> String {
    if saved.is_empty() {
        dogr_hc::worktree::default_parent(top)
    } else {
        saved.to_owned()
    }
}

/// The words for a problem.
///
/// # Parameters
/// - `problem`: what went wrong.
///
/// # Returns
/// The keys and the value to show.
// TEST:menu::tests[every_problem_has_words]
pub fn words(problem: &Problem) -> Words {
    match problem {
        Problem::Add(error) => match error {
            AddError::Branch => Words::key("desktop.menu.error.branch"),
            AddError::Base => Words::key("desktop.menu.error.base"),
            AddError::Parent => Words::key("desktop.menu.error.parent"),
            AddError::NoFolderName => Words::key("desktop.menu.error.noFolderName"),
            AddError::NotRepository => Words::key("desktop.menu.error.notRepository"),
            AddError::ParentMissing => Words::key("desktop.menu.error.parentMissing"),
            // The system's own sentence says why the folder could not be made (a file in the way, no permission).
            AddError::ParentNotMade(why) => Words {
                detail: Some(why.clone()).filter(|w| !w.is_empty()),
                ..Words::key("desktop.menu.error.parentNotMade")
            },
            AddError::InsideRepository => Words::key("desktop.menu.error.inside"),
            AddError::BranchExists => Words::key("desktop.menu.error.branchExists"),
            AddError::BranchMissing => Words::key("desktop.menu.error.branchMissing"),
            AddError::TargetExists(path) => Words {
                detail: Some(path.clone()),
                ..Words::key("desktop.menu.error.exists")
            },
            AddError::Git(why) => Words {
                key: "manage.workspaceMenu.failed",
                more: None,
                detail: Some(why.clone()).filter(|w| !w.is_empty()),
            },
            AddError::Unknown(why) => Words {
                key: "manage.workspaceMenu.unknownTitle",
                more: Some("manage.workspaceMenu.unknown"),
                detail: Some(why.clone()),
            },
        },
        Problem::StartFailed(why) => Words {
            detail: Some(why.clone()),
            ..Words::key("desktop.menu.startFailed")
        },
        Problem::CreatedNoShell(why) => Words {
            detail: Some(why.clone()),
            ..Words::key("manage.workspaceMenu.createdNoShell")
        },
        Problem::NotWorktree => Words::key("desktop.menu.notWorktree"),
        Problem::LoadFailed => Words::key("manage.workspaceMenu.loadFailed"),
        Problem::Remove(error) => match error {
            RemoveError::NotWorktree => Words::key("desktop.remove.error.notWorktree"),
            // Git's own sentence says why (changed files, a lock): shown as it is.
            RemoveError::Git(why) => Words {
                detail: Some(why.clone()).filter(|w| !w.is_empty()),
                ..Words::key("desktop.remove.error.git")
            },
            RemoveError::Unknown(why) => Words {
                key: "manage.workspaceMenu.unknownTitle",
                more: Some("manage.workspaceMenu.unknown"),
                detail: Some(why.clone()),
            },
        },
        Problem::Folder(why) => Words::key(match why {
            Refused::NotAbsolute => "desktop.folder.error.absolute",
            Refused::Missing => "desktop.folder.error.missing",
            Refused::Unchecked => "desktop.folder.error.check",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Gate, Problem, agents_by_use, asks_for_parent, base_choices, branch_rows, chosen_branch,
        effective_parent, gate, known_folders, left_folders, openable, recent_closed,
        shown_default_parent, space_in, words,
    };
    use crate::folder::Refused;
    use crate::testing as t;
    use crate::world_view::WorkspaceView;
    use dogr_hc::agents::AGENTS;
    use dogr_hc::git::{GitFacts, Worktree};
    use dogr_hc::worktree::{AddError, BranchState, RemoveError};
    use dogr_shell::Workspace;
    use std::collections::BTreeMap;

    /// Facts of a folder; `linked` makes it a linked worktree.
    fn facts(top: &str, branch: &str, linked: bool) -> GitFacts {
        GitFacts {
            folder: top.into(),
            top: top.into(),
            branch: branch.into(),
            detached: false,
            git_dir: if linked {
                "/r/.git/worktrees/x".into()
            } else {
                "/r/.git".into()
            },
            common_dir: "/r/.git".into(),
        }
    }

    /// A workspace in a folder.
    fn space(id: &str, folder: &str) -> Workspace {
        t::space(id, folder, Vec::new())
    }

    /// A work tree of a repository.
    fn tree(path: &str, bare: bool, prunable: bool) -> Worktree {
        Worktree {
            path: path.into(),
            branch: Some("b".into()),
            detached: false,
            bare,
            prunable,
        }
    }

    /// The keys of a list of agents, to compare orders.
    fn keys(list: &[&dogr_hc::agents::Agent]) -> Vec<&'static str> {
        list.iter().map(|agent| agent.key).collect()
    }

    #[test]
    fn agents_are_listed_by_how_often_they_were_started() {
        // The machine has three agents, in the order of the check: the built-in table's first three.
        let found: Vec<_> = AGENTS.iter().take(3).collect();
        let built_in = keys(&found);
        // Nobody started anything yet: the check's order stays, and so it does for counts that are all the same.
        let mut uses = BTreeMap::new();
        assert_eq!(keys(&agents_by_use(&found, &uses)), built_in);
        for agent in &found {
            uses.insert(agent.key.to_owned(), 2);
        }
        assert_eq!(keys(&agents_by_use(&found, &uses)), built_in);
        // The one started most comes first, whatever its place in the table.
        uses.insert(built_in[2].to_owned(), 5);
        assert_eq!(
            keys(&agents_by_use(&found, &uses)),
            [built_in[2], built_in[0], built_in[1]]
        );
        // Two counts that differ order by them; the equal ones behind keep the check's order.
        uses.insert(built_in[1].to_owned(), 3);
        assert_eq!(
            keys(&agents_by_use(&found, &uses)),
            [built_in[2], built_in[1], built_in[0]]
        );
        // A count of an agent this machine does not have is not an agent of the list, and a started agent that is not
        // in the map at all (never started) goes behind one that was.
        uses.insert("not-here".to_owned(), 99);
        uses.remove(built_in[0]);
        assert_eq!(
            keys(&agents_by_use(&found, &uses)),
            [built_in[2], built_in[1], built_in[0]]
        );
        // An empty list stays empty.
        assert!(agents_by_use(&[], &uses).is_empty());
    }

    #[test]
    fn the_gate_follows_the_git_facts() {
        assert_eq!(gate(None), Gate::NoRepo);
        assert_eq!(gate(Some(&facts("/r", "main", true))), Gate::IsWorktree);
        assert_eq!(
            gate(Some(&facts("/r", "main", false))),
            Gate::Ready {
                top: "/r".into(),
                branch: "main".into()
            }
        );
    }

    #[test]
    fn known_folders_are_distinct_and_sorted() {
        let spaces = [
            space("a", "/z"),
            space("b", "/a"),
            space("c", "/z"),
            space("d", ""),
        ];
        assert_eq!(known_folders(&spaces), ["/a", "/z"]);
    }

    #[test]
    fn the_open_page_lists_only_what_can_be_opened() {
        let trees = [
            tree("/r", false, false),
            tree("/w/a", false, false),
            tree("/w/gone", false, true),
            tree("/r.git", true, false),
        ];
        let paths: Vec<&str> = openable(&trees, "/r")
            .iter()
            .map(|t| t.path.as_str())
            .collect();
        assert_eq!(paths, ["/w/a"]);
    }

    #[test]
    fn the_base_list_offers_the_branches_that_match_what_is_typed() {
        let branches: Vec<String> = ["feat/Login", "main", "main-old", "release"]
            .map(String::from)
            .to_vec();
        // Nothing typed: every branch, in git's order, the checked-out ones too (a base may be any branch).
        assert_eq!(base_choices("", &branches), branches);
        assert_eq!(base_choices("   ", &branches), branches);
        // Words match any case, anywhere in the name, and are trimmed.
        assert_eq!(base_choices(" LOGIN", &branches), ["feat/Login"]);
        assert_eq!(base_choices("main", &branches), ["main", "main-old"]);
        // The only match being the name typed in full leaves nothing to pick.
        assert!(base_choices("release", &branches).is_empty());
        assert!(base_choices("zzz", &branches).is_empty());
        // A ref that is not a local branch (a tag, a commit) finds nothing and is simply used as typed.
        assert!(base_choices("v1.2", &branches).is_empty());
    }

    #[test]
    fn the_existing_branch_list_filters_and_puts_the_used_ones_last() {
        let branches: Vec<String> = ["feat/Login", "main", "release", "feat/pay"]
            .map(String::from)
            .to_vec();
        let trees = [Worktree {
            path: "/r".into(),
            branch: Some("main".into()),
            detached: false,
            bare: false,
            prunable: false,
        }];
        // No words: every branch, the one a work tree has checked out last.
        let all = branch_rows("", &branches, &trees);
        let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["feat/Login", "release", "feat/pay", "main"]);
        assert_eq!(all[3].1, BranchState::InUse("/r".into()));
        assert_eq!(all[0].1, BranchState::Existing);
        // Words match any case, anywhere in the name, and are trimmed.
        let feat = branch_rows("  FEAT ", &branches, &trees);
        assert_eq!(feat.len(), 2);
        assert!(branch_rows("zzz", &branches, &trees).is_empty());
        // Nothing clicked: the one branch that can be used, and nothing when there are several, none, or only a used one.
        let rel = branch_rows("rel", &branches, &trees);
        assert_eq!(chosen_branch(None, &rel), Some("release"));
        assert_eq!(chosen_branch(None, &feat), None);
        assert_eq!(
            chosen_branch(None, &branch_rows("main", &branches, &trees)),
            None
        );
        assert_eq!(chosen_branch(None, &[]), None);
        // A click wins while its row is shown, and is forgotten once the words filter it away.
        assert_eq!(chosen_branch(Some("feat/pay"), &feat), Some("feat/pay"));
        assert_eq!(chosen_branch(Some("feat/pay"), &rel), Some("release"));
        assert_eq!(
            chosen_branch(Some("feat/pay"), &branch_rows("zzz", &branches, &trees)),
            None
        );
        // A branch a work tree has checked out cannot be clicked into a choice.
        assert_eq!(chosen_branch(Some("main"), &all), None);
    }

    #[test]
    fn workspaces_that_left_are_told_by_their_folders() {
        let old = [space("a", "/x"), space("b", "/y"), space("c", "/y")];
        // `b` and `c` left and share a folder: it is told once; `a` stayed.
        let new = [space("a", "/x"), space("d", "/z")];
        assert_eq!(left_folders(&old, &new), ["/y"]);
        // Nothing left, and the first world (nothing before), tell nothing.
        assert!(left_folders(&old, &old).is_empty());
        assert!(left_folders(&[], &new).is_empty());
        // Everything closed: every folder is told, in the old order.
        assert_eq!(left_folders(&old, &[]), ["/x", "/y"]);
    }

    #[test]
    fn recent_folders_skip_the_open_ones_and_stop_at_the_limit() {
        let closed: Vec<String> = ["/a", "/b", "/c", "/d"].map(str::to_owned).into();
        let open = ["/b".to_owned()];
        // The order of the memory is kept (latest first); an open folder is listed above, not again here.
        assert_eq!(recent_closed(&closed, &open, 5), ["/a", "/c", "/d"]);
        // The limit counts what is shown, not what was skipped.
        assert_eq!(recent_closed(&closed, &open, 2), ["/a", "/c"]);
        assert!(recent_closed(&[], &open, 5).is_empty());
    }

    #[test]
    fn a_folder_that_is_open_is_found() {
        let spaces = [space("a", "/x"), space("b", "/y")];
        assert_eq!(space_in(&spaces, "/y").map(|s| s.space_id()), Some("b"));
        assert!(space_in(&spaces, "/q").is_none());
    }

    #[test]
    fn a_typed_parent_wins_over_the_saved_default() {
        assert_eq!(effective_parent("/srv/t", "../trees"), "/srv/t");
        assert_eq!(effective_parent("", "../trees"), "../trees");
        assert_eq!(effective_parent("", ""), "");
        // The page shows a saved relative folder as typed, and the built-in place when nothing is saved.
        assert_eq!(shown_default_parent("../trees", "/w/app"), "../trees");
        assert_eq!(shown_default_parent("", "/w/app"), "~/.dogr/worktrees/app");
    }

    #[test]
    fn a_missing_parent_asks_once() {
        // First refusal for a missing parent: ask. After a yes: it is an error, never a second question.
        assert!(asks_for_parent(&AddError::ParentMissing, false));
        assert!(!asks_for_parent(&AddError::ParentMissing, true));
        // Nothing else turns into a question.
        assert!(!asks_for_parent(&AddError::InsideRepository, false));
        assert!(!asks_for_parent(
            &AddError::ParentNotMade("x".into()),
            false
        ));
    }

    #[test]
    fn every_problem_has_words() {
        for problem in [
            Problem::Add(AddError::Branch),
            Problem::Add(AddError::Base),
            Problem::Add(AddError::Parent),
            Problem::Add(AddError::NoFolderName),
            Problem::Add(AddError::NotRepository),
            Problem::Add(AddError::ParentMissing),
            Problem::Add(AddError::ParentNotMade("mkdir: x".into())),
            Problem::Add(AddError::InsideRepository),
            Problem::Add(AddError::BranchExists),
            Problem::Add(AddError::BranchMissing),
            Problem::Add(AddError::TargetExists("/w/x".into())),
            Problem::Add(AddError::Git("fatal: x".into())),
            Problem::Add(AddError::Unknown("lost".into())),
            Problem::StartFailed("no".into()),
            Problem::CreatedNoShell("no".into()),
            Problem::NotWorktree,
            Problem::LoadFailed,
            Problem::Folder(Refused::NotAbsolute),
            Problem::Folder(Refused::Missing),
            Problem::Folder(Refused::Unchecked),
            Problem::Remove(RemoveError::NotWorktree),
            Problem::Remove(RemoveError::Git("fatal: x".into())),
            Problem::Remove(RemoveError::Unknown("lost".into())),
        ] {
            let w = words(&problem);
            assert!(
                w.key.starts_with("desktop.menu.")
                    || w.key.starts_with("desktop.remove.")
                    || w.key.starts_with("desktop.folder.")
                    || w.key.starts_with("manage.workspaceMenu.")
            );
        }
        // The reason a folder could not be made is shown as it is; an empty one shows nothing.
        let not_made = words(&Problem::Add(AddError::ParentNotMade("mkdir: x".into())));
        assert_eq!(
            (not_made.key, not_made.detail.as_deref()),
            ("desktop.menu.error.parentNotMade", Some("mkdir: x"))
        );
        assert!(
            words(&Problem::Add(AddError::ParentNotMade(String::new())))
                .detail
                .is_none()
        );
        let exists = words(&Problem::Add(AddError::TargetExists("/w/x".into())));
        assert_eq!(exists.detail.as_deref(), Some("/w/x"));
        // Git's own sentence is shown as it is; an empty one shows nothing.
        let git = words(&Problem::Add(AddError::Git("fatal: x".into())));
        assert_eq!(
            (git.key, git.detail.as_deref()),
            ("manage.workspaceMenu.failed", Some("fatal: x"))
        );
        assert!(
            words(&Problem::Add(AddError::Git(String::new())))
                .detail
                .is_none()
        );
        // An unknown result keeps the iOS app's two lines.
        assert_eq!(
            words(&Problem::Add(AddError::Unknown("x".into()))).more,
            Some("manage.workspaceMenu.unknown")
        );
        // A refused removal shows git's sentence as it is; an empty one shows nothing.
        let refused = words(&Problem::Remove(RemoveError::Git("fatal: dirty".into())));
        assert_eq!(
            (refused.key, refused.detail.as_deref()),
            ("desktop.remove.error.git", Some("fatal: dirty"))
        );
        assert!(
            words(&Problem::Remove(RemoveError::Git(String::new())))
                .detail
                .is_none()
        );
    }
}
