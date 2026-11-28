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
    use super::{ImageCache, Placement, Vt, is_below, placement_rect};
    use gpui_kit::{px, size};
    use std::sync::Arc;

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
