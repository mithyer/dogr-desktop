//! Small pictures after the `read` line of an agent that has read an image file (pi: `read ../logo.png`).
//!
//! An agent that is asked to look at a picture reads the file; its screen then shows only the line `read <path>` (the
//! picture itself goes to the model, not to the screen). This module finds such lines on the visible screen, takes the
//! picture from the file the line names (on this computer or on the machine the program runs on), and puts a small copy
//! of it into the free cells after the path, inside the block of the line. A click on it opens the usual big preview.
//!
//! Three rules keep it cheap and safe:
//!
//! - **Only the visible screen.** The lines are found in the frame that is being painted, so what is kept follows the
//!   viewport: a picture whose line scrolls out of sight is dropped at once (its pixels and its upload), and one that is
//!   still being loaded when that happens is thrown away when it arrives. Nothing is kept for the scrollback.
//! - **Only small copies.** The file is decoded off the screen's thread and scaled down to [`THUMB_SIDE`] pixels on its
//!   long side; the full file is read again (and dropped again) only when the person clicks.
//! - **Only blank cells.** The picture goes where the block has nothing but its background, so it never hides text. A
//!   line without room gets no picture.
//!
//! The file is found by the text of the line alone; nothing is typed into the program. Reading it is the job of a
//! [`PictureSource`] that the app gives the view (a local one, or one that asks the program's machine).
//!
//! DOGR: new, not from herdr-app.
// TEST:read_pictures::tests (this file); the paint and the click are checked in a real window (docs/design.md, "Pictures an agent reads")

use crate::images::{DrawnImage, render_image};
use crate::pictures::Decoded;
use crate::vt::{Cell, Frame, Rgb};
// Named imports, not a glob: the engine's glob also brings its own `test` attribute, which would replace `#[test]`.
use gpui_kit::{Bounds, Pixels, RenderImage, Size, point, px, size};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

/// The longest side of the copy that is kept for a line, in device pixels. About a block of three rows at a high
/// density; a bigger copy would only cost memory.
pub const THUMB_SIDE: u32 = 384;

/// How many lines on one screen get a picture; the lowest ones win (they are the newest).
pub const MAX_PER_SCREEN: usize = 8;

/// The fewest columns of free room a picture needs (less is a smudge, not a picture).
const MIN_COLS: usize = 4;

/// The fewest rows of free room a picture needs (a picture one row high is an icon nobody can see).
const MIN_ROWS: usize = 2;

/// Space kept free above and below a picture inside its rows, as a share of one row's height (so that it follows the
/// text size). A picture as high as its rows would touch the block's edges.
const INSET_ROWS: f32 = 0.4;

/// The largest width or height of a picture that is decoded, in pixels (a bigger one is refused, not decoded).
const MAX_SIDE: u32 = 20_000;

/// The most memory a decode may ask for, in bytes.
const MAX_ALLOC: u64 = 256 << 20;

/// The longest path that is taken for a path, in characters.
const MAX_PATH: usize = 1024;

/// The file endings that are pictures (what an agent's read tool hands to its model as an image), in lower case.
const ENDINGS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// The agents whose `read` line looks like `read <path>` in a tinted block. Others show nothing.
pub const AGENTS: [&str; 1] = ["pi"];

/// Where the bytes of a picture file come from: this computer's disk, or a program run on the machine the terminal's
/// program runs on. The app makes one for each terminal.
///
/// Both calls block, so they are only made off the screen's thread.
// TEST:read_pictures::tests[a_click_loads_the_whole_picture_again]; the sources of the app have their own tests
pub trait PictureSource: Send + Sync {
    /// Reads a file.
    ///
    /// # Parameters
    /// - `path`: the path as the agent's line shows it (absolute, `~/...` or relative to `folder`).
    /// - `folder`: the program's folder as the core reports it (`~` for home), the base of a relative path.
    ///
    /// # Returns
    /// The bytes of the file, or why it could not be read (missing, too big, no answer from the machine).
    fn read(&self, path: &str, folder: Option<&str>) -> Result<Vec<u8>, String>;
}

/// A picture the program's line names, ready to be read again whole.
pub struct Fetched {
    /// Where the file is read from.
    source: Arc<dyn PictureSource>,
    /// The path as the line shows it.
    path: String,
    /// The program's folder when the line was read.
    folder: Option<String>,
    /// The picture's own size in pixels (it gives the shape and the size limit of the preview).
    pub size: (u32, u32),
}

