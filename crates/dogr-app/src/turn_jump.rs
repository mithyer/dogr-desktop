//! Moves an agent's own screen to a question or an answer that was clicked in the panel beside it.
//!
//! pi has two ways to draw. In fullscreen it keeps the text itself, and only its own keys move it: "top" and then "next
//! prompt" as often as the message has marks before it (`Block::mark`). In its regular mode the text is in the terminal's
//! scroll-back, so the row is looked for there. In both cases the message is recognised by its first letters and digits:
//! signs, spaces and line ends differ between the session file and the screen.
//!
//! The rules are plain data here; the waiting for pi to draw is in [`reach`]. See `docs/design.md`, "Conversation panel".
// TEST:turn_jump::tests; `reach` is checked in a real window (docs/design.md, "Conversation panel")
use crate::conversation::Block;
use crate::turn_text;
use dogr_term::view::TerminalView;
use gpui_kit::{AsyncApp, WeakEntity};
use std::time::Duration;

/// pi's key for "scroll to the top" (Ctrl+Home).
const TOP: &[u8] = b"\x1b[1;5H";

/// pi's key for "jump to the next prompt" (Ctrl+Down).
const NEXT: &[u8] = b"\x1b[1;5B";

/// pi's key for "scroll down one page" (Page Down).
const PAGE: &[u8] = b"\x1b[6~";

/// How long to wait between two looks at the screen while pi draws.
const LOOK: Duration = Duration::from_millis(60);

/// How many looks are taken before the message counts as not being on the screen.
const LOOKS: usize = 8;

/// How many pages are turned to find the start of an answer below its thinking.
const PAGES: usize = 4;

/// Which marks are tried after the counted one, as a distance from it: an extension of pi may draw a marked message of its
/// own, or none for one that was counted.
const NEAR: [isize; 4] = [1, -1, 2, -2];

/// What to look for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Goal {
    /// The first letters and digits of the message; empty when it has none.
    start: String,
    /// Its place among the messages pi marks (see [`Block::mark`]).
    mark: Option<usize>,
    /// How many later messages begin with the same words: the search in the scroll-back counts from the newest one,
    /// because the oldest rows may be gone.
    later: usize,
}

impl Goal {
    /// What to look for to find a block of the conversation. It lays Markdown out, so call it in the background.
    ///
    /// # Parameters
    /// - `blocks`: the conversation.
    /// - `at`: the block's place in it.
    ///
    /// # Returns
    /// The goal; `None` when there is no such block.
    // TEST:turn_jump::tests[a_goal_counts_the_later_ones_that_begin_alike]
    pub fn of(blocks: &[Block], at: usize) -> Option<Goal> {
        let block = blocks.get(at)?;
        let start = turn_text::start_of(&block.text);
        let later = if start.is_empty() {
            0
        } else {
            blocks[at + 1..]
                .iter()
                .filter(|other| turn_text::start_of(&other.text).starts_with(&start))
                .count()
        };
        Some(Goal {
            start,
            mark: block.mark,
            later,
        })
    }

    /// The row of a scroll-back in which the message begins.
    ///
    /// # Parameters
    /// - `rows`: the text of all rows, the oldest first.
    // TEST:turn_jump::tests[the_same_words_are_told_apart_from_the_end]
    fn row_in(&self, rows: &[String]) -> Option<usize> {
        let found = rows_that_start(rows, &self.start);
        found.len().checked_sub(self.later + 1).map(|at| found[at])
    }

    /// Whether a screen shows the start of the message. A message without letters cannot be checked and counts as shown.
    ///
    /// # Parameters
    /// - `rows`: the text of the screen's rows.
    fn is_on(&self, rows: &[String]) -> bool {
        self.start.is_empty() || !rows_that_start(rows, &self.start).is_empty()
    }
}

/// The rows in which a text begins: its letters and digits start with the row's first ones and may go on in the rows
/// below, because the screen breaks lines where it likes.
///
/// # Parameters
/// - `rows`: the rows' text.
/// - `start`: the letters and digits to find; an empty text is in no row.
///
/// # Returns
/// The rows' places, the first one first.
// TEST:turn_jump::tests[a_text_is_found_across_broken_lines]
fn rows_that_start(rows: &[String], start: &str) -> Vec<usize> {
    if start.is_empty() {
        return Vec::new();
    }
    let plain: Vec<String> = rows
        .iter()
        .map(|row| row.chars().filter(|c| c.is_alphanumeric()).collect())
        .collect();
    let begins = |at: usize| {
        let mut rest = start;
        for row in &plain[at..] {
            if row.len() >= rest.len() {
                return row.starts_with(rest);
            }
            let Some(after) = rest.strip_prefix(row.as_str()) else {
                return false;
            };
            rest = after;
        }
        false
    };
    // An empty row above the text would count as its start too.
    (0..plain.len())
        .filter(|at| !plain[*at].is_empty() && begins(*at))
        .collect()
}

