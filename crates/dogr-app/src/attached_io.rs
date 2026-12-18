//! The terminal view's way to its program, the same for every backend: one attachment of a connection's [`Handle`]
//! (`dogr_shell::commands::Terminals`, which extends `Live`).
//!
//! There used to be one object for herdr-core (`CoreIo`) and one for Rex (`RexIo`), and the window chose between them by
//! the name of the backend. What differed was never the name, it was what the backend itself says:
//!
//! - **Who owns the terminal's size.** A Rex terminal has one explicit owner. Asking to own it is a call of its own
//!   (`AttachmentHandle::claim_size`), which a backend without such an owner (herdr-core) answers with
//!   `OwnershipOutcome::Unsupported` and sends nothing. [`open`] makes that call once, and [`AttachedIo`] follows the answer:
//!   an explicit owner is claimed when the window gains the focus or the person clicks the screen, and a backend without one
//!   is told the focus instead (herdr-core counts "gained focus" as being active, which gives this window the size of a
//!   shared terminal).
//! - **What the first item is.** A backend that declares `Capability::RestoreSnapshot` (Rex) starts every attachment with the
//!   terminal's state, so [`open`] waits for it and hands it over ([`Opened::restore`]); the others replay output and the
//!   screen starts blank.
//! - **Whether a file can be sent beside the terminal.** `Terminals::supports(CommandName::Put)` says so; a pasted file is
//!   sent only for a terminal that runs on another machine.
//!
//! This module has no GPUI code, so the rules above are unit tested without a window.
// TEST:attached_io::tests (this file)
use crate::backend::Handle;
use crate::i18n::t;
use crate::pump;
use dogr_shell::commands::{CommandName, Terminals};
use dogr_shell::live::Terminal;
use dogr_shell::{
    AckMode, AttachMode, AttachOptions, Attachment, AttachmentHandle, CallOptions, Capability,
    DisplayFacts, Input, OwnershipOutcome, Restore, Size, SizeClaim, StreamItem,
};
use dogr_term::paste::Upload;
use dogr_term::view::TerminalIo;
use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

/// How long the backend may take to send one file to another machine (`terminal.put`).
const PUT_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a new attachment may take to send the state of its terminal (the first thing a snapshot backend sends).
const STATE_WAIT: Duration = Duration::from_secs(20);

/// Lines of scrollback the first paint of a terminal includes (the same as before the library).
pub const HISTORY_LINES: usize = 2000;

/// Credit given to the backend at attach, on top of its own 256 KiB, in bytes: a burst of output waits in the window's queue
/// (bounded by the library's in-flight budget) and not in the core. Without it a program that redraws more than about
/// 10 MiB at once makes the core send a fresh repaint, which loses pictures. The same value as before the library.
pub const VIEWER_CREDIT: usize = 32 << 20;

/// How the window attaches every terminal.
///
/// Credit goes back to the backend only when the view has fed the bytes to its screen ([`AckMode::Explicit`]), so a slow
/// screen holds the output back instead of letting a queue grow. The colours are not told (the core keeps what it has,
/// see `docs/design.md`); the cell size is told later ([`TerminalIo::cell_size`]).
///
/// # Returns
/// The options for `Live::attach`.
// TEST:attached_io::tests[the_window_attaches_with_history_extra_credit_and_explicit_acknowledgement]
pub fn attach_options() -> AttachOptions {
    AttachOptions {
        mode: AttachMode::Control,
        history_lines: HISTORY_LINES,
        extra_credit: VIEWER_CREDIT,
        ack: AckMode::Explicit,
        display: DisplayFacts::default(),
    }
}

/// What the window does when its view gains or loses the keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnFocus {
    /// Tell the backend (herdr-core counts "gained focus" as being active and gives this window the size).
    Tell(bool),
    /// Take the size back (a backend whose size has an explicit owner).
    Claim,
    /// Nothing: losing the focus gives the size up to nobody.
    Nothing,
}

/// What to do on a focus change.
///
/// # Parameters
/// - `explicit_size`: whether the size of the terminal has an explicit owner (see the module's description).
/// - `focused`: whether the view has the focus now.
// TEST:attached_io::tests[focus_claims_an_explicit_size_and_is_told_to_the_others]
fn on_focus(explicit_size: bool, focused: bool) -> OnFocus {
    match (explicit_size, focused) {
        (true, true) => OnFocus::Claim,
        (true, false) => OnFocus::Nothing,
        (false, focused) => OnFocus::Tell(focused),
    }
}

/// What to do when claiming the terminal's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnClaim {
    /// Tell the backend this view has focus (backends without explicit size ownership, such as herdr-core).
    Focus,
    /// Take explicit ownership of the size and send this window's grid again.
    ClaimAndResize,
}

