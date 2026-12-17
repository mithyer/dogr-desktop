//! Drawing a terminal screen (`vt::Frame`) on GPUI Fast: backgrounds, text pinned to its cells, box and
//! block characters as shapes, underlines, strike-through and the cursor.
//!
//! This is the first, simple version of what herdr-app's `terminal.rs` (`paint_grid`) does with its patched GPUI:
//! it has no icon-glyph fitting and no per-row caching yet. The matches of a search are a tint under the text
//! (herdr-app's order: backgrounds, matches, pictures below the text, text). Kitty graphics pictures are
//! painted from [`crate::images`] in the order the protocol asks for (see [`paint_frame`]). The pieces that
//! need engine support are in [`crate::cell_positions`] and [`crate::cell_metrics`]. Underlines and
//! strike-throughs are drawn as shapes after the text (`paint_decorations`, from herdr-app's `RowOp::Decoration`),
//! not by the text engine, so their position and style match Ghostty's.

use crate::cell_metrics::{CellMetrics, cell_font};
use crate::cell_positions::CellPositions;
use crate::images::DrawnImage;
use crate::sprites;
use crate::vt::{Cell, CursorShape, Frame, Rgb, SearchSpan, Underline};
use gpui_kit::*;

/// The font a screen is drawn with.
#[derive(Clone)]
pub struct GridFont {
    /// The family name the font bytes are registered under.
    pub family: &'static str,
    /// Font size in logical pixels.
    pub size: f32,
}

/// How strong the tint of a search match is (the selected one, and the others).
const MATCH_SELECTED: f32 = 0.55;
const MATCH_OTHER: f32 = 0.28;

/// The cells a search match covers on its row, cut to the row.
///
/// # Parameters
/// - `span`: the match (first and last cell, both included).
/// - `cells`: how many cells the row has.
///
/// # Returns
/// The first cell and the cell after the last one, or `None` when nothing of the match is on the row.
// TEST:paint::tests[a_match_is_cut_to_its_row]
fn match_cells(span: &SearchSpan, cells: usize) -> Option<(usize, usize)> {
    let from = span.start as usize;
    let to = (span.end as usize + 1).min(cells);
    (from < to).then_some((from, to))
}

/// A theme colour as GPUI paint.
///
/// # Parameters
/// - `c`: the colour.
///
/// # Returns
/// The same colour, opaque.
pub fn hsla_of(c: Rgb) -> Hsla {
    rgb(((c.0 as u32) << 16) | ((c.1 as u32) << 8) | c.2 as u32).into()
}

/// What makes two neighbouring cells one text run: same colour, weight, slant, decoration.
/// Cells that differ in any of these are shaped separately.
type RunKey = (Rgb, bool, bool, Option<Underline>, Option<Rgb>, bool, bool);

/// The run key of a cell.
fn run_key(c: &Cell) -> RunKey {
    (
        c.fg,
        c.bold,
        c.italic,
        c.underline,
        c.underline_color,
        c.strike,
        c.faint,
    )
}

/// A cell's text colour, dimmed when it is faint.
fn text_color(c: &Cell) -> Hsla {
    hsla_of(c.fg).opacity(if c.faint { 0.6 } else { 1.0 })
}

/// Paints the pictures of one layer.
///
/// # Parameters
/// - `images`: the pictures, from `ImageCache::prepare`.
/// - `below`: which layer: the one under the text (`true`) or the one over it.
/// - `origin`: where the first cell's top-left corner is.
/// - `clip`: the area of the screen; a picture that is partly scrolled out must not reach over its neighbours
///   (libghostty crops the picture to the rows that are visible, but the cells themselves may be cut by the pane).
/// - `window`: the paint context.
fn paint_images(
    images: &[DrawnImage],
    below: bool,
    origin: Point<Pixels>,
    clip: Bounds<Pixels>,
    window: &mut Window,
) {
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        for drawn in images.iter().filter(|i| i.below == below) {
            let bounds = Bounds::new(origin + drawn.bounds.origin, drawn.bounds.size);
            // A picture that fails to upload is simply not shown; the next frame tries again.
            let _ = window.paint_image(
                bounds,
                bounds,
                Corners::default(),
                drawn.image.clone(),
                0,
                false,
            );
        }
    });
}

