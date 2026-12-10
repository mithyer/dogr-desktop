//! The calls that change a Rex server's layout: start a terminal, split a window, open a window, move a divider and
//! swap two blocks, through the shared library (`dogr_shell`).
//!
//! Attaching to a terminal is not here: every backend is attached by [`crate::attached_io`], which asks the backend what
//! it can do instead of naming it.
use crate::identity;
use crate::rex_layout;
use crate::store::SplitDir;
use dogr_shell::live::{Live, StartOptions, Terminal};
use dogr_shell::rex::{Placement, RexLive, Side as PlaceSide};
use dogr_shell::{CallOptions, PaneId, ScopedMachineId};

/// Starts a terminal on a Rex server: a session of its own with one shell. Rex starts its own shell, so no program,
/// folder or labels are sent.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `machine`: the server's machine.
///
/// # Returns
/// The new pane's key, or the server's words.
// TEST:tests/rex_live.rs (needs a scratch Rex server, run with --ignored)
pub fn start_terminal(live: &RexLive, machine: &ScopedMachineId) -> Result<String, String> {
    let mut options = StartOptions::new();
    options.machine = Some(machine.clone());
    match live.start(&options, CallOptions::default()) {
        Ok(Terminal::Rex { block, .. }) => {
            Ok(identity::pane_key(&PaneId::new(machine.clone(), block)))
        }
        Ok(_) => Err("the server started another kind of terminal".to_owned()),
        // The whole chain of reasons: the outer words alone are only the name of the call.
        Err(why) => Err(format!("{why:#}")),
    }
}

/// Splits a Rex window: starts a shell next to a block, in the direction the person chose.
///
/// With Rex the server owns the layout, so this is one call that both starts the terminal and puts it in the layout.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `machine`: the server's machine.
/// - `session`: the session (workspace) that holds the block.
/// - `anchor`: the block the new one goes beside (the focused pane's).
/// - `dir`: right (side by side) or down (one above the other); the new terminal goes to the right or below.
///
/// # Returns
/// The new pane's key, or the server's words.
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn split_terminal(
    live: &RexLive,
    machine: &ScopedMachineId,
    session: &str,
    anchor: &str,
    dir: SplitDir,
) -> Result<String, String> {
    let placement = Placement::even(rex_layout::axis_of(dir), PlaceSide::After);
    live.split_block(session, anchor, placement, CallOptions::default())
        .map(|block| identity::pane_key(&PaneId::new(machine.clone(), block)))
        .map_err(|why| format!("{why:#}"))
}

/// Opens a new window in a Rex session, with one shell in it (a new tab group of the workspace).
///
/// # Parameters
/// - `live`: the server's connection.
/// - `machine`: the server's machine.
/// - `session`: the session (workspace) the window is opened in.
///
/// # Returns
/// The key of the shell's pane, or the server's words.
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn new_window_terminal(
    live: &RexLive,
    machine: &ScopedMachineId,
    session: &str,
) -> Result<String, String> {
    live.new_window(session, CallOptions::default())
        .map(|opened| identity::pane_key(&PaneId::new(machine.clone(), opened.block)))
        .map_err(|why| format!("{why:#}"))
}

/// Moves a divider: asks the server to give the first side of a split another share.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `session`: the session (workspace) that holds the panes.
/// - `border`: the split, named by a pane on each side (see [`rex_layout::border_at`]).
/// - `ratio`: the share of the first side, between 0 and 1.
///
/// # Returns
/// `Ok` when the server did it, or the server's words (also for a pane key that is not a pane's).
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn resize_split(
    live: &RexLive,
    session: &str,
    border: &rex_layout::Border,
    ratio: f32,
) -> Result<(), String> {
    let (Some(before), Some(after)) = (
        identity::parse_pane_key(&border.before),
        identity::parse_pane_key(&border.after),
    ) else {
        return Err("the divider is between panes that have no key".to_owned());
    };
    live.resize_split(
        session,
        border.axis,
        &before.0.native,
        &after.0.native,
        ratio,
        CallOptions::default(),
    )
    .map_err(|why| format!("{why:#}"))
}

/// Swaps the places of two blocks of a Rex window.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `session`: the session (workspace) that holds both.
/// - `first`: one pane's key.
/// - `second`: the other pane's key.
///
/// # Returns
/// `Ok` when the server did it, or the server's words.
// TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
pub fn swap_terminals(
    live: &RexLive,
    session: &str,
    first: &str,
    second: &str,
) -> Result<(), String> {
    let (Some(first), Some(second)) = (
        identity::parse_pane_key(first),
        identity::parse_pane_key(second),
    ) else {
        return Err("a pane has no key".to_owned());
    };
    live.swap_blocks(
        session,
        &first.0.native,
        &second.0.native,
        CallOptions::default(),
    )
    .map_err(|why| format!("{why:#}"))
}
