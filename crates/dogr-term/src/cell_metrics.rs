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
    Some(CellMetrics {
        size: size(px(width / scale), px(height / scale)),
        glyph_x: px(glyph_x / scale),
        baseline: px(baseline / scale),
    })
}
