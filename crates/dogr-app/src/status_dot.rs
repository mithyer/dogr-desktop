//! The small round status dot of an agent or a pane, and the slow blink that marks work going on right now.
//!
//! Every status is a plain round dot in its colour. The dot of an agent that is working is the same solid circle, but it
//! blinks: its opacity swings between full and a quarter and back, as the dot of a working agent does in the iOS app
//! (`StatusDot` with `blinks`, `Blinking` in `app-ios/Herdogr/Sources/Theme.swift`: ease in and out over 0.8 s, back and
//! forth without a break). The colour still comes from the theme; this module only draws a shape and says how bright it is.
//!
//! The blink is drawn from the clock, not from an animation of GPUI: an animation asks for a new frame on every display
//! refresh and, with this app's single large view, that would redraw the whole window 60 times a second. Instead the
//! window's blink timer ([`BLINK_STEP`]) asks for a redraw a few times a second, and only while a working dot was drawn
//! in the last frame ([`take_blink_asked`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;

/// The side of a status dot in logical pixels.
pub const DOT_SIDE: f32 = 8.0;

/// The time of one swing, from full to dim (or back), as in the iOS app. A whole blink (full, dim, full) takes twice this.
pub const BLINK_HALF: Duration = Duration::from_millis(800);

/// How dim the dot gets at the bottom of a blink (the iOS app uses 0.25).
pub const BLINK_DIM: f32 = 0.25;

/// How often the window redraws while a working dot is on show. About 12 frames a second is smooth enough for a dot of
/// 8 px and costs a twelfth of what an animation frame loop would.
pub const BLINK_STEP: Duration = Duration::from_millis(80);

/// Set by [`status_dot`] whenever it draws a working dot; read and cleared by [`take_blink_asked`].
static BLINK_ASKED: AtomicBool = AtomicBool::new(false);

/// The moment the blink clock started, so that every working dot blinks in step.
static BLINK_START: OnceLock<Instant> = OnceLock::new();

/// How bright a blinking dot is at a given time of the blink clock.
///
/// The curve is the iOS one: it starts at full strength, eases down to [`BLINK_DIM`] over [`BLINK_HALF`], eases back up
/// over the next [`BLINK_HALF`], and repeats. The ease is a smoothstep (slow at both ends), close to the system's
/// ease-in-out.
///
/// # Parameters
/// - `at`: the time since the blink clock started.
///
/// # Returns
/// The opacity to draw, between [`BLINK_DIM`] and 1.
///
/// TEST:status_dot[the_blink_swings_between_full_and_dim, the_blink_repeats_and_never_leaves_its_range]
pub fn blink_opacity(at: Duration) -> f32 {
    let half = BLINK_HALF.as_secs_f32();
    // Where we are in the whole blink, 0 to 2 halves; the second half runs backwards (auto reverse).
    let turn = (at.as_secs_f32() / half) % 2.0;
    let x = if turn <= 1.0 { turn } else { 2.0 - turn };
    let eased = x * x * (3.0 - 2.0 * x);
    1.0 - (1.0 - BLINK_DIM) * eased
}

/// Whether a working dot has been drawn since the last call, and forgets it.
///
/// The window's blink timer calls this every [`BLINK_STEP`]: only when it says yes is a redraw asked for, so a window
/// without a working agent stays idle.
///
/// # Returns
/// `true` when at least one working dot was drawn since the last call.
///
/// TEST:status_dot[a_drawn_working_dot_asks_for_the_next_frame_once]
pub fn take_blink_asked() -> bool {
    BLINK_ASKED.swap(false, Ordering::Relaxed)
}

/// A status dot.
///
/// # Parameters
/// - `colour`: the dot's colour, a theme colour.
/// - `working`: whether the agent is working right now; its dot blinks (see [`blink_opacity`]), any other stays still.
///
/// # Returns
/// An element of [`DOT_SIDE`] by [`DOT_SIDE`] that does not shrink.
// TEST:status_dot[a_drawn_working_dot_asks_for_the_next_frame_once]
pub fn status_dot(colour: Hsla, working: bool) -> Div {
    let base = div().size(px(DOT_SIDE)).flex_none().rounded_full();
    if working {
        // Say that a frame later than this one is wanted, then take the brightness from the shared clock.
        BLINK_ASKED.store(true, Ordering::Relaxed);
        let at = BLINK_START.get_or_init(Instant::now).elapsed();
        base.bg(colour.opacity(blink_opacity(at)))
    } else {
        base.bg(colour)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{BLINK_DIM, BLINK_HALF, blink_opacity, status_dot, take_blink_asked};

    #[test]
    fn the_blink_swings_between_full_and_dim() {
        // Full at the start, dim after one half, full again after two, as the iOS blink does.
        assert!((blink_opacity(Duration::ZERO) - 1.0).abs() < 1e-4);
        assert!((blink_opacity(BLINK_HALF) - BLINK_DIM).abs() < 1e-4);
        assert!((blink_opacity(BLINK_HALF * 2) - 1.0).abs() < 1e-4);
        // Halfway down it is halfway between the two (the ease is symmetric).
        let middle = blink_opacity(BLINK_HALF / 2);
        assert!((middle - (1.0 + BLINK_DIM) / 2.0).abs() < 1e-4, "{middle}");
        // The way back mirrors the way down.
        let down = blink_opacity(BLINK_HALF / 4);
        let up = blink_opacity(BLINK_HALF * 2 - BLINK_HALF / 4);
        assert!((down - up).abs() < 1e-4);
    }

    #[test]
    fn the_blink_repeats_and_never_leaves_its_range() {
        for ms in (0..10_000).step_by(37) {
            let o = blink_opacity(Duration::from_millis(ms));
            assert!((BLINK_DIM - 1e-4..=1.0 + 1e-4).contains(&o), "{ms} ms: {o}");
        }
        let a = blink_opacity(Duration::from_millis(300));
        let b = blink_opacity(Duration::from_millis(300) + BLINK_HALF * 2);
        assert!((a - b).abs() < 1e-4);
    }

    #[test]
    fn a_drawn_working_dot_asks_for_the_next_frame_once() {
        use gpui_kit::*;
        // The flag is process-wide and other tests may draw dots too, so start from a known state.
        take_blink_asked();
        let colour = hsla(0.3, 0.8, 0.5, 1.0);
        // A still dot asks for nothing.
        let _ = status_dot(colour, false);
        assert!(!take_blink_asked());
        // A working one asks, and asking is forgotten once it has been read.
        let _ = status_dot(colour, true);
        assert!(take_blink_asked());
        assert!(!take_blink_asked());
    }
}
