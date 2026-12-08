//! The client of herdr-core (`hc`): one framed connection through `hc connect`,
//! JSON-RPC on channel 0 and terminal byte streams on their own channels.
//!
//! Planned source: herdr-app `src/hc.rs` and `src/core_bin.rs` (Apache-2.0, listed in NOTICE).

// Copied from herdr-app (not rustfmt-formatted there); kept as it is so a later diff against upstream stays small.
#[rustfmt::skip]
pub mod hc;
pub use hc::*;

pub mod agents;
/// Whether a running core can serve this app (generation, oldest version, methods).
pub mod compat;
pub mod core_bin;
pub mod exec;
/// What a screen derives from a pane of the library's world (agent, status, folder, grid).
pub mod facts;
pub mod folder;
pub mod git;
pub mod install;
/// Versioned transport for Dogr's own workspace layout.
pub mod layout;
/// How the window reaches herdr-core: `hc connect` opened as a `dogr_shell` connection.
pub mod link;
pub mod scratch;
pub mod update;

/// Machines, spaces and panes as plain data (the grouping Collie uses).
pub mod machines;
pub mod programs;
pub mod watch;
pub mod worktree;
pub mod world;
