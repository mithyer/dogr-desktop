//! The three columns side by side: the dividers that drag, and the square buttons in the four corners at the bottom of the
//! dividers that fold a side column away and show it again. A button shows only while the pointer is in the area it
//! belongs to (its column, or the corner of the terminal column), see [`layout::zone_at`].
//!
//! The widths, the limits and the folding order are the pure module [`crate::layout`]; this file is the engine wiring.
//! A divider is a thin strip laid over the boundary of two columns (it takes the pointer, the columns themselves stay
//! plain boxes). The buttons belong to the dividers: the one that folds the column on the left of a divider sits in that
//! column's bottom-right corner (an arrow to the left), the one that shows it again sits in the bottom-left corner of
//! the next column (an arrow to the right). They are drawn over the columns and take no width of their own. This is a
//! child module of `ui` so that it can reach the private fields of [`DogrApp`].
// TEST:layout::tests (the rules); the pointer handling is checked in a window (see docs/design.md, "Columns: dragging and folding")
use super::terminal_area::NoGhost;
use super::*;
use crate::layout::{Columns, Divider, Folded};

/// The width of the strip the pointer can grab at a divider, centred on the boundary of two columns.
const GRAB: f32 = 8.0;
/// The width of the line that turns accent while the strip is under the pointer.
const LINE: f32 = 2.0;
/// The side of a fold or show button.
const SQUARE: f32 = 22.0;
/// The distance of a corner button from the two edges of its corner (more than half of [`GRAB`], so the divider strip
/// never lies under it).
const CORNER_GAP: f32 = 6.0;
/// How opaque a corner button is while the pointer is elsewhere: it may lie over the last line of a list or a terminal.
const CORNER_REST: f32 = 0.7;
/// The room a list keeps empty at its bottom so that its last row can be scrolled clear of the corner buttons.
pub(super) const CORNER_ROOM: f32 = SQUARE + 2.0 * CORNER_GAP;

/// A column divider while the pointer carries it.
#[derive(Clone, Copy)]
pub(super) struct ColumnDrag(Divider);

/// What a corner button does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Corner {
    /// Folds the next column away (an arrow to the left, in the bottom-right corner of the column that goes).
    Fold,
    /// Shows the last folded column again (an arrow to the right, in the bottom-left corner of the next column).
    Show,
}

