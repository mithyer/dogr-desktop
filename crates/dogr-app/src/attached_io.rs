//! The terminal view's way to its program, the same for every backend: one attachment of a connection's [`Handle`]
//! (`dogr_shell::commands::Terminals`, which extends `Live`).
//!
//! There used to be one object for herdr-core (`CoreIo`) and one for Rex (`RexIo`), and the window chose between them by
//! the name of the backend. What differed was never the name, it was what the backend itself says:
//!
//! - **Who owns the terminal's size.** A Rex terminal has one explicit owner. Asking to own it is a call of its own
//!   (`AttachmentHandle::claim_size`), which a backend without such an owner (herdr-core) answers with
//!   `OwnershipOutcome::Unsupported` and sends nothing. [`open`] makes that call once, and [`AttachedIo`] follows the answer
//!   when the person takes the size: an explicit owner is claimed, and a backend without one is told the focus instead
//!   (herdr-core counts "gained focus" as being active, which gives this window the size of a shared terminal).
//! - **When the size is taken.** Only when the person uses the terminal in this window: a click on its screen, typing,
//!   scrolling, the note that says another window has the size, or making the terminal here. Attaching and gaining the focus
//!   leave the size to the window that has it (`docs/design.md`, "The size follows use, not focus").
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
use dogr_term::vt::Rgb;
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
/// screen holds the output back instead of letting a queue grow. The colours are told at once, because a program may ask for
/// them as soon as it runs; the cell size is told later ([`TerminalIo::cell_size`]). The attach is passive: the window attaches
/// terminals by itself (every pane of the tab on show, also one that another window has just made), so the size stays with the
/// window that has it.
///
/// # Parameters
/// - `display`: the colours of the window's terminals ([`colours`]).
///
/// # Returns
/// The options for `Live::attach`.
// TEST:attached_io::tests[the_window_attaches_with_history_extra_credit_and_explicit_acknowledgement]
pub fn attach_options(display: DisplayFacts) -> AttachOptions {
    AttachOptions {
        mode: AttachMode::Control,
        history_lines: HISTORY_LINES,
        extra_credit: VIEWER_CREDIT,
        ack: AckMode::Explicit,
        display,
        passive: true,
    }
}

/// The colours of a terminal as the backend is told them. Without them it answers a program that asks with colours of its
/// own, which are dark ones, and the program draws for a dark screen on a light one.
///
/// # Parameters
/// - `fg`, `bg`, `cursor`: the colours of plain text, of the page and of the cursor.
///
/// # Returns
/// The facts, without a cell size.
// TEST:attached_io::tests[news_about_the_screen_comes_with_everything_known]
pub fn colours(fg: Rgb, bg: Rgb, cursor: Rgb) -> DisplayFacts {
    let told = |Rgb(r, g, b): Rgb| Some([r, g, b]);
    DisplayFacts {
        fg: told(fg),
        bg: told(bg),
        cursor: told(cursor),
        cell_px: None,
    }
}

/// Adds news about the screen to what the backend knows already.
///
/// # Parameters
/// - `known`: what it was told so far.
/// - `news`: the new facts; an empty field says nothing.
///
/// # Returns
/// Everything known now, or `None` when nothing is new. It has to be sent as a whole: Rex takes a missing cell size as "no
/// cell size any more".
// TEST:attached_io::tests[news_about_the_screen_comes_with_everything_known]
fn with_news(known: DisplayFacts, news: DisplayFacts) -> Option<DisplayFacts> {
    let all = DisplayFacts {
        fg: news.fg.or(known.fg),
        bg: news.bg.or(known.bg),
        cursor: news.cursor.or(known.cursor),
        cell_px: news.cell_px.or(known.cell_px),
    };
    (all != known).then_some(all)
}

/// What to do when claiming the terminal's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnClaim {
    /// Tell the backend this view has focus (backends without explicit size ownership, such as herdr-core).
    Focus,
    /// Take explicit ownership of the size and send this window's grid again.
    ClaimAndResize,
}

