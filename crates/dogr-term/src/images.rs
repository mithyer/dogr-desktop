//! Pictures a program draws with the kitty graphics protocol: where each one goes on the screen and the GPU copy
//! of its pixels.
//!
//! libghostty (`vt::Vt`) stores the images and says which of them are visible (`Vt::placements`); this module turns
//! that list into rectangles in logical pixels and keeps one uploaded [`RenderImage`] per picture, so a picture that
//! stays on screen is uploaded once and not at every frame. The drawing itself is in [`crate::paint::paint_frame`].
//!
//! A picture kept on disk (see [`crate::pictures`]) is decoded by a thread and scaled to the size it is drawn at, so
//! memory follows what is on the screen and not the size of the file; an upload that is no longer drawn is handed
//! back ([`ImageCache::take_gone`], [`take_orphans`]) so that the window can free it.
//!
//! DOGR: follows the image part of `paint_grid` in herdr-app `src/terminal.rs` at 2d1464e (Apache-2.0, see NOTICE),
//! rewritten as a cache type and a pure geometry function with tests. One difference: the offset of a direct placement
//! is divided by the scale like its size (herdr-app adds it as it is; the core never sets it, so nothing changes).

use crate::pictures::{Decoded, Original, Placed};
use crate::read_pictures::Fetched;
use crate::vt::{Placement, Vt};
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// How many bytes of picture copies that are no longer on screen are kept (so scrolling back is quick).
const RETAINED_BYTES: usize = 64 << 20;

/// Two sizes of the same picture count as one when they differ by no more than this share (a rounding wobble must
/// not make a new copy at every step of a scroll).
const SIZE_SLACK: f32 = 0.02;

/// Uploaded pictures whose owner is gone (a closed pane): a window has to drop them from its atlas.
static ORPHANS: Mutex<Vec<Arc<RenderImage>>> = Mutex::new(Vec::new());

/// One picture ready to paint.
#[derive(Clone)]
pub struct DrawnImage {
    /// The picture goes under the text (the program asked for a negative z-index with a direct placement).
    pub below: bool,
    /// Where it goes, in logical pixels from the top-left corner of the first cell.
    pub bounds: Bounds<Pixels>,
    /// The uploaded pixels (BGRA, already cropped to what the placement shows).
    pub image: Arc<RenderImage>,
    /// The id libghostty knows the image by (a click on the picture reads the whole picture with it).
    pub image_id: u32,
    /// The real picture when it is kept on disk (see [`crate::pictures`]); `None` when libghostty holds it whole.
    pub stored: Option<Arc<Original>>,
    /// The file an agent's `read` line names, when this is the small picture drawn beside that line (see
    /// [`crate::read_pictures`]); `None` for a picture the program drew itself.
    pub fetched: Option<Arc<Fetched>>,
}

/// A size in device pixels: width and height.
type Fit = (u32, u32);

/// What identifies the pixels of one placement: the image, its generation, the cropped part, the serial of the
/// stored original behind it (0 when libghostty holds the real picture) and the size of the copy it was cut from
/// (`(0, 0)` for a picture libghostty holds).
type Key = (u32, u64, [u32; 4], u64, Fit);

/// What the decoding thread has done so far for one stored picture at one size.
enum Slot {
    /// The picture is queued or being read, decoded and scaled.
    Loading,
    /// The scaled copy is ready; `used` is the frame it was last drawn in.
    Ready { decoded: Arc<Decoded>, used: u64 },
    /// The file could not be decoded (the stand-in stays blank).
    Failed,
}

/// A request to the decoding thread.
struct Job {
    /// The stored picture.
    original: Arc<Original>,
    /// The size of the whole picture to make.
    fit: Fit,
}

/// The answer of the decoding thread: which picture, at which size, and the pixels or the reason it failed.
type Answer = (u64, Fit, Result<Decoded, String>);

/// The stored pictures (see [`crate::pictures`]) that are being decoded or are decoded, by serial and size.
///
/// A picture is never kept at its full size: the thread decodes the file, scales the whole picture to the size it is
/// drawn at (device pixels) and hands that copy back, so a 2000 x 1500 picture shown in a few cells costs a few
/// kilobytes and not the 12 MB of its pixels.
struct Originals {
    /// The state of each picture at each size.
    slots: HashMap<(u64, Fit), Slot>,
    /// The queue of the decoding thread; made at the first request.
    jobs: Option<Sender<Job>>,
    /// Where the thread puts its answers.
    results: Sender<Answer>,
    /// Where the answers arrive.
    arrived: Receiver<Answer>,
    /// The number of the current frame.
    frame: u64,
}

impl Default for Originals {
    fn default() -> Self {
        let (results, arrived) = channel();
        Originals {
            slots: HashMap::new(),
            jobs: None,
            results,
            arrived,
            frame: 0,
        }
    }
}

/// Whether two sizes are the same picture size up to a rounding wobble.
///
/// # Parameters
/// - `a`, `b`: sizes in device pixels.
///
/// # Returns
/// `true` when both sides differ by at most two pixels or [`SIZE_SLACK`] of the side.
// TEST:images::tests[sizes_within_a_rounding_wobble_are_one_size]
pub fn near_size(a: (u32, u32), b: (u32, u32)) -> bool {
    let near = |x: u32, y: u32| {
        let slack = (x.max(y) as f32 * SIZE_SLACK).max(2.0);
        x.abs_diff(y) as f32 <= slack
    };
    near(a.0, b.0) && near(a.1, b.1)
}