/// Draws `frame` with its top-left corner at `origin`.
///
/// Order, as the kitty graphics protocol and Ghostty have it: every cell background, then the pictures that go under
/// the text, then the text and its decorations, then the other pictures, then the cursor.
///
/// # Parameters
/// - `frame`: the screen to draw (from `Vt::frame`).
/// - `images`: the pictures that are visible (from `ImageCache::prepare`; may be empty).
/// - `clip`: the area the screen may paint pictures in (the view's bounds).
/// - `metrics`: the cell size and glyph placement of the font (from `cell_metrics::measure`).
/// - `font`: the font family and size; the family must be registered with the text system.
/// - `origin`: where the first cell's top-left corner goes.
/// - `highlight`: the colour of the search matches in `frame.search_spans` (drawn at 28 percent, the selected match at
///   55 percent, under the text); a frame without matches never uses it.
/// - `window`, `cx`: the paint context.
// TEST: none yet; checked by eye with crates/dogr-term/examples/grid.rs and crates/dogr-app/examples/live.rs
#[allow(clippy::too_many_arguments)]
pub fn paint_frame(
    frame: &Frame,
    images: &[DrawnImage],
    clip: Bounds<Pixels>,
    metrics: &CellMetrics,
    font: &GridFont,
    origin: Point<Pixels>,
    highlight: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    // DOGR: the whole screen is cut off at the view's edge. A screen that keeps its old arrangement while the window
    // is narrower than it (see `settle`) has more columns and rows than fit, and its text must not reach into the
    // neighbouring panes or the window's margin.
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        paint_frame_clipped(
            frame, images, clip, metrics, font, origin, highlight, window, cx,
        );
    });
}

/// [`paint_frame`] inside the clip: the order of the layers is described there.
#[allow(clippy::too_many_arguments)]
fn paint_frame_clipped(
    frame: &Frame,
    images: &[DrawnImage],
    clip: Bounds<Pixels>,
    metrics: &CellMetrics,
    font: &GridFont,
    origin: Point<Pixels>,
    highlight: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let (cw, ch) = (metrics.size.width, metrics.size.height);
    // DOGR: a row's height may be a little more than the font's cell (see `cell_metrics::fit_row_height`), so a row
    // does not start where a whole number of cells would put it. Both edges of every row sit on whole device pixels
    // and neighbouring rows share one, so nothing shows between them and the text stays sharp.
    let scale = window.scale_factor();
    let row_at = |y: usize| row_span(origin.y, ch, y, scale);
    // Backgrounds first, so text and sprites land on top. A wide character's background covers two cells.
    for (y, row) in frame.rows.iter().enumerate() {
        let (row_y, row_h) = row_at(y);
        for (x, cell) in row.iter().enumerate() {
            if let Some(bg) = cell.bg {
                let w = if cell.wide { cw * 2. } else { cw };
                window.paint_quad(fill(
                    Bounds {
                        origin: point(origin.x + cw * x as f32, row_y),
                        size: size(w, row_h),
                    },
                    hsla_of(bg),
                ));
            }
        }
    }
    // The matches of a search: a tint over the backgrounds and under the text and the pictures, so a match never hides a
    // glyph. The selected match is drawn after the others, stronger.
    for selected in [false, true] {
        for span in frame.search_spans.iter().filter(|s| s.selected == selected) {
            let Some(row) = frame.rows.get(span.row as usize) else {
                continue;
            };
            let Some((from, to)) = match_cells(span, row.len()) else {
                continue;
            };
            let tint = highlight.opacity(if selected {
                MATCH_SELECTED
            } else {
                MATCH_OTHER
            });
            let (row_y, row_h) = row_at(span.row as usize);
            window.paint_quad(fill(
                Bounds {
                    origin: point(origin.x + cw * from as f32, row_y),
                    size: size(cw * (to - from) as f32, row_h),
                },
                tint,
            ));
        }
    }
    // Pictures the program put under the text sit over the backgrounds, so they show where the text is not.
    paint_images(images, true, origin, clip, window);
    for (y, row) in frame.rows.iter().enumerate() {
        let (row_y, row_h) = row_at(y);
        paint_row_text(row, row_y, row_h, origin.x, metrics, font, window, cx);
        // DOGR: herdr-app draws these after the text of the row too; blanks, box characters and the tail of a wide
        // character get them as well because they are found from the cells alone.
        paint_decorations(&row_decorations(row), row_y, origin.x, metrics, window);
    }
    paint_images(images, false, origin, clip, window);
    if let Some(cursor) = &frame.cursor {
        let (row_y, row_h) = row_at(cursor.y as usize);
        paint_cursor(
            cursor.shape,
            hsla_of(cursor.color),
            Bounds {
                origin: point(origin.x + cw * cursor.x as f32, row_y),
                size: size(cw, row_h),
            },
            window,
        );
    }
}