/// What to do when the person takes the size (see the module's description).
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
    /// What the backend was told about the screen: its colours and the size of a cell.
    display: Cell<DisplayFacts>,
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
    /// - `display`: what the attach told about the screen ([`Opened::display`]).
    pub fn new(
        handle: AttachmentHandle,
        explicit_size: bool,
        upload: Option<Upload>,
        display: DisplayFacts,
    ) -> AttachedIo {
        AttachedIo {
            handle,
            explicit_size,
            grid: Cell::new((0, 0)),
            display: Cell::new(display),
            upload,
        }
    }

    /// Tells the backend what is new about the screen, if anything is.
    ///
    /// # Parameters
    /// - `news`: the new facts; an empty field says nothing.
    fn tell(&self, news: DisplayFacts) {
        if let Some(all) = with_news(self.display.get(), news) {
            self.display.set(all);
            let _ = self.handle.set_display_facts(&all);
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
        // Only news for the program (it may have asked for focus reports), never a claim of the size. The library sends
        // nothing while another viewer of a dogr-backend has the size; herdr-core has no owner to ask and counts a gained
        // focus as being active, so the window calls this there only when the size stays the same
        // (`DogrApp::focus_gained`).
        let _ = self.handle.set_focus(focused);
    }
    fn claim_size(&self) {
        match on_claim(self.explicit_size) {
            // Backends without an explicit size owner (`herdr-core`) treat focus as the active-window signal: tell the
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
        self.tell(DisplayFacts {
            cell_px: cell_px(width, height),
            ..DisplayFacts::default()
        });
    }
    fn colours(&self, fg: Rgb, bg: Rgb, cursor: Rgb) {
        self.tell(colours(fg, bg, cursor));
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
    /// Whether the terminal's size has an explicit owner that this window can become ([`AttachedIo::new`]).
    pub explicit_size: bool,
    /// The sender of pasted files for this terminal, or `None` (see [`AttachedIo::new`]).
    pub upload: Option<Upload>,
    /// What the backend was told about the screen.
    pub display: DisplayFacts,
}

/// Attaches to a terminal through its connection's handle, as the window always does.
///
/// The window asks for the size without taking it from the client that has it: with nobody there it gets it, so a window that
/// is alone sets the size as before. A backend that starts from a snapshot is then waited for until it has sent it.
///
/// It blocks while the backend answers, so it runs on the background executor.
///
/// # Parameters
/// - `handle`: the connection's handle.
/// - `terminal`: the terminal's address on that backend (`crate::backend::terminal_of`).
/// - `grid`: the grid the attach asks for, as (columns, rows).
/// - `remote`: whether the terminal runs on another machine than this computer, so that a pasted file must be sent there
///   first (it is sent only when the backend can).
/// - `display`: the colours of the window's terminals ([`colours`]).
///
/// # Returns
/// What the attach brought, or why not, in words that may be shown.
// TEST:tests/rex_live.rs (needs a scratch Rex server, run with --ignored); tests/put_file.rs (needs `hc`, run with --ignored)
pub fn open(
    handle: Handle,
    terminal: Terminal,
    grid: (u16, u16),
    remote: bool,
    display: DisplayFacts,
) -> Result<Opened, String> {
    let size = Size {
        cols: grid.0,
        rows: grid.1,
    };
    let mut attachment = handle
        .attach(
            &terminal,
            size,
            &attach_options(display),
            CallOptions::default(),
        )
        .map_err(|e| e.to_string())?;
    // The backend's own answer says whether the size has an owner to claim: `Unsupported` means no, and nothing was sent.
    // `NotOwner` means that it has one and that another client is it now.
    let explicit_size = matches!(
        attachment.handle().claim_size(SizeClaim::Request),
        Ok(OwnershipOutcome::Accepted | OwnershipOutcome::NotOwner)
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
        display,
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
        let display = colours(Rgb(1, 2, 3), Rgb(250, 246, 232), Rgb(4, 5, 6));
        let options = attach_options(display);
        assert_eq!(options.mode, AttachMode::Control);
        assert_eq!(options.history_lines, 2000);
        assert_eq!(options.extra_credit, 32 << 20);
        assert_eq!(options.ack, AckMode::Explicit);
        assert_eq!(options.display.bg, Some([250, 246, 232]));
        // The size stays with the window that has it.
        assert!(options.passive);
    }

    #[test]
    fn news_about_the_screen_comes_with_everything_known() {
        let light = colours(Rgb(1, 1, 1), Rgb(250, 250, 250), Rgb(2, 2, 2));
        // The view gets its theme right after the attach that told the same colours.
        assert_eq!(with_news(light, light), None);
        let cell = DisplayFacts {
            cell_px: Some((18, 36)),
            ..DisplayFacts::default()
        };
        let both = with_news(light, cell).unwrap();
        assert_eq!((both.bg, both.cell_px), (light.bg, cell.cell_px));
        // Another theme keeps the cell size.
        let dark = colours(Rgb(250, 250, 250), Rgb(1, 1, 1), Rgb(2, 2, 2));
        let changed = with_news(both, dark).unwrap();
        assert_eq!((changed.bg, changed.cell_px), (dark.bg, cell.cell_px));
        // A cell size that cannot be said is no news.
        assert_eq!(with_news(both, DisplayFacts::default()), None);
    }

    #[test]
    fn a_cell_size_that_does_not_fit_is_left_out() {
        assert_eq!(cell_px(18, 36), Some((18, 36)));
        assert_eq!(cell_px(65_535, 1), Some((65_535, 1)));
        assert_eq!(cell_px(65_536, 1), None);
        assert_eq!(cell_px(1, 70_000), None);
    }

    #[test]
    fn claim_focuses_non_explicit_backends_and_takes_explicit_ones() {
        assert_eq!(on_claim(true), OnClaim::ClaimAndResize);
        assert_eq!(on_claim(false), OnClaim::Focus);
    }
}
