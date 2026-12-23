//! Herdr's view of a core terminal: libghostty-vt fed with the relayed bytes,
//! read back as frames to draw, and asked to encode keys and mouse input.
//!
//! DOGR: copied from herdr-app `src/vt.rs` at 2d1464e (Apache-2.0, see NOTICE). Changes are marked `DOGR:`;
//! everything else is kept as it is so a later diff against upstream stays small.
//!
//! DOGR: ported to libghostty-vt 1.0.2 (vendor/ghostty, tag vt-1.0.2), which herdr-app does not use yet, and moved to
//! 1.1.0 (tag vt-1.1.0, 2026-12-14) without a change of calls: the new release only adds to the interface. The
//! mechanical parts of that port are not marked one by one: structs that lost their `size` field (`GhosttyStyle`,
//! `GhosttyGridRef`, `GhosttySelection`, `GhosttyClipboardWrite`), the `GHOSTTY_TERMINAL_SCROLL_VIEWPORT_*` and
//! `GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_*` names, `ghostty_key_encoder_set*` / `ghostty_mouse_encoder_set*`
//! (formerly `setopt*`), `ghostty_search_select_next/prev`, `GhosttyString` for key text, and the style
//! attributes read from `style.flags`. The places where the behaviour had to change are marked.

use ghostty_sys::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CellPosition {
    pub row: u32,
    pub col: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SelectionPositions {
    pub start: CellPosition,
    pub end: CellPosition,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl From<GhosttyColorRgb> for Rgb {
    fn from(c: GhosttyColorRgb) -> Self {
        Rgb(c.r, c.g, c.b)
    }
}

impl Rgb {
    /// WCAG relative luminance.
    fn luminance(self) -> f32 {
        let ch = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(self.0) + 0.7152 * ch(self.1) + 0.0722 * ch(self.2)
    }
}

fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (x, y) = (a.luminance(), b.luminance());
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Ghostty's graphics ranges retain intentional low contrast, as do our sprites.
fn preserves_graphics_color(text: &str) -> bool {
    crate::sprites::is_sprite(text)
        || text.chars().next().is_some_and(|c| matches!(c as u32,
            0x2500..=0x259f | 0xe0b0..=0xe0d7 | 0x1fb00..=0x1fbff | 0x1cc00..=0x1cebf))
}

/// `fg`, or near-white / near-black when it would vanish into `bg`.
fn readable(fg: Rgb, bg: Rgb, minimum: f32) -> Rgb {
    if minimum <= 1.0 || contrast(fg, bg) >= minimum {
        return fg;
    }
    let (light, dark) = (Rgb(0xf2, 0xf2, 0xf4), Rgb(0x1b, 0x1b, 0x1e));
    if contrast(light, bg) >= contrast(dark, bg) { light } else { dark }
}

#[derive(Clone, PartialEq)]
pub struct Theme {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    pub selection_bg: Rgb,
    pub palette16: [Rgb; 16],
    pub minimum_contrast: f32,
}

/// DOGR: the default theme file, a herdr-app theme file unchanged (AGENTS.md rule 5: colors come from a theme file).
const DEFAULT_THEME: &str = include_str!("../assets/themes/atom-one-dark.json");

/// DOGR: the fields of a herdr-app theme file that the terminal reads.
#[derive(serde::Deserialize)]
struct ThemeFile {
    background: String,
    foreground: String,
    selection: String,
    cursor: String,
    /// The sixteen ANSI colors in the order 0..15.
    ansi: Vec<String>,
}

/// DOGR: parses `#rrggbb` (a bad value becomes magenta so a mistake shows), same rule as herdr-app's `settings::rgb`.
fn rgb(s: &str) -> Rgb {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(&h[..h.len().min(6)], 16).unwrap_or(0xff00ff);
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// The terminal colors of a theme file's text.
/// DOGR: replaces herdr-app's `theme()`, which read settings.json; the app passes a user theme through `Vt::set_theme` instead.
/// TEST:vt::tests[default_theme_has_sixteen_colors]
pub fn theme_from_json(json: &str) -> Result<Theme, serde_json::Error> {
    let file: ThemeFile = serde_json::from_str(json)?;
    let mut palette16 = [Rgb::default(); 16];
    for (c, text) in palette16.iter_mut().zip(&file.ansi) {
        *c = rgb(text);
    }
    Ok(Theme { fg: rgb(&file.foreground), bg: rgb(&file.background), cursor: rgb(&file.cursor), selection_bg: rgb(&file.selection), palette16, minimum_contrast: 1.0 })
}

/// The terminal colors of the built-in default theme.
/// DOGR: herdr-app's `theme()` read the current settings; here it is the embedded default file.
pub fn theme() -> Theme {
    theme_from_json(DEFAULT_THEME).expect("the embedded default theme parses")
}

#[derive(Clone, Default, PartialEq)]
pub struct Cell {
    /// Empty for blank cells and for the tail half of a wide character.
    pub text: String,
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub underline: Option<Underline>,
    /// The underline's own color (SGR 58); `None` draws it in the text's color.
    pub underline_color: Option<Rgb>,
    pub strike: bool,
    pub wide: bool,
}

/// How a cell is underlined (SGR 4, 4:1 to 4:5, 21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Underline {
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
    Hollow,
}

#[derive(Clone, Copy)]
pub struct Cursor {
    pub x: u16,
    pub y: u16,
    pub shape: CursorShape,
    pub color: Rgb,
}

pub struct Frame {
    /// A row that didn't change since the last frame is the same `Rc`.
    pub rows: Vec<Rc<Vec<Cell>>>,
    /// Every row changed (output scrolled, a resize, new colors): none is kept.
    pub all: bool,
    pub cursor: Option<Cursor>,
    /// The cursor's cell even when the program hides it (agents draw their
    /// own): where input methods put their candidate window.
    pub cursor_cell: Option<(u16, u16)>,
    pub bg: Rgb,
    /// Search highlights on the current viewport, already converted from
    /// Ghostty's short-lived grid references into cell coordinates.
    pub search_spans: Vec<SearchSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchSpan {
    pub row: u16,
    pub start: u16,
    pub end: u16,
    pub selected: bool,
}

/// One match of the search together with the line of the terminal it is on (what the find page of the app lists).
///
/// DOGR: new, not from herdr-app.
// TEST:vt::tests[search_lines_give_the_text_around_each_match, search_select_goes_to_any_match]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchLine {
    /// The match's place in Ghostty's newest-to-oldest list (0 is the newest): the same numbering as
    /// [`SearchProgress::selected`], so it can be given to [`Vt::search_select`].
    pub index: usize,
    /// The row the match starts on, counted from the top of the history.
    pub row: u32,
    /// The text of that row with its trailing spaces cut off (a match that goes on to the next row shows only its
    /// first row).
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchProgress {
    pub total: usize,
    /// Zero-based index in Ghostty's newest-to-oldest ordering.
    pub selected: Option<usize>,
    pub complete: bool,
}

impl Default for SearchProgress {
    fn default() -> Self {
        Self { total: 0, selected: None, complete: true }
    }
}

/// Holds what the terminal's callbacks write into; boxed so its address is stable.
struct Shared {
    state: GhosttyRenderState,
    size: GhosttySizeReportSize,
    held_since: Option<Instant>,
    /// DOGR: when the program last wrote while the hold was on (the start of the hold until it writes again).
    /// `MAX_HOLD` counts from here, so a program that is still drawing keeps its hold.
    held_last: Instant,
    title_changed: bool,
    /// Replies the terminal writes back to the program (e.g. kitty graphics acks).
    replies: Vec<u8>,
    clipboard_write: bool,
    clipboard: [Option<String>; 2],
}

/// One kitty graphics image on screen, in cells of the viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub image: u32,
    /// Changes whenever the image's pixels do (cache key).
    pub generation: u64,
    pub col: i32,
    pub row: i32,
    pub width: u32,
    pub height: u32,
    pub source: [u32; 4],
    pub offset: [u32; 2],
    /// Placeholder geometry uses integer cells; the view may use fractional cells.
    pub cell_pixels: Option<[u32; 2]>,
    pub z: i32,
}

impl Placement {
    pub fn pixel_geometry(&self, cell_width: f32, cell_height: f32) -> [f32; 4] {
        let [sx, sy] = self.cell_pixels.map_or([1.0, 1.0], |[w, h]| [cell_width / w as f32, cell_height / h as f32]);
        [
            self.col as f32 * cell_width + self.offset[0] as f32 * sx,
            self.row as f32 * cell_height + self.offset[1] as f32 * sy,
            self.width as f32 * sx,
            self.height as f32 * sy,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KittyVirtualPlacementSpec {
    image_id: u32,
    placement_id: u32,
    columns: u32,
    rows: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KittyVirtualCell {
    x: u16,
    y: u16,
    image_id_low: u32,
    image_id_high: Option<u32>,
    placement_id: u32,
    row: Option<u32>,
    col: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KittyVirtualRun {
    x: u16,
    y: u16,
    image_id_low: u32,
    image_id_high: Option<u32>,
    placement_id: u32,
    row: u32,
    col: u32,
    width: u32,
}

// DOGR: libghostty-vt 1.0.2 packs the text attributes of a style into one flag word; its C macros are not
// visible to bindgen, so the masks are repeated here (vendor/ghostty/include/ghostty/vt/style.h).
const STYLE_FLAG_BOLD: u16 = 1 << 0;
const STYLE_FLAG_ITALIC: u16 = 1 << 1;
const STYLE_FLAG_FAINT: u16 = 1 << 2;
const STYLE_FLAG_INVERSE: u16 = 1 << 4;
const STYLE_FLAG_INVISIBLE: u16 = 1 << 5;
const STYLE_FLAG_STRIKETHROUGH: u16 = 1 << 6;
const STYLE_UNDERLINE_SHIFT: u16 = 8;
const STYLE_UNDERLINE_MASK: u16 = 0x7 << STYLE_UNDERLINE_SHIFT;

static KITTY_PLACEHOLDER_DIACRITICS: OnceLock<HashMap<u32, u32>> = OnceLock::new();

fn kitty_virtual_cell(x: u16, y: u16, grid_ref: &GhosttyGridRef) -> Option<KittyVirtualCell> {
    let mut graphemes = vec![0u32; 4];
    let mut len = 0;
    let mut style = GhosttyStyle::default();
    unsafe {
        let result = ghostty_grid_ref_graphemes(grid_ref, graphemes.as_mut_ptr(), graphemes.len(), &mut len);
        if result == GHOSTTY_OUT_OF_SPACE {
            graphemes.resize(len, 0);
            if ghostty_grid_ref_graphemes(grid_ref, graphemes.as_mut_ptr(), graphemes.len(), &mut len) != GHOSTTY_SUCCESS {
                return None;
            }
        } else if result != GHOSTTY_SUCCESS {
            return None;
        }
        if len == 0 || graphemes[0] != 0x10eeee {
            return None;
        }
        if ghostty_grid_ref_style(grid_ref, &mut style) != GHOSTTY_SUCCESS {
            return None;
        }
    }
    graphemes.truncate(len);
    Some(KittyVirtualCell {
        x,
        y,
        image_id_low: kitty_placeholder_color_to_id(style.fg_color),
        image_id_high: graphemes.get(3).and_then(|c| kitty_placeholder_diacritic_index(*c)).filter(|high| *high <= 255),
        placement_id: kitty_placeholder_color_to_id(style.underline_color),
        row: graphemes.get(1).and_then(|c| kitty_placeholder_diacritic_index(*c)),
        col: graphemes.get(2).and_then(|c| kitty_placeholder_diacritic_index(*c)),
    })
}

/// Decodes the palette index or RGB value that carries a Kitty placeholder ID.
// TEST:vt[kitty_placeholders_decode_ids_before_theme_and_contrast]
fn kitty_placeholder_color_to_id(color: GhosttyStyleColor) -> u32 {
    unsafe {
        // DOGR: Bindgen generates signed enum constants on MSVC and unsigned ones on macOS.
        match GhosttyStyleColorTag::from(color.tag) {
            GHOSTTY_STYLE_COLOR_PALETTE => u32::from(color.value.palette),
            GHOSTTY_STYLE_COLOR_RGB => {
                let rgb = color.value.rgb;
                (u32::from(rgb.r) << 16) | (u32::from(rgb.g) << 8) | u32::from(rgb.b)
            }
            _ => 0,
        }
    }
}

fn kitty_virtual_placement_geometry(
    run: KittyVirtualRun,
    spec: KittyVirtualPlacementSpec,
    image_width: u32,
    image_height: u32,
    cell_width: u32,
    cell_height: u32,
    generation: u64,
) -> Option<Placement> {
    if image_width == 0 || image_height == 0 {
        return None;
    }
    let cols = if spec.columns == 0 { image_width.div_ceil(cell_width) } else { spec.columns };
    let rows = if spec.rows == 0 { image_height.div_ceil(cell_height) } else { spec.rows };
    if run.col >= cols || run.row >= rows {
        return None;
    }
    let (grid_width, grid_height) = (f64::from(cols) * f64::from(cell_width), f64::from(rows) * f64::from(cell_height));
    let scale = (grid_width / f64::from(image_width)).min(grid_height / f64::from(image_height));
    let (image_left, image_top) = ((grid_width - f64::from(image_width) * scale) / 2.0, (grid_height - f64::from(image_height) * scale) / 2.0);
    let (left, top) = (f64::from(run.col) * f64::from(cell_width), f64::from(run.row) * f64::from(cell_height));
    let (right, bottom) = (f64::from((run.col + run.width).min(cols)) * f64::from(cell_width), top + f64::from(cell_height));
    let (x0, y0) = (left.max(image_left), top.max(image_top));
    let (x1, y1) = (right.min(image_left + f64::from(image_width) * scale), bottom.min(image_top + f64::from(image_height) * scale));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let sx0 = (((x0 - image_left) / scale).round() as u32).min(image_width - 1);
    let sy0 = (((y0 - image_top) / scale).round() as u32).min(image_height - 1);
    let sx1 = (((x1 - image_left) / scale).round() as u32).clamp(sx0 + 1, image_width);
    let sy1 = (((y1 - image_top) / scale).round() as u32).clamp(sy0 + 1, image_height);
    // Round shared edges, not slice lengths, so neighboring runs meet exactly.
    let width = (x1.round() - x0.round()) as u32;
    let height = (y1.round() - y0.round()) as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some(Placement {
        image: spec.image_id,
        generation,
        col: i32::from(run.x),
        row: i32::from(run.y),
        width,
        height,
        source: [sx0, sy0, sx1 - sx0, sy1 - sy0],
        offset: [(x0.round() - left) as u32, (y0.round() - top) as u32],
        cell_pixels: Some([cell_width, cell_height]),
        // Ghostty gives placeholder images a fixed layer, ignoring the virtual placement's z.
        z: -1,
    })
}

fn kitty_placeholder_diacritic_index(codepoint: u32) -> Option<u32> {
    let map = KITTY_PLACEHOLDER_DIACRITICS.get_or_init(|| {
        // Reuse Ghostty's vendored table so Herdr decodes the same placeholder
        // row/column diacritics that libghostty accepts.
        let source =
            include_str!("../../../vendor/ghostty/src/terminal/kitty/graphics_unicode.zig");
        let mut map = HashMap::new();
        let mut in_table = false;
        for line in source.lines() {
            let line = line.trim();
            if line.starts_with("const diacritics:") {
                in_table = true;
                continue;
            }
            if !in_table {
                continue;
            }
            if line == "};" {
                break;
            }
            let Some(hex) = line
                .strip_prefix("0x")
                .and_then(|value| value.strip_suffix(','))
            else {
                continue;
            };
            if let Ok(value) = u32::from_str_radix(hex, 16) {
                map.insert(value, map.len() as u32);
            }
        }
        map
    });
    map.get(&codepoint).copied()
}


impl KittyVirtualRun {
    fn from_cell(cell: KittyVirtualCell) -> Self {
        Self {
            x: cell.x,
            y: cell.y,
            image_id_low: cell.image_id_low,
            image_id_high: cell.image_id_high,
            placement_id: cell.placement_id,
            row: cell.row.unwrap_or(0),
            col: cell.col.unwrap_or(0),
            width: 1,
        }
    }

    fn append(&mut self, cell: KittyVirtualCell) -> bool {
        if self.image_id_low != cell.image_id_low
            || self.placement_id != cell.placement_id
            || cell.row.is_some_and(|row| row != self.row)
            || cell.col.is_some_and(|col| col != self.col + self.width)
            || cell
                .image_id_high
                .is_some_and(|high| Some(high) != self.image_id_high)
        {
            return false;
        }
        self.width += 1;
        true
    }

    fn image_id(self) -> u32 {
        self.image_id_low | (self.image_id_high.unwrap_or(0) << 24)
    }

}

unsafe extern "C" fn on_write_pty(_t: GhosttyTerminal, userdata: *mut c_void, data: *const u8, len: usize) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    if !data.is_null() && len > 0 {
        shared.replies.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    }
}

const MAX_CLIPBOARD_BYTES: usize = 1 << 20;

unsafe extern "C" fn on_clipboard_write(_t: GhosttyTerminal, userdata: *mut c_void, request: *const GhosttyClipboardWrite) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    let request = unsafe { &*request };
    if !shared.clipboard_write {
        return;
    }
    let slot = match request.location {
        GHOSTTY_CLIPBOARD_LOCATION_STANDARD => 0,
        GHOSTTY_CLIPBOARD_LOCATION_PRIMARY if cfg!(target_os = "linux") => 1,
        _ => return,
    };
    let text = if request.contents_len == 0 {
        ""
    } else {
        if request.contents_len != 1 || request.contents.is_null() {
            return;
        }
        let content = unsafe { &*request.contents };
        if content.mime.ptr.is_null() || content.data.len > MAX_CLIPBOARD_BYTES {
            return;
        }
        let mime = unsafe { std::slice::from_raw_parts(content.mime.ptr, content.mime.len) };
        if mime != b"text/plain" {
            return;
        }
        let bytes = if content.data.len == 0 {
            &[][..]
        } else if content.data.ptr.is_null() {
            return;
        } else {
            unsafe { std::slice::from_raw_parts(content.data.ptr, content.data.len) }
        };
        let Ok(text) = std::str::from_utf8(bytes) else { return };
        text
    };
    // Keep only the last write per destination, bounding a whole output batch.
    shared.clipboard[slot] = Some(text.to_owned());
    if let Some(reply) = request.reply {
        let result = GhosttyClipboardWriteReply {
            size: std::mem::size_of::<GhosttyClipboardWriteReply>(),
            result: GHOSTTY_CLIPBOARD_WRITE_RESULT_SUCCESS,
            remember: false,
        };
        unsafe { reply(request, &result) };
    }
}

/// PNG decoding for kitty graphics (libghostty-vt leaves it to the embedder).
unsafe extern "C" fn decode_png(_ud: *mut c_void, alloc: *const GhosttyAllocator, data: *const u8, len: usize, out: *mut GhosttySysImage) -> bool {
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA);
    let Ok(mut reader) = decoder.read_info() else { return false };
    let mut buf = vec![0; reader.output_buffer_size()];
    let Ok(info) = reader.next_frame(&mut buf) else { return false };
    let (w, h) = (info.width, info.height);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::GrayscaleAlpha => buf[..info.buffer_size()].chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Rgb => buf[..info.buffer_size()].chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::Grayscale => buf[..info.buffer_size()].iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        _ => return false,
    };
    let ptr = unsafe { ghostty_alloc(alloc, rgba.len()) };
    if ptr.is_null() {
        return false;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), ptr, rgba.len());
        *out = GhosttySysImage { width: w, height: h, data: ptr, data_len: rgba.len() };
    }
    true
}

fn install_png_decoder() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let f: GhosttySysDecodePngFn = Some(decode_png);
        ghostty_sys_set(GHOSTTY_SYS_OPT_DECODE_PNG, std::mem::transmute::<GhosttySysDecodePngFn, *const c_void>(f));
    });
}

pub struct Vt {
    term: GhosttyTerminal,
    /// Created lazily when a find page opens; each terminal owns its own search.
    search: Option<GhosttySearch>,
    search_active: bool,
    search_progress: SearchProgress,
    search_spans: Vec<SearchSpan>,
    /// DOGR: the screen row (counted from the top of the whole scroll area, like [`SearchLine::row`]) whose match is
    /// drawn as the selected one, instead of Ghostty's own selected match. The view sets it on a reader whose matches
    /// are chosen by a search of the backend's history. `None` leaves the choice to Ghostty.
    search_focus: Option<u32>,
    shared: Box<Shared>,
    rows_it: GhosttyRenderStateRowIterator,
    cells: GhosttyRenderStateRowCells,
    keys: GhosttyKeyEncoder,
    key_event: GhosttyKeyEvent,
    mouse: GhosttyMouseEncoder,
    mouse_event: GhosttyMouseEvent,
    last_mouse_report: Vec<u8>,
    pub cols: u16,
    pub rows: u16,
    theme: Theme,
    /// The built-in 256-color palette, which the theme's 16 colors override.
    base_palette: [GhosttyColorRgb; 256],
    /// Ghostty's own click/double-click/triple-click/drag selection logic.
    gesture: GhosttySelectionGesture,
    press: GhosttySelectionGestureEvent,
    drag: GhosttySelectionGestureEvent,
    release: GhosttySelectionGestureEvent,
    /// The cursor, the kitty images and the colors as last drawn: changes to
    /// them don't mark the render state dirty.
    drawn: (CursorKey, u64, u64),
    /// The rows read last frame by libghostty's row id, with their selection:
    /// one that isn't dirty is the same row and isn't read again.
    seen: HashMap<[u64; 2], (Rc<Vec<Cell>>, Option<(u16, u16)>)>,
    /// The width and colors they were read with: a change reads every row.
    seen_with: (u16, u64),
    placements_cache: RefCell<Option<Vec<Placement>>>,
    /// Whether the program wants win32 key events (Ghostty doesn't track it).
    pub win32: crate::win32_keys::Win32Input,
    /// DOGR: which Option keys act as Alt (macOS only); the app sets it from the keyboard layout.
    pub option_as_alt: OptionAsAlt,
    /// DOGR: the store that keeps big kitty pictures on disk and gives libghostty a stand-in (off until `keep_pictures`).
    pictures: Option<Box<crate::pictures::Pictures>>,
    /// DOGR: set by every write and resize while the store has something to look after; `sweep_pictures` clears it.
    pictures_dirty: bool,
    /// DOGR: the pictures as they were when the current synchronized-output hold began (herdr-app#661).
    held: Option<HeldPictures>,
    /// DOGR: the unfinished end of the last write, in case a `CSI ? 2026 h` is cut in two (see `sync_starts`).
    sync_tail: Vec<u8>,
}

/// DOGR: what the screen showed in pictures when a synchronized-output hold began, kept until the hold ends.
///
/// libghostty freezes the text for the hold (`on_render_hold`) but keeps changing its picture storage, so a view that
/// asks it for the placements mid-hold sees the redraw half done: the old picture gone and the new one not yet there.
/// The text and the pictures have to stay as one frame.
// TEST:vt[pictures_hold_still_during_synchronized_output]
struct HeldPictures {
    /// The hold this belongs to (`Shared::held_since` at the time); a different one means a new hold.
    since: Instant,
    /// The visible placements at the start of the hold.
    placements: Vec<Placement>,
    /// The stored originals behind them, by image id (the store forgets a picture as soon as the program deletes it).
    pictures: HashMap<u32, crate::pictures::Picture>,
}

/// DOGR: which Option keys send Alt (Escape-prefixed keys) instead of composing characters, as Ghostty's `macos-option-as-alt`.
/// herdr-app gets this from a patch of its own GPUI copy (`gpui_macos::OptionAsAlt`), which gpui-fast does not have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptionAsAlt {
    /// Option composes characters (the macOS default).
    #[default]
    None,
    /// Both Option keys act as Alt.
    Both,
    /// Only the left Option key acts as Alt.
    Left,
    /// Only the right Option key acts as Alt.
    Right,
}

