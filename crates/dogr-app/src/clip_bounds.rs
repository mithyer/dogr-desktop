//! Geometry rules for the floating clipboard panel: its position, outer size, edge/corner resizing, and internal
//! list/editor split width inside the main window.
//!
//! This module is plain data and arithmetic (no GPUI) so every boundary and clamp rule is unit tested on its own. The
//! wiring into GPUI drag events and `settings.json` lives in `ui/clipboard_area.rs`, `clip_panel.rs` and `settings.rs`.
// TEST:clip_bounds::tests (this file)
use serde::{Deserialize, Serialize};

/// Minimum space in logical pixels kept between the panel and the left, right and bottom edges of the main window.
pub const EDGE_MARGIN: f32 = 8.0;

/// Minimum space in logical pixels kept above the panel when macOS's own top strip holds the window buttons (28 px
/// strip plus a small breathing gap), so the clipboard header can never slide under the traffic lights.
pub const TOP_MARGIN_OWN_EDGE: f32 = 34.0;

/// Narrowest width the clipboard panel allows when the main window is wide enough, in logical pixels. Keeps the left
/// item list and the editor's single-row top bar (`title`, Copy, Paste, Discard, Save) usable together.
pub const MIN_WIDTH: f32 = 620.0;

/// Shortest height the clipboard panel allows when the main window is tall enough, in logical pixels.
pub const MIN_HEIGHT: f32 = 380.0;

/// Widest fraction of the main window's width the clipboard panel may reach (also capped by [`EDGE_MARGIN`]).
pub const MAX_WIDTH_RATIO: f32 = 0.96;

/// Tallest fraction of the main window's height the clipboard panel may reach (also capped by margins).
pub const MAX_HEIGHT_RATIO: f32 = 0.94;

/// Default fraction of the main window's width when no layout is saved yet or after a double-click reset.
pub const DEFAULT_WIDTH_RATIO: f32 = 0.80;

/// Default fraction of the main window's height when no layout is saved yet or after a double-click reset.
pub const DEFAULT_HEIGHT_RATIO: f32 = 0.80;

/// Narrowest width allowed for the internal left item-list column, in logical pixels.
pub const MIN_LIST_WIDTH: f32 = 180.0;

/// Widest width allowed for the internal left item-list column, in logical pixels.
pub const MAX_LIST_WIDTH: f32 = 460.0;

/// Minimum width preserved for the right editor column when clamping the internal divider on normal panels.
pub const MIN_EDITOR_WIDTH: f32 = 380.0;

/// Maximum fraction of a very narrow panel that the left item-list column may occupy.
const MAX_LIST_RATIO_NARROW: f32 = 0.40;

/// Default width of the internal left item-list column when none is saved yet, in logical pixels.
pub const DEFAULT_LIST_WIDTH: f32 = 300.0;

/// Smallest side accepted when validating a hand-edited [`ClipLayout`] from `settings.json`.
const SAVED_MIN_SIDE: f32 = 100.0;

/// Largest coordinate or side accepted when validating a hand-edited [`ClipLayout`] from `settings.json`.
const SAVED_MAX_COORD: f32 = 8192.0;

/// Which edge or corner of the floating clipboard panel is being dragged to resize it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    /// Top edge (vertical resize, bottom anchored).
    Top,
    /// Bottom edge (vertical resize, top anchored).
    Bottom,
    /// Left edge (horizontal resize, right anchored).
    Left,
    /// Right edge (horizontal resize, left anchored).
    Right,
    /// Top-left corner (bottom-right anchored).
    TopLeft,
    /// Top-right corner (bottom-left anchored).
    TopRight,
    /// Bottom-left corner (top-right anchored).
    BottomLeft,
    /// Bottom-right corner (top-left anchored).
    BottomRight,
}

impl ResizeEdge {
    /// Every edge and corner handle, in a fixed order.
    pub const ALL: [ResizeEdge; 8] = [
        ResizeEdge::Top,
        ResizeEdge::Bottom,
        ResizeEdge::Left,
        ResizeEdge::Right,
        ResizeEdge::TopLeft,
        ResizeEdge::TopRight,
        ResizeEdge::BottomLeft,
        ResizeEdge::BottomRight,
    ];

