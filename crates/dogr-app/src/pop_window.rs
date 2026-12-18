//! The pop window: a panel that opens next to the element the person used to ask for it (the trigger), with a small
//! arrow that points at the middle of that element, not at the exact spot of the click. The settings page, the "add a
//! machine" page and the details of a machine, a workspace or a pane live in one.
//!
//! The window never covers the whole screen. A click anywhere outside it closes it and is swallowed (nothing below
//! reacts to that click), and Esc closes it too.
//!
//! One kind of panel has no trigger to point at: the settings page. [`PopWindow::centered`] makes it a dialog in the
//! middle of the window, with no arrow, over a veil that fades the window behind it; the closing is the same.
//! [`PopWindow::top`] hangs such a dialog from the top centre of the window instead (the settings page does).
//!
//! The side, the flip and the clamp into the window are done by `gpui_kit::base::Positioner`; this file adds the
//! panel's chrome, the arrow and the closing. The arithmetic of the arrow is plain `f32` code at the top of the file so
//! that it can be tested without a window.

use crate::hover_tip::Kind;
use crate::palette::Palette;
use gpui_kit::base::{Align, POPUP_PRIORITY, Placement, Positioner, ResolvedPosition};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

actions!(
    pop_window,
    [
        /// Closes the pop window that is open.
        ClosePop
    ]
);

/// Key context of the pop window: the Esc binding only works while the keyboard focus is inside it, so the terminal
/// still gets its own Esc.
const CONTEXT: &str = "PopWindow";

/// How far the arrow reaches out of the panel, in logical pixels.
pub const ARROW_HEIGHT: f32 = 10.0;

/// The width of the arrow where it meets the panel.
pub const ARROW_BASE: f32 = 18.0;

/// The radius of the panel's corners; the arrow keeps this far (plus half its base) from every corner.
pub const CORNER_RADIUS: f32 = 6.0;

/// The space kept between the panel and the edge of the window.
pub const WINDOW_MARGIN: f32 = 8.0;

/// The panel's border width (the arrow's inner triangle covers it so the outline looks like one line).
pub const BORDER: f32 = 1.0;

/// The space kept between a centred dialog and the edge of the window (more than [`WINDOW_MARGIN`]: a dialog in the
/// middle must show that it floats).
pub const DIALOG_MARGIN: f32 = 24.0;

/// The space kept above a dialog that is anchored to the top of the window ([`PopWindow::top`]): more than
/// [`DIALOG_MARGIN`], so the dialog sits a little below the window's top edge (the see-through title bar included)
/// instead of touching it.
pub const DIALOG_TOP_GAP: f32 = 48.0;

/// How strongly the veil behind a centred dialog hides the window (the canvas colour at this opacity).
pub const DIALOG_VEIL: f32 = 0.6;

/// The transparent gap between a dialog's panel and its footer card (not scaled with the interface, like
/// [`DIALOG_MARGIN`]): the window behind the veil shows through it, so the footer reads as a card of its own.
pub const FOOTER_GAP: f32 = 10.0;

/// The most height the scrolling part of a dialog may take.
///
/// # Parameters
/// - `max_height`: the height limit of the whole dialog ([`dialog_size`]): the panel, the gap and the footer card.
/// - `footer_height`: the height of the footer card under the panel, its two border lines included (0 when there is
///   none, and then there is no gap either).
///
/// # Returns
/// What is left for the page after the panel's two border lines, the gap and the footer card; never negative.
// TEST:pop_window::tests[a_footer_takes_its_room_from_the_page]
fn scroll_limit(max_height: f32, footer_height: f32) -> f32 {
    let below = if footer_height > 0.0 {
        footer_height + FOOTER_GAP
    } else {
        0.0
    };
    (max_height - 2.0 * BORDER - below).max(0.0)
}

/// The most of the window's height a centred dialog may take; a page that is taller scrolls, with a scroll bar that
/// stays in sight (the owner's rule of 2026-12-01: a settings page grows with the window, up to 80 %).
pub const DIALOG_HEIGHT_SHARE: f32 = 0.8;

/// The size of a centred dialog: the wanted size, made smaller when the window leaves less room.
///
/// # Parameters
/// - `width`: the wanted width.
/// - `max_height`: the wanted height limit (the content scrolls beyond it); pass `f32::MAX` to let the window decide.
/// - `viewport_width`: the window's width.
/// - `viewport_height`: the window's height.
///
/// # Returns
/// The width and the height limit. The width keeps [`DIALOG_MARGIN`] from the window's edges; the height is at most
/// [`DIALOG_HEIGHT_SHARE`] of the window's height and also keeps the margin; neither is ever below zero.
// TEST:pop_window[a_dialog_keeps_its_margin_to_the_window, a_dialog_takes_at_most_four_fifths_of_the_height]
pub fn dialog_size(
    width: f32,
    max_height: f32,
    viewport_width: f32,
    viewport_height: f32,
) -> (f32, f32) {
    (
        width.min(viewport_width - 2.0 * DIALOG_MARGIN).max(0.0),
        max_height
            .min(viewport_height * DIALOG_HEIGHT_SHARE)
            .min(viewport_height - 2.0 * DIALOG_MARGIN)
            .max(0.0),
    )
}

/// The size of a dialog that hangs from the top of the window ([`DIALOG_TOP_GAP`] below its edge).
///
/// # Parameters
/// - `width`: the wanted width.
/// - `max_height`: the wanted height limit.
/// - `viewport_width`: the window's width.
/// - `viewport_height`: the window's height.
///
/// # Returns
/// The same as [`dialog_size`], with the height limit lowered so that the gap above and [`DIALOG_MARGIN`] below both
/// stay free (it matters only in a low window: otherwise the share of the height is the limit already).
// TEST:pop_window[a_top_dialog_keeps_its_gap_to_the_top_and_the_margin_below]
pub fn top_dialog_size(
    width: f32,
    max_height: f32,
    viewport_width: f32,
    viewport_height: f32,
) -> (f32, f32) {
    let (width, height) = dialog_size(width, max_height, viewport_width, viewport_height);
    (
        width,
        height
            .min(viewport_height - DIALOG_TOP_GAP - DIALOG_MARGIN)
            .max(0.0),
    )
}

