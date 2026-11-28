//! The three columns side by side: the dividers that drag, the buttons that fold a side column away and the small button
//! at the window's left edge that brings it back.
//!
//! The widths, the limits and the folding order are the pure module [`crate::layout`]; this file is the engine wiring.
//! A divider is a thin strip laid over the boundary of two columns (it takes the pointer, the columns themselves stay
//! plain boxes). A fold button sits in the middle of a divider; while something is folded the window's left edge has
//! one button that shows the last folded column again. It is drawn over the columns and takes no width of its own. It is a child module of `ui` so that it can reach the
//! private fields of [`DogrApp`].
// TEST:layout::tests (the rules); the pointer handling is checked in a window (see docs/design.md, "Columns: dragging and folding")
use super::terminal_area::NoGhost;
use super::*;
use crate::layout::{Columns, Divider, Folded};
use gpui_kit::component::tooltip::Tooltip;

/// The width of the strip the pointer can grab at a divider, centred on the boundary of two columns.
const GRAB: f32 = 8.0;
/// The width of the line that turns accent while the strip is under the pointer.
const LINE: f32 = 2.0;
/// The width of a fold button on a divider.
const FOLD_WIDTH: f32 = 16.0;
/// The width of the show button at the window's left edge: narrow, so it covers little of the first column.
const SHOW_WIDTH: f32 = 12.0;
/// The height of a fold button.
const FOLD_HEIGHT: f32 = 40.0;

/// A column divider while the pointer carries it.
#[derive(Clone, Copy)]
pub(super) struct ColumnDrag(Divider);

impl DogrApp {
    /// Draws the columns: the machines and spaces columns that show, the terminal column, and over them the divider
    /// strips, the fold buttons and (while something is folded) the show button at the left edge.
    ///
    /// # Parameters
    /// - `columns`: which columns show and how wide, from [`layout::columns`].
    /// - `window`: the window (its height centres the buttons).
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
                    .child(self.terminal_column(cx)),
            );
        // The boundaries, measured from the window's left edge.
        let first = columns.machines.unwrap_or(0.0);
        let second = first + columns.spaces.unwrap_or(0.0);
        let middle = f32::from(window.viewport_size().height) / 2.0;
        let mut overlays = Vec::new();
        if let (Some(_), Some(_)) = (columns.machines, columns.spaces) {
            overlays.push(self.divider_strip(Divider::Machines, first));
            overlays.push(self.fold_button(
                "fold-machines",
                IconName::ChevronLeft,
                "desktop.columns.hideMachines",
                first,
                middle,
                cx,
            ));
        }
        if columns.spaces.is_some() {
            overlays.push(self.divider_strip(Divider::Spaces, second));
            // The spaces column folds only after machines: the button is there while machines is folded.
            if self.folded == Folded::Machines {
                overlays.push(self.fold_button(
                    "fold-spaces",
                    IconName::ChevronLeft,
                    "desktop.columns.hideSpaces",
                    second,
                    middle,
                    cx,
                ));
            }
        }
        // Something is folded: the way back sits at the left edge, over whatever column is there.
        if self.folded != Folded::None {
            overlays.push(self.show_button(middle, cx));
        }
        div()
            .size_full()
            .relative()
            .bg(p.canvas)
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

    /// The button at the window's left edge that shows the last folded column again.
    ///
    /// # Parameters
    /// - `middle`: half the window's height.
    /// - `cx`: the view context (the click handler).
    ///
    /// # Returns
    /// The button, laid over the window's left edge; it takes no width of its own.
    fn show_button(&self, middle: f32, cx: &mut Context<Self>) -> AnyElement {
        // The spaces column was folded last when both are folded, so it comes back first.
        let tip = if self.folded == Folded::Both {
            "desktop.columns.showSpaces"
        } else {
            "desktop.columns.showMachines"
        };
        self.fold_pill("show-columns", IconName::ChevronRight, tip, SHOW_WIDTH, cx)
            // Square on the window's edge, round on the inside.
            .rounded_l_none()
            .absolute()
            .left_0()
            .top(px(middle - FOLD_HEIGHT / 2.0))
            .on_click(cx.listener(|this, _, _window, cx| {
                this.folded = this.folded.unfold();
                // A pop window that belonged to a column that was hidden has nothing to point at now.
                this.close_pop(cx);
                cx.notify();
            }))
            .into_any_element()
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

    /// A fold button that sits in the middle of a divider.
    ///
    /// # Parameters
    /// - `id`: the element's id.
    /// - `icon`: the picture.
    /// - `tip`: the key of the tooltip text.
    /// - `x`: the divider's distance from the window's left edge.
    /// - `middle`: half the window's height.
    /// - `cx`: the view context (the click handler).
    ///
    /// # Returns
    /// The button, laid over the divider; a click folds the next column away.
    fn fold_button(
        &self,
        id: &'static str,
        icon: IconName,
        tip: &'static str,
        x: f32,
        middle: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.fold_pill(id, icon, tip, FOLD_WIDTH, cx)
            .absolute()
            .left(px(x - FOLD_WIDTH / 2.0))
            .top(px(middle - FOLD_HEIGHT / 2.0))
            .on_click(cx.listener(|this, _, _window, cx| {
                this.folded = this.folded.fold();
                // A pop window that belonged to the column that is gone has nothing to point at now.
                this.close_pop(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The look of a fold or show button: a small pill with an arrow, a tooltip and no hole for the divider strip
    /// underneath it (a press on it must not start a drag).
    ///
    /// # Parameters
    /// - `id`: the element's id.
    /// - `icon`: the picture.
    /// - `tip`: the key of the tooltip text.
    /// - `width`: the pill's width.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The pill; the caller adds its position and click handler.
    fn fold_pill(
        &self,
        id: &'static str,
        icon: IconName,
        tip: &'static str,
        width: f32,
        _cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let tip = t(tip);
        div()
            .id(id)
            .w(px(width))
            .h(px(FOLD_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.raised)
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            // The strip of the divider lies under the button: without this a press on the button would grab it.
            .occlude()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(Icon::new(icon).size(px(10.0)))
    }
}
