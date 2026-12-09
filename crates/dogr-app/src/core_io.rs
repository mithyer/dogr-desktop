//! The terminal view's way to its program: one attachment of a herdr-core connection, through the shared library
//! (`dogr_shell`).
//!
//! The library does the work of the old client: framing, credit, the automatic-input frame, the resize rules. This module
//! only says how the window asks for it ([`attach_options`]) and maps the view's small interface ([`TerminalIo`]) onto an
//! [`AttachmentHandle`].
use dogr_shell::herdr::Connection;
use dogr_shell::{
    AckMode, AttachMode, AttachOptions, AttachmentHandle, CallOptions, DisplayFacts, FileTransfer,
    Input, PaneId,
};
use dogr_term::paste::Upload;
use dogr_term::view::TerminalIo;
use std::sync::Arc;
use std::time::Duration;

/// How long the core may take to send one file to another machine (`terminal.put`).
const PUT_TIMEOUT: Duration = Duration::from_secs(60);

/// Lines of scrollback the first paint of a terminal includes (the same as before the library).
pub const HISTORY_LINES: usize = 2000;

/// Credit given to the core at attach, on top of its own 256 KiB, in bytes: a burst of output waits in the window's queue
/// (bounded by the library's in-flight budget) and not in the core. Without it a program that redraws more than about
/// 10 MiB at once makes the core send a fresh repaint, which loses pictures. The same value as before the library.
pub const VIEWER_CREDIT: usize = 32 << 20;

/// How the window attaches every terminal.
///
/// Credit goes back to the core only when the view has fed the bytes to its screen ([`AckMode::Explicit`]), so a slow
/// screen holds the output back instead of letting a queue grow. The colours are not told (the core keeps what it has,
/// see `docs/design.md`); the cell size is told later ([`TerminalIo::cell_size`]).
///
/// # Returns
/// The options for [`Connection::attach`](dogr_shell::herdr::Connection::attach).
// TEST:core_io::tests[the_window_attaches_with_history_extra_credit_and_explicit_acknowledgement]
pub fn attach_options() -> AttachOptions {
    AttachOptions {
        mode: AttachMode::Control,
        history_lines: HISTORY_LINES,
        extra_credit: VIEWER_CREDIT,
        ack: AckMode::Explicit,
        display: DisplayFacts::default(),
    }
}

/// One attached terminal of a connection, as the terminal view sees it.
pub struct CoreIo {
    /// The attachment's calls: input, resize, focus, acknowledgements. A handle never keeps the stream open; the pane that
    /// owns it detaches when it goes.
    pub handle: AttachmentHandle,
    /// The connection to herdr-core (for sending a file beside the terminal).
    pub connection: Connection,
    /// The terminal.
    pub pane: PaneId,
    /// Whether the terminal runs on another machine, so that a pasted file must be sent there first.
    pub remote: bool,
}

/// Sends one local file to the machine a terminal runs on, with `terminal.put`, and returns the path it has there.
///
/// It blocks until the core answers, so it runs on a background thread (the view's paste does that). A lost reply is not
/// asked again: the file may have been written, and the person is told that it failed.
// TEST:tests/put_file.rs[a_file_put_beside_a_terminal_lands_with_its_bytes] (live, `--ignored`)
///
/// # Parameters
/// - `connection`: the connection to the core.
/// - `pane`: the terminal.
/// - `path`: the local file.
///
/// # Returns
/// The file's path on the terminal's machine, or why it could not be sent.
pub fn put_file(
    connection: &Connection,
    pane: &PaneId,
    path: &std::path::Path,
) -> Result<String, String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the file has no name")?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    connection
        .put_file(pane, name, &bytes, CallOptions::with_timeout(PUT_TIMEOUT))
        .map_err(|e| e.to_string())
}

/// A cell size in pixels as the wire carries it (16 bits), or `None` when it does not fit: a size that cannot be said is
/// left out, never cut.
///
/// # Parameters
/// - `width`, `height`: the cell in device pixels.
// TEST:core_io::tests[a_cell_size_that_does_not_fit_is_left_out]
pub(crate) fn cell_px(width: u32, height: u32) -> Option<(u16, u16)> {
    Some((u16::try_from(width).ok()?, u16::try_from(height).ok()?))
}

impl TerminalIo for CoreIo {
    // An attachment that ended refuses input; the pane already shows why it ended, so the refusal is dropped here.
    fn input(&self, bytes: &[u8]) {
        let _ = self.handle.send(Input::Bytes(bytes.to_vec()));
    }
    fn automatic_input(&self, bytes: &[u8]) {
        let _ = self.handle.send_automatic(bytes);
    }
    fn credit(&self, n: usize) {
        // The view calls this after it has fed the bytes to its screen: this is the explicit acknowledgement.
        self.handle.acknowledge(n);
    }
    fn resize(&self, cols: u16, rows: u16) {
        // The library refuses a zero size; a first paint before the window has a size must not even ask.
        if cols == 0 || rows == 0 {
            return;
        }
        let _ = self.handle.resize(cols, rows);
    }
    fn focus(&self, focused: bool) {
        // The core counts "gained focus" as being active, which gives this window the size of a shared terminal.
        let _ = self.handle.set_focus(focused);
    }
    fn cell_size(&self, width: u32, height: u32) {
        // Only the cell: the fields left empty keep what the core was given at attach.
        let Some(cell_px) = cell_px(width, height) else {
            return;
        };
        let _ = self.handle.set_display_facts(&DisplayFacts {
            cell_px: Some(cell_px),
            ..DisplayFacts::default()
        });
    }
    fn uploader(&self) -> Option<Upload> {
        if !self.remote {
            return None;
        }
        let connection = self.connection.clone();
        let pane = self.pane.clone();
        Some(Arc::new(move |path| put_file(&connection, &pane, path)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_attaches_with_history_extra_credit_and_explicit_acknowledgement() {
        let options = attach_options();
        assert_eq!(options.mode, AttachMode::Control);
        assert_eq!(options.history_lines, 2000);
        assert_eq!(options.extra_credit, 32 << 20);
        assert_eq!(options.ack, AckMode::Explicit);
        assert_eq!(options.display, DisplayFacts::default());
    }

    #[test]
    fn a_cell_size_that_does_not_fit_is_left_out() {
        assert_eq!(cell_px(18, 36), Some((18, 36)));
        assert_eq!(cell_px(65_535, 1), Some((65_535, 1)));
        assert_eq!(cell_px(65_536, 1), None);
        assert_eq!(cell_px(1, 70_000), None);
    }
}