/// How much memory a terminal holds (both screens added up), as libghostty reports it.
///
/// DOGR: read from `GHOSTTY_TERMINAL_DATA_MEMORY_USAGE`; used by the idle compression of the scrollback and by tests.
// TEST:vt[scrollback_compression_keeps_the_text_and_frees_memory]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    /// Whether compressing the scrollback can free memory on this platform.
    pub compression_supported: bool,
    /// Pages of the screens, compressed ones included.
    pub pages: u64,
    /// Bytes of physical memory the pages use (a compressed page counts its compressed size).
    pub resident_bytes: u64,
    /// Pages that are compressed now.
    pub compressed_pages: u64,
    /// Bytes of compressed data (already part of `resident_bytes`).
    pub compressed_bytes: u64,
    /// Bytes of kitty pictures stored for the screens (not part of `resident_bytes`).
    pub image_bytes: u64,
}

/// What a compression step says about the work that is left.
// TEST:vt[scrollback_compression_keeps_the_text_and_frees_memory]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    /// This platform cannot compress scrollback; asking again is useless.
    Unsupported,
    /// More work remains: call again while the terminal stays idle.
    Pending,
    /// The pass is finished; nothing more to do until [`Vt::compression_activity`] changes.
    Complete,
}

/// What of the cursor a frame shows: (on screen, x, y, visible, style).
type CursorKey = (bool, u16, u16, bool, i32);

/// Where a link shows: (viewport row, first column, last column) per row.
pub type Spans = Vec<(u16, u16, u16)>;

/// A character of link text and the cell it shows in.
#[derive(Clone)]
struct Spot {
    y: u32,
    x: u16,
    width: u16,
    byte: usize,
    uri: Option<String>,
}

/// A screen row's text, where each character shows, and whether the
/// terminal wrapped it onto the next.
struct Row {
    text: String,
    spots: Vec<Spot>,
    wraps: bool,
}

/// The text of `rows` and where each character shows. Where a row doesn't
/// wrap, it loses its trailing blanks and the next row its leading ones, so
/// a path a program broke across them reads whole.
fn link_text(rows: &[Row]) -> (String, Vec<Spot>) {
    let mut text = String::new();
    let mut spots = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let blank = |s: &Spot| row.text[s.byte..].starts_with(' ');
        let start = if i > 0 && !rows[i - 1].wraps { row.spots.iter().position(|s| !blank(s)).unwrap_or(row.spots.len()) } else { 0 };
        let end = if i + 1 < rows.len() && !row.wraps { row.spots.iter().rposition(|s| !blank(s)).map_or(0, |e| e + 1) } else { row.spots.len() };
        if start >= end {
            continue;
        }
        let from = row.spots[start].byte;
        let to = row.spots.get(end).map_or(row.text.len(), |s| s.byte);
        let base = text.len();
        text.push_str(&row.text[from..to]);
        spots.extend(row.spots[start..end].iter().map(|s| Spot { byte: base + s.byte - from, ..s.clone() }));
    }
    (text, spots)
}

impl Row {
    /// Whether the row runs on into the next: the terminal wrapped it, or it
    /// reaches the right edge, where a program breaks a line too long to fit.
    fn full(&self, cols: u16) -> bool {
        // Cells a program may leave blank at the edge of its own width.
        const EDGE: u16 = 4;
        self.wraps || self.spots.iter().rev().find(|s| !self.text[s.byte..].starts_with(' ')).is_some_and(|s| s.x + s.width + EDGE >= cols)
    }
}

/// The run of text without whitespace at byte `at`; empty on whitespace.
fn word_range(text: &str, at: usize) -> std::ops::Range<usize> {
    if text[at..].starts_with(char::is_whitespace) {
        return at..at;
    }
    let start = text[..at].rfind(char::is_whitespace).map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
    let end = text[at..].find(char::is_whitespace).map_or(text.len(), |i| at + i);
    start..end
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkScan {
    Plain,
    Joined,
    Unresolved,
}

/// A link found in the terminal: what it says, and where it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkHit {
    pub target: String,
    pub spans: Spans,
}

fn hyperlink_uri(r: &GhosttyGridRef) -> Option<String> {
    let mut len = 0usize;
    let mut buf = vec![0u8; 512];
    let mut res = unsafe { ghostty_grid_ref_hyperlink_uri(r, buf.as_mut_ptr(), buf.len(), &mut len) };
    if res == GHOSTTY_OUT_OF_SPACE {
        buf.resize(len, 0);
        res = unsafe { ghostty_grid_ref_hyperlink_uri(r, buf.as_mut_ptr(), buf.len(), &mut len) };
    }
    (res == GHOSTTY_SUCCESS && len > 0).then(|| String::from_utf8_lossy(&buf[..len]).into_owned())
}

fn is_wide(r: &GhosttyGridRef) -> bool {
    let mut cell: GhosttyCell = Default::default();
    let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
    let read = unsafe {
        ghostty_grid_ref_cell(r, &mut cell) == GHOSTTY_SUCCESS
            && ghostty_cell_get(cell, GHOSTTY_CELL_DATA_WIDE, &mut wide as *mut _ as *mut c_void) == GHOSTTY_SUCCESS
    };
    read && wide == GHOSTTY_CELL_WIDE_WIDE
}

#[derive(Clone, Copy)]
pub enum Select {
    Press,
    Drag,
    Release,
}

fn ok(r: GhosttyResult, what: &str) {
    assert!(r == GHOSTTY_SUCCESS, "{what} failed: {r}");
}

unsafe extern "C" fn on_render_hold(_t: GhosttyTerminal, userdata: *mut c_void, held: bool) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    if held {
        // Capture the finished frame the program wants on screen before it redraws.
        unsafe { ghostty_render_state_update(shared.state, _t) };
        shared.held_since = Some(Instant::now());
        shared.held_last = Instant::now();
    } else {
        shared.held_since = None;
    }
}

unsafe extern "C" fn on_size(_t: GhosttyTerminal, userdata: *mut c_void, out: *mut GhosttySizeReportSize) -> bool {
    let shared = unsafe { &*(userdata as *const Shared) };
    if shared.size.cell_width == 0 || shared.size.cell_height == 0 {
        return false;
    }
    unsafe { *out = shared.size };
    true
}

unsafe extern "C" fn on_title(_t: GhosttyTerminal, userdata: *mut c_void) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    shared.title_changed = true;
}

const SYNC_OUTPUT: GhosttyMode = 2026;
/// On from the start, as in Ghostty: VS16 makes ✍️ two cells wide and in color.
const GRAPHEME_CLUSTER: GhosttyMode = 2027;
const BRACKETED_PASTE: GhosttyMode = 2004;
/// How long a hold may stay quiet before it is released. DOGR: longer than Ghostty's 1 s and counted from the
/// last write inside the hold, so slow SSH bursts or multi-megabyte Pi redraws are not torn mid-clear.
const MAX_HOLD: Duration = Duration::from_millis(2500);
/// DOGR: the longest a hold lasts however much is written inside it, so that a program that never ends it (or writes
/// forever) cannot freeze the screen while letting large `Backlog` transcript redraws finish inside one hold.
const HOLD_LIMIT: Duration = Duration::from_millis(15_000);
const SCROLLBACK_MAX_LINES: usize = 10_000;
// Bound memory per terminal; wide or heavily styled rows may hit this first.
const SCROLLBACK_MAX_BYTES: usize = 10_000_000;
/// Units per pixel for selection gestures (see `select`).
const SUBPIXEL: f32 = 64.0;

