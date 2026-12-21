//! What the desktop adds around herdr-core (`hc`): which `hc` to run and how to find or install it, what a screen derives
//! from the library's world, and the programs that run on a machine through `machine.exec` (git, agents, worktrees).
//!
//! The connection itself (framing, calls, terminal streams, the watch of the world) is the library's work
//! (`dogr-shell`); [`link`] opens it on `hc connect` and [`feed`] carries what its watch learns to the screens.

pub mod agents;
/// The clipboard of another machine, kept in `~/.dogr/clipboard` there and reached through `machine.exec`.
pub mod clipboard;
/// Whether a running core can serve this app (generation, oldest version, methods).
pub mod compat;
pub mod core_bin;
/// Finding the dogr-backend program (`dgrn`), the way `core_bin` finds `hc`.
pub mod dgrn_bin;
pub mod exec;
/// What a screen derives from a pane of the library's world (agent, status, folder, grid).
pub mod facts;
/// The library's watch of the world, carried to the screens as one channel of updates.
pub mod feed;
pub mod folder;
pub mod git;
pub mod install;
/// How the window reaches herdr-core: `hc connect` opened as a `dogr_shell` connection.
pub mod link;
pub use link::Launch;
pub mod scratch;
pub mod update;

/// Machines, spaces and panes as plain data (the grouping Collie uses).
pub mod machines;
pub mod programs;
pub mod read_file;
pub mod worktree;
