//! Pictures a program draws with the kitty graphics protocol: where each one goes on the screen and the GPU copy
//! of its pixels.
//!
//! libghostty (`vt::Vt`) stores the images and says which of them are visible (`Vt::placements`); this module turns
//! that list into rectangles in logical pixels and keeps one uploaded [`RenderImage`] per picture, so a picture that
//! stays on screen is uploaded once and not at every frame. The drawing itself is in [`crate::paint::paint_frame`].
//!
//! DOGR: follows the image part of `paint_grid` in herdr-app `src/terminal.rs` at 2d1464e (Apache-2.0, see NOTICE),
//! rewritten as a cache type and a pure geometry function with tests. One difference: the offset of a direct placement
//! is divided by the scale like its size (herdr-app adds it as it is; the core never sets it, so nothing changes).

use crate::vt::{Placement, Vt};
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// One picture ready to paint.
#[derive(Clone)]
pub struct DrawnImage {
    /// The picture goes under the text (the program asked for a negative z-index with a direct placement).
    pub below: bool,
    /// Where it goes, in logical pixels from the top-left corner of the first cell.
    pub bounds: Bounds<Pixels>,
    /// The uploaded pixels (BGRA, already cropped to what the placement shows).
    pub image: Arc<RenderImage>,
}

/// What identifies the pixels of one placement: the image, its generation and the cropped part.
type Key = (u32, u64, [u32; 4]);

/// The uploaded pictures of one terminal, kept while they are visible.
#[derive(Default)]
pub struct ImageCache {
    /// The pictures uploaded so far that are still on screen.
    images: HashMap<Key, Arc<RenderImage>>,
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

/// The size of a clicked picture's preview: [`PREVIEW_FACTOR`] times the size on the screen, but never bigger than
/// the area it is shown in (less the margin on every side); the shape of the picture is kept.
///
/// # Parameters
/// - `picture`: the size on the screen, in logical pixels.
/// - `area`: the room the preview may fill (the pane's screen), in logical pixels.
/// - `margin`: space to leave free on every side of the area, in logical pixels.
///
/// # Returns
/// The size of the preview, in logical pixels (at least 1 x 1).
// TEST:images::tests[the_preview_is_twice_as_big_unless_the_pane_is_too_small]
pub fn preview_size(picture: Size<Pixels>, area: Size<Pixels>, margin: f32) -> Size<Pixels> {
    let (w, h) = (
        f32::from(picture.width) * PREVIEW_FACTOR,
        f32::from(picture.height) * PREVIEW_FACTOR,
    );
    let room_w = (f32::from(area.width) - 2.0 * margin).max(1.0);
    let room_h = (f32::from(area.height) - 2.0 * margin).max(1.0);
    // One shrink factor for both sides keeps the shape; it never enlarges beyond the factor above.
    let fit = (room_w / w.max(1.0)).min(room_h / h.max(1.0)).min(1.0);
    size(px((w * fit).max(1.0)), px((h * fit).max(1.0)))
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
        let placements = vt.placements();
        let mut drawn = Vec::with_capacity(placements.len());
        let mut keep: HashSet<Key> = HashSet::new();
        for p in &placements {
            let key = (p.image, p.generation, p.source);
            keep.insert(key);
            if !self.images.contains_key(&key)
                && let Some((w, h, bgra)) = vt.image_bgra(p.image, p.source)
                // The bytes are already BGRA, which is the order the engine uploads; `RgbaImage` only carries them.
                && let Some(buf) = image::RgbaImage::from_raw(w, h, bgra)
            {
                self.images.insert(
                    key,
                    Arc::new(RenderImage::new(vec![image::Frame::new(buf)])),
                );
            }
            if let Some(image) = self.images.get(&key) {
                let [x, y, w, h] =
                    placement_rect(p, f32::from(cell.width), f32::from(cell.height), scale);
                drawn.push(DrawnImage {
                    below: is_below(p),
                    bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
                    image: image.clone(),
                });
            }
        }
        self.images.retain(|k, _| keep.contains(k));
        drawn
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
        DrawnImage, ImageCache, Placement, Vt, is_below, picture_at, placement_rect, preview_size,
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
    fn the_preview_is_twice_as_big_unless_the_pane_is_too_small() {
        // Room to spare: exactly twice.
        let big = size(px(800.0), px(600.0));
        assert_eq!(
            preview_size(size(px(120.0), px(60.0)), big, 16.0),
            size(px(240.0), px(120.0))
        );
        // Too wide for the pane: shrunk to fit inside the margins, the shape kept.
        let narrow = size(px(200.0), px(600.0));
        let fitted = preview_size(size(px(120.0), px(60.0)), narrow, 16.0);
        assert_eq!(fitted, size(px(168.0), px(84.0)));
        // Too tall: the height decides.
        let low = size(px(800.0), px(100.0));
        let fitted = preview_size(size(px(120.0), px(60.0)), low, 10.0);
        assert_eq!(fitted, size(px(160.0), px(80.0)));
        // A pane with no room at all still gives a picture that can be drawn.
        let tiny = preview_size(size(px(120.0), px(60.0)), size(px(10.0), px(10.0)), 16.0);
        assert!(f32::from(tiny.width) >= 1.0 && f32::from(tiny.height) >= 1.0);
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
        // Clear the screen and the image's placement goes: the upload is dropped too.
        vt.write(b"\x1b_Ga=d,d=A\x1b\\");
        assert!(cache.prepare(&vt, cell, 1.0).is_empty());
        assert!(cache.is_empty());
    }
}
