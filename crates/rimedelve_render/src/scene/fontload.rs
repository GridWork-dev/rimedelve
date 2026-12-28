//! The font-load table: when the font or the zoom's cell size changes, the CPU rasterises every
//! glyph the world draws, and computes each glyph's six coverage means, variance and sum from the
//! real bitmap. The atlas goes up as an `R8Unorm` texture and the shape table as a
//! two-texel-per-glyph float texture, both built from one [`FontTable`].
//!
//! The atlas builder uses no GPU types.
//!
//! The world font is JetBrains Mono Regular, stretched vertically to 1200 thousandths.
//!
//! Glyph ids use their low 15 bits. The final draw masks the reserved top bit.

use crate::glyphs::ATLAS_COLUMNS;
use rimedelve_assets::font::Font;
use rimedelve_assets::shape::{AtlasView, FLOATS_PER_GLYPH, ShapeTable};
use rimedelve_assets::world_font::{self, GLYPH_COUNT};
use rimedelve_assets::{AssetError, AssetErrorKind};

/// JetBrains Mono Regular 2.304, SIL OFL 1.1 (`assets/fonts/world/SOURCES.txt`). The file is not
/// in the repository: run `tools/prepare-assets.py` before a build to download it.
static REGULAR_TTF: &[u8] =
    include_bytes!("../../../../assets/fonts/world/JetBrainsMono-Regular.ttf");

/// The vertical stretch of the world font in thousandths.
pub const WORLD_STRETCH: u32 = 1200;

/// Texels of the shape texture per row: two per glyph, `ATLAS_COLUMNS` glyphs a row.
pub const SHAPE_ROW_TEXELS: u32 = ATLAS_COLUMNS * 2;

/// One cell size of one font: the atlas pixels and the shape table of those pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct FontTable {
    /// The glyph cell in pixels.
    pub cell: (u32, u32),
    /// Glyphs the table holds.
    pub glyphs: u16,
    /// `R8` coverage, `ATLAS_COLUMNS * cell.0` wide and [`FontTable::rows`] `* cell.1` high.
    pub pixels: Vec<u8>,
    /// Each glyph's six coverage means, variance and sum.
    pub shapes: ShapeTable,
}

fn bad(why: impl Into<String>) -> AssetError {
    AssetError {
        line: 0,
        kind: AssetErrorKind::BadBitmap(why.into()),
    }
}

impl FontTable {
    /// Rasterises the world font for `cell` and computes the shape table from the result.
    pub fn build(cell: (u32, u32)) -> Result<FontTable, AssetError> {
        if cell.0 == 0 || cell.1 == 0 || cell.0 > 256 || cell.1 > 256 {
            return Err(bad(format!(
                "a {} x {} cell cannot be baked",
                cell.0, cell.1
            )));
        }
        let font = Font::parse(REGULAR_TTF)?;
        let atlas = world_font::bake(&font, cell.0, cell.1, WORLD_STRETCH)?;
        let mut table = FontTable {
            cell,
            glyphs: GLYPH_COUNT,
            pixels: atlas.pixels,
            shapes: ShapeTable::default(),
        };
        table.shapes = table.measure()?;
        Ok(table)
    }