/// The cells of one row that a link underline covers, cut to the row.
///
/// # Parameters
/// - `span`: the row, the first and the last column of the link on it (both included), as `Vt::link_at` gives them.
/// - `cells`: how many cells the row has.
///
/// # Returns
/// The first cell and the cell after the last one, or `None` when nothing of the link is on the row.
// TEST:paint::tests[a_link_underline_is_cut_to_its_row]
pub fn link_cells(span: (u16, u16, u16), cells: usize) -> Option<(usize, usize)> {
    let (from, to) = (span.1 as usize, (span.2 as usize + 1).min(cells));
    (from < to).then_some((from, to))
}

/// Underlines the link under the pointer, as herdr-app does while the link key is held: a line in the colour of the
/// link's first character, on the underline position of the font, over the text.
///
/// # Parameters
/// - `frame`: the screen that was drawn (the colour comes from its cells).
/// - `spans`: where the link shows (row, first column, last column), from `Vt::link_at`.
/// - `clip`: the area the screen may paint in.
/// - `metrics`: the cell size and the underline position of the font.
/// - `origin`: where the first cell's top-left corner is.
/// - `window`: the paint context.
// TEST:none yet; the cut is tested (paint::tests[a_link_underline_is_cut_to_its_row]); the line is checked by eye in a real window
pub fn paint_link_underlines(
    frame: &Frame,
    spans: &[(u16, u16, u16)],
    clip: Bounds<Pixels>,
    metrics: &CellMetrics,
    origin: Point<Pixels>,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    // Edges round to device pixels, so the lines of the rows of one link and the cells of a row meet without seams.
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        for span in spans {
            let Some(row) = frame.rows.get(span.0 as usize) else {
                continue;
            };
            let Some((from, to)) = link_cells(*span, row.len()) else {
                continue;
            };
            let colour = hsla_of(row[from].fg);
            let left = origin.x + metrics.size.width * from as f32;
            let top = origin.y + metrics.size.height * span.0 as f32 + metrics.underline;
            let width = metrics.size.width * (to - from) as f32;
            let (x0, x1) = (snap(left), snap(left + width));
            let (y0, y1) = (snap(top), snap(top + metrics.underline_thickness));
            window.paint_quad(fill(
                Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0)),
                colour,
            ));
        }
    });
}