impl Fetched {
    /// Reads the file again and scales the whole picture to fit a box. Reading and scaling take a while: call it off the
    /// screen's thread.
    ///
    /// # Parameters
    /// - `fit`: the box to fit the picture in, in device pixels (the picture keeps its shape and is never made bigger).
    ///
    /// # Returns
    /// The pixels (BGRA), or why the file could not be read or decoded any more.
    // TEST:read_pictures::tests[a_click_loads_the_whole_picture_again]
    pub fn load(&self, fit: (u32, u32)) -> Result<Decoded, String> {
        let bytes = self.source.read(&self.path, self.folder.as_deref())?;
        decode_fitted(&bytes, fit).map(|(decoded, _)| decoded)
    }
}

/// A line of the screen that names a picture, and the free cells beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    /// The row of the `read` line.
    pub row: usize,
    /// The path as the line shows it, without a line range.
    pub path: String,
    /// The first free column (one blank cell after the end of the path).
    pub col: usize,
    /// The first row of the free area.
    pub top: usize,
    /// How many rows the free area has (at least [`MIN_ROWS`]).
    pub rows: usize,
    /// How many columns the free area has (at least [`MIN_COLS`]).
    pub cols: usize,
}

/// The text of a row with the column each character stands in. A blank cell is a space; the tail half of a wide
/// character is left out (its first half has the character).
///
/// # Parameters
/// - `row`: the cells of a row.
///
/// # Returns
/// Pairs of column and character.
fn row_chars(row: &[Cell]) -> Vec<(usize, char)> {
    let mut out = Vec::with_capacity(row.len());
    let mut skip_tail = false;
    for (col, cell) in row.iter().enumerate() {
        if skip_tail {
            skip_tail = false;
            continue;
        }
        if cell.text.is_empty() {
            out.push((col, ' '));
        } else {
            out.extend(cell.text.chars().map(|c| (col, c)));
        }
        skip_tail = cell.wide;
    }
    out
}

/// Whether a cell has nothing in it.
fn blank(cell: &Cell) -> bool {
    cell.text.trim().is_empty()
}

/// Cuts a line range such as `:20-60` or `:20` off the end of a path.
///
/// # Parameters
/// - `path`: the text after `read `.
///
/// # Returns
/// The path without the range.
fn without_range(path: &str) -> &str {
    let Some((head, tail)) = path.rsplit_once(':') else {
        return path;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let is_range = match tail.split_once('-') {
        Some((from, to)) => digits(from) && digits(to),
        None => digits(tail),
    };
    if is_range { head } else { path }
}

/// Whether a path ends like a picture the agents read.
fn is_picture_path(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(stem, ending)| {
        !stem.is_empty() && ENDINGS.contains(&ending.to_ascii_lowercase().as_str())
    })
}

/// The picture a row names, when the row is a `read` line and nothing else: the word `read` (the title of the tool, in
/// bold or in a tinted block), blanks, and a path that ends like a picture.
///
/// # Parameters
/// - `row`: the cells of a row.
///
/// # Returns
/// The path and the column after its last character, or `None` when the row is not such a line.
// TEST:read_pictures::tests[a_read_line_names_its_picture, other_lines_name_nothing]
fn header_of(row: &[Cell]) -> Option<(String, usize)> {
    // Quick way out: nearly every row of a screen starts with something else, and this runs for every row at every frame.
    if row.iter().find(|cell| !blank(cell))?.text != "r" {
        return None;
    }
    let chars = row_chars(row);
    let first = chars.iter().position(|(_, c)| *c != ' ')?;
    let word: String = chars
        .get(first..first + 4)?
        .iter()
        .map(|(_, c)| *c)
        .collect();
    // The title is bold; a block that holds it is tinted. Plain text that happens to start with "read" is neither.
    let title = &row[chars[first].0];
    if word != "read" || !(title.bold || title.bg.is_some()) {
        return None;
    }
    if chars.get(first + 4).map(|(_, c)| *c) != Some(' ') {
        return None;
    }
    let from = first + 4 + chars[first + 4..].iter().position(|(_, c)| *c != ' ')?;
    let last = chars.iter().rposition(|(_, c)| *c != ' ')?;
    let shown: String = chars[from..=last].iter().map(|(_, c)| *c).collect();
    let path = without_range(&shown);
    if path.is_empty()
        || path.chars().count() > MAX_PATH
        || path.chars().any(char::is_control)
        || !is_picture_path(path)
    {
        return None;
    }
    // The column after the last character: a wide character takes two.
    let (col, _) = chars[last];
    let end = col + if row[col].wide { 2 } else { 1 };
    Some((path.to_owned(), end))
}