/// The keys that bring pi's fullscreen view to a marked message.
///
/// # Parameters
/// - `mark`: which one, counted from 1.
// TEST:turn_jump::tests[the_keys_count_from_the_top]
fn keys_to(mark: usize) -> Vec<u8> {
    let mut keys = TOP.to_vec();
    keys.extend(NEXT.repeat(mark));
    keys
}

/// Moves the agent's screen to the message.
///
/// # Parameters
/// - `view`: the pane's terminal.
/// - `goal`: the message.
/// - `cx`: the application (the waits run on it).
///
/// # Returns
/// Whether the message was seen on the screen. After `false` a fullscreen view stands at the counted mark, when there is
/// one: that is the best guess, and nothing else moved it.
pub async fn reach(view: &WeakEntity<TerminalView>, goal: &Goal, cx: &mut AsyncApp) -> bool {
    let Ok(fullscreen) = view.read_with(cx, |view, _| view.on_alt_screen()) else {
        return false;
    };
    if !fullscreen {
        return view
            .update(cx, |view, cx| {
                let row = goal.row_in(&view.live_rows(true));
                if let Some(row) = row {
                    view.show_row(row, cx);
                }
                row.is_some()
            })
            .unwrap_or(false);
    }
    let Some(mark) = goal.mark else {
        return false;
    };
    if press(view, goal, &keys_to(mark), cx).await {
        return true;
    }
    // The thinking of an answer is drawn above its text and can be longer than the screen.
    for _ in 0..PAGES {
        if press(view, goal, PAGE, cx).await {
            return true;
        }
    }
    for near in NEAR {
        let Some(mark) = mark.checked_add_signed(near).filter(|mark| *mark > 0) else {
            continue;
        };
        if press(view, goal, &keys_to(mark), cx).await {
            return true;
        }
    }
    let _ = view.update(cx, |view, _| view.send(&keys_to(mark)));
    false
}

/// Sends keys and waits until the message is on the screen.
///
/// # Parameters
/// - `view`: the pane's terminal.
/// - `goal`: the message.
/// - `keys`: the keys.
/// - `cx`: the application.
///
/// # Returns
/// Whether it was seen in two looks one after the other: the first one may still see the screen from before the keys.
async fn press(
    view: &WeakEntity<TerminalView>,
    goal: &Goal,
    keys: &[u8],
    cx: &mut AsyncApp,
) -> bool {
    if view.update(cx, |view, _| view.send(keys)).is_err() {
        return false;
    }
    let mut seen = false;
    for _ in 0..LOOKS {
        cx.background_executor().timer(LOOK).await;
        let Ok(now) = view.read_with(cx, |view, _| goal.is_on(&view.live_rows(false))) else {
            return false;
        };
        if now && seen {
            return true;
        }
        seen = now;
    }
    false
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the toolkit's glob import would put its own `test` attribute in place of the standard one.
    use super::{Goal, keys_to, rows_that_start};
    use crate::conversation::{Block, Kind};
    use std::sync::Arc;

    /// A block with a mark.
    fn block(text: &str, mark: usize) -> Block {
        Block {
            entry: Arc::from("1"),
            kind: Kind::Question,
            text: Arc::from(text),
            pictures: 0,
            mark: Some(mark),
        }
    }

    /// Rows of a screen.
    fn rows(text: &[&str]) -> Vec<String> {
        text.iter().map(|row| (*row).to_owned()).collect()
    }

    #[test]
    fn a_goal_counts_the_later_ones_that_begin_alike() {
        let blocks = [block("Go on", 1), block("Go on!", 2), block("Stop", 3)];
        let goal = Goal::of(&blocks, 0).unwrap();
        assert_eq!((goal.start.as_str(), goal.later), ("Goon", 1));
        assert_eq!(goal.mark, Some(1));
        assert_eq!(Goal::of(&blocks, 1).unwrap().later, 0);
        assert_eq!(Goal::of(&blocks, 3), None);
    }

    #[test]
    fn a_text_is_found_across_broken_lines() {
        let screen = rows(&["", " │ one two", "   three", "x one two three", "one two"]);
        assert_eq!(rows_that_start(&screen, "onetwothree"), [1]);
        assert_eq!(rows_that_start(&screen, "onetwo"), [1, 4]);
        assert!(rows_that_start(&screen, "").is_empty());
    }

    #[test]
    fn the_same_words_are_told_apart_from_the_end() {
        let screen = rows(&["Go on", "done", "Go on", "done"]);
        let blocks = [block("Go on", 1), block("Go on", 2), block("Go on", 3)];
        let row = |at| Goal::of(&blocks, at).unwrap().row_in(&screen);
        // The oldest one is not in the rows any more.
        assert_eq!((row(0), row(1), row(2)), (None, Some(0), Some(2)));
    }

    #[test]
    fn the_keys_count_from_the_top() {
        assert_eq!(keys_to(2), b"\x1b[1;5H\x1b[1;5B\x1b[1;5B");
    }
}