/// Draws the waiting mark over a screen that is kept on show while the program redraws for a new size: a veil in the
/// page colour (the iOS app's `LoadingOverlay` does the same with its canvas colour) and three blocks like a terminal
/// cursor in the middle, one lit at a time (the iOS `CursorBlocksMark`). The blocks are sized from the cell, so they
/// follow the terminal's text size.
///
/// # Parameters
/// - `area`: the whole view; the veil covers it and the blocks are centred in it.
/// - `page`: the screen's page colour (the veil's colour).
/// - `ink`: the theme's text colour (the blocks that are not lit, faintly).
/// - `accent`: the theme's cursor colour (the lit block).
/// - `lit`: which of the three blocks is lit (0, 1 or 2).
/// - `cell`: the cell size in logical pixels.
/// - `window`: the paint context.
// TEST: none; checked by eye in a real window (docs/design.md, "Pane resize")
pub fn paint_wait(
    area: Bounds<Pixels>,
    page: Hsla,
    ink: Hsla,
    accent: Hsla,
    lit: usize,
    cell: Size<Pixels>,
    window: &mut Window,
) {
    window.paint_quad(fill(area, page.opacity(crate::settle::VEIL)));
    let (width, height, gap) = (cell.width, cell.height * 0.85, cell.width * 0.5);
    let total = width * 3.0 + gap * 2.0;
    let left = area.origin.x + (area.size.width - total) / 2.0;
    let top = area.origin.y + (area.size.height - height) / 2.0;
    for block in 0..3 {
        let colour = if block == lit {
            accent
        } else {
            ink.opacity(0.28)
        };
        let at = point(left + (width + gap) * block as f32, top);
        window.paint_quad(fill(Bounds::new(at, size(width, height)), colour).corner_radii(px(1.5)));
    }
}

/// Draws what an input method is composing, at the cursor: on the page colour so the cells under it do not show
/// through, with an underline.
///
/// # Parameters
/// - `text`: the preview text.
/// - `at`: top-left corner of the cursor's cell.
/// - `fg`: text and underline colour.
/// - `bg`: the colour of the page behind the screen.
/// - `metrics`: the cell size and glyph placement of the font.
/// - `font`: the font family and size.
/// - `window`, `cx`: the paint context.
// TEST: none yet; the preview is checked by eye (IME) with crates/dogr-app/examples/live.rs
#[allow(clippy::too_many_arguments)]
pub fn paint_marked(
    text: &str,
    at: Point<Pixels>,
    fg: Rgb,
    bg: Rgb,
    metrics: &CellMetrics,
    font: &GridFont,
    window: &mut Window,
    cx: &mut App,
) {
    let color = hsla_of(fg);
    let run = TextRun {
        len: text.len(),
        font: cell_font(font.family, false, false),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), px(font.size), &[run], None);
    let ch = metrics.size.height;
    window.paint_quad(fill(
        Bounds {
            origin: at,
            size: size(line.width, ch),
        },
        hsla_of(bg),
    ));
    // Same baseline rule as `paint_row_text`: move the text so its baseline lands on the cell's baseline.
    let gpui_baseline = (ch - line.ascent - line.descent) / 2.0 + line.ascent;
    let _ = line.paint(
        at + point(metrics.glyph_x, metrics.baseline - gpui_baseline),
        ch,
        TextAlign::Left,
        None,
        window,
        cx,
    );
    window.paint_quad(fill(
        Bounds {
            origin: point(at.x, at.y + metrics.baseline + px(2.)),
            size: size(line.width, px(1.)),
        },
        color,
    ));
}
/// The top and the height of one row, both edges on whole device pixels.
///
/// # Parameters
/// - `origin_y`: the top of the first row.
/// - `row_height`: the height of a row (the font's cell, or a little more, see `cell_metrics::fit_row_height`).
/// - `row`: which row.
/// - `scale`: device pixels per logical pixel.
///
/// # Returns
/// The top of the row and its height. The bottom edge of one row is the top edge of the next, to the pixel.
// TEST:paint::tests[row_edges_meet_without_gaps, row_edges_end_at_the_bottom_of_the_area]
fn row_span(origin_y: Pixels, row_height: Pixels, row: usize, scale: f32) -> (Pixels, Pixels) {
    let snap = |v: f32| (v * scale).round() / scale;
    let (top, height, y) = (f32::from(origin_y), f32::from(row_height), row as f32);
    let (from, to) = (snap(top + height * y), snap(top + height * (y + 1.0)));
    (px(from), px(to - from))
}