    /// Whether dragging this handle moves the panel's left edge (anchoring the right edge).
    pub const fn moves_left(self) -> bool {
        matches!(
            self,
            ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft
        )
    }

    /// Whether dragging this handle moves the panel's right edge (anchoring the left edge).
    pub const fn moves_right(self) -> bool {
        matches!(
            self,
            ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight
        )
    }

    /// Whether dragging this handle moves the panel's top edge (anchoring the bottom edge).
    pub const fn moves_top(self) -> bool {
        matches!(
            self,
            ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight
        )
    }

    /// Whether dragging this handle moves the panel's bottom edge (anchoring the top edge).
    pub const fn moves_bottom(self) -> bool {
        matches!(
            self,
            ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight
        )
    }
}

/// The main window viewport available to the floating clipboard panel, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    /// Main window viewport width in logical pixels.
    pub width: f32,
    /// Main window viewport height in logical pixels.
    pub height: f32,
    /// Minimum top offset in logical pixels ([`TOP_MARGIN_OWN_EDGE`] on macOS, [`EDGE_MARGIN`] elsewhere).
    pub top_inset: f32,
}

/// Position and outer size of the floating clipboard panel inside the main window, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    /// Distance from the main window's left edge.
    pub x: f32,
    /// Distance from the main window's top edge.
    pub y: f32,
    /// Outer width of the clipboard panel.
    pub width: f32,
    /// Outer height of the clipboard panel.
    pub height: f32,
}

/// Persisted geometry of the floating clipboard panel in `settings.json`.
// TEST:clip_bounds::tests[a_saved_layout_is_validated_and_round_trips], settings::tests[the_clipboard_layout_is_saved_and_a_file_without_it_has_none]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipLayout {
    /// Remembered left offset inside the main window, in logical pixels.
    pub x: f32,
    /// Remembered top offset inside the main window, in logical pixels.
    pub y: f32,
    /// Remembered outer width, in logical pixels.
    pub width: f32,
    /// Remembered outer height, in logical pixels.
    pub height: f32,
    /// Remembered width of the internal left item-list column, in logical pixels (`None` uses [`DEFAULT_LIST_WIDTH`]).
    #[serde(rename = "listWidth", default, skip_serializing_if = "Option::is_none")]
    pub list_width: Option<f32>,
}

impl ClipLayout {
    /// Builds a persisted layout from a rectangle and optional internal list column width.
    ///
    /// # Parameters
    /// - `rect`: the panel rectangle.
    /// - `list_width`: the internal left list column width, if customised.
    ///
    /// # Returns
    /// A rounded [`ClipLayout`] ready to store in `settings.json`.
    pub fn from_rect(rect: Rect, list_width: Option<f32>) -> ClipLayout {
        ClipLayout {
            x: rect.x.round(),
            y: rect.y.round(),
            width: rect.width.round(),
            height: rect.height.round(),
            list_width: list_width.map(f32::round),
        }
    }

    /// The outer rectangle described by this layout.
    pub fn rect(self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }

    /// Cleans a layout loaded from `settings.json`, rejecting non-finite or absurd values.
    ///
    /// # Returns
    /// The sanitized layout on whole pixels, or `None` when any outer coordinate/dimension is non-finite.
    // TEST:clip_bounds::tests[a_saved_layout_is_validated_and_round_trips]
    pub fn valid(self) -> Option<ClipLayout> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return None;
        }
        let list_width = self
            .list_width
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| w.round().clamp(MIN_LIST_WIDTH, MAX_LIST_WIDTH));
        Some(ClipLayout {
            x: self.x.round().clamp(0.0, SAVED_MAX_COORD),
            y: self.y.round().clamp(0.0, SAVED_MAX_COORD),
            width: self.width.round().clamp(SAVED_MIN_SIDE, SAVED_MAX_COORD),
            height: self.height.round().clamp(SAVED_MIN_SIDE, SAVED_MAX_COORD),
            list_width,
        })
    }
}

