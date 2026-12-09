//! The terminal view's way to a Rex terminal: one attachment of a Rex connection, through the shared library
//! (`dogr_shell`).
//!
//! It is what [`crate::core_io::CoreIo`] is for herdr-core, with the two differences of Rex:
//!
//! - a Rex terminal has an explicit owner of its size (one controller at a time). Making this window the owner is a
//!   call of its own ([`AttachmentHandle::claim_size`]), done when the window attaches, when it gains the focus and
//!   when the person clicks the screen to take the size back;
//! - a file pasted into a Rex terminal cannot be sent beside it (the call is herdr-core's), so the view's uploader is
//!   left empty and the paste says why.
use crate::core_io::{self, cell_px};
use crate::i18n::t;
use crate::{identity, pump};
use dogr_shell::live::{Live, StartOptions, Terminal};
use dogr_shell::rex::RexLive;
use dogr_shell::{
    AttachmentHandle, CallOptions, DisplayFacts, Input, PaneId, ScopedMachineId, Size, SizeClaim,
    StreamItem,
};
use dogr_term::view::TerminalIo;
use std::cell::Cell;
use std::time::Duration;

/// How long a new attachment may take to send the state of its terminal (the first thing a Rex terminal sends).
const STATE_WAIT: Duration = Duration::from_secs(20);

/// One attached Rex terminal, as the terminal view sees it.
pub struct RexIo {
    /// The attachment's calls: input, resize, ownership of the size, acknowledgements. A handle never keeps the stream
    /// open; the pane that owns it detaches when it goes.
    handle: AttachmentHandle,
    /// The last grid the view said the program has. After this window takes the size back, the program is told it again,
    /// because the owner's size is the one it last sent and another controller may have changed it since.
    grid: Cell<(u16, u16)>,
}

impl RexIo {
    /// Wraps an attachment's handle.
    ///
    /// # Parameters
    /// - `handle`: the handle of the attachment of a Rex terminal.
    pub fn new(handle: AttachmentHandle) -> RexIo {
        RexIo {
            handle,
            grid: Cell::new((0, 0)),
        }
    }

    /// Makes this window the owner of the terminal's size, taking it from the present owner at once.
    ///
    /// The answer is dropped: an attachment that ended refuses the call, and the pane already shows why it ended.
    pub fn take_ownership(&self) {
        let _ = self.handle.claim_size(SizeClaim::Take);
    }
}

impl TerminalIo for RexIo {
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
        // The answer says "not the owner" while another controller has the size: the view then waits for the
        // owner's resize and the app's note tells the person how to take the size back.
        let _ = self.handle.resize(cols, rows);
    }
    fn focus(&self, focused: bool) {
        // As with herdr-core, the window that was looked at last decides the size: gaining the focus takes it back.
        if !focused {
            return;
        }
        self.claim_size();
    }
    fn claim_size(&self) {
        self.take_ownership();
        // Owning the size is not having it: the owner's size is told again, so the program has this window's grid.
        let (cols, rows) = self.grid.get();
        if cols != 0 && rows != 0 {
            let _ = self.handle.resize(cols, rows);
        }
    }
    fn cell_size(&self, width: u32, height: u32) {
        // Only the cell: the fields left empty keep what the server was given at attach.
        let Some(cell_px) = cell_px(width, height) else {
            return;
        };
        let _ = self.handle.set_display_facts(&DisplayFacts {
            cell_px: Some(cell_px),
            ..DisplayFacts::default()
        });
    }
}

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

/// Attaches to a Rex terminal and reads the state the server sends first.
///
/// This window takes the size at once (the person is looking at it, as with the core, where the window that was active
/// last decides); the answer is dropped, because an attachment that cannot own the size still shows the terminal.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `terminal`: the terminal (session and block).
/// - `size`: the grid the attach asks for, as (columns, rows).
///
/// # Returns
/// The attachment (its first item, the state, already taken) and that state; or why not, in words that may be shown.
// TEST:tests/rex_live.rs (needs a scratch Rex server, run with --ignored)
pub fn attach(
    live: &RexLive,
    terminal: &Terminal,
    size: (u16, u16),
) -> Result<(dogr_shell::Attachment, dogr_shell::Restore), String> {
    let size = Size {
        cols: size.0,
        rows: size.1,
    };
    let mut attachment = live
        .attach(
            terminal,
            size,
            &core_io::attach_options(),
            CallOptions::default(),
        )
        .map_err(|e| e.to_string())?;
    let _ = attachment.handle().claim_size(SizeClaim::Take);
    match attachment.recv_timeout(STATE_WAIT) {
        Ok(StreamItem::Restore(state)) => Ok((attachment, state)),
        Ok(StreamItem::Ended(reason)) => Err(pump::problem_text(
            &reason,
            attachment.end_note().as_deref(),
        )
        .unwrap_or_else(|| t("desktop.rex.noState").to_string())),
        // Anything else first, a silence, or a closed stream: the server did not start the way it should.
        Ok(_) | Err(_) => Err(t("desktop.rex.noState").to_string()),
    }
}
