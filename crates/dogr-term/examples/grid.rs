//! A fixed fake terminal screen drawn on `gpui-fast`: the check that the cell drawing works without
//! herdr-app's engine patches. Run it with `cargo run -p dogr-term --example grid` (a window opens;
//! close it to stop). It reads no terminal, only a hand-made screen.
//!
//! What to look at: the 80 digits fill exactly 80 cells (faint rulers every ten columns), Chinese
//! characters take two cells, bold and italic use the variable fonts, box and block characters are
//! drawn as shapes that touch their neighbours, emoji come from the fallback font, the selection is a
//! background and the cursor a block.

use dogr_term::cell_metrics::{cell_font, measure};
use dogr_term::cell_positions::CellPositions;
use dogr_term::sprites;
use gpui_kit::*;
use std::{borrow::Cow, sync::Arc};

/// The regular face of the bundled font (SIL Open Font License, see `assets/fonts`).
const FONT: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf");
/// The italic face of the bundled font.
const FONT_ITALIC: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Italic-Variable.ttf");
/// The family name both files register under.
const FAMILY: &str = "JetBrains Mono";
/// Font size in logical pixels.
const FONT_SIZE: f32 = 14.0;
/// Columns of the fake screen, and the spacing of the rulers.
const COLS: usize = 80;

/// One cell of the fake screen.
#[derive(Clone)]
struct Cell {
    /// The character (empty for the spacer behind a wide character).
    text: String,
    /// The character takes two cells.
    wide: bool,
    /// The second half of a wide character; draws nothing.
    spacer: bool,
    /// Text colour.
    fg: Hsla,
    /// Background colour, if any.
    bg: Option<Hsla>,
    /// Bold weight.
    bold: bool,
    /// Italic style.
    italic: bool,
    /// Underline in the text colour.
    underline: bool,
}

/// A rough check for characters that take two cells (CJK, full-width forms, emoji).
fn is_wide(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF)
}

/// Appends `s` to `row`, one cell per character (two for wide ones).
fn put(row: &mut Vec<Cell>, s: &str, fg: Hsla, bold: bool, italic: bool, underline: bool) {
    for c in s.chars() {
        let wide = is_wide(c);
        let cell = |text: String, wide, spacer| Cell {
            text,
            wide,
            spacer,
            fg,
            bg: None,
            bold,
            italic,
            underline,
        };
        row.push(cell(c.to_string(), wide, false));
        if wide {
            row.push(cell(String::new(), false, true));
        }
    }
}

/// The hand-made screen.
fn screen() -> Vec<Vec<Cell>> {
    let white = hsla(0., 0., 0.9, 1.);
    let green = hsla(0.33, 0.6, 0.6, 1.);
    let blue = hsla(0.6, 0.7, 0.7, 1.);
    let red = hsla(0.0, 0.7, 0.65, 1.);
    let mut rows = Vec::new();
    let mut r = vec![];
    put(
        &mut r,
        "dogr-desktop spike: terminal grid on gpui-fast",
        green,
        true,
        false,
        false,
    );
    rows.push(r);
    let mut r = vec![];
    put(
        &mut r,
        &"0123456789".repeat(COLS / 10),
        white,
        false,
        false,
        false,
    );
    rows.push(r);
    let mut r = vec![];
    put(&mut r, "ASCII then CJK: ", white, false, false, false);
    put(&mut r, "终端格子对齐测试", blue, false, false, false);
    put(&mut r, " end", white, false, false, false);
    rows.push(r);
    let mut r = vec![];
    put(&mut r, "normal ", white, false, false, false);
    put(&mut r, "bold ", white, true, false, false);
    put(&mut r, "italic ", white, false, true, false);
    put(&mut r, "bold-italic ", white, true, true, false);
    put(&mut r, "underline", red, false, false, true);
    rows.push(r);
    let mut r = vec![];
    put(
        &mut r,
        "box: ┌──┬──┐ │  │  │ └──┴──┘  blocks: ▀▄█▌▐░▒▓",
        white,
        false,
        false,
        false,
    );
    rows.push(r);
    let mut r = vec![];
    put(
        &mut r,
        "ligature-prone: -> => != == <= >= :: // /* */ ||",
        white,
        false,
        false,
        false,
    );
    rows.push(r);
    let mut r = vec![];
    put(
        &mut r,
        "emoji: 🐶 dog 🦴 bone, mixed: a中b文c",
        white,
        false,
        false,
        false,
    );
    rows.push(r);
    // A selection (columns 10..30) and a block cursor (column 12) on one line.
    let mut r = vec![];
    put(
        &mut r,
        "selection and a block cursor are drawn on this line.",
        white,
        false,
        false,
        false,
    );
    for cell in r.iter_mut().take(30).skip(10) {
        cell.bg = Some(hsla(0.6, 0.5, 0.35, 1.));
    }
    r[12].bg = Some(hsla(0., 0., 0.9, 1.));
    r[12].fg = hsla(0., 0., 0.1, 1.);
    rows.push(r);
    rows
}