impl Vt {
    /// DOGR: changes how much scroll-back is kept, for a text the app writes itself and wants whole. Memory is only used
    /// for rows that are there.
    ///
    /// # Parameters
    /// - `lines`: the most rows.
    /// - `bytes`: the most memory for them.
    // TEST:dogr-app conversation_panel::tests[the_panels_terminal_keeps_a_long_text]
    pub fn set_scrollback(&mut self, lines: usize, bytes: usize) {
        unsafe {
            ok(ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, &bytes as *const _ as *const c_void), "scrollback_max_bytes");
            ok(ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES, &lines as *const _ as *const c_void), "scrollback_max_lines");
        }
    }

    pub fn new(cols: u16, rows: u16) -> Vt {
        unsafe {
            let mut term = std::ptr::null_mut();
            ok(ghostty_terminal_new(std::ptr::null(), &mut term, cols.max(1), rows.max(1)), "terminal_new");
            Vt::from_terminal(term, cols, rows)
        }
    }

    /// DOGR: everything `new` does after the terminal exists, so a terminal that a snapshot decoder made (`restore.rs`)
    /// gets the same callbacks, limits, render state and theme as one made by `new`.
    ///
    /// # Safety
    /// `term` must be a live terminal that nothing else owns; the returned `Vt` frees it.
    pub(crate) unsafe fn from_terminal(term: GhosttyTerminal, cols: u16, rows: u16) -> Vt {
        unsafe {
            let cluster = GhosttyTerminalModeConfig { mode: GRAPHEME_CLUSTER, value: true };
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_MODE_DEFAULT, &cluster as *const _ as *const c_void);
            let mut state = std::ptr::null_mut();
            ok(ghostty_render_state_new(std::ptr::null(), &mut state), "render_state_new");
            let mut rows_it = std::ptr::null_mut();
            ok(ghostty_render_state_row_iterator_new(std::ptr::null(), &mut rows_it), "row_iterator_new");
            let mut cells = std::ptr::null_mut();
            ok(ghostty_render_state_row_cells_new(std::ptr::null(), &mut cells), "row_cells_new");
            let mut keys = std::ptr::null_mut();
            ok(ghostty_key_encoder_new(std::ptr::null(), &mut keys), "key_encoder_new");
            let mut key_event = std::ptr::null_mut();
            ok(ghostty_key_event_new(std::ptr::null(), &mut key_event), "key_event_new");
            let mut mouse = std::ptr::null_mut();
            ok(ghostty_mouse_encoder_new(std::ptr::null(), &mut mouse), "mouse_encoder_new");
            let mut mouse_event = std::ptr::null_mut();
            ok(ghostty_mouse_event_new(std::ptr::null(), &mut mouse_event), "mouse_event_new");

            install_png_decoder();
            let mut shared = Box::new(Shared { state, size: GhosttySizeReportSize { rows: rows.max(1), columns: cols.max(1), cell_width: 0, cell_height: 0 }, held_since: None, held_last: Instant::now(), title_changed: false, replies: Vec::new(), clipboard_write: true, clipboard: [None, None] });
            let ud = &mut *shared as *mut Shared as *const c_void;
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_USERDATA, ud);
            let hold: GhosttyTerminalRenderHoldFn = Some(on_render_hold);
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_RENDER_HOLD, std::mem::transmute(hold));
            let title: GhosttyTerminalTitleChangedFn = Some(on_title);
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_TITLE_CHANGED, std::mem::transmute(title));
            let size: GhosttyTerminalSizeFn = Some(on_size);
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_SIZE, std::mem::transmute(size));
            let write: GhosttyTerminalWritePtyFn = Some(on_write_pty);
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_WRITE_PTY, std::mem::transmute(write));
            let clipboard: GhosttyTerminalClipboardWriteFn = Some(on_clipboard_write);
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE, std::mem::transmute::<GhosttyTerminalClipboardWriteFn, *const c_void>(clipboard));
            let max_clipboard: usize = MAX_CLIPBOARD_BYTES;
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE_MAX_BYTES, &max_clipboard as *const _ as *const c_void);
            // No read callback: programs can never read the local clipboard.
            let images: u64 = 128 << 20;
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT, &images as *const _ as *const c_void);

            ghostty_render_state_update(state, term);
            let mut colors = GhosttyRenderStateColors { size: std::mem::size_of::<GhosttyRenderStateColors>(), ..Default::default() };
            ghostty_render_state_get(state, GHOSTTY_RENDER_STATE_DATA_COLORS, &mut colors as *mut _ as *mut c_void);

            ok(ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, &SCROLLBACK_MAX_BYTES as *const _ as *const c_void), "scrollback_max_bytes");
            ok(ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES, &SCROLLBACK_MAX_LINES as *const _ as *const c_void), "scrollback_max_lines");

            let mut gesture = std::ptr::null_mut();
            ok(ghostty_selection_gesture_new(std::ptr::null(), &mut gesture), "selection_gesture_new");
            let ev = |t| {
                let mut e = std::ptr::null_mut();
                ok(ghostty_selection_gesture_event_new(std::ptr::null(), &mut e, t), "gesture_event_new");
                e
            };
            let (press, drag, release) = (
                ev(GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_PRESS),
                ev(GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_DRAG),
                ev(GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_RELEASE),
            );
            let mut vt = Vt {
                term,
                search: None,
                search_active: false,
                search_progress: SearchProgress::default(),
                search_spans: Vec::new(),
                search_focus: None,
                shared,
                rows_it,
                cells,
                keys,
                key_event,
                mouse,
                last_mouse_report: Vec::new(),
                mouse_event,
                cols,
                rows,
                theme: theme(),
                base_palette: colors.palette,
                gesture,
                press,
                drag,
                release,
                drawn: Default::default(),
                seen: HashMap::new(),
                seen_with: (0, 0),
                placements_cache: RefCell::new(None),
                win32: Default::default(),
                pictures: None,
                pictures_dirty: false,
                held: None,
                sync_tail: Vec::new(),
                option_as_alt: OptionAsAlt::default(),
            };
            vt.apply_theme();
            vt
        }
    }

    /// DOGR: the colors this screen state uses now, so a second screen state (the history reader) can be made to look
    /// the same.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Switches colors live (settings.json changed).
    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.theme = theme;
            self.apply_theme();
            // Rows carry the theme's own colors too (the selection's).
            self.seen.clear();
        }
    }

    fn apply_theme(&mut self) {
        let c = |rgb: Rgb| GhosttyColorRgb { r: rgb.0, g: rgb.1, b: rgb.2 };
        let t = &self.theme;
        let (fg, bg, cur) = (c(t.fg), c(t.bg), c(t.cursor));
        let mut palette = self.base_palette;
        for (i, rgb) in t.palette16.iter().enumerate() {
            palette[i] = c(*rgb);
        }
        unsafe {
            ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND, &fg as *const _ as *const c_void);
            ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND, &bg as *const _ as *const c_void);
            ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_COLOR_CURSOR, &cur as *const _ as *const c_void);
            ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_COLOR_PALETTE, &palette as *const _ as *const c_void);
        }
    }


    /// What the terminal wants to say back to the program since the last call.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.shared.replies)
    }

    /// Visible kitty graphics placements, bottom layer first.
    ///
    /// DOGR: while a synchronized-output hold is on these are the placements of the moment it began, like the text
    /// of `frame` (herdr-app#661: its `placements` reads the live storage and shows a redraw half done).
    // TEST:vt[pictures_hold_still_during_synchronized_output]
    pub fn placements(&self) -> Vec<Placement> {
        if let Some(held) = self.holding() {
            return held.placements.clone();
        }
        if let Some(placements) = self.placements_cache.borrow().as_ref() {
            return placements.clone();
        }
        let out = self.live_placements();
        *self.placements_cache.borrow_mut() = Some(out.clone());
        out
    }

    /// DOGR: the pictures of the hold that is on right now, if they were taken.
    fn holding(&self) -> Option<&HeldPictures> {
        let since = self.shared.held_since?;
        self.held.as_ref().filter(|held| held.since == since)
    }

    /// DOGR: the visible placements in libghostty's storage as it is this moment.
    fn live_placements(&self) -> Vec<Placement> {
        let mut out = Vec::new();
        unsafe {
            let mut g: GhosttyKittyGraphics = std::ptr::null_mut();
            if ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS, &mut g as *mut _ as *mut c_void) != GHOSTTY_SUCCESS || g.is_null() {
                return out;
            }
            let mut it: GhosttyKittyGraphicsPlacementIterator = std::ptr::null_mut();
            if ghostty_kitty_graphics_placement_iterator_new(std::ptr::null(), &mut it) != GHOSTTY_SUCCESS {
                return out;
            }
            let mut specs = Vec::new();
            if ghostty_kitty_graphics_get(g, GHOSTTY_KITTY_GRAPHICS_DATA_PLACEMENT_ITERATOR, &mut it as *mut _ as *mut c_void) == GHOSTTY_SUCCESS {
                while ghostty_kitty_graphics_placement_next(it) {
                    let (mut id, mut z, mut virt) = (0u32, 0i32, false);
                    ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_IMAGE_ID, &mut id as *mut _ as *mut c_void);
                    ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_Z, &mut z as *mut _ as *mut c_void);
                    ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_IS_VIRTUAL, &mut virt as *mut _ as *mut c_void);
                    let img = ghostty_kitty_graphics_image(g, id);
                    if virt {
                        let (mut placement_id, mut columns, mut rows) = (0u32, 0u32, 0u32);
                        ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_PLACEMENT_ID, &mut placement_id as *mut _ as *mut c_void);
                        ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_COLUMNS, &mut columns as *mut _ as *mut c_void);
                        ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_ROWS, &mut rows as *mut _ as *mut c_void);
                        specs.push(KittyVirtualPlacementSpec { image_id: id, placement_id, columns, rows });
                        continue;
                    }
                    if img.is_null() {
                        continue;
                    }
                    let mut info = GhosttyKittyGraphicsPlacementRenderInfo { size: std::mem::size_of::<GhosttyKittyGraphicsPlacementRenderInfo>(), ..Default::default() };
                    if ghostty_kitty_graphics_placement_render_info(it, img, self.term, &mut info) != GHOSTTY_SUCCESS || !info.viewport_visible {
                        continue;
                    }
                    let mut generation = 0u64;
                    ghostty_kitty_graphics_image_get(img, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_GENERATION, &mut generation as *mut _ as *mut c_void);
                    out.push(Placement {
                        image: id,
                        generation,
                        col: info.viewport_col,
                        row: info.viewport_row,
                        width: info.pixel_width,
                        height: info.pixel_height,
                        source: [info.source_x, info.source_y, info.source_width, info.source_height],
                        offset: [0, 0],
                        cell_pixels: None,
                        z,
                    });
                }
            }
            ghostty_kitty_graphics_placement_iterator_free(it);
            out.extend(self.kitty_virtual_image_placements(g, &specs));
        }
        out.sort_by_key(|p| p.z);
        out
    }

    fn kitty_virtual_image_placements(&self, graphics: GhosttyKittyGraphics, specs: &[KittyVirtualPlacementSpec]) -> Vec<Placement> {
        if specs.is_empty() {
            return Vec::new();
        }
        let (mut width, mut height) = (0u32, 0u32);
        unsafe {
            ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_WIDTH_PX, &mut width as *mut _ as *mut c_void);
            ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_HEIGHT_PX, &mut height as *mut _ as *mut c_void);
        }
        let cell_width = (width / u32::from(self.cols.max(1))).max(1);
        let cell_height = (height / u32::from(self.rows.max(1))).max(1);
        let mut runs = Vec::new();
        for y in 0..self.rows {
            let Some(first) = self.grid_ref(GHOSTTY_POINT_TAG_VIEWPORT, 0, u32::from(y)) else { continue };
            let mut row = GhosttyRow::default();
            let mut placeholders = false;
            unsafe {
                ghostty_grid_ref_row(&first, &mut row);
                ghostty_row_get(row, GHOSTTY_ROW_DATA_KITTY_VIRTUAL_PLACEHOLDER, &mut placeholders as *mut _ as *mut c_void);
            }
            if !placeholders {
                continue;
            }
            let mut current: Option<KittyVirtualRun> = None;
            for x in 0..self.cols {
                let cell = self.grid_ref(GHOSTTY_POINT_TAG_VIEWPORT, x, u32::from(y))
                    .and_then(|grid_ref| kitty_virtual_cell(x, y, &grid_ref));
                match cell {
                    Some(cell) => {
                        if let Some(run) = current.as_mut() {
                            if run.append(cell) {
                                continue;
                            }
                            runs.push(*run);
                        }
                        current = Some(KittyVirtualRun::from_cell(cell));
                    }
                    None => {
                        if let Some(run) = current.take() {
                            runs.push(run);
                        }
                    }
                }
            }
            if let Some(run) = current {
                runs.push(run);
            }
        }
        let mut placements = Vec::new();
        for run in runs {
            let id = run.image_id();
            let Some(spec) = specs.iter().find(|spec| spec.image_id == id
                && (run.placement_id == 0 || spec.placement_id == run.placement_id)) else { continue };
            let image = unsafe { ghostty_kitty_graphics_image(graphics, id) };
            if image.is_null() {
                continue;
            }
            let (mut image_width, mut image_height, mut generation) = (0u32, 0u32, 0u64);
            unsafe {
                ghostty_kitty_graphics_image_get(image, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_WIDTH, &mut image_width as *mut _ as *mut c_void);
                ghostty_kitty_graphics_image_get(image, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_HEIGHT, &mut image_height as *mut _ as *mut c_void);
                ghostty_kitty_graphics_image_get(image, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_GENERATION, &mut generation as *mut _ as *mut c_void);
            }
            let Some(placement) = kitty_virtual_placement_geometry(run, *spec, image_width, image_height, cell_width, cell_height, generation) else { continue };

            // Extend the slice ending right above with the same source columns: one
            // sprite per image, as sprites meeting at a row edge show seams.
            let bottom = |p: &Placement| i64::from(p.row) * i64::from(cell_height) + i64::from(p.offset[1]) + i64::from(p.height);
            let top = i64::from(placement.row) * i64::from(cell_height) + i64::from(placement.offset[1]);
            let above = placements.iter_mut().find(|p: &&mut Placement| (p.image, p.generation, p.col, p.width, p.offset[0], p.cell_pixels)
                    == (placement.image, placement.generation, placement.col, placement.width, placement.offset[0], placement.cell_pixels)
                && (p.source[0], p.source[2], p.source[1] + p.source[3]) == (placement.source[0], placement.source[2], placement.source[1])
                && bottom(p) == top);
            match above {
                Some(p) => {
                    p.height += placement.height;
                    p.source[3] += placement.source[3];
                }
                None => placements.push(placement),
            }
        }
        placements
    }

    /// An image's pixels as BGRA (what GPUI uploads), cropped to `source`.
    pub fn image_bgra(&self, id: u32, source: [u32; 4]) -> Option<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut g: GhosttyKittyGraphics = std::ptr::null_mut();
            ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS, &mut g as *mut _ as *mut c_void);
            let img = (!g.is_null()).then(|| ghostty_kitty_graphics_image(g, id)).filter(|i| !i.is_null())?;
            let (mut w, mut h, mut fmt) = (0u32, 0u32, GHOSTTY_KITTY_IMAGE_FORMAT_RGBA);
            let mut pixels = GhosttyString { ptr: std::ptr::null(), len: 0 };
            ghostty_kitty_graphics_image_get(img, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_WIDTH, &mut w as *mut _ as *mut c_void);
            ghostty_kitty_graphics_image_get(img, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_HEIGHT, &mut h as *mut _ as *mut c_void);
            ghostty_kitty_graphics_image_get(img, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_FORMAT, &mut fmt as *mut _ as *mut c_void);
            // DOGR: libghostty-vt 1.0.2 returns the decoded pixels in one call (NO_VALUE while the image is still arriving).
            if ghostty_kitty_graphics_image_get(img, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_PIXELS, &mut pixels as *mut _ as *mut c_void) != GHOSTTY_SUCCESS || pixels.ptr.is_null() {
                return None;
            }
            let px = std::slice::from_raw_parts(pixels.ptr, pixels.len);
            let bpp = match fmt {
                GHOSTTY_KITTY_IMAGE_FORMAT_RGB => 3,
                GHOSTTY_KITTY_IMAGE_FORMAT_GRAY_ALPHA => 2,
                GHOSTTY_KITTY_IMAGE_FORMAT_GRAY => 1,
                _ => 4,
            };
            let [sx, sy, sw, sh] = source;
            let (sw, sh) = (sw.min(w.saturating_sub(sx)), sh.min(h.saturating_sub(sy)));
            if sw == 0 || sh == 0 {
                return None;
            }
            let mut out = Vec::with_capacity((sw * sh * 4) as usize);
            for y in sy..sy + sh {
                for x in sx..sx + sw {
                    let i = ((y * w + x) as usize) * bpp;
                    let p = px.get(i..i + bpp)?;
                    let (r, g, b, a) = match bpp {
                        4 => (p[0], p[1], p[2], p[3]),
                        3 => (p[0], p[1], p[2], 255),
                        2 => (p[0], p[0], p[0], p[1]),
                        _ => (p[0], p[0], p[0], 255),
                    };
                    out.extend_from_slice(&[b, g, r, a]);
                }
            }
            Some((sw, sh, out))
        }
    }

    /// Feeds one mouse step of a selection gesture (cell + pixel position in the grid).
    /// Applies the resulting selection; a plain click clears it.
    pub fn select(&mut self, step: Select, col: u16, row: u16, x: f32, y: f32, cell_w: f32, height: f32) {
        unsafe {
            let mut r = GhosttyGridRef::default();
            let mut p = GhosttyPoint { tag: GHOSTTY_POINT_TAG_VIEWPORT, ..Default::default() };
            p.value.coordinate = GhosttyPointCoordinate { x: col.min(self.cols.saturating_sub(1)), y: row.min(self.rows.saturating_sub(1)) as u32 };
            if ghostty_terminal_grid_ref(self.term, p, &mut r) != GHOSTTY_SUCCESS {
                return;
            }
            // Ghostty takes the cell width as a whole number: at zoom a cell is
            // 9.75 px, and 9 put "the middle of a cell" in the wrong place, so
            // the highlight jumped between cells while dragging. Positions and
            // geometry go in 1/64 px, where the width stays exact.
            let pos = GhosttySurfacePosition { x: (x * SUBPIXEL) as f64, y: (y * SUBPIXEL) as f64 };
            let e = match step {
                Select::Press => self.press,
                Select::Drag => self.drag,
                Select::Release => self.release,
            };
            ghostty_selection_gesture_event_set(e, GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF, &r as *const _ as *const c_void);
            ghostty_selection_gesture_event_set(e, GHOSTTY_SELECTION_GESTURE_EVENT_OPT_POSITION, &pos as *const _ as *const c_void);
            match step {
                Select::Press => {
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
                    ghostty_selection_gesture_event_set(e, GHOSTTY_SELECTION_GESTURE_EVENT_OPT_TIME_NS, &now as *const _ as *const c_void);
                    // GPUI doesn't expose the platform's double-click interval.
                    let interval = 500_000_000u64;
                    let distance = f64::from(4.0 * SUBPIXEL);
                    ghostty_selection_gesture_event_set(e, GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_INTERVAL_NS, &interval as *const _ as *const c_void);
                    ghostty_selection_gesture_event_set(e, GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_DISTANCE, &distance as *const _ as *const c_void);
                }
                Select::Drag => {
                    let g = GhosttySelectionGestureGeometry {
                        columns: self.cols as u32,
                        cell_width: (cell_w.max(1.0) * SUBPIXEL).round() as u32,
                        padding_left: 0,
                        screen_height: (height.max(1.0) * SUBPIXEL).round() as u32,
                    };
                    ghostty_selection_gesture_event_set(e, GHOSTTY_SELECTION_GESTURE_EVENT_OPT_GEOMETRY, &g as *const _ as *const c_void);
                }
                Select::Release => {}
            }
            let mut sel = GhosttySelection::default();
            match ghostty_selection_gesture_event(self.gesture, self.term, e, &mut sel) {
                GHOSTTY_SUCCESS => {
                    ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, &sel as *const _ as *const c_void);
                }
                _ if matches!(step, Select::Press) => {
                    ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, std::ptr::null());
                }
                _ => {}
            }
        }
    }

    pub(crate) fn cursor_position(&self) -> CellPosition {
        let (mut col, mut row) = (0u16, 0u16);
        unsafe {
            ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_CURSOR_X, &mut col as *mut _ as *mut c_void);
            ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_CURSOR_Y, &mut row as *mut _ as *mut c_void);
        }
        let reference = self.grid_ref(GHOSTTY_POINT_TAG_ACTIVE, col, row as u32).expect("cursor is in the active screen");
        self.cell_position(&reference).expect("cursor is in the screen")
    }

    fn cell_position(&self, reference: &GhosttyGridRef) -> Option<CellPosition> {
        let mut point = GhosttyPointCoordinate::default();
        (unsafe { ghostty_terminal_point_from_grid_ref(self.term, reference, GHOSTTY_POINT_TAG_SCREEN, &mut point) } == GHOSTTY_SUCCESS)
            .then_some(CellPosition { row: point.y, col: point.x })
    }

    fn selection(&self) -> Option<GhosttySelection> {
        let mut selection = GhosttySelection::default();
        (unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_SELECTION, &mut selection as *mut _ as *mut c_void) } == GHOSTTY_SUCCESS)
            .then_some(selection)
    }

    pub fn selection_positions(&self) -> Option<SelectionPositions> {
        let selection = self.selection()?;
        Some(SelectionPositions { start: self.cell_position(&selection.start)?, end: self.cell_position(&selection.end)? })
    }

    pub fn select_at(&mut self, at: Option<CellPosition>, mode: &str) -> Result<(), String> {
        if !matches!(mode, "cell" | "word" | "line") {
            return Err("terminal.select mode is cell, word or line".into());
        }
        let at = at.unwrap_or_else(|| self.cursor_position());
        let reference = self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, at.col, at.row).ok_or("terminal.select at is outside the screen and history")?;
        let mut selection = GhosttySelection {
            start: reference, end: reference, ..Default::default()
        };
        let result = unsafe {
            match mode {
                "word" => {
                    let options = GhosttyTerminalSelectWordOptions { size: std::mem::size_of::<GhosttyTerminalSelectWordOptions>(), ref_: reference, ..Default::default() };
                    ghostty_terminal_select_word(self.term, &options, &mut selection)
                }
                "line" => {
                    // DOGR: libghostty-vt 1.1.0 made the mouse's triple-click select the whole row, blanks included, but
                    // this C call still trims blanks at both ends (an empty list does not turn that off, and a null one
                    // means the defaults), so a keyboard or `terminal.select` line ends at its last character. The text
                    // is the same; only the highlight is shorter.
                    // TEST:vt::tests[keyboard_selection_matches_mouse_words_lines_and_highlights]
                    let options = GhosttyTerminalSelectLineOptions { size: std::mem::size_of::<GhosttyTerminalSelectLineOptions>(), ref_: reference, semantic_prompt_boundary: true, ..Default::default() };
                    ghostty_terminal_select_line(self.term, &options, &mut selection)
                }
                _ => GHOSTTY_SUCCESS,
            }
        };
        if result == GHOSTTY_NO_VALUE {
            self.clear_selection();
            return Ok(());
        }
        if result != GHOSTTY_SUCCESS {
            return Err("terminal.select could not select that cell".into());
        }
        unsafe { ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, &selection as *const _ as *const c_void); }
        Ok(())
    }

    /// DOGR: selects from one cell to another (both in screen coordinates, `start` not after `end`), without a mouse
    /// gesture. The history reader uses it to bring back a selection that was made on an earlier window of the stored
    /// history, after that window was replaced by a new reader.
    ///
    /// # Parameters
    /// - `range`: the first and the last selected cell, or `None` to clear the selection.
    ///
    /// # Returns
    /// `true` when the range was selected; `false` when it was cleared or when one of its cells is not on this screen.
    // TEST:vt::tests[a_range_can_be_selected_without_a_gesture]
    pub fn select_range(&mut self, range: Option<(CellPosition, CellPosition)>) -> bool {
        let Some((start, end)) = range else {
            self.clear_selection();
            return false;
        };
        let (Some(first), Some(last)) = (self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, start.col, start.row), self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, end.col, end.row)) else {
            self.clear_selection();
            return false;
        };
        let selection = GhosttySelection { start: first, end: last, ..Default::default() };
        unsafe { ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, &selection as *const _ as *const c_void); }
        true
    }

    pub fn adjust_selection(&mut self, direction: &str) -> Result<(), String> {
        let adjustment = match direction {
            "left" => GHOSTTY_SELECTION_ADJUST_LEFT,
            "right" => GHOSTTY_SELECTION_ADJUST_RIGHT,
            "up" => GHOSTTY_SELECTION_ADJUST_UP,
            "down" => GHOSTTY_SELECTION_ADJUST_DOWN,
            "page_up" => GHOSTTY_SELECTION_ADJUST_PAGE_UP,
            "page_down" => GHOSTTY_SELECTION_ADJUST_PAGE_DOWN,
            "home" => GHOSTTY_SELECTION_ADJUST_HOME,
            "end" => GHOSTTY_SELECTION_ADJUST_END,
            "line_start" => GHOSTTY_SELECTION_ADJUST_BEGINNING_OF_LINE,
            "line_end" => GHOSTTY_SELECTION_ADJUST_END_OF_LINE,
            _ => return Err("terminal.adjust_selection direction is left, right, up, down, page_up, page_down, home, end, line_start or line_end".into()),
        };
        let mut selection = self.selection().ok_or("terminal.adjust_selection needs a selection")?;
        if unsafe { ghostty_terminal_selection_adjust(self.term, &mut selection, adjustment) } != GHOSTTY_SUCCESS {
            return Err("terminal.adjust_selection could not move the selection".into());
        }
        // Convert before installing the snapshot: any mutating call invalidates its refs.
        let end = self.cell_position(&selection.end).ok_or("selection end is outside the screen")?;
        unsafe { ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, &selection as *const _ as *const c_void); }
        let scrollbar = self.scrollbar();
        let row = u64::from(end.row);
        if row < scrollbar.offset {
            self.scroll_to_row(row as usize);
        } else if row >= scrollbar.offset.saturating_add(scrollbar.len) {
            self.scroll_to_row(row.saturating_sub(scrollbar.len.saturating_sub(1)) as usize);
        }
        Ok(())
    }

    /// Select the active screen and its history without formatting or copying text.
    pub fn select_all(&mut self) {
        let mut selection = GhosttySelection::default();
        unsafe {
            if ghostty_terminal_select_all(self.term, &mut selection) == GHOSTTY_SUCCESS {
                ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, &selection as *const _ as *const c_void);
            } else {
                self.clear_selection();
            }
        }
    }

    /// The selected text, if anything is selected.
    pub fn selection_text(&self) -> Option<String> {
        unsafe {
            // DOGR: libghostty-vt 1.0.2 has no one-shot selection call; a formatter object formats the selection.
            let mut selection = GhosttySelection::default();
            if ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_SELECTION, &mut selection as *mut _ as *mut c_void) != GHOSTTY_SUCCESS {
                return None;
            }
            let mut formatter: GhosttyFormatter = std::ptr::null_mut();
            if ghostty_formatter_terminal_new(std::ptr::null(), &mut formatter, self.term) != GHOSTTY_SUCCESS {
                return None;
            }
            let emit: GhosttyFormatterFormat = GHOSTTY_FORMATTER_FORMAT_PLAIN;
            let yes = true;
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_EMIT, &emit as *const _ as *const c_void);
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_UNWRAP, &yes as *const _ as *const c_void);
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_TRIM, &yes as *const _ as *const c_void);
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_SELECTION, &selection as *const _ as *const c_void);
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0usize;
            let result = ghostty_formatter_format_alloc(formatter, std::ptr::null(), &mut ptr, &mut len);
            ghostty_formatter_free(formatter);
            if result != GHOSTTY_SUCCESS {
                return None;
            }
            if ptr.is_null() {
                return None;
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned();
            ghostty_free(std::ptr::null(), ptr, len);
            (!text.is_empty()).then_some(text)
        }
    }

    fn grid_ref(&self, tag: GhosttyPointTag, x: u16, y: u32) -> Option<GhosttyGridRef> {
        let mut r = GhosttyGridRef::default();
        let mut p = GhosttyPoint { tag, ..Default::default() };
        p.value.coordinate = GhosttyPointCoordinate { x, y };
        (unsafe { ghostty_terminal_grid_ref(self.term, p, &mut r) } == GHOSTTY_SUCCESS).then_some(r)
    }

    /// DOGR: the address a program gave a viewport cell (OSC 8), without a look at the text.
    ///
    /// # Parameters
    /// - `col`, `row`: the cell, counted from the top left of what is on show.
    // TEST:vt::tests[a_marked_cell_names_its_address]
    pub fn marked_link(&self, col: u16, row: u16) -> Option<String> {
        hyperlink_uri(&self.grid_ref(GHOSTTY_POINT_TAG_VIEWPORT, col, u32::from(row))?)
    }

    /// DOGR: the text of rows without the blanks at their ends.
    ///
    /// # Parameters
    /// - `all`: every row from the top of the scroll-back; otherwise only the ones on show.
    // TEST:vt::tests[the_rows_on_show_and_all_rows_are_read]
    pub fn rows_of_text(&self, all: bool) -> Vec<String> {
        let bar = self.scrollbar();
        let rows = if all { 0..bar.total } else { bar.offset..bar.offset + bar.len };
        rows.map(|row| self.row_text(row as u32).unwrap_or_default()).collect()
    }

    /// The link at a viewport cell: a link the program marked (OSC 8), or a
    /// URL or path in the text. Follows lines the terminal wrapped, also into
    /// rows scrolled out of view. Then tries the lines around joined, their
    /// indentation dropped: programs like Claude Code break long paths onto
    /// new lines themselves. `find` is told when its text holds lines joined; a
    /// link found there wins when it's longer. A matched unresolved path is
    /// considered only after those normal link and peek decisions.
    pub fn link_at(&self, col: u16, row: u16, mut find: impl FnMut(&str, usize, LinkScan) -> Option<std::ops::Range<usize>>) -> Option<LinkHit> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        // Screen rows count from the top of the scrollback; the viewport starts at `top`.
        let top = unsafe {
            let r = self.grid_ref(GHOSTTY_POINT_TAG_VIEWPORT, 0, 0)?;
            let mut p = GhosttyPointCoordinate::default();
            if ghostty_terminal_point_from_grid_ref(self.term, &r, GHOSTTY_POINT_TAG_SCREEN, &mut p) != GHOSTTY_SUCCESS {
                return None;
            }
            p.y
        };
        let hovered = top + row as u32;
        // A URL longer than this many rows isn't one worth finding.
        const REACH: u32 = 32;
        let mut first = hovered;
        while first > 0 && hovered - first < REACH && self.wraps(first - 1) {
            first -= 1;
        }
        let mut last = hovered;
        while last - hovered < REACH && self.wraps(last) && self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, last + 1).is_some() {
            last += 1;
        }
        let mut rows: Vec<Row> = (first..=last).map_while(|y| self.link_row(y)).collect();
        let (text, spots) = link_text(&rows);
        let at = spots.iter().position(|s| s.y == hovered && s.x <= col && col < s.x + s.width)?;
        let hit = self.link_in(&text, &spots, top, at, &mut find, LinkScan::Plain);
        if spots[at].uri.is_some() {
            return hit;
        }

        // Lines a program broke itself, joined: only across rows that reach
        // the right edge, and only where the hovered word runs into one.
        const BROKEN: u32 = 4;
        let word = word_range(&text, spots[at].byte);
        let mut above = Vec::new();
        if text[..word.start].trim().is_empty() {
            for y in (first.saturating_sub(BROKEN)..first).rev() {
                match self.link_row(y) {
                    Some(row) if row.full(self.cols) => above.push(row),
                    _ => break,
                }
            }
        }
        let mut below = Vec::new();
        if text[word.end..].trim().is_empty() && rows.last().is_some_and(|row| row.full(self.cols)) {
            for y in last + 1..=last + BROKEN {
                let Some(row) = self.link_row(y) else { break };
                let full = row.full(self.cols);
                below.push(row);
                if !full {
                    break;
                }
            }
        }
        let (group, up_most, down_most) = (rows.len(), above.len(), below.len());
        rows.splice(0..0, above.into_iter().rev());
        rows.extend(below);
        // Fewest rows first; the longest link wins, so a break next to a
        // slash doesn't stop at the folder before it. A join that leaves the
        // hovered word as it was can't find anything new.
        let mut tried = vec![text[word].to_owned()];
        let mut best: Option<(LinkHit, String, Vec<Spot>, usize)> = None;
        // Whether `find` last saw the link we'd return: it may keep what it saw.
        let mut fresh = true;
        for joined in 1..=up_most + down_most {
            for up in joined.saturating_sub(down_most)..=joined.min(up_most) {
                let start = up_most - up;
                let (text, spots) = link_text(&rows[start..start + group + joined]);
                let Some(at) = spots.iter().position(|s| s.y == hovered && s.x <= col && col < s.x + s.width) else { continue };
                let word = &text[word_range(&text, spots[at].byte)];
                if tried.iter().any(|t| t == word) {
                    continue;
                }
                tried.push(word.to_owned());
                let Some(found) = self.link_in(&text, &spots, top, at, &mut find, LinkScan::Joined) else { continue };
                let longest = best.as_ref().map(|b| &b.0).or(hit.as_ref()).map_or(0, |h| h.target.len());
                fresh = found.target.len() > longest;
                if fresh {
                    best = Some((found, text, spots, at));
                }
            }
        }
        match best {
            Some((found, ..)) if fresh => Some(found),
            Some((_, text, spots, at)) => self.link_in(&text, &spots, top, at, &mut find, LinkScan::Joined),
            None if fresh => hit,
            None => self.link_in(&text, &spots, top, at, &mut find, LinkScan::Plain),
        }.or_else(|| self.link_in(&text, &spots, top, at, &mut find, LinkScan::Unresolved))
    }

    /// Whether the terminal wrapped screen row `y` onto the next.
    fn wraps(&self, y: u32) -> bool {
        unsafe {
            let Some(r) = self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, y) else { return false };
            let mut line: GhosttyRow = Default::default();
            let mut wrap = false;
            ghostty_grid_ref_row(&r, &mut line) == GHOSTTY_SUCCESS
                && ghostty_row_get(line, GHOSTTY_ROW_DATA_WRAP, &mut wrap as *mut _ as *mut c_void) == GHOSTTY_SUCCESS
                && wrap
        }
    }

    /// The text of screen row `y` and where each character shows.
    fn link_row(&self, y: u32) -> Option<Row> {
        let mut r = self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, y)?;
        let mut text = String::new();
        let mut spots: Vec<Spot> = Vec::new();
        for x in 0..self.cols {
            r.x = x;
            let (wide, linked) = unsafe {
                let mut cell: GhosttyCell = Default::default();
                ghostty_grid_ref_cell(&r, &mut cell);
                let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
                ghostty_cell_get(cell, GHOSTTY_CELL_DATA_WIDE, &mut wide as *mut _ as *mut c_void);
                let mut linked = false;
                ghostty_cell_get(cell, GHOSTTY_CELL_DATA_HAS_HYPERLINK, &mut linked as *mut _ as *mut c_void);
                (wide, linked)
            };
            if wide == GHOSTTY_CELL_WIDE_SPACER_TAIL || wide == GHOSTTY_CELL_WIDE_SPACER_HEAD {
                continue;
            }
            let byte = text.len();
            let mut cps = [0u32; 16];
            let mut len = 0usize;
            unsafe { ghostty_grid_ref_graphemes(&r, cps.as_mut_ptr(), cps.len(), &mut len) };
            text.extend(cps[..len.min(cps.len())].iter().filter_map(|c| char::from_u32(*c)));
            if text.len() == byte {
                text.push(' ');
            }
            let uri = linked.then(|| hyperlink_uri(&r)).flatten();
            let width = if wide == GHOSTTY_CELL_WIDE_WIDE { 2 } else { 1 };
            spots.push(Spot { y, x, width, byte, uri });
        }
        Some(Row { text, spots, wraps: self.wraps(y) })
    }

    /// The link `find` sees in `text` at spot `at`.
    fn link_in(&self, text: &str, spots: &[Spot], top: u32, at: usize, find: &mut impl FnMut(&str, usize, LinkScan) -> Option<std::ops::Range<usize>>, scan: LinkScan) -> Option<LinkHit> {
        let (target, chosen): (String, Vec<&Spot>) = match spots[at].uri.clone() {
            Some(uri) => {
                let same = |s: &&Spot| s.uri.as_deref() == Some(uri.as_str());
                let start = spots[..at].iter().rposition(|s| !same(&s)).map_or(0, |i| i + 1);
                let end = spots[at..].iter().position(|s| !same(&s)).map_or(spots.len(), |i| at + i);
                (uri, spots[start..end].iter().collect())
            }
            None => {
                let range = find(text, spots[at].byte, scan)?;
                (text[range.clone()].to_owned(), spots.iter().filter(|s| range.contains(&s.byte)).collect())
            }
        };
        let mut spans = Spans::new();
        for s in chosen {
            let Some(vy) = s.y.checked_sub(top).filter(|vy| *vy < self.rows as u32) else { continue };
            let end = s.x + s.width - 1;
            match spans.last_mut() {
                Some(last) if last.0 == vy as u16 => last.2 = end,
                _ => spans.push((vy as u16, s.x, end)),
            }
        }
        Some(LinkHit { target, spans })
    }

    pub fn clear_selection(&mut self) {
        unsafe { ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, std::ptr::null()) };
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.placements_cache.get_mut().take();
        self.win32.watch(bytes);
        let alternate = self.pictures.is_some() && self.alt_screen();
        self.pictures_dirty |= self.pictures.is_some();
        if let Some(store) = self.pictures.as_mut() {
            store.set_screen(alternate);
        }
        // DOGR: the write is cut where a synchronized-output hold begins, so the pictures can be noted as they are
        // at that moment, the way libghostty notes the text (see `HeldPictures`). The store's filter is run on each
        // piece, not on the whole write, so that its deletions after the cut are not already done when the pictures
        // are noted.
        let mut from = 0;
        for end in self.sync_starts(bytes) {
            self.feed_piece(&bytes[from..end]);
            from = end;
            self.hold_pictures();
        }
        self.feed_piece(&bytes[from..]);
        self.hold_pictures();
        self.feed_search();
    }

    /// DOGR: hands a piece of output to libghostty. Big kitty pictures are stored on disk and replaced by a stand-in
    /// (see `pictures`); other bytes pass as they are.
    fn feed_piece(&mut self, bytes: &[u8]) {
        let filtered;
        let bytes = match self.pictures.as_mut() {
            Some(store) => {
                let mut out = Vec::with_capacity(bytes.len());
                store.feed(bytes, &mut out);
                filtered = out;
                &filtered[..]
            }
            None => bytes,
        };
        unsafe { ghostty_terminal_vt_write(self.term, bytes.as_ptr(), bytes.len()) };
        // DOGR: writing inside a hold keeps it alive (see `MAX_HOLD`).
        if self.shared.held_since.is_some() {
            self.shared.held_last = Instant::now();
        }
    }

    /// DOGR: where in `bytes` a `CSI ? ... 2026 ... h` (synchronized output on, alone or among other modes) ends.
    /// A sequence cut by the end of one write is finished by the next: the unfinished end is kept in `sync_tail`.
    /// A match inside some other string would only note the pictures too early, which does no harm because they are
    /// used only while libghostty says a hold is on.
    ///
    /// # Parameters
    /// - `bytes`: the output being written.
    ///
    /// # Returns
    /// The offsets into `bytes` just after each such sequence.
    // TEST:vt[a_hold_that_starts_across_two_writes_or_with_other_modes_still_holds_the_pictures]
    fn sync_starts(&mut self, bytes: &[u8]) -> Vec<usize> {
        /// A sequence that is still not finished after this many bytes is not one of ours.
        const LONGEST: usize = 32;
        let carried = self.sync_tail.len();
        let mut joined = std::mem::take(&mut self.sync_tail);
        joined.extend_from_slice(bytes);
        let mut ends = Vec::new();
        let mut i = 0;
        let mut keep_from = joined.len();
        while i < joined.len() {
            if joined[i] != 0x1b {
                i += 1;
                continue;
            }
            // `ESC`, `ESC [` or `ESC [ ?` at the very end might be the start of one: keep it.
            let rest = &joined[i..];
            if rest.len() < 3 {
                if b"\x1b[?".starts_with(rest) {
                    keep_from = i;
                }
                break;
            }
            if &rest[..3] != b"\x1b[?" {
                i += 1;
                continue;
            }
            let params = rest[3..].iter().take_while(|b| b.is_ascii_digit() || **b == b';').count();
            match rest.get(3 + params) {
                None => {
                    keep_from = i;
                    break;
                }
                Some(b'h') => {
                    if rest[3..3 + params].split(|b| *b == b';').any(|mode| mode == b"2026") {
                        ends.push((i + 3 + params + 1).saturating_sub(carried));
                    }
                    i += 3 + params + 1;
                }
                Some(_) => i += 3 + params,
            }
        }
        if keep_from < joined.len() && joined.len() - keep_from <= LONGEST {
            self.sync_tail = joined[keep_from..].to_vec();
        }
        ends
    }

    /// DOGR: keeps the pictures the way the text is kept. While libghostty holds the text for a synchronized redraw, the
    /// placements (and the stored originals behind them) of that moment are noted; when the hold is over they are let go.
    // TEST:vt[pictures_hold_still_during_synchronized_output]
    fn hold_pictures(&mut self) {
        let Some(since) = self.shared.held_since else {
            self.held = None;
            return;
        };
        if self.held.as_ref().is_some_and(|held| held.since == since) {
            return;
        }
        let placements = self.live_placements();
        let pictures = match self.pictures.as_ref() {
            Some(store) => placements.iter().filter_map(|p| store.picture(p.image).map(|picture| (p.image, picture))).collect(),
            None => HashMap::new(),
        };
        self.held = Some(HeldPictures { since, placements, pictures });
    }

    /// DOGR: keeps the big kitty pictures this terminal receives on disk and gives libghostty a blank stand-in of each.
    ///
    /// # Parameters
    /// - `options`: the folder for the originals and the limits.
    ///
    /// # Returns
    /// Whether the store is on (it is not when its folder cannot be made).
    // TEST:pictures::tests[a_big_picture_costs_libghostty_only_its_stand_in]
    pub fn keep_pictures(&mut self, options: crate::pictures::Options) -> bool {
        let Some(mut store) = crate::pictures::Pictures::new(options) else { return false };
        store.set_cell(self.shared.size.cell_width, self.shared.size.cell_height);
        self.pictures = Some(Box::new(store));
        true
    }

    /// DOGR: the stored original behind image id `id` (a placement's `image`), if the picture was kept on disk.
    ///
    /// # Parameters
    /// - `id`: the image id of a placement.
    ///
    /// # Returns
    /// The stored picture and its latest placement, or `None` when libghostty holds the real picture itself.
    pub fn picture(&self, id: u32) -> Option<crate::pictures::Picture> {
        // While the text is held the pictures are those of the frame being shown, even if the program has deleted them since.
        if let Some(held) = self.holding() {
            return held.pictures.get(&id).cloned();
        }
        self.pictures.as_ref()?.picture(id)
    }

    /// DOGR: the picture store of this terminal, if it keeps pictures (the tests look at what it holds).
    // TEST:pictures::tests[the_same_picture_sent_again_is_stored_once]
    pub fn pictures(&self) -> Option<&crate::pictures::Pictures> {
        self.pictures.as_deref()
    }

    /// DOGR: drops the stored pictures this terminal can no longer show (see `Pictures::sweep`). The terminal view
    /// calls it before it draws; it does nothing unless bytes or a resize came in since the last call.
    ///
    /// # Returns
    /// How many stored pictures were dropped.
    // TEST:pictures::tests[a_picture_nobody_can_scroll_back_to_is_dropped, a_picture_that_waits_for_its_placement_is_kept]
    pub fn sweep_pictures(&mut self) -> usize {
        // A redraw inside a hold clears the screen before it draws it again: wait for the end to judge what is gone.
        if self.shared.held_since.is_some() || !std::mem::take(&mut self.pictures_dirty) {
            return 0;
        }
        let Some(mut store) = self.pictures.take() else {
            return 0;
        };
        let mut dropped = 0;
        if !store.is_idle() {
            let alternate = self.alt_screen();
            let mut graphics: GhosttyKittyGraphics = std::ptr::null_mut();
            let have = unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS, &mut graphics as *mut _ as *mut c_void) } == GHOSTTY_SUCCESS && !graphics.is_null();
            let live = if have { self.live_image_ids(graphics) } else { HashSet::new() };
            // Without the storage handle nothing is known: ask for nothing to be dropped by claiming everything exists.
            let exists = |id: u32| !have || unsafe { !ghostty_kitty_graphics_image(graphics, id).is_null() };
            dropped = store.sweep(alternate, &live, &exists);
        }
        self.pictures = Some(store);
        dropped
    }

    /// DOGR: the image ids that have a placement in rows the screen still has, scrollback included. A placement whose
    /// rows were pruned from the scrollback or erased has no rectangle any more; a virtual placement (Unicode
    /// placeholders) is counted as live because the cells that show it cannot be told apart from here.
    fn live_image_ids(&self, graphics: GhosttyKittyGraphics) -> HashSet<u32> {
        let mut live = HashSet::new();
        unsafe {
            let mut it: GhosttyKittyGraphicsPlacementIterator = std::ptr::null_mut();
            if ghostty_kitty_graphics_placement_iterator_new(std::ptr::null(), &mut it) != GHOSTTY_SUCCESS {
                return live;
            }
            if ghostty_kitty_graphics_get(graphics, GHOSTTY_KITTY_GRAPHICS_DATA_PLACEMENT_ITERATOR, &mut it as *mut _ as *mut c_void) == GHOSTTY_SUCCESS {
                while ghostty_kitty_graphics_placement_next(it) {
                    let (mut id, mut virt) = (0u32, false);
                    ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_IMAGE_ID, &mut id as *mut _ as *mut c_void);
                    ghostty_kitty_graphics_placement_get(it, GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_IS_VIRTUAL, &mut virt as *mut _ as *mut c_void);
                    if virt {
                        live.insert(id);
                        continue;
                    }
                    let img = ghostty_kitty_graphics_image(graphics, id);
                    if img.is_null() {
                        continue;
                    }
                    let mut rect = GhosttySelection::default();
                    if ghostty_kitty_graphics_placement_rect(it, img, self.term, &mut rect) == GHOSTTY_SUCCESS {
                        live.insert(id);
                    }
                }
            }
            ghostty_kitty_graphics_placement_iterator_free(it);
        }
        live
    }

    pub fn allow_clipboard_write(&mut self, allow: bool) {
        self.shared.clipboard_write = allow;
    }

    pub fn take_clipboard(&mut self) -> [Option<String>; 2] {
        std::mem::take(&mut self.shared.clipboard)
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_w: u32, cell_h: u32) {
        if cols == 0 || rows == 0 {
            return;
        }
        self.placements_cache.get_mut().take();
        self.cols = cols;
        self.rows = rows;
        self.shared.size = GhosttySizeReportSize { rows, columns: cols, cell_width: cell_w.max(1), cell_height: cell_h.max(1) };
        // DOGR: the picture store lays placements out in cells of this size (and a reflow may drop placements).
        if let Some(store) = self.pictures.as_mut() {
            store.set_cell(cell_w.max(1), cell_h.max(1));
            self.pictures_dirty = true;
        }
        unsafe { ghostty_terminal_resize(self.term, cols, rows, cell_w.max(1), cell_h.max(1)) };
        self.feed_search();
    }

    pub fn take_title(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.shared.title_changed) {
            return None;
        }
        let mut s = GhosttyString::default();
        unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_TITLE, &mut s as *mut _ as *mut c_void) };
        if s.ptr.is_null() {
            return Some(String::new());
        }
        let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    pub fn kitty_keyboard_flags(&self) -> u8 {
        let mut flags = 0u8;
        unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_KITTY_KEYBOARD_FLAGS, &mut flags as *mut _ as *mut c_void) };
        flags
    }

    fn get_bool(&self, data: GhosttyTerminalData) -> bool {
        let mut v = false;
        unsafe { ghostty_terminal_get(self.term, data, &mut v as *mut _ as *mut c_void) };
        v
    }

    fn mode(&self, mode: GhosttyMode) -> bool {
        let mut cfg = GhosttyTerminalModeConfig { mode, value: false };
        unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_MODE, &mut cfg as *mut _ as *mut c_void) };
        cfg.value
    }

    pub fn mouse_tracking(&self) -> bool {
        self.get_bool(GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING)
    }

    pub fn alt_screen(&self) -> bool {
        let mut screen: GhosttyTerminalScreen = GHOSTTY_TERMINAL_SCREEN_PRIMARY;
        unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN, &mut screen as *mut _ as *mut c_void) };
        screen == GHOSTTY_TERMINAL_SCREEN_ALTERNATE
    }

    pub fn scroll_viewport(&mut self, delta: isize) {
        self.placements_cache.get_mut().take();
        let mut s = GhosttyTerminalScrollViewport { tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA, ..Default::default() };
        s.value.delta = delta;
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// Scrolls so `row` (from the scrollback's top) is the first visible row.
    pub fn scroll_to_row(&mut self, row: usize) {
        self.placements_cache.get_mut().take();
        let mut s = GhosttyTerminalScrollViewport { tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW, ..Default::default() };
        s.value.row = row;
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// What a scrollbar needs: the scrollable area's total rows, the viewport's
    /// offset into it, and the viewport's length.
    pub fn scrollbar(&self) -> GhosttyTerminalScrollbar {
        let mut sb = GhosttyTerminalScrollbar::default();
        unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_SCROLLBAR, &mut sb as *mut _ as *mut c_void) };
        sb
    }

    /// An opaque token that changes whenever the scrollback changes in a way that makes compression worth trying
    /// again (new output, a scroll into compressed history). Compare it for equality only, and restart the idle
    /// delay of [`Vt::compress`] when it differs from the last one seen.
    ///
    /// # Returns
    /// The token (`0` when libghostty cannot say).
    // TEST:vt[scrollback_compression_keeps_the_text_and_frees_memory]
    pub fn compression_activity(&self) -> u64 {
        let mut token = 0u64;
        unsafe { ghostty_terminal_compression_activity(self.term, &mut token) };
        token
    }

    /// Compresses the scrollback that is eligible (history pages that are not on screen). The text, the colours and the
    /// scrollback limit do not change; reading compressed history later restores it by itself.
    ///
    /// # Parameters
    /// - `full`: `true` for one synchronous pass over everything (can stall on a big scrollback; tests only), `false`
    ///   for one bounded step that suits an idle moment.
    ///
    /// # Returns
    /// Whether work remains (see [`Compression`]).
    // TEST:vt[scrollback_compression_keeps_the_text_and_frees_memory]
    pub fn compress(&mut self, full: bool) -> Compression {
        let mode = if full {
            GHOSTTY_TERMINAL_COMPRESSION_MODE_FULL
        } else {
            GHOSTTY_TERMINAL_COMPRESSION_MODE_INCREMENTAL
        };
        let mut result = GHOSTTY_TERMINAL_COMPRESSION_RESULT_UNSUPPORTED;
        let ok = unsafe { ghostty_terminal_compress(self.term, mode, &mut result) };
        if ok != GHOSTTY_SUCCESS {
            return Compression::Unsupported;
        }
        match result {
            GHOSTTY_TERMINAL_COMPRESSION_RESULT_PENDING => Compression::Pending,
            GHOSTTY_TERMINAL_COMPRESSION_RESULT_COMPLETE => Compression::Complete,
            _ => Compression::Unsupported,
        }
    }

    /// How much memory the terminal holds. It looks at every page, so do not call it after every write.
    ///
    /// # Returns
    /// The figures, or `None` when libghostty refuses to answer.
    // TEST:vt[scrollback_compression_keeps_the_text_and_frees_memory]
    pub fn memory(&self) -> Option<MemoryUsage> {
        let mut usage = GhosttyTerminalMemoryUsage { size: std::mem::size_of::<GhosttyTerminalMemoryUsage>(), ..Default::default() };
        let ok = unsafe { ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_MEMORY_USAGE, &mut usage as *mut _ as *mut c_void) };
        if ok != GHOSTTY_SUCCESS {
            return None;
        }
        Some(MemoryUsage {
            compression_supported: usage.compression_supported,
            pages: usage.primary_pages + usage.alternate_pages,
            resident_bytes: usage.primary_resident_bytes + usage.alternate_resident_bytes,
            compressed_pages: usage.primary_compressed_pages + usage.alternate_compressed_pages,
            compressed_bytes: usage.primary_compressed_bytes + usage.alternate_compressed_bytes,
            image_bytes: usage.primary_image_bytes + usage.alternate_image_bytes,
        })
    }

    pub fn scroll_to_bottom(&mut self) {
        self.placements_cache.get_mut().take();
        let s = GhosttyTerminalScrollViewport { tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM, ..Default::default() };
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// Start (or reuse) this terminal's Ghostty search. The handle belongs to
    /// this Vt, so searches never leak between terminal tabs or panes.
    pub fn start_search(&mut self, needle: &str) {
        if self.search.is_none() {
            let mut search = std::ptr::null_mut();
            let result = unsafe { ghostty_search_new(std::ptr::null(), &mut search, self.term) };
            if result != GHOSTTY_SUCCESS || search.is_null() {
                tracing::warn!("terminal search: ghostty_search_new failed: {result:?}");
                return;
            }
            self.search = Some(search);
        }
        self.set_search_needle(needle);
    }

    pub fn set_search_needle(&mut self, needle: &str) {
        let Some(search) = self.search else { return };
        self.search_active = !needle.is_empty();
        let value = GhosttyString { ptr: needle.as_ptr(), len: needle.len() };
        let value = if needle.is_empty() { std::ptr::null() } else { &value as *const _ as *const c_void };
        let result = unsafe { ghostty_search_set(search, GHOSTTY_SEARCH_OPT_NEEDLE, value) };
        if result != GHOSTTY_SUCCESS {
            return;
        }
        if self.search_active {
            self.feed_search();
            self.progress_search();
        } else {
            self.search_progress = SearchProgress::default();
            self.search_spans.clear();
        }
    }

    pub fn clear_search(&mut self) {
        self.set_search_needle("");
    }

    /// Chooses which match is drawn as the selected one by its row, instead of Ghostty's own selection (the matches of
    /// the backend's whole history are chosen outside this screen state, and only their rows are known here).
    ///
    /// DOGR: new, not from herdr-app.
    ///
    /// # Parameters
    /// - `row`: the row the wanted match starts on, counted from the top of the whole scroll area; `None` gives the
    ///   choice back to Ghostty.
    // TEST:vt::tests[a_chosen_row_is_drawn_as_the_selected_match]
    pub fn set_search_focus(&mut self, row: Option<u32>) {
        if self.search_focus != row {
            self.search_focus = row;
            self.feed_search();
        }
    }

    pub fn search_progress(&self) -> SearchProgress {
        self.search_progress
    }

    /// The row chosen from outside as the selected match (see [`Vt::set_search_focus`]), if one is.
    ///
    /// DOGR: new, not from herdr-app.
    // TEST:vt::tests[a_chosen_row_is_drawn_as_the_selected_match]
    pub fn search_focus(&self) -> Option<u32> {
        self.search_focus
    }

    /// Make one bounded unit of progress. Interactive searches must not call
    /// Ghostty's blocking `run` on the UI thread.
    pub fn progress_search(&mut self) -> bool {
        let Some(search) = self.search.filter(|_| self.search_active) else { return false };
        let before = (self.search_progress, self.search_spans.clone());
        let mut status = GHOSTTY_SEARCH_STATUS_COMPLETE;
        unsafe { ghostty_search_get(search, GHOSTTY_SEARCH_DATA_STATUS, &mut status as *mut _ as *mut c_void); }
        if status == GHOSTTY_SEARCH_STATUS_FEED_REQUIRED {
            self.feed_search();
        }
        let result = unsafe { ghostty_search_tick(search, &mut status) };
        if result == GHOSTTY_SUCCESS {
            self.read_search_data(search, status);
        }
        before != (self.search_progress, self.search_spans.clone())
    }

    /// Navigate only after incremental indexing is complete; the Ghostty
    /// select API catches up synchronously, so calling it early could stall UI.
    pub fn search_navigate(&mut self, previous: bool) -> bool {
        let Some(search) = self.search.filter(|_| self.search_active && self.search_progress.complete) else { return false };
        let result = unsafe { if previous { ghostty_search_select_prev(search) } else { ghostty_search_select_next(search) } };
        if result != GHOSTTY_SUCCESS {
            return false;
        }
        self.feed_search();
        true
    }

    /// The matches from `from` on (newest first), each with the text of the row it starts on. Only the rows asked for
    /// are formatted, so a long list of matches costs little; the list of all matches is read once per call.
    ///
    /// DOGR: new, not from herdr-app.
    ///
    /// # Parameters
    /// - `from`: the first wanted position in the newest-to-oldest list (0 is the newest).
    /// - `count`: how many matches are wanted at most.
    ///
    /// # Returns
    /// The matches found at those positions (fewer when the list is shorter, none when there is no search).
    // TEST:vt::tests[search_lines_give_the_text_around_each_match]
    pub fn search_lines(&self, from: usize, count: usize) -> Vec<SearchLine> {
        let Some(search) = self.search.filter(|_| self.search_active) else { return Vec::new() };
        // Ask how many entries the list needs, then read it (the second call fills the buffer).
        let mut buffer = GhosttySelectionBuffer { ptr: std::ptr::null_mut(), cap: 0, len: 0 };
        let result = unsafe { ghostty_search_get(search, GHOSTTY_SEARCH_DATA_MATCHES, &mut buffer as *mut _ as *mut c_void) };
        if result != GHOSTTY_OUT_OF_SPACE || buffer.len == 0 {
            return Vec::new();
        }
        let mut matches: Vec<GhosttySelection> = std::iter::repeat_with(GhosttySelection::default).take(buffer.len).collect();
        buffer.ptr = matches.as_mut_ptr();
        buffer.cap = matches.len();
        buffer.len = 0;
        if unsafe { ghostty_search_get(search, GHOSTTY_SEARCH_DATA_MATCHES, &mut buffer as *mut _ as *mut c_void) } != GHOSTTY_SUCCESS {
            return Vec::new();
        }
        let mut lines = Vec::new();
        for (index, matched) in matches.iter().enumerate().take(buffer.len).skip(from).take(count) {
            // A match is a pair of cells; the earlier one (in reading order) tells the row it starts on.
            let (mut first, mut second) = (GhosttyPointCoordinate::default(), GhosttyPointCoordinate::default());
            let (a, b) = unsafe {
                (
                    ghostty_terminal_point_from_grid_ref(self.term, &matched.start, GHOSTTY_POINT_TAG_SCREEN, &mut first),
                    ghostty_terminal_point_from_grid_ref(self.term, &matched.end, GHOSTTY_POINT_TAG_SCREEN, &mut second),
                )
            };
            if a != GHOSTTY_SUCCESS || b != GHOSTTY_SUCCESS {
                continue;
            }
            let row = first.y.min(second.y);
            let text = self.row_text(row).unwrap_or_default();
            lines.push(SearchLine { index, row, text });
        }
        lines
    }

    /// The screen row of the selected match, when one is selected and on the screen.
    ///
    /// DOGR: new, not from herdr-app.
    ///
    /// # Returns
    /// The row counted from the top of the screen (the first row of the match when it goes over several).
    // TEST:vt::tests[search_select_goes_to_any_match]
    pub fn selected_match_row(&self) -> Option<u16> {
        self.search_spans.iter().filter(|span| span.selected).map(|span| span.row).min()
    }

    /// The text of one row, counted from the top of the history, trailing spaces cut off.
    ///
    /// DOGR: new, not from herdr-app. The same formatter call as [`Vt::selection_text`], over a selection of the row
    /// that is not set on the terminal, so the person's own selection stays as it is.
    ///
    /// # Parameters
    /// - `row`: the row, counted from the top of the history (the `SCREEN` point tag of libghostty).
    ///
    /// # Returns
    /// The text, or `None` when the row is not there or libghostty cannot format it.
    fn row_text(&self, row: u32) -> Option<String> {
        let selection = GhosttySelection {
            start: self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, row)?,
            end: self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, self.cols.saturating_sub(1), row)?,
            rectangle: false,
        };
        unsafe {
            let mut formatter: GhosttyFormatter = std::ptr::null_mut();
            if ghostty_formatter_terminal_new(std::ptr::null(), &mut formatter, self.term) != GHOSTTY_SUCCESS {
                return None;
            }
            let emit: GhosttyFormatterFormat = GHOSTTY_FORMATTER_FORMAT_PLAIN;
            let yes = true;
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_EMIT, &emit as *const _ as *const c_void);
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_TRIM, &yes as *const _ as *const c_void);
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_SELECTION, &selection as *const _ as *const c_void);
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0usize;
            let result = ghostty_formatter_format_alloc(formatter, std::ptr::null(), &mut ptr, &mut len);
            ghostty_formatter_free(formatter);
            if result != GHOSTTY_SUCCESS || ptr.is_null() {
                return None;
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned();
            ghostty_free(std::ptr::null(), ptr, len);
            Some(text)
        }
    }

    /// Selects the match at a place of the newest-to-oldest list and scrolls it into view, by stepping from the match
    /// that is selected now the shorter way round (the list wraps). The steps before the last one do not scroll, so
    /// a far jump moves the screen once.
    ///
    /// DOGR: new, not from herdr-app. Like [`Vt::search_navigate`] it waits for the index to be complete.
    ///
    /// # Parameters
    /// - `index`: the wanted place (0 is the newest match).
    ///
    /// # Returns
    /// Whether that match is now the selected one.
    // TEST:vt::tests[search_select_goes_to_any_match, selecting_the_selected_match_again_brings_it_back_into_view]
    pub fn search_select(&mut self, index: usize) -> bool {
        let Some(search) = self.search.filter(|_| self.search_active && self.search_progress.complete) else { return false };
        let total = self.search_progress.total;
        if index >= total {
            return false;
        }
        let call = |next: bool| unsafe { (if next { ghostty_search_select_next(search) } else { ghostty_search_select_prev(search) }) == GHOSTTY_SUCCESS };
        // Nothing is selected yet: the first step selects the newest match (place 0).
        let mut at = match self.search_progress.selected {
            Some(at) => at,
            None => {
                if !call(true) {
                    return false;
                }
                0
            }
        };
        let forward = (index + total - at) % total;
        let backward = (at + total - index) % total;
        let (next, steps) = if forward <= backward { (true, forward) } else { (false, backward) };
        if steps > 0 {
            // Far steps do not scroll the screen; only the last one does (and only when the match is out of view).
            let quiet = GHOSTTY_SEARCH_SCROLL_NONE;
            unsafe { ghostty_search_set(search, GHOSTTY_SEARCH_OPT_SELECT_SCROLL, &quiet as *const _ as *const c_void) };
            for step in 0..steps {
                if step + 1 == steps {
                    // A null value puts the policy back to "scroll if needed".
                    unsafe { ghostty_search_set(search, GHOSTTY_SEARCH_OPT_SELECT_SCROLL, std::ptr::null()) };
                }
                if !call(next) {
                    break;
                }
                at = if next { (at + 1) % total } else { (at + total - 1) % total };
            }
            unsafe { ghostty_search_set(search, GHOSTTY_SEARCH_OPT_SELECT_SCROLL, std::ptr::null()) };
        }
        self.feed_search();
        if steps == 0 && self.selected_match_row().is_none() {
            // The match was selected already, so nothing moved the screen; it may have been scrolled out of sight since.
            // Bring it back, a little below the top (not at the very edge).
            if let Some(line) = self.search_lines(index, 1).first() {
                let bar = self.scrollbar();
                let row = u64::from(line.row);
                if row < bar.offset || row >= bar.offset.saturating_add(bar.len) {
                    self.scroll_to_row(row.saturating_sub(bar.len / 2) as usize);
                }
            }
        }
        self.search_progress.selected == Some(index)
    }

    fn feed_search(&mut self) {
        let Some(search) = self.search.filter(|_| self.search_active) else { return };
        if unsafe { ghostty_search_feed(search) } != GHOSTTY_SUCCESS {
            return;
        }
        let mut status = GHOSTTY_SEARCH_STATUS_COMPLETE;
        unsafe { ghostty_search_get(search, GHOSTTY_SEARCH_DATA_STATUS, &mut status as *mut _ as *mut c_void); }
        self.read_search_data(search, status);
    }

    fn read_search_data(&mut self, search: GhosttySearch, status: GhosttySearchStatus) {
        let mut total = 0usize;
        let _ = unsafe { ghostty_search_get(search, GHOSTTY_SEARCH_DATA_TOTAL_MATCHES, &mut total as *mut _ as *mut c_void) };
        let mut selected_index = 0usize;
        let selected = unsafe {
            ghostty_search_get(search, GHOSTTY_SEARCH_DATA_SELECTED_INDEX, &mut selected_index as *mut _ as *mut c_void) == GHOSTTY_SUCCESS
        }.then_some(selected_index);
        self.search_progress = SearchProgress { total, selected, complete: status == GHOSTTY_SEARCH_STATUS_COMPLETE };

        // Ghostty returns viewport-only snapshots, not pointers into terminal
        // state. Convert them immediately: any later terminal mutation makes
        // the grid refs stale.
        let mut buffer = GhosttySelectionBuffer { ptr: std::ptr::null_mut(), cap: 0, len: 0 };
        let result = unsafe { ghostty_search_get(search, GHOSTTY_SEARCH_DATA_VIEWPORT_MATCHES, &mut buffer as *mut _ as *mut c_void) };
        let mut matches = Vec::new();
        if result == GHOSTTY_OUT_OF_SPACE && buffer.len > 0 {
            matches = std::iter::repeat_with(GhosttySelection::default)
                .take(buffer.len)
                .collect();
            buffer.ptr = matches.as_mut_ptr();
            buffer.cap = matches.len();
            buffer.len = 0;
            if unsafe { ghostty_search_get(search, GHOSTTY_SEARCH_DATA_VIEWPORT_MATCHES, &mut buffer as *mut _ as *mut c_void) } != GHOSTTY_SUCCESS {
                self.search_spans.clear();
                return;
            }
        } else if result != GHOSTTY_SUCCESS {
            self.search_spans.clear();
            return;
        }

        let mut selected_match = GhosttySelection::default();
        let has_selected_match = unsafe {
            ghostty_search_get(search, GHOSTTY_SEARCH_DATA_SELECTED_MATCH, &mut selected_match as *mut _ as *mut c_void) == GHOSTTY_SUCCESS
        };
        let mut spans = Vec::new();
        let bar_offset = self.scrollbar().offset;
        for matched in matches.iter().take(buffer.len) {
            let ghostty_selected = if has_selected_match {
                let mut equal = false;
                unsafe { ghostty_terminal_selection_equal(self.term, matched, &selected_match, &mut equal); }
                equal
            } else {
                false
            };
            let mut start = GhosttyPointCoordinate::default();
            let mut end = GhosttyPointCoordinate::default();
            let (start_ok, end_ok) = unsafe {
                (
                    ghostty_terminal_point_from_grid_ref(self.term, &matched.start, GHOSTTY_POINT_TAG_VIEWPORT, &mut start),
                    ghostty_terminal_point_from_grid_ref(self.term, &matched.end, GHOSTTY_POINT_TAG_VIEWPORT, &mut end),
                )
            };
            if start_ok != GHOSTTY_SUCCESS || end_ok != GHOSTTY_SUCCESS {
                continue;
            }
            let swapped = (start.y, start.x) > (end.y, end.x);
            if swapped {
                std::mem::swap(&mut start, &mut end);
            }
            // DOGR: a row chosen from outside decides which match is the selected one.
            let selected = match self.search_focus {
                Some(focus) => bar_offset + u64::from(start.y) == u64::from(focus),
                None => ghostty_selected,
            };
            // A match ends on a wide character's first cell; cover its second too.
            if is_wide(if swapped { &matched.start } else { &matched.end }) {
                end.x += 1;
            }
            let last_row = end.y.min(self.rows.saturating_sub(1) as u32);
            if start.y >= self.rows as u32 || start.y > last_row {
                continue;
            }
            for row in start.y..=last_row {
                let first = if row == start.y { start.x } else { 0 };
                let last = if row == end.y { end.x } else { self.cols.saturating_sub(1) };
                if first <= last && first < self.cols {
                    spans.push(SearchSpan { row: row as u16, start: first, end: last.min(self.cols.saturating_sub(1)), selected });
                }
            }
        }
        self.search_spans = spans;
    }

    pub fn scroll_to_top(&mut self) {
        self.placements_cache.get_mut().take();
        let s = GhosttyTerminalScrollViewport { tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_TOP, ..Default::default() };
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// Wraps pasted text the way the program asked (bracketed paste or not).
    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        if self.mode(BRACKETED_PASTE) {
            let clean = text.replace("\x1b[201~", "");
            [b"\x1b[200~".as_slice(), clean.as_bytes(), b"\x1b[201~"].concat()
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
        }
    }

    /// Whether output since the last frame changed what's on screen: a title,
    /// or a cursor parked where it was, needs no frame.
    pub fn shows_change(&mut self) -> bool {
        if self.shared.held_since.is_some() {
            return true;
        }
        unsafe {
            let state = self.shared.state;
            ghostty_render_state_update(state, self.term);
            let mut dirty: GhosttyRenderStateDirty = GHOSTTY_RENDER_STATE_DIRTY_FULL;
            ghostty_render_state_get(state, GHOSTTY_RENDER_STATE_DATA_DIRTY, &mut dirty as *mut _ as *mut c_void);
            dirty != GHOSTTY_RENDER_STATE_DIRTY_FALSE || self.drawable() != self.drawn
        }
    }

    /// The cursor and the colors (from the updated render state), and the kitty
    /// images' generation.
    unsafe fn drawable(&self) -> (CursorKey, u64, u64) {
        unsafe {
            let mut cur = GhosttyRenderStateCursor { size: std::mem::size_of::<GhosttyRenderStateCursor>(), ..Default::default() };
            ghostty_render_state_get(self.shared.state, GHOSTTY_RENDER_STATE_DATA_CURSOR, &mut cur as *mut _ as *mut c_void);
            let cursor = (cur.viewport_has_value, cur.viewport_x, cur.viewport_y, cur.visible, cur.visual_style as i32);
            let mut c = GhosttyRenderStateColors { size: std::mem::size_of::<GhosttyRenderStateColors>(), ..Default::default() };
            ghostty_render_state_get(self.shared.state, GHOSTTY_RENDER_STATE_DATA_COLORS, &mut c as *mut _ as *mut c_void);
            let mut h = std::hash::DefaultHasher::new();
            let rgb = |h: &mut std::hash::DefaultHasher, x: GhosttyColorRgb| std::hash::Hash::hash(&(x.r, x.g, x.b), h);
            for x in [c.background, c.foreground].into_iter().chain(c.palette).chain(c.cursor_has_value.then_some(c.cursor)) {
                rgb(&mut h, x);
            }
            let colors = std::hash::Hasher::finish(&h);
            let mut generation = 0u64;
            let mut g: GhosttyKittyGraphics = std::ptr::null_mut();
            if ghostty_terminal_get(self.term, GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS, &mut g as *mut _ as *mut c_void) == GHOSTTY_SUCCESS && !g.is_null() {
                ghostty_kitty_graphics_get(g, GHOSTTY_KITTY_GRAPHICS_DATA_GENERATION, &mut generation as *mut _ as *mut c_void);
            }
            (cursor, generation, colors)
        }
    }

    /// Whether synchronized output (`CSI ? 2026 h`) is currently holding screen updates.
    // TEST:vt[synchronized_output_releases_at_its_deadline]
    pub fn is_held(&self) -> bool {
        self.shared.held_since.is_some()
    }

    /// When the hold on the screen runs out: `MAX_HOLD` after the program's last write, and never later than
    /// `HOLD_LIMIT` after the hold began.
    ///
    /// # Returns
    /// The time, or `None` when no hold is on.
    // TEST:vt[synchronized_output_releases_at_its_deadline, a_hold_that_is_still_written_to_lasts_up_to_its_hard_limit]
    pub fn render_hold_deadline(&self) -> Option<Instant> {
        self.shared.held_since.map(|since| (since + HOLD_LIMIT).min(self.shared.held_last + MAX_HOLD))
    }

    /// Updates the render state (respecting synchronized output) and reads one frame.
    pub fn frame(&mut self) -> Frame {
        unsafe {
            if self.render_hold_deadline().is_some_and(|deadline| Instant::now() > deadline) {
                let cfg = GhosttyTerminalModeConfig { mode: SYNC_OUTPUT, value: false };
                ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_MODE, &cfg as *const _ as *const c_void);
                self.shared.held_since = None;
                self.held = None;
                self.placements_cache.get_mut().take();
            }
            let state = self.shared.state;
            if self.shared.held_since.is_none() {
                ghostty_render_state_update(state, self.term);
            }

            let mut colors = GhosttyRenderStateColors { size: std::mem::size_of::<GhosttyRenderStateColors>(), ..Default::default() };
            ghostty_render_state_get(state, GHOSTTY_RENDER_STATE_DATA_COLORS, &mut colors as *mut _ as *mut c_void);
            let fg_default = Rgb::from(colors.foreground);
            let bg_default = Rgb::from(colors.background);

            // Rows libghostty keeps clean are taken as read last frame (see
            // "Row Identity" in its render.h); a resize or new colors (which
            // don't mark rows dirty) read them all.
            let with = (self.cols, self.drawable().2);
            let mut dirty: GhosttyRenderStateDirty = GHOSTTY_RENDER_STATE_DIRTY_FULL;
            ghostty_render_state_get(state, GHOSTTY_RENDER_STATE_DATA_DIRTY, &mut dirty as *mut _ as *mut c_void);
            let all = dirty == GHOSTTY_RENDER_STATE_DIRTY_FULL || with != self.seen_with;
            let mut seen = HashMap::with_capacity(self.rows as usize);
            let mut rows = Vec::with_capacity(self.rows as usize);
            ghostty_render_state_get(state, GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR, &mut self.rows_it as *mut _ as *mut c_void);
            while ghostty_render_state_row_iterator_next(self.rows_it) {
                let mut sel = GhosttyRenderStateRowSelection { size: std::mem::size_of::<GhosttyRenderStateRowSelection>(), ..Default::default() };
                let selected = ghostty_render_state_row_get(self.rows_it, GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION, &mut sel as *mut _ as *mut c_void)
                    == GHOSTTY_SUCCESS;
                let selection = selected.then_some((sel.start_x, sel.end_x));
                let mut id = GhosttyRenderStateRowId::default();
                let known = ghostty_render_state_row_get(self.rows_it, GHOSTTY_RENDER_STATE_ROW_DATA_ID, &mut id as *mut _ as *mut c_void) == GHOSTTY_SUCCESS;
                // Everything changed: no row is kept (but each is remembered).
                let mut row_dirty = true;
                if !all {
                    ghostty_render_state_row_get(self.rows_it, GHOSTTY_RENDER_STATE_ROW_DATA_DIRTY, &mut row_dirty as *mut _ as *mut c_void);
                }
                let same = (known && !row_dirty).then(|| self.seen.get(&id.bits)).flatten().filter(|(_, s)| *s == selection);
                let row = match same {
                    Some((row, _)) => row.clone(),
                    None => {
                        ghostty_render_state_row_get(self.rows_it, GHOSTTY_RENDER_STATE_ROW_DATA_CELLS, &mut self.cells as *mut _ as *mut c_void);
                        let mut row = Vec::with_capacity(self.cols as usize);
                        let mut x: u16 = 0;
                        while ghostty_render_state_row_cells_next(self.cells) {
                            row.push(self.read_cell(fg_default, &colors.palette, selected && x >= sel.start_x && x <= sel.end_x));
                            x += 1;
                        }
                        Rc::new(row)
                    }
                };
                if known {
                    seen.insert(id.bits, (row.clone(), selection));
                }
                rows.push(row);
            }
            (self.seen, self.seen_with) = (seen, with);

            let mut cur = GhosttyRenderStateCursor { size: std::mem::size_of::<GhosttyRenderStateCursor>(), ..Default::default() };
            ghostty_render_state_get(state, GHOSTTY_RENDER_STATE_DATA_CURSOR, &mut cur as *mut _ as *mut c_void);
            let cursor = (cur.visible && cur.viewport_has_value).then(|| Cursor {
                x: if cur.wide_tail { cur.viewport_x.saturating_sub(1) } else { cur.viewport_x },
                y: cur.viewport_y,
                shape: match cur.visual_style {
                    GHOSTTY_CURSOR_STYLE_BAR => CursorShape::Bar,
                    GHOSTTY_CURSOR_STYLE_UNDERLINE => CursorShape::Underline,
                    GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => CursorShape::Hollow,
                    _ => CursorShape::Block,
                },
                color: if colors.cursor_has_value { colors.cursor.into() } else { fg_default },
            });

            self.drawn = self.drawable();
            ghostty_render_state_clean(state);
            let cursor_cell = cur.viewport_has_value.then_some((cur.viewport_x, cur.viewport_y));
            Frame { rows, all, cursor, cursor_cell, bg: bg_default, search_spans: self.search_spans.clone() }
        }
    }

    unsafe fn read_cell(&mut self, fg_default: Rgb, palette: &[GhosttyColorRgb; 256], selected: bool) -> Cell {
        unsafe {
            let c = self.cells;
            let mut raw: GhosttyCell = Default::default();
            ghostty_render_state_row_cells_get(c, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW, &mut raw as *mut _ as *mut c_void);
            let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
            ghostty_cell_get(raw, GHOSTTY_CELL_DATA_WIDE, &mut wide as *mut _ as *mut c_void);

            let mut style = GhosttyStyle::default();
            ghostty_render_state_row_cells_get(c, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE, &mut style as *mut _ as *mut c_void);

            let mut fg = GhosttyColorRgb::default();
            let fg = if ghostty_render_state_row_cells_get(c, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR, &mut fg as *mut _ as *mut c_void)
                == GHOSTTY_SUCCESS
            {
                Rgb::from(fg)
            } else {
                fg_default
            };
            let mut bg = GhosttyColorRgb::default();
            let bg = (ghostty_render_state_row_cells_get(c, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR, &mut bg as *mut _ as *mut c_void)
                == GHOSTTY_SUCCESS)
                .then(|| Rgb::from(bg));

            let (mut fg, mut bg) = (fg, bg);
            if style.flags & STYLE_FLAG_INVERSE != 0 {
                let new_fg = bg.unwrap_or(self.theme.bg);
                bg = Some(fg);
                fg = new_fg;
            }
            if selected {
                bg = Some(self.theme.selection_bg);
            }
            let mut text = String::new();
            if wide != GHOSTTY_CELL_WIDE_SPACER_TAIL && wide != GHOSTTY_CELL_WIDE_SPACER_HEAD && (style.flags & STYLE_FLAG_INVISIBLE == 0) {
                let mut len: u32 = 0;
                ghostty_render_state_row_cells_get(c, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_LEN, &mut len as *mut _ as *mut c_void);
                if len > 0 {
                    // DOGR: libghostty-vt 1.0.2 fills a GhosttyCodepointBuffer {ptr, cap, len}, not a bare array.
                    let mut cps = vec![0u32; len as usize];
                    let mut buffer = GhosttyCodepointBuffer { ptr: cps.as_mut_ptr(), cap: cps.len(), len: 0 };
                    ghostty_render_state_row_cells_get(c, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF, &mut buffer as *mut _ as *mut c_void);
                    cps.truncate(buffer.len.min(cps.len()));
                    text = cps.into_iter().filter_map(char::from_u32).collect();
                }
            }

            if text.starts_with('\u{10eeee}') {
                text.clear();
                style.flags &= !(STYLE_UNDERLINE_MASK | STYLE_FLAG_STRIKETHROUGH);
            }

            // Contrast adjustment is opt-in; graphics always keep their colors.
            if self.theme.minimum_contrast > 1.0 && !preserves_graphics_color(&text) {
                fg = readable(fg, bg.unwrap_or(self.theme.bg), self.theme.minimum_contrast);
            }

            let underline = match ((style.flags & STYLE_UNDERLINE_MASK) >> STYLE_UNDERLINE_SHIFT) as GhosttySgrUnderline {
                GHOSTTY_SGR_UNDERLINE_NONE => None,
                GHOSTTY_SGR_UNDERLINE_DOUBLE => Some(Underline::Double),
                GHOSTTY_SGR_UNDERLINE_CURLY => Some(Underline::Curly),
                GHOSTTY_SGR_UNDERLINE_DOTTED => Some(Underline::Dotted),
                GHOSTTY_SGR_UNDERLINE_DASHED => Some(Underline::Dashed),
                _ => Some(Underline::Single),
            };
            // Reverse video swaps the text's colors, not the underline's own.
            // Lazy, so cells without an underline skip the decode.
            // DOGR: Match the generated enum type on every target rather than assuming an unsigned tag.
            // TEST:vt[cells_carry_the_underline_style_and_its_color]
            let underline_color = underline.and_then(|_| match GhosttyStyleColorTag::from(style.underline_color.tag) {
                GHOSTTY_STYLE_COLOR_PALETTE => Some(Rgb::from(palette[style.underline_color.value.palette as usize])),
                GHOSTTY_STYLE_COLOR_RGB => Some(Rgb::from(style.underline_color.value.rgb)),
                _ => None,
            });

            Cell {
                text,
                fg,
                bg,
                bold: style.flags & STYLE_FLAG_BOLD != 0,
                italic: style.flags & STYLE_FLAG_ITALIC != 0,
                faint: style.flags & STYLE_FLAG_FAINT != 0,
                underline,
                underline_color,
                strike: style.flags & STYLE_FLAG_STRIKETHROUGH != 0,
                wide: wide == GHOSTTY_CELL_WIDE_WIDE,
            }
        }
    }

    /// Encodes one key press with the program's current keyboard modes.
    /// `consumed`: the modifiers that went into making `text` (Shift for ":",
    /// Option for "\u{df}" on a Mac), as Ghostty reports them. Without it the
    /// kitty keyboard protocol reports shift+; and Neovim never sees ":".
    pub fn encode_key(&mut self, key: GhosttyKey, mods: GhosttyMods, consumed: GhosttyMods, text: Option<&str>, unshifted: Option<char>) -> Vec<u8> {
        unsafe {
            ghostty_key_encoder_set_from_terminal(self.keys, self.term);
            #[cfg(target_os = "macos")]
            {
                // DOGR: herdr-app reads this from its patched gpui-pre-macos; here the app sets it on the Vt.
                let option = match self.option_as_alt {
                    OptionAsAlt::None => GHOSTTY_OPTION_AS_ALT_FALSE,
                    OptionAsAlt::Both => GHOSTTY_OPTION_AS_ALT_TRUE,
                    OptionAsAlt::Left => GHOSTTY_OPTION_AS_ALT_LEFT,
                    OptionAsAlt::Right => GHOSTTY_OPTION_AS_ALT_RIGHT,
                };
                ghostty_key_encoder_set(self.keys, GHOSTTY_KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT, &option as *const _ as *const c_void);
            }
            let e = self.key_event;
            ghostty_key_event_set_action(e, GHOSTTY_KEY_ACTION_PRESS);
            ghostty_key_event_set_key(e, key);
            ghostty_key_event_set_mods(e, mods);
            let printable = text.is_some_and(|t| !t.is_empty() && !t.chars().any(|c| c.is_control()));
            ghostty_key_event_set_consumed_mods(e, if printable { consumed } else { 0 });
            let _ = match text {
                Some(t) if printable => {
                    ghostty_key_event_set_utf8(e, GhosttyString { ptr: t.as_ptr(), len: t.len() })
                }
                _ => ghostty_key_event_set_utf8(e, GhosttyString { ptr: std::ptr::null(), len: 0 }),
            };
            ghostty_key_event_set_unshifted_codepoint(e, unshifted.map_or(0, |c| c as u32));
            let mut buf = [0u8; 128];
            let mut len = 0usize;
            let r = ghostty_key_encoder_encode(self.keys, e, buf.as_mut_ptr() as *mut _, buf.len(), &mut len);
            if r != GHOSTTY_SUCCESS {
                return Vec::new();
            }
            buf[..len].to_vec()
        }
    }

    /// Encodes a mouse event for a program that tracks the mouse. Positions are in pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mouse(
        &mut self,
        action: GhosttyMouseAction,
        button: Option<GhosttyMouseButton>,
        mods: GhosttyMods,
        x: f32,
        y: f32,
        // (columns, rows, cell width, cell height), cells in px.
        size: (u32, u32, f32, f32),
        any_pressed: bool,
    ) -> Vec<u8> {
        // Ghostty takes whole-pixel cells; at zoom a cell is 11.7 px, and
        // rounding it alone made the reported column run ahead of the pointer
        // (2 cells by mid-line). So the position moves into a grid of whole
        // cells: same column and row exactly, pixels (SGR-pixels mode) within
        // a few percent.
        let (cols, rows, cw, ch) = size;
        let (cwi, chi) = (cw.round().max(1.0), ch.round().max(1.0));
        let (x, y) = (x / cw.max(1.0) * cwi, y / ch.max(1.0) * chi);
        unsafe {
            ghostty_mouse_encoder_set_from_terminal(self.mouse, self.term);
            let s = GhosttyMouseEncoderSize {
                size: std::mem::size_of::<GhosttyMouseEncoderSize>(),
                screen_width: cols * cwi as u32,
                screen_height: rows * chi as u32,
                cell_width: cwi as u32,
                cell_height: chi as u32,
                ..Default::default()
            };
            ghostty_mouse_encoder_set(self.mouse, GHOSTTY_MOUSE_ENCODER_OPT_SIZE, &s as *const _ as *const c_void);
            ghostty_mouse_encoder_set(self.mouse, GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED, &any_pressed as *const _ as *const c_void);
            let e = self.mouse_event;
            ghostty_mouse_event_set_action(e, action);
            match button {
                Some(b) => {
                    let _ = ghostty_mouse_event_set_button(e, b);
                }
                None => {
                    let _ = ghostty_mouse_event_clear_button(e);
                }
            }
            ghostty_mouse_event_set_mods(e, mods);
            ghostty_mouse_event_set_position(e, GhosttyMousePosition { x, y });
            let mut buf = [0u8; 64];
            let mut len = 0usize;
            let r = ghostty_mouse_encoder_encode(self.mouse, e, buf.as_mut_ptr() as *mut _, buf.len(), &mut len);
            if r != GHOSTTY_SUCCESS || len == 0 {
                return Vec::new();
            }
            // Refreshing the encoder's terminal/size options resets its cell tracking.
            if action == GHOSTTY_MOUSE_ACTION_MOTION && self.last_mouse_report == buf[..len] {
                return Vec::new();
            }
            let report = buf[..len].to_vec();
            // Remember the motion equivalent of a press/release, so a focus click
            // cannot start a drag at the same cell. Let the encoder handle each
            // format's coordinates, including the finer SGR-pixel positions.
            if action != GHOSTTY_MOUSE_ACTION_MOTION {
                ghostty_mouse_event_set_action(e, GHOSTTY_MOUSE_ACTION_MOTION);
                if action == GHOSTTY_MOUSE_ACTION_RELEASE {
                    ghostty_mouse_event_clear_button(e);
                }
                len = 0;
                if ghostty_mouse_encoder_encode(self.mouse, e, buf.as_mut_ptr() as *mut _, buf.len(), &mut len) != GHOSTTY_SUCCESS {
                    len = 0;
                }
            }
            self.last_mouse_report.clear();
            self.last_mouse_report.extend_from_slice(&buf[..len]);
            report
        }
    }
}

