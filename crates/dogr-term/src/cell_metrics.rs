//! The size of a terminal cell and where its baseline and glyphs sit, from the font file itself.
//!
//! herdr-app reads the font's `hhea`, `OS/2` and `post` tables through a patch of its GPUI copy. Here
//! the bytes of the font file are parsed with `ttf-parser`, so no engine patch is needed. Only fonts
//! whose bytes the app holds (the bundled one) are measured this way so far; a system font needs its
//! bytes from the platform (planned, see `dogr-desktop.md` in the parent repository).

use gpui_kit::{Font, FontFeatures, FontStyle, FontWeight, Pixels, Size, Window, font, px, size};
use std::sync::Arc;

/// Everything the drawing needs to know about one cell of the grid, in logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct CellMetrics {
    /// Width and height of one cell.
    pub size: Size<Pixels>,
    /// How far every glyph moves right inside its cell so the face is centred in the rounded cell.
    pub glyph_x: Pixels,
    /// Distance from the cell's top to the text baseline.
    pub baseline: Pixels,
    /// Distance from the cell's top to the top edge of the underline.
    pub underline: Pixels,
    /// Thickness of the underline (at least one device pixel).
    pub underline_thickness: Pixels,
    /// Distance from the cell's top to the top edge of the strike-through.
    pub strike: Pixels,
    /// Thickness of the strike-through (at least one device pixel).
    pub strike_thickness: Pixels,
}
/// Where the underline and the strike-through sit in one cell, in device pixels (see [`decoration_lines`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecorationLines {
    /// Distance from the cell's top to the top edge of the underline, rounded to a whole pixel.
    pub underline: f32,
    /// Underline thickness, a whole number of at least 1.
    pub underline_thickness: f32,
    /// Distance from the cell's top to the top edge of the strike-through, rounded to a whole pixel.
    pub strike: f32,
    /// Strike-through thickness, a whole number of at least 1.
    pub strike_thickness: f32,
}
/// Places the underline and the strike-through of a cell the way herdr-app does (`font_cell_metrics`).
///
/// The font's own numbers (`post` underline, `OS/2` strike-through) win when present; a missing table or a zero
/// thickness falls back to values derived from the x-height. Positions are measured up from the baseline in font
/// units, so a positive position is above the baseline.
///
/// # Arguments
/// * `underline` - the font's underline position and thickness (`post` table), if it has one.
/// * `strike` - the font's strike-through position and thickness (`OS/2` table), if it has one.
/// * `x_height` - the x-height in font units, for the fallbacks.
/// * `unit` - device pixels per font unit.
/// * `baseline` - distance from the cell's top to the baseline, in device pixels.
///
/// # Returns
/// Both lines in device pixels: tops rounded to whole pixels, thicknesses rounded up to whole pixels.
// TEST:cell_metrics::tests[font_numbers_win, missing_numbers_fall_back_to_the_x_height, zero_thickness_keeps_the_position]
pub fn decoration_lines(
    underline: Option<ttf_parser::LineMetrics>,
    strike: Option<ttf_parser::LineMetrics>,
    x_height: f32,
    unit: f32,
    baseline: f32,
) -> DecorationLines {
    let ul_thick = underline
        .filter(|m| m.thickness > 0)
        .map_or(x_height * unit * 0.15, |m| m.thickness as f32 * unit);
    let st_thick = strike
        .filter(|m| m.thickness > 0)
        .map_or(ul_thick, |m| m.thickness as f32 * unit);
    let ul_pos = underline
        .filter(|m| m.thickness != 0 || m.position != 0)
        .map_or(-ul_thick, |m| m.position as f32 * unit);
    let st_pos = strike
        .filter(|m| m.thickness != 0 || m.position != 0)
        .map_or((x_height * unit + st_thick) * 0.5, |m| {
            m.position as f32 * unit
        });
    DecorationLines {
        underline: (baseline - ul_pos).round(),
        underline_thickness: ul_thick.ceil().max(1.0),
        strike: (baseline - st_pos).round(),
        strike_thickness: st_thick.ceil().max(1.0),
    }
}
/// The most a row may be made taller than the font's own cell so that the rows reach the bottom of the area, as a
/// share of the cell (an eighth). A pane with only a few rows would have to stretch a lot to fill its area; the text
/// would then look spread out, so there a gap under the last row stays instead.
pub const MAX_ROW_STRETCH: f32 = 0.125;

