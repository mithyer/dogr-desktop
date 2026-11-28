//! What the two "new" pop-ups offer (step G6 of `docs/design.md`): the header's "new workspace" page and the card's
//! "add to workspace" menu. Pure decisions only, no drawing, so that they are tested without a window; the drawing is
//! in `ui/new_area.rs`.
// TEST:menu::tests (this file)
use crate::workspaces::space_folder;
use dogr_hc::git::{GitFacts, Worktree};
use dogr_hc::worktree::AddError;
use dogr_hc::world::Space;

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
pub fn known_folders(spaces: &[Space]) -> Vec<String> {
    let mut folders: Vec<String> = spaces
        .iter()
        .map(space_folder)
        .filter(|f| !f.is_empty())
        .collect();
    folders.sort();
    folders.dedup();
    folders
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

/// The workspace of a machine that is already in a folder.
///
/// # Parameters
/// - `spaces`: the machine's workspaces.
/// - `folder`: the folder.
///
/// # Returns
/// The id of the first workspace whose folder is exactly that one.
// TEST:menu::tests[a_folder_that_is_open_is_found]
pub fn space_in<'a>(spaces: &'a [Space], folder: &str) -> Option<&'a Space> {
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
            AddError::InsideRepository => Words::key("desktop.menu.error.inside"),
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
    }
}

#[cfg(test)]
mod tests {
    use super::{Gate, Problem, gate, known_folders, openable, space_in, words};
    use dogr_hc::git::{GitFacts, Worktree};
    use dogr_hc::worktree::AddError;
    use dogr_hc::world::{Space, Tab};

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
    fn space(id: &str, folder: &str) -> Space {
        Space {
            id: id.into(),
            label: id.into(),
            named: false,
            folder: folder.into(),
            tabs: Vec::<Tab>::new(),
        }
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
    fn a_folder_that_is_open_is_found() {
        let spaces = [space("a", "/x"), space("b", "/y")];
        assert_eq!(space_in(&spaces, "/y").map(|s| s.id.as_str()), Some("b"));
        assert!(space_in(&spaces, "/q").is_none());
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
            Problem::Add(AddError::InsideRepository),
            Problem::Add(AddError::TargetExists("/w/x".into())),
            Problem::Add(AddError::Git("fatal: x".into())),
            Problem::Add(AddError::Unknown("lost".into())),
            Problem::StartFailed("no".into()),
            Problem::CreatedNoShell("no".into()),
            Problem::NotWorktree,
            Problem::LoadFailed,
        ] {
            let w = words(&problem);
            assert!(
                w.key.starts_with("desktop.menu.") || w.key.starts_with("manage.workspaceMenu.")
            );
        }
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
    }
}