/// Binds Esc for the pop window. Called once at start.
///
/// # Parameters
/// - `cx`: the application.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", ClosePop, Some(CONTEXT))]);
}

/// Which way the arrow points, which also says on which side of the trigger the panel opens.
// TEST:pop_window[side_and_arrow_agree]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowDir {
    /// The arrow points up: the panel is below the trigger.
    Up,
    /// The arrow points down: the panel is above the trigger.
    Down,
    /// The arrow points left: the panel is to the right of the trigger.
    Left,
    /// The arrow points right: the panel is to the left of the trigger.
    Right,
    /// The window decides: below if it fits, else above, else the side with more room.
    Auto,
}

impl ArrowDir {
    /// The side of the trigger the panel prefers.
    ///
    /// # Returns
    /// The placement to ask the positioner for; `Auto` asks for "below".
    pub fn preferred_side(self) -> Placement {
        match self {
            ArrowDir::Up | ArrowDir::Auto => Placement::Bottom,
            ArrowDir::Down => Placement::Top,
            ArrowDir::Left => Placement::Right,
            ArrowDir::Right => Placement::Left,
        }
    }

    /// The arrow that belongs to the side the panel really got.
    ///
    /// # Parameters
    /// - `side`: the side of the trigger the panel was put on.
    ///
    /// # Returns
    /// The direction the arrow must point (never `Auto`).
    pub fn of_side(side: Placement) -> ArrowDir {
        match side {
            Placement::Bottom => ArrowDir::Up,
            Placement::Top => ArrowDir::Down,
            Placement::Right => ArrowDir::Left,
            Placement::Left => ArrowDir::Right,
        }
    }
}

/// A rectangle in window coordinates, as plain numbers (so the arrow can be tested without a window).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

/// Where along the panel's edge the arrow sits: under the target, but never closer to a corner than the corner's radius
/// plus half of the arrow's base.
///
/// # Parameters
/// - `click`: the target's coordinate along the edge (x for a top or bottom edge, y for a left or right one); the
///   caller passes the middle of the trigger ([`trigger_middle`]).
/// - `start`: the edge's first coordinate on the same axis.
/// - `length`: the edge's length.
///
/// # Returns
/// The distance from `start` to the middle of the arrow's base; the edge's middle when the edge is too short to hold
/// the arrow away from both corners.
// TEST:pop_window[arrow_offset_follows_the_click, arrow_offset_keeps_away_from_corners, arrow_offset_on_a_short_edge]
pub fn arrow_offset(click: f32, start: f32, length: f32) -> f32 {
    let reach = CORNER_RADIUS + ARROW_BASE / 2.0;
    if length < reach * 2.0 {
        return length / 2.0;
    }
    (click - start).clamp(reach, length - reach)
}

/// The coordinate, along the panel's edge, of the middle of the trigger: the point the arrow must sit under.
///
/// # Parameters
/// - `trigger`: the trigger's bounds in window coordinates.
/// - `dir`: which way the arrow points (`Auto` is treated like `Up`).
///
/// # Returns
/// The trigger's middle x for an arrow on a top or bottom edge, its middle y for one on a left or right edge.
// TEST:pop_window[the_arrow_aims_at_the_middle_of_the_trigger]
pub fn trigger_middle(trigger: Rect, dir: ArrowDir) -> f32 {
    match dir {
        ArrowDir::Left | ArrowDir::Right => trigger.y + trigger.h / 2.0,
        _ => trigger.x + trigger.w / 2.0,
    }
}

/// Whether the arrow still points at the trigger after the positioner moved the panel.
///
/// When the panel is taller than the room on either side of the trigger, the positioner pushes it back into the window
/// and it may end up over the trigger; an arrow at its edge would then point at nothing, so the caller leaves it out.
///
/// # Parameters
/// - `panel`: the panel's bounds.
/// - `dir`: which way the arrow points (`Auto` is treated like `Up`).
/// - `trigger`: the trigger's bounds, in window coordinates.
///
/// # Returns
/// `true` when the panel's edge that carries the arrow is no farther from the trigger's near edge than the arrow is
/// long (and the trigger is not under the panel).
// TEST:pop_window[arrow_is_left_out_when_the_panel_covers_the_trigger, arrow_stays_when_the_panel_is_where_it_was_asked]
pub fn arrow_points_at_trigger(panel: Rect, dir: ArrowDir, trigger: Rect) -> bool {
    // How far the trigger's near edge is from the arrow's edge, measured out of the panel: positive means outside it.
    let gap = match dir {
        ArrowDir::Up | ArrowDir::Auto => panel.y - (trigger.y + trigger.h),
        ArrowDir::Down => trigger.y - (panel.y + panel.h),
        ArrowDir::Left => panel.x - (trigger.x + trigger.w),
        ArrowDir::Right => trigger.x - (panel.x + panel.w),
    };
    // A little slack: the positioner keeps the gap it was given, which is the arrow's length.
    (0.0..=ARROW_HEIGHT + 4.0).contains(&gap)
}

/// The three corners of the arrow.
///
/// The arrow is drawn twice: once in the border colour (`inset` 0) and once, smaller, in the panel's colour
/// (`inset` = [`BORDER`]). The second one is moved into the panel by the border's width, so it wipes out the border
/// line under the arrow and what is left looks like one outline that goes up into the arrow.
///
/// # Parameters
/// - `panel`: the panel's bounds.
/// - `dir`: which way the arrow points (`Auto` is treated like `Up`: callers pass the resolved direction).
/// - `offset`: the distance from the start of the panel's edge to the middle of the arrow's base ([`arrow_offset`]).
/// - `inset`: 0 for the outer triangle, the border width for the inner one.
///
/// # Returns
/// The two base corners, then the tip, in window coordinates.
// TEST:pop_window[outer_triangle_reaches_out, inner_triangle_sits_inside_the_outer]
pub fn arrow_triangle(panel: Rect, dir: ArrowDir, offset: f32, inset: f32) -> [(f32, f32); 3] {
    let half = ARROW_BASE / 2.0;
    // The slanted sides, moved inwards by `inset`, are still parallel to the outer ones: they are `inset * slope` closer
    // along the lateral axis.
    let slope = (1.0 + (half / ARROW_HEIGHT).powi(2)).sqrt();
    let base_half = half * (1.0 + inset / ARROW_HEIGHT) - inset * slope;
    let tip = ARROW_HEIGHT * (1.0 - inset * slope / half);
    // `v` is the distance along the edge from the arrow's middle, `u` the distance out of the panel.
    let to = |v: f32, u: f32| match dir {
        ArrowDir::Up | ArrowDir::Auto => (panel.x + offset + v, panel.y - u),
        ArrowDir::Down => (panel.x + offset + v, panel.y + panel.h + u),
        ArrowDir::Left => (panel.x - u, panel.y + offset + v),
        ArrowDir::Right => (panel.x + panel.w + u, panel.y + offset + v),
    };
    [to(-base_half, -inset), to(base_half, -inset), to(0.0, tip)]
}

