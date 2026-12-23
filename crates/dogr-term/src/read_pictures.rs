//! Small pictures after the `read` line of an agent that has read an image file (pi: `read ../logo.png`).
//!
//! An agent that is asked to look at a picture reads the file; its screen then shows only the line `read <path>` (the
//! picture itself goes to the model, not to the screen). This module finds such lines on the visible screen, takes the
//! picture from the file the line names (on this computer or on the machine the program runs on), and puts a small copy
//! of it into the free cells after the path, inside the block of the line. A click on the block opens the usual big
//! preview. While the pointer rests on the block, a larger copy shows under it (the small one steps aside) and the
//! line is underlined.
//!
//! Three rules keep it cheap and safe:
//!
//! - **Only the visible screen.** The lines are found in the frame that is being painted, so what is kept follows the
//!   viewport: a picture whose line scrolls out of sight is dropped at once (its pixels and its upload), and one that is
//!   still being loaded when that happens is thrown away when it arrives. Nothing is kept for the scrollback.
//! - **Only small copies.** The file is decoded off the screen's thread and scaled down to [`THUMB_SIDE`] pixels on its
//!   long side; the full file is read again (and dropped again) only when the person clicks. The larger copy of the
//!   hover is made the same way, for the one line under the pointer only, after the pointer has rested there for
//!   [`HOVER_DWELL`], and dropped when the pointer leaves.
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
use gpui_kit::{Bounds, Pixels, Point, RenderImage, Size, point, px, size};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The longest side of the copy that is kept for a line, in device pixels. About a block of three rows at a high
/// density; a bigger copy would only cost memory.
pub const THUMB_SIDE: u32 = 384;

/// Safety cap on how many `read` lines on one screen get a picture; the lowest ones win (they are the newest).
/// Normal windows fit far fewer lines because each block is at least two rows tall, so all visible `read` lines are
/// kept while degenerate huge screens stay bounded.
// TEST:read_pictures::tests[find_anchors_keeps_more_than_eight_lines_up_to_the_screen_cap]
pub const MAX_PER_SCREEN: usize = 64;

/// How many thumbnail reads may run at once per terminal view, so a screen full of `read` lines (especially on a
/// remote machine over `machine.exec`) loads smoothly without flooding the connection or thread pool.
// TEST:read_pictures::tests[concurrent_loads_are_capped_newest_first_and_drain_on_arrival, a_departed_load_still_unblocks_queued_lines]
pub const MAX_CONCURRENT_LOADS: usize = 4;

/// The fewest columns of free room a picture needs (less is a smudge, not a picture).
const MIN_COLS: usize = 4;

/// The fewest rows of free room a picture needs (a picture one row high is an icon nobody can see).
const MIN_ROWS: usize = 2;

/// Space kept free above and below a picture inside its rows, as a share of one row's height (so that it follows the
/// text size). A picture as high as its rows would touch the block's edges.
const INSET_ROWS: f32 = 0.4;

/// The biggest box of the larger picture that shows under a line the pointer rests on, in logical pixels.
pub const HOVER_BOX: (f32, f32) = (360.0, 240.0);

/// How long the pointer must rest on a line before its larger picture is asked for: moving across a screen must not
/// read a file for every line it passes.
pub const HOVER_DWELL: Duration = Duration::from_millis(250);

