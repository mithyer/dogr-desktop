//! The small round status dot of an agent or a pane, and the ring that marks work going on right now.
//!
//! Every status is a plain round dot in its colour. The dot of an agent that is working is a ring instead: the same
//! circle with its middle cut out, so the surface shows through the hole. That makes "working" readable at a glance
//! without depending on the colour alone. The colour still comes from the theme; this module only draws a shape.

use gpui_kit::*;

/// The side of a status dot in logical pixels (a plain dot and the box of a ring).
pub const DOT_SIDE: f32 = 8.0;

/// The thickness of the ring of a working dot, in logical pixels. The hole is what is left of [`DOT_SIDE`]: with 2.5 px
/// the hole is 3 px wide (the ring was 2 px with a 4 px hole at first; 2.5 px since 2026-12-02, after the owner tried 3 px
/// and took it back).
pub const RING_WIDTH: f32 = 2.5;

/// The width of the hole in the middle of a working dot, in logical pixels.
///
/// # Returns
/// [`DOT_SIDE`] without the ring on both sides; it is never negative.
///
/// TEST:status_dot[the_ring_leaves_a_hole_in_the_middle]
pub fn ring_hole() -> f32 {
    (DOT_SIDE - 2.0 * RING_WIDTH).max(0.0)
}

/// A status dot.
///
/// # Parameters
/// - `colour`: the dot's colour, a theme colour.
/// - `working`: whether the agent is working right now; its dot is a ring (the middle cut out), any other is a full
///   circle.
///
/// # Returns
/// An element of [`DOT_SIDE`] by [`DOT_SIDE`] that does not shrink.
pub fn status_dot(colour: Hsla, working: bool) -> Div {
    let base = div().size(px(DOT_SIDE)).flex_none().rounded_full();
    if working {
        // A border on a fully rounded box is a ring: the fill stays empty, so the hole shows what is behind the dot.
        base.border(px(RING_WIDTH)).border_color(colour)
    } else {
        base.bg(colour)
    }
}

#[cfg(test)]
mod tests {
    use super::{DOT_SIDE, ring_hole};

    #[test]
    fn the_ring_leaves_a_hole_in_the_middle() {
        // What is left in the middle is a real hole: at least one pixel wide and narrower than the dot.
        assert!(ring_hole() >= 1.0, "hole {}", ring_hole());
        assert!(ring_hole() < DOT_SIDE);
        assert!((ring_hole() - 3.0).abs() < 1e-4);
    }
}