/// Paints the arrow of a resolved panel.
///
/// # Parameters
/// - `window`: the window (the paint phase only).
/// - `resolved`: where the positioner put the panel and on which side.
/// - `trigger`: the element the arrow must point at.
/// - `border`: the colour of the outline.
/// - `fill`: the colour of the panel.
fn paint_arrow(
    window: &mut Window,
    resolved: ResolvedPosition,
    trigger: Bounds<Pixels>,
    border: Hsla,
    fill: Hsla,
) {
    // Corner positioning has no side and therefore no arrow.
    let Some(side) = resolved.placement else {
        return;
    };
    let dir = ArrowDir::of_side(side);
    let bounds = resolved.bounds;
    let panel = Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        w: f32::from(bounds.size.width),
        h: f32::from(bounds.size.height),
    };
    let target = Rect {
        x: f32::from(trigger.origin.x),
        y: f32::from(trigger.origin.y),
        w: f32::from(trigger.size.width),
        h: f32::from(trigger.size.height),
    };
    if !arrow_points_at_trigger(panel, dir, target) {
        return;
    }
    // The arrow sits under the middle of the trigger, wherever in it the click was.
    let offset = match dir {
        ArrowDir::Left | ArrowDir::Right => {
            arrow_offset(trigger_middle(target, dir), panel.y, panel.h)
        }
        _ => arrow_offset(trigger_middle(target, dir), panel.x, panel.w),
    };
    for (inset, colour) in [(0.0, border), (BORDER, fill)] {
        let [a, b, tip] = arrow_triangle(panel, dir, offset, inset);
        let mut path = PathBuilder::fill();
        path.move_to(point(px(a.0), px(a.1)));
        path.line_to(point(px(b.0), px(b.1)));
        path.line_to(point(px(tip.0), px(tip.1)));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, colour);
        }
    }
}

/// A bubble with an arrow that points at an element (the trigger) and takes no part in the mouse: it has no layer under
/// it and no hit area of its own, so a click anywhere (also on the bubble) goes to whatever is below. It never closes
/// by itself; its owner stops drawing it. The side, the flip and the clamp into the window are done by the same
/// positioner as for a [`PopWindow`], and the arrow is the same one.
///
/// Put it among the children of a full-window element (the host is `absolute` and covers its parent).
#[derive(IntoElement)]
pub struct Hint {
    /// The element the arrow points at, in window coordinates.
    anchor: Bounds<Pixels>,
    /// The text of the bubble.
    text: SharedString,
    /// The fill of the bubble and of the arrow.
    fill: Hsla,
    /// The colour of the text.
    ink: Hsla,
    /// The colour of the edge line of the bubble and of the arrow.
    edge: Hsla,
    /// Whether the bubble is small (the hover hint) instead of roomy (the swap hint).
    compact: bool,
    /// A second, smaller line under the text (what a click on the thing does), if any.
    note: Option<SharedString>,
    /// The asset path of the picture in front of the text (a question mark for an explanation, an i for a text shown whole,
    /// a branch for the branch bar); `None` for the plain text of the swap hint.
    picture: Option<&'static str>,
    /// A smaller, dimmer text after the text, on the same line (the age in the branch bar), if any.
    tail: Option<SharedString>,
    /// The side of the anchor the bubble opens on (`Bottom` for a hint; the branch bar opens at the right).
    side: Placement,
    /// The shortcut of the thing, as a last line with a keyboard picture in front, if it has one.
    shortcut: Option<SharedString>,
}

impl Hint {
    /// The widest the bubble gets before its text wraps, in logical pixels.
    const MAX_WIDTH: f32 = 320.0;

    /// Makes a hint.
    ///
    /// # Parameters
    /// - `anchor`: the bounds of the element to point at (below it the bubble opens; above it when there is no room).
    /// - `palette`: the theme's colours.
    /// - `text`: what the bubble says.
    ///
    /// # Returns
    /// The hint.
    pub fn new(anchor: Bounds<Pixels>, palette: Palette, text: SharedString) -> Self {
        Hint {
            anchor,
            fill: palette.popover,
            ink: palette.foreground,
            edge: palette.border,
            text,
            compact: false,
            note: None,
            picture: None,
            tail: None,
            side: Placement::Bottom,
            shortcut: None,
        }
    }

    /// Adds a second, smaller and dimmer line under the text of the bubble.
    ///
    /// # Parameters
    /// - `note`: the line, or `None` for a bubble with the text alone.
    ///
    /// # Returns
    /// The hint, with the line.
    pub fn with_note(mut self, note: Option<SharedString>) -> Self {
        self.note = note;
        self
    }

    /// Puts a picture in front of the text that says what kind of text it is.
    ///
    /// # Parameters
    /// - `kind`: an explanation of a button ([`Kind::Help`]) or a text shown whole ([`Kind::Full`]).
    ///
    /// # Returns
    /// The hint, with the picture.
    pub fn with_kind(mut self, kind: Kind) -> Self {
        self.picture = Some(kind.picture());
        self
    }