/// The height every row gets so that the rows fill the area down to its bottom edge.
///
/// The area holds `rows` whole cells and less than one cell more. Without this the leftover is an empty strip under
/// the last row; here it is shared out over the rows (each a little taller, a share of a pixel for a tall pane).
///
/// # Parameters
/// - `area`: the height of the area the rows live in, in logical pixels.
/// - `rows`: how many rows the program was told it has (the number of whole cells that fit).
/// - `cell`: the height of one cell of the font, in logical pixels.
///
/// # Returns
/// The row height: `cell` when nothing is left over (or the area is too small for one cell), else the area divided
/// by the rows, but never more than `cell` plus [`MAX_ROW_STRETCH`].
// TEST:cell_metrics::tests[rows_are_stretched_to_fill_the_area, a_small_pane_stretches_only_a_little, no_leftover_means_no_stretch]
pub fn fit_row_height(area: f32, rows: u16, cell: f32) -> f32 {
    let natural = f32::from(rows.max(1)) * cell;
    // The area is smaller than the rows it was given (a single row in a tiny area, or a screen kept at a larger
    // arrangement): nothing to fill.
    if area.is_nan() || area <= natural || cell <= 0.0 {
        return cell;
    }
    (area / f32::from(rows.max(1))).min(cell * (1.0 + MAX_ROW_STRETCH))
}

/// The most a row may be made shorter than the font's own cell so that a blank strip stays under the last row, as a
/// share of the cell. The squeeze is spread over all rows, so it is a fraction of a pixel for each row of a tall pane.
pub const MAX_ROW_SQUEEZE: f32 = 0.06;

/// How tall the blank strip under the last row is, as a share of the cell (see [`bottom_gap`]).
pub const BOTTOM_GAP_CELLS: f32 = 0.4;

/// The most the blank strip may take of the area's height (a pane with only a few rows keeps a thin strip).
pub const BOTTOM_GAP_MAX_SHARE: f32 = 0.04;

/// How tall the blank strip under the last row is when the content is longer than one page.
///
/// # Parameters
/// - `area`: the height of the area the rows live in, in logical pixels.
/// - `cell`: the height of one cell of the font, in logical pixels.
///
/// # Returns
/// The strip's height in logical pixels: a part of a cell, but at most a few percent of the area; `0` for an area or
/// a cell that is not a positive number.
// TEST:cell_metrics::tests[the_blank_strip_is_part_of_a_cell_and_small_for_a_tiny_pane]
pub fn bottom_gap(area: f32, cell: f32) -> f32 {
    if area.is_nan() || cell.is_nan() || area <= 0.0 || cell <= 0.0 {
        return 0.0;
    }
    (cell * BOTTOM_GAP_CELLS).min(area * BOTTOM_GAP_MAX_SHARE)
}

/// Whether the screen leaves a blank strip under its last row: the content is longer than one page (there is
/// scroll-back or a history) and it is the main screen. A program on the alternate screen draws its own full-height
/// interface and keeps reaching the bottom edge.
///
/// # Parameters
/// - `total`: the rows there are, the scroll-back included.
/// - `len`: the rows in sight (the page).
/// - `alt_screen`: whether the program is on the alternate screen.
// TEST:cell_metrics::tests[the_strip_is_left_only_when_the_content_is_longer_than_a_page]
pub fn leaves_bottom_gap(total: u64, len: u64, alt_screen: bool) -> bool {
    !alt_screen && total > len
}

/// The height every row gets so that the rows fill the area down to its bottom edge, with a blank strip of `gap`
/// left under the last row.
///
/// The area holds `rows` whole cells and less than one cell more. The rows are made as tall as the area minus the
/// strip allows: a little taller than the font's cell when the leftover is more than the strip (never more than
/// [`MAX_ROW_STRETCH`]), else a little shorter (never more than [`MAX_ROW_SQUEEZE`]). The number of rows never
/// changes, so the program is not told a new size when the strip comes or goes.
///
/// # Parameters
/// - `area`: the height of the area the rows live in, in logical pixels.
/// - `rows`: how many rows the program was told it has.
/// - `cell`: the height of one cell of the font, in logical pixels.
/// - `gap`: the strip to leave under the last row, in logical pixels (`0` gives [`fit_row_height`]).
///
/// # Returns
/// The row height in logical pixels.
// TEST:cell_metrics::tests[a_strip_is_left_by_squeezing_the_rows_a_little, a_larger_leftover_is_shared_beyond_the_strip, a_squeeze_has_a_limit]
pub fn fit_row_height_leaving(area: f32, rows: u16, cell: f32, gap: f32) -> f32 {
    let rows_f = f32::from(rows.max(1));
    let natural = rows_f * cell;
    // No strip wanted, or an area that is smaller than its rows (a single row in a tiny area): the plain rule.
    if gap.is_nan() || gap <= 0.0 || area.is_nan() || cell <= 0.0 || area < natural {
        return fit_row_height(area, rows, cell);
    }
    let usable = area - gap;
    if usable >= natural {
        (usable / rows_f).min(cell * (1.0 + MAX_ROW_STRETCH))
    } else {
        (usable / rows_f).max(cell * (1.0 - MAX_ROW_SQUEEZE))
    }
}