/// The size to make the whole of a stored picture so that it is drawn 1 : 1 in `rect` (never bigger than the
/// picture itself: a picture is not stretched in memory).
///
/// # Parameters
/// - `source`: the part of the stand-in the placement shows, `[x, y, width, height]` in stand-in pixels.
/// - `stand_in`: width and height of the stand-in.
/// - `rect`: where the part goes, `[left, top, width, height]` in logical pixels.
/// - `scale`: device pixels per logical pixel.
/// - `original`: width and height of the real picture.
///
/// # Returns
/// The width and height of the whole picture in device pixels, at least 1 x 1 and at most `original`.
// TEST:images::tests[a_picture_is_made_the_size_it_is_drawn_at]
pub fn fit_size(
    source: [u32; 4],
    stand_in: (u32, u32),
    rect: [f32; 4],
    scale: f32,
    original: (u32, u32),
) -> Fit {
    if source[2] == 0 || source[3] == 0 {
        return original;
    }
    // Device pixels per stand-in pixel, from the part that is shown; the whole picture is that many times its size.
    let side = |whole: u32, part: u32, drawn: f32, max: u32| {
        let value = (whole as f32 * drawn * scale / part as f32).round();
        value.clamp(1.0, max.max(1) as f32) as u32
    };
    (
        side(stand_in.0, source[2], rect[2], original.0),
        side(stand_in.1, source[3], rect[3], original.1),
    )
}

/// Scales a decoded picture to `fit` (a picture is never made bigger).
///
/// # Parameters
/// - `decoded`: the whole picture.
/// - `fit`: the size to make it, in pixels.
///
/// # Returns
/// The picture at that size; `decoded` itself when it already is that small or smaller.
// TEST:images::tests[a_picture_is_made_the_size_it_is_drawn_at]
pub fn scaled(decoded: Decoded, fit: Fit) -> Decoded {
    let (w, h) = (
        fit.0.min(decoded.width).max(1),
        fit.1.min(decoded.height).max(1),
    );
    if (w, h) == (decoded.width, decoded.height) {
        return decoded;
    }
    // The bytes are BGRA; resizing treats the four channels alike, so the order does not matter.
    let Some(buf) = image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.bgra) else {
        return Decoded {
            width: 1,
            height: 1,
            bgra: vec![0; 4],
        };
    };
    let small = image::imageops::resize(&buf, w, h, image::imageops::FilterType::Triangle);
    Decoded {
        width: w,
        height: h,
        bgra: small.into_raw(),
    }
}

impl Originals {
    /// Starts a frame: takes in the pictures whose decoding has finished.
    fn begin(&mut self) {
        self.frame += 1;
        while let Ok((serial, fit, result)) = self.arrived.try_recv() {
            let slot = match result {
                Ok(decoded) => Slot::Ready {
                    decoded: Arc::new(decoded),
                    used: self.frame,
                },
                Err(error) => {
                    tracing::warn!(%error, "a stored picture could not be decoded");
                    Slot::Failed
                }
            };
            self.slots.insert((serial, fit), slot);
        }
    }

    /// Asks the decoding thread (started on the first request) for a picture at a size.
    ///
    /// # Returns
    /// Whether the request was queued.
    fn request(&mut self, original: &Arc<Original>, fit: Fit) -> bool {
        if self.jobs.is_none() {
            let (jobs, queue) = channel::<Job>();
            let results = self.results.clone();
            let started = std::thread::Builder::new()
                .name("dogr-picture".into())
                .spawn(move || {
                    // One picture at a time: a decoded picture is big, and several at once would be the peak of memory.
                    // The loop ends when the cache (the sender) is gone.
                    for job in queue {
                        let answer = crate::pictures::decode(&job.original)
                            .map(|decoded| scaled(decoded, job.fit));
                        let _ = results.send((job.original.serial, job.fit, answer));
                    }
                });
            if started.is_err() {
                return false;
            }
            self.jobs = Some(jobs);
        }
        let job = Job {
            original: original.clone(),
            fit,
        };
        self.jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(job).is_ok())
    }

    /// The picture at about the size `want`, or `None` (and a request queued) while it is not ready.
    ///
    /// # Parameters
    /// - `original`: the stored picture.
    /// - `want`: the size it is drawn at, in device pixels.
    ///
    /// # Returns
    /// The copy and the size it has, which may differ from `want` by a rounding wobble ([`near_size`]).
    fn get(&mut self, original: &Arc<Original>, want: Fit) -> Option<(Fit, Arc<Decoded>)> {
        let frame = self.frame;
        let mut waiting = false;
        for ((serial, fit), slot) in &mut self.slots {
            if *serial != original.serial || !near_size(*fit, want) {
                continue;
            }
            match slot {
                Slot::Ready { decoded, used } => {
                    *used = frame;
                    return Some((*fit, decoded.clone()));
                }
                Slot::Loading | Slot::Failed => waiting = true,
            }
        }
        if !waiting {
            let state = if self.request(original, want) {
                Slot::Loading
            } else {
                Slot::Failed
            };
            self.slots.insert((original.serial, want), state);
        }
        None
    }

    /// Whether a picture is still being decoded (the screen has to be painted again when it is done).
    fn busy(&self) -> bool {
        self.slots.values().any(|s| matches!(s, Slot::Loading))
    }

    /// Ends a frame: frees copies that were not drawn in it, the least recent first, down to what
    /// [`RETAINED_BYTES`] allows.
    fn trim(&mut self) {
        let frame = self.frame;
        let mut idle: Vec<(u64, (u64, Fit), usize)> = self
            .slots
            .iter()
            .filter_map(|(key, slot)| match slot {
                Slot::Ready { decoded, used } if *used < frame => {
                    Some((*used, *key, decoded.bgra.len()))
                }
                _ => None,
            })
            .collect();
        idle.sort_unstable();
        let mut total: usize = idle.iter().map(|i| i.2).sum();
        for (_, key, bytes) in idle {
            if total <= RETAINED_BYTES {
                break;
            }
            self.slots.remove(&key);
            total -= bytes;
        }
    }
}