    /// Adds the shortcut of the thing as the last line of the bubble, with a keyboard picture in front.
    ///
    /// # Parameters
    /// - `shortcut`: the keys, such as `Cmd+,`, or `None` for no line.
    ///
    /// # Returns
    /// The hint, with the line.
    pub fn with_shortcut(mut self, shortcut: Option<SharedString>) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// Makes the small dark hint of a hovered button: translucent dark fill, light text, a thin light edge, a tighter
    /// padding. The colours come from the theme, see `hover_tip::bubble_colours`.
    ///
    /// # Parameters
    /// - `anchor`: the bounds of the button to point at.
    /// - `palette`: the theme's colours.
    /// - `text`: what the button does.
    ///
    /// # Returns
    /// The hint.
    // TEST:hover_tip::tests[the_bubble_is_dark_with_light_text_on_either_theme]
    pub fn hover(anchor: Bounds<Pixels>, palette: Palette, text: SharedString) -> Self {
        let (fill, ink) = crate::hover_tip::bubble_colours(palette.background, palette.foreground);
        Hint {
            anchor,
            fill,
            ink,
            edge: ink.opacity(crate::hover_tip::EDGE),
            text,
            compact: true,
            note: None,
            picture: None,
            tail: None,
            side: Placement::Bottom,
            shortcut: None,
        }
    }

    /// Makes the branch bar: the bubble of a card or a pane row in the compact tree, at the right of the thing, over the
    /// terminal area. It looks like the details window (the popover's fill and edge), is one line, and takes no click.
    ///
    /// # Parameters
    /// - `anchor`: the bounds of the card's header or of the row to point at.
    /// - `palette`: the theme's colours.
    /// - `branch`: the branch, shown with the branch picture in front; `None` when there is none.
    /// - `age`: how long the status has lasted, shown dimmer after the branch (alone when there is no branch).
    ///
    /// # Returns
    /// The hint; it opens at the right of the anchor and flips to the left when there is no room.
    // TEST:pop_window::tests[the_branch_bar_says_the_branch_then_the_age]
    pub fn branch(
        anchor: Bounds<Pixels>,
        palette: Palette,
        branch: Option<SharedString>,
        age: Option<SharedString>,
    ) -> Self {
        let mut hint = Hint::new(anchor, palette, SharedString::default());
        hint.compact = true;
        hint.side = Placement::Right;
        match branch {
            Some(branch) => {
                hint.text = branch;
                hint.picture = Some(crate::icons::BRANCH_PATH);
                hint.tail = age;
            }
            None => hint.text = age.unwrap_or_default(),
        }
        hint
    }
}

impl RenderOnce for Hint {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        // The positioner reports where it put the bubble before the children paint; the arrow reads it from here.
        let resolved: Rc<Cell<Option<ResolvedPosition>>> = Rc::new(Cell::new(None));
        let anchor = self.anchor;
        let (border, fill) = (self.edge, self.fill);
        let arrow = canvas(|_, _, _| (), {
            let resolved = resolved.clone();
            move |_, (), window, _| {
                if let Some(resolved) = resolved.get() {
                    paint_arrow(window, resolved, anchor, border, fill);
                }
            }
        })
        .absolute()
        .size_0();
        // No id, no handler and no scrolling: the bubble has no hit area, so the mouse reaches what is below.
        let bubble = div().max_w(px(Self::MAX_WIDTH));
        let bubble = if self.compact {
            bubble.px_2().py_1()
        } else {
            bubble.px_3().py_1p5()
        };
        let bubble = bubble
            .rounded(px(CORNER_RADIUS))
            .border_1()
            .border_color(self.edge)
            .bg(self.fill)
            .text_sm()
            .text_color(self.ink)
            // The text, with its picture in front when it has a kind. The picture sits in a box as tall as one line of
            // the text, so it stays beside the first line when the text wraps.
            .child(
                h_flex()
                    .gap(px(HINT_PICTURE_GAP))
                    .items_start()
                    .children(
                        self.picture
                            .map(|path| hint_picture(path, HINT_LINE, self.ink)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .line_height(rems(HINT_LINE))
                            .child(self.text),
                    )
                    .children(self.tail.map(|tail| {
                        div()
                            .flex_none()
                            .ml_1()
                            .line_height(rems(HINT_LINE))
                            .text_xs()
                            .text_color(self.ink.opacity(0.7))
                            .child(tail)
                    })),
            )
            // The line that says what a click does: smaller and dimmer than the text it belongs to, and lined up with
            // the text (not under the picture).
            .children(self.note.map(|note| {
                div()
                    .mt_1()
                    .pl(rems(if self.picture.is_some() {
                        HINT_TEXT_INDENT
                    } else {
                        0.0
                    }))
                    .text_xs()
                    .text_color(self.ink.opacity(0.7))
                    .child(note)
            }))
            // The shortcut: a keyboard picture and the keys, in the same column as the first picture.
            .children(self.shortcut.map(|keys| {
                h_flex()
                    .mt_1()
                    .gap(px(HINT_PICTURE_GAP))
                    .items_start()
                    .child(hint_picture(
                        crate::icons::KEYBOARD_PATH,
                        HINT_NOTE_LINE,
                        self.ink.opacity(0.85),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .line_height(rems(HINT_NOTE_LINE))
                            .text_xs()
                            .text_color(self.ink.opacity(0.85))
                            .child(keys),
                    )
            }));
        let positioned = Positioner::side(anchor)
            .placement(self.side)
            .align(Align::Center)
            .offset(px(ARROW_HEIGHT))
            .margin(px(WINDOW_MARGIN))
            .on_position(move |position| resolved.set(Some(position)))
            .child(div().relative().child(bubble).child(arrow));
        div()
            .absolute()
            .inset_0()
            .child(deferred(positioned).with_priority(POPUP_PRIORITY))
    }
}

/// The height of one line of the hint's text, in rem (the pictures and the line height follow the interface scale).
const HINT_LINE: f32 = 1.25;

/// The height of one line of the hint's smaller lines (the note and the shortcut), in rem.
const HINT_NOTE_LINE: f32 = 1.0;

/// The width of the column that holds the pictures in front of a hint's lines, in rem; the pictures are as wide as the
/// column (a smaller keyboard picture loses its keys).
const HINT_PICTURE_WIDTH: f32 = 0.875;

/// The space between a picture and its text, in logical pixels.
const HINT_PICTURE_GAP: f32 = 6.0;

/// How far the note is moved in so that it lines up with the text: the picture column plus the gap, in rem (the gap
/// is 6 px, 0.375 rem at the default size).
const HINT_TEXT_INDENT: f32 = HINT_PICTURE_WIDTH + 0.375;

/// A one-colour picture in front of a line of a hint: a column of fixed width, as tall as the line, with the picture
/// in its middle.
///
/// # Parameters
/// - `path`: the asset path of the picture.
/// - `line`: the height of the line it belongs to, in rem.
/// - `ink`: its colour.
///
/// # Returns
/// The element; it does not shrink.
fn hint_picture(path: &'static str, line: f32, ink: Hsla) -> Div {
    div()
        .w(rems(HINT_PICTURE_WIDTH))
        .h(rems(line))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .path(path)
                .size(rems(HINT_PICTURE_WIDTH))
                .flex_none()
                .text_color(ink),
        )
}