impl DogrApp {
    /// Draws the columns: the machines and spaces columns that show, the terminal column, and over them the divider
    /// strips and the corner buttons.
    ///
    /// Which buttons show: nothing folded, machines shows its fold button; machines folded, the first column on the
    /// right of it (spaces) shows the button that brings machines back and, in its other corner, the one that folds
    /// spaces; both folded, the terminal column shows the button that brings spaces back. Spaces cannot be folded
    /// before machines, and the columns come back in the reverse order.
    ///
    /// # Parameters
    /// - `columns`: which columns show and how wide, from [`layout::columns`].
    /// - `window`: the window (its height puts the buttons at the bottom).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The element that fills the window under the pop window.
    pub(super) fn columns_view(
        &self,
        columns: &Columns,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let machines = columns.machines.map(|width| {
            self.side_box(width)
                .child(self.machines_column(cx))
                .into_any_element()
        });
        let spaces = columns.spaces.map(|width| {
            self.side_box(width)
                .child(self.spaces_column(cx))
                .into_any_element()
        });
        let row = h_flex()
            .size_full()
            .children(machines)
            .children(spaces)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.terminal_column(window, cx)),
            );
        // The boundaries, measured from the window's left edge: `first` is the right edge of machines (or 0 when it is
        // not drawn) and `second` the right edge of spaces.
        let first = columns.machines.unwrap_or(0.0);
        let second = first + columns.spaces.unwrap_or(0.0);
        let height = f32::from(window.viewport_size().height);
        let bottom = height - CORNER_GAP - SQUARE;
        // The zone the pointer is in now (a click that changes the columns is answered at once, because the pointer's
        // place is kept and the zone is worked out from the columns of this frame).
        let pointer_zone = self
            .corner_pointer
            .and_then(|(x, y)| layout::zone_at(columns, x, y, height));
        // Whether a button at this place is drawn: only while the pointer is in the zone the button's middle lies in.
        let shown = |left: f32, top: f32| {
            pointer_zone.is_some()
                && layout::zone_at(columns, left + SQUARE / 2.0, top + SQUARE / 2.0, height)
                    == pointer_zone
        };
        let mut overlays = Vec::new();
        if columns.machines.is_some() && columns.spaces.is_some() {
            overlays.push(self.divider_strip(Divider::Machines, first));
        }
        if columns.spaces.is_some() {
            overlays.push(self.divider_strip(Divider::Spaces, second));
        }
        // The corner on the left of the first column that is drawn (the window's own left edge).
        let left_corner = CORNER_GAP;
        match self.folded {
            Folded::None => {
                // Bottom-right of machines.
                if columns.machines.is_some() && columns.spaces.is_some() {
                    overlays.extend(shown(first - CORNER_GAP - SQUARE, bottom).then(|| {
                        self.corner_button(
                            "fold-machines",
                            Corner::Fold,
                            "desktop.columns.hideMachines",
                            first - CORNER_GAP - SQUARE,
                            bottom,
                            cx,
                        )
                    }));
                }
            }
            Folded::Machines => {
                if columns.spaces.is_some() {
                    // Bottom-left of spaces: machines comes back. Bottom-right of spaces: spaces folds.
                    overlays.extend(shown(left_corner, bottom).then(|| {
                        self.corner_button(
                            "show-machines",
                            Corner::Show,
                            "desktop.columns.showMachines",
                            left_corner,
                            bottom,
                            cx,
                        )
                    }));
                    overlays.extend(shown(second - CORNER_GAP - SQUARE, bottom).then(|| {
                        self.corner_button(
                            "fold-spaces",
                            Corner::Fold,
                            "desktop.columns.hideSpaces",
                            second - CORNER_GAP - SQUARE,
                            bottom,
                            cx,
                        )
                    }));
                } else {
                    // A narrow window left no room for spaces: the way back is in the terminal's corner.
                    overlays.extend(shown(left_corner, bottom).then(|| {
                        self.corner_button(
                            "show-machines",
                            Corner::Show,
                            "desktop.columns.showMachines",
                            left_corner,
                            bottom,
                            cx,
                        )
                    }));
                }
            }
            Folded::Both => {
                // Bottom-left of the terminal column (which starts at the window's edge): spaces comes back.
                overlays.extend(shown(left_corner, bottom).then(|| {
                    self.corner_button(
                        "show-spaces",
                        Corner::Show,
                        "desktop.columns.showSpaces",
                        left_corner,
                        bottom,
                        cx,
                    )
                }));
            }
        }
        let frame = *columns;
        div()
            .size_full()
            .relative()
            .bg(p.canvas)
            // The pointer's place decides which corner buttons show. The press of a button hides nothing under it: the
            // move events stop while the pointer is on an occluding element (a button, a pop window), and then the
            // last place stays, which is the zone the pointer is still in.
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    let height = f32::from(window.viewport_size().height);
                    let at = (f32::from(event.position.x), f32::from(event.position.y));
                    let was = this
                        .corner_pointer
                        .and_then(|(x, y)| layout::zone_at(&frame, x, y, height));
                    this.corner_pointer = Some(at);
                    if layout::zone_at(&frame, at.0, at.1, height) != was {
                        cx.notify();
                    }
                }),
            )
            // The pointer left the window: no zone, so no button.
            .on_mouse_exit(cx.listener(|this, _: &MouseExitEvent, _, cx| {
                if this.corner_pointer.take().is_some() {
                    cx.notify();
                }
            }))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ColumnDrag>, window, cx| {
                    let ColumnDrag(divider) = *event.drag(cx);
                    let pointer = f32::from(event.event.position.x - event.bounds.origin.x);
                    let width = f32::from(window.viewport_size().width);
                    let next =
                        layout::dragged(width, this.side_widths, this.folded, divider, pointer);
                    if next != this.side_widths {
                        this.side_widths = next;
                        cx.notify();
                    }
                }),
            )
            .child(row)
            .children(overlays)
            .into_any_element()
    }

    /// The box of a side column: a fixed width and a line on its right edge.
    ///
    /// # Parameters
    /// - `width`: the column's width, from [`layout::columns`].
    ///
    /// # Returns
    /// The box; the column goes inside.
    fn side_box(&self, width: f32) -> Div {
        div()
            .w(px(width))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .border_r_1()
            .border_color(self.palette.border)
    }

    /// The strip the pointer takes to drag a divider, with the line that shows it.
    ///
    /// # Parameters
    /// - `divider`: the divider it moves.
    /// - `x`: the boundary's distance from the window's left edge.
    ///
    /// # Returns
    /// The strip, laid over the boundary the whole height of the window.
    fn divider_strip(&self, divider: Divider, x: f32) -> AnyElement {
        let p = &self.palette;
        let name = SharedString::from(match divider {
            Divider::Machines => "column-divider-machines",
            Divider::Spaces => "column-divider-spaces",
        });
        div()
            .id(name.clone())
            .group(name.clone())
            .absolute()
            .top_0()
            .h_full()
            .left(px(x - GRAB / 2.0))
            .w(px(GRAB))
            .cursor_col_resize()
            .on_drag(ColumnDrag(divider), |_, _, _, cx| cx.new(|_| NoGhost))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(px((GRAB - LINE) / 2.0))
                    .w(px(LINE))
                    .group_hover(name, |s| s.bg(p.accent)),
            )
            .into_any_element()
    }

    /// Folds the next side column away, or brings the last folded one back, and keeps the choice for the next start.
    /// What the corner buttons and the commands page do.
    ///
    /// # Parameters
    /// - `fold`: `true` to fold the next column away (machines first, then spaces), `false` to bring one back.
    /// - `cx`: the view context.
    // TEST:layout[folding_goes_machines_then_spaces_and_showing_goes_back]
    pub(super) fn fold_columns(&mut self, fold: bool, cx: &mut Context<Self>) {
        self.folded = if fold {
            self.folded.fold()
        } else {
            self.folded.unfold()
        };
        // The next start opens the columns the way they were left.
        self.settings.folded = self.folded;
        self.save_settings();
        // A pop window that belonged to a column that went has nothing to point at now.
        self.close_pop(cx);
        cx.notify();
    }

    /// A square corner button with an arrow: it folds the next column away or shows the last folded one again.
    ///
    /// # Parameters
    /// - `id`: the element's id.
    /// - `kind`: what the click does; it also picks the arrow (left to fold, right to show).
    /// - `tip`: the key of the tooltip text.
    /// - `left`: the button's distance from the window's left edge.
    /// - `top`: the button's distance from the window's top edge.
    /// - `cx`: the view context (the click handler).
    ///
    /// # Returns
    /// The button, laid over the columns. It is a little see-through until the pointer is on it, and it has no hole
    /// for whatever lies under it (a press on it must not reach that).
    fn corner_button(
        &self,
        id: &'static str,
        kind: Corner,
        tip: &'static str,
        left: f32,
        top: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let tip = t(tip);
        let icon = match kind {
            Corner::Fold => IconName::ChevronLeft,
            Corner::Show => IconName::ChevronRight,
        };
        div()
            .id(id)
            .absolute()
            .left(px(left))
            .top(px(top))
            .size(px(SQUARE))
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .border_1()
            .border_color(p.border)
            .bg(p.raised)
            .text_color(p.muted)
            .opacity(CORNER_REST)
            .hover(|s| s.bg(p.hover).text_color(p.foreground).opacity(1.0))
            .cursor_pointer()
            // The strip of a divider or a card may lie under the button: without this a press would reach it.
            .occlude()
            .tip(self, cx, id, tip)
            .on_click(cx.listener(move |this, _, _window, cx| {
                this.fold_columns(kind == Corner::Fold, cx);
            }))
            .child(Icon::new(icon).size_4())
            .into_any_element()
    }
}