/// Computes `(min_width, max_width, min_height, max_height)` allowed for the clipboard panel inside `viewport`.
///
/// When the main window itself is smaller than [`MIN_WIDTH`] or [`MIN_HEIGHT`], the minimum shrinks to the usable
/// maximum so the panel always fits inside the window without clipping off-screen.
///
/// # Parameters
/// - `viewport`: the main window size and top inset.
///
/// # Returns
/// `(min_w, max_w, min_h, max_h)` in whole logical pixels.
// TEST:clip_bounds::tests[size_limits_follow_viewport_and_margins]
pub fn size_limits(viewport: Viewport) -> (f32, f32, f32, f32) {
    let usable_w = (viewport.width - 2.0 * EDGE_MARGIN).max(1.0);
    let usable_h = (viewport.height - viewport.top_inset - EDGE_MARGIN).max(1.0);
    let max_w = (viewport.width * MAX_WIDTH_RATIO)
        .min(usable_w)
        .floor()
        .max(1.0);
    let max_h = (viewport.height * MAX_HEIGHT_RATIO)
        .min(usable_h)
        .floor()
        .max(1.0);
    let min_w = MIN_WIDTH.min(max_w);
    let min_h = MIN_HEIGHT.min(max_h);
    (min_w, max_w, min_h, max_h)
}

/// The default centred rectangle for the clipboard panel inside `viewport`.
///
/// # Parameters
/// - `viewport`: the main window size and top inset.
///
/// # Returns
/// A centred [`Rect`] sized at [`DEFAULT_WIDTH_RATIO`] × [`DEFAULT_HEIGHT_RATIO`], clamped within [`size_limits`].
// TEST:clip_bounds::tests[default_rect_centres_within_limits]
pub fn default_rect(viewport: Viewport) -> Rect {
    let (min_w, max_w, min_h, max_h) = size_limits(viewport);
    let width = (viewport.width * DEFAULT_WIDTH_RATIO)
        .round()
        .clamp(min_w, max_w);
    let height = (viewport.height * DEFAULT_HEIGHT_RATIO)
        .round()
        .clamp(min_h, max_h);
    let usable_h = (viewport.height - viewport.top_inset - EDGE_MARGIN).max(height);
    let x = ((viewport.width - width) * 0.5).round();
    let y = (viewport.top_inset + (usable_h - height) * 0.5).round();
    clamp_rect(
        Rect {
            x,
            y,
            width,
            height,
        },
        viewport,
    )
}

