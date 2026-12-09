//! Making a terminal from a snapshot: the first item of a Rex terminal stream (`StreamItem::Restore`).
//!
//! A Rex server sends the state of the terminal it keeps (screen, scrollback, modes, pictures, and a parser that
//! stopped inside an escape sequence) as a libghostty snapshot before it sends live output. This module reads one
//! with libghostty's own decoder and gives back a [`Vt`] that is ready for the output that follows. herdr-core sends
//! no snapshot (it replays output), so this is only used for a Rex terminal.
//!
//! The decoder is fed a borrowed buffer and is freed before this returns, so a snapshot never outlives the call and
//! a damaged one is refused with an error and no partial terminal.

use std::ffi::c_void;
use std::fmt;

use ghostty_sys::*;

use crate::vt::Vt;

/// What a restore may cost; the program that decodes a snapshot sets these, because libghostty does not bound the
/// memory a snapshot makes (the library that delivers the bytes only bounds their size).
// TEST:restore[a_continuation_over_the_limit_is_refused]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreLimits {
    /// The most bytes of unfinished escape sequence the snapshot may carry (libghostty's own default is 65 MiB).
    pub max_continuation_bytes: usize,
    /// The most bytes of kitty graphics pictures each screen may hold after the restore (the live limit of the
    /// terminal is set afterwards, as for any terminal of the window).
    pub kitty_image_storage_bytes: u64,
}

impl Default for RestoreLimits {
    /// 16 MiB each, the figures of the library's decision D27 (still the library's proposal until the owner
    /// confirms them).
    fn default() -> Self {
        Self {
            max_continuation_bytes: 16 << 20,
            kitty_image_storage_bytes: 16 << 20,
        }
    }
}

/// Why a snapshot was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreError {
    /// The bytes are not a whole, valid snapshot (empty, cut short, damaged or of another format).
    Invalid,
    /// The snapshot is valid but larger than a limit of [`RestoreLimits`].
    LimitExceeded,
    /// This libghostty cannot read that snapshot (a format it does not know).
    Unsupported,
    /// The decoder ran out of memory.
    OutOfMemory,
    /// Any other result code of libghostty.
    Other(i32),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => f.write_str("the snapshot is not valid"),
            Self::LimitExceeded => f.write_str("the snapshot is larger than the restore limits"),
            Self::Unsupported => f.write_str("the snapshot format is not supported"),
            Self::OutOfMemory => f.write_str("out of memory while restoring the snapshot"),
            Self::Other(code) => write!(f, "libghostty refused the snapshot (code {code})"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// Turns a libghostty result code into a result.
///
/// * `code` - what a libghostty call returned.
fn check(code: GhosttyResult) -> Result<(), RestoreError> {
    match code {
        GHOSTTY_SUCCESS => Ok(()),
        GHOSTTY_INVALID_VALUE | GHOSTTY_NO_VALUE | GHOSTTY_IO_ERROR => Err(RestoreError::Invalid),
        GHOSTTY_LIMIT_EXCEEDED | GHOSTTY_OUT_OF_SPACE => Err(RestoreError::LimitExceeded),
        GHOSTTY_UNSUPPORTED => Err(RestoreError::Unsupported),
        GHOSTTY_OUT_OF_MEMORY => Err(RestoreError::OutOfMemory),
        other => Err(RestoreError::Other(other)),
    }
}

/// Owns a snapshot decoder and frees it on every way out, so an error path cannot leak it.
struct Decoder(GhosttySnapshotDecoder);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the handle came from `ghostty_snapshot_decoder_new_buf` and is freed once. The terminal the decoder
        // produced stays valid: freeing the decoder does not take it away.
        unsafe { ghostty_snapshot_decoder_free(self.0) };
    }
}

/// Frees a terminal that is not yet inside a [`Vt`] when an error leaves early.
struct RawTerminal(GhosttyTerminal);

impl Drop for RawTerminal {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle is a live terminal that nothing else owns.
            unsafe { ghostty_terminal_free(self.0) };
        }
    }
}

