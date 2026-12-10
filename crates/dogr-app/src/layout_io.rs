//! The calls that change a layout the backend owns: split a window, open a window, move a divider and swap two terminals,
//! through the library's one layout command (`Terminals::layout`).
//!
//! A backend either owns the arrangement of its terminals (a Rex server) or does not (herdr-core: the layout is a
//! document the window writes itself, see `store/layout.rs`). [`can_edit`] tells which, from what the connection answers
//! and never from its name. Attaching to a terminal is not here: every backend is attached by [`crate::attached_io`].
use crate::backend;
use crate::identity;
use crate::rex_layout;
use crate::store::SplitDir;
use dogr_shell::commands::{
    CommandName, LayoutAction, LayoutPlacement, LayoutResult, LayoutSide, Terminals,
};
use dogr_shell::live::Terminal;
use dogr_shell::{CallOptions, ScopedMachineId};

/// Whether a connection arranges its terminals itself, so that a split, a swap or a divider is a call to it.
///
/// # Parameters
/// - `terminals`: the handle of the connection.
///
/// # Returns
/// `true` when the backend answers the `layout` command.
pub fn can_edit(terminals: &dyn Terminals) -> bool {
    terminals.supports(CommandName::Layout)
}

/// Where the new terminal of a split goes: after the anchor (right of it or below it), with an even share.
///
/// # Parameters
/// - `dir`: right (side by side) or down (one above the other).
// TEST:layout_io::tests[a_placement_is_even_and_after]
fn placement(dir: SplitDir) -> LayoutPlacement {
    LayoutPlacement {
        axis: rex_layout::axis_of(dir),
        side: LayoutSide::After,
        ratio: None,
    }
}

/// Reads the pane key of the terminal a layout change started.
///
/// # Parameters
/// - `result`: what the backend answered.
/// - `machine`: the machine the terminal was started on.
///
/// # Returns
/// The new pane's key, or words saying the answer had no new terminal.
// TEST:layout_io::tests[a_started_terminal_becomes_a_pane_key]
fn started_key(result: &LayoutResult, machine: &ScopedMachineId) -> Result<String, String> {
    result
        .started()
        .and_then(|terminal| backend::pane_of(terminal, machine))
        .map(|pane| identity::pane_key(&pane))
        .ok_or_else(|| "the backend started no terminal".to_owned())
}

/// Splits a window: starts a shell next to a terminal, in the direction the person chose.
///
/// With a backend that owns the layout this is one call that both starts the terminal and puts it in the layout.
///
/// # Parameters
/// - `terminals`: the handle of the connection.
/// - `machine`: the machine the terminal is on.
/// - `anchor`: the terminal the new one goes beside (the focused pane's).
/// - `dir`: right (side by side) or down (one above the other); the new terminal goes to the right or below.
///
/// # Returns
/// The new pane's key, or the backend's words.
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn split_terminal(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    anchor: &Terminal,
    dir: SplitDir,
) -> Result<String, String> {
    let action = LayoutAction::Split {
        anchor: anchor.clone(),
        placement: placement(dir),
    };
    let result = terminals
        .layout(&action, CallOptions::default())
        .map_err(|why| format!("{why:#}"))?;
    started_key(&result, machine)
}

/// Opens a new window (a tab group of the workspace) with one shell in it.
///
/// # Parameters
/// - `terminals`: the handle of the connection.
/// - `machine`: the machine the workspace is on.
/// - `member`: any terminal of the workspace (the backend finds the session through it).
///
/// # Returns
/// The key of the shell's pane, or the backend's words.
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn new_window_terminal(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    member: &Terminal,
) -> Result<String, String> {
    let action = LayoutAction::NewWindow {
        terminal: member.clone(),
    };
    let result = terminals
        .layout(&action, CallOptions::default())
        .map_err(|why| format!("{why:#}"))?;
    started_key(&result, machine)
}

/// Moves a divider: asks the backend to give the first side of a split another share.
///
/// # Parameters
/// - `terminals`: the handle of the connection.
/// - `before`: a terminal on the left or upper side of the border.
/// - `after`: a terminal on the right or lower side.
/// - `border`: the split (its direction and the share the first side gets, see [`rex_layout::border_at`]).
///
/// # Returns
/// `Ok` when the backend did it, or the backend's words.
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn resize_split(
    terminals: &dyn Terminals,
    before: &Terminal,
    after: &Terminal,
    border: &rex_layout::Border,
) -> Result<(), String> {
    let action = LayoutAction::Resize {
        before: before.clone(),
        after: after.clone(),
        axis: border.axis,
        ratio: border.ratio,
    };
    terminals
        .layout(&action, CallOptions::default())
        .map(|_| ())
        .map_err(|why| format!("{why:#}"))
}

/// Swaps the places of two terminals of a window.
///
/// # Parameters
/// - `terminals`: the handle of the connection.
/// - `first`: one terminal.
/// - `second`: the other terminal.
///
/// # Returns
/// `Ok` when the backend did it, or the backend's words.
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn swap_terminals(
    terminals: &dyn Terminals,
    first: &Terminal,
    second: &Terminal,
) -> Result<(), String> {
    let action = LayoutAction::Swap {
        first: first.clone(),
        second: second.clone(),
    };
    terminals
        .layout(&action, CallOptions::default())
        .map(|_| ())
        .map_err(|why| format!("{why:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::model::Axis;

    #[test]
    fn a_placement_is_even_and_after() {
        let right = placement(SplitDir::Right);
        assert_eq!(right.axis, Axis::Horizontal);
        assert_eq!(right.side, LayoutSide::After);
        assert_eq!(right.ratio, None, "an even split names no share");
        assert_eq!(placement(SplitDir::Down).axis, Axis::Vertical);
    }

    #[test]
    fn a_started_terminal_becomes_a_pane_key() {
        let machine = ScopedMachineId::new(
            dogr_shell::ConnectionId::new("rex:a"),
            dogr_shell::MachineId::new("m"),
        );
        let started = LayoutResult::Split {
            terminal: Terminal::Rex {
                session: "s".to_owned(),
                block: "b2".to_owned(),
            },
        };
        let key = started_key(&started, &machine).expect("a key");
        let pane = identity::parse_pane_key(&key).expect("a pane key");
        assert_eq!(pane.0.native, "b2");
        // A change that starts nothing (a swap) has no pane to name.
        assert!(started_key(&LayoutResult::Swap, &machine).is_err());
    }
}