/// What closes a pop window: it gets the window and the application, and does whatever the owner of the panel needs.
type CloseHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A panel that opens at a place, with an arrow that points at it.
///
/// Put it among the children of a full-window element (the host is `absolute` and covers its parent); it draws a layer
/// behind the panel that swallows the click that closes it.
#[derive(IntoElement)]
pub struct PopWindow {
    /// The element the panel belongs to (the trigger), in window coordinates; the arrow points at its middle.
    anchor: Bounds<Pixels>,
    /// Which way the arrow points; decides the side the panel prefers.
    dir: ArrowDir,
    /// The wanted width of the panel (made smaller when the window is narrower).
    width: f32,
    /// The wanted height limit of the panel (the content scrolls beyond it; made smaller when the window is lower).
    max_height: f32,
    /// The theme's colours.
    palette: Palette,
    /// The focus of the panel: the keyboard goes here when it opens, and Esc works while the focus is inside.
    focus: FocusHandle,
    /// What closes it (a click outside, Esc).
    on_close: CloseHandler,
    /// What the panel shows.
    content: AnyElement,
    /// Whether the panel is a dialog in the middle of the window (no arrow, a veil behind it) instead of a window at
    /// its trigger.
    centered: bool,
    /// Whether a dialog hangs from the top centre of the window ([`DIALOG_TOP_GAP`] below its edge) instead of sitting in
    /// the middle. Only a dialog ([`PopWindow::centered`]) reads it.
    top: bool,
    /// A part that stays under the scrolling page, always in sight (a dialog only), and its height in logical pixels.
    /// The height is fixed and given by the caller, because the page above it must be told how much room is left.
    footer: Option<(AnyElement, f32)>,
}

/// A trigger that is only a place (a click on empty space, or an element that is not on screen).
///
/// # Parameters
/// - `at`: the place, in window coordinates.
///
/// # Returns
/// A bounds one pixel wide and high at that place.
pub fn around(at: Point<Pixels>) -> Bounds<Pixels> {
    Bounds {
        origin: at,
        size: size(px(1.0), px(1.0)),
    }
}

impl PopWindow {
    /// Makes a pop window.
    ///
    /// # Parameters
    /// - `anchor`: the bounds of the element the person used (button, card, row), in window coordinates. The panel
    ///   opens next to it and the arrow points at its middle. For a place without an element use [`around`].
    /// - `palette`: the theme's colours.
    /// - `focus`: the panel's focus handle (the caller moves the keyboard into it when the panel opens).
    /// - `on_close`: what to do when the person clicks outside or presses Esc.
    /// - `content`: what the panel shows.
    ///
    /// # Returns
    /// The pop window, 480 pixels wide, up to 640 high, arrow chosen by the window.
    pub fn new(
        anchor: Bounds<Pixels>,
        palette: Palette,
        focus: FocusHandle,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        content: impl IntoElement,
    ) -> Self {
        PopWindow {
            anchor,
            dir: ArrowDir::Auto,
            width: 480.0,
            max_height: 640.0,
            palette,
            focus,
            on_close: Rc::new(on_close),
            content: content.into_any_element(),
            centered: false,
            top: false,
            footer: None,
        }
    }

    /// Puts a card under the panel that does not scroll with the page: the page scrolls in the panel, the card stays in
    /// sight. The card has its own border, ground and rounded corners, and a transparent gap ([`FOOTER_GAP`]) separates
    /// it from the panel. Only a dialog ([`PopWindow::centered`]) shows it; a small window at its trigger leaves it out.
    ///
    /// # Parameters
    /// - `footer`: what to put in the card; it fills the card (give it no border or ground of its own). The card is
    ///   exactly `height` high, so the content must not need more room: it is clipped, not grown.
    /// - `height`: the card's height in logical pixels, its two border lines ([`BORDER`]) included. The page above is
    ///   limited to the room that is left, so a wrong value pushes the dialog past its limit.
    // TEST:pop_window::tests[a_footer_takes_its_room_from_the_page]
    pub fn footer(mut self, footer: impl IntoElement, height: f32) -> Self {
        self.footer = Some((footer.into_any_element(), height));
        self
    }

    /// Makes the panel a dialog in the middle of the window: no arrow, a veil behind it, and the anchor is not used.
    // TEST:pop_window[a_dialog_keeps_its_margin_to_the_window]
    pub fn centered(mut self) -> Self {
        self.centered = true;
        self
    }

    /// Hangs a dialog ([`PopWindow::centered`]) from the top centre of the window, [`DIALOG_TOP_GAP`] below its edge,
    /// instead of putting it in the middle: a page whose height changes between its tabs then keeps its top edge in the
    /// same place, and only its bottom edge moves. The veil and the closing are the same.
    // TEST:pop_window[a_top_dialog_keeps_its_gap_to_the_top_and_the_margin_below]
    pub fn top(mut self) -> Self {
        self.top = true;
        self
    }

    /// Sets the wanted width.
    ///
    /// # Parameters
    /// - `width`: logical pixels.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Sets the wanted height limit.
    ///
    /// # Parameters
    /// - `height`: logical pixels.
    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = height;
        self
    }

    /// Sets which way the arrow points (and so the side the panel prefers).
    ///
    /// # Parameters
    /// - `dir`: the direction.
    pub fn arrow(mut self, dir: ArrowDir) -> Self {
        self.dir = dir;
        self
    }
}