impl Vt {
    /// DOGR: the raw terminal, for tests that encode a snapshot of it (`restore.rs`).
    #[cfg(test)]
    pub(crate) fn raw_terminal(&self) -> GhosttyTerminal {
        self.term
    }
}

impl Drop for Vt {
    fn drop(&mut self) {
        unsafe {
            if let Some(search) = self.search {
                ghostty_search_free(search);
            }
            ghostty_selection_gesture_event_free(self.press);
            ghostty_selection_gesture_event_free(self.drag);
            ghostty_selection_gesture_event_free(self.release);
            ghostty_selection_gesture_free(self.gesture, self.term);
            ghostty_mouse_event_free(self.mouse_event);
            ghostty_mouse_encoder_free(self.mouse);
            ghostty_key_event_free(self.key_event);
            ghostty_key_encoder_free(self.keys);
            ghostty_render_state_row_cells_free(self.cells);
            ghostty_render_state_row_iterator_free(self.rows_it);
            ghostty_terminal_free(self.term);
            ghostty_render_state_free(self.shared.state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// DOGR: the embedded default theme gives sixteen distinct-enough colors and a bad file is an error.
    #[test]
    fn default_theme_has_sixteen_colors() {
        let t = theme();
        assert_eq!(t.bg, Rgb(0x21, 0x25, 0x2b));
        assert_eq!(t.fg, Rgb(0xab, 0xb2, 0xbf));
        assert_eq!(t.palette16[1], Rgb(0xe0, 0x6c, 0x75));
        assert_eq!(t.palette16[15], Rgb(0xab, 0xb2, 0xbf));
        assert!(theme_from_json("{}").is_err());
    }

    #[test]
    fn keyboard_selection_tracks_history_while_output_arrives() {
        let mut vt = Vt::new(20, 4);
        for line in 0..12 {
            vt.write(format!("line {line:02}\r\n").as_bytes());
        }
        assert_eq!(vt.cursor_position(), CellPosition { row: 12, col: 0 });
        vt.select_at(None, "cell").unwrap();
        vt.adjust_selection("left").unwrap();
        assert_eq!(vt.selection_positions().unwrap(), SelectionPositions {
            start: CellPosition { row: 12, col: 0 }, end: CellPosition { row: 11, col: 6 },
        });
        vt.adjust_selection("up").unwrap();
        vt.write(b"more output\r\n");
        vt.adjust_selection("page_up").unwrap();
        let selected = vt.selection_positions().unwrap();
        assert_eq!(selected.start, CellPosition { row: 12, col: 0 });
        assert_eq!(selected.end, CellPosition { row: 6, col: 6 });
        assert!(u64::from(selected.end.row) >= vt.scrollbar().offset);
        assert!(u64::from(selected.end.row) < vt.scrollbar().offset + vt.scrollbar().len);
        assert_eq!(vt.selection_text().as_deref(), Some("6\nline 07\nline 08\nline 09\nline 10\nline 11\nm"));
        vt.adjust_selection("page_down").unwrap();
        vt.adjust_selection("down").unwrap();
        vt.adjust_selection("line_start").unwrap();
        assert_eq!(vt.selection_positions().unwrap().end, CellPosition { row: 11, col: 0 });
        vt.adjust_selection("line_end").unwrap();
        assert_eq!(vt.selection_positions().unwrap().end, CellPosition { row: 11, col: 19 });
        vt.adjust_selection("home").unwrap();
        assert_eq!(vt.selection_positions().unwrap().end, CellPosition { row: 0, col: 0 });
        vt.adjust_selection("end").unwrap();
        assert_eq!(vt.selection_positions().unwrap().end, CellPosition { row: 12, col: 19 });
        vt.clear_selection();
        assert_eq!(vt.selection_positions(), None);
        assert!(vt.adjust_selection("left").unwrap_err().contains("needs a selection"));
    }

    #[test]
    fn keyboard_selection_matches_mouse_words_lines_and_highlights() {
        let mut vt = Vt::new(30, 3);
        vt.write("hello 日本語\r\nsecond line".as_bytes());
        let at = Some(CellPosition { row: 0, col: 1 });
        vt.select_at(at, "word").unwrap();
        assert_eq!(vt.selection_text().as_deref(), Some("hello"));
        let word = vt.selection_positions();
        for _ in 0..2 {
            vt.select(Select::Press, 1, 0, 14.0, 5.0, 10.0, 60.0);
            vt.select(Select::Release, 1, 0, 14.0, 5.0, 10.0, 60.0);
        }
        assert_eq!(vt.selection_positions(), word);
        vt.select_at(at, "line").unwrap();
        assert_eq!(vt.selection_text().as_deref(), Some("hello 日本語"));
        let line = vt.selection_positions();
        vt.select(Select::Press, 1, 0, 14.0, 5.0, 10.0, 60.0);
        vt.select(Select::Release, 1, 0, 14.0, 5.0, 10.0, 60.0);
        // libghostty-vt 1.1.0: the mouse's triple-click selects the whole row (end at the last column, blanks
        // included), while `select_at` keeps ending at the last character. The copied text is the same.
        assert_eq!(vt.selection_text().as_deref(), Some("hello 日本語"));
        let whole_row = vt.selection_positions().unwrap();
        assert_eq!(whole_row.start, line.unwrap().start);
        assert_eq!(whole_row.end, CellPosition { row: 0, col: 29 });
        assert_eq!(line.unwrap().end, CellPosition { row: 0, col: 10 });
        vt.select_at(Some(CellPosition { row: 1, col: 0 }), "cell").unwrap();
        vt.adjust_selection("right").unwrap();
        assert_eq!(vt.selection_text().as_deref(), Some("se"));
        let frame = vt.frame();
        assert_eq!(frame.rows[1][0].bg, Some(theme().selection_bg));
        assert_eq!(frame.rows[1][1].bg, Some(theme().selection_bg));
        assert_ne!(frame.rows[1][2].bg, Some(theme().selection_bg));
        let selected = vt.selection_positions();
        assert!(vt.select_at(Some(CellPosition { row: 100, col: 0 }), "cell").is_err());
        assert!(vt.select_at(at, "invalid").is_err());
        assert!(vt.adjust_selection("word").is_err());
        assert_eq!(vt.selection_positions(), selected);
        vt.write(b"\x1b[?1049h\x1b[H");
        assert_eq!(vt.cursor_position().row, 0);
        assert_eq!(vt.selection_positions(), None);
        vt.select_at(None, "cell").unwrap();
        vt.adjust_selection("home").unwrap();
        assert_eq!(vt.selection_positions().unwrap().end.row, 0);
    }

    fn finish_search(vt: &mut Vt) {
        for _ in 0..100_000 {
            if vt.search_progress().complete {
                return;
            }
            vt.progress_search();
        }
        panic!("terminal search did not finish incrementally");
    }

    #[test]
    fn terminal_search_matches_case_insensitively_and_wraps_navigation() {
        let mut vt = Vt::new(32, 4);
        vt.write(b"Needle here\r\nnot this\r\nneedle again");
        vt.select(Select::Press, 0, 0, 1.0, 5.0, 10.0, 40.0);
        vt.select(Select::Drag, 5, 0, 60.0, 5.0, 10.0, 40.0);
        vt.select(Select::Release, 5, 0, 60.0, 5.0, 10.0, 40.0);
        let clipboard_selection = vt.selection_text();
        assert!(clipboard_selection.is_some());
        vt.start_search("needle");
        finish_search(&mut vt);

        assert_eq!(vt.search_progress().total, 2);
        assert_eq!(vt.search_progress().selected, None);
        assert_eq!(vt.search_spans.len(), 2);
        assert!(vt.search_spans.iter().all(|span| !span.selected));

        assert!(vt.search_navigate(false));
        assert_eq!(vt.search_progress().selected, Some(0));
        assert!(vt.search_spans.iter().any(|span| span.selected));
        assert_eq!(vt.selection_text(), clipboard_selection, "search doesn't replace the user's copy selection");
        assert!(vt.search_navigate(false));
        assert_eq!(vt.search_progress().selected, Some(1));
        assert!(vt.search_navigate(false));
        assert_eq!(vt.search_progress().selected, Some(0), "next wraps to newest");
        assert!(vt.search_navigate(true));
        assert_eq!(vt.search_progress().selected, Some(1), "previous wraps to oldest");

        vt.clear_search();
        assert_eq!(vt.search_progress(), SearchProgress::default());
        assert!(vt.search_spans.is_empty());
    }

    #[test]
    fn terminal_search_covers_scrollback_and_its_state_is_per_terminal() {
        let mut first = Vt::new(32, 3);
        let mut second = Vt::new(32, 3);
        for line in 0..10 {
            first.write(format!("first-{line}\r\n").as_bytes());
            second.write(format!("second-{line}\r\n").as_bytes());
        }

        first.start_search("first-0");
        second.start_search("second-9");
        finish_search(&mut first);
        finish_search(&mut second);
        assert_eq!(first.search_progress().total, 1);
        assert_eq!(second.search_progress().total, 1);
        assert!(first.search_spans.is_empty(), "old scrollback isn't in the viewport yet");
        let second_spans = second.search_spans.clone();
        assert!(!second_spans.is_empty(), "the second terminal's current match is visible");

        assert!(first.search_navigate(false));
        assert!(!first.search_spans.is_empty(), "selecting a history result scrolls it into view");
        assert!(first.search_spans.iter().all(|span| span.selected));
        assert_eq!(second.search_spans, second_spans, "searching one terminal doesn't draw in another");
    }

    #[test]
    fn search_lines_give_the_text_around_each_match() {
        let mut vt = Vt::new(40, 3);
        for line in 0..8 {
            vt.write(format!("line {line}: alpha beta\r\n").as_bytes());
        }
        vt.write("last: Beta and beta  \r\n".as_bytes());
        vt.start_search("beta");
        finish_search(&mut vt);
        assert_eq!(vt.search_progress().total, 10);
        // Newest first: the two matches of the last line (the later one in the row comes first or second, both
        // carry the same text), then the older lines.
        let lines = vt.search_lines(0, 4);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].index, 0);
        assert_eq!(lines[0].text, "last: Beta and beta");
        assert_eq!(lines[1].text, "last: Beta and beta");
        assert_eq!(lines[0].row, lines[1].row);
        assert_eq!(lines[2].text, "line 7: alpha beta");
        assert_eq!(lines[3].text, "line 6: alpha beta");
        assert!(lines[2].row < lines[0].row && lines[3].row < lines[2].row, "older matches are higher up the history");
        // A window further in; asking beyond the end gives what is left.
        let tail = vt.search_lines(8, 5);
        assert_eq!(tail.iter().map(|l| l.index).collect::<Vec<_>>(), vec![8, 9]);
        assert_eq!(tail[1].text, "line 0: alpha beta");
        // No search, no lines; and the person's selection is not touched.
        vt.select_all();
        let before = vt.selection_text();
        let _ = vt.search_lines(0, 3);
        assert_eq!(vt.selection_text(), before);
        vt.clear_search();
        assert!(vt.search_lines(0, 3).is_empty());
    }

    #[test]
    fn search_select_goes_to_any_match() {
        let mut vt = Vt::new(30, 4);
        for line in 0..20 {
            vt.write(format!("row {line:02} needle\r\n").as_bytes());
        }
        vt.start_search("needle");
        finish_search(&mut vt);
        assert_eq!(vt.search_progress().total, 20);
        assert_eq!(vt.search_progress().selected, None);
        // From nothing selected, to a far one, to a near one, back to the newest, around the end.
        for index in [7, 8, 0, 19, 3, 3, 12] {
            assert!(vt.search_select(index), "select {index}");
            assert_eq!(vt.search_progress().selected, Some(index));
            // The match is drawn: its row is on the screen and marked as the selected one.
            assert!(vt.search_spans.iter().any(|span| span.selected), "select {index} shows");
            assert!(vt.selected_match_row().is_some_and(|row| row < 4), "select {index} has a screen row");
        }
        assert!(!vt.search_select(20), "beyond the end");
        // Not yet complete or no search: nothing happens.
        vt.clear_search();
        assert!(!vt.search_select(0));
    }

    #[test]
    fn a_chosen_row_is_drawn_as_the_selected_match() {
        let mut vt = Vt::new(30, 4);
        for line in 0..20 {
            vt.write(format!("row {line:02} needle\r\n").as_bytes());
        }
        vt.start_search("needle");
        finish_search(&mut vt);
        vt.scroll_to_row(5);
        let selected = |vt: &Vt| -> Vec<u16> {
            vt.search_spans.iter().filter(|span| span.selected).map(|span| span.row).collect()
        };
        assert!(selected(&vt).is_empty(), "nothing is chosen yet");
        // Row 7 of the whole scroll area is the third row of a screen that starts at row 5.
        vt.set_search_focus(Some(7));
        assert_eq!(selected(&vt), vec![2]);
        // A row that is not on the screen draws no selected match, and the others stay drawn plainly.
        vt.set_search_focus(Some(2));
        assert!(selected(&vt).is_empty());
        assert_eq!(vt.search_spans.len(), 4);
        // The choice goes with the screen when it scrolls.
        vt.set_search_focus(Some(7));
        vt.scroll_to_row(6);
        assert_eq!(selected(&vt), vec![1]);
        // Giving the choice back leaves Ghostty's own (none here).
        vt.set_search_focus(None);
        assert!(selected(&vt).is_empty());
    }

    #[test]
    fn selecting_the_selected_match_again_brings_it_back_into_view() {
        let mut vt = Vt::new(30, 4);
        for line in 0..40 {
            vt.write(format!("row {line:02} needle\r\n").as_bytes());
        }
        vt.start_search("needle");
        finish_search(&mut vt);
        // Match 30 (the 31st from the newest) is selected and shown.
        assert!(vt.search_select(30));
        assert!(vt.selected_match_row().is_some());
        // The person scrolls the screen away from it (to the very top of the history).
        vt.scroll_to_row(0);
        assert!(vt.selected_match_row().is_none(), "it is out of sight now");
        // Choosing the same match again has no step to take, but it must show the match again.
        assert!(vt.search_select(30));
        assert!(vt.selected_match_row().is_some(), "it is back in sight");
        // A match that is in sight is left where it is.
        let offset = vt.scrollbar().offset;
        assert!(vt.search_select(30));
        assert_eq!(vt.scrollbar().offset, offset);
    }

    #[test]
    fn terminal_search_highlights_both_cells_of_a_wide_character() {
        let spans = |cols: u16, text: &str, query: &str| {
            let mut vt = Vt::new(cols, 3);
            vt.write(text.as_bytes());
            vt.start_search(query);
            finish_search(&mut vt);
            vt.search_spans.iter().map(|span| (span.row, span.start, span.end)).collect::<Vec<_>>()
        };
        assert_eq!(spans(20, "日本語 ab", "本"), vec![(0, 2, 3)]);
        assert_eq!(spans(20, "日本語 ab", "日本"), vec![(0, 0, 3)]);
        assert_eq!(spans(20, "x😀y", "😀"), vec![(0, 1, 2)]);
        assert_eq!(spans(6, "abcd日", "日"), vec![(0, 4, 5)], "in the last two columns");
        assert_eq!(spans(5, "abcd日", "d日"), vec![(0, 3, 4), (1, 0, 1)], "wrapped to the next row");
        assert_eq!(spans(20, "日本語 ab", "語 a"), vec![(0, 4, 7)], "a narrow end keeps its own cell");
    }

    #[test]
    fn terminal_search_works_on_alternate_screen() {
        let mut vt = Vt::new(60, 6);
        vt.write(b"primary-only line\r\n");
        vt.write(b"\x1b[?1049h");
        vt.write(b"write ~/docs/crb-v3-crop-open-questions.md\r\n");
        vt.write(b"other line\r\n");
        vt.write(b"edit ~/docs/crb-v3-crop-open-questions.md");
        assert!(vt.alt_screen());

        vt.start_search("questions.md");
        finish_search(&mut vt);
        assert_eq!(vt.search_progress().total, 2);
        assert_eq!(vt.search_spans.len(), 2);

        let lines = vt.search_lines(0, 10);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "edit ~/docs/crb-v3-crop-open-questions.md");
        assert_eq!(lines[1].text, "write ~/docs/crb-v3-crop-open-questions.md");

        assert!(vt.search_navigate(false));
        assert_eq!(vt.search_progress().selected, Some(0));
        assert!(vt.search_spans.iter().any(|span| span.selected));
        assert!(vt.search_select(1));
        assert_eq!(vt.search_progress().selected, Some(1));
        assert!(vt.search_spans.iter().any(|span| span.selected));

        // Leaving the alternate screen returns the live search to the primary buffer.
        vt.write(b"\x1b[?1049l");
        assert!(!vt.alt_screen());
        finish_search(&mut vt);
        assert_eq!(vt.search_progress().total, 0);
        assert!(vt.search_lines(0, 10).is_empty());

        // Switching back into the alternate screen while the search stays open picks up alternate-screen output.
        vt.write(b"\x1b[?1049hnew questions.md match");
        assert!(vt.alt_screen());
        finish_search(&mut vt);
        assert_eq!(vt.search_progress().total, 1);
        assert_eq!(vt.search_lines(0, 10)[0].text, "new questions.md match");
    }