/// The x-height of a face in font units: the `OS/2` value, else the height of the glyph `x`, else three quarters of
/// the capital height (itself taken from `OS/2`, the glyph `H`, or three quarters of the ascent).
fn x_height_units(face: &ttf_parser::Face, ascent: f32) -> f32 {
    // The height of a glyph's outline box, in font units.
    let measured = |ch: char| {
        face.glyph_index(ch)
            .and_then(|id| face.glyph_bounding_box(id))
            .map(|b| (b.y_max - b.y_min) as f32)
            .filter(|h| *h > 0.0)
    };
    face.x_height()
        .filter(|h| *h > 0)
        .map(f32::from)
        .or_else(|| measured('x'))
        .unwrap_or_else(|| {
            let cap = face
                .capital_height()
                .filter(|h| *h > 0)
                .map(f32::from)
                .or_else(|| measured('H'))
                .unwrap_or(ascent * 0.75);
            cap * 0.75
        })
}

/// The font a terminal cell is drawn in: ligatures off, so a cell keeps one character.
///
/// # Arguments
/// * `family` - the font family name.
/// * `bold` - use the bold weight (700) instead of the regular one (400).
/// * `italic` - use the italic style.
///
/// # Returns
/// A GPUI `Font` for that style.
pub fn cell_font(family: &str, bold: bool, italic: bool) -> Font {
    let mut f = font(family.to_string());
    f.features = FontFeatures(Arc::new(vec![
        ("calt".into(), 0),
        ("liga".into(), 0),
        ("dlig".into(), 0),
    ]));
    f.weight = FontWeight(if bold { 700. } else { 400. });
    f.style = if italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    f
}