/// The uploaded pictures of one terminal, kept while they are visible.
#[derive(Default)]
pub struct ImageCache {
    /// The pictures uploaded so far that are still on screen.
    images: HashMap<Key, Arc<RenderImage>>,
    /// The pictures kept on disk (see [`crate::pictures`]) that are decoded or being decoded.
    originals: Originals,
    /// Uploaded pictures that left the screen: the window must drop them from the graphics card's atlas
    /// (see [`Self::take_gone`]).
    gone: Vec<Arc<RenderImage>>,
}

impl Drop for ImageCache {
    /// A closed pane's pictures go to [`take_orphans`]: the cache has no window to drop them from.
    fn drop(&mut self) {
        let mut left: Vec<Arc<RenderImage>> = self.images.drain().map(|(_, image)| image).collect();
        left.append(&mut self.gone);
        if !left.is_empty()
            && let Ok(mut orphans) = ORPHANS.lock()
        {
            orphans.append(&mut left);
        }
    }
}

/// Takes the uploaded pictures of caches that no longer exist.
///
/// A window keeps every painted picture in its texture atlas until it is told to drop it, so whoever paints calls
/// `cx.drop_image` for each of these; without that the graphics memory only ever grows.
///
/// # Returns
/// The pictures left behind since the last call.
// TEST:images::tests[a_closed_panes_pictures_are_handed_over_for_dropping]
pub fn take_orphans() -> Vec<Arc<RenderImage>> {
    ORPHANS
        .lock()
        .map(|mut orphans| std::mem::take(&mut *orphans))
        .unwrap_or_default()
}

/// The part of a stored original that a placement shows, in the original's pixels.
///
/// libghostty holds only a small stand-in of the picture, so a placement's source rectangle is in stand-in pixels;
/// this scales it back up, rounding both edges so that two neighbouring pieces meet without a gap.
///
/// # Parameters
/// - `source`: `[x, y, width, height]` in stand-in pixels, from the placement.
/// - `stand_in`: width and height of the stand-in.
/// - `original`: width and height of the real picture.
///
/// # Returns
/// `[x, y, width, height]` in the real picture's pixels (at least 1 x 1).
// TEST:images::tests[a_stand_in_rectangle_maps_back_to_the_original]
pub fn crop_rect(source: [u32; 4], stand_in: (u32, u32), original: (u32, u32)) -> [u32; 4] {
    let map = |v: u32, to: u32, from: u32| {
        ((u64::from(v) * u64::from(to) + u64::from(from) / 2) / u64::from(from.max(1))) as u32
    };
    let x0 = map(source[0], original.0, stand_in.0);
    let y0 = map(source[1], original.1, stand_in.1);
    let x1 = map(source[0].saturating_add(source[2]), original.0, stand_in.0);
    let y1 = map(source[1].saturating_add(source[3]), original.1, stand_in.1);
    [
        x0,
        y0,
        (x1.saturating_sub(x0)).max(1),
        (y1.saturating_sub(y0)).max(1),
    ]
}

/// Where the real picture goes when libghostty's box (whole cells, sized for the stand-in's placement) is not the
/// size the program asked for: the true size, scaled by how much of the picture is shown.
///
/// # Parameters
/// - `p`: the placement, from `Vt::placements`.
/// - `placed`: what the picture store knows about the latest placement of this picture.
/// - `rect`: libghostty's `[left, top, width, height]` in logical pixels (from [`placement_rect`]).
/// - `scale`: device pixels per logical pixel.
///
/// # Returns
/// `[left, top, width, height]` in logical pixels; `rect` itself when libghostty's box is the right one.
// TEST:images::tests[a_stored_picture_is_drawn_at_its_true_size]
pub fn original_rect(
    p: &Placement,
    placed: Option<Placed>,
    rect: [f32; 4],
    scale: f32,
) -> [f32; 4] {
    let Some(Placed {
        size: Some([width, height]),
        source,
    }) = placed
    else {
        return rect;
    };
    if p.cell_pixels.is_some() || source[2] == 0 || source[3] == 0 {
        return rect;
    }
    let shown_x = p.source[2] as f32 / source[2] as f32;
    let shown_y = p.source[3] as f32 / source[3] as f32;
    [
        rect[0],
        rect[1],
        width * shown_x / scale,
        height * shown_y / scale,
    ]
}

/// Where a placement goes: left, top, width and height in logical pixels from the top-left corner of the first cell.
///
/// A direct placement (the program says where and how big, in device pixels) is divided by `scale`; a placeholder
/// placement (virtual image drawn by Unicode placeholder cells) is measured in the cell grid, so it follows the cell
/// size and needs no scale.
///
/// # Parameters
/// - `p`: the placement, from `Vt::placements`.
/// - `cell_width`, `cell_height`: one cell in logical pixels.
/// - `scale`: device pixels per logical pixel.
///
/// # Returns
/// `[left, top, width, height]` in logical pixels.
// TEST:images::tests[a_direct_placement_is_scaled_to_logical_pixels, a_placeholder_follows_the_cell_size]
pub fn placement_rect(p: &Placement, cell_width: f32, cell_height: f32, scale: f32) -> [f32; 4] {
    match p.cell_pixels {
        Some(_) => p.pixel_geometry(cell_width, cell_height),
        None => [
            p.col as f32 * cell_width + p.offset[0] as f32 / scale,
            p.row as f32 * cell_height + p.offset[1] as f32 / scale,
            p.width as f32 / scale,
            p.height as f32 / scale,
        ],
    }
}

