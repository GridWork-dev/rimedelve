//! The built-in glyph atlas, which the flat text view draws with (the 3D scene has its own, in
//! `scene/fontload.rs`): glyph bitmaps for the GPU pass and for the tests that redraw its frames
//! on the CPU, at any whole-pixel cell size.
//!
//! The atlas is a grid [`ATLAS_COLUMNS`] glyphs wide; glyph `g` sits at column `g % 64` and row
//! `g / 64`. The built-in set is ASCII from font8x8, resampled nearest-neighbour to the cell size.

use crate::view::CellSize;
use font8x8::legacy::BASIC_LEGACY;

/// Glyphs per atlas row.
pub const ATLAS_COLUMNS: u32 = 64;

/// The largest cell side the built-in atlas is built for. A bigger cell gives
/// an empty atlas instead of an allocation nobody asked for.
pub const MAX_CELL_SIDE: u32 = 256;

/// A glyph atlas: `R8` pixels, 255 where inked and 0 elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphAtlas {
    cell: CellSize,
    glyphs: u16,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl GlyphAtlas {
    fn empty(cell: CellSize) -> GlyphAtlas {
        GlyphAtlas {
            cell,
            glyphs: 0,
            width: 0,
            height: 0,
            pixels: Vec::new(),
        }
    }

    /// Glyphs 0 to 127 are ASCII from font8x8: atlas pixel `(x, y)` of a glyph
    /// is the source pixel `(x * 8 / w, y * 8 / h)`. A cell with a zero or an
    /// oversized side (see [`MAX_CELL_SIDE`]) gives an atlas with no glyphs.
    pub fn builtin(cell: CellSize) -> GlyphAtlas {
        let sides = 1..=MAX_CELL_SIDE;
        if !sides.contains(&cell.w) || !sides.contains(&cell.h) {
            return GlyphAtlas::empty(cell);
        }
        let glyphs = u16::try_from(BASIC_LEGACY.len()).unwrap_or(0);
        let rows = u32::from(glyphs).div_ceil(ATLAS_COLUMNS);
        let width = ATLAS_COLUMNS * cell.w;
        let height = rows * cell.h;
        let mut pixels = vec![0_u8; width as usize * height as usize];
        for (glyph, bitmap) in (0_u32..).zip(BASIC_LEGACY.iter()) {
            let (left, top) = (
                glyph % ATLAS_COLUMNS * cell.w,
                glyph / ATLAS_COLUMNS * cell.h,
            );
            for y in 0..cell.h {
                let bits = bitmap.get((y * 8 / cell.h) as usize).copied().unwrap_or(0);
                for x in 0..cell.w {
                    if bits >> (x * 8 / cell.w) & 1 == 1 {
                        let at = (top + y) as usize * width as usize + (left + x) as usize;
                        if let Some(pixel) = pixels.get_mut(at) {
                            *pixel = 255;
                        }
                    }
                }
            }
        }
        GlyphAtlas {
            cell,
            glyphs,
            width,
            height,
            pixels,
        }
    }

    /// The cell size the atlas was built for.
    pub fn cell(&self) -> CellSize {
        self.cell
    }

    /// How many glyphs the atlas holds.
    pub fn glyph_count(&self) -> u16 {
        self.glyphs
    }

    /// The atlas texture size: `64 * cell.w` wide and `ceil(count / 64) * cell.h`
    /// high, or `(0, 0)` for an atlas with no glyphs.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The pixels, row by row, `size().0 * size().1` bytes.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Whether pixel `(x, y)` of `glyph`'s cell is inked. A glyph past the set
    /// or a pixel outside the cell is empty.
    pub fn pixel(&self, glyph: u16, x: u32, y: u32) -> bool {
        if glyph >= self.glyphs || x >= self.cell.w || y >= self.cell.h {
            return false;
        }
        let g = u32::from(glyph);
        let px = g % ATLAS_COLUMNS * self.cell.w + x;
        let py = g / ATLAS_COLUMNS * self.cell.h + y;
        let at = py as usize * self.width as usize + px as usize;
        self.pixels.get(at) == Some(&255)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use font8x8::legacy::BASIC_LEGACY;

    const fn size(w: u32, h: u32) -> CellSize {
        CellSize { w, h }
    }

    fn ink_count(atlas: &GlyphAtlas, glyph: u16) -> usize {
        let cell = atlas.cell();
        (0..cell.h)
            .flat_map(|y| (0..cell.w).map(move |x| (x, y)))
            .filter(|&(x, y)| atlas.pixel(glyph, x, y))
            .count()
    }

    #[test]
    fn builtin_atlas_at_8x16_draws_each_font_row_twice() {
        let atlas = GlyphAtlas::builtin(size(8, 16));
        assert_eq!(atlas.glyph_count(), 128);
        for glyph in 0..128_u16 {
            for y in 0..16 {
                for x in 0..8 {
                    let rows = BASIC_LEGACY[usize::from(glyph)];
                    let expected = rows[(y / 2) as usize] >> x & 1 == 1;
                    assert_eq!(
                        atlas.pixel(glyph, x, y),
                        expected,
                        "glyph {glyph} ({x}, {y})"
                    );
                }
            }
        }
        assert!(ink_count(&atlas, u16::from(b'#')) > 10);
        assert_eq!(ink_count(&atlas, u16::from(b' ')), 0);
        assert_eq!(ink_count(&atlas, 255), 0, "glyph 255 is empty");
        assert!(!atlas.pixel(u16::from(b'#'), 8, 0), "x = 8 is empty");
        assert!(!atlas.pixel(u16::from(b'#'), 0, 16), "y = 16 is empty");
    }

    #[test]
    fn builtin_atlas_at_6x12_resamples_nearest() {
        let atlas = GlyphAtlas::builtin(size(6, 12));
        for glyph in 0..128_u16 {
            for y in 0..12_u32 {
                for x in 0..6_u32 {
                    let rows = BASIC_LEGACY[usize::from(glyph)];
                    let expected = rows[(y * 8 / 12) as usize] >> (x * 8 / 6) & 1 == 1;
                    assert_eq!(
                        atlas.pixel(glyph, x, y),
                        expected,
                        "glyph {glyph} ({x}, {y})"
                    );
                }
            }
        }
        assert!(ink_count(&atlas, u16::from(b'#')) > 8);
    }

    #[test]
    fn atlas_size_follows_the_grid() {
        assert_eq!(GlyphAtlas::builtin(size(8, 16)).size(), (512, 32));
        assert_eq!(GlyphAtlas::builtin(size(6, 12)).size(), (384, 24));
        assert_eq!(GlyphAtlas::builtin(size(16, 32)).size(), (1024, 64));
        let atlas = GlyphAtlas::builtin(size(12, 24));
        let (w, h) = atlas.size();
        assert_eq!(
            atlas.pixels().len(),
            usize::try_from(w * h).expect("small"),
            "one byte per texel"
        );
        assert!(atlas.pixels().iter().all(|&p| p == 0 || p == 255));
        assert!(atlas.pixels().contains(&255));
    }

    #[test]
    fn glyph_past_the_set_is_empty() {
        let atlas = GlyphAtlas::builtin(size(8, 16));
        assert!(!atlas.pixel(128, 0, 0));
        assert!(!atlas.pixel(u16::MAX, 0, 0));
        assert!(!atlas.pixel(u16::MAX, u32::MAX, u32::MAX));
    }

    #[test]
    fn bad_cell_sizes_do_not_panic() {
        for bad in [
            size(0, 16),
            size(8, 0),
            size(0, 0),
            size(u32::MAX, 16),
            size(8, u32::MAX),
            size(u32::MAX, u32::MAX),
        ] {
            let atlas = GlyphAtlas::builtin(bad);
            assert_eq!(atlas.glyph_count(), 0, "{bad:?}");
            assert_eq!(atlas.size(), (0, 0), "{bad:?}");
            assert!(atlas.pixels().is_empty());
            assert!(!atlas.pixel(u16::from(b'#'), 0, 0));
            assert!(!atlas.pixel(0, 0, 0));
        }
    }
}