/// Measures the cell of a monospaced font, rounded to whole device pixels.
///
/// # Arguments
/// * `window` - the window the grid is drawn in (its text system and scale factor are used).
/// * `family` - the font family name, already registered with the text system.
/// * `font_bytes` - the bytes of that family's regular face; its tables give ascent, descent and line gap.
/// * `font_size` - the font size in logical pixels.
///
/// # Returns
/// The metrics, or `None` when `font_bytes` is not a font file.
// TEST:none yet; checked against a screenshot by the `grid` example (see dogr-desktop.md, 2026-11-27)
pub fn measure(
    window: &Window,
    family: &str,
    font_bytes: &[u8],
    font_size: f32,
) -> Option<CellMetrics> {
    let ts = window.text_system();
    let id = ts.resolve_font(&cell_font(family, false, false));
    let scale = window.scale_factor();
    let face = ttf_parser::Face::parse(font_bytes, 0).ok()?;
    // The size of the em in device pixels. FreeType (Linux, Windows) uses a whole number for it, CoreText
    // (macOS) the exact size, and Ghostty follows each, so the cell must too.
    let em = if cfg!(target_os = "macos") {
        font_size * scale
    } else {
        (font_size * scale).round().max(1.0)
    };
    // Font units to device pixels.
    let unit = em / face.units_per_em() as f32;
    let (ascent, descent, gap) = (
        face.ascender() as f32,
        face.descender() as f32,
        face.line_gap() as f32,
    );
    let face_height = (ascent - descent + gap) * unit;
    // The cell height is a whole number of device pixels; the baseline is then rounded the way Ghostty does
    // it, so rows of text sit on the same pixel lines as in Ghostty and herdr-app.
    let height = face_height.round().max(1.0);
    let baseline_bottom =
        (gap * unit / 2.0 - descent * unit - (height - face_height) / 2.0).round();
    let baseline = height - baseline_bottom;
    // The widest advance of the printable ASCII range is the face width (monospaced fonts have one).
    let face_width = (' '..='~')
        .filter_map(|c| ts.advance(id, px(font_size * scale), c).ok())
        .map(|s| f32::from(s.width))
        .reduce(f32::max)
        .unwrap_or(font_size * scale * 0.6);
    let width = face_width.round().max(1.0);
    // Ghostty's re-centring of the face in the rounded cell. CoreText (macOS): a narrower cell keeps only the
    // fraction of the shift, so glyphs keep their subpixel phase; a wider cell moves them by the half difference.
    // FreeType: only into a wider cell, by whole pixels, to keep hinting. Only the macOS branch is verified.
    let dx = (width - face_width) / 2.0;
    let glyph_x = if cfg!(target_os = "macos") {
        if dx < 0.0 { dx - dx.trunc() } else { dx }
    } else if dx > 0.0 {
        dx.round()
    } else {
        0.0
    };
    let lines = decoration_lines(
        face.underline_metrics(),
        face.strikeout_metrics(),
        x_height_units(&face, ascent),
        unit,
        baseline,
    );
    Some(CellMetrics {
        size: size(px(width / scale), px(height / scale)),
        glyph_x: px(glyph_x / scale),
        baseline: px(baseline / scale),
        underline: px(lines.underline / scale),
        underline_thickness: px(lines.underline_thickness / scale),
        strike: px(lines.strike / scale),
        strike_thickness: px(lines.strike_thickness / scale),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use ttf_parser::LineMetrics;
    /// Rows of a tall pane share the leftover: 50 rows of 18 in an area of 915 get 18.3 each, and they end at the edge.
    #[test]
    fn rows_are_stretched_to_fill_the_area() {
        let h = fit_row_height(915.0, 50, 18.0);
        assert!((h - 18.3).abs() < 1e-4);
        assert!((h * 50.0 - 915.0).abs() < 1e-3);
    }
    /// A pane with few rows would have to stretch a lot; the stretch stops at an eighth of the cell.
    #[test]
    fn a_small_pane_stretches_only_a_little() {
        // Two rows of 18 in an area of 53: the share would be 26.5, the cap is 20.25.
        let h = fit_row_height(53.0, 2, 18.0);
        assert!((h - 18.0 * (1.0 + MAX_ROW_STRETCH)).abs() < 1e-4);
    }
    /// An area that holds the rows exactly, or is smaller than them, leaves the cell as the font has it.
    #[test]
    fn no_leftover_means_no_stretch() {
        assert_eq!(fit_row_height(900.0, 50, 18.0), 18.0);
        assert_eq!(fit_row_height(10.0, 1, 18.0), 18.0);
        assert_eq!(fit_row_height(f32::NAN, 5, 18.0), 18.0);
    }
    /// The strip is a part of a cell, and a pane that is only a few rows tall keeps a thinner one.
    #[test]
    fn the_blank_strip_is_part_of_a_cell_and_small_for_a_tiny_pane() {
        assert!((bottom_gap(900.0, 20.0) - 8.0).abs() < 1e-4);
        // Three rows of 20 in 60: four percent of the area is 2.4, less than 40% of a cell.
        assert!((bottom_gap(60.0, 20.0) - 2.4).abs() < 1e-4);
        assert_eq!(bottom_gap(0.0, 20.0), 0.0);
        assert_eq!(bottom_gap(f32::NAN, 20.0), 0.0);
        assert_eq!(bottom_gap(900.0, -1.0), 0.0);
    }

    /// Content longer than a page on the main screen gets the strip; a short screen and the alternate screen do not.
    #[test]
    fn the_strip_is_left_only_when_the_content_is_longer_than_a_page() {
        assert!(leaves_bottom_gap(500, 24, false));
        assert!(!leaves_bottom_gap(24, 24, false));
        assert!(!leaves_bottom_gap(500, 24, true));
    }

    /// 50 rows of 18 in 900 leave nothing over: with an 8 point strip the rows get a little shorter, and the strip is
    /// what is left under the last row.
    #[test]
    fn a_strip_is_left_by_squeezing_the_rows_a_little() {
        let h = fit_row_height_leaving(900.0, 50, 18.0, 8.0);
        assert!((h - 17.84).abs() < 1e-4);
        assert!((900.0 - h * 50.0 - 8.0).abs() < 1e-3);
    }

    /// A leftover that is bigger than the strip is still shared out: only the strip stays blank.
    #[test]
    fn a_larger_leftover_is_shared_beyond_the_strip() {
        // 915 - 8 = 907 over 50 rows.
        let h = fit_row_height_leaving(915.0, 50, 18.0, 8.0);
        assert!((h - 18.14).abs() < 1e-4);
        assert!((915.0 - h * 50.0 - 8.0).abs() < 1e-3);
        // No strip asked for: the plain rule.
        assert_eq!(
            fit_row_height_leaving(915.0, 50, 18.0, 0.0),
            fit_row_height(915.0, 50, 18.0)
        );
    }

    /// A pane with few rows cannot be squeezed a lot; the strip then ends up thinner than asked, and a pane smaller
    /// than its rows keeps the cell.
    #[test]
    fn a_squeeze_has_a_limit() {
        // Two rows of 18 in 36 with an 8 point strip: the share would be 14, the floor is 16.92.
        let h = fit_row_height_leaving(36.0, 2, 18.0, 8.0);
        assert!((h - 18.0 * (1.0 - MAX_ROW_SQUEEZE)).abs() < 1e-4);
        assert_eq!(fit_row_height_leaving(10.0, 1, 18.0, 8.0), 18.0);
        assert_eq!(fit_row_height_leaving(f32::NAN, 5, 18.0, 8.0), 18.0);
    }

    /// A font line with the given position (up from the baseline) and thickness, in font units.
    fn line(position: i16, thickness: i16) -> Option<LineMetrics> {
        Some(LineMetrics {
            position,
            thickness,
        })
    }
    /// With both numbers in the font, they are used: the underline hangs below the baseline, the strike-through
    /// crosses the x-height, both at least one pixel thick.
    #[test]
    fn font_numbers_win() {
        // 14 px for 1000 units: 0.014 px per unit; baseline 14 px below the cell's top.
        let l = decoration_lines(line(-100, 50), line(300, 50), 500.0, 0.014, 14.0);
        assert_eq!(l.underline, 15.0); // 14 + 1.4 = 15.4 -> 15
        assert_eq!(l.underline_thickness, 1.0); // 0.7 -> 1
        assert_eq!(l.strike, 10.0); // 14 - 4.2 = 9.8 -> 10
        assert_eq!(l.strike_thickness, 1.0);
    }
    /// With no tables, the thickness comes from the x-height, the underline sits just below the baseline and the
    /// strike-through halfway up the x-height.
    #[test]
    fn missing_numbers_fall_back_to_the_x_height() {
        let l = decoration_lines(None, None, 500.0, 0.014, 14.0);
        // Thickness 500 * 0.014 * 0.15 = 1.05 px, rounded up to 2 (the same rule as herdr-app).
        assert_eq!(l.underline_thickness, 2.0);
        assert_eq!(l.strike_thickness, 2.0);
        assert_eq!(l.underline, 15.0); // 14 + 1.05 = 15.05 -> 15
        assert_eq!(l.strike, 10.0); // 14 - (7 + 1.05) / 2 = 9.975 -> 10
    }
    /// A zero thickness falls back for the thickness only; a position that is not zero is kept.
    #[test]
    fn zero_thickness_keeps_the_position() {
        let l = decoration_lines(line(-200, 0), line(400, 0), 500.0, 0.014, 14.0);
        assert_eq!(l.underline_thickness, 2.0);
        assert_eq!(l.underline, 17.0); // 14 + 2.8 = 16.8 -> 17
        assert_eq!(l.strike, 8.0); // 14 - 5.6 = 8.4 -> 8
    }
    /// The bundled font gives sensible lines at 14 px: below the baseline for the underline, above it for the
    /// strike-through, whole pixel values.
    #[test]
    fn bundled_font_lines_are_sane() {
        let face = ttf_parser::Face::parse(crate::fonts::REGULAR, 0).unwrap();
        let unit = 14.0 / face.units_per_em() as f32;
        let ascent = face.ascender() as f32;
        let l = decoration_lines(
            face.underline_metrics(),
            face.strikeout_metrics(),
            x_height_units(&face, ascent),
            unit,
            14.0,
        );
        assert!(l.underline > 14.0, "underline {l:?}");
        assert!(l.strike < 14.0 && l.strike > 0.0, "strike {l:?}");
        assert!(l.underline_thickness >= 1.0 && l.strike_thickness >= 1.0);
        assert_eq!(l.underline, l.underline.round());
        assert_eq!(l.strike, l.strike.round());
    }
}