impl RenderOnce for PopWindow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.centered {
            return self.render_dialog(window, cx).into_any_element();
        }
        let p = self.palette;
        let viewport = window.viewport_size();
        // Never wider or higher than the window leaves room for.
        let width = self
            .width
            .min(f32::from(viewport.width) - 2.0 * WINDOW_MARGIN);
        let max_height = self
            .max_height
            .min(f32::from(viewport.height) - 2.0 * WINDOW_MARGIN - ARROW_HEIGHT);

        // The positioner reports where it put the panel before the children paint; the arrow reads it from here.
        let resolved: Rc<Cell<Option<ResolvedPosition>>> = Rc::new(Cell::new(None));
        let anchor = self.anchor;
        let (border, fill) = (p.border, p.popover);
        let arrow = canvas(|_, _, _| (), {
            let resolved = resolved.clone();
            move |_, (), window, _| {
                if let Some(resolved) = resolved.get() {
                    paint_arrow(window, resolved, anchor, border, fill);
                }
            }
        })
        .absolute()
        .size_0();

        let close = self.on_close.clone();
        let panel = div()
            .id("pop-window")
            .w(px(width))
            .max_h(px(max_height))
            .overflow_y_scroll()
            .rounded(px(CORNER_RADIUS))
            .border_1()
            .border_color(p.border)
            .bg(p.popover)
            .text_color(p.foreground)
            .child(self.content);
        // The panel and its arrow. The arrow is outside the panel's box, so this wrapper does not clip.
        let shell = div()
            .relative()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(move |_: &ClosePop, window, cx| close(window, cx))
            .child(panel)
            .child(arrow);
        let positioned = Positioner::side(anchor)
            .placement(self.dir.preferred_side())
            .align(Align::Center)
            // The gap is the arrow: its tip touches the trigger, its base the panel.
            .offset(px(ARROW_HEIGHT))
            .margin(px(WINDOW_MARGIN))
            .occlude()
            .on_position(move |position| resolved.set(Some(position)))
            .child(shell);

        // A transparent layer under the panel and over everything else: a click on it closes the pop window and goes
        // no further (nothing below reacts to it).
        let close = self.on_close;
        let backdrop = div()
            .id("pop-window-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_any_mouse_down(move |_, window, cx| {
                cx.stop_propagation();
                close(window, cx);
            });
        div()
            .absolute()
            .inset_0()
            .child(deferred(backdrop).with_priority(POPUP_PRIORITY - 1))
            .child(deferred(positioned).with_priority(POPUP_PRIORITY))
            .into_any_element()
    }
}

impl PopWindow {
    /// Draws the panel as a dialog in the middle of the window.
    ///
    /// The veil behind it is the canvas colour at [`DIALOG_VEIL`], so it fades the window toward the theme's own
    /// background (lighter on a light theme, darker on a dark one). A click on the veil closes the dialog and goes no
    /// further, like the click outside a pop window; a click on the dialog itself does not reach the veil because the
    /// dialog occludes it.
    ///
    /// A page taller than the room scrolls, and its scroll bar is always in sight (not only while scrolling): the person
    /// sees at once that there is more below.
    ///
    /// # Parameters
    /// - `self`: the pop window (its anchor is not used).
    /// - `window`: the window, for its size and for the scroll position kept between frames.
    /// - `cx`: the application.
    ///
    /// # Returns
    /// The element to put over the screen.
    fn render_dialog(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.palette;
        let viewport = window.viewport_size();
        let size_of = if self.top {
            top_dialog_size
        } else {
            dialog_size
        };
        let (width, max_height) = size_of(
            self.width,
            self.max_height,
            f32::from(viewport.width),
            f32::from(viewport.height),
        );
        let close = self.on_close.clone();
        let (footer, footer_height) = match self.footer {
            Some((element, height)) => (Some(element), height),
            None => (None, 0.0),
        };
        // The scroll position lives in the window's own state, so it survives the redraws of the page.
        let scroll_limit = scroll_limit(max_height, footer_height);
        let scroll = window
            .use_keyed_state("pop-window-scroll", cx, |_, _| ScrollHandle::default())
            .read(cx)
            .clone();
        // The outer box has the border and the fill; the scroll area inside it is as high as the page, up to the limit
        // (the two border lines are taken off it). The scroll bar is laid over the box and, unlike the toolkit's own
        // scroll areas, is always shown when the page can scroll.
        let panel = div()
            .id("pop-window")
            .relative()
            .w(px(width))
            .rounded(px(CORNER_RADIUS))
            .border_1()
            .border_color(p.border)
            .bg(p.popover)
            .text_color(p.foreground)
            // The page and its scroll bar share a box that is exactly as high as the page, so the bar covers the page
            // only and not the footer card under it.
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("pop-window-scroll")
                            .max_h(px(scroll_limit))
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .child(self.content),
                    )
                    .child(
                        div().absolute().inset_0().child(
                            Scrollbar::new(&scroll)
                                .id("pop-window-scrollbar")
                                .axis(ScrollbarAxis::Vertical)
                                .viewport_from_layout()
                                .mode(ScrollbarMode::Always),
                        ),
                    ),
            );
        // The footer is a card of its own under the panel, as wide as it. The gap between them belongs to no card: it
        // has no hit area, so a click in it reaches the veil and closes the dialog like a click beside the dialog.
        let footer = footer.map(|element| {
            div()
                .id("pop-window-footer")
                .w(px(width))
                .h(px(footer_height))
                .flex_none()
                .rounded(px(CORNER_RADIUS))
                .border_1()
                .border_color(p.border)
                .bg(p.popover)
                .text_color(p.foreground)
                .overflow_hidden()
                .occlude()
                .shadow_lg()
                .child(element)
        });
        // Each card occludes and casts its shadow on its own, not the box around both (which would also take the gap).
        let panel = panel.occlude().shadow_lg();
        let shell = v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(move |_: &ClosePop, window, cx| close(window, cx))
            .gap(px(FOOTER_GAP))
            .child(panel)
            .children(footer);
        let close = self.on_close;
        let veil = div()
            .id("pop-window-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.canvas.opacity(DIALOG_VEIL))
            .on_any_mouse_down(move |_, window, cx| {
                cx.stop_propagation();
                close(window, cx);
            });
        // The dialog sits in a full-window box that centres it; that box has no hit area of its own, so a click beside
        // the dialog reaches the veil under it.
        // A top dialog is at the window's top centre: a gap above it, then it grows downwards.
        let centre = div().absolute().inset_0().flex().justify_center();
        let centre = if self.top {
            centre.items_start().pt(px(DIALOG_TOP_GAP))
        } else {
            centre.items_center()
        };
        let centre = centre.child(shell);
        div()
            .absolute()
            .inset_0()
            .child(deferred(veil).with_priority(POPUP_PRIORITY - 1))
            .child(deferred(centre).with_priority(POPUP_PRIORITY))
    }
}

