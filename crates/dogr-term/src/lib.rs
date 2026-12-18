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

// Copied from herdr-app (not rustfmt-formatted there); kept as it is so a later diff against upstream stays small.
// The clippy lints below fire only in copied code; they are allowed here instead of editing the copy.
#[rustfmt::skip]
pub mod keys;
#[rustfmt::skip]
pub mod links;
#[rustfmt::skip]
#[allow(clippy::missing_transmute_annotations, clippy::type_complexity, clippy::too_many_arguments)]
pub mod vt;
#[rustfmt::skip]
#[allow(clippy::precedence)]
pub mod win32_keys;

/// The folder tests put their scratch data in: `DOGR_TEST_TMPDIR` if set, else the system temp folder.
/// DOGR: replaces herdr-app's `test_tmp` (`HERDR_TEST_TMPDIR`, else /var/tmp), which the copied link tests call.
#[cfg(test)]
pub(crate) fn test_tmp() -> std::path::PathBuf {
    std::env::var_os("DOGR_TEST_TMPDIR").map_or_else(std::env::temp_dir, Into::into)
}

// Our own code (not copied): drawing a `vt::Frame` on gpui-fast, the pure helpers of pointer and wheel input
// (ported from herdr-app, see the module doc) and the GPUI view that wires them to events.
pub mod backlog;
pub mod history;
pub mod images;
pub mod input;
pub mod paint;
pub mod paste;
pub mod pattern;
pub mod pictures;
pub mod read_pictures;
pub mod restore;
pub mod scrollbar;
pub mod settle;
pub mod view;

/// The bundled terminal font (JetBrains Mono, SIL Open Font License, see `assets/fonts`).
pub mod fonts {
    /// The regular face (a variable font: bold is a weight of the same file).
    pub const REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf");
    /// The italic face.
    pub const ITALIC: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Italic-Variable.ttf");
    /// The family name both files register under.
    pub const FAMILY: &str = "JetBrains Mono";
}
