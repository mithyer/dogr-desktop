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
use crate::core_io::cell_px;
use dogr_shell::{AttachmentHandle, DisplayFacts, Input, SizeClaim};
use dogr_term::view::TerminalIo;
use std::cell::Cell;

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
