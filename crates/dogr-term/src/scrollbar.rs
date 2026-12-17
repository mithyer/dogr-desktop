//! The scroll bar of a terminal: where its thumb sits for the rows the program has kept, and what a drag of the
//! thumb means. Pure arithmetic with no GPUI in it, so it is tested without a window; the view draws it.
//!
//! Not copied from herdr-app (it has no scroll bar here); the numbers (`total`, `offset`, `len`) are what
//! libghostty reports through [`crate::vt::Vt::scrollbar`].

/// The shortest thumb, in logical pixels, so it can still be grabbed in a very long history.
pub const MIN_THUMB: f32 = 24.0;

/// How long the thumb stays fully in sight after the last scroll, as the lists' bars (the toolkit's own timing).
pub const IDLE: std::time::Duration = std::time::Duration::from_secs(2);

/// How long the thumb takes to fade away once [`IDLE`] is over.
pub const FADE: std::time::Duration = std::time::Duration::from_millis(500);

/// How much of the thumb shows `age` after the last scroll: all of it for [`IDLE`], then a straight fade over
/// [`FADE`], then nothing.
///
/// # Parameters
/// - `age`: the time since the history last moved.
///
/// # Returns
/// A factor from 0.0 (gone) to 1.0 (fully shown).
// TEST:scrollbar::tests[the_thumb_stays_then_fades_then_is_gone]
pub fn shown(age: std::time::Duration) -> f32 {
    if age <= IDLE {
        1.0
    } else if age >= IDLE + FADE {
        0.0
    } else {
        1.0 - (age - IDLE).as_secs_f32() / FADE.as_secs_f32()
    }
}

/// Whether a screen shows older rows than the newest: some rows lie below the page in sight.
///
/// # Parameters
/// - `total`: all rows the terminal keeps (history and screen).
/// - `offset`: the first visible row.
/// - `len`: how many rows are visible.
///
/// # Returns
/// `true` when the last visible row is not the last row there is (the "jump to the newest output" button shows).
// TEST:scrollbar::tests[a_page_above_the_newest_row_is_scrolled_back]
pub fn is_scrolled_back(total: u64, offset: u64, len: u64) -> bool {
    offset.saturating_add(len) < total
}

/// Where the thumb sits in the track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    /// Distance of the thumb's top from the track's top, in logical pixels.
    pub top: f32,
    /// The thumb's height, in logical pixels.
    pub height: f32,
}

/// The thumb for a screen that shows `len` of `total` rows from row `offset`.
///
/// # Parameters
/// - `total`: all rows the terminal keeps (history and screen).
/// - `offset`: the first visible row.
/// - `len`: how many rows are visible.
/// - `track`: the track's height in logical pixels.
///
/// # Returns
/// The thumb, or `None` when everything is visible (no history, or an alternate screen): then there is nothing to
/// scroll and no bar is drawn.
// TEST:scrollbar::tests[no_history_no_thumb, the_thumb_is_as_long_as_the_screen_is_of_the_history, the_thumb_ends_at_the_bottom]
pub fn thumb(total: u64, offset: u64, len: u64, track: f32) -> Option<Thumb> {
    if len == 0 || total <= len || track <= 0.0 {
        return None;
    }
    let height = (track * len as f32 / total as f32).clamp(MIN_THUMB.min(track), track);
    let room = track - height;
    let last = total - len;
    let top = room * (offset.min(last) as f32 / last as f32);
    Some(Thumb { top, height })
}

/// The first visible row for a thumb whose top is `top` pixels below the track's top: the reverse of [`thumb`].
///
/// # Parameters
/// - `total`: all rows the terminal keeps.
/// - `len`: how many rows are visible.
/// - `track`: the track's height in logical pixels.
/// - `thumb_height`: the thumb's height (from [`thumb`]).
/// - `top`: where the thumb's top is wanted; it may lie outside the track (the pointer left it), it is clamped.
///
/// # Returns
/// The row to scroll to, between 0 and the last row that still fills the screen.
// TEST:scrollbar::tests[a_dragged_thumb_gives_back_the_row_it_shows, a_thumb_dragged_out_of_the_track_stops_at_the_ends]
pub fn row_at(total: u64, len: u64, track: f32, thumb_height: f32, top: f32) -> u64 {
    let room = track - thumb_height;
    if total <= len || room <= 0.0 {
        return 0;
    }
    let fraction = (top / room).clamp(0.0, 1.0);
    ((total - len) as f32 * fraction).round() as u64
}