    fn view(&self) -> AtlasView<'_> {
        AtlasView {
            pixels: &self.pixels,
            width: ATLAS_COLUMNS * self.cell.0,
            height: self.rows() * self.cell.1,
            columns: ATLAS_COLUMNS,
            cell_w: self.cell.0,
            cell_h: self.cell.1,
            glyphs: u32::from(self.glyphs),
        }
    }

    fn measure(&self) -> Result<ShapeTable, AssetError> {
        ShapeTable::from_atlas(&self.view())
    }

    /// Rows of the atlas.
    pub fn rows(&self) -> u32 {
        u32::from(self.glyphs).div_ceil(ATLAS_COLUMNS)
    }

    /// The atlas size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (ATLAS_COLUMNS * self.cell.0, self.rows() * self.cell.1)
    }

    /// The shape table as RGBA32F texels, [`SHAPE_ROW_TEXELS`] wide: glyph `g` is texels
    /// `2 * (g % 64)` and `2 * (g % 64) + 1` of row `g / 64`; its floats are the six means,
    /// the variance and the sum. Returns the floats (four per texel) and the row count.
    pub fn shape_texels(&self) -> (Vec<f32>, u32) {
        let rows = self.rows().max(1);
        let mut out = vec![0.0_f32; (SHAPE_ROW_TEXELS * rows) as usize * 4];
        for (g, shape) in (0_usize..).zip(self.shapes.shapes()) {
            let (col, row) = (g % ATLAS_COLUMNS as usize, g / ATLAS_COLUMNS as usize);
            let at = (row * SHAPE_ROW_TEXELS as usize + col * 2) * 4;
            let mut f = [0.0_f32; FLOATS_PER_GLYPH];
            f[..6].copy_from_slice(&shape.means);
            f[6] = shape.variance;
            f[7] = shape.sum;
            if let Some(dst) = out.get_mut(at..at + FLOATS_PER_GLYPH) {
                dst.copy_from_slice(&f);
            }
        }
        (out, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_assets::shape::ZONES;

    #[test]
    fn the_world_tables_build_at_the_four_zoom_sizes_and_the_fine_sizes() {
        for (w, h) in [(6, 12), (8, 16), (12, 24), (16, 32), (3, 6), (4, 8)] {
            let t = FontTable::build((w, h)).expect("builds");
            assert_eq!(t.glyphs, GLYPH_COUNT);
            assert_eq!(t.shapes.len(), usize::from(GLYPH_COUNT));
            assert_eq!(t.pixels.len() as u32, t.size().0 * t.size().1);
        }
    }

    #[test]
    fn the_world_table_holds_the_regular_face_baked_at_stretch_1200() {
        let t = FontTable::build((8, 16)).expect("builds");
        let font = Font::parse(REGULAR_TTF).expect("font");
        let baked = world_font::bake(&font, 8, 16, 1200).expect("bake");
        assert_eq!(t.pixels, baked.pixels);
        // a capital M is inked, a space is not
        let ink = |id: usize| -> u32 {
            let at = |x: u32, y: u32| {
                let col = id as u32 % ATLAS_COLUMNS;
                let row = id as u32 / ATLAS_COLUMNS;
                u32::from(t.pixels[((row * 16 + y) * ATLAS_COLUMNS * 8 + col * 8 + x) as usize])
            };
            (0..16)
                .flat_map(|y| (0..8).map(move |x| (x, y)))
                .map(|(x, y)| at(x, y))
                .sum()
        };
        assert!(ink(usize::from(b'M')) > 0);
        assert_eq!(ink(usize::from(b' ')), 0);
    }

    #[test]
    fn shape_texels_hold_each_glyphs_means_variance_and_sum() {
        let t = FontTable::build((8, 16)).expect("builds");
        let (texels, rows) = t.shape_texels();
        assert_eq!(rows, 5);
        assert_eq!(texels.len() as u32, SHAPE_ROW_TEXELS * rows * 4);
        for id in [u16::from(b'#'), u16::from(b'.'), 130, 288] {
            let s = t.shapes.get(id).expect("shape");
            let (col, row) = (u32::from(id) % ATLAS_COLUMNS, u32::from(id) / ATLAS_COLUMNS);
            let at = ((row * SHAPE_ROW_TEXELS + col * 2) * 4) as usize;
            assert_eq!(&texels[at..at + ZONES], &s.means);
            assert_eq!(texels[at + 6], s.variance);
            assert_eq!(texels[at + 7], s.sum);
        }
    }

    #[test]
    fn a_zero_or_huge_cell_is_an_error_not_a_panic() {
        for cell in [(0, 16), (8, 0), (300, 16), (8, 300)] {
            assert!(FontTable::build(cell).is_err());
        }
    }
}
