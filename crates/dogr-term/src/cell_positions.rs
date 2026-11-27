//! Pins every character cluster of a shaped line to its own terminal cell.
//!
//! herdr-app gets this from `ShapedLine::with_cell_positions`, a method it adds to its patched copy
//! of GPUI. `gpui-fast` has no such method, but `ShapedLine` dereferences to a public `LineLayout`,
//! so the same thing is done here with an extension trait and no engine patch.

use gpui_kit::{LineLayout, Pixels, ShapedLine, px};
use std::{ops::DerefMut, sync::Arc};

/// Cell placement for a shaped line of terminal text.
pub trait CellPositions {
    /// Moves the glyphs of every cluster so that the cluster starts at its cell's left edge.
    ///
    /// # Arguments
    /// * `positions` - `(byte index of the cluster's first character, x in pixels of its cell)`, sorted by
    ///   byte index. A glyph belongs to the last entry whose index is not above the glyph's own index, so
    ///   combining marks and ligature parts move together with their cluster.
    /// * `width` - the width the line takes up afterwards, in pixels (the number of cells times a cell).
    ///
    /// # Returns
    /// The same line with its glyph positions and width replaced.
    // TEST:cell_positions[tests::clusters_move_together]
    fn with_cell_positions(self, positions: &[(usize, Pixels)], width: Pixels) -> Self;
}

impl CellPositions for ShapedLine {
    fn with_cell_positions(mut self, positions: &[(usize, Pixels)], width: Pixels) -> Self {
        let old: &Arc<LineLayout> = &self;
        // The layout may be shared with the text system's line cache, so it is copied, never edited in place.
        let mut runs = old.runs.clone();
        // (entry in `positions`, shift in pixels) of the cluster being moved, so that every glyph of one
        // cluster gets the same shift and the glyphs inside a cluster keep their distances.
        let mut cluster: Option<(usize, Pixels)> = None;
        for run in &mut runs {
            for glyph in &mut run.glyphs {
                let entry = positions
                    .partition_point(|(index, _)| *index <= glyph.index)
                    .saturating_sub(1);
                if cluster.is_none_or(|(index, _)| index != entry) {
                    let target = positions.get(entry).map_or(px(0.), |(_, x)| *x);
                    cluster = Some((entry, target - glyph.position.x));
                }
                glyph.position.x += cluster.expect("set just above").1;
            }
        }
        let layout = LineLayout {
            font_size: old.font_size,
            width,
            ascent: old.ascent,
            descent: old.descent,
            runs,
            len: old.len,
        };
        *self.deref_mut() = Arc::new(layout);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{FontId, GlyphId, Point, ShapedGlyph, ShapedRun, point};

    /// A line of one run whose glyphs sit at the given (byte index, x) pairs.
    fn line(glyphs: &[(usize, f32)]) -> ShapedLine {
        let mut line = ShapedLine::default();
        let run = ShapedRun {
            font_id: FontId(0),
            glyphs: glyphs
                .iter()
                .map(|&(index, x)| ShapedGlyph {
                    id: GlyphId(0),
                    position: point(px(x), px(0.)),
                    index,
                    is_emoji: false,
                })
                .collect(),
        };
        *line.deref_mut() = Arc::new(LineLayout {
            runs: vec![run],
            len: glyphs.len(),
            ..Default::default()
        });
        line
    }

    /// The x of every glyph of the line, in pixels.
    fn xs(line: &ShapedLine) -> Vec<f32> {
        let positions: Vec<Point<Pixels>> = line
            .runs
            .iter()
            .flat_map(|r| r.glyphs.iter().map(|g| g.position))
            .collect();
        positions.iter().map(|p| f32::from(p.x)).collect()
    }

    // TEST:cell_positions[tests::clusters_move_together]
    #[test]
    fn clusters_move_together() {
        // Cells of 8 px; the glyph at index 1 has a combining mark (index 2) that belongs to the same cell.
        let shaped = line(&[(0, 0.), (1, 7.), (2, 9.), (3, 14.)]);
        let placed = shaped.with_cell_positions(&[(0, px(0.)), (1, px(8.)), (3, px(16.))], px(24.));
        assert_eq!(xs(&placed), vec![0., 8., 10., 16.]);
        assert_eq!(f32::from(placed.width), 24.);
    }

    // TEST:cell_positions[tests::shared_layout_is_not_edited]
    #[test]
    fn shared_layout_is_not_edited() {
        let shaped = line(&[(0, 1.), (1, 9.)]);
        let kept = shaped.clone();
        let _ = shaped.with_cell_positions(&[(0, px(0.)), (1, px(8.))], px(16.));
        // The clone shares the same layout; the cache must still see the original positions.
        assert_eq!(xs(&kept), vec![1., 9.]);
    }
}
