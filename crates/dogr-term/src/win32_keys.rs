//! Windows' ConPTY asks its viewer for win32-input-mode (`CSI ?9001h`): key
//! events with their modifiers, which it otherwise loses (Shift+Enter as
//! Ghostty sends it never reaches the program). herdr-core replays the request
//! to every new viewer. Used for Escape and modified Enter without Kitty;
//! negotiated Kitty input stays with Ghostty's encoder.

const ON: &[u8] = b"\x1b[?9001h";
const OFF: &[u8] = b"\x1b[?9001l";

/// Whether the program asked, read from its output as it streams by.
#[derive(Default)]
pub struct Win32Input {
    pub on: bool,
    /// The end of the last write, for a request split across two.
    tail: Vec<u8>,
}

impl Win32Input {
    pub fn watch(&mut self, bytes: &[u8]) {
        const KEEP: usize = ON.len() - 1;
        // The seam: the last write's end and this one's start.
        let mut edge = std::mem::take(&mut self.tail);
        edge.extend_from_slice(&bytes[..bytes.len().min(KEEP)]);
        if let Some(on) = latest(bytes).or_else(|| latest(&edge)) {
            self.on = on;
        }
        let end = if bytes.len() >= KEEP { bytes } else { &edge };
        self.tail = end[end.len().saturating_sub(KEEP)..].to_vec();
    }
}

/// The last request in `bytes`: on or off.
// DOGR: the original compared a window of eight bytes at every position, twice, over every write: about two
// nanoseconds a byte, which made up three quarters of the time spent on a program that repaints hundreds of megabytes
// of pictures in one frame (docs/design.md, "Lag with a long transcript"). Both requests start with an escape byte, so
// this looks for escape bytes from the end at memory speed and stops at the first request: the last one wins, as before.
// TEST:win32_keys::tests
fn latest(bytes: &[u8]) -> Option<bool> {
    let mut end = bytes.len();
    while let Some(at) = memchr::memrchr(0x1b, &bytes[..end]) {
        let rest = &bytes[at..];
        if rest.starts_with(ON) {
            return Some(true);
        }
        if rest.starts_with(OFF) {
            return Some(false);
        }
        end = at;
    }
    None
}

/// Enter pressed and released, as win32-input-mode key events:
/// `CSI Vk;Sc;Uc;Kd;Cs;Rc _` (VK_RETURN, its scan code, the character
/// Windows types, down or up, Shift/left Ctrl/left Alt held, once).
pub fn enter(shift: bool, ctrl: bool, alt: bool) -> Vec<u8> {
    let typed = if ctrl { 10 } else { 13 };
    key(13, 28, typed, shift, ctrl, alt)
}

pub fn escape(shift: bool, ctrl: bool, alt: bool) -> Vec<u8> {
    key(27, 1, 27, shift, ctrl, alt)
}

fn key(vk: u32, scan: u32, typed: u32, shift: bool, ctrl: bool, alt: bool) -> Vec<u8> {
    let held = (shift as u32) * 0x10 | (ctrl as u32) * 0x08 | (alt as u32) * 0x02;
    [1, 0].iter().flat_map(|down| format!("\x1b[{vk};{scan};{typed};{down};{held};1_").into_bytes()).collect()
}

// DOGR: tests (upstream has none).
#[cfg(test)]
mod tests {
    use super::{OFF, ON, Win32Input, latest};

    /// The way upstream looked: the last of each request, the later one wins.
    fn upstream(bytes: &[u8]) -> Option<bool> {
        let at = |seq: &[u8]| bytes.windows(seq.len()).rposition(|w| w == seq);
        match (at(ON), at(OFF)) {
            (Some(on), off) => Some(off.is_none_or(|off| on > off)),
            (None, off) => off.map(|_| false),
        }
    }

    #[test]
    fn the_last_request_wins() {
        let cases: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"plain text".to_vec(),
            [b"a".as_slice(), ON, b"b"].concat(),
            [b"a".as_slice(), OFF, b"b"].concat(),
            [ON, b"x", OFF].concat(),
            [OFF, b"x", ON].concat(),
            [ON, OFF, ON].concat(),
            b"\x1b[?9001".to_vec(),
            b"\x1b[?9001x\x1b[31m".to_vec(),
            [b"\x1b[31m".as_slice(), ON, b"\x1b[0m"].concat(),
        ];
        for case in cases {
            assert_eq!(latest(&case), upstream(&case), "{case:?}");
        }
    }

    #[test]
    fn it_agrees_with_the_upstream_scan_on_scrambled_bytes() {
        // Bytes made of the pieces the real streams hold, in an order a simple generator picks.
        let pieces: [&[u8]; 6] = [ON, OFF, b"\x1b", b"\x1b[?900", b"text", b"\x1b_Gm=1;AAAA\x1b\\"];
        let mut state: u32 = 7;
        for _ in 0..2000 {
            let mut bytes = Vec::new();
            for _ in 0..12 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                bytes.extend_from_slice(pieces[(state >> 24) as usize % pieces.len()]);
            }
            assert_eq!(latest(&bytes), upstream(&bytes), "{bytes:?}");
        }
    }

    #[test]
    fn a_request_split_across_two_writes_is_seen() {
        let mut watch = Win32Input::default();
        watch.watch(b"before \x1b[?90");
        watch.watch(b"01h after");
        assert!(watch.on);
        watch.watch(b"\x1b[?9001");
        watch.watch(b"l");
        assert!(!watch.on);
    }
}