/// Space between a line's block and the larger picture, as a share of one row's height.
const HOVER_GAP_ROWS: f32 = 0.25;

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
    /// The first column of the line's text (the `read` word): the underline of a hovered line starts here.
    pub from: usize,
    /// The column after the last character of the line's text (the path, with its line range if it has one).
    pub to: usize,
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
/// The path, the column of the title's first character and the column after the path's last character, or `None`
/// when the row is not such a line.
// TEST:read_pictures::tests[a_read_line_names_its_picture, other_lines_name_nothing]
fn header_of(row: &[Cell]) -> Option<(String, usize, usize)> {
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
    Some((path.to_owned(), chars[first].0, end))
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
        let Some((path, from, end)) = header_of(row) else {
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
            from,
            to: end,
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

/// The line whose block is under a point.
///
/// # Parameters
/// - `anchors`: the lines in sight (from [`find_anchors`]).
/// - `grid`: where the screen's cells are, in window pixels.
/// - `cell`: one cell in logical pixels.
/// - `position`: the pointer, in window pixels.
///
/// # Returns
/// The line, or `None` when the point is outside the grid or on a row that no block of a line covers. The block is
/// the free area's rows (the `read` line and the pad rows beside the picture), across the whole width.
// TEST:read_pictures::tests[the_pointer_finds_the_block_of_a_line]
pub fn anchor_at(
    anchors: &[Anchor],
    grid: Bounds<Pixels>,
    cell: Size<Pixels>,
    position: Point<Pixels>,
) -> Option<&Anchor> {
    if !grid.contains(&position) {
        return None;
    }
    let row = (f32::from(position.y - grid.origin.y) / f32::from(cell.height).max(1.0)).floor();
    let row = row.max(0.0) as usize;
    anchors
        .iter()
        .find(|a| (a.top..a.top + a.rows).contains(&row))
}

/// What a line's picture is known by.
///
/// # Parameters
/// - `folder`: the program's folder as the core reports it.
/// - `anchor`: the line.
///
/// # Returns
/// The key of the line.
pub fn key_of(folder: Option<&str>, anchor: &Anchor) -> Key {
    (folder.map(str::to_owned), anchor.path.clone())
}

/// Where the larger picture of a hovered line goes: under the line's block, at the left, and above it when there is
/// not enough room below.
///
/// # Parameters
/// - `anchor`: the line.
/// - `original`: the picture's own size in pixels.
/// - `cell`: one cell in logical pixels.
/// - `scale`: device pixels per logical pixel.
/// - `area`: the size of the screen's cells, in logical pixels (the picture stays inside it).
///
/// # Returns
/// The place in logical pixels from the top-left corner of the first cell. The picture keeps its shape, is at most
/// [`HOVER_BOX`], never bigger than its own pixels, and is made smaller when neither side has room for it.
// TEST:read_pictures::tests[the_larger_picture_goes_under_the_line_or_above_it]
pub fn place_hover(
    anchor: &Anchor,
    original: (u32, u32),
    cell: Size<Pixels>,
    scale: f32,
    area: Size<Pixels>,
) -> Bounds<Pixels> {
    let (cw, ch) = (f32::from(cell.width), f32::from(cell.height));
    let (area_w, area_h) = (f32::from(area.width), f32::from(area.height));
    let scale = scale.max(0.1);
    let gap = ch * HOVER_GAP_ROWS;
    let below = (area_h - ch * (anchor.top + anchor.rows) as f32 - gap).max(0.0);
    let above = (ch * anchor.top as f32 - gap).max(0.0);
    // A cell of margin at each side; a picture is shown at one device pixel per pixel or less.
    let max_w = (area_w - 2.0 * cw).clamp(1.0, HOVER_BOX.0);
    let (w, h) = (
        original.0.max(1) as f32 / scale,
        original.1.max(1) as f32 / scale,
    );
    let fit = (max_w / w).min(HOVER_BOX.1 / h).min(1.0);
    let (mut w, mut h) = (w * fit, h * fit);
    // Below is the place; above only when the picture does not fit below and fits above (or above has more room).
    let on_top = h > below && (h <= above || above > below);
    let room = if on_top { above } else { below };
    if h > room {
        let shrink = room.max(1.0) / h;
        (w, h) = (w * shrink, h * shrink);
    }
    let (w, h) = (w.max(1.0), h.max(1.0));
    let x = cw.min((area_w - w).max(0.0));
    let y = if on_top {
        ch * anchor.top as f32 - gap - h
    } else {
        ch * (anchor.top + anchor.rows) as f32 + gap
    };
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// The state of one line's picture.
enum Slot {
    /// Waiting in [`ReadPictures::queue`] for a concurrency slot to open up.
    Queued,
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

/// The state of the larger picture of the line the pointer rests on.
enum Big {
    /// The pointer has not rested long enough yet, or the line's small picture is not ready.
    Waiting,
    /// The file is being read and decoded.
    Loading,
    /// The picture is ready (uploaded).
    Ready(Arc<RenderImage>),
    /// The file could not be read or decoded; it is not tried again while the pointer stays.
    Failed,
}

/// The line the pointer rests on.
struct Hover {
    /// The line.
    key: Key,
    /// When the pointer came to it.
    since: Instant,
    /// Its larger picture.
    big: Big,
}

/// What to do next about the larger picture of the hovered line (from [`ReadPictures::big_step`]).
pub enum BigStep {
    /// Nothing: no line is hovered, its picture is on the way or ready, or it failed.
    Idle,
    /// Look again after this long (the pointer has not rested long enough).
    Wait(Duration),
    /// Read this file now, off the screen's thread, and answer with [`ReadPictures::arrive_big`].
    Load(Key, Arc<Fetched>),
}

/// The pictures of the lines that are on the screen.
#[derive(Default)]
pub struct ReadPictures {
    /// One slot for each line in sight, and none for any other.
    slots: HashMap<Key, Slot>,
    /// Keys with a background thumbnail read currently running (including ones that scrolled out while reading), used
    /// to cap concurrent reads at [`MAX_CONCURRENT_LOADS`] and avoid duplicating a read if a line scrolls right back.
    in_flight: HashSet<Key>,
    /// Visible queued keys in load priority order (hovered line first, then lowest / newest lines first).
    queue: VecDeque<Key>,
    /// The line the pointer rests on, with its larger picture; at most one.
    hover: Option<Hover>,
    /// Uploads that are no longer shown: the window drops them from its atlas ([`ReadPictures::take_gone`]).
    gone: Vec<Arc<RenderImage>>,
}

/// What [`ReadPictures::prepare`] found for a frame.
pub struct Prepared {
    /// The pictures to paint over the text.
    pub drawn: Vec<DrawnImage>,
    /// The files to read now: up to [`MAX_CONCURRENT_LOADS`] concurrent reads across the view, ordered newest-first
    /// (with the hovered line prioritized first). Each is answered with [`ReadPictures::arrive`].
    pub to_load: Vec<Key>,
}

impl ReadPictures {
    /// Brings the pictures in line with the lines that are in sight: a line that is gone loses its picture at once, a
    /// new line is queued or started up to [`MAX_CONCURRENT_LOADS`], and a ready one is placed.
    ///
    /// # Parameters
    /// - `anchors`: the lines in sight (from [`find_anchors`]; none when the feature is off).
    /// - `source`: where the files are read from; a [`Fetched`] made now keeps it.
    /// - `folder`: the program's folder as the core reports it.
    /// - `cell`: one cell in logical pixels.
    /// - `scale`: device pixels per logical pixel.
    ///
    /// # Returns
    /// The pictures to paint, and the files to start loading now.
    // TEST:read_pictures::tests[only_the_lines_in_sight_keep_a_picture, a_picture_that_arrives_after_its_line_left_is_thrown_away, a_failed_line_is_not_tried_again_while_it_stays, concurrent_loads_are_capped_newest_first_and_drain_on_arrival, a_line_that_scrolls_away_and_back_reuses_its_in_flight_load, a_hovered_queued_line_jumps_to_the_front_of_the_load_queue]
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
        let visible: HashSet<&Key> = keys.iter().collect();
        // Whatever is not in sight any more goes now: the pixels and the upload.
        let leaving: Vec<Key> = self
            .slots
            .keys()
            .filter(|k| !visible.contains(k))
            .cloned()
            .collect();
        for key in leaving {
            if let Some(Slot::Ready { image, .. }) = self.slots.remove(&key) {
                self.gone.push(image);
            }
        }
        let mut drawn = Vec::new();
        for (anchor, key) in anchors.iter().zip(keys.iter()) {
            if let Some(Slot::Ready { image, fetched }) = self.slots.get(key) {
                // The larger picture of the line the pointer rests on takes the small one's place.
                if self
                    .hover
                    .as_ref()
                    .is_some_and(|h| &h.key == key && matches!(h.big, Big::Ready(_)))
                {
                    continue;
                }
                drawn.push(DrawnImage {
                    below: false,
                    bounds: place(anchor, fetched.size, cell, scale),
                    image: image.clone(),
                    image_id: 0,
                    stored: None,
                    fetched: Some(fetched.clone()),
                });
            }
        }
        // Rebuild the waiting queue in priority order: hovered line first (if visible), then lowest (newest) lines.
        self.queue.clear();
        if source.is_some() {
            let mut seen = HashSet::new();
            let hovered = self
                .hover
                .as_ref()
                .map(|h| &h.key)
                .filter(|k| visible.contains(k))
                .cloned();
            for key in hovered.into_iter().chain(keys.into_iter().rev()) {
                if !seen.insert(key.clone()) {
                    continue;
                }
                match self.slots.get(&key) {
                    Some(Slot::Ready { .. } | Slot::Loading | Slot::Failed) => {}
                    None if self.in_flight.contains(&key) => {
                        // A read from before the line scrolled off is still running: reattach instead of spawning a
                        // duplicate read.
                        self.slots.insert(key, Slot::Loading);
                    }
                    None | Some(Slot::Queued) => {
                        self.slots.insert(key.clone(), Slot::Queued);
                        self.queue.push_back(key);
                    }
                }
            }
        } else {
            // Without a source there is nobody to ask: drop any queued placeholders so nothing waits forever.
            self.slots.retain(|_, slot| !matches!(slot, Slot::Queued));
        }
        let to_load = self.next_loads();
        Prepared { drawn, to_load }
    }

    /// Promotes queued visible lines into active loads up to [`MAX_CONCURRENT_LOADS`].
    ///
    /// Call this right after [`ReadPictures::arrive`] so a finished read (including one whose line already scrolled
    /// away) immediately starts the next waiting line without waiting for another paint frame.
    ///
    /// # Returns
    /// The keys to start reading now, in priority order.
    // TEST:read_pictures::tests[concurrent_loads_are_capped_newest_first_and_drain_on_arrival, a_departed_load_still_unblocks_queued_lines, a_hovered_queued_line_jumps_to_the_front_of_the_load_queue]
    pub fn next_loads(&mut self) -> Vec<Key> {
        let mut started = Vec::new();
        while self.in_flight.len() < MAX_CONCURRENT_LOADS {
            let Some(key) = self.queue.pop_front() else {
                break;
            };
            if !matches!(self.slots.get(&key), Some(Slot::Queued)) {
                continue;
            }
            if !self.in_flight.insert(key.clone()) {
                // Already running from an earlier frame: reattach without starting a second read.
                self.slots.insert(key, Slot::Loading);
                continue;
            }
            self.slots.insert(key.clone(), Slot::Loading);
            started.push(key);
        }
        started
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
    // TEST:read_pictures::tests[a_picture_that_arrives_after_its_line_left_is_thrown_away, a_departed_load_still_unblocks_queued_lines]
    pub fn arrive(
        &mut self,
        key: &Key,
        source: Arc<dyn PictureSource>,
        result: Result<(Decoded, (u32, u32)), String>,
    ) -> bool {
        // Free the concurrency slot even if the line scrolled off before the read returned.
        self.in_flight.remove(key);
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

    /// Tells which line the pointer rests on. A pointer that moved to another line (or off every line) drops the larger
    /// picture of the old one at once; one that stays changes nothing.
    ///
    /// # Parameters
    /// - `key`: the line under the pointer, or `None`.
    /// - `now`: the time (the rest is counted from it).
    // TEST:read_pictures::tests[a_hover_shows_a_larger_picture_after_a_rest]
    pub fn point_at(&mut self, key: Option<Key>, now: Instant) {
        if self.hover.as_ref().map(|h| &h.key) == key.as_ref() {
            return;
        }
        if let Some(Hover {
            big: Big::Ready(image),
            ..
        }) = self.hover.take()
        {
            self.gone.push(image);
        }
        self.hover = key.map(|key| Hover {
            key,
            since: now,
            big: Big::Waiting,
        });
    }

    /// The line the pointer rests on, as last told.
    ///
    /// # Returns
    /// The line, or `None`.
    pub fn hover_key(&self) -> Option<&Key> {
        self.hover.as_ref().map(|h| &h.key)
    }

    /// Whether a line has its picture ready (a click on it opens the preview).
    ///
    /// # Parameters
    /// - `key`: the line.
    ///
    /// # Returns
    /// `true` when the small picture of the line is loaded.
    pub fn ready(&self, key: &Key) -> bool {
        matches!(self.slots.get(key), Some(Slot::Ready { .. }))
    }

    /// What a click on a line opens.
    ///
    /// # Parameters
    /// - `key`: the line.
    ///
    /// # Returns
    /// The picture to show until the whole one is read (the larger one while it is up, else the small one) and what
    /// reads the whole file; `None` when the line has no picture (yet).
    // TEST:read_pictures::tests[a_click_on_the_block_opens_the_preview_of_a_ready_line]
    pub fn click_of(&self, key: &Key) -> Option<(Arc<RenderImage>, Arc<Fetched>)> {
        let Some(Slot::Ready { image, fetched }) = self.slots.get(key) else {
            return None;
        };
        let shown = match self.hover.as_ref() {
            Some(Hover {
                key: hovered,
                big: Big::Ready(big),
                ..
            }) if hovered == key => big.clone(),
            _ => image.clone(),
        };
        Some((shown, fetched.clone()))
    }

    /// The next step for the larger picture of the hovered line.
    ///
    /// # Parameters
    /// - `now`: the time.
    ///
    /// # Returns
    /// What to do: nothing, wait a little longer, or read the file (the state then counts it as on the way).
    // TEST:read_pictures::tests[a_hover_shows_a_larger_picture_after_a_rest]
    pub fn big_step(&mut self, now: Instant) -> BigStep {
        let Some(hover) = self.hover.as_mut() else {
            return BigStep::Idle;
        };
        if !matches!(hover.big, Big::Waiting) {
            return BigStep::Idle;
        }
        // Until the small picture is there the line has no picture to show larger (and a click has nothing to open).
        let Some(Slot::Ready { fetched, .. }) = self.slots.get(&hover.key) else {
            return BigStep::Idle;
        };
        let waited = now.saturating_duration_since(hover.since);
        if waited < HOVER_DWELL {
            return BigStep::Wait(HOVER_DWELL - waited);
        }
        hover.big = Big::Loading;
        BigStep::Load(hover.key.clone(), fetched.clone())
    }

    /// Takes in the answer of a larger picture's load.
    ///
    /// # Parameters
    /// - `key`: the line the file was read for.
    /// - `result`: the picture scaled to the box of [`hover_fit`], or why it failed.
    ///
    /// # Returns
    /// `true` when the pointer still rests on that line and the screen has to be painted again; an answer for a line
    /// the pointer has left is thrown away and returns `false`.
    // TEST:read_pictures::tests[a_hover_shows_a_larger_picture_after_a_rest]
    pub fn arrive_big(&mut self, key: &Key, result: Result<Decoded, String>) -> bool {
        let Some(hover) = self.hover.as_mut() else {
            return false;
        };
        if &hover.key != key || !matches!(hover.big, Big::Loading) {
            return false;
        }
        hover.big = match result {
            Ok(decoded) => render_image(decoded).map_or(Big::Failed, Big::Ready),
            Err(error) => {
                tracing::debug!(%error, "the larger picture of a read line could not be shown");
                Big::Failed
            }
        };
        true
    }

    /// The line to underline: the hovered one, when it has a picture to open.
    ///
    /// # Parameters
    /// - `anchors`: the lines in sight.
    /// - `folder`: the program's folder as the core reports it.
    ///
    /// # Returns
    /// The line, or `None`.
    pub fn hot<'a>(&self, anchors: &'a [Anchor], folder: Option<&str>) -> Option<&'a Anchor> {
        let key = self.hover_key()?;
        if !self.ready(key) {
            return None;
        }
        anchors.iter().find(|a| &key_of(folder, a) == key)
    }

    /// The larger picture of the hovered line, when it is ready, and where it goes.
    ///
    /// # Parameters
    /// - `anchors`: the lines in sight.
    /// - `folder`: the program's folder as the core reports it.
    /// - `cell`: one cell in logical pixels.
    /// - `scale`: device pixels per logical pixel.
    /// - `area`: the size of the screen's cells, in logical pixels.
    ///
    /// # Returns
    /// The place (see [`place_hover`]) and the picture, or `None`.
    // TEST:read_pictures::tests[a_hover_shows_a_larger_picture_after_a_rest]
    pub fn hover_view(
        &self,
        anchors: &[Anchor],
        folder: Option<&str>,
        cell: Size<Pixels>,
        scale: f32,
        area: Size<Pixels>,
    ) -> Option<(Bounds<Pixels>, Arc<RenderImage>)> {
        let hover = self.hover.as_ref()?;
        let Big::Ready(image) = &hover.big else {
            return None;
        };
        let anchor = anchors.iter().find(|a| key_of(folder, a) == hover.key)?;
        let Some(Slot::Ready { fetched, .. }) = self.slots.get(&hover.key) else {
            return None;
        };
        Some((
            place_hover(anchor, fetched.size, cell, scale, area),
            image.clone(),
        ))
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

/// The box a larger picture is scaled to, in device pixels.
///
/// # Parameters
/// - `scale`: device pixels per logical pixel.
///
/// # Returns
/// `(width, height)`: [`HOVER_BOX`] at that density.
pub fn hover_fit(scale: f32) -> (u32, u32) {
    let scale = scale.max(0.1);
    (
        (HOVER_BOX.0 * scale).ceil() as u32,
        (HOVER_BOX.1 * scale).ceil() as u32,
    )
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
        // The text of the line: "read " and 15 characters of path, from column 0 to column 20 (the underline's extent).
        assert_eq!((found[0].from, found[0].to), (0, 20));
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
            from: 0,
            to: 15,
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

    /// A cache whose one line (from [`one_line`]) has its small picture ready; the line's key and the source come with it.
    fn ready_cache(
        folder: Option<&str>,
    ) -> (ReadPictures, Vec<Anchor>, Arc<dyn PictureSource>, Key) {
        let (anchors, _) = one_line();
        let source: Arc<dyn PictureSource> = fake(Ok(png(800, 400)));
        let mut cache = ReadPictures::default();
        let key = cache
            .prepare(&anchors, Some(&source), folder, cell(), 2.0)
            .to_load[0]
            .clone();
        let result = load_thumb(source.as_ref(), &key);
        assert!(cache.arrive(&key, source.clone(), result));
        (cache, anchors, source, key)
    }

    #[test]
    fn the_pointer_finds_the_block_of_a_line() {
        let (anchors, _) = one_line();
        // The block is rows 0 to 2 of a grid that starts at (10, 20), cells of 8 x 16, 60 columns, 6 rows.
        let grid = Bounds::new(point(px(10.0), px(20.0)), size(px(480.0), px(96.0)));
        let at = |x: f32, y: f32| anchor_at(&anchors, grid, cell(), point(px(x), px(y))).is_some();
        assert!(at(12.0, 21.0), "the pad row above the line");
        assert!(at(300.0, 20.0 + 16.0 * 1.5), "the line, far to the right");
        assert!(at(12.0, 20.0 + 16.0 * 2.9), "the pad row below the line");
        assert!(!at(12.0, 20.0 + 16.0 * 3.1), "the row after the block");
        assert!(!at(5.0, 30.0), "left of the grid");
        assert!(!at(12.0, 10.0), "above the grid");
        assert!(!at(495.0, 30.0), "right of the grid");
    }

    #[test]
    fn the_larger_picture_goes_under_the_line_or_above_it() {
        let anchor = |top: usize| Anchor {
            row: top + 1,
            from: 0,
            to: 15,
            path: "a.png".into(),
            col: 16,
            top,
            rows: 3,
            cols: 40,
        };
        let area = size(px(480.0), px(160.0));
        // Room below the block (48 px of block, a gap of 4 px): the picture is cut to the box and then to the room.
        let b = place_hover(&anchor(0), (800, 400), cell(), 2.0, area);
        assert_eq!(f32::from(b.origin.y), 48.0 + 4.0);
        assert_eq!(f32::from(b.origin.x), 8.0, "one cell from the left");
        assert!(
            (f32::from(b.size.height) - 108.0).abs() < 0.01,
            "all the room below"
        );
        assert!((f32::from(b.size.width) / f32::from(b.size.height) - 2.0).abs() < 0.01);
        // With room (a taller screen) it takes the biggest size of the box: 360 wide, as the picture is wide.
        let tall = size(px(480.0), px(400.0));
        let b = place_hover(&anchor(0), (800, 400), cell(), 2.0, tall);
        assert!((f32::from(b.size.width) - 360.0).abs() < 0.01);
        assert!((f32::from(b.size.height) - 180.0).abs() < 0.01);
        // A tiny picture is not made bigger than its own pixels.
        let b = place_hover(&anchor(0), (100, 50), cell(), 2.0, tall);
        assert_eq!(
            (f32::from(b.size.width), f32::from(b.size.height)),
            (50.0, 25.0)
        );
        // A block near the bottom of a tall screen: no room below, room above: the picture goes above the block.
        let low = size(px(480.0), px(192.0));
        let b = place_hover(&anchor(7), (100, 100), cell(), 1.0, low);
        assert_eq!(f32::from(b.size.height), 100.0);
        assert_eq!(f32::from(b.origin.y), 7.0 * 16.0 - 4.0 - 100.0);
        // A screen too narrow for the box: the picture keeps one cell of margin at each side.
        let narrow = size(px(160.0), px(400.0));
        let b = place_hover(&anchor(0), (800, 400), cell(), 1.0, narrow);
        assert!((f32::from(b.size.width) - 144.0).abs() < 0.01);
    }

    #[test]
    fn a_hover_shows_a_larger_picture_after_a_rest() {
        let (mut cache, anchors, source, key) = ready_cache(Some("/work"));
        let t0 = Instant::now();
        // Nothing is hovered: nothing to do, the small picture is drawn.
        assert!(matches!(cache.big_step(t0), BigStep::Idle));
        let small = cache.prepare(&anchors, Some(&source), Some("/work"), cell(), 2.0);
        assert_eq!(small.drawn.len(), 1);
        // The pointer comes: it has to rest first.
        cache.point_at(Some(key.clone()), t0);
        let BigStep::Wait(rest) = cache.big_step(t0 + Duration::from_millis(100)) else {
            panic!("the pointer has not rested long enough");
        };
        assert_eq!(rest, HOVER_DWELL - Duration::from_millis(100));
        // The same line again does not restart the rest.
        cache.point_at(Some(key.clone()), t0 + Duration::from_millis(100));
        let BigStep::Load(wanted, fetched) = cache.big_step(t0 + HOVER_DWELL) else {
            panic!("the pointer has rested: the file is asked for");
        };
        assert_eq!(wanted, key);
        assert!(
            matches!(cache.big_step(t0 + HOVER_DWELL), BigStep::Idle),
            "asked once"
        );
        // Until it arrives the small picture stays and there is nothing larger to show.
        let still = cache.prepare(&anchors, Some(&source), Some("/work"), cell(), 2.0);
        assert_eq!(still.drawn.len(), 1);
        let area = size(px(480.0), px(400.0));
        assert!(
            cache
                .hover_view(&anchors, Some("/work"), cell(), 2.0, area)
                .is_none()
        );
        // It arrives, scaled to the hover box: the small picture steps aside and the larger one is placed under the block.
        let fit = hover_fit(2.0);
        assert_eq!(fit, (720, 480));
        let big = fetched.load(fit).unwrap();
        assert_eq!((big.width, big.height), (720, 360));
        assert!(cache.arrive_big(&key, Ok(big)));
        let shown = cache.prepare(&anchors, Some(&source), Some("/work"), cell(), 2.0);
        assert!(shown.drawn.is_empty(), "the small picture steps aside");
        let (at, _) = cache
            .hover_view(&anchors, Some("/work"), cell(), 2.0, area)
            .unwrap();
        assert_eq!(f32::from(at.origin.y), 48.0 + 4.0);
        // The line is underlined while it is hovered and has its picture.
        assert_eq!(cache.hot(&anchors, Some("/work")).map(|a| a.row), Some(1));
        // The pointer leaves: the larger picture is handed over to be dropped and the small one is back.
        cache.point_at(None, t0 + Duration::from_secs(1));
        assert_eq!(cache.take_gone().len(), 1);
        assert!(cache.hot(&anchors, Some("/work")).is_none());
        let back = cache.prepare(&anchors, Some(&source), Some("/work"), cell(), 2.0);
        assert_eq!(back.drawn.len(), 1);
        // An answer that comes after the pointer left is thrown away.
        assert!(!cache.arrive_big(&key, Ok(fetched.load(fit).unwrap())));
        assert!(
            cache
                .hover_view(&anchors, Some("/work"), cell(), 2.0, area)
                .is_none()
        );
    }

    #[test]
    fn a_hover_waits_for_the_small_picture_and_a_failed_one_is_not_asked_again() {
        let (anchors, _) = one_line();
        let source: Arc<dyn PictureSource> = fake(Ok(png(800, 400)));
        let mut cache = ReadPictures::default();
        let key = cache
            .prepare(&anchors, Some(&source), None, cell(), 2.0)
            .to_load[0]
            .clone();
        let t0 = Instant::now();
        // The small picture is still loading: a rest of any length asks for nothing.
        cache.point_at(Some(key.clone()), t0);
        assert!(matches!(
            cache.big_step(t0 + Duration::from_secs(5)),
            BigStep::Idle
        ));
        let result = load_thumb(source.as_ref(), &key);
        assert!(cache.arrive(&key, source.clone(), result));
        // It is ready, the pointer has rested long ago: the file is asked for at once.
        assert!(matches!(
            cache.big_step(t0 + Duration::from_secs(5)),
            BigStep::Load(..)
        ));
        // It fails: nothing is shown, and it is not asked again while the pointer stays.
        assert!(cache.arrive_big(&key, Err("gone".into())));
        assert!(matches!(
            cache.big_step(t0 + Duration::from_secs(9)),
            BigStep::Idle
        ));
        let area = size(px(480.0), px(400.0));
        assert!(
            cache
                .hover_view(&anchors, None, cell(), 2.0, area)
                .is_none()
        );
        // The small picture is still drawn and the line can still be clicked.
        assert_eq!(
            cache
                .prepare(&anchors, Some(&source), None, cell(), 2.0)
                .drawn
                .len(),
            1
        );
        assert!(cache.click_of(&key).is_some());
    }

    #[test]
    fn a_click_on_the_block_opens_the_preview_of_a_ready_line() {
        let (anchors, _) = one_line();
        let source: Arc<dyn PictureSource> = fake(Ok(png(800, 400)));
        let mut cache = ReadPictures::default();
        let key = cache
            .prepare(&anchors, Some(&source), None, cell(), 2.0)
            .to_load[0]
            .clone();
        // Nothing to open while the picture is not there.
        assert!(!cache.ready(&key));
        assert!(cache.click_of(&key).is_none());
        let result = load_thumb(source.as_ref(), &key);
        cache.arrive(&key, source.clone(), result);
        assert!(cache.ready(&key));
        let (placeholder, fetched) = cache.click_of(&key).unwrap();
        assert_eq!(fetched.size, (800, 400));
        // With the larger picture up, that one is the placeholder.
        let t0 = Instant::now();
        cache.point_at(Some(key.clone()), t0);
        let BigStep::Load(_, fetched) = cache.big_step(t0 + HOVER_DWELL) else {
            panic!("asked for");
        };
        cache.arrive_big(&key, fetched.load(hover_fit(2.0)));
        let (with_big, _) = cache.click_of(&key).unwrap();
        assert!(!Arc::ptr_eq(&placeholder, &with_big));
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

    /// Builds a screen holding `count` stacked `read` blocks (`img-00.png` .. `img-<n>.png`).
    fn many_lines(count: usize) -> Vec<Anchor> {
        let rows = (count * 3 + 2) as u16;
        let text: String = (0..count)
            .map(|i| block(&format!("img-{i:02}.png"), 60))
            .collect();
        find_anchors(&screen(60, rows, &text))
    }

    #[test]
    fn find_anchors_keeps_more_than_eight_lines_up_to_the_screen_cap() {
        // A screen with 13 `read` blocks keeps all 13 (previously clipped to the lowest 8).
        let thirteen = many_lines(13);
        assert_eq!(thirteen.len(), 13);
        assert_eq!(thirteen[0].path, "img-00.png");
        assert_eq!(thirteen[12].path, "img-12.png");
        // Above MAX_PER_SCREEN, only the lowest (newest) MAX_PER_SCREEN blocks are kept.
        let over = many_lines(MAX_PER_SCREEN + 6);
        assert_eq!(over.len(), MAX_PER_SCREEN);
        assert_eq!(over[0].path, "img-06.png");
        assert_eq!(
            over[MAX_PER_SCREEN - 1].path,
            format!("img-{:02}.png", MAX_PER_SCREEN + 5)
        );
    }

    #[test]
    fn concurrent_loads_are_capped_newest_first_and_drain_on_arrival() {
        let anchors = many_lines(10);
        let source: Arc<dyn PictureSource> = fake(Ok(png(80, 40)));
        let mut cache = ReadPictures::default();
        // First frame starts only MAX_CONCURRENT_LOADS reads, ordered from the bottom (newest) upwards.
        let first = cache.prepare(&anchors, Some(&source), Some("/w"), cell(), 1.0);
        assert!(first.drawn.is_empty());
        let expected_first: Vec<Key> = (10 - MAX_CONCURRENT_LOADS..10)
            .rev()
            .map(|i| (Some("/w".to_owned()), format!("img-{i:02}.png")))
            .collect();
        assert_eq!(first.to_load, expected_first);
        // Painting again while all slots are busy starts nothing extra.
        assert!(
            cache
                .prepare(&anchors, Some(&source), Some("/w"), cell(), 1.0)
                .to_load
                .is_empty()
        );
        // Draining arrivals pumps the remaining queued lines one slot at a time until all 10 are ready.
        let mut pending: VecDeque<Key> = first.to_load.into_iter().collect();
        let mut started_order = Vec::new();
        while let Some(key) = pending.pop_front() {
            started_order.push(key.1.clone());
            let result = load_thumb(source.as_ref(), &key);
            assert!(cache.arrive(&key, source.clone(), result));
            let next = cache.next_loads();
            assert!(next.len() <= 1, "each arrival frees at most one slot");
            pending.extend(next);
        }
        let expected_all: Vec<String> = (0..10).rev().map(|i| format!("img-{i:02}.png")).collect();
        assert_eq!(started_order, expected_all);
        let shown = cache.prepare(&anchors, Some(&source), Some("/w"), cell(), 1.0);
        assert_eq!(shown.drawn.len(), 10);
        assert!(shown.to_load.is_empty());
    }

    #[test]
    fn a_departed_load_still_unblocks_queued_lines() {
        let anchors = many_lines(6);
        let source: Arc<dyn PictureSource> = fake(Ok(png(80, 40)));
        let mut cache = ReadPictures::default();
        // Lines 5, 4, 3, 2 start loading; lines 1 and 0 stay queued.
        let first = cache.prepare(&anchors, Some(&source), None, cell(), 1.0);
        assert_eq!(first.to_load.len(), MAX_CONCURRENT_LOADS);
        // Scroll up so the four in-flight lines leave the screen while lines 0 and 1 remain visible.
        let remaining = &anchors[..2];
        let after_scroll = cache.prepare(remaining, Some(&source), None, cell(), 1.0);
        assert!(
            after_scroll.to_load.is_empty(),
            "in-flight count is still at the cap until a running load finishes"
        );
        // A departed load finishes: no repaint for the gone line, yet its concurrency slot immediately unblocks line 1.
        let departed = &first.to_load[0];
        let result = load_thumb(source.as_ref(), departed);
        assert!(!cache.arrive(departed, source.clone(), result));
        let promoted = cache.next_loads();
        assert_eq!(promoted, vec![(None, "img-01.png".to_owned())]);
    }

    #[test]
    fn a_line_that_scrolls_away_and_back_reuses_its_in_flight_load() {
        let (anchors, _) = one_line();
        let source: Arc<dyn PictureSource> = fake(Ok(png(80, 40)));
        let mut cache = ReadPictures::default();
        let key = cache
            .prepare(&anchors, Some(&source), None, cell(), 1.0)
            .to_load[0]
            .clone();
        // Scroll off, then back before the read returns.
        cache.prepare(&[], Some(&source), None, cell(), 1.0);
        let back = cache.prepare(&anchors, Some(&source), None, cell(), 1.0);
        assert!(
            back.to_load.is_empty(),
            "must reattach to the already-running read instead of duplicating it"
        );
        // When the original read arrives, the line becomes ready and draws normally.
        let result = load_thumb(source.as_ref(), &key);
        assert!(cache.arrive(&key, source.clone(), result));
        assert_eq!(
            cache
                .prepare(&anchors, Some(&source), None, cell(), 1.0)
                .drawn
                .len(),
            1
        );
    }

    #[test]
    fn a_hovered_queued_line_jumps_to_the_front_of_the_load_queue() {
        let anchors = many_lines(8);
        let source: Arc<dyn PictureSource> = fake(Ok(png(80, 40)));
        let mut cache = ReadPictures::default();
        // Lines 7, 6, 5, 4 start; lines 3, 2, 1, 0 are queued.
        let first = cache.prepare(&anchors, Some(&source), None, cell(), 1.0);
        // Hover the oldest queued line (line 0) and repaint.
        let hovered = (None, "img-00.png".to_owned());
        cache.point_at(Some(hovered.clone()), Instant::now());
        assert!(
            cache
                .prepare(&anchors, Some(&source), None, cell(), 1.0)
                .to_load
                .is_empty()
        );
        // As soon as one in-flight read returns, the hovered line starts next.
        let done = &first.to_load[0];
        let result = load_thumb(source.as_ref(), done);
        assert!(cache.arrive(done, source.clone(), result));
        assert_eq!(cache.next_loads(), vec![hovered]);
    }
}
