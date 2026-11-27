//! Drawing a terminal screen (`vt::Frame`) on GPUI Fast: backgrounds, text pinned to its cells, box and
//! block characters as shapes, underlines, strike-through and the cursor.
//!
//! This is the first, simple version of what herdr-app's `terminal.rs` (`paint_grid`) does with its patched GPUI:
//! it has no kitty images, no search highlights, no icon-glyph fitting and no per-row caching yet. The pieces that
//! need engine support are in [`crate::cell_positions`] and [`crate::cell_metrics`].

use crate::cell_metrics::{CellMetrics, cell_font};
use crate::cell_positions::CellPositions;
use crate::sprites;
use crate::vt::{Cell, CursorShape, Frame, Rgb, Underline};
use gpui_kit::*;

/// The font a screen is drawn with.
#[derive(Clone)]
pub struct GridFont {
    /// The family name the font bytes are registered under.
    pub family: &'static str,
    /// Font size in logical pixels.
    pub size: f32,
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

/// Draws `frame` with its top-left corner at `origin`.
///
/// # Parameters
/// - `frame`: the screen to draw (from `Vt::frame`).
/// - `metrics`: the cell size and glyph placement of the font (from `cell_metrics::measure`).
/// - `font`: the font family and size; the family must be registered with the text system.
/// - `origin`: where the first cell's top-left corner goes.
/// - `window`, `cx`: the paint context.
// TEST: none yet; checked by eye with crates/dogr-term/examples/grid.rs and crates/dogr-app/examples/live.rs
pub fn paint_frame(
    frame: &Frame,
    metrics: &CellMetrics,
    font: &GridFont,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let (cw, ch) = (metrics.size.width, metrics.size.height);
    for (y, row) in frame.rows.iter().enumerate() {
        let row_y = origin.y + ch * y as f32;
        // Backgrounds first, so text and sprites land on top. A wide character's background covers two cells.
        for (x, cell) in row.iter().enumerate() {
            if let Some(bg) = cell.bg {
                let w = if cell.wide { cw * 2. } else { cw };
                window.paint_quad(fill(
                    Bounds {
                        origin: point(origin.x + cw * x as f32, row_y),
                        size: size(w, ch),
                    },
                    hsla_of(bg),
                ));
            }
        }
        paint_row_text(row, row_y, origin.x, metrics, font, window, cx);
    }
    if let Some(cursor) = &frame.cursor {
        let at = point(
            origin.x + cw * cursor.x as f32,
            origin.y + ch * cursor.y as f32,
        );
        paint_cursor(
            cursor.shape,
            hsla_of(cursor.color),
            Bounds {
                origin: at,
                size: size(cw, ch),
            },
            window,
        );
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
/// Draws the text of one row in runs of one style; box and block characters are drawn alone and end a run.
fn paint_row_text(
    row: &[Cell],
    row_y: Pixels,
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
                size: size(cw, ch),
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
            underline: first.underline.map(|style| UnderlineStyle {
                thickness: px(1.),
                color: Some(first.underline_color.map_or(color, hsla_of)),
                // Only the curly style is told apart for now; double, dotted and dashed draw as a single line.
                wavy: style == Underline::Curly,
            }),
            strikethrough: first.strike.then(|| StrikethroughStyle {
                thickness: px(1.),
                color: Some(color),
            }),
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