/// Whether a placement goes under the text: only a direct placement with a negative z-index does. Placeholder
/// pictures are drawn in the text's own layer, and they must hide cell backgrounds of the placeholder cells.
///
/// # Parameters
/// - `p`: the placement.
///
/// # Returns
/// `true` when the picture is painted before the text.
// TEST:images::tests[only_a_direct_placement_with_a_negative_z_goes_under_the_text]
pub fn is_below(p: &Placement) -> bool {
    p.z < 0 && p.cell_pixels.is_none()
}

/// How much bigger than on the screen a picture is shown when it is clicked.
pub const PREVIEW_FACTOR: f32 = 2.0;

/// The picture under a pointer position, if any: the topmost one that is painted over the text. A picture under the
/// text is skipped, so a click on text that stands on a background picture still selects the text.
///
/// # Parameters
/// - `pictures`: the pictures of the last frame, the lowest layer first.
/// - `origin`: where the first cell's top-left corner is in the window.
/// - `position`: the pointer, in window pixels.
///
/// # Returns
/// The picture hit, or `None`.
// TEST:images::tests[a_click_hits_the_topmost_picture_over_the_text]
pub fn picture_at(
    pictures: &[DrawnImage],
    origin: Point<Pixels>,
    position: Point<Pixels>,
) -> Option<&DrawnImage> {
    pictures
        .iter()
        .rev()
        .filter(|drawn| !drawn.below)
        .find(|drawn| {
            Bounds::new(origin + drawn.bounds.origin, drawn.bounds.size).contains(&position)
        })
}

/// The free space kept around a preview on every side of the window, in logical pixels.
pub const PREVIEW_MARGIN: f32 = 24.0;

/// The size of a clicked picture's preview: as big as the window allows (less the margin on every side), but never
/// more than [`PREVIEW_FACTOR`] times the size the picture has when one of its pixels is one device pixel. The shape
/// of the picture is kept.
///
/// # Parameters
/// - `original`: the real picture's width and height, in pixels.
/// - `scale`: device pixels per logical pixel (2 on a retina screen).
/// - `window`: the size of the window, in logical pixels.
/// - `margin`: space to leave free on every side of the window, in logical pixels.
///
/// # Returns
/// The size of the preview, in logical pixels (at least 1 x 1).
// TEST:images::tests[the_preview_fills_the_window_but_a_small_picture_is_enlarged_only_twice]
pub fn preview_fit(
    original: (u32, u32),
    scale: f32,
    window: Size<Pixels>,
    margin: f32,
) -> Size<Pixels> {
    let scale = scale.max(0.1);
    // One pixel of the picture on one device pixel, times the factor.
    let (w, h) = (
        original.0.max(1) as f32 / scale * PREVIEW_FACTOR,
        original.1.max(1) as f32 / scale * PREVIEW_FACTOR,
    );
    let room_w = (f32::from(window.width) - 2.0 * margin).max(1.0);
    let room_h = (f32::from(window.height) - 2.0 * margin).max(1.0);
    // One shrink factor for both sides keeps the shape; it never enlarges beyond the factor above.
    let fit = (room_w / w).min(room_h / h).min(1.0);
    size(px((w * fit).max(1.0)), px((h * fit).max(1.0)))
}

/// The real picture behind a clicked one: what a preview is made from.
#[derive(Clone)]
pub enum Whole {
    /// Kept on disk: it is read and decoded when it is asked for.
    Stored(Arc<Original>),
    /// Held by libghostty: the pixels were read when the picture was clicked.
    Held(Arc<Decoded>),
    /// A file an agent's `read` line names: it is read again, from where it was read the first time, when it is asked
    /// for (nothing of it is kept in memory meanwhile).
    Fetched(Arc<Fetched>),
}

impl Whole {
    /// The picture's own size.
    ///
    /// # Returns
    /// Width and height in pixels.
    pub fn size(&self) -> (u32, u32) {
        match self {
            Whole::Stored(original) => (original.width, original.height),
            Whole::Held(decoded) => (decoded.width, decoded.height),
            Whole::Fetched(fetched) => fetched.size,
        }
    }

    /// The whole picture at about `fit` (never made bigger than it is). Reading and scaling a big picture takes a
    /// while: call it off the screen's thread.
    ///
    /// # Parameters
    /// - `fit`: the size to make it, in device pixels.
    ///
    /// # Returns
    /// The pixels (BGRA), or why the picture could not be read.
    // TEST:images::tests[a_clicked_picture_is_loaded_whole_at_the_size_asked_for]
    pub fn load(&self, fit: (u32, u32)) -> Result<Decoded, String> {
        match self {
            Whole::Stored(original) => crate::pictures::decode(original).map(|d| scaled(d, fit)),
            Whole::Held(decoded) => Ok(scaled(
                Decoded {
                    width: decoded.width,
                    height: decoded.height,
                    bgra: decoded.bgra.clone(),
                },
                fit,
            )),
            Whole::Fetched(fetched) => fetched.load(fit),
        }
    }
}