    #[test]
    fn scrollback_retains_five_thousand_styled_lines() {
        for cols in [80, 200] {
            let mut vt = Vt::new(cols, 25);
            for line in 1..=5000 {
                vt.write(format!("\x1b[1;31m{line:04}\x1b[0m {}\r\n", "x".repeat(cols as usize - 6)).as_bytes());
            }
            vt.scroll_viewport(-10_000);
            for first in (1..=5000).step_by(25) {
                let frame = vt.frame();
                for (offset, row) in frame.rows.iter().enumerate() {
                    let text: String = row.iter().map(|c| c.text.as_str()).collect();
                    assert!(text.starts_with(&format!("{:04} ", first + offset)), "{cols} columns: {text:?}");
                }
                vt.scroll_viewport(25);
            }
        }
    }

    #[test]
    fn vs16_makes_an_emoji_two_cells_wide() {
        let mut vt = Vt::new(10, 2);
        vt.write("\u{270d}\u{fe0f}!\x1bc\u{270d}\u{fe0f}!".as_bytes());
        let f = vt.frame();
        assert!(f.rows[0][0].wide, "also after a reset");
        assert_eq!(f.rows[0][0].text, "\u{270d}\u{fe0f}");
        assert_eq!(f.rows[0][2].text, "!");
    }