/// Draws the screen inside `bounds`.
fn paint_screen(rows: &[Vec<Cell>], bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let m = measure(window, FAMILY, FONT, FONT_SIZE).expect("the bundled font parses");
    let origin = bounds.origin + point(px(12.), px(12.));
    let (cw, ch) = (m.size.width, m.size.height);
    // Faint vertical rulers every ten columns: any text that drifts off its cell shows up against them.
    for col in (0..=COLS).step_by(10) {
        let x = origin.x + cw * col as f32;
        window.paint_quad(fill(
            Bounds {
                origin: point(x, origin.y),
                size: size(px(1.), ch * rows.len() as f32),
            },
            hsla(0., 0., 1., 0.14),
        ));
    }
    for (y, row) in rows.iter().enumerate() {
        let row_y = origin.y + ch * y as f32;
        // Backgrounds first, so text and sprites land on top.
        for (x, cell) in row.iter().enumerate() {
            if let Some(bg) = cell.bg {
                let w = if cell.wide { cw * 2. } else { cw };
                window.paint_quad(fill(
                    Bounds {
                        origin: point(origin.x + cw * x as f32, row_y),
                        size: size(w, ch),
                    },
                    bg,
                ));
            }
        }
        // Text in runs of one style. Sprite cells (box and block characters) are drawn alone and end a run.
        let mut x = 0;
        while x < row.len() {
            let first = &row[x];
            if first.spacer || first.text.is_empty() {
                x += 1;
                continue;
            }
            if sprites::is_sprite(&first.text) {
                let cell = Bounds {
                    origin: point(origin.x + cw * x as f32, row_y),
                    size: size(cw, ch),
                };
                sprites::paint(&first.text, cell, first.fg, window);
                x += 1;
                continue;
            }
            let key = |c: &Cell| (c.fg, c.bold, c.italic, c.underline);
            let mut text = String::new();
            // (byte index of a cell's character, its x inside the run): every cell is pinned to its own column.
            let mut positions = Vec::new();
            let mut end = x;
            while end < row.len()
                && !sprites::is_sprite(&row[end].text)
                && (row[end].spacer || key(&row[end]) == key(first))
            {
                let c = &row[end];
                if !c.spacer {
                    positions.push((text.len(), cw * (end - x) as f32));
                    text.push_str(&c.text);
                }
                end += 1;
            }
            let run = TextRun {
                len: text.len(),
                font: cell_font(FAMILY, first.bold, first.italic),
                color: first.fg,
                background_color: None,
                underline: first.underline.then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(first.fg),
                    wavy: false,
                }),
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text.into(), px(FONT_SIZE), &[run], None)
                .with_cell_positions(&positions, cw * (end - x) as f32);
            // GPUI centres the font's own ascent and descent in the line height; move the text so that its
            // baseline lands on the cell's baseline instead.
            let gpui_baseline = (ch - line.ascent - line.descent) / 2.0 + line.ascent;
            let at = point(origin.x + cw * x as f32, row_y)
                + point(m.glyph_x, m.baseline - gpui_baseline);
            let _ = line.paint(at, ch, TextAlign::Left, None, window, cx);
            x = end;
        }
    }
}

/// The window's only view: the fake screen on a dark background.
struct Grid {
    /// The screen rows.
    rows: Arc<Vec<Vec<Cell>>>,
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        div().size_full().bg(rgb(0x1e1e2e)).child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| paint_screen(&rows, bounds, window, cx),
            )
            .size_full(),
        )
    }
}

fn main() {
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        cx.text_system()
            .add_fonts(vec![Cow::Borrowed(FONT), Cow::Borrowed(FONT_ITALIC)])
            .expect("fonts");
        let rows = Arc::new(screen());
        gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
            cx.new(|_| Grid { rows })
        })
        .expect("window");
    });
}