/// Makes the engine's picture of a decoded one.
///
/// # Parameters
/// - `decoded`: the pixels, BGRA.
///
/// # Returns
/// The picture ready to draw, or `None` when the bytes do not fit the size.
pub fn render_image(decoded: Decoded) -> Option<Arc<RenderImage>> {
    // The bytes are already BGRA, the order the engine uploads; `RgbaImage` only carries them.
    let buf = image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

impl ImageCache {
    /// The pictures to paint now, uploading the ones that are new and dropping the ones that left the screen.
    ///
    /// # Parameters
    /// - `vt`: the screen state that holds the images.
    /// - `cell`: one cell in logical pixels.
    /// - `scale`: device pixels per logical pixel.
    ///
    /// # Returns
    /// The visible pictures, the lowest layer first (the order libghostty gives them).
    // TEST:images::tests[a_picture_is_uploaded_once_and_dropped_when_it_leaves]
    pub fn prepare(&mut self, vt: &Vt, cell: Size<Pixels>, scale: f32) -> Vec<DrawnImage> {
        self.originals.begin();
        let placements = vt.placements();
        let mut drawn = Vec::with_capacity(placements.len());
        let mut keep: HashSet<Key> = HashSet::new();
        for p in &placements {
            // A picture kept on disk: libghostty holds a blank stand-in and the real one is decoded off-thread.
            let stored = vt.picture(p.image);
            let mut rect = placement_rect(p, f32::from(cell.width), f32::from(cell.height), scale);
            if let Some(stored) = &stored {
                rect = original_rect(p, stored.placed, rect, scale);
            }
            // Which copy of the picture this placement is cut from: the stand-in's owner at the size it is drawn at,
            // or libghostty's own pixels.
            let mut copy: Option<(Fit, Arc<Decoded>)> = None;
            if let Some(stored) = &stored {
                let original = &stored.original;
                let want = fit_size(
                    p.source,
                    original.stand_in,
                    rect,
                    scale,
                    (original.width, original.height),
                );
                copy = self.originals.get(original, want);
                if copy.is_none() {
                    // Not decoded yet: draw nothing, and keep what this placement showed until now (a size change).
                    keep.extend(
                        self.images
                            .keys()
                            .filter(|k| k.0 == p.image && k.3 == original.serial),
                    );
                    continue;
                }
            }
            let key = (
                p.image,
                p.generation,
                p.source,
                stored.as_ref().map_or(0, |s| s.original.serial),
                copy.as_ref().map_or((0, 0), |(fit, _)| *fit),
            );
            keep.insert(key);
            if let std::collections::hash_map::Entry::Vacant(slot) = self.images.entry(key) {
                let (w, h, bgra) = match (&stored, &copy) {
                    (Some(stored), Some((_, decoded))) => {
                        // The placement's part, in the pixels of the copy it is cut from.
                        let part = crop_rect(
                            p.source,
                            stored.original.stand_in,
                            (decoded.width, decoded.height),
                        );
                        let Some(part) = decoded.crop(part) else {
                            continue;
                        };
                        part
                    }
                    _ => {
                        let Some(part) = vt.image_bgra(p.image, p.source) else {
                            continue;
                        };
                        part
                    }
                };
                // The bytes are already BGRA, which is the order the engine uploads; `RgbaImage` only carries them.
                if let Some(buf) = image::RgbaImage::from_raw(w, h, bgra) {
                    slot.insert(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])));
                }
            }
            if let Some(image) = self.images.get(&key) {
                let [x, y, w, h] = rect;
                drawn.push(DrawnImage {
                    below: is_below(p),
                    bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
                    image: image.clone(),
                    image_id: p.image,
                    stored: stored.as_ref().map(|s| s.original.clone()),
                    fetched: None,
                });
            }
        }
        let leaving: Vec<Key> = self
            .images
            .keys()
            .filter(|k| !keep.contains(*k))
            .copied()
            .collect();
        for key in leaving {
            if let Some(image) = self.images.remove(&key) {
                self.gone.push(image);
            }
        }
        self.originals.trim();
        drawn
    }

    /// Takes the uploaded pictures that are no longer drawn.
    ///
    /// The window keeps every painted picture in its texture atlas until it is told to drop it, so a view calls
    /// `cx.drop_image` for each of these.
    ///
    /// # Returns
    /// The pictures that left the screen since the last call.
    // TEST:images::tests[a_picture_that_leaves_is_handed_over_for_dropping]
    pub fn take_gone(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.gone)
    }

    /// Whether a stored picture is still being decoded: the screen has to be painted again to show it when it is.
    pub fn busy(&self) -> bool {
        self.originals.busy()
    }

    /// How many pictures are kept (for tests).
    pub fn len(&self) -> usize {
        self.images.len()
    }

    /// Whether no picture is kept.
    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would also bring the toolkit's own `test` attribute, which shadows `#[test]`.
    use super::{
        Decoded, DrawnImage, ImageCache, Placed, Placement, Vt, crop_rect, fit_size, is_below,
        near_size, original_rect, picture_at, placement_rect, preview_fit, scaled, take_orphans,
    };
    use gpui_kit::{Bounds, RenderImage, point, px, size};
    use std::sync::Arc;

    /// A picture of `w` x `h` logical pixels with its top-left corner at (`x`, `y`); one transparent pixel of data.
    fn drawn(x: f32, y: f32, w: f32, h: f32, below: bool) -> DrawnImage {
        DrawnImage {
            below,
            bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
            image: Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
            image_id: 1,
            stored: None,
            fetched: None,
        }
    }

    #[test]
    fn a_click_hits_the_topmost_picture_over_the_text() {
        // Window position of the grid's corner is (10, 20): the pictures are placed from there.
        let origin = point(px(10.0), px(20.0));
        let pictures = vec![
            drawn(0.0, 0.0, 100.0, 100.0, true),
            drawn(0.0, 0.0, 50.0, 50.0, false),
            drawn(25.0, 25.0, 50.0, 50.0, false),
        ];
        // Where two pictures overlap, the later (upper) one wins.
        let hit = picture_at(&pictures, origin, point(px(10.0 + 30.0), px(20.0 + 30.0)));
        assert!(Arc::ptr_eq(&hit.unwrap().image, &pictures[2].image));
        // Only the lower picture is there: it is the first of the two that are over the text.
        let hit = picture_at(&pictures, origin, point(px(10.0 + 5.0), px(20.0 + 5.0)));
        assert!(Arc::ptr_eq(&hit.unwrap().image, &pictures[1].image));
        // The picture under the text is never hit, and the space outside every picture is nothing.
        assert!(picture_at(&pictures, origin, point(px(10.0 + 90.0), px(20.0 + 90.0))).is_none());
        assert!(picture_at(&pictures, origin, point(px(5.0), px(5.0))).is_none());
    }

    #[test]
    fn the_preview_fills_the_window_but_a_small_picture_is_enlarged_only_twice() {
        let window = size(px(1000.0), px(800.0));
        // A small picture on a plain screen: twice its size, the window has room to spare.
        assert_eq!(
            preview_fit((120, 60), 1.0, window, 24.0),
            size(px(240.0), px(120.0))
        );
        // On a retina screen one picture pixel is half a logical pixel: twice that is the picture's pixel size.
        assert_eq!(
            preview_fit((120, 60), 2.0, window, 24.0),
            size(px(120.0), px(60.0))
        );
        // A big picture fills the window less the margin on every side, the shape kept (wide: the width decides).
        assert_eq!(
            preview_fit((4000, 2000), 1.0, window, 24.0),
            size(px(952.0), px(476.0))
        );
        // A tall one: the height decides.
        let tall = preview_fit((1000, 3000), 1.0, window, 24.0);
        assert!((f32::from(tall.width) - 250.666_66).abs() < 0.01);
        assert!((f32::from(tall.height) - 752.0).abs() < 0.01);
        // A window with no room at all still gives a picture that can be drawn.
        let tiny = preview_fit((120, 60), 1.0, size(px(10.0), px(10.0)), 24.0);
        assert!(f32::from(tiny.width) >= 1.0 && f32::from(tiny.height) >= 1.0);
    }

    #[test]
    fn a_clicked_picture_is_loaded_whole_at_the_size_asked_for() {
        // Held by libghostty: the pixels are in hand, and are scaled down to the size asked for.
        let pixels = Decoded {
            width: 40,
            height: 20,
            bgra: vec![7; 40 * 20 * 4],
        };
        let held = super::Whole::Held(Arc::new(pixels));
        assert_eq!(held.size(), (40, 20));
        let small = held.load((20, 10)).unwrap();
        assert_eq!((small.width, small.height), (20, 10));
        // Never made bigger than it is.
        let same = held.load((400, 200)).unwrap();
        assert_eq!((same.width, same.height), (40, 20));
        // Kept on disk: the file is read and scaled.
        let mut vt = keeping_terminal("whole-click");
        vt.write(&show_png(8, 400, 200, ",c=10,r=3"));
        let stored = vt.picture(8).expect("the picture is stored").original;
        let whole = super::Whole::Stored(stored);
        assert_eq!(whole.size(), (400, 200));
        let loaded = whole.load((100, 50)).unwrap();
        assert_eq!((loaded.width, loaded.height), (100, 50));
        assert!(super::render_image(loaded).is_some());
    }

    /// A placement with the fields the geometry reads.
    fn placement(cell_pixels: Option<[u32; 2]>, z: i32) -> Placement {
        Placement {
            image: 1,
            generation: 1,
            col: 2,
            row: 1,
            width: 16,
            height: 32,
            source: [0, 0, 16, 32],
            offset: [0, 0],
            cell_pixels,
            z,
        }
    }

    #[test]
    fn a_direct_placement_is_scaled_to_logical_pixels() {
        // Cells 10 x 20 logical pixels, a 2x screen: the picture is 16 x 32 device pixels = 8 x 16 logical.
        let p = placement(None, 0);
        assert_eq!(placement_rect(&p, 10.0, 20.0, 2.0), [20.0, 20.0, 8.0, 16.0]);
        // A device-pixel offset moves it by half as many logical pixels.
        let moved = Placement {
            offset: [4, 6],
            ..p
        };
        assert_eq!(
            placement_rect(&moved, 10.0, 20.0, 2.0),
            [22.0, 23.0, 8.0, 16.0]
        );
    }

    #[test]
    fn a_placeholder_follows_the_cell_size() {
        // The picture is measured against an 8 x 8 pixel cell; on 10 x 20 logical cells it is stretched with them.
        let p = placement(Some([8, 8]), 0);
        assert_eq!(
            placement_rect(&p, 10.0, 20.0, 2.0),
            [20.0, 20.0, 20.0, 80.0]
        );
        // The scale does not matter for it.
        assert_eq!(
            placement_rect(&p, 10.0, 20.0, 1.0),
            [20.0, 20.0, 20.0, 80.0]
        );
    }

    #[test]
    fn only_a_direct_placement_with_a_negative_z_goes_under_the_text() {
        assert!(is_below(&placement(None, -1)));
        assert!(!is_below(&placement(None, 0)));
        assert!(!is_below(&placement(Some([8, 8]), -1)));
    }

    /// A 1 x 1 red PNG, transmitted and displayed at the cursor.
    const RED_DOT: &[u8] = b"\x1b_Ga=T,f=100,i=7,q=2;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x1b\\";

    #[test]
    fn a_stand_in_rectangle_maps_back_to_the_original() {
        // The whole stand-in is the whole picture.
        assert_eq!(
            crop_rect([0, 0, 100, 50], (100, 50), (1000, 500)),
            [0, 0, 1000, 500]
        );
        // A piece in the middle, scaled by 10.
        assert_eq!(
            crop_rect([20, 10, 30, 15], (100, 50), (1000, 500)),
            [200, 100, 300, 150]
        );
        // Two neighbouring pieces meet exactly, whatever the rounding.
        let a = crop_rect([0, 0, 33, 50], (100, 50), (999, 500));
        let b = crop_rect([33, 0, 67, 50], (100, 50), (999, 500));
        assert_eq!(a[0] + a[2], b[0]);
        assert_eq!(b[0] + b[2], 999);
        // Never empty.
        assert_eq!(crop_rect([5, 5, 0, 0], (10, 10), (1000, 1000))[2..], [1, 1]);
    }

    #[test]
    fn a_stored_picture_is_drawn_at_its_true_size() {
        let p = Placement {
            source: [0, 0, 256, 100],
            width: 112,
            height: 48,
            ..placement(None, 0)
        };
        let rect = placement_rect(&p, 8.0, 16.0, 1.0);
        let placed = Placed {
            size: Some([100.0, 40.0]),
            source: [0, 0, 256, 100],
        };
        // The whole picture is shown: its true size, from libghostty's corner.
        assert_eq!(
            original_rect(&p, Some(placed), rect, 1.0),
            [rect[0], rect[1], 100.0, 40.0]
        );
        // On a 2x screen the size is in device pixels.
        assert_eq!(
            original_rect(&p, Some(placed), rect, 2.0)[2..],
            [50.0, 20.0]
        );
        // Half of the height is shown: half of the true height.
        let half = Placement {
            source: [0, 50, 256, 50],
            ..p
        };
        assert_eq!(
            original_rect(&half, Some(placed), rect, 1.0)[2..],
            [100.0, 20.0]
        );
        // Libghostty's box is right when the store says so, and for a placeholder or an unknown picture.
        let fixed = Placed {
            size: None,
            ..placed
        };
        assert_eq!(original_rect(&p, Some(fixed), rect, 1.0), rect);
        assert_eq!(original_rect(&p, None, rect, 1.0), rect);
    }

    /// A terminal of 40 x 20 cells of 8 x 16 pixels that keeps big pictures (every picture, whatever its size).
    fn keeping_terminal(name: &str) -> Vt {
        let dir = std::env::temp_dir().join(format!(
            "dogr-pictures-test-{}-images-{name}",
            std::process::id()
        ));
        let mut vt = Vt::new(40, 20);
        assert!(vt.keep_pictures(crate::pictures::Options {
            dir,
            min_original: 0,
            budget: u64::MAX
        }));
        vt.resize(40, 20, 8, 16);
        vt
    }

    /// The kitty command that transmits and shows a `width` x `height` RGBA PNG as image `id`, with `keys` added.
    fn show_png(id: u32, width: u32, height: u32, keys: &str) -> Vec<u8> {
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let pixels: Vec<u8> = (0..width * height)
                .flat_map(|n| [(n % width / 2) as u8, 9, 9, 255])
                .collect();
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&pixels)
                .unwrap();
        }
        let mut command = format!("\x1b_Ga=T,f=100,i={id},q=2{keys};").into_bytes();
        command.extend_from_slice(
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png).as_bytes(),
        );
        command.extend_from_slice(b"\x1b\\");
        command
    }

    /// Prepares frames until the picture decoded off-thread is drawn (or gives up after five seconds).
    fn until_drawn(cache: &mut ImageCache, vt: &Vt, scale: f32) -> Vec<DrawnImage> {
        let cell = size(px(8.0), px(16.0));
        for _ in 0..500 {
            let drawn = cache.prepare(vt, cell, scale);
            if !drawn.is_empty() {
                return drawn;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Vec::new()
    }

    #[test]
    fn a_stored_picture_appears_when_it_has_been_decoded_and_is_drawn_whole() {
        let mut vt = keeping_terminal("whole");
        // A 400 x 200 PNG, sent without columns or rows: the true size is 400 x 200 pixels.
        vt.write(&show_png(3, 400, 200, ""));
        let mut cache = ImageCache::default();
        let cell = size(px(8.0), px(16.0));
        // The first frame has nothing to draw and asks to be painted again.
        assert!(cache.prepare(&vt, cell, 1.0).is_empty());
        assert!(cache.busy());
        let drawn = until_drawn(&mut cache, &vt, 1.0);
        assert_eq!(drawn.len(), 1, "the decoded picture is drawn");
        assert_eq!(drawn[0].bounds.size, size(px(400.0), px(200.0)));
        assert!(!cache.busy());
        // Drawn 1 : 1, it is not scaled down: the upload has all its pixels.
        let uploaded = drawn[0].image.size(0);
        assert_eq!((uploaded.width.0, uploaded.height.0), (400, 200));
        // The same upload on the next frame.
        let again = cache.prepare(&vt, cell, 1.0);
        assert!(Arc::ptr_eq(&drawn[0].image, &again[0].image));
    }

    #[test]
    fn a_stored_picture_is_uploaded_at_the_size_it_is_drawn() {
        let mut vt = keeping_terminal("small");
        // 400 x 200 pixels in 10 columns and 3 rows of cells that are 8 x 16 device pixels: 80 x 48 device pixels.
        vt.write(&show_png(4, 400, 200, ",c=10,r=3"));
        let mut cache = ImageCache::default();
        let drawn = until_drawn(&mut cache, &vt, 2.0);
        assert_eq!(drawn.len(), 1);
        let uploaded = drawn[0].image.size(0);
        assert_eq!(
            (uploaded.width.0, uploaded.height.0),
            (80, 48),
            "the copy in memory has the size of the screen it is drawn on, not of the file"
        );
        // Its memory is the small copy, not the 400 x 200 pixels.
        assert!(
            cache
                .originals
                .slots
                .values()
                .all(|slot| !matches!(slot, super::Slot::Ready { decoded, .. } if decoded.bgra.len() > 80 * 48 * 4))
        );
    }

    #[test]
    fn sizes_within_a_rounding_wobble_are_one_size() {
        assert!(near_size((100, 50), (101, 50)));
        assert!(near_size((1000, 500), (1015, 508)));
        assert!(!near_size((100, 50), (110, 50)));
        assert!(!near_size((100, 50), (100, 60)));
        // The slack is at least two pixels, also for a tiny picture.
        assert!(near_size((4, 4), (6, 4)));
        assert!(!near_size((4, 4), (7, 4)));
    }

    #[test]
    fn a_picture_is_made_the_size_it_is_drawn_at() {
        // The whole stand-in (256 x 128) shown in an 80 x 40 box on a 2x screen: the picture is 160 x 80 pixels.
        let whole = fit_size(
            [0, 0, 256, 128],
            (256, 128),
            [0.0, 0.0, 80.0, 40.0],
            2.0,
            (2000, 1000),
        );
        assert_eq!(whole, (160, 80));
        // Half of the height is shown in half the box: the same size for the whole picture, so a scroll step
        // does not need a new copy.
        let half = fit_size(
            [0, 64, 256, 64],
            (256, 128),
            [0.0, 0.0, 80.0, 20.0],
            2.0,
            (2000, 1000),
        );
        assert_eq!(half, whole);
        // Never bigger than the picture, never smaller than a pixel, and a placement with no part shows it as it is.
        assert_eq!(
            fit_size(
                [0, 0, 256, 128],
                (256, 128),
                [0.0, 0.0, 9000.0, 4500.0],
                1.0,
                (2000, 1000)
            ),
            (2000, 1000)
        );
        assert_eq!(
            fit_size(
                [0, 0, 256, 128],
                (256, 128),
                [0.0, 0.0, 0.0, 0.0],
                1.0,
                (2000, 1000)
            ),
            (1, 1)
        );
        assert_eq!(
            fit_size(
                [0, 0, 0, 0],
                (256, 128),
                [0.0, 0.0, 80.0, 40.0],
                1.0,
                (2000, 1000)
            ),
            (2000, 1000)
        );
        // Scaling keeps the sides asked for, and leaves a small picture alone.
        let decoded = |w: u32, h: u32| Decoded {
            width: w,
            height: h,
            bgra: vec![200; (w * h * 4) as usize],
        };
        let small = scaled(decoded(400, 200), (100, 50));
        assert_eq!(
            (small.width, small.height, small.bgra.len()),
            (100, 50, 100 * 50 * 4)
        );
        assert!(
            small.bgra.iter().all(|b| *b == 200),
            "a flat picture stays flat"
        );
        let same = scaled(decoded(40, 20), (100, 50));
        assert_eq!((same.width, same.height), (40, 20));
    }

    #[test]
    fn a_stored_picture_keeps_one_upload_while_it_scrolls_out_of_sight() {
        let mut vt = keeping_terminal("scroll");
        vt.write(&show_png(5, 400, 200, ",c=10,r=4"));
        let mut cache = ImageCache::default();
        let first = until_drawn(&mut cache, &vt, 1.0);
        assert_eq!(first.len(), 1);
        // Lines scroll the top of the picture away. libghostty still reports the whole picture (its box starts above
        // the screen and the painting is clipped), so the same upload is drawn from a higher place.
        vt.write("\r\n".repeat(18).as_bytes());
        let moved = cache.prepare(&vt, size(px(8.0), px(16.0)), 1.0);
        assert_eq!(moved.len(), 1, "no new decoding is needed");
        assert!(moved[0].bounds.origin.y < first[0].bounds.origin.y);
        assert!(Arc::ptr_eq(&moved[0].image, &first[0].image));
        assert_eq!(
            cache.originals.slots.len(),
            1,
            "one copy of the picture, however far it has scrolled"
        );
    }

    #[test]
    fn a_picture_is_uploaded_once_and_dropped_when_it_leaves() {
        let mut vt = Vt::new(20, 5);
        vt.resize(20, 5, 8, 16);
        vt.write(RED_DOT);
        let mut cache = ImageCache::default();
        let cell = size(px(8.0), px(16.0));
        let first = cache.prepare(&vt, cell, 1.0);
        assert_eq!(first.len(), 1);
        assert!(!first[0].below);
        assert_eq!(first[0].bounds.size, size(px(1.0), px(1.0)));
        assert_eq!(cache.len(), 1);
        // The same picture on the next frame is the same upload, not a new one.
        let second = cache.prepare(&vt, cell, 1.0);
        assert!(Arc::ptr_eq(&first[0].image, &second[0].image));
        // Clear the screen and the image's placement goes: the upload is dropped too, and handed over so that the
        // window can drop it from its atlas.
        vt.write(b"\x1b_Ga=d,d=A\x1b\\");
        assert!(cache.prepare(&vt, cell, 1.0).is_empty());
        assert!(cache.is_empty());
        let gone = cache.take_gone();
        assert_eq!(gone.len(), 1);
        assert!(Arc::ptr_eq(&gone[0], &first[0].image));
        assert!(cache.take_gone().is_empty(), "handed over once");
    }

    #[test]
    fn a_closed_panes_pictures_are_handed_over_for_dropping() {
        let mut vt = Vt::new(20, 5);
        vt.resize(20, 5, 8, 16);
        vt.write(RED_DOT);
        let mut cache = ImageCache::default();
        let shown = cache.prepare(&vt, size(px(8.0), px(16.0)), 1.0);
        assert_eq!(shown.len(), 1);
        // The pane closes: its cache goes, and its upload is left for a window to drop.
        drop(cache);
        let orphans = take_orphans();
        assert!(orphans.iter().any(|o| Arc::ptr_eq(o, &shown[0].image)));
    }
}