/// Clamps `rect` so its size respects [`size_limits`] and all four edges stay inside `viewport`'s safe margins.
///
/// # Parameters
/// - `rect`: the candidate panel rectangle.
/// - `viewport`: the main window size and top inset.
///
/// # Returns
/// A clamped whole-pixel [`Rect`].
// TEST:clip_bounds::tests[clamp_rect_keeps_panel_inside_viewport]
pub fn clamp_rect(rect: Rect, viewport: Viewport) -> Rect {
    let (min_w, max_w, min_h, max_h) = size_limits(viewport);
    let width = rect.width.round().clamp(min_w, max_w);
    let height = rect.height.round().clamp(min_h, max_h);
    let max_x = (viewport.width - EDGE_MARGIN - width).max(EDGE_MARGIN);
    let max_y = (viewport.height - EDGE_MARGIN - height).max(viewport.top_inset);
    let x = rect.x.round().clamp(EDGE_MARGIN, max_x);
    let y = rect.y.round().clamp(viewport.top_inset, max_y);
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Moves the clipboard panel by `(delta_x, delta_y)` from `origin`, clamping it strictly inside `viewport`.
///
/// # Parameters
/// - `origin`: the panel rectangle when the drag began.
/// - `delta_x`: horizontal pointer displacement in logical pixels.
/// - `delta_y`: vertical pointer displacement in logical pixels.
/// - `viewport`: the main window size and top inset.
///
/// # Returns
/// The moved and clamped [`Rect`].
// TEST:clip_bounds::tests[moving_keeps_size_and_clamps_to_viewport]
pub fn moved(origin: Rect, delta_x: f32, delta_y: f32, viewport: Viewport) -> Rect {
    clamp_rect(
        Rect {
            x: origin.x + delta_x,
            y: origin.y + delta_y,
            width: origin.width,
            height: origin.height,
        },
        viewport,
    )
}

/// Resizes the clipboard panel by dragging `edge` by `(delta_x, delta_y)` from `origin`.
///
/// The opposite edge(s) stay anchored: dragging the left edge past [`MIN_WIDTH`] stops at the minimum width instead of
/// pushing the panel to the right, and dragging past a viewport margin stops cleanly at that margin.
///
/// # Parameters
/// - `origin`: the panel rectangle when the resize drag began (expected to already fit inside `viewport`).
/// - `edge`: which edge or corner is being dragged.
/// - `delta_x`: horizontal pointer displacement in logical pixels.
/// - `delta_y`: vertical pointer displacement in logical pixels.
/// - `viewport`: the main window size and top inset.
///
/// # Returns
/// The resized [`Rect`], clamped to [`size_limits`] and `viewport`'s safe margins.
// TEST:clip_bounds::tests[resizing_anchors_opposite_edges_and_respects_bounds]
pub fn resized(
    origin: Rect,
    edge: ResizeEdge,
    delta_x: f32,
    delta_y: f32,
    viewport: Viewport,
) -> Rect {
    let base = clamp_rect(origin, viewport);
    let (min_w, max_w, min_h, max_h) = size_limits(viewport);
    let right_limit = (viewport.width - EDGE_MARGIN).max(EDGE_MARGIN + 1.0);
    let bottom_limit = (viewport.height - EDGE_MARGIN).max(viewport.top_inset + 1.0);

    let (x, width) = if edge.moves_left() {
        let right = base.x + base.width;
        let min_left = (right - max_w).max(EDGE_MARGIN);
        let max_left = (right - min_w).max(min_left);
        let left = (base.x + delta_x).round().clamp(min_left, max_left);
        (left, (right - left).round())
    } else if edge.moves_right() {
        let max_right_w = max_w.min((right_limit - base.x).max(min_w));
        let width = (base.width + delta_x).round().clamp(min_w, max_right_w);
        (base.x, width)
    } else {
        (base.x, base.width)
    };

    let (y, height) = if edge.moves_top() {
        let bottom = base.y + base.height;
        let min_top = (bottom - max_h).max(viewport.top_inset);
        let max_top = (bottom - min_h).max(min_top);
        let top = (base.y + delta_y).round().clamp(min_top, max_top);
        (top, (bottom - top).round())
    } else if edge.moves_bottom() {
        let max_bottom_h = max_h.min((bottom_limit - base.y).max(min_h));
        let height = (base.height + delta_y).round().clamp(min_h, max_bottom_h);
        (base.y, height)
    } else {
        (base.y, base.height)
    };

    clamp_rect(
        Rect {
            x,
            y,
            width,
            height,
        },
        viewport,
    )
}

/// Clamps the width of the internal left item-list column for a clipboard panel of `panel_width`.
///
/// Keeps the list between [`MIN_LIST_WIDTH`] and [`MAX_LIST_WIDTH`] while reserving at least [`MIN_EDITOR_WIDTH`] for
/// the right editor column (on very narrow panels where both minimums cannot fit together, the list is capped at
/// [`MAX_LIST_RATIO_NARROW`] of `panel_width`).
///
/// # Parameters
/// - `raw`: desired list column width in logical pixels.
/// - `panel_width`: current outer width of the clipboard panel in logical pixels.
///
/// # Returns
/// The clamped width in whole logical pixels.
// TEST:clip_bounds::tests[list_width_clamps_within_bounds_and_protects_editor]
pub fn clamp_list_width(raw: f32, panel_width: f32) -> f32 {
    let safe_panel = panel_width.max(1.0);
    let max_for_editor = (safe_panel - MIN_EDITOR_WIDTH).max(safe_panel * MAX_LIST_RATIO_NARROW);
    let max_w = MAX_LIST_WIDTH.min(max_for_editor).floor().max(1.0);
    let min_w = MIN_LIST_WIDTH.min(max_w);
    if !raw.is_finite() {
        return DEFAULT_LIST_WIDTH.clamp(min_w, max_w);
    }
    raw.round().clamp(min_w, max_w)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A roomy desktop viewport matching a typical macOS window.
    fn large_viewport() -> Viewport {
        Viewport {
            width: 1500.0,
            height: 1000.0,
            top_inset: TOP_MARGIN_OWN_EDGE,
        }
    }

    #[test]
    fn size_limits_follow_viewport_and_margins() {
        let (min_w, max_w, min_h, max_h) = size_limits(large_viewport());
        assert_eq!(min_w, MIN_WIDTH);
        assert_eq!(max_w, 1440.0);
        assert_eq!(min_h, MIN_HEIGHT);
        assert_eq!(max_h, 940.0);

        // Narrow window: minimums shrink down to what actually fits inside the margins.
        let narrow = Viewport {
            width: 500.0,
            height: 320.0,
            top_inset: TOP_MARGIN_OWN_EDGE,
        };
        let (min_w, max_w, min_h, max_h) = size_limits(narrow);
        assert_eq!(max_w, 480.0);
        assert_eq!(min_w, 480.0);
        assert_eq!(max_h, 278.0);
        assert_eq!(min_h, 278.0);
    }

    #[test]
    fn default_rect_centres_within_limits() {
        let vp = large_viewport();
        let rect = default_rect(vp);
        assert_eq!(rect.width, 1200.0);
        assert_eq!(rect.height, 800.0);
        assert_eq!(rect.x, 150.0);
        // Centred inside top_inset (34) .. height - EDGE_MARGIN (992): 34 + (958 - 800) / 2 = 113.
        assert_eq!(rect.y, 113.0);
    }

    #[test]
    fn clamp_rect_keeps_panel_inside_viewport() {
        let vp = large_viewport();
        let out = clamp_rect(
            Rect {
                x: -50.0,
                y: 0.0,
                width: 200.0,
                height: 100.0,
            },
            vp,
        );
        assert_eq!(out.x, EDGE_MARGIN);
        assert_eq!(out.y, TOP_MARGIN_OWN_EDGE);
        assert_eq!(out.width, MIN_WIDTH);
        assert_eq!(out.height, MIN_HEIGHT);

        let far = clamp_rect(
            Rect {
                x: 4000.0,
                y: 4000.0,
                width: 3000.0,
                height: 3000.0,
            },
            vp,
        );
        assert_eq!(far.width, 1440.0);
        assert_eq!(far.height, 940.0);
        assert_eq!(far.x + far.width, vp.width - EDGE_MARGIN);
        assert_eq!(far.y + far.height, vp.height - EDGE_MARGIN);
    }

    #[test]
    fn moving_keeps_size_and_clamps_to_viewport() {
        let vp = large_viewport();
        let start = Rect {
            x: 200.0,
            y: 120.0,
            width: 800.0,
            height: 500.0,
        };
        let shifted = moved(start, 60.0, -40.0, vp);
        assert_eq!(
            shifted,
            Rect {
                x: 260.0,
                y: 80.0,
                width: 800.0,
                height: 500.0,
            }
        );
        // Pushing past top-left stops at safe margins without shrinking.
        let top_left = moved(start, -999.0, -999.0, vp);
        assert_eq!(top_left.x, EDGE_MARGIN);
        assert_eq!(top_left.y, TOP_MARGIN_OWN_EDGE);
        assert_eq!((top_left.width, top_left.height), (800.0, 500.0));
        // Pushing past bottom-right stops cleanly at margins.
        let bottom_right = moved(start, 999.0, 999.0, vp);
        assert_eq!(bottom_right.x + bottom_right.width, vp.width - EDGE_MARGIN);
        assert_eq!(
            bottom_right.y + bottom_right.height,
            vp.height - EDGE_MARGIN
        );
    }

    #[test]
    fn resizing_anchors_opposite_edges_and_respects_bounds() {
        let vp = large_viewport();
        let start = Rect {
            x: 300.0,
            y: 200.0,
            width: 800.0,
            height: 500.0,
        };
        // Dragging Left inward past MIN_WIDTH stops at MIN_WIDTH while keeping right edge at 1100.
        let shrunk_left = resized(start, ResizeEdge::Left, 500.0, 0.0, vp);
        assert_eq!(shrunk_left.width, MIN_WIDTH);
        assert_eq!(shrunk_left.x + shrunk_left.width, 1100.0);
        // Dragging Left outward past EDGE_MARGIN stops at EDGE_MARGIN, right edge stays 1100.
        let grown_left = resized(start, ResizeEdge::Left, -500.0, 0.0, vp);
        assert_eq!(grown_left.x, EDGE_MARGIN);
        assert_eq!(grown_left.x + grown_left.width, 1100.0);

        // Dragging Right stops at viewport right margin while keeping left edge at 300.
        let grown_right = resized(start, ResizeEdge::Right, 1000.0, 0.0, vp);
        assert_eq!(grown_right.x, 300.0);
        assert_eq!(grown_right.x + grown_right.width, vp.width - EDGE_MARGIN);

        // Dragging Top inward past MIN_HEIGHT stops at MIN_HEIGHT while keeping bottom at 700.
        let shrunk_top = resized(start, ResizeEdge::Top, 0.0, 400.0, vp);
        assert_eq!(shrunk_top.height, MIN_HEIGHT);
        assert_eq!(shrunk_top.y + shrunk_top.height, 700.0);
        // Dragging Top outward stops at top_inset while keeping bottom at 700.
        let grown_top = resized(start, ResizeEdge::Top, 0.0, -500.0, vp);
        assert_eq!(grown_top.y, TOP_MARGIN_OWN_EDGE);
        assert_eq!(grown_top.y + grown_top.height, 700.0);

        // Dragging BottomRight shrinks both axes and anchors top-left at (300, 200).
        let corner = resized(start, ResizeEdge::BottomRight, -500.0, -500.0, vp);
        assert_eq!(corner.x, 300.0);
        assert_eq!(corner.y, 200.0);
        assert_eq!(corner.width, MIN_WIDTH);
        assert_eq!(corner.height, MIN_HEIGHT);

        // Dragging TopLeft grows both axes and anchors bottom-right at (1100, 700).
        let top_left = resized(start, ResizeEdge::TopLeft, -100.0, -50.0, vp);
        assert_eq!(top_left.x, 200.0);
        assert_eq!(top_left.y, 150.0);
        assert_eq!(top_left.x + top_left.width, 1100.0);
        assert_eq!(top_left.y + top_left.height, 700.0);
    }

    #[test]
    fn list_width_clamps_within_bounds_and_protects_editor() {
        // Wide panel: full [MIN_LIST_WIDTH, MAX_LIST_WIDTH] range.
        assert_eq!(clamp_list_width(50.0, 1200.0), MIN_LIST_WIDTH);
        assert_eq!(clamp_list_width(320.0, 1200.0), 320.0);
        assert_eq!(clamp_list_width(900.0, 1200.0), MAX_LIST_WIDTH);
        // Minimum panel width (620): editor keeps MIN_EDITOR_WIDTH or 60%, so list caps at 248.
        assert_eq!(clamp_list_width(400.0, MIN_WIDTH), 248.0);
        assert_eq!(clamp_list_width(100.0, MIN_WIDTH), MIN_LIST_WIDTH);
        // Very narrow panel (400): caps at 40% = 160 without exceeding panel.
        assert_eq!(clamp_list_width(300.0, 400.0), 160.0);
        // NaN falls back to default within bounds.
        assert_eq!(clamp_list_width(f32::NAN, 1200.0), DEFAULT_LIST_WIDTH);
    }

    #[test]
    fn a_saved_layout_is_validated_and_round_trips() {
        let layout = ClipLayout {
            x: 120.4,
            y: 80.6,
            width: 900.2,
            height: 600.8,
            list_width: Some(260.3),
        };
        let cleaned = layout.valid().expect("finite layout is valid");
        assert_eq!(
            cleaned,
            ClipLayout {
                x: 120.0,
                y: 81.0,
                width: 900.0,
                height: 601.0,
                list_width: Some(260.0),
            }
        );
        // Non-finite outer values are discarded; bad list_width is dropped while keeping outer bounds.
        assert!(
            ClipLayout {
                x: f32::NAN,
                ..layout
            }
            .valid()
            .is_none()
        );
        let bad_list = ClipLayout {
            list_width: Some(-10.0),
            ..layout
        }
        .valid()
        .expect("outer bounds survive bad list width");
        assert_eq!(bad_list.list_width, None);
    }
}