/// How many cells from `from` on are blank and have the background `bg` (the block's own).
///
/// # Parameters
/// - `row`: the cells of a row.
/// - `from`: the first column to look at.
/// - `bg`: the background the block has.
///
/// # Returns
/// The length of the run; one cell less when it reaches the edge of the screen (the block's own padding stays free).
fn free_run(row: &[Cell], from: usize, bg: Option<Rgb>) -> usize {
    let run = row
        .iter()
        .skip(from)
        .take_while(|cell| blank(cell) && cell.bg == bg)
        .count();
    if from + run >= row.len() {
        run.saturating_sub(1)
    } else {
        run
    }
}

/// Finds the lines of the screen that name a picture and the room beside each.
///
/// # Parameters
/// - `frame`: the screen as it is painted.
///
/// # Returns
/// The lines, from the top; at most [`MAX_PER_SCREEN`] (the lowest ones when there are more). No two share a row.
// TEST:read_pictures::tests[the_room_is_the_block_beside_the_path, a_line_without_room_gets_no_picture, two_blocks_never_share_a_row, a_real_screen_of_pi_is_read]
pub fn find_anchors(frame: &Frame) -> Vec<Anchor> {
    let rows = &frame.rows;
    let mut anchors: Vec<Anchor> = Vec::new();
    // The last row an earlier anchor uses: the next one starts below it.
    let mut used_to: Option<usize> = None;
    for (y, row) in rows.iter().enumerate() {
        let Some((path, end)) = header_of(row) else {
            continue;
        };
        // The block's own background: the picture goes where nothing but that is.
        let bg = row.get(end).or(row.first()).and_then(|cell| cell.bg);
        // One blank cell stays between the path and the picture.
        let run = |at: usize| free_run(&rows[at], end, bg);
        if run(y) <= MIN_COLS {
            continue;
        }
        let mut top = y;
        let mut bottom = y;
        if y > 0 && used_to.is_none_or(|u| y - 1 > u) && run(y - 1) > MIN_COLS {
            top = y - 1;
        }
        if y + 1 < rows.len() && run(y + 1) > MIN_COLS {
            bottom = y + 1;
        }
        if bottom - top + 1 < MIN_ROWS {
            continue;
        }
        let cols = (top..=bottom).map(run).min().unwrap_or(0).saturating_sub(1);
        if cols < MIN_COLS {
            continue;
        }
        used_to = Some(bottom);
        anchors.push(Anchor {
            row: y,
            path,
            col: end + 1,
            top,
            rows: bottom - top + 1,
            cols,
        });
    }
    if anchors.len() > MAX_PER_SCREEN {
        anchors.drain(..anchors.len() - MAX_PER_SCREEN);
    }
    anchors
}