    #[test]
    fn synchronized_output_releases_at_its_deadline() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"before");
        vt.write(b"\x1b[?2026h\r\x1b[Kafter");
        assert!(vt.is_held());
        let text = |frame: Frame| frame.rows[0].iter().map(|c| c.text.as_str()).collect::<String>();
        assert!(text(vt.frame()).starts_with("before"));
        let since = Instant::now() - MAX_HOLD - Duration::from_millis(1);
        vt.shared.held_since = Some(since);
        vt.shared.held_last = since;
        assert_eq!(vt.render_hold_deadline(), Some(since + MAX_HOLD));
        assert!(text(vt.frame()).starts_with("after"));
        assert!(!vt.is_held());
        assert_eq!(vt.render_hold_deadline(), None);
    }

    /// DOGR: a program that keeps writing inside a hold is still drawing, so the hold outlasts `MAX_HOLD` (which
    /// counts quiet time) and ends only at `HOLD_LIMIT`. Pi writes a whole transcript with its pictures in one
    /// hold, and a slow screen must not show it half drawn.
    // TEST:vt[synchronized_output_releases_at_its_deadline]
    #[test]
    fn a_hold_that_is_still_written_to_lasts_up_to_its_hard_limit() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"before");
        vt.write(b"\x1b[?2026h\r\x1b[K");
        let text = |frame: Frame| frame.rows[0].iter().map(|c| c.text.as_str()).collect::<String>();
        // The hold began long ago but the program wrote just now: still held.
        vt.shared.held_since = Some(Instant::now() - MAX_HOLD - Duration::from_millis(500));
        vt.write(b"after");
        assert!(vt.render_hold_deadline().unwrap() > Instant::now() + MAX_HOLD / 2);
        assert!(text(vt.frame()).starts_with("before"));
        // Past the hard limit it ends however fresh the last write is.
        vt.shared.held_since = Some(Instant::now() - HOLD_LIMIT - Duration::from_millis(1));
        vt.write(b"!");
        assert!(vt.render_hold_deadline().unwrap() <= Instant::now());
        assert!(text(vt.frame()).starts_with("after!"));
        assert_eq!(vt.render_hold_deadline(), None);
    }

    #[test]
    fn styled_text_reaches_the_frame() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"hi \x1b[1;31mred\x1b[0m\r\n\xe4\xb8\xad!");
        let f = vt.frame();
        assert_eq!(f.rows.len(), 3);
        let first: String = f.rows[0].iter().map(|c| c.text.as_str()).collect();
        assert!(first.starts_with("hi red"), "{first:?}");
        assert!(f.rows[0][3].bold);
        assert_eq!(f.rows[0][3].fg, theme().palette16[1]);
        assert!(f.rows[1][0].wide);
        assert_eq!(f.rows[1][0].text, "中");
        assert_eq!(f.rows[1][1].text, "");
        assert_eq!(f.rows[1][2].text, "!");
        let c = f.cursor.unwrap();
        assert_eq!((c.x, c.y), (3, 1));
    }

    /// DOGR: added with the move to libghostty-vt 1.0.2, which moved the text attributes into one flag word and
    /// renamed the cursor styles. Both changes compile without any hint when read wrongly (a renamed constant in
    /// a `match` turns into a catch-all binding), so this test is the guard.
    #[test]
    fn every_text_attribute_and_cursor_shape_survives_the_library() {
        let mut vt = Vt::new(20, 3);
        // italic, faint, strikethrough, curly underline, inverse, hidden, each followed by a reset.
        vt.write(b"\x1b[3mi\x1b[0m\x1b[2mf\x1b[0m\x1b[9ms\x1b[0m\x1b[4:3mu\x1b[0m\x1b[7mv\x1b[0m\x1b[8mh\x1b[0mn");
        let f = vt.frame();
        let row = &f.rows[0];
        assert!(row[0].italic && !row[0].bold && !row[0].faint);
        assert!(row[1].faint && !row[1].italic);
        assert!(row[2].strike && !row[2].faint);
        assert_eq!(row[3].underline, Some(Underline::Curly));
        assert!(!row[3].strike);
        assert_eq!(row[4].text, "v");
        assert!(row[4].bg.is_some(), "inverse puts the foreground in the background");
        assert_eq!(row[5].text, "", "hidden text draws nothing");
        assert_eq!(row[6].text, "n");
        assert!(!row[6].italic && !row[6].faint && !row[6].strike && row[6].underline.is_none());

        // DECSCUSR: 2 steady block, 4 steady underline, 6 steady bar.
        for (code, shape) in [(2, CursorShape::Block), (4, CursorShape::Underline), (6, CursorShape::Bar)] {
            vt.write(format!("\x1b[{code} q").as_bytes());
            assert!(vt.frame().cursor.unwrap().shape == shape, "DECSCUSR {code}");
        }
    }

    #[test]
    fn a_frame_reads_again_only_the_rows_that_changed() {
        let mut vt = Vt::new(20, 4);
        // The cursor ends on the last row: the row it leaves counts as changed.
        vt.write(b"one\r\ntwo\r\nthree\r\n");
        let before = vt.frame();
        vt.write(b"\x1b[2;1Hchanged");
        let after = vt.frame();
        let same = |y: usize| Rc::ptr_eq(&before.rows[y], &after.rows[y]);
        assert!(same(0) && same(2), "untouched rows aren't read again");
        assert!(!same(1));
        assert!(after.rows[1].iter().map(|c| c.text.as_str()).collect::<String>().starts_with("changed"));
        vt.write(b"\x1b]4;1;rgb:12/34/56\x1b\\");
        let recolored = vt.frame();
        assert!(!Rc::ptr_eq(&after.rows[0], &recolored.rows[0]), "a palette change reads every row");
    }

    #[test]
    fn resize_queues_a_report_only_when_the_program_requested_it() {
        let mut vt = Vt::new(20, 4);
        vt.resize(30, 5, 9, 18);
        assert!(vt.take_replies().is_empty(), "a shell receives no resize input");
        vt.write(b"\x1b[?2048h");
        assert_eq!(vt.take_replies(), b"\x1b[48;5;30;90;270t", "enabling reports current geometry before pixel mouse input");
        vt.resize(40, 6, 9, 18);
        assert_eq!(vt.take_replies(), b"\x1b[48;6;40;108;360t");
        assert!(vt.take_replies().is_empty(), "the report is sent only once");
        vt.write(b"\x1b[?2048l");
        vt.resize(50, 7, 9, 18);
        assert!(vt.take_replies().is_empty());
    }

    #[test]
    fn text_that_would_vanish_turns_readable() {
        let (ink, white, dark_red) = (Rgb(0x25, 0x27, 0x2c), Rgb(0xff, 0xff, 0xff), Rgb(0x46, 0x1e, 0x20));
        assert_eq!(readable(ink, white, 1.6), ink);
        assert_ne!(readable(ink, dark_red, 1.6), ink);
        assert_eq!(readable(Rgb(0xfa, 0xfa, 0xfa), white, 1.6), Rgb(0x1b, 0x1b, 0x1e));
        // Dim text keeps its color.
        assert_eq!(readable(Rgb(0x7b, 0x7e, 0x87), white, 1.6), Rgb(0x7b, 0x7e, 0x87));
    }

    #[test]
    fn program_colors_are_unchanged_by_default_and_contrast_reloads_live() {
        let mut vt = Vt::new(8, 4);
        let original = theme();
        assert_eq!(original.minimum_contrast, 1.0);
        vt.write(b"\x1b[38;2;215;153;33;48;2;104;157;106m XX  \x1b[0m\r\n\x1b[38;5;178;48;5;72m XX  \x1b[0m\r\n\x1b[33;46m XX  \x1b[0m");
        let expected = [Rgb(215, 153, 33), Rgb(215, 175, 0), original.palette16[3]];
        let before = vt.frame();
        for (row, fg) in before.rows.iter().zip(expected) {
            assert_eq!(row[1].fg, fg);
        }
        vt.set_theme(Theme { minimum_contrast: 1.6, ..original.clone() });
        let adjusted = vt.frame();
        for (i, fg) in expected.iter().enumerate() {
            assert_ne!(adjusted.rows[i][1].fg, *fg);
            assert!(!Rc::ptr_eq(&before.rows[i], &adjusted.rows[i]));
        }
        vt.set_theme(original);
        let restored = vt.frame();
        for (i, fg) in expected.iter().enumerate() {
            assert_eq!(restored.rows[i][1].fg, *fg);
        }
    }

    #[test]
    fn graphics_keep_low_contrast_colors_in_frames() {
        let mut vt = Vt::new(8, 2);
        vt.set_theme(Theme { minimum_contrast: 1.6, ..theme() });
        let fg = Rgb(30, 31, 40);
        for code in (0x2500..=0x259f).chain(0xe0b0..=0xe0d7).chain(0x1fb00..=0x1fbff).chain(0x1cc00..=0x1cebf).chain([0x23fa]) {
            let ch = char::from_u32(code).unwrap();
            vt.write(format!("\x1b[H\x1b[38;2;30;31;40;48;2;32;33;42m{ch}X").as_bytes());
            let frame = vt.frame();
            assert_eq!(frame.rows[0][0].fg, fg, "{code:x}");
            let text = frame.rows[0].iter().find(|c| c.text == "X").unwrap();
            assert_ne!(text.fg, fg, "ordinary text still gets contrast adjustment");
        }
        for code in [0x24ff, 0x25a0, 0xe0af, 0xe0d8, 0x1faff, 0x1fc00, 0x1cbff, 0x1cec0] {
            assert!(!preserves_graphics_color(&char::from_u32(code).unwrap().to_string()), "{code:x}");
        }
    }

    #[test]
    fn repeated_clicks_select_words_then_lines() {
        let mut vt = Vt::new(30, 3);
        vt.write(b"hello world\r\nsecond line");
        for (x, expected) in [(12.0, None), (14.0, Some("hello")), (13.0, Some("hello world"))] {
            vt.select(Select::Press, 1, 0, x, 5.0, 10.0, 60.0);
            vt.select(Select::Release, 1, 0, x, 5.0, 10.0, 60.0);
            assert_eq!(vt.selection_text().as_deref(), expected);
        }
        // A nearby cell outside the pixel tolerance starts a new gesture.
        vt.select(Select::Press, 2, 0, 27.0, 5.0, 10.0, 60.0);
        vt.select(Select::Release, 2, 0, 27.0, 5.0, 10.0, 60.0);
        assert_eq!(vt.selection_text(), None);
    }

    #[test]
    fn keys_follow_the_program_modes() {
        let mut vt = Vt::new(20, 3);
        assert_eq!(vt.encode_key(GHOSTTY_KEY_A, 0, 0, Some("a"), Some('a')), b"a");
        assert_eq!(vt.encode_key(GHOSTTY_KEY_C, GHOSTTY_MODS_CTRL as u16, 0, None, Some('c')), b"\x03");
        assert_eq!(vt.encode_key(GHOSTTY_KEY_ARROW_UP, 0, 0, None, None), b"\x1b[A");
        vt.write(b"\x1b[?1h"); // application cursor keys
        assert_eq!(vt.encode_key(GHOSTTY_KEY_ARROW_UP, 0, 0, None, None), b"\x1bOA");
    }

    #[test]
    fn a_selection_shown_while_dragging_matches_the_rows_it_covers() {
        let mut vt = Vt::new(20, 6);
        vt.write(b"aaaa\r\nbbbb\r\ncccc\r\ndddd\r\neeee\r\n");
        let highlighted = |f: &Frame| f.rows.iter().map(|r| r.iter().any(|c| c.bg == Some(theme().selection_bg))).collect::<Vec<_>>();
        vt.frame();
        vt.select(Select::Press, 0, 0, 1.0, 5.0, 10.0, 20.0);
        for row in 1..5 {
            vt.select(Select::Drag, 2, row, 25.0, row as f32 * 20.0 + 5.0, 10.0, 20.0);
            vt.frame();
        }
        vt.select(Select::Drag, 2, 1, 25.0, 25.0, 10.0, 20.0);
        assert_eq!(highlighted(&vt.frame()), [true, true, false, false, false, false], "back up to row 1");
    }

    #[test]
    fn a_drag_ends_under_the_pointer_with_fractional_cells() {
        // At zoom 1.3 a cell is 9.75 px wide: the selection must end where the
        // pointer is, not run ahead of it as x grows.
        let mut vt = Vt::new(80, 2);
        let line: String = (0..80).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        vt.write(line.as_bytes());
        let cw = 9.75;
        let x = 39.0 * cw + 6.0; // past the middle of column 39
        vt.select(Select::Press, 0, 0, 1.0, 5.0, cw, 40.0);
        vt.select(Select::Drag, 39, 0, x, 5.0, cw, 40.0);
        vt.select(Select::Release, 39, 0, x, 5.0, cw, 40.0);
        assert_eq!(vt.selection_text().as_deref(), Some(&line[..40]));
    }

    #[test]
    fn a_cell_joins_the_drag_only_past_its_middle_with_fractional_cells() {
        // Just before the middle of column 39 (9.75 px cells): 39 stays out. A
        // cell width rounded down to 9 puts the pointer past "the middle" and
        // the highlight flickers between cells as the pointer moves.
        let mut vt = Vt::new(80, 2);
        let line: String = (0..80).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        vt.write(line.as_bytes());
        let cw = 9.75;
        let x = 39.0 * cw + 4.0;
        vt.select(Select::Press, 0, 0, 1.0, 5.0, cw, 40.0);
        vt.select(Select::Drag, 39, 0, x, 5.0, cw, 40.0);
        vt.select(Select::Release, 39, 0, x, 5.0, cw, 40.0);
        assert_eq!(vt.selection_text().as_deref(), Some(&line[..39]));
    }

    #[test]
    fn mouse_reports_the_cell_under_the_pointer_with_fractional_cells() {
        // Programs that take the mouse (pi, vim) get the pointer's cell. At
        // zoom 1.3 a cell is 11.7 px; rounded to 11 the column ran ahead.
        let mut vt = Vt::new(80, 2);
        vt.write(b"\x1b[?1000h\x1b[?1006h");
        let (cw, ch) = (11.7, 30.0);
        let x = 39.0 * cw + 5.0; // inside column 39 (1-based 40)
        let bytes = vt.encode_mouse(GHOSTTY_MOUSE_ACTION_PRESS, Some(GHOSTTY_MOUSE_BUTTON_LEFT), 0, x, 10.0, (80, 2, cw, ch), false);
        assert_eq!(String::from_utf8_lossy(&bytes), "\x1b[<0;40;1M");
    }

    #[test]
    fn mouse_hover_tracks_only_changed_cells_and_respects_button_mode() {
        let mut vt = Vt::new(80, 2);
        let size = (80, 2, 10.0, 20.0);
        vt.write(b"\x1b[?1003h\x1b[?1006h");
        assert_eq!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 15.0, 5.0, size, false), b"\x1b[<35;2;1M");
        assert!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 16.0, 5.0, size, false).is_empty());
        assert_eq!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 25.0, 5.0, size, false), b"\x1b[<35;3;1M");
        vt.write(b"\x1b[?1002h");
        assert!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 35.0, 5.0, size, false).is_empty());
        assert_eq!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, Some(GHOSTTY_MOUSE_BUTTON_LEFT), 0, 35.0, 5.0, size, true), b"\x1b[<32;4;1M");
        vt.write(b"\x1b[?1003h\x1b[?1016h");
        assert_eq!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 15.0, 5.0, size, false), b"\x1b[<35;15;5M");
        assert_eq!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 16.0, 5.0, size, false), b"\x1b[<35;16;5M");
    }

    #[test]
    fn mouse_clicks_do_not_report_same_cell_drags_in_any_cell_encoding() {
        let size = (80, 2, 11.7, 20.0);
        for tracking in [b"\x1b[?1002h".as_slice(), b"\x1b[?1003h"] {
            for format in [b"".as_slice(), b"\x1b[?1005h", b"\x1b[?1006h", b"\x1b[?1015h"] {
                let mut vt = Vt::new(80, 2);
                vt.write(tracking);
                vt.write(format);
                let left = Some(GHOSTTY_MOUSE_BUTTON_LEFT);
                for _ in 0..2 {
                    assert!(!vt.encode_mouse(GHOSTTY_MOUSE_ACTION_PRESS, left, 0, 15.0, 5.0, size, true).is_empty());
                    assert!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 15.0, 5.0, size, true).is_empty());
                    assert!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 16.0, 6.0, size, true).is_empty());
                    assert!(!vt.encode_mouse(GHOSTTY_MOUSE_ACTION_RELEASE, left, 0, 16.0, 6.0, size, false).is_empty());
                    assert!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 16.0, 6.0, size, false).is_empty());
                }
                assert!(!vt.encode_mouse(GHOSTTY_MOUSE_ACTION_PRESS, left, 0, 15.0, 5.0, size, true).is_empty());
                assert!(!vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 25.0, 5.0, size, true).is_empty());
                assert!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 26.0, 6.0, size, true).is_empty());
                // Another button can report at the same cell; press/release are never filtered.
                let right = Some(GHOSTTY_MOUSE_BUTTON_RIGHT);
                assert!(!vt.encode_mouse(GHOSTTY_MOUSE_ACTION_PRESS, right, 0, 25.0, 5.0, size, true).is_empty());
                assert!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, right, 0, 26.0, 6.0, size, true).is_empty());
                assert!(!vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 26.0, 6.0, size, true).is_empty());
                assert!(!vt.encode_mouse(GHOSTTY_MOUSE_ACTION_RELEASE, right, 0, 26.0, 6.0, size, true).is_empty());
            }
        }
    }

    #[test]
    fn button_motion_needs_the_views_press_ownership_gate() {
        let mut vt = Vt::new(80, 2);
        vt.write(b"\x1b[?1002h\x1b[?1006h");
        // Ghostty trusts the event's button even if this pane never saw a press.
        assert_eq!(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, Some(GHOSTTY_MOUSE_BUTTON_LEFT), 0, 35.0, 5.0, (80, 2, 10.0, 20.0), false), b"\x1b[<32;4;1M");
    }

    #[test]
    fn select_all_covers_history_and_screen_from_any_viewport() {
        let mut vt = Vt::new(12, 2);
        vt.write("old 日本語\r\nwrapped abcdefghijklmnop\r\nlast".as_bytes());
        for scroll in [0, -100, 1] {
            vt.scroll_viewport(scroll);
            vt.select_all();
            assert_eq!(vt.selection_text().as_deref(), Some("old 日本語\nwrapped abcdefghijklmnop\nlast"));
            vt.clear_selection();
            assert_eq!(vt.selection_text(), None);
        }
    }

    #[test]
    fn a_range_can_be_selected_without_a_gesture() {
        let mut vt = Vt::new(20, 4);
        vt.write(b"first row\r\nsecond row\r\nthird row");
        // From the 7th cell of row 0 to the 3rd cell of row 2, the end cell included.
        assert!(vt.select_range(Some((CellPosition { row: 0, col: 6 }, CellPosition { row: 2, col: 2 }))));
        assert_eq!(vt.selection_text().as_deref(), Some("row\nsecond row\nthi"));
        // A range outside the screen clears the selection and says so.
        assert!(!vt.select_range(Some((CellPosition { row: 0, col: 0 }, CellPosition { row: 400, col: 0 }))));
        assert_eq!(vt.selection_text(), None);
        // None clears too.
        assert!(vt.select_range(Some((CellPosition { row: 1, col: 0 }, CellPosition { row: 1, col: 5 }))));
        assert!(!vt.select_range(None));
        assert_eq!(vt.selection_text(), None);
    }

    #[test]
    fn select_all_uses_only_the_active_screen() {
        let mut vt = Vt::new(20, 3);
        vt.select_all();
        assert_eq!(vt.selection_text(), None);
        vt.write(b"primary history\r\nprimary screen\x1b[?1049h\x1b[Halt only");
        vt.select_all();
        assert_eq!(vt.selection_text().as_deref(), Some("alt only"));
        vt.write(b"\x1b[?1049l");
        vt.select_all();
        assert_eq!(vt.selection_text().as_deref(), Some("primary history\nprimary screen"));
        vt.select(Select::Press, 0, 0, 2.0, 5.0, 10.0, 60.0);
        assert_eq!(vt.selection_text(), None, "a plain click clears select-all too");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "manual 64 MiB scrollback performance check"]
    fn select_all_large_scrollback() {
        let mut vt = Vt::new(80, 25);
        let bytes = 64usize * 1024 * 1024;
        let lines = usize::MAX;
        unsafe {
            ok(ghostty_terminal_set(vt.term, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, &bytes as *const _ as *const c_void), "scrollback bytes");
            ok(ghostty_terminal_set(vt.term, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES, &lines as *const _ as *const c_void), "scrollback lines");
        }
        let line = format!("{}\r\n", "x".repeat(79));
        for _ in 0..200_000 {
            vt.write(line.as_bytes());
        }
        let memory = || {
            std::fs::read_to_string("/proc/self/status").unwrap().lines()
                .find(|line| line.starts_with("VmRSS:")).unwrap().to_owned()
        };
        let before = memory();
        let started = Instant::now();
        for _ in 0..1000 {
            vt.select_all();
        }
        eprintln!("64 MiB budget, {} rows; 1000 selections: {:?}; RSS before {before}, after {}", vt.scrollbar().total, started.elapsed(), memory());
        let text = vt.selection_text().unwrap();
        assert!(text.starts_with(&"x".repeat(79)));
        assert!(text.trim_end().ends_with(&"x".repeat(79)));
        eprintln!("copy on request: {} bytes", text.len());
    }

    /// Manual check (run with `--release`): what one keystroke costs the screen once the scrollback is full,
    /// compared with a fresh screen. The scrollback is capped (`SCROLLBACK_MAX_LINES`), so the cost must not grow
    /// with how much a program has printed. Not a pass/fail timing test (timings differ per machine); it prints the
    /// numbers: `cargo test --release -p dogr-term typing_cost_with_a_full_scrollback -- --ignored --nocapture`.
    #[test]
    #[ignore = "manual performance check, prints timings"]
    fn typing_cost_with_a_full_scrollback() {
        let line = format!("{}\r\n", "x".repeat(200));
        let measure = |vt: &mut Vt| {
            let started = Instant::now();
            for i in 0..2000u32 {
                // A keystroke's echo plus one drawn frame, the work of one paint after one keypress.
                vt.write(format!("{}", (b'a' + (i % 26) as u8) as char).as_bytes());
                let _ = vt.frame();
                let _ = vt.scrollbar();
            }
            started.elapsed() / 2000
        };
        let mut fresh = Vt::new(200, 50);
        let empty = measure(&mut fresh);
        let mut full = Vt::new(200, 50);
        for _ in 0..200_000 {
            full.write(line.as_bytes());
        }
        let total = full.scrollbar().total;
        let loaded = measure(&mut full);
        // Output while a program is "working": a screenful rewritten in place, as a spinner or a status line does.
        let started = Instant::now();
        for i in 0..500u32 {
            full.write(format!("\x1b[H{}\r\n", i).as_bytes());
            let _ = full.frame();
        }
        let redraw = started.elapsed() / 500;
        eprintln!("per keystroke: fresh screen {empty:?}, full scrollback ({total} rows) {loaded:?}; per status redraw {redraw:?}");
    }

    #[test]
    fn dragging_selects_and_copies_text() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"hello world\r\nsecond");
        vt.select(Select::Press, 0, 0, 2.0, 5.0, 10.0, 60.0);
        vt.select(Select::Drag, 4, 0, 46.0, 5.0, 10.0, 60.0);
        vt.select(Select::Release, 4, 0, 46.0, 5.0, 10.0, 60.0);
        assert_eq!(vt.selection_text().as_deref(), Some("hello"));
        vt.clear_selection();
        assert_eq!(vt.selection_text(), None);
    }

    #[test]
    fn kitty_images_are_stored_placed_and_acknowledged() {
        let mut vt = Vt::new(20, 5);
        vt.resize(20, 5, 8, 16);
        // A 1x1 red PNG, transmitted and displayed, asking for a reply.
        vt.write(b"\x1b_Ga=T,f=100,i=7,q=0;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x1b\\");
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].image, p[0].col, p[0].row), (7, 0, 0));
        assert_eq!(p[0].pixel_geometry(9.75, 20.5), [0.0, 0.0, 1.0, 1.0]);
        let (w, h, bgra) = vt.image_bgra(7, p[0].source).unwrap();
        assert_eq!((w, h), (1, 1));
        assert_eq!(&bgra[..], &[0, 0, 255, 255]);
        let reply = String::from_utf8(vt.take_replies()).unwrap();
        assert!(reply.contains("i=7") && reply.contains("OK"), "{reply:?}");
    }

    /// DOGR: a 1x1 PNG, transmitted and displayed under `id` with no reply.
    fn show_pixel(vt: &mut Vt, id: u32) {
        vt.write(format!("\x1b_Ga=T,f=100,i={id},q=2;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x1b\\").as_bytes());
    }

    /// DOGR: herdr-app#661. A program that redraws inside synchronized output (Pi does it with a picture on
    /// screen) deletes and re-sends its pictures between `?2026h` and `?2026l`. The text is frozen until the
    /// end, so the pictures must be frozen too, or they vanish while the text still shows the old screen.
    // TEST:vt[pictures_hold_still_during_synchronized_output]
    #[test]
    fn pictures_hold_still_during_synchronized_output() {
        let mut vt = Vt::new(20, 5);
        vt.resize(20, 5, 8, 16);
        show_pixel(&mut vt, 7);
        assert_eq!(vt.placements().len(), 1);
        // The redraw starts, takes the picture away and clears the screen; nothing is shown of it yet.
        vt.write(b"\x1b[?2026h\x1b_Ga=d,d=I,i=7,q=2\x1b\\\x1b[2J");
        assert!(vt.render_hold_deadline().is_some());
        assert_eq!(vt.placements().len(), 1, "the picture stays while the text is held");
        // The redraw puts a new picture up, still inside the hold.
        show_pixel(&mut vt, 8);
        assert_eq!(vt.placements().iter().map(|p| p.image).collect::<Vec<_>>(), [7]);
        // The end of the redraw shows all of it at once.
        vt.write(b"\x1b[?2026l");
        assert_eq!(vt.render_hold_deadline(), None);
        assert_eq!(vt.placements().iter().map(|p| p.image).collect::<Vec<_>>(), [8]);
    }

    /// DOGR: the start of the hold may arrive in two pieces, and other modes may come in the same sequence.
    // TEST:vt[pictures_hold_still_during_synchronized_output]
    #[test]
    fn a_hold_that_starts_across_two_writes_or_with_other_modes_still_holds_the_pictures() {
        for pieces in [
            vec![&b"\x1b[?20"[..], &b"26h\x1b_Ga=d,d=I,i=7,q=2\x1b\\"[..]],
            vec![&b"\x1b[?"[..], &b"2026h\x1b_Ga=d,d=I,i=7,q=2\x1b\\"[..]],
            vec![&b"\x1b"[..], &b"[?2026h\x1b_Ga=d,d=I,i=7,q=2\x1b\\"[..]],
            vec![&b"\x1b[?25;2026h\x1b_Ga=d,d=I,i=7,q=2\x1b\\"[..]],
        ] {
            let mut vt = Vt::new(20, 5);
            vt.resize(20, 5, 8, 16);
            show_pixel(&mut vt, 7);
            for piece in &pieces {
                vt.write(piece);
            }
            assert!(vt.render_hold_deadline().is_some(), "{pieces:?}");
            assert_eq!(vt.placements().len(), 1, "{pieces:?}");
            vt.write(b"\x1b[?2026l");
            assert!(vt.placements().is_empty(), "{pieces:?}");
        }
    }

    /// DOGR: a hold that the program never ends is released after `MAX_HOLD`, and then the live pictures show.
    // TEST:vt[pictures_hold_still_during_synchronized_output]
    #[test]
    fn a_hold_that_runs_out_lets_the_live_pictures_show() {
        let mut vt = Vt::new(20, 5);
        vt.resize(20, 5, 8, 16);
        show_pixel(&mut vt, 7);
        vt.write(b"\x1b[?2026h\x1b_Ga=d,d=I,i=7,q=2\x1b\\");
        assert_eq!(vt.placements().len(), 1);
        vt.shared.held_since = Some(Instant::now() - MAX_HOLD - Duration::from_millis(1));
        vt.shared.held_last = Instant::now() - MAX_HOLD - Duration::from_millis(1);
        vt.frame();
        assert!(vt.placements().is_empty());
    }

    fn virtual_image(vt: &mut Vt, id: u32, placement: u32) {
        use base64::Engine;
        let pixels = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 0].repeat(32));
        vt.write(format!("\x1b_Ga=T,U=1,f=24,i={id},p={placement},s=8,v=4,c=8,r=4,q=2;{pixels}\x1b\\").as_bytes());
    }

    fn placeholder(row: usize, col: usize, high: Option<usize>) -> String {
        let marks = ['\u{305}', '\u{30d}', '\u{30e}', '\u{310}', '\u{312}', '\u{33d}', '\u{33e}', '\u{33f}'];
        format!("\u{10eeee}{}{}{}", marks[row], marks[col], high.map(|i| marks[i].to_string()).unwrap_or_default())
    }

    #[test]
    fn kitty_placeholders_resolve_slices_and_scroll_with_their_cells() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        for row in 0..4 {
            for col in 0..8 {
                vt.write(placeholder(row, col, None).as_bytes());
            }
            vt.write(b"\r\n");
        }
        let frame = vt.frame();
        assert!(frame.rows.iter().flat_map(|r| r.iter()).all(|c| c.text.is_empty()));
        // The row slices join into one sprite, so no seams show between rows.
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].image, p[0].col, p[0].row, p[0].width, p[0].height), (7, 0, 0, 64, 32));
        assert_eq!(p[0].source, [0, 0, 8, 4]);
        assert_eq!(p[0].pixel_geometry(9.75, 20.5), [0.0, 0.0, 78.0, 82.0]);
        vt.write(b"\x1b[6;1H\n\n");
        vt.frame();
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].row, p[0].height, p[0].source), (0, 16, [0, 2, 8, 2]));
    }

    #[test]
    fn kitty_placeholders_support_partial_runs_and_omitted_diacritics() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        vt.write(format!("{}\u{10eeee}  {}", placeholder(2, 3, None), placeholder(2, 7, None)).as_bytes());
        let p = vt.placements();
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!((p[0].col, p[0].width, p[0].source), (0, 16, [3, 2, 2, 1]));
        assert_eq!((p[1].col, p[1].width, p[1].source), (4, 8, [7, 2, 1, 1]));
    }

    #[test]
    fn kitty_placeholders_decode_ids_before_theme_and_contrast() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 0x01020304, 0x050607);
        virtual_image(&mut vt, 263, 0);
        let mut theme = vt.theme.clone();
        theme.minimum_contrast = 21.0;
        theme.palette16[7] = Rgb(255, 0, 0);
        vt.set_theme(theme);
        vt.write(b"\x1b[38;2;2;3;4;58;2;5;6;7m");
        vt.write(placeholder(1, 2, Some(1)).as_bytes());
        vt.write(b"\x1b[59;38;2;0;1;7m");
        vt.write(placeholder(3, 4, None).as_bytes());
        vt.frame();
        let p = vt.placements();
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!((p[0].image, p[0].source), (0x01020304, [2, 1, 1, 1]));
        assert_eq!((p[1].image, p[1].source), (263, [4, 3, 1, 1]));
    }

    #[test]
    fn kitty_placeholders_without_images_never_draw_text_or_decorations() {
        let mut vt = Vt::new(20, 6);
        vt.write("\x1b[4;9m\u{10eeee}\u{305}\u{30d}".as_bytes());
        let frame = vt.frame();
        let c = &frame.rows[0][0];
        assert!(c.text.is_empty() && c.underline.is_none() && !c.strike);
        assert!(vt.placements().is_empty());
    }

    #[test]
    fn cells_carry_the_underline_style_and_its_color() {
        let mut vt = Vt::new(20, 6);
        // Every way to ask for each style, one cell each.
        let styles = [
            ("4", Some(Underline::Single)),
            ("4:1", Some(Underline::Single)),
            ("21", Some(Underline::Double)),
            ("4:2", Some(Underline::Double)),
            ("4:3", Some(Underline::Curly)),
            ("4:4", Some(Underline::Dotted)),
            ("4:5", Some(Underline::Dashed)),
            ("4:0", None),
        ];
        for (sgr, _) in styles {
            vt.write(format!("\x1b[{sgr}mx\x1b[0m").as_bytes());
        }
        let frame = vt.frame();
        for (x, (sgr, style)) in styles.into_iter().enumerate() {
            assert_eq!(frame.rows[0][x].underline, style, "SGR {sgr}");
            assert_eq!(frame.rows[0][x].underline_color, None, "SGR {sgr}");
        }
        assert_eq!(frame.rows[0][styles.len()].underline, None);

        // The color in both spellings, from the palette, taken back with 59,
        // and without an underline to draw it.
        vt.write(b"\r\n\x1b[38;2;1;2;3m");
        vt.write(b"\x1b[4:3m\x1b[58:2::255:0:0ma\x1b[58;2;0;255;0mb\x1b[58:5:196mc\x1b[58;5;1md\x1b[59me\x1b[24m\x1b[58:2::255:0:0mf\x1b[0m");
        let frame = vt.frame();
        let colors: Vec<_> = frame.rows[1][..6].iter().map(|c| c.underline_color).collect();
        assert_eq!(colors, [Some(Rgb(255, 0, 0)), Some(Rgb(0, 255, 0)), Some(Rgb(255, 0, 0)), Some(theme().palette16[1]), None, None]);
        assert!(frame.rows[1][..5].iter().all(|c| c.underline == Some(Underline::Curly) && c.fg == Rgb(1, 2, 3)));
        assert_eq!(frame.rows[1][5].underline, None);

        // Reverse video swaps the text's colors, not the underline's.
        vt.write(b"\r\n\x1b[7;4;58:2::9:8:7mr\x1b[0m");
        let c = vt.frame().rows[2][0].clone();
        assert_eq!((c.underline, c.underline_color), (Some(Underline::Single), Some(Rgb(9, 8, 7))));
    }

    #[test]
    fn underline_color_set_before_the_underline_appears_with_it() {
        let mut vt = Vt::new(20, 2);
        // 58 first, no underline yet: the color waits on the style, not the order.
        vt.write(b"\x1b[58:5:196ma\x1b[4:2mb\x1b[24mc\x1b[4md\x1b[58:2::1:2:3me\x1b[0m");
        let frame = vt.frame();
        let cells: Vec<_> = frame.rows[0][..5].iter().map(|c| (c.underline, c.underline_color)).collect();
        let (red, own) = (Some(Rgb(255, 0, 0)), Some(Rgb(1, 2, 3)));
        assert_eq!(cells, [(None, None), (Some(Underline::Double), red), (None, None), (Some(Underline::Single), red), (Some(Underline::Single), own)]);
    }

    #[test]
    fn kitty_placeholder_cache_tracks_writes_resize_and_viewport() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        vt.write(placeholder(0, 0, None).as_bytes());
        let first = vt.placements();
        assert_eq!(first, vt.placements());
        assert!(vt.placements_cache.borrow().is_some());
        vt.resize(20, 6, 16, 16);
        assert!(vt.placements_cache.borrow().is_none());
        assert_eq!(vt.placements()[0].width, 16);
        vt.write(b"\x1b[6;1H\n\n");
        assert!(vt.placements().is_empty());
        vt.scroll_viewport(-2);
        assert_eq!(vt.placements().len(), 1);
        vt.scroll_to_bottom();
        assert!(vt.placements().is_empty());
        vt.scroll_viewport(-2);
        assert_eq!(vt.placements().len(), 1);
        vt.write(b"\x1b_Ga=d,d=I,i=7,q=2\x1b\\");
        assert!(vt.placements().is_empty());
    }

    #[test]
    fn kitty_placeholders_repeat_enlarged_source_pixels_without_holes() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        vt.write(b"\x1b_Ga=T,U=1,f=24,i=7,s=1,v=1,c=4,r=4,q=2;/wAA\x1b\\\x1b[38;5;7m");
        for row in 0..4 {
            for col in 0..4 {
                vt.write(placeholder(row, col, None).as_bytes());
            }
            vt.write(b"\r\n");
        }
        let placements = vt.placements();
        assert_eq!(placements.len(), 4);
        for p in placements {
            assert_eq!(p.source, [0, 0, 1, 1]);
            assert_eq!((p.width, p.height), (32, 8));
        }
    }

    #[test]
    fn kitty_placeholders_use_the_fixed_layer_below_nonnegative_direct_images() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 1);
        vt.write(b"\x1b_Ga=p,U=1,i=7,p=1,c=8,r=4,z=10,q=2\x1b\\\x1b[38;5;7m");
        vt.write(placeholder(0, 0, None).as_bytes());
        vt.write(b"\x1b[H\x1b_Ga=T,f=24,i=8,s=1,v=1,z=1,q=2;/wAA\x1b\\");
        let placements = vt.placements();
        assert_eq!(placements.len(), 2);
        assert_eq!((placements[0].image, placements[0].z), (7, -1));
        assert_eq!((placements[1].image, placements[1].z), (8, 1));
    }

    #[test]
    fn kitty_placeholder_diacritics_match_the_vendored_table() {
        assert_eq!(kitty_placeholder_diacritic_index(0x305), Some(0));
        assert_eq!(kitty_placeholder_diacritic_index(0x1d244), Some(296));
        assert_eq!(kitty_placeholder_diacritic_index(0x301), None);
    }

    #[test]
    fn kitty_placeholders_center_images_without_stretching() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 20);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        vt.write(placeholder(1, 0, None).as_bytes());
        vt.write(placeholder(1, 1, None).as_bytes());
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0].source, [0, 0, 2, 2]);
        assert_eq!((p[0].width, p[0].height, p[0].offset), (16, 16, [0, 4]));
    }

    #[test]
    fn a_marked_cell_names_its_address() {
        let mut vt = Vt::new(20, 4);
        vt.write(b"a \x1b]8;;own:3\x1b\\head\x1b]8;;\x1b\\ b");
        assert_eq!(vt.marked_link(2, 0).as_deref(), Some("own:3"));
        assert_eq!(vt.marked_link(5, 0).as_deref(), Some("own:3"));
        assert_eq!(vt.marked_link(6, 0), None);
        assert_eq!(vt.marked_link(40, 9), None);
    }

    #[test]
    fn the_rows_on_show_and_all_rows_are_read() {
        let mut vt = Vt::new(10, 2);
        vt.write(b"one\r\ntwo\r\nthree\r\nfour");
        assert_eq!(vt.rows_of_text(true), ["one", "two", "three", "four"]);
        assert_eq!(vt.rows_of_text(false), ["three", "four"]);
        vt.scroll_to_row(1);
        assert_eq!(vt.rows_of_text(false), ["two", "three"]);
    }

    #[test]
    fn links_follow_wrapped_lines() {
        let mut vt = Vt::new(20, 4);
        vt.write(b"go https://example.com/a/long/path ok");
        let hit = vt.link_at(5, 1, found).unwrap();
        assert_eq!(hit.target, "https://example.com/a/long/path");
        assert_eq!(hit.spans, vec![(0, 3, 19), (1, 0, 13)]);
        assert_eq!(vt.link_at(1, 0, found), None);
        assert_eq!(vt.link_at(16, 1, found), None);
    }

    #[test]
    fn links_wrapped_out_of_view_keep_their_whole_text() {
        let mut vt = Vt::new(10, 2);
        vt.write(b"https://example.com/abcdefgh");
        // Three rows of link on a two-row screen: the first scrolled away.
        let hit = vt.link_at(2, 0, found).unwrap();
        assert_eq!(hit.target, "https://example.com/abcdefgh");
        assert_eq!(hit.spans, vec![(0, 0, 9), (1, 0, 7)]);
    }

    #[test]
    fn links_join_lines_a_program_broke() {
        let mut vt = Vt::new(20, 4);
        // Broken by the program, as Claude Code does: a newline, then indentation.
        vt.write(b"  see /tmp/abc/de\r\n  fg/x.png ok");
        let whole = |text: &str, at: usize, _| {
            let range = crate::links::find(text, at)?;
            (&text[range.clone()] == "/tmp/abc/defg/x.png").then_some(range)
        };
        for (col, row) in [(8, 0), (3, 1)] {
            let hit = vt.link_at(col, row, whole).unwrap();
            assert_eq!(hit.target, "/tmp/abc/defg/x.png");
            assert_eq!(hit.spans, vec![(0, 6, 16), (1, 2, 9)]);
        }
        // A word ending the line above stays out of it.
        let mut vt = Vt::new(16, 4);
        vt.write(b"> I think when\r\n  /tmp/abc/de\r\n  fg/x.png ok");
        let hit = vt.link_at(3, 1, whole).unwrap();
        assert_eq!(hit.spans, vec![(1, 2, 12), (2, 2, 9)]);
        assert_eq!(vt.link_at(3, 2, whole).unwrap().target, "/tmp/abc/defg/x.png");
        let mut vt = Vt::new(20, 4);
        vt.write(b"  see /tmp/abc/de\r\n  fg/x.png ok");
        // What reads as a link on its own line keeps it unless the join is one.
        let unjoined = |text: &str, at: usize, scan| crate::links::find(text, at).filter(|_| scan == LinkScan::Plain);
        assert_eq!(vt.link_at(8, 0, unjoined).unwrap().target, "/tmp/abc/de");
        assert_eq!(vt.link_at(13, 1, whole), None);
    }

    #[test]
    fn a_resolved_join_wins_over_an_unresolved_match() {
        let mut vt = Vt::new(20, 4);
        vt.write(b"  see /tmp/abc/de\r\n  fg/x.png ok");
        let find = |text: &str, at, scan| {
            let range = crate::links::find(text, at)?;
            (scan == LinkScan::Unresolved || &text[range.clone()] == "/tmp/abc/defg/x.png").then_some(range)
        };
        assert_eq!(vt.link_at(8, 0, find).unwrap().target, "/tmp/abc/defg/x.png");
    }

    #[test]
    fn joined_lines_prefer_the_longest_link() {
        // Broken next to slashes: the first rows name folders that exist.
        let mut vt = Vt::new(15, 4);
        vt.write(b"  /Users/me/ab\r\n  /Workspace/o\r\n  /x.rs end");
        let exists = |text: &str, at: usize, _| {
            let range = crate::links::find(text, at)?;
            ["/Users/me/ab", "/Users/me/ab/Workspace/o", "/Users/me/ab/Workspace/o/x.rs"].contains(&&text[range.clone()]).then_some(range)
        };
        for (col, row) in [(4, 0), (4, 1), (3, 2)] {
            assert_eq!(vt.link_at(col, row, exists).unwrap().target, "/Users/me/ab/Workspace/o/x.rs");
        }
    }

    #[test]
    fn only_rows_reaching_the_edge_join() {
        let exists = |text: &str, at: usize, _| {
            let range = crate::links::find(text, at)?;
            ["src/", "src/vt.rs", "/tmp/ab", "/tmp/ab/cd/x.png"].contains(&&text[range.clone()]).then_some(range)
        };
        // A folder an agent lists, its files below: not one path.
        let mut vt = Vt::new(30, 4);
        vt.write(b"src/\r\n  vt.rs");
        assert_eq!(vt.link_at(1, 0, exists), None);
        assert_eq!(vt.link_at(3, 1, exists), None);
        // A blank line ends what a program broke.
        let mut vt = Vt::new(11, 4);
        vt.write(b"see /tmp/ab\r\n\r\n/cd/x.png");
        assert_eq!(vt.link_at(6, 0, exists).unwrap().target, "/tmp/ab");
    }

    #[test]
    fn joined_lines_tell_find() {
        let mut vt = Vt::new(26, 4);
        vt.write(b"Visit https://example.com\r\n  and then run it");
        // Glued, the URL would take in the word below it.
        assert_eq!(vt.link_at(3, 1, found).unwrap().target, "https://example.comand");
        let unjoined = |text: &str, at: usize, scan| crate::links::find(text, at).filter(|_| scan == LinkScan::Plain);
        assert_eq!(vt.link_at(3, 1, unjoined), None);
        assert_eq!(vt.link_at(8, 0, unjoined).unwrap().target, "https://example.com");
    }

    #[test]
    fn find_last_sees_the_link_returned() {
        let mut vt = Vt::new(6, 4);
        vt.write(b"  xx/a\r\n  b");
        let seen = std::cell::RefCell::new(String::new());
        // Joined, a shorter link than the row's own: the row's wins.
        let find = |text: &str, at: usize, scan| {
            let range = if scan == LinkScan::Joined { at..at + 1 } else { crate::links::word(text, at)? };
            *seen.borrow_mut() = text[range.clone()].to_owned();
            Some(range)
        };
        assert_eq!(vt.link_at(3, 0, find).unwrap().target, "xx/a");
        assert_eq!(*seen.borrow(), "xx/a");
    }

    #[test]
    fn joins_that_leave_the_word_alone_skip_find() {
        let mut vt = Vt::new(13, 4);
        vt.write(b"one two three\r\nfour five six\r\nseven");
        let mut calls = Vec::new();
        assert_eq!(vt.link_at(6, 1, |_: &str, _, scan| { calls.push(scan); None }), None);
        assert_eq!(calls, [LinkScan::Plain, LinkScan::Unresolved]);
    }

    fn found(text: &str, at: usize, _: LinkScan) -> Option<std::ops::Range<usize>> {
        crate::links::find(text, at)
    }

    #[test]
    fn marked_links_open_their_uri() {
        let mut vt = Vt::new(30, 2);
        vt.write(b"see \x1b]8;;https://herdr.dev\x1b\\the docs\x1b]8;;\x1b\\ now");
        let hit = vt.link_at(6, 0, found).unwrap();
        assert_eq!(hit.target, "https://herdr.dev");
        assert_eq!(hit.spans, vec![(0, 4, 11)]);
        assert_eq!(vt.link_at(13, 0, found), None);
    }

    #[test]
    fn osc52_writes_are_decoded_and_bounded() {
        use base64::Engine;
        let mut vt = Vt::new(80, 24);
        vt.write(b"\x1b]52;c;aGVs");
        assert_eq!(vt.take_clipboard(), [None, None]);
        vt.write(b"bG8=\x07");
        assert_eq!(vt.take_clipboard(), [Some("hello".into()), None]);
        vt.write(b"\x1b]52;c;8J+YgA==\x1b\\");
        assert_eq!(vt.take_clipboard(), [Some("😀".into()), None]);
        for selector in b"01234567" {
            vt.write(format!("\x1b]52;{};aGk=\x07", *selector as char).as_bytes());
            assert_eq!(vt.take_clipboard(), [Some("hi".into()), None]);
        }
        vt.write(b"\x1b]52;p;aGk=\x07");
        let expected = if cfg!(target_os = "linux") { Some("hi".into()) } else { None };
        assert_eq!(vt.take_clipboard(), [None, expected]);
        for sequence in [b"\x1b]52;c;?\x07".as_slice(), b"\x1b]52;c;%%%\x07", b"\x1b]52;c;/w==\x07", b"\x1b]52;s;aGk=\x07"] {
            vt.write(sequence);
            assert_eq!(vt.take_clipboard(), [None, None]);
            assert!(vt.take_replies().is_empty());
        }
        let limit = base64::engine::general_purpose::STANDARD.encode(vec![b'x'; MAX_CLIPBOARD_BYTES]);
        vt.write(format!("\x1b]52;c;{limit}\x07").as_bytes());
        assert_eq!(vt.take_clipboard()[0].as_ref().map(String::len), Some(MAX_CLIPBOARD_BYTES));
        let huge = base64::engine::general_purpose::STANDARD.encode(vec![b'x'; MAX_CLIPBOARD_BYTES + 1]);
        vt.write(format!("\x1b]52;c;{huge}\x07").as_bytes());
        assert_eq!(vt.take_clipboard(), [None, None]);
        vt.write(b"\x1b]52;c;b2s=\x07");
        assert_eq!(vt.take_clipboard(), [Some("ok".into()), None]);
        vt.allow_clipboard_write(false);
        vt.write(b"\x1b]52;c;aGk=\x07");
        assert_eq!(vt.take_clipboard(), [None, None]);
        vt.allow_clipboard_write(true);
        vt.write(b"\x1b]52;c;YQ==\x07\x1b]52;c;Yg==\x07");
        assert_eq!(vt.take_clipboard(), [Some("b".into()), None]);
        vt.write(b"\x1b]52;c;YQ==\x07\x1b]52;c;\x07");
        assert_eq!(vt.take_clipboard(), [Some(String::new()), None]);
        vt.write(b"\x1b]52;p;\x1b\\");
        let expected = if cfg!(target_os = "linux") { Some(String::new()) } else { None };
        assert_eq!(vt.take_clipboard(), [None, expected]);
    }

    #[test]
    fn title_is_reported_once() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"\x1b]2;hello\x07");
        assert_eq!(vt.take_title().as_deref(), Some("hello"));
        assert_eq!(vt.take_title(), None);
    }

    #[test]
    fn absolute_scroll_refreshes_search_highlights_across_pages() {
        let mut vt = Vt::new(80, 24);
        vt.write(b"ONLY TOP NEEDLE\r\n");
        for line in 1..=2000 {
            vt.write(format!("nonmatching line {line}\r\n").as_bytes());
        }
        vt.start_search("NEEDLE");
        finish_search(&mut vt);
        assert_eq!(vt.search_progress().total, 1);
        assert!(vt.search_spans.is_empty());

        vt.scroll_to_row(0);
        assert_eq!(vt.search_spans.len(), 1);
        assert_eq!(vt.search_spans[0].row, 0);
        for row in [500, 1000, 1500] {
            vt.scroll_to_row(row);
            assert!(vt.search_spans.is_empty(), "stale highlights at row {row}");
            vt.scroll_to_top();
            assert_eq!(vt.search_spans.len(), 1, "missing top highlight after row {row}");
            assert_eq!(vt.search_spans[0].row, 0);
        }
    }

    #[test]
    fn scroll_to_top_reaches_the_oldest_line_and_bottom_returns() {
        let mut vt = Vt::new(20, 5);
        for line in 1..=50 {
            vt.write(format!("{line:04}\r\n").as_bytes());
        }
        let visible = |vt: &mut Vt| -> Vec<String> {
            vt.frame().rows.iter().map(|row| row.iter().map(|c| c.text.as_str()).collect::<String>()).collect()
        };
        vt.scroll_to_top();
        let top = visible(&mut vt);
        assert!(top[0].starts_with("0001"), "{top:?}");
        vt.scroll_to_bottom();
        let bottom = visible(&mut vt);
        assert!(bottom.iter().any(|row| row.starts_with("0050")), "{bottom:?}");
    }

    /// DOGR: compressing the scrollback keeps every line and the scrollback limit, and the memory the history uses
    /// goes down (libghostty restores a compressed page by itself when it is read).
    // TEST:vt::{compress, memory, compression_activity}
    #[test]
    fn scrollback_compression_keeps_the_text_and_frees_memory() {
        let mut vt = Vt::new(80, 24);
        for line in 0..4000 {
            vt.write(format!("{line:05} the quick brown fox jumps over the lazy dog {line:05}\r\n").as_bytes());
        }
        let before = vt.memory().expect("memory figures");
        if !before.compression_supported {
            assert_eq!(vt.compress(false), Compression::Unsupported);
            return;
        }
        assert_eq!(before.compressed_pages, 0);
        let token = vt.compression_activity();
        // Bounded steps until the pass is finished; a bound on the count keeps a broken library from hanging the test.
        let mut steps = 0;
        loop {
            let step = vt.compress(false);
            if step != Compression::Pending {
                // A finished pass, not "unsupported" (checked above).
                assert_eq!(step, Compression::Complete);
                break;
            }
            steps += 1;
            assert!(steps < 10_000, "compression never finished");
        }
        let after = vt.memory().expect("memory figures");
        assert!(after.compressed_pages > 0, "{after:?}");
        assert!(after.resident_bytes < before.resident_bytes, "{before:?} then {after:?}");
        // The token did not move while the pass ran (compression is not "activity").
        assert_eq!(vt.compression_activity(), token);
        // The oldest line is still there and reads as before.
        vt.scroll_to_row(0);
        let frame = vt.frame();
        let first: String = frame.rows[0].iter().map(|c| c.text.as_str()).collect();
        assert!(first.starts_with("00000 the quick brown fox"), "{first:?}");
        // New output changes the token, so the idle delay would start again.
        vt.scroll_to_bottom();
        vt.write(b"more\r\n");
        assert_ne!(vt.compression_activity(), token);
    }

}