impl Vt {
    /// Makes a terminal from a snapshot, with its screen, scrollback, modes and pictures, and the parser state
    /// (an escape sequence or a UTF-8 character the program stopped in the middle of) so that the output that
    /// follows continues exactly where the snapshot ends.
    ///
    /// The terminal has the snapshot's size; resize it to the window afterwards as for any terminal. The window's
    /// scrollback cap and theme apply as they do for a terminal made by [`Vt::new`], so a snapshot with more
    /// history than the cap keeps the newest rows.
    ///
    /// * `snapshot` - the bytes of one whole snapshot (the payload of a `Restore` item). Bytes after the snapshot's
    ///   own end marker are ignored.
    /// * `limits` - what the restore may cost.
    ///
    /// Returns the terminal, or why the snapshot was refused; nothing is left behind in that case.
    // TEST:restore[text_styles_cursor_and_history_come_back, a_damaged_snapshot_is_refused_and_never_crashes]
    pub fn restore(snapshot: &[u8], limits: &RestoreLimits) -> Result<Vt, RestoreError> {
        if snapshot.is_empty() {
            return Err(RestoreError::Invalid);
        }
        // SAFETY: every pointer handed to libghostty below is valid for the call: `snapshot` outlives the decoder
        // (the decoder is dropped before this function returns), the option values live on this stack frame, and the
        // terminal is owned by `RawTerminal` until it moves into the `Vt`.
        unsafe {
            let mut decoder = std::ptr::null_mut();
            check(ghostty_snapshot_decoder_new_buf(
                std::ptr::null(),
                &mut decoder,
                snapshot.as_ptr(),
                snapshot.len(),
            ))?;
            let decoder = Decoder(decoder);
            let max_continuation = limits.max_continuation_bytes;
            check(ghostty_snapshot_decoder_set(
                decoder.0,
                GHOSTTY_SNAPSHOT_DECODER_OPT_MAX_CONTINUATION_BYTES,
                &max_continuation as *const usize as *const c_void,
            ))?;
            let images = limits.kitty_image_storage_bytes;
            check(ghostty_snapshot_decoder_set(
                decoder.0,
                GHOSTTY_SNAPSHOT_DECODER_OPT_KITTY_IMAGE_STORAGE_LIMIT,
                &images as *const u64 as *const c_void,
            ))?;
            let mut term = RawTerminal(std::ptr::null_mut());
            check(ghostty_snapshot_decoder_decode(decoder.0, &mut term.0))?;
            if term.0.is_null() {
                return Err(RestoreError::Invalid);
            }
            let (mut cols, mut rows) = (0u16, 0u16);
            check(ghostty_terminal_get(
                term.0,
                GHOSTTY_TERMINAL_DATA_COLS,
                &mut cols as *mut u16 as *mut c_void,
            ))?;
            check(ghostty_terminal_get(
                term.0,
                GHOSTTY_TERMINAL_DATA_ROWS,
                &mut rows as *mut u16 as *mut c_void,
            ))?;
            // The window never writes a snapshot of its own, so the terminal does not need to keep the bytes of an
            // unfinished sequence for one (the parser state itself is already restored).
            let no_tracking: usize = 0;
            check(ghostty_terminal_set(
                term.0,
                GHOSTTY_TERMINAL_OPT_CONTINUATION_MAX_BYTES,
                &no_tracking as *const usize as *const c_void,
            ))?;
            let raw = std::mem::replace(&mut term.0, std::ptr::null_mut());
            Ok(Vt::from_terminal(raw, cols, rows))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::Rgb;

    /// A terminal that records the unfinished end of its input, so a snapshot of it carries a parser that stopped
    /// inside a sequence.
    ///
    /// * `cols` - the width.
    /// * `rows` - the height.
    fn source(cols: u16, rows: u16) -> Vt {
        let vt = Vt::new(cols, rows);
        let limit: usize = 1 << 20;
        // A server keeps far more history than a window does, so the sender is given room for 200000 rows.
        let (lines, bytes): (usize, usize) = (200_000, 200_000_000);
        // SAFETY: the terminal is live and owned by `vt`; the values are `size_t` as the options document.
        unsafe {
            assert_eq!(
                ghostty_terminal_set(
                    vt.raw_terminal(),
                    GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
                    &bytes as *const usize as *const c_void
                ),
                GHOSTTY_SUCCESS
            );
            assert_eq!(
                ghostty_terminal_set(
                    vt.raw_terminal(),
                    GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
                    &lines as *const usize as *const c_void
                ),
                GHOSTTY_SUCCESS
            );
            assert_eq!(
                ghostty_terminal_set(
                    vt.raw_terminal(),
                    GHOSTTY_TERMINAL_OPT_CONTINUATION_MAX_BYTES,
                    &limit as *const usize as *const c_void,
                ),
                GHOSTTY_SUCCESS
            );
        }
        vt
    }

    /// Encodes a snapshot of a terminal, as a Rex server does for a new viewer.
    ///
    /// * `vt` - the terminal to encode.
    fn snapshot_of(vt: &Vt) -> Vec<u8> {
        // SAFETY: the out pointers are valid; the buffer libghostty allocates is copied and freed once.
        unsafe {
            let (mut ptr, mut len) = (std::ptr::null_mut(), 0usize);
            assert_eq!(
                ghostty_snapshot_encode_alloc(
                    vt.raw_terminal(),
                    std::ptr::null(),
                    &mut ptr,
                    &mut len
                ),
                GHOSTTY_SUCCESS
            );
            let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
            ghostty_free(std::ptr::null(), ptr, len);
            bytes
        }
    }

    /// The text of every row of the viewport, with trailing blanks cut.
    ///
    /// * `vt` - the terminal.
    fn screen(vt: &mut Vt) -> Vec<String> {
        vt.frame()
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| {
                        if cell.text.is_empty() {
                            " "
                        } else {
                            cell.text.as_str()
                        }
                    })
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    /// Text, colors, the cursor, a second screen's worth of scrollback and what is written after the restore all
    /// match a terminal that never went through a snapshot.
    // TEST:restore[text_styles_cursor_and_history_come_back]
    #[test]
    fn text_styles_cursor_and_history_come_back() {
        let mut original = source(30, 6);
        original.write(b"first\r\n\x1b[1;38;2;10;20;30mstyled\x1b[0m \xe4\xb8\x96\xe7\x95\x8c\r\n");
        for line in 0..40 {
            original.write(format!("line {line:02}\r\n").as_bytes());
        }
        original.write(b"prompt> ");
        let bytes = snapshot_of(&original);

        let mut restored =
            Vt::restore(&bytes, &RestoreLimits::default()).expect("a valid snapshot");
        assert_eq!((restored.cols, restored.rows), (30, 6));
        assert_eq!(screen(&mut restored), screen(&mut original));
        assert_eq!(restored.cursor_position(), original.cursor_position());
        let (a, b) = (restored.scrollbar(), original.scrollbar());
        assert_eq!(
            (a.total, a.len),
            (b.total, b.len),
            "the scrollback comes back"
        );
        assert!(a.total > 40, "history rows are there");

        // What follows the snapshot lands where it would have, with its colors.
        for vt in [&mut original, &mut restored] {
            vt.write(b"\x1b[31mred\x1b[0m\r\n");
        }
        assert_eq!(screen(&mut restored), screen(&mut original));
        assert_eq!(restored.cursor_position(), original.cursor_position());
        let last = |vt: &mut Vt| {
            vt.frame().rows[4]
                .iter()
                .find(|c| c.text == "r")
                .map(|c| c.fg)
        };
        assert_eq!(last(&mut restored), last(&mut original));
    }

    /// The alternate screen is restored as the current screen, with the primary one behind it.
    // TEST:restore[the_alternate_screen_is_restored]
    #[test]
    fn the_alternate_screen_is_restored() {
        let mut original = source(20, 4);
        original.write(b"shell text\r\n\x1b[?1049h\x1b[2J\x1b[1;1Hfull screen app");
        assert!(original.alt_screen());
        let mut restored = Vt::restore(&snapshot_of(&original), &RestoreLimits::default()).unwrap();
        assert!(restored.alt_screen());
        assert_eq!(screen(&mut restored), screen(&mut original));
        // Leaving it shows the shell's own screen again.
        for vt in [&mut original, &mut restored] {
            vt.write(b"\x1b[?1049l");
        }
        assert!(!restored.alt_screen());
        assert_eq!(screen(&mut restored), screen(&mut original));
    }

    /// A program that stopped inside an escape sequence or a character is continued by the output that follows.
    // TEST:restore[a_parser_that_stopped_inside_a_sequence_is_continued]
    #[test]
    fn a_parser_that_stopped_inside_a_sequence_is_continued() {
        let cases: [(&[u8], &[u8]); 3] = [
            // Inside a CSI colour: the rest of the sequence sets a colour, then a letter.
            (b"ab\x1b[38;2;1", b";2;3mX"),
            // Inside a three-byte character: the last byte completes it.
            (b"ab\xe4\xb8", b"\x96!"),
            // Inside an OSC title: the bell ends it and nothing is printed.
            (b"ab\x1b]0;half a ti", b"tle\x07Z"),
        ];
        for (before, after) in cases {
            let mut original = source(20, 3);
            original.write(before);
            let mut restored =
                Vt::restore(&snapshot_of(&original), &RestoreLimits::default()).unwrap();
            original.write(after);
            restored.write(after);
            assert_eq!(
                screen(&mut restored),
                screen(&mut original),
                "after {before:?}"
            );
            let fg = |vt: &mut Vt| {
                vt.frame().rows[0]
                    .iter()
                    .map(|c| (c.text.clone(), c.fg))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                fg(&mut restored),
                fg(&mut original),
                "colors after {before:?}"
            );
        }
        // Negative control: a terminal that only has the screen text, and not the parser state, prints the rest of
        // the sequence as text. This is what the snapshot's continuation prevents, so the cases above prove it.
        let mut without = Vt::new(20, 3);
        without.write(b"ab");
        without.write(b";2;3mX");
        assert_eq!(screen(&mut without)[0], "ab;2;3mX");
        // The colour case really did change the colour: the test is not comparing two blank screens.
        let mut check = source(20, 3);
        check.write(b"\x1b[38;2;1;2;3mX");
        let cell = check.frame().rows[0][0].clone();
        assert_eq!((cell.text.as_str(), cell.fg), ("X", Rgb(1, 2, 3)));
    }

    /// A picture that was on the screen is a placement of the restored terminal, and the history is capped at the
    /// window's own scrollback limit, not at the sender's.
    // TEST:restore[pictures_come_back_as_placements_and_history_is_capped_by_the_window]
    #[test]
    fn pictures_come_back_as_placements_and_history_is_capped_by_the_window() {
        let mut original = source(20, 5);
        // Pictures need the size of a cell in pixels, as in the picture tests of `vt.rs`.
        original.resize(20, 5, 8, 16);
        original.write(b"\x1b_Ga=T,f=100,i=7,q=2;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x1b\\");
        assert_eq!(original.placements().len(), 1);
        let restored = Vt::restore(&snapshot_of(&original), &RestoreLimits::default()).unwrap();
        assert_eq!(
            restored
                .placements()
                .iter()
                .map(|p| p.image)
                .collect::<Vec<_>>(),
            [7]
        );

        // 30000 lines are more than the 10000 the window keeps: the newest rows stay.
        let mut long = source(20, 5);
        for line in 0..30_000 {
            long.write(format!("row {line}\r\n").as_bytes());
        }
        let mut restored = Vt::restore(&snapshot_of(&long), &RestoreLimits::default()).unwrap();
        let bar = restored.scrollbar();
        println!(
            "restored history rows: {} (original {})",
            bar.total,
            long.scrollbar().total
        );
        assert!(
            bar.total <= 10_000 + 5 + 1,
            "the window's scrollback cap applies"
        );
        assert!(
            screen(&mut restored)
                .iter()
                .any(|row| row.starts_with("row 299")),
            "the newest rows are kept"
        );
    }

    /// A continuation over the limit is a clean refusal, and the same snapshot restores when the limit allows it.
    // TEST:restore[a_continuation_over_the_limit_is_refused]
    #[test]
    fn a_continuation_over_the_limit_is_refused() {
        let mut original = source(20, 3);
        original.write(b"\x1b]0;0123456789012345678901234567890123456789");
        let bytes = snapshot_of(&original);
        let small = RestoreLimits {
            max_continuation_bytes: 8,
            ..RestoreLimits::default()
        };
        assert_eq!(
            Vt::restore(&bytes, &small).err(),
            Some(RestoreError::LimitExceeded)
        );
        assert!(Vt::restore(&bytes, &RestoreLimits::default()).is_ok());
    }

    /// Nothing that is not a whole valid snapshot is accepted, and nothing crashes: every cut of a snapshot is
    /// refused, and a snapshot with one byte changed is either refused or restored, never a crash or a hang.
    // TEST:restore[a_damaged_snapshot_is_refused_and_never_crashes]
    #[test]
    fn a_damaged_snapshot_is_refused_and_never_crashes() {
        let mut original = source(12, 3);
        original.write(b"one\r\ntwo \x1b[1;31mred\x1b[0m\r\nthree\x1b[38;2;1");
        let bytes = snapshot_of(&original);
        assert!(Vt::restore(&bytes, &RestoreLimits::default()).is_ok());
        assert_eq!(
            Vt::restore(&[], &RestoreLimits::default()).err(),
            Some(RestoreError::Invalid)
        );
        for cut in 0..bytes.len() {
            assert!(
                Vt::restore(&bytes[..cut], &RestoreLimits::default()).is_err(),
                "a snapshot cut at {cut} of {} must be refused",
                bytes.len()
            );
        }
        let mut accepted = 0usize;
        for at in 0..bytes.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut damaged = bytes.clone();
                damaged[at] ^= flip;
                if let Ok(mut vt) = Vt::restore(&damaged, &RestoreLimits::default()) {
                    // A restored terminal must still be usable.
                    vt.write(b"x\r\n");
                    let _ = vt.frame();
                    accepted += 1;
                }
            }
        }
        // Not asserted: whether a changed byte inside text is noticed is libghostty's affair. It is printed so a
        // change of libghostty that starts accepting more shows in the test output.
        println!(
            "damaged snapshots accepted: {accepted} of {}",
            bytes.len() * 3
        );
    }

    /// Bytes after the snapshot's end marker (the live output of a stream) are left alone and not an error.
    // TEST:restore[bytes_after_the_end_marker_are_ignored]
    #[test]
    fn bytes_after_the_end_marker_are_ignored() {
        let mut original = source(20, 3);
        original.write(b"kept");
        let mut bytes = snapshot_of(&original);
        bytes.extend_from_slice(b"\x1b[31mlive output");
        let mut restored = Vt::restore(&bytes, &RestoreLimits::default()).unwrap();
        assert_eq!(screen(&mut restored)[0], "kept");
    }
}
