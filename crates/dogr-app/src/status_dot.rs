//! The small round status dot of an agent or a pane, and the notched one that marks work going on right now.
//!
//! Every status is a plain round dot in its colour. A dot of an agent that is working has a thin wedge of the circle
//! cut out (the sector from 0 to 45 degrees, counted from the right and turning towards the top, so the notch opens to
//! the right, a little above the middle), so that "working" reads at a glance without depending on the colour alone.
//! The colour still comes from the theme; this module only draws a shape.

use gpui_kit::*;

/// The side of a status dot in logical pixels (a plain dot and the box of a notched one).
pub const DOT_SIDE: f32 = 8.0;

/// The size of the wedge that is cut out of a working dot, in degrees: the sector from 0 degrees (3 o'clock) up to this
/// angle, counted counter-clockwise on the screen.
pub const NOTCH_DEGREES: f32 = 45.0;

/// The two ends of the arc of a notched dot, which is the whole circle except the wedge between them.
///
/// The circle is turned the way a clock face is read on a screen (y grows downwards): the arc starts on the upper right
/// diagonal ([`NOTCH_DEGREES`] counter-clockwise from the right) and runs the long way round, through the top, the left
/// and the bottom, to the right end (3 o'clock). The wedge that is left out is therefore the one between the right end
/// and the diagonal: the sector from 0 to 45 degrees, counted counter-clockwise from the right.
///
/// # Parameters
/// - `centre`: the middle of the dot, as `(x, y)`.
/// - `radius`: the radius of the dot.
///
/// # Returns
/// The point where the arc starts (upper right diagonal) and the point where it ends (right).
///
/// TEST:status_dot[the_notch_is_the_wedge_from_zero_to_forty_five_degrees]
pub fn notch_ends(centre: (f32, f32), radius: f32) -> ((f32, f32), (f32, f32)) {
    let angle = NOTCH_DEGREES.to_radians();
    (
        // y grows downwards, so "up" is a smaller y.
        (
            centre.0 + radius * angle.cos(),
            centre.1 - radius * angle.sin(),
        ),
        (centre.0 + radius, centre.1),
    )
}

/// A status dot.
///
/// # Parameters
/// - `colour`: the dot's colour, a theme colour.
/// - `working`: whether the agent is working right now; its dot has the wedge cut out, any other is a full circle.
///
/// # Returns
/// An element of [`DOT_SIDE`] by [`DOT_SIDE`] that does not shrink.
pub fn status_dot(colour: Hsla, working: bool) -> Div {
    let base = div().size(px(DOT_SIDE)).flex_none();
    if !working {
        return base.rounded_full().bg(colour);
    }
    base.child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2.0;
                let centre = bounds.center();
                let (start, end) = notch_ends((f32::from(centre.x), f32::from(centre.y)), radius);
                let at = |(x, y): (f32, f32)| point(Pixels::from(x), Pixels::from(y));
                // From the middle to the start of the arc, the long way round (more than half a turn, against the
                // clock on the screen) to its end, and back to the middle: the circle without the wedge.
                let mut path = PathBuilder::fill();
                path.move_to(centre);
                path.line_to(at(start));
                path.arc_to(point(px(radius), px(radius)), px(0.0), true, false, at(end));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::notch_ends;

    /// Whether two numbers are the same up to the rounding of an `f32`.
    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn the_notch_is_the_wedge_from_zero_to_forty_five_degrees() {
        // The arc ends straight to the right of the middle (0 degrees) and starts on the upper right diagonal
        // (45 degrees: as far up as it is right of the middle; y grows downwards, so "up" is a smaller y).
        let (start, end) = notch_ends((10.0, 20.0), 4.0);
        let side = 4.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(near(start.0, 10.0 + side), "start x {}", start.0);
        assert!(near(start.1, 20.0 - side), "start y {}", start.1);
        assert_eq!(end, (14.0, 20.0));
    }
}
