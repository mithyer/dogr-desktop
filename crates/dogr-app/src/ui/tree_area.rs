//! The connector line of the workspace column's tree.
//!
//! The chosen thing inside a card (a pane row, or a worktree's card) is not outlined: one line goes down from under the
//! mark in the card's title and turns right into it (owner, 2026-12-24). It runs in a gutter left of everything a card
//! holds. Every open card has the gutter, chosen or not, so nothing moves sideways when the choice changes.
//!
//! The line is made of pieces, one per item of the card's column, so no layout has to be measured: an item above the
//! chosen one draws a piece that passes it, the chosen one draws the corner. Where it ends is decided by
//! [`crate::workspaces::Card::line_end`].
//!
//! It is a child module of `ui` so that it can reach the private fields of [`DogrApp`].
use super::*;
use gpui_kit::relative;

/// The width of the gutter left of what a card holds, at 100 %.
const GUTTER: f32 = 14.0;
/// Where the line runs, from the card's content edge: the middle of the 18 wide mark in a card's title.
const TRUNK_X: f32 = 9.0;
/// The thickness of the line, not scaled: the thickness of the outline it replaced.
const LINE: f32 = 2.0;
/// How far the arm of the corner reaches past the gutter, into the padding of what it points at.
const REACH: f32 = 3.0;
/// The space between the items of a card's column (`gap_1`), which a piece of the line has to cross.
const GAP: f32 = 4.0;
/// The padding of a pane row inside a card (`px_2`), left of its first line.
const ROW_PAD_X: f32 = 8.0;
/// The padding of a pane row inside a card (`py_1`), above its first line.
const ROW_PAD_Y: f32 = 4.0;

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
            Trunk::Elbow(y) => lane.child(self.corner(0.0).top(-self.ui(GAP)).h(self.ui(GAP + y))),
        }
    }

    /// The first piece of the line, under the mark of a card's title, down to the bottom of the header (which must be
    /// `relative`).
    ///
    /// # Parameters
    /// - `below`: how far under the header's top the mark ends, at 100 %.
    pub(super) fn trunk_start(&self, below: f32) -> Div {
        self.trunk_piece().top(self.ui(below)).bottom_0()
    }

    /// The corner into the chosen pane row. The row's first line draws it (and must be `relative`), so it turns at the
    /// middle of that line however high the row is.
    pub(super) fn row_corner(&self) -> Div {
        self.corner(GUTTER + ROW_PAD_X)
            .top(-self.ui(ROW_PAD_Y + GAP))
            .bottom(relative(0.5))
    }

    /// A straight piece of the line. The caller sets its top and bottom.
    fn trunk_piece(&self) -> Div {
        div()
            .absolute()
            .left(self.ui(TRUNK_X) - px(LINE / 2.0))
            .w(px(LINE))
            .bg(self.palette.accent)
    }

    /// The corner of the line: down, then right. The caller sets its top and its height.
    ///
    /// # Parameters
    /// - `origin`: how far right of the card's content edge the element that holds the corner starts, at 100 %.
    fn corner(&self, origin: f32) -> Div {
        div()
            .absolute()
            .left(self.ui(TRUNK_X - origin) - px(LINE / 2.0))
            .w(self.ui(GUTTER + REACH - TRUNK_X) + px(LINE / 2.0))
            .border_l_2()
            .border_b_2()
            .border_color(self.palette.accent)
            .rounded_bl(self.ui(4.0))
    }
}
