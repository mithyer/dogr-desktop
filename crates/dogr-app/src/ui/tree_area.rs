//! The connector line of the workspace column's tree.
//!
//! The chosen thing inside a card (a pane row, or a worktree's card) is not outlined: a line joins it to the card's title
//! (owner, 2026-12-24). It comes out of the left edge of the title's mark, turns down, turns right and ends at a small dot
//! in front of what is chosen (until 2026-12-25 it started at a dot of its own, left of the mark). It runs in the card's own left padding, so what a card holds is indented by a few pixels only. Every
//! open card has that indent, chosen or not, so nothing moves sideways when the choice changes.
//!
//! A worktree's card has the same line. The dot its parent's line ends at is where the worktree's own line starts (which
//! then does not come out of the worktree's mark), so the two read as one tree; this needs the worktree card's left padding to equal a first-level card's (8).
//!
//! The line is made of pieces, one per item of the card's column, so no layout has to be measured: an item above the
//! chosen one draws a piece that passes it, the chosen one draws the corner. Where it ends is decided by
//! [`crate::workspaces::Card::line_end`].
//!
//! It is a child module of `ui` so that it can reach the private fields of [`DogrApp`].
use super::*;
use gpui_kit::relative;

/// How far what a card holds is indented, at 100 %.
const GUTTER: f32 = 4.0;
/// Where the line goes down, from the card's content edge, at 100 %: negative, so in the card's left padding.
const TRUNK_X: f32 = -4.0;
/// The thickness of the line, not scaled: the thickness of the outline it replaced.
const LINE: f32 = 2.0;
/// The width of the dot the line ends at, at 100 %.
const DOT: f32 = 5.0;
/// The space between the items of a card's column (`gap_1`), which a piece of the line has to cross.
const GAP: f32 = 4.0;
/// The radius of the line's turns, at 100 %. Not more than the 4 of `TRUNK_X`: the turn out of a card's mark has only that
/// much room.
const TURN: f32 = 4.0;
/// The padding of a pane row inside a card (`px_2`), left of its first line.
const ROW_PAD_X: f32 = 8.0;
/// The padding of a pane row inside a card (`py_1`), above its first line.
const ROW_PAD_Y: f32 = 4.0;
/// Where the line ends, from the card's content edge: the middle of a row's left padding. In a worktree's card it is
/// also where that card's own line starts (indent 4, left padding 8, less the 4 of `TRUNK_X`).
const END_X: f32 = GUTTER + ROW_PAD_X / 2.0;

/// What one item of a card's column does with the line.
#[derive(Clone, Copy)]
pub(super) enum Trunk {
    /// No line here: nothing is chosen at or below this item, or the item draws the corner itself (a pane row).
    Off,
    /// The line passes the item on its way down.
    Pass,
    /// The line ends here: the corner turns at this height below the item's top, at 100 %.
    Elbow(f32),
}

impl DogrApp {
    /// One item of a card's column: the content right of the gutter, with its piece of the line.
    ///
    /// # Parameters
    /// - `trunk`: what this item does with the line.
    /// - `content`: what the item shows.
    pub(super) fn trunk_lane(&self, trunk: Trunk, content: impl IntoElement) -> Div {
        let lane = div().relative().pl(self.ui(GUTTER)).child(content);
        match trunk {
            Trunk::Off => lane,
            Trunk::Pass => lane.child(self.trunk_piece().top(-self.ui(GAP)).bottom_0()),
            // The box ends half a line below `y`, so that the middle of its arm is at `y`.
            Trunk::Elbow(y) => lane.child(
                self.corner(0.0)
                    .top(-self.ui(GAP))
                    .h(self.ui(GAP + y) + px(LINE / 2.0)),
            ),
        }
    }

    /// The first piece of the line: out of the left edge of a card's mark, then down to the bottom of the header (which must
    /// be `relative`, with the mark at its left edge).
    ///
    /// # Parameters
    /// - `middle`: how far under the header's top the middle of the mark is, at 100 %.
    /// - `from_mark`: whether the line comes out of the mark. `false` for a worktree's card that its parent's line ends at:
    ///   the line then goes straight down from that line's end dot.
    pub(super) fn trunk_start(&self, middle: f32, from_mark: bool) -> Div {
        if !from_mark {
            return self.trunk_piece().top(self.ui(middle)).bottom_0();
        }
        // The box's right side is the header's left edge, where the mark begins, so the arm touches the mark and does not
        // cover it. It starts half a line above `middle`, so that the middle of the arm is at `middle`.
        div()
            .absolute()
            .left(self.ui(TRUNK_X) - px(LINE / 2.0))
            .right(relative(1.0))
            .top(self.ui(middle) - px(LINE / 2.0))
            .bottom_0()
            .border_l_2()
            .border_t_2()
            .border_color(self.palette.accent)
            .rounded_tl(self.ui(TURN))
    }

    /// The corner into the chosen pane row. The row's first line draws it (and must be `relative`), so it turns at the
    /// middle of that line however high the row is.
    pub(super) fn row_corner(&self) -> Div {
        self.corner(GUTTER + ROW_PAD_X)
            .top(-self.ui(ROW_PAD_Y + GAP))
            .bottom(relative(0.5))
            .mb(-px(LINE / 2.0))
    }

    /// The dot at the end of the line. The caller places it.
    fn trunk_dot(&self) -> Div {
        div()
            .absolute()
            .size(self.ui(DOT))
            .rounded_full()
            .bg(self.palette.accent)
    }

    /// A straight piece of the line. The caller sets its top and bottom.
    fn trunk_piece(&self) -> Div {
        div()
            .absolute()
            .left(self.ui(TRUNK_X) - px(LINE / 2.0))
            .w(px(LINE))
            .bg(self.palette.accent)
    }

    /// The corner of the line: down, then right, with the dot it ends at. The caller sets its top and its height.
    ///
    /// # Parameters
    /// - `origin`: how far right of the card's content edge the element that holds the corner starts, at 100 %.
    fn corner(&self, origin: f32) -> Div {
        let radius = self.ui(DOT / 2.0);
        div()
            .absolute()
            .left(self.ui(TRUNK_X - origin) - px(LINE / 2.0))
            .w(self.ui(END_X - TRUNK_X) + px(LINE / 2.0))
            .border_l_2()
            .border_b_2()
            .border_color(self.palette.accent)
            .rounded_bl(self.ui(TURN))
            // Placed inside the borders, so half a line lower than the box's inner bottom is the middle of the arm.
            .child(
                self.trunk_dot()
                    .right(-radius)
                    .bottom(-radius - px(LINE / 2.0)),
            )
    }
}