/// What to do on an explicit size claim ("Take size" or gaining focus with an explicit owner).
///
/// # Parameters
/// - `explicit_size`: whether the size of the terminal has an explicit owner.
// TEST:attached_io::tests[claim_focuses_non_explicit_backends_and_takes_explicit_ones]
fn on_claim(explicit_size: bool) -> OnClaim {
    if explicit_size {
        OnClaim::ClaimAndResize
    } else {
        OnClaim::Focus
    }
}

/// One attached terminal of any backend, as the terminal view sees it.
pub struct AttachedIo {
    /// The attachment's calls: input, resize, focus, ownership of the size, acknowledgements. A handle never keeps the
    /// stream open; the pane that owns it detaches when it goes.
    handle: AttachmentHandle,
    /// Whether the terminal's size has an explicit owner that this window can claim (the backend said so when [`open`]
    /// claimed it).
    explicit_size: bool,
    /// The last grid the view said the program has. After this window takes an explicit size back, the program is told it
    /// again, because the owner's size is the one it last sent and another controller may have changed it since.
    grid: Cell<(u16, u16)>,
    /// Sends a pasted file to the terminal's machine, or `None` for a terminal that needs none (it runs on this computer,
    /// or the backend cannot).
    upload: Option<Upload>,
}

impl AttachedIo {
    /// Wraps an attachment's handle.
    ///
    /// # Parameters
    /// - `handle`: the handle of the attachment.
    /// - `explicit_size`: whether the size has an explicit owner ([`Opened::explicit_size`]).
    /// - `upload`: the sender of pasted files ([`Opened::upload`]), or `None`.
    pub fn new(
        handle: AttachmentHandle,
        explicit_size: bool,
        upload: Option<Upload>,
    ) -> AttachedIo {
        AttachedIo {
            handle,
            explicit_size,
            grid: Cell::new((0, 0)),
            upload,
        }
    }

    /// Makes this window the owner of the terminal's size, taking it from the present owner at once.
    ///
    /// The answer is dropped: an attachment that ended refuses the call, and the pane already shows why it ended.
    pub fn take_ownership(&self) {
        let _ = self.handle.claim_size(SizeClaim::Take);
    }
}

impl TerminalIo for AttachedIo {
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
        self.grid.set((cols, rows));
        // With an explicit owner the answer says "not the owner" while another controller has the size: the view then waits
        // for the owner's resize and the app's note tells the person how to take the size back.
        let _ = self.handle.resize(cols, rows);
    }
    fn focus(&self, focused: bool) {
        match on_focus(self.explicit_size, focused) {
            OnFocus::Tell(focused) => {
                let _ = self.handle.set_focus(focused);
            }
            // As with herdr-core, the window that was looked at last decides the size: gaining the focus takes it back.
            OnFocus::Claim => self.claim_size(),
            OnFocus::Nothing => {}
        }
    }
    fn claim_size(&self) {
        match on_claim(self.explicit_size) {
            // Backends without an explicit size owner (`herdr-core`) treat focus as the active-window signal: reassert
            // focus before `TerminalView::take_size` re-sends the grid.
            OnClaim::Focus => {
                let _ = self.handle.set_focus(true);
            }
            OnClaim::ClaimAndResize => {
                self.take_ownership();
                // Owning the size is not having it: the owner's size is told again, so the program has this window's grid.
                let (cols, rows) = self.grid.get();
                if cols != 0 && rows != 0 {
                    let _ = self.handle.resize(cols, rows);
                }
            }
        }
    }
    fn cell_size(&self, width: u32, height: u32) {
        // Only the cell: the fields left empty keep what the backend was given at attach.
        let Some(cell_px) = cell_px(width, height) else {
            return;
        };
        let _ = self.handle.set_display_facts(&DisplayFacts {
            cell_px: Some(cell_px),
            ..DisplayFacts::default()
        });
    }
    fn uploader(&self) -> Option<Upload> {
        self.upload.clone()
    }
}

/// What an attach brings back, ready to build the terminal's screen and its way to the program.
pub struct Opened {
    /// The attachment: its items are the terminal's output, and dropping it leaves the terminal (the program keeps running).
    pub attachment: Attachment,
    /// The terminal's state as the backend sent it first, for a backend that declares `Capability::RestoreSnapshot`; `None`
    /// for one that replays output (the screen then starts blank and the output fills it).
    pub restore: Option<Restore>,
    /// Whether the terminal's size has an explicit owner that this window now holds the claim of ([`AttachedIo::new`]).
    pub explicit_size: bool,
    /// The sender of pasted files for this terminal, or `None` (see [`AttachedIo::new`]).
    pub upload: Option<Upload>,
}

