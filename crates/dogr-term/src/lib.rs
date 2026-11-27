//! The terminal: libghostty screen state (from `ghostty-sys`) and its drawing on GPUI.
//!
//! Planned source: herdr-app `src/vt.rs` and `src/terminal.rs` (Apache-2.0, listed in NOTICE).
//! What exists so far is the part of the drawing that herdr-app only gets through patches of its
//! own GPUI copy, rebuilt here on the public API of `gpui-fast`.

pub mod cell_metrics;
pub mod cell_positions;
// Copied from herdr-app (not rustfmt-formatted there); kept as it is so a later diff against upstream stays small.
#[rustfmt::skip]
pub mod sprites;