#[cfg(test)]
mod tests {
    // Named imports, not `super::*`: the glob would bring in gpui's own `test` macro and shadow `#[test]`.
    use super::{
        ARROW_BASE, ARROW_HEIGHT, ArrowDir, BORDER, CORNER_RADIUS, DIALOG_MARGIN, DIALOG_TOP_GAP,
        FOOTER_GAP, Hint, Placement, Rect, arrow_offset, arrow_points_at_trigger, arrow_triangle,
        dialog_size, scroll_limit, top_dialog_size, trigger_middle,
    };
    use crate::palette::Palette;
    use gpui_kit::{Bounds, SharedString};

    /// A panel 300 wide and 200 high whose top-left corner is at (100, 50).
    const PANEL: Rect = Rect {
        x: 100.0,
        y: 50.0,
        w: 300.0,
        h: 200.0,
    };

    #[test]
    fn a_top_dialog_keeps_its_gap_to_the_top_and_the_margin_below() {
        // Room enough: the same size as a centred dialog (the share of the height is the limit).
        assert_eq!(
            top_dialog_size(720.0, f32::MAX, 1400.0, 900.0),
            dialog_size(720.0, f32::MAX, 1400.0, 900.0)
        );
        // A low window: the gap above and the margin below are both kept.
        let (_, height) = top_dialog_size(720.0, f32::MAX, 1400.0, 120.0);
        assert_eq!(height, 120.0 - DIALOG_TOP_GAP - DIALOG_MARGIN);
        // A window lower than both leaves nothing, never a negative height.
        assert_eq!(top_dialog_size(720.0, f32::MAX, 1400.0, 40.0).1, 0.0);
    }

    #[test]
    fn a_dialog_keeps_its_margin_to_the_window() {
        // Room enough: the wanted size.
        assert_eq!(dialog_size(520.0, 600.0, 1100.0, 900.0), (520.0, 600.0));
        // A lower and narrower window: each size is the window minus a margin on both sides (the height is in fact
        // held by the margin only when the window is that low; otherwise the share of it is the limit).
        assert_eq!(
            dialog_size(520.0, 800.0, 400.0, 100.0),
            (400.0 - 2.0 * DIALOG_MARGIN, 100.0 - 2.0 * DIALOG_MARGIN)
        );
        // A window smaller than the margins leaves nothing, never a negative size.
        assert_eq!(dialog_size(520.0, 800.0, 20.0, 20.0), (0.0, 0.0));
    }

    #[test]
    fn a_dialog_takes_at_most_four_fifths_of_the_height() {
        // The window decides when no limit is asked for: 80 % of a 900 px window.
        let (_, tall) = dialog_size(520.0, f32::MAX, 1100.0, 900.0);
        assert!((tall - 720.0).abs() < 0.01, "{tall}");
        // A taller window gives a taller dialog (no fixed cap of its own).
        let (_, taller) = dialog_size(520.0, f32::MAX, 1100.0, 1400.0);
        assert!((taller - 1120.0).abs() < 0.01, "{taller}");
        // A wanted limit below the share is kept.
        assert_eq!(dialog_size(520.0, 300.0, 1100.0, 900.0).1, 300.0);
        // In a very low window the margin is what limits it, not the share.
        assert_eq!(dialog_size(520.0, f32::MAX, 1100.0, 100.0).1, 52.0);
    }

    #[test]
    fn a_footer_takes_its_room_from_the_page() {
        // No footer: the page may use the whole dialog but the two border lines.
        assert_eq!(scroll_limit(720.0, 0.0), 720.0 - 2.0 * BORDER);
        // A footer card of 152 px comes off the page's room together with the gap above it, so the panel, the gap and
        // the card together stay inside the dialog's limit.
        assert_eq!(
            scroll_limit(720.0, 152.0),
            720.0 - 2.0 * BORDER - 152.0 - FOOTER_GAP
        );
        // A window so low that the footer alone is too high leaves the page no room, never a negative one.
        assert_eq!(scroll_limit(100.0, 152.0), 0.0);
    }

    #[test]
    fn side_and_arrow_agree() {
        // Every side the positioner can choose has one arrow, and asking for an arrow asks for its side.
        for side in [
            Placement::Top,
            Placement::Bottom,
            Placement::Left,
            Placement::Right,
        ] {
            assert_eq!(ArrowDir::of_side(side).preferred_side(), side);
        }
        assert_eq!(ArrowDir::Auto.preferred_side(), Placement::Bottom);
    }

    #[test]
    fn arrow_offset_follows_the_click() {
        // A click 120 pixels from the left edge of the panel puts the arrow 120 from the edge.
        assert_eq!(arrow_offset(220.0, 100.0, 300.0), 120.0);
    }

    #[test]
    fn arrow_offset_keeps_away_from_corners() {
        let reach = CORNER_RADIUS + ARROW_BASE / 2.0;
        // A click left of the panel, on its left edge, right of it.
        assert_eq!(arrow_offset(-50.0, 100.0, 300.0), reach);
        assert_eq!(arrow_offset(100.0, 100.0, 300.0), reach);
        assert_eq!(arrow_offset(900.0, 100.0, 300.0), 300.0 - reach);
    }

    /// A button 20 wide and high with its top-left corner at (80, 80).
    const BUTTON: Rect = Rect {
        x: 80.0,
        y: 80.0,
        w: 20.0,
        h: 20.0,
    };

