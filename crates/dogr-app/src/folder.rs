//! The page that changes a workspace's folder: what it offers and what it accepts, as plain data (no GPUI).
//!
//! The folder of a workspace is what git is asked about, where new terminals and agents of its card start and how a
//! worktree finds its card. The core's layout document holds it, but that document is shared with herdr-app, so Dogr
//! keeps the person's own folder in `workspace.json` (see [`crate::store`]) and lays it over every world that arrives.
// TEST:folder::tests (this file)

use dogr_hc::git::askable;
use dogr_shell::Workspace;

use crate::world_view::{PaneView, WorkspaceView};

/// What the text typed in the page means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Go back to the folder the core gives (an empty field, or the core's own folder typed again).
    Original,
    /// Use this folder (a plain absolute path).
    Folder(String),
}

/// Why the typed text cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It is not an absolute path (or has a line break); `~` and relative paths are not expanded.
    NotAbsolute,
    /// The machine says there is no such folder.
    Missing,
    /// The machine could not be asked (it does not answer, or the time ran out).
    Unchecked,
}

/// The folders the page offers: where the panes of the workspace are now, each once, in the order the panes are shown.
///
/// # Parameters
/// - `space`: the workspace.
///
/// # Returns
/// The distinct folders of its panes that can be used (absolute ones); a pane with no folder known adds nothing.
// TEST:folder::tests[the_panes_offer_their_folders_once_each_in_order]
pub fn pane_folders(space: &Workspace) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pane in space.panes() {
        let cwd = pane.facts().cwd;
        if askable(cwd) && !out.iter().any(|f| f == cwd) {
            out.push(cwd.to_owned());
        }
    }
    out
}

/// Reads what was typed in the folder field.
///
/// # Parameters
/// - `text`: the field's text.
/// - `original`: the folder the core gives the workspace (what [`Choice::Original`] goes back to).
///
/// # Returns
/// What to do with it, or [`Refused::NotAbsolute`] when it cannot be a folder. Spaces around it and slashes at its end are
/// dropped (`/a/b/` is `/a/b`); the root `/` stays.
// TEST:folder::tests[an_empty_field_or_the_original_goes_back, a_path_must_be_absolute, the_end_of_a_path_is_tidied]
pub fn parse(text: &str, original: &str) -> Result<Choice, Refused> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Choice::Original);
    }
    if !askable(text) {
        return Err(Refused::NotAbsolute);
    }
    let tidy = match text.trim_end_matches('/') {
        "" => "/",
        shorter => shorter,
    };
    if tidy == original.trim_end_matches('/') && !original.is_empty() {
        return Ok(Choice::Original);
    }
    Ok(Choice::Folder(tidy.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_hc::facts::AgentStatus;

    /// A workspace whose tabs hold one pane per given folder, one tab for each.
    fn space(folders: &[&str]) -> Workspace {
        t::space(
            "sp",
            "",
            folders
                .iter()
                .map(|f| {
                    t::tab(
                        "tb",
                        vec![t::pane("this", "t", "shell", AgentStatus::Unknown, f)],
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn the_panes_offer_their_folders_once_each_in_order() {
        let offered = pane_folders(&space(&["/b", "/a", "/b", "", "relative", "~/x"]));
        // Only absolute folders, each once, in the order of the panes (not sorted: the first pane's folder leads).
        assert_eq!(offered, ["/b", "/a"]);
        assert!(pane_folders(&space(&[])).is_empty());
    }

    #[test]
    fn an_empty_field_or_the_original_goes_back() {
        assert_eq!(parse("", "/core"), Ok(Choice::Original));
        assert_eq!(parse("   ", "/core"), Ok(Choice::Original));
        assert_eq!(parse("/core", "/core"), Ok(Choice::Original));
        assert_eq!(parse("/core/", "/core"), Ok(Choice::Original));
        // With no original (the core gave none) a typed folder is a choice, never "the original".
        assert_eq!(parse("/a", ""), Ok(Choice::Folder("/a".into())));
    }

    #[test]
    fn a_path_must_be_absolute() {
        for bad in ["a/b", "~/work", "./x", "/a\nb", "c:\\x"] {
            assert_eq!(parse(bad, "/core"), Err(Refused::NotAbsolute), "{bad}");
        }
    }

    #[test]
    fn the_end_of_a_path_is_tidied() {
        assert_eq!(parse("  /a/b/  ", "/c"), Ok(Choice::Folder("/a/b".into())));
        assert_eq!(parse("/a//", "/c"), Ok(Choice::Folder("/a".into())));
        assert_eq!(parse("/", "/c"), Ok(Choice::Folder("/".into())));
        assert_eq!(parse("///", "/c"), Ok(Choice::Folder("/".into())));
    }
}