/// Where a picture goes in the free area of a line.
///
/// # Parameters
/// - `anchor`: the line and its free cells.
/// - `original`: the picture's own size in pixels.
/// - `cell`: one cell in logical pixels.
/// - `scale`: device pixels per logical pixel.
///
/// # Returns
/// The place in logical pixels from the top-left corner of the first cell: at the left of the area, in the middle of
/// its height, with the shape of the picture, and never bigger than the picture itself.
// TEST:read_pictures::tests[a_picture_keeps_its_shape_inside_the_free_area]
pub fn place(
    anchor: &Anchor,
    original: (u32, u32),
    cell: Size<Pixels>,
    scale: f32,
) -> Bounds<Pixels> {
    let (cw, ch) = (f32::from(cell.width), f32::from(cell.height));
    let room_w = cw * anchor.cols as f32;
    let room_h = (ch * (anchor.rows as f32 - 2.0 * INSET_ROWS)).max(1.0);
    let scale = scale.max(0.1);
    // One pixel of the picture on one device pixel is the biggest it gets.
    let (w, h) = (
        original.0.max(1) as f32 / scale,
        original.1.max(1) as f32 / scale,
    );
    let fit = (room_w / w).min(room_h / h).min(1.0);
    let (w, h) = ((w * fit).max(1.0), (h * fit).max(1.0));
    let x = cw * anchor.col as f32;
    let y = ch * anchor.top as f32 + (ch * anchor.rows as f32 - h) / 2.0;
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// The state of one line's picture.
enum Slot {
    /// The file is being read and decoded.
    Loading,
    /// The copy is ready.
    Ready {
        /// The uploaded pixels of the small copy.
        image: Arc<RenderImage>,
        /// What a click needs to read the whole picture.
        fetched: Arc<Fetched>,
    },
    /// The file could not be read or decoded; it is not tried again while its line stays in sight.
    Failed,
}

/// What a line's picture is known by: the program's folder (a relative path means another file in another folder) and
/// the path as shown.
pub type Key = (Option<String>, String);

/// The pictures of the lines that are on the screen.
#[derive(Default)]
pub struct ReadPictures {
    /// One slot for each line in sight, and none for any other.
    slots: HashMap<Key, Slot>,
    /// Uploads that are no longer shown: the window drops them from its atlas ([`ReadPictures::take_gone`]).
    gone: Vec<Arc<RenderImage>>,
}

/// What [`ReadPictures::prepare`] found for a frame.
pub struct Prepared {
    /// The pictures to paint over the text.
    pub drawn: Vec<DrawnImage>,
    /// The files to read now: new lines in sight. Each is answered with [`ReadPictures::arrive`].
    pub to_load: Vec<Key>,
}

impl ReadPictures {
    /// Brings the pictures in line with the lines that are in sight: a line that is gone loses its picture at once, a
    /// new line gets a slot and is reported for loading, a ready one is placed.
    ///
    /// # Parameters
    /// - `anchors`: the lines in sight (from [`find_anchors`]; none when the feature is off).
    /// - `source`: where the files are read from; a [`Fetched`] made now keeps it.
    /// - `folder`: the program's folder as the core reports it.
    /// - `cell`: one cell in logical pixels.
    /// - `scale`: device pixels per logical pixel.
    ///
    /// # Returns
    /// The pictures to paint, and the files to load.
    // TEST:read_pictures::tests[only_the_lines_in_sight_keep_a_picture, a_picture_that_arrives_after_its_line_left_is_thrown_away, a_failed_line_is_not_tried_again_while_it_stays]
    pub fn prepare(
        &mut self,
        anchors: &[Anchor],
        source: Option<&Arc<dyn PictureSource>>,
        folder: Option<&str>,
        cell: Size<Pixels>,
        scale: f32,
    ) -> Prepared {
        let keys: Vec<Key> = anchors
            .iter()
            .map(|a| (folder.map(str::to_owned), a.path.clone()))
            .collect();
        // Whatever is not in sight any more goes now: the pixels and the upload.
        let leaving: Vec<Key> = self
            .slots
            .keys()
            .filter(|k| !keys.contains(k))
            .cloned()
            .collect();
        for key in leaving {
            if let Some(Slot::Ready { image, .. }) = self.slots.remove(&key) {
                self.gone.push(image);
            }
        }
        let mut drawn = Vec::new();
        let mut to_load = Vec::new();
        for (anchor, key) in anchors.iter().zip(keys) {
            match self.slots.get(&key) {
                None => {
                    // Without a source there is nobody to ask: no slot, no picture.
                    if source.is_some() {
                        self.slots.insert(key.clone(), Slot::Loading);
                        to_load.push(key);
                    }
                }
                Some(Slot::Ready { image, fetched }) => {
                    drawn.push(DrawnImage {
                        below: false,
                        bounds: place(anchor, fetched.size, cell, scale),
                        image: image.clone(),
                        image_id: 0,
                        stored: None,
                        fetched: Some(fetched.clone()),
                    });
                }
                Some(Slot::Loading | Slot::Failed) => {}
            }
        }
        Prepared { drawn, to_load }
    }

    /// Takes in the answer of a load.
    ///
    /// # Parameters
    /// - `key`: the line the file was read for.
    /// - `source`: where the file came from (a click reads it again from there).
    /// - `result`: the small copy and the picture's own size, or why it failed.
    ///
    /// # Returns
    /// `true` when the line is still in sight and the screen has to be painted again; an answer for a line that left is
    /// thrown away and returns `false`.
    // TEST:read_pictures::tests[a_picture_that_arrives_after_its_line_left_is_thrown_away]
    pub fn arrive(
        &mut self,
        key: &Key,
        source: Arc<dyn PictureSource>,
        result: Result<(Decoded, (u32, u32)), String>,
    ) -> bool {
        let Some(slot) = self.slots.get_mut(key) else {
            return false;
        };
        if !matches!(slot, Slot::Loading) {
            return false;
        }
        *slot = match result {
            Ok((thumb, original)) => match render_image(thumb) {
                Some(image) => Slot::Ready {
                    image,
                    fetched: Arc::new(Fetched {
                        source,
                        path: key.1.clone(),
                        folder: key.0.clone(),
                        size: original,
                    }),
                },
                None => Slot::Failed,
            },
            Err(error) => {
                tracing::debug!(%error, "a picture an agent read could not be shown");
                Slot::Failed
            }
        };
        true
    }

    /// Takes the uploads that are no longer shown, for the window to drop.
    ///
    /// # Returns
    /// The pictures that left the screen since the last call.
    pub fn take_gone(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.gone)
    }

    /// How many lines have a slot (for tests).
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether no line has a slot (for tests).
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

/// Reads a picture file's bytes and makes the small copy that a line keeps.
///
/// # Parameters
/// - `source`: where the file is read from.
/// - `key`: the line's folder and path.
///
/// # Returns
/// The copy (BGRA) and the picture's own size, or why it failed. Slow: call it off the screen's thread.
// TEST:read_pictures::tests[a_picture_file_becomes_a_small_copy]
pub fn load_thumb(source: &dyn PictureSource, key: &Key) -> Result<(Decoded, (u32, u32)), String> {
    let bytes = source.read(&key.1, key.0.as_deref())?;
    decode_fitted(&bytes, (THUMB_SIDE, THUMB_SIDE))
}

/// Decodes a picture file and scales it down to fit a box.
///
/// # Parameters
/// - `bytes`: the file (PNG, JPEG, GIF, WebP, BMP or TIFF; the first frame of an animation).
/// - `fit`: the box in pixels; the picture keeps its shape and is never made bigger.
///
/// # Returns
/// The pixels (BGRA) and the picture's own size in pixels, or why it could not be decoded (not a picture, or bigger than
/// [`MAX_SIDE`] / [`MAX_ALLOC`]).
// TEST:read_pictures::tests[a_picture_file_becomes_a_small_copy, a_file_that_is_not_a_picture_fails, a_turned_photo_is_shown_upright]
pub fn decode_fitted(bytes: &[u8], fit: (u32, u32)) -> Result<(Decoded, (u32, u32)), String> {
    use image::ImageDecoder;
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    decoder.set_limits(limits).map_err(|e| e.to_string())?;
    // A photo says in its own data how it was held: show it upright, as the person saw it.
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut picture = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    picture.apply_orientation(orientation);
    let original = (picture.width(), picture.height());
    let (box_w, box_h) = (fit.0.max(1), fit.1.max(1));
    if original.0 > box_w || original.1 > box_h {
        picture = picture.resize(box_w, box_h, image::imageops::FilterType::Triangle);
    }
    let rgba = picture.into_rgba8();
    let (width, height) = rgba.dimensions();
    let mut bgra = rgba.into_raw();
    // The engine uploads BGRA: swap red and blue.
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok((
        Decoded {
            width,
            height,
            bgra,
        },
        original,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::Vt;
    use std::sync::Mutex;

    /// A screen of `cols` x `rows` cells that holds the text written to it.
    fn screen(cols: u16, rows: u16, text: &str) -> Frame {
        let mut vt = Vt::new(cols, rows);
        vt.write(text.as_bytes());
        vt.frame()
    }

    /// The bytes that draw one block of pi: a pad row, the `read` line, a pad row, all in the block's background.
    fn block(path: &str, cols: usize) -> String {
        titled("read", path, cols)
    }

    /// Like [`block`], with any word as the bold title (a different tool, or none of pi's).
    fn titled(title: &str, path: &str, cols: usize) -> String {
        let bg = "\x1b[48;2;222;232;222m";
        let pad = format!("{bg}{}\x1b[0m", " ".repeat(cols));
        let line = format!(
            "{bg}\x1b[1m{title}\x1b[22m \x1b[38;2;100;80;200m{path}\x1b[39m{}\x1b[0m",
            " ".repeat(cols.saturating_sub(title.chars().count() + 1 + path.chars().count()))
        );
        format!("{pad}\r\n{line}\r\n{pad}\r\n")
    }

    /// A source that answers from memory and counts its reads.
    struct Fake {
        bytes: Result<Vec<u8>, String>,
        reads: Mutex<Vec<(String, Option<String>)>>,
    }

    impl PictureSource for Fake {
        fn read(&self, path: &str, folder: Option<&str>) -> Result<Vec<u8>, String> {
            self.reads
                .lock()
                .unwrap()
                .push((path.to_owned(), folder.map(str::to_owned)));
            self.bytes.clone()
        }
    }

    /// A PNG of `w` x `h` pixels, all one colour.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let buf = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 20, 255]));
        buf.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn fake(bytes: Result<Vec<u8>, String>) -> Arc<Fake> {
        Arc::new(Fake {
            bytes,
            reads: Mutex::new(Vec::new()),
        })
    }

    fn cell() -> Size<Pixels> {
        size(px(8.0), px(16.0))
    }

    #[test]
    fn a_read_line_names_its_picture() {
        let frame = screen(60, 6, &block("../app/logo.png", 60));
        let found = find_anchors(&frame);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "../app/logo.png");
        assert_eq!(found[0].row, 1);
        // A line range after the path is not part of it, and the ending is read in any case.
        let frame = screen(60, 6, &block("~/Shots/Scene.JPG:1-20", 60));
        assert_eq!(find_anchors(&frame)[0].path, "~/Shots/Scene.JPG");
        // A path with spaces and a path with wide characters.
        let frame = screen(60, 6, &block("/tmp/my photo.webp", 60));
        assert_eq!(find_anchors(&frame)[0].path, "/tmp/my photo.webp");
        let frame = screen(60, 6, &block("/tmp/图片.png", 60));
        let found = find_anchors(&frame);
        assert_eq!(found[0].path, "/tmp/图片.png");
        // "read " takes 5 columns and the path 13 (two of its characters are wide): the path ends at column 18 and
        // the picture starts one blank cell after it.
        assert_eq!(found[0].col, 19);
    }

    #[test]
    fn other_lines_name_nothing() {
        // Plain text that starts with "read" is no tool title: no bold, no block.
        let plain = screen(60, 3, "read ../logo.png\r\n");
        assert!(find_anchors(&plain).is_empty());
        // A different title; a title that only starts with the word.
        for title in ["write", "reader", "edit"] {
            let frame = screen(60, 4, &titled(title, "../logo.png", 60));
            assert!(find_anchors(&frame).is_empty(), "{title}");
        }
        // Not a picture; a picture that is not at the end of the line; a title with nothing after it.
        for path in [
            "../notes.txt",
            "../logo.png and more words",
            "logo",
            ".png",
            "",
        ] {
            let frame = screen(60, 4, &block(path, 60));
            assert!(find_anchors(&frame).is_empty(), "{path}");
        }
    }

    #[test]
    fn the_room_is_the_block_beside_the_path() {
        let frame = screen(60, 6, &block("a/logo.png", 60));
        let anchor = &find_anchors(&frame)[0];
        // The block is three rows: the pad above, the line, the pad below.
        assert_eq!((anchor.top, anchor.rows), (0, 3));
        // After "read a/logo.png" (15 columns) comes one blank cell, then the room up to the last column but one.
        assert_eq!(anchor.col, 16);
        assert_eq!(anchor.cols, 60 - 1 - 16);
    }

    #[test]
    fn a_line_without_room_gets_no_picture() {
        // A path that fills the row leaves nothing beside it.
        let long = format!("{}.png", "x".repeat(54));
        let frame = screen(60, 6, &block(&long, 60));
        assert!(find_anchors(&frame).is_empty());
        // The pad rows hold text (another block's words): the picture only takes the rows that are free, and a single row
        // is not enough.
        let busy = format!(
            "\x1b[48;2;222;232;222m{}\x1b[0m\r\n\x1b[48;2;222;232;222m\x1b[1mread\x1b[22m a.png{}\x1b[0m\r\n\x1b[48;2;222;232;222m{}\x1b[0m\r\n",
            "text ".repeat(12),
            " ".repeat(40),
            "text ".repeat(12),
        );
        assert!(find_anchors(&screen(60, 4, &busy)).is_empty());
    }

    #[test]
    fn two_blocks_never_share_a_row() {
        // Two blocks with no row between them: the pad row between the lines belongs to the first.
        let frame = screen(
            60,
            8,
            &format!("{}{}", block("a.png", 60), block("b.png", 60)),
        );
        let found = find_anchors(&frame);
        assert_eq!(found.len(), 2);
        assert!(found[0].top + found[0].rows <= found[1].top);
    }

    #[test]
    fn a_picture_keeps_its_shape_inside_the_free_area() {
        let anchor = Anchor {
            row: 1,
            path: "a.png".into(),
            col: 16,
            top: 0,
            rows: 3,
            cols: 40,
        };
        // A wide picture is limited by the height (three rows, less the insets), at one device pixel per pixel or less.
        let b = place(&anchor, (800, 400), cell(), 2.0);
        assert!((f32::from(b.size.width) / f32::from(b.size.height) - 2.0).abs() < 0.01);
        assert!((f32::from(b.size.height) - (48.0 - 2.0 * 0.4 * 16.0)).abs() < 0.01);
        assert_eq!(f32::from(b.origin.x), 8.0 * 16.0);
        // Centred in the three rows.
        let free = 48.0 - f32::from(b.size.height);
        assert!((f32::from(b.origin.y) - free / 2.0).abs() < 0.01);
        // A tiny picture is not made bigger than its own pixels.
        let b = place(&anchor, (20, 10), cell(), 2.0);
        assert_eq!(
            (f32::from(b.size.width), f32::from(b.size.height)),
            (10.0, 5.0)
        );
        // A very wide picture is limited by the width.
        let b = place(&anchor, (4000, 100), cell(), 1.0);
        assert!((f32::from(b.size.width) - 8.0 * 40.0).abs() < 0.01);
    }

    #[test]
    fn a_picture_file_becomes_a_small_copy() {
        let (thumb, original) = decode_fitted(&png(1000, 500), (THUMB_SIDE, THUMB_SIDE)).unwrap();
        assert_eq!(original, (1000, 500));
        assert_eq!((thumb.width, thumb.height), (THUMB_SIDE, THUMB_SIDE / 2));
        assert_eq!(thumb.bgra.len(), (thumb.width * thumb.height * 4) as usize);
        // BGRA: the red picture has its red in the third byte.
        assert_eq!(&thumb.bgra[..4], &[20, 30, 200, 255]);
        // A small picture stays as it is.
        let (small, _) = decode_fitted(&png(30, 20), (THUMB_SIDE, THUMB_SIDE)).unwrap();
        assert_eq!((small.width, small.height), (30, 20));
        // Other formats decode too.
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(64, 32, image::Rgb([10, 200, 10]))
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(decode_fitted(&jpeg, (16, 16)).unwrap().1, (64, 32));
    }

    #[test]
    fn a_file_that_is_not_a_picture_fails() {
        assert!(decode_fitted(b"definitely not a picture", (64, 64)).is_err());
        assert!(decode_fitted(&[], (64, 64)).is_err());
    }

    #[test]
    fn a_turned_photo_is_shown_upright() {
        // A JPEG 64 wide and 32 high that says "turn me a quarter" (EXIF orientation 6) is 32 wide and 64 high.
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(64, 32, image::Rgb([10, 200, 10]))
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        // The EXIF block goes right after the start-of-image marker.
        let exif: Vec<u8> = [
            &b"\xff\xe1\x00\x22Exif\x00\x00"[..],
            // Little-endian TIFF header, one entry: orientation (0x0112), short, count 1, value 6.
            &b"II*\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00"[..],
        ]
        .concat();
        let mut turned = jpeg[..2].to_vec();
        turned.extend_from_slice(&exif);
        turned.extend_from_slice(&jpeg[2..]);
        let (thumb, original) = decode_fitted(&turned, (500, 500)).unwrap();
        assert_eq!(original, (32, 64));
        assert_eq!((thumb.width, thumb.height), (32, 64));
    }

    /// A frame of one `read` block, as the first call of a test needs it.
    fn one_line() -> (Vec<Anchor>, Frame) {
        let frame = screen(60, 6, &block("a/logo.png", 60));
        (find_anchors(&frame), frame)
    }

    #[test]
    fn only_the_lines_in_sight_keep_a_picture() {
        let (anchors, _) = one_line();
        let source: Arc<dyn PictureSource> = fake(Ok(png(100, 50)));
        let mut cache = ReadPictures::default();
        // The first frame: a slot, a load, nothing to draw yet.
        let first = cache.prepare(&anchors, Some(&source), Some("~/work"), cell(), 2.0);
        assert!(first.drawn.is_empty());
        assert_eq!(
            first.to_load,
            vec![(Some("~/work".to_owned()), "a/logo.png".to_owned())]
        );
        // The same line on the next frame is not loaded twice.
        assert!(
            cache
                .prepare(&anchors, Some(&source), Some("~/work"), cell(), 2.0)
                .to_load
                .is_empty()
        );
        // The answer comes: the picture is drawn, with the whole file behind it for a click.
        let key = first.to_load[0].clone();
        let result = load_thumb(source.as_ref(), &key);
        assert!(cache.arrive(&key, source.clone(), result));
        let shown = cache.prepare(&anchors, Some(&source), Some("~/work"), cell(), 2.0);
        assert_eq!(shown.drawn.len(), 1);
        let fetched = shown.drawn[0].fetched.as_ref().unwrap();
        assert_eq!(fetched.size, (100, 50));
        assert!(!shown.drawn[0].below);
        // The line scrolls out of sight: the slot and the upload go at once, and the upload is handed over.
        let gone = cache.prepare(&[], Some(&source), Some("~/work"), cell(), 2.0);
        assert!(gone.drawn.is_empty() && gone.to_load.is_empty());
        assert!(cache.is_empty());
        let handed = cache.take_gone();
        assert_eq!(handed.len(), 1);
        assert!(Arc::ptr_eq(&handed[0], &shown.drawn[0].image));
        assert!(cache.take_gone().is_empty(), "handed over once");
    }

    #[test]
    fn a_picture_that_arrives_after_its_line_left_is_thrown_away() {
        let (anchors, _) = one_line();
        let source: Arc<dyn PictureSource> = fake(Ok(png(100, 50)));
        let mut cache = ReadPictures::default();
        let key = cache
            .prepare(&anchors, Some(&source), None, cell(), 1.0)
            .to_load[0]
            .clone();
        // The line leaves before the file is read.
        cache.prepare(&[], Some(&source), None, cell(), 1.0);
        let result = load_thumb(source.as_ref(), &key);
        assert!(
            !cache.arrive(&key, source.clone(), result),
            "no repaint for a line that is gone"
        );
        assert!(cache.is_empty(), "nothing is kept for it");
        assert!(cache.take_gone().is_empty());
    }

    #[test]
    fn a_failed_line_is_not_tried_again_while_it_stays() {
        let (anchors, _) = one_line();
        let source: Arc<dyn PictureSource> = fake(Err("no such file".into()));
        let mut cache = ReadPictures::default();
        let key = cache
            .prepare(&anchors, Some(&source), None, cell(), 1.0)
            .to_load[0]
            .clone();
        let result = load_thumb(source.as_ref(), &key);
        assert!(result.is_err());
        cache.arrive(&key, source.clone(), result);
        // It shows nothing and asks for nothing, frame after frame.
        for _ in 0..3 {
            let frame = cache.prepare(&anchors, Some(&source), None, cell(), 1.0);
            assert!(frame.drawn.is_empty() && frame.to_load.is_empty());
        }
        // Once the line has left, it is tried again when it comes back.
        cache.prepare(&[], Some(&source), None, cell(), 1.0);
        assert_eq!(
            cache
                .prepare(&anchors, Some(&source), None, cell(), 1.0)
                .to_load
                .len(),
            1
        );
    }

    #[test]
    fn without_a_source_nothing_is_asked() {
        let (anchors, _) = one_line();
        let mut cache = ReadPictures::default();
        let frame = cache.prepare(&anchors, None, None, cell(), 1.0);
        assert!(frame.drawn.is_empty() && frame.to_load.is_empty());
        assert!(cache.is_empty());
    }

    #[test]
    fn a_click_loads_the_whole_picture_again() {
        let (anchors, _) = one_line();
        let fake = fake(Ok(png(1200, 600)));
        let source: Arc<dyn PictureSource> = fake.clone();
        let mut cache = ReadPictures::default();
        let key = cache
            .prepare(&anchors, Some(&source), Some("/work"), cell(), 1.0)
            .to_load[0]
            .clone();
        let result = load_thumb(source.as_ref(), &key);
        cache.arrive(&key, source.clone(), result);
        let shown = cache.prepare(&anchors, Some(&source), Some("/work"), cell(), 1.0);
        let fetched = shown.drawn[0].fetched.clone().unwrap();
        // The click asks for the picture at the size of the preview: read again, from the same place, with the same folder.
        let whole = fetched.load((900, 900)).unwrap();
        assert_eq!((whole.width, whole.height), (900, 450));
        let reads = fake.reads.lock().unwrap();
        assert_eq!(reads.len(), 2);
        assert_eq!(
            reads[1],
            ("a/logo.png".to_owned(), Some("/work".to_owned()))
        );
    }

    #[test]
    fn a_real_screen_of_pi_is_read() {
        // What pi draws for a collapsed `read` of a picture, the way the screen of the program gives it (bold title,
        // coloured path, one tinted block with a pad row above and below), in a window of 80 columns.
        let text = format!(
            "some earlier text\r\n\r\n{}\r\nthe answer\r\n",
            block(
                "../app-ios/Herdogr/Design/dogr-head/p3-original-head.png",
                80
            )
        );
        let frame = screen(80, 10, &text);
        let found = find_anchors(&frame);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].row, 3);
        assert_eq!((found[0].top, found[0].rows), (2, 3));
        assert_eq!(
            found[0].path,
            "../app-ios/Herdogr/Design/dogr-head/p3-original-head.png"
        );
    }
}
