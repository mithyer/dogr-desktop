//! Output that has arrived from the program but is not yet on the screen.
//!
//! The screen state has to parse every byte the program writes, and that work runs on the interface thread. A program
//! that repaints a transcript full of pictures can send hundreds of megabytes in one frame (pi does this when its answer
//! is taller than the screen); parsed in one piece that stops the whole window for a third of a second or more. So the
//! view puts what arrives here and takes it out again a slice at a time, within a time budget per turn of the interface
//! thread, and the pane catches up over a few turns while the window keeps answering. A quiet program never notices:
//! its output fits in one budget and is on the screen when `feed` returns.

use std::collections::VecDeque;
use std::time::Duration;

/// The most bytes handed to the screen state in one piece (a slice never spans two chunks of the stream, so the
/// kinds of chunk the stream had stay as they were).
pub const SLICE: usize = 64 << 10;
/// How long one turn may feed the screen before it gives the window back (at least one slice is always fed, so a
/// slow machine still makes progress).
pub const BUDGET: Duration = Duration::from_millis(8);
/// How long the window gets between two turns while output is waiting.
pub const REST: Duration = Duration::from_millis(2);

/// The chunks that have arrived and are waiting, oldest first, and how much of the oldest has been taken.
#[derive(Debug, Default)]
pub struct Backlog {
    /// The chunks as the stream delivered them.
    chunks: VecDeque<Vec<u8>>,
    /// How many bytes of the first chunk have been taken already.
    offset: usize,
    /// The bytes that are waiting in all.
    waiting: usize,
}

impl Backlog {
    /// An empty backlog.
    pub fn new() -> Backlog {
        Backlog::default()
    }

    /// Adds what the program wrote after everything that is already waiting.
    ///
    /// # Parameters
    /// - `bytes`: one chunk of the stream (nothing is kept for an empty one).
    pub fn push(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        self.waiting += bytes.len();
        self.chunks.push_back(bytes);
    }

    /// The bytes that are waiting.
    pub fn len(&self) -> usize {
        self.waiting
    }

    /// Whether nothing is waiting.
    pub fn is_empty(&self) -> bool {
        self.waiting == 0
    }

    /// The next piece to feed: up to `max` bytes from the oldest chunk, never from two chunks.
    ///
    /// # Parameters
    /// - `max`: the most bytes to return.
    ///
    /// # Returns
    /// The piece, or `None` when nothing is waiting. It stays at the front until [`Backlog::consume`] is told how
    /// much of it was used.
    fn peek(&self, max: usize) -> Option<&[u8]> {
        let chunk = self.chunks.front()?;
        let rest = &chunk[self.offset..];
        Some(&rest[..rest.len().min(max)])
    }

    /// Takes `n` bytes off the front (the piece that [`Backlog::peek`] showed).
    ///
    /// # Parameters
    /// - `n`: how many bytes of the front piece were used.
    fn consume(&mut self, n: usize) {
        self.offset += n;
        self.waiting -= n;
        let done = self
            .chunks
            .front()
            .is_some_and(|chunk| self.offset >= chunk.len());
        if done {
            self.chunks.pop_front();
            self.offset = 0;
        }
    }

    /// Feeds slices to `write`, oldest first, until the budget is used up or nothing is left. At least one slice is
    /// fed whenever something waits.
    ///
    /// # Parameters
    /// - `budget`: how long this turn may run; checked after every slice.
    /// - `elapsed`: how long this turn has run so far (a closure so that tests can use a clock of their own).
    /// - `write`: takes one slice (the screen state's `write`).
    ///
    /// # Returns
    /// The number of bytes fed.
    // TEST:backlog::tests
    pub fn drain(
        &mut self,
        budget: Duration,
        mut elapsed: impl FnMut() -> Duration,
        mut write: impl FnMut(&[u8]),
    ) -> usize {
        let mut fed = 0;
        while let Some(piece) = self.peek(SLICE) {
            let n = piece.len();
            write(piece);
            self.consume(n);
            fed += n;
            if elapsed() >= budget {
                break;
            }
        }
        fed
    }
}

#[cfg(test)]
mod tests {
    use super::{BUDGET, Backlog, SLICE};
    use std::time::Duration;

    /// Everything fed, in order, with a clock that never runs out.
    fn all(backlog: &mut Backlog) -> Vec<Vec<u8>> {
        let mut pieces = Vec::new();
        backlog.drain(
            Duration::MAX,
            || Duration::ZERO,
            |p| pieces.push(p.to_vec()),
        );
        pieces
    }

    #[test]
    fn nothing_waiting_feeds_nothing() {
        let mut backlog = Backlog::new();
        assert!(backlog.is_empty());
        backlog.push(Vec::new());
        assert_eq!(
            backlog.drain(BUDGET, || Duration::ZERO, |_| panic!("no slice")),
            0
        );
    }

    #[test]
    fn what_arrives_comes_out_in_order() {
        let mut backlog = Backlog::new();
        backlog.push(b"one ".to_vec());
        backlog.push(b"two ".to_vec());
        backlog.push(b"three".to_vec());
        assert_eq!(backlog.len(), 13);
        let pieces = all(&mut backlog);
        assert_eq!(pieces.concat(), b"one two three");
        assert!(backlog.is_empty());
        assert_eq!(backlog.len(), 0);
    }

    #[test]
    fn a_slice_never_spans_two_chunks_and_never_exceeds_the_limit() {
        let mut backlog = Backlog::new();
        backlog.push(vec![1; SLICE * 2 + 10]);
        backlog.push(vec![2; 5]);
        let pieces = all(&mut backlog);
        let sizes: Vec<usize> = pieces.iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![SLICE, SLICE, 10, 5]);
        assert!(pieces[2].iter().all(|b| *b == 1) && pieces[3].iter().all(|b| *b == 2));
    }

    #[test]
    fn a_turn_stops_when_the_budget_is_used_and_the_rest_waits() {
        let mut backlog = Backlog::new();
        backlog.push(vec![7; SLICE * 5]);
        // A clock that says one millisecond has passed per slice, and a budget of two.
        let mut slices = 0;
        let mut clock = 0;
        let fed = backlog.drain(
            Duration::from_millis(2),
            || {
                clock += 1;
                Duration::from_millis(clock)
            },
            |_| slices += 1,
        );
        assert_eq!((slices, fed), (2, SLICE * 2));
        assert_eq!(backlog.len(), SLICE * 3);
        // The next turn takes up where this one stopped.
        assert_eq!(all(&mut backlog).concat().len(), SLICE * 3);
    }

    #[test]
    fn a_turn_always_feeds_one_slice_even_with_no_budget() {
        let mut backlog = Backlog::new();
        backlog.push(vec![1; SLICE + 1]);
        let fed = backlog.drain(Duration::ZERO, || Duration::from_secs(1), |_| {});
        assert_eq!(
            fed, SLICE,
            "one slice, so a slow machine still gets through"
        );
        assert_eq!(backlog.len(), 1);
    }

    #[test]
    fn output_that_arrives_between_turns_goes_to_the_end() {
        let mut backlog = Backlog::new();
        backlog.push(vec![1; SLICE + 3]);
        let mut first = Vec::new();
        backlog.drain(
            Duration::ZERO,
            || Duration::from_secs(1),
            |p| first.extend_from_slice(p),
        );
        backlog.push(b"new".to_vec());
        let rest = all(&mut backlog).concat();
        // The three bytes left of the first chunk come before the new chunk.
        assert_eq!(rest, [&[1u8, 1, 1][..], b"new"].concat());
    }
}