/// Draws the text of one row in runs of one style; box and block characters are drawn alone and end a run.
///
/// `row_h` is the height of this row on the screen (see [`row_span`]); the text itself keeps the font's baseline.
#[allow(clippy::too_many_arguments)]
fn paint_row_text(
    row: &[Cell],
    row_y: Pixels,
    row_h: Pixels,
    left: Pixels,
    m: &CellMetrics,
    font: &GridFont,
    window: &mut Window,
    cx: &mut App,
) {
    let (cw, ch) = (m.size.width, m.size.height);
    let mut x = 0;
    while x < row.len() {
        let first = &row[x];
        // A blank cell (also the tail half of a wide character) draws nothing and never breaks a run.
        if first.text.is_empty() {
            x += 1;
            continue;
        }
        if sprites::is_sprite(&first.text) {
            let cell = Bounds {
                origin: point(left + cw * x as f32, row_y),
                size: size(cw, row_h),
            };
            sprites::paint(&first.text, cell, text_color(first), window);
            x += 1;
            continue;
        }
        let mut text = String::new();
        // (byte index of a cell's character, its x inside the run): every cell is pinned to its own column.
        let mut positions = Vec::new();
        let mut end = x;
        while end < row.len()
            && !sprites::is_sprite(&row[end].text)
            && (row[end].text.is_empty() || run_key(&row[end]) == run_key(first))
        {
            if !row[end].text.is_empty() {
                positions.push((text.len(), cw * (end - x) as f32));
                text.push_str(&row[end].text);
            }
            end += 1;
        }
        let color = text_color(first);
        let run = TextRun {
            len: text.len(),
            font: cell_font(font.family, first.bold, first.italic),
            color,
            background_color: None,
            // DOGR: underlines and strike-throughs are drawn by `paint_decorations`, not by the text engine.
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.into(), px(font.size), &[run], None)
            .with_cell_positions(&positions, cw * (end - x) as f32);
        // GPUI centres the font's own ascent and descent in the line height; move the text so that its
        // baseline lands on the cell's baseline instead.
        let gpui_baseline = (ch - line.ascent - line.descent) / 2.0 + line.ascent;
        let at = point(left + cw * x as f32, row_y) + point(m.glyph_x, m.baseline - gpui_baseline);
        let _ = line.paint(at, ch, TextAlign::Left, None, window, cx);
        x = end;
    }
}