/// How far below the thumb's top the pointer holds it, for a press at `y` (pixels below the track's top).
///
/// A press on the thumb keeps the pointer where it is on the thumb; a press elsewhere in the track takes the thumb
/// by its middle, so the thumb jumps under the pointer.
///
/// # Parameters
/// - `thumb`: the thumb now.
/// - `y`: the press, below the track's top.
///
/// # Returns
/// The grab distance, in logical pixels.
// TEST:scrollbar::tests[a_press_on_the_thumb_keeps_its_place, a_press_beside_the_thumb_takes_it_by_the_middle]
pub fn grab(thumb: Thumb, y: f32) -> f32 {
    if y >= thumb.top && y <= thumb.top + thumb.height {
        y - thumb.top
    } else {
        thumb.height / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::{FADE, IDLE, MIN_THUMB, Thumb, grab, is_scrolled_back, row_at, shown, thumb};

    /// A page that ends at the last row is not scrolled back (also when there is no history); one above it is.
    #[test]
    fn a_page_above_the_newest_row_is_scrolled_back() {
        assert!(!is_scrolled_back(24, 0, 24));
        assert!(!is_scrolled_back(500, 476, 24));
        assert!(is_scrolled_back(500, 475, 24));
        assert!(is_scrolled_back(500, 0, 24));
        // Nothing measured yet: nothing is scrolled.
        assert!(!is_scrolled_back(0, 0, 0));
    }

    #[test]
    fn no_history_no_thumb() {
        // A screen that shows all rows, an empty screen and an unmeasured track have nothing to scroll.
        assert_eq!(thumb(24, 0, 24, 400.0), None);
        assert_eq!(thumb(10, 0, 24, 400.0), None);
        assert_eq!(thumb(100, 0, 0, 400.0), None);
        assert_eq!(thumb(100, 0, 24, 0.0), None);
    }

    #[test]
    fn the_thumb_is_as_long_as_the_screen_is_of_the_history() {
        // 24 of 96 rows: a quarter of the track, at the top while the first rows show.
        let t = thumb(96, 0, 24, 400.0).unwrap();
        assert_eq!((t.top, t.height), (0.0, 100.0));
        // A very long history never shrinks the thumb below the grip size.
        assert_eq!(thumb(1_000_000, 0, 24, 400.0).unwrap().height, MIN_THUMB);
        // A track shorter than the grip size is filled by the thumb.
        assert_eq!(thumb(100, 0, 24, 10.0).unwrap().height, 10.0);
    }

    #[test]
    fn the_thumb_ends_at_the_bottom() {
        // The newest rows show (offset = total - len): the thumb touches the track's end.
        let t = thumb(96, 72, 24, 400.0).unwrap();
        assert_eq!(t.top + t.height, 400.0);
        // An offset past the end (a screen that grew) is held at the end.
        assert_eq!(thumb(96, 500, 24, 400.0).unwrap().top, 300.0);
        // Half way.
        let t = thumb(96, 36, 24, 400.0).unwrap();
        assert_eq!(t.top, 150.0);
    }

    #[test]
    fn a_dragged_thumb_gives_back_the_row_it_shows() {
        for offset in [0, 1, 17, 36, 71, 72] {
            let t = thumb(96, offset, 24, 400.0).unwrap();
            assert_eq!(
                row_at(96, 24, 400.0, t.height, t.top),
                offset,
                "row {offset}"
            );
        }
    }

    #[test]
    fn a_thumb_dragged_out_of_the_track_stops_at_the_ends() {
        assert_eq!(row_at(96, 24, 400.0, 100.0, -50.0), 0);
        assert_eq!(row_at(96, 24, 400.0, 100.0, 900.0), 72);
        // Nothing to scroll.
        assert_eq!(row_at(24, 24, 400.0, 100.0, 50.0), 0);
        assert_eq!(row_at(96, 24, 100.0, 100.0, 50.0), 0);
    }

    #[test]
    fn the_thumb_stays_then_fades_then_is_gone() {
        use std::time::Duration;
        assert_eq!(shown(Duration::ZERO), 1.0);
        assert_eq!(shown(IDLE), 1.0);
        let half = shown(IDLE + FADE / 2);
        assert!((half - 0.5).abs() < 0.001, "{half}");
        assert_eq!(shown(IDLE + FADE), 0.0);
        assert_eq!(shown(Duration::from_secs(60)), 0.0);
    }

    #[test]
    fn a_press_on_the_thumb_keeps_its_place() {
        let t = Thumb {
            top: 100.0,
            height: 60.0,
        };
        assert_eq!(grab(t, 130.0), 30.0);
        assert_eq!(grab(t, 100.0), 0.0);
        assert_eq!(grab(t, 160.0), 60.0);
    }

    #[test]
    fn a_press_beside_the_thumb_takes_it_by_the_middle() {
        let t = Thumb {
            top: 100.0,
            height: 60.0,
        };
        assert_eq!(grab(t, 10.0), 30.0);
        assert_eq!(grab(t, 300.0), 30.0);
    }
}