/// Attaches to a terminal through its connection's handle, as the window always does.
///
/// The window takes the size at once when the backend has an explicit owner of it (the person is looking at it, as with
/// herdr-core, where the window that was active last decides); the answer is dropped, because an attachment that cannot own
/// the size still shows the terminal. A backend that starts from a snapshot is then waited for until it has sent it.
///
/// It blocks while the backend answers, so it runs on the background executor.
///
/// # Parameters
/// - `handle`: the connection's handle.
/// - `terminal`: the terminal's address on that backend (`crate::backend::terminal_of`).
/// - `grid`: the grid the attach asks for, as (columns, rows).
/// - `remote`: whether the terminal runs on another machine than this computer, so that a pasted file must be sent there
///   first (it is sent only when the backend can).
///
/// # Returns
/// What the attach brought, or why not, in words that may be shown.
// TEST:tests/rex_live.rs (needs a scratch Rex server, run with --ignored); tests/put_file.rs (needs `hc`, run with --ignored)
pub fn open(
    handle: Handle,
    terminal: Terminal,
    grid: (u16, u16),
    remote: bool,
) -> Result<Opened, String> {
    let size = Size {
        cols: grid.0,
        rows: grid.1,
    };
    let mut attachment = handle
        .attach(&terminal, size, &attach_options(), CallOptions::default())
        .map_err(|e| e.to_string())?;
    // The backend's own answer says whether the size has an owner to claim: `Unsupported` means no, and nothing was sent.
    let explicit_size = matches!(
        attachment.handle().claim_size(SizeClaim::Take),
        Ok(OwnershipOutcome::Accepted)
    );
    let restore = if handle.info().supports(Capability::RestoreSnapshot) {
        Some(first_state(&mut attachment)?)
    } else {
        None
    };
    let upload = (remote && handle.supports(CommandName::Put)).then(|| uploader(handle, terminal));
    Ok(Opened {
        attachment,
        restore,
        explicit_size,
        upload,
    })
}

/// Takes the state a snapshot backend sends first.
///
/// # Parameters
/// - `attachment`: the attachment that was just opened.
///
/// # Returns
/// The state, or why there is none: the reason the attachment ended, or that the backend did not start the way it should.
fn first_state(attachment: &mut Attachment) -> Result<Restore, String> {
    match attachment.recv_timeout(STATE_WAIT) {
        Ok(StreamItem::Restore(state)) => Ok(state),
        Ok(StreamItem::Ended(reason)) => Err(pump::problem_text(
            &reason,
            attachment.end_note().as_deref(),
        )
        .unwrap_or_else(|| t("desktop.rex.noState").to_string())),
        // Anything else first, a silence, or a closed stream: the backend did not start the way it should.
        Ok(_) | Err(_) => Err(t("desktop.rex.noState").to_string()),
    }
}

/// The sender of pasted files for one terminal.
///
/// # Parameters
/// - `handle`: the connection's handle.
/// - `terminal`: the terminal; a file goes to its machine.
fn uploader(handle: Handle, terminal: Terminal) -> Upload {
    Arc::new(move |path| put_file(handle.as_ref(), &terminal, path))
}

/// Sends one local file to the machine a terminal runs on, with the backend's file put, and returns the path it has there.
///
/// It blocks until the backend answers, so it runs on a background thread (the view's paste does that). A lost reply is not
/// asked again: the file may have been written, and the person is told that it failed.
// TEST:tests/put_file.rs[a_file_put_beside_a_terminal_lands_with_its_bytes] (live, `--ignored`)
///
/// # Parameters
/// - `handle`: the connection's handle.
/// - `terminal`: the terminal.
/// - `path`: the local file.
///
/// # Returns
/// The file's path on the terminal's machine, or why it could not be sent.
pub fn put_file(
    handle: &dyn Terminals,
    terminal: &Terminal,
    path: &std::path::Path,
) -> Result<String, String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the file has no name")?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    handle
        .put(
            terminal,
            name,
            &bytes,
            CallOptions::with_timeout(PUT_TIMEOUT),
        )
        .map(|saved| saved.path)
        .map_err(|e| e.to_string())
}

/// A cell size in pixels as the wire carries it (16 bits), or `None` when it does not fit: a size that cannot be said is
/// left out, never cut.
///
/// # Parameters
/// - `width`, `height`: the cell in device pixels.
// TEST:attached_io::tests[a_cell_size_that_does_not_fit_is_left_out]
pub(crate) fn cell_px(width: u32, height: u32) -> Option<(u16, u16)> {
    Some((u16::try_from(width).ok()?, u16::try_from(height).ok()?))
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

    #[test]
    fn focus_claims_an_explicit_size_and_is_told_to_the_others() {
        // A terminal whose size has an owner: gaining the focus takes the size, losing it does nothing.
        assert_eq!(on_focus(true, true), OnFocus::Claim);
        assert_eq!(on_focus(true, false), OnFocus::Nothing);
        // A terminal that follows the window active last: both changes are told, and nothing is claimed.
        assert_eq!(on_focus(false, true), OnFocus::Tell(true));
        assert_eq!(on_focus(false, false), OnFocus::Tell(false));
    }

    #[test]
    fn claim_focuses_non_explicit_backends_and_takes_explicit_ones() {
        assert_eq!(on_claim(true), OnClaim::ClaimAndResize);
        assert_eq!(on_claim(false), OnClaim::Focus);
    }
}