/// One underline and/or strike-through over a stretch of neighbouring cells that look the same.
#[derive(Clone, Debug, PartialEq)]
struct Decoration {
    /// First cell of the stretch (column).
    from: usize,
    /// One past the last cell of the stretch.
    to: usize,
    /// The underline style and colour, if any.
    underline: Option<(Underline, Hsla)>,
    /// The strike-through colour (the text's), if any.
    strike: Option<Hsla>,
}
/// A row's underlines and strike-throughs, found from its cells alone, so blanks, sprites and the tail of a wide
/// character get them too. Neighbours that look the same share one.
///
/// # Parameters
/// - `row`: the cells of one screen row.
///
/// # Returns
/// The stretches to draw, left to right; empty when no cell has either.
// TEST:paint::tests[neighbours_share_one_decoration, different_looks_split, wide_cell_takes_its_tail, faint_dims_the_underline]
fn row_decorations(row: &[Cell]) -> Vec<Decoration> {
    let mut out: Vec<Decoration> = Vec::new();
    let mut x = 0;
    while x < row.len() {
        let c = &row[x];
        let start = x;
        // A wide character's tail cell is part of it.
        x += if c.wide { 2 } else { 1 };
        if c.underline.is_none() && !c.strike {
            continue;
        }
        let color = text_color(c);
        // A coloured underline is dimmed with the text when the text is faint.
        let underline = c.underline.map(|s| {
            (
                s,
                c.underline_color
                    .map_or(color, |u| hsla_of(u).opacity(color.a)),
            )
        });
        let strike = c.strike.then_some(color);
        match out.last_mut() {
            Some(d) if d.to == start && d.underline == underline && d.strike == strike => d.to = x,
            _ => out.push(Decoration {
                from: start,
                to: x,
                underline,
                strike,
            }),
        }
    }
    out
}
/// Draws the underlines and strike-throughs of one row, snapped to whole device pixels.
///
/// The single, double, curly, dotted and dashed styles follow Ghostty's shapes as herdr-app reproduces them
/// (`RowOp::Decoration` in its `terminal.rs`).
///
/// # Parameters
/// - `decorations`: what `row_decorations` found for the row.
/// - `row_y`: the top of the row.
/// - `left`: the left edge of the first cell.
/// - `m`: cell size and line positions of the font.
/// - `window`: the paint context.
// TEST:none yet; checked against herdr-app's pixels by tools/compare (rows with underline and strike-through)
fn paint_decorations(
    decorations: &[Decoration],
    row_y: Pixels,
    left: Pixels,
    m: &CellMetrics,
    window: &mut Window,
) {
    if decorations.is_empty() {
        return;
    }
    let cell = m.size;
    let scale = window.scale_factor();
    // Edges round to device pixels, so lines of neighbouring cells meet without seams.
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let snap_box = |b: Bounds<Pixels>| {
        let (x0, x1) = (snap(b.origin.x), snap(b.origin.x + b.size.width));
        let (y0, y1) = (snap(b.origin.y), snap(b.origin.y + b.size.height));
        Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0))
    };
    let at = |x: usize| point(left + cell.width * x as f32, row_y);
    for d in decorations {
        let width = cell.width * (d.to - d.from) as f32;
        // A horizontal line of the stretch's width, `offset` below the row's top.
        let line = |offset: Pixels, thickness: Pixels| {
            snap_box(Bounds::new(
                at(d.from) + point(px(0.0), offset),
                size(width, thickness),
            ))
        };
        let (top, thick) = (m.underline, m.underline_thickness);
        match d.underline {
            None => {}
            Some((Underline::Single, color)) => window.paint_quad(fill(line(top, thick), color)),
            Some((Underline::Double, color)) => {
                // A line above and a line below where the single one is, as Ghostty draws it.
                let top = top.min(cell.height - thick * 2.0);
                window.paint_quad(fill(line(top - thick, thick), color));
                window.paint_quad(fill(line(top + thick, thick), color));
            }
            Some((Underline::Curly, color)) => {
                // GPUI's wave is three thicknesses tall, around its middle.
                let offset = (top - thick).min(cell.height - thick * 3.0);
                let style = UnderlineStyle {
                    thickness: thick,
                    color: Some(color),
                    wavy: true,
                };
                window.paint_underline(at(d.from) + point(px(0.0), offset), width, &style);
            }
            Some((Underline::Dotted, color)) => {
                // Dots wider than the line and about a dot apart, at least one a cell, as Ghostty draws them.
                let (w, radius) = (
                    f32::from(cell.width) * scale,
                    std::f32::consts::FRAC_1_SQRT_2 * f32::from(thick) * scale,
                );
                let count = (w / (4.0 * radius))
                    .ceil()
                    .min((w / (3.0 * radius)).floor())
                    .min((w / (2.0 * radius + 1.0)).floor())
                    .max(1.0);
                let (step, dot) = (cell.width / count, px(2.0 * radius / scale));
                let offset = (top + (thick - dot) / 2.0).min(cell.height - dot);
                for i in 0..(d.to - d.from) * count as usize {
                    let b = Bounds::new(
                        at(d.from) + point(step * (i as f32 + 0.5) - dot / 2.0, offset),
                        size(dot, dot),
                    );
                    window.paint_quad(fill(b, color).corner_radii(dot / 2.0));
                }
            }
            Some((Underline::Dashed, color)) => {
                // In every cell a dash, a gap, and the start of the next dash, as Ghostty draws it.
                let w = f32::from(cell.width) * scale;
                let dash = (w / 3.0).floor() + 1.0;
                for x in d.from..d.to {
                    for (start, len) in
                        [(0.0, dash.min(w)), (2.0 * dash, (w - 2.0 * dash).max(0.0))]
                    {
                        let b = Bounds::new(
                            at(x) + point(px(start / scale), top),
                            size(px(len / scale), thick),
                        );
                        window.paint_quad(fill(snap_box(b), color));
                    }
                }
            }
        }
        if let Some(color) = d.strike {
            window.paint_quad(fill(line(m.strike, m.strike_thickness), color));
        }
    }
}
/// Draws the cursor over its cell. A block is translucent so the character under it stays readable.
fn paint_cursor(shape: CursorShape, color: Hsla, cell: Bounds<Pixels>, window: &mut Window) {
    let line = px(2.);
    match shape {
        CursorShape::Block => window.paint_quad(fill(cell, color.opacity(0.55))),
        CursorShape::Bar => window.paint_quad(fill(
            Bounds {
                origin: cell.origin,
                size: size(line, cell.size.height),
            },
            color,
        )),
        CursorShape::Underline => window.paint_quad(fill(
            Bounds {
                origin: point(cell.origin.x, cell.origin.y + cell.size.height - line),
                size: size(cell.size.width, line),
            },
            color,
        )),
        CursorShape::Hollow => {
            let edge = px(1.);
            let Bounds { origin, size: s } = cell;
            for b in [
                Bounds {
                    origin,
                    size: size(s.width, edge),
                },
                Bounds {
                    origin: point(origin.x, origin.y + s.height - edge),
                    size: size(s.width, edge),
                },
                Bounds {
                    origin,
                    size: size(edge, s.height),
                },
                Bounds {
                    origin: point(origin.x + s.width - edge, origin.y),
                    size: size(edge, s.height),
                },
            ] {
                window.paint_quad(fill(b, color));
            }
        }
    }
}
#[cfg(test)]
mod tests {
    // Named imports, not `super::*`: that would bring in GPUI's own `test` macro, which hides the built-in `#[test]`.
    use super::{
        Cell, Rgb, SearchSpan, Underline, hsla_of, link_cells, match_cells, row_decorations,
        row_span,
    };
    use gpui_kit::px;
    /// A cell with a character and nothing else set.
    fn cell(text: &str) -> Cell {
        Cell {
            text: text.to_owned(),
            ..Cell::default()
        }
    }
    /// A cell with a character and an underline of the given style.
    fn underlined(text: &str, style: Underline) -> Cell {
        Cell {
            underline: Some(style),
            ..cell(text)
        }
    }
    /// Neighbours with the same underline share one stretch; a row without any gives nothing.
    #[test]
    fn neighbours_share_one_decoration() {
        let row = [
            cell("a"),
            underlined("b", Underline::Single),
            underlined("c", Underline::Single),
            underlined("d", Underline::Single),
            cell("e"),
        ];
        let found = row_decorations(&row);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].from, found[0].to), (1, 4));
        assert!(row_decorations(&[cell("a"), cell("b")]).is_empty());
    }
    /// A different style, or a different text colour, starts a new stretch; a gap does too.
    #[test]
    fn different_looks_split() {
        let red = Cell {
            fg: Rgb(255, 0, 0),
            ..underlined("c", Underline::Single)
        };
        let row = [
            underlined("a", Underline::Single),
            underlined("b", Underline::Double),
            red,
            cell(" "),
            underlined("e", Underline::Single),
        ];
        let spans: Vec<_> = row_decorations(&row)
            .iter()
            .map(|d| (d.from, d.to))
            .collect();
        assert_eq!(spans, vec![(0, 1), (1, 2), (2, 3), (4, 5)]);
    }
    /// A wide character covers its tail cell, and the stretch goes on across it.
    #[test]
    fn wide_cell_takes_its_tail() {
        let wide = Cell {
            wide: true,
            ..underlined("\u{4f60}", Underline::Single)
        };
        // The tail cell carries nothing itself; the next cell looks like the wide one.
        let row = [wide, cell(""), underlined("x", Underline::Single)];
        let found = row_decorations(&row);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].from, found[0].to), (0, 3));
    }
    /// Blank cells are underlined and struck through too, and a strike-through alone has no underline.
    #[test]
    fn blanks_get_decorations() {
        let struck = Cell {
            strike: true,
            ..cell("")
        };
        let found = row_decorations(&[struck, underlined("", Underline::Dashed)]);
        assert_eq!(found.len(), 2);
        assert!(found[0].underline.is_none() && found[0].strike.is_some());
        assert!(matches!(found[1].underline, Some((Underline::Dashed, _))));
    }
    /// Faint text dims its underline, a coloured one included; an undimmed cell keeps both opaque.
    #[test]
    fn faint_dims_the_underline() {
        let faint = Cell {
            faint: true,
            underline_color: Some(Rgb(255, 0, 0)),
            ..underlined("a", Underline::Single)
        };
        let found = row_decorations(&[faint]);
        let (_, colour) = found[0].underline.unwrap();
        assert_eq!(colour.a, 0.6);
        assert_eq!(colour, hsla_of(Rgb(255, 0, 0)).opacity(0.6));
        let plain = row_decorations(&[underlined("a", Underline::Single)]);
        assert_eq!(plain[0].underline.unwrap().1.a, 1.0);
    }
    /// The bottom edge of a row is the top edge of the next one, and every edge is a whole device pixel, whatever the
    /// (fractional) row height and the position of the first row.
    #[test]
    fn row_edges_meet_without_gaps() {
        for (origin, height, scale) in [(4.0, 18.3, 2.0), (0.25, 17.0, 2.0), (3.3, 18.0, 1.0)] {
            for row in 0..60 {
                let (top, h) = row_span(px(origin), px(height), row, scale);
                let (next, _) = row_span(px(origin), px(height), row + 1, scale);
                let (top, h, next) = (f32::from(top), f32::from(h), f32::from(next));
                assert!((top + h - next).abs() < 1e-3, "gap at row {row}");
                assert!(
                    (top * scale - (top * scale).round()).abs() < 1e-3,
                    "row {row} starts inside a pixel"
                );
            }
        }
    }
    /// The last row of an area that its rows fill ends at the area's bottom edge, not above it.
    #[test]
    fn row_edges_end_at_the_bottom_of_the_area() {
        // 50 rows stretched to fill 915 logical pixels from 4.0 on a 2x screen.
        let height = 915.0 / 50.0;
        let (top, h) = row_span(px(4.0), px(height), 49, 2.0);
        assert!((f32::from(top + h) - 919.0).abs() < 0.5 / 2.0 + 1e-3);
    }
    /// A link's underline is cut to the cells of its row, and one past the row's end draws nothing.
    #[test]
    fn a_link_underline_is_cut_to_its_row() {
        // (row, first column, last column): the last column counts.
        assert_eq!(link_cells((0, 2, 4), 10), Some((2, 5)));
        assert_eq!(link_cells((1, 3, 3), 10), Some((3, 4)));
        // A link that runs past a shorter row (an old arrangement kept on show) is cut.
        assert_eq!(link_cells((0, 8, 14), 10), Some((8, 10)));
        assert_eq!(link_cells((0, 10, 12), 10), None);
    }
    /// A match is cut to the cells of its row, and a match past the row's end draws nothing.
    #[test]
    fn a_match_is_cut_to_its_row() {
        let span = |start, end| SearchSpan {
            row: 0,
            start,
            end,
            selected: false,
        };
        assert_eq!(match_cells(&span(2, 4), 10), Some((2, 5)));
        // The last cell counts: a one-cell match.
        assert_eq!(match_cells(&span(3, 3), 10), Some((3, 4)));
        // A match that runs past a shorter row (an old arrangement kept on show) is cut.
        assert_eq!(match_cells(&span(8, 14), 10), Some((8, 10)));
        assert_eq!(match_cells(&span(10, 12), 10), None);
        assert_eq!(match_cells(&span(0, 0), 0), None);
    }
}