    #[test]
    fn arrow_stays_when_the_panel_is_where_it_was_asked() {
        // The button's lower edge is at 100; a panel whose top edge is 10 below it (the arrow's length) is where the
        // positioner puts it.
        let below = Rect {
            x: 0.0,
            y: 110.0,
            w: 300.0,
            h: 200.0,
        };
        assert!(arrow_points_at_trigger(below, ArrowDir::Up, BUTTON));
        // Panel above the button (its top edge is at 80): the arrow points down.
        let above = Rect {
            y: 80.0 - ARROW_HEIGHT - 200.0,
            ..below
        };
        assert!(arrow_points_at_trigger(above, ArrowDir::Down, BUTTON));
        // Panel at the right of the button: the arrow points left.
        let right = Rect {
            x: 100.0 + ARROW_HEIGHT,
            y: 0.0,
            ..below
        };
        assert!(arrow_points_at_trigger(right, ArrowDir::Left, BUTTON));
        // Panel at the left of the button: the arrow points right.
        let left = Rect {
            x: 80.0 - ARROW_HEIGHT - 300.0,
            y: 0.0,
            ..below
        };
        assert!(arrow_points_at_trigger(left, ArrowDir::Right, BUTTON));
    }

    #[test]
    fn arrow_is_left_out_when_the_panel_covers_the_trigger() {
        // The positioner pushed a tall panel up: the button is now inside it.
        let covering = Rect {
            x: 0.0,
            y: 20.0,
            w: 300.0,
            h: 500.0,
        };
        assert!(!arrow_points_at_trigger(covering, ArrowDir::Up, BUTTON));
        // Or far away from the edge that carries the arrow.
        let far = Rect {
            y: 300.0,
            ..covering
        };
        assert!(!arrow_points_at_trigger(far, ArrowDir::Up, BUTTON));
    }

    #[test]
    fn the_arrow_aims_at_the_middle_of_the_trigger() {
        // A wide row: the arrow of a panel below or above sits under its horizontal middle, not under the click.
        let row = Rect {
            x: 231.0,
            y: 300.0,
            w: 181.0,
            h: 50.0,
        };
        assert_eq!(trigger_middle(row, ArrowDir::Up), 231.0 + 90.5);
        assert_eq!(trigger_middle(row, ArrowDir::Down), 231.0 + 90.5);
        // A panel at the side points at the vertical middle.
        assert_eq!(trigger_middle(row, ArrowDir::Left), 325.0);
        assert_eq!(trigger_middle(row, ArrowDir::Right), 325.0);
    }

    #[test]
    fn arrow_offset_on_a_short_edge() {
        // An edge that cannot hold the arrow between its corners gets it in the middle.
        assert_eq!(arrow_offset(5.0, 0.0, 20.0), 10.0);
    }

    #[test]
    fn outer_triangle_reaches_out() {
        let half = ARROW_BASE / 2.0;
        // Up: the base is on the top edge, the tip above it.
        let up = arrow_triangle(PANEL, ArrowDir::Up, 120.0, 0.0);
        assert_eq!(up[0], (220.0 - half, 50.0));
        assert_eq!(up[1], (220.0 + half, 50.0));
        assert_eq!(up[2], (220.0, 50.0 - ARROW_HEIGHT));
        // Down: the base is on the bottom edge, the tip below it.
        let down = arrow_triangle(PANEL, ArrowDir::Down, 120.0, 0.0);
        assert_eq!(down[2], (220.0, 250.0 + ARROW_HEIGHT));
        // Left: the base is on the left edge, the tip to the left of it.
        let left = arrow_triangle(PANEL, ArrowDir::Left, 80.0, 0.0);
        assert_eq!(left[2], (100.0 - ARROW_HEIGHT, 130.0));
        // Right: the base is on the right edge, the tip to the right of it.
        let right = arrow_triangle(PANEL, ArrowDir::Right, 80.0, 0.0);
        assert_eq!(right[2], (400.0 + ARROW_HEIGHT, 130.0));
    }

    #[test]
    fn inner_triangle_sits_inside_the_outer() {
        for dir in [
            ArrowDir::Up,
            ArrowDir::Down,
            ArrowDir::Left,
            ArrowDir::Right,
        ] {
            let outer = arrow_triangle(PANEL, dir, 100.0, 0.0);
            let inner = arrow_triangle(PANEL, dir, 100.0, BORDER);
            // The inner base is narrower, and its tip is nearer to the panel than the outer tip.
            let width = |t: [(f32, f32); 3]| (t[1].0 - t[0].0).abs() + (t[1].1 - t[0].1).abs();
            assert!(width(inner) < width(outer), "{dir:?}: base");
            let reach = |t: [(f32, f32); 3]| match dir {
                ArrowDir::Up => PANEL.y - t[2].1,
                ArrowDir::Down => t[2].1 - (PANEL.y + PANEL.h),
                ArrowDir::Left => PANEL.x - t[2].0,
                _ => t[2].0 - (PANEL.x + PANEL.w),
            };
            assert!(reach(inner) < reach(outer), "{dir:?}: tip");
            assert!(
                reach(inner) > 0.0,
                "{dir:?}: the inner tip is still outside the panel"
            );
        }
    }

    // TEST:pop_window::tests[the_branch_bar_says_the_branch_then_the_age]
    #[test]
    fn the_branch_bar_says_the_branch_then_the_age() {
        let palette = Palette::new(&dogr_theme::default_theme());
        let say = |branch: Option<&str>, age: Option<&str>| {
            Hint::branch(
                Bounds::default(),
                palette.clone(),
                branch.map(SharedString::from),
                age.map(SharedString::from),
            )
        };
        // Both: the branch with its picture, the age after it, at the right of the anchor.
        let both = say(Some("feat/x"), Some("5m"));
        assert_eq!(both.text.as_ref(), "feat/x");
        assert_eq!(both.tail.as_deref(), Some("5m"));
        assert_eq!(both.picture, Some(crate::icons::BRANCH_PATH));
        assert_eq!(both.side, Placement::Right);
        // A branch alone (a card).
        let card = say(Some("main"), None);
        assert_eq!((card.text.as_ref(), card.tail.is_none()), ("main", true));
        // An age without a branch: the age is the text, with no branch picture in front of it.
        let agent = say(None, Some("<1m"));
        assert_eq!(agent.text.as_ref(), "<1m");
        assert_eq!((agent.picture, agent.tail.is_none()), (None, true));
    }
}
