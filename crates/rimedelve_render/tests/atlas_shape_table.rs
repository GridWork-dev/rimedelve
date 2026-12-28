//! The shape table built by `rimedelve_assets` from the real `GlyphAtlas::builtin`, at each of the
//! game's cell sizes, against an independent builder.
//!
//! The independent builder shares no code with `rimedelve_assets`: it reads the atlas through
//! `GlyphAtlas::pixel`, splits every pixel into 2 x 3 sub-pixels so that the zone borders (a
//! half and a third of the cell) land on sub-pixel borders, and counts inked sub-pixels per
//! zone. That is the same area average computed by counting instead of by overlap lengths.

use rimedelve_assets::{AtlasView, ShapeTable};
use rimedelve_render::{ATLAS_COLUMNS, CELL_SIZES, CellSize, GlyphAtlas};

/// The six zone means of `glyph`, row-major, by counting sub-pixels.
fn counted_means(atlas: &GlyphAtlas, glyph: u16, cell: CellSize) -> [f64; 6] {
    let (w, h) = (cell.w, cell.h);
    let mut count = [0_u32; 6];
    for sy in 0..3 * h {
        for sx in 0..2 * w {
            if atlas.pixel(glyph, sx / 2, sy / 3) {
                // The cell is 2w sub-pixels wide: the left half is columns 0 to w - 1.
                let (col, row) = (sx / w, sy / h);
                count[(row * 2 + col) as usize] += 1;
            }
        }
    }
    count.map(|c| f64::from(c) / f64::from(w * h))
}

fn table_of(
    atlas: &GlyphAtlas,
    cell: CellSize,
) -> Result<ShapeTable, rimedelve_assets::AssetError> {
    let (width, height) = atlas.size();
    ShapeTable::from_atlas(&AtlasView {
        pixels: atlas.pixels(),
        width,
        height,
        columns: ATLAS_COLUMNS,
        cell_w: cell.w,
        cell_h: cell.h,
        glyphs: u32::from(atlas.glyph_count()),
    })
}

#[test]
fn the_table_of_the_real_atlas_matches_the_counted_one_at_every_cell_size() {
    for cell in CELL_SIZES {
        let atlas = GlyphAtlas::builtin(cell);
        assert_eq!(atlas.glyph_count(), 128);
        let table = table_of(&atlas, cell).expect("the builtin atlas is well formed");
        assert_eq!(table.len(), 128, "{cell:?}");
        let mut visible = 0;
        for glyph in 0..atlas.glyph_count() {
            let want = counted_means(&atlas, glyph, cell);
            let row = table.get(glyph).expect("a row per glyph");
            for (zone, (got, want)) in row.means.iter().zip(want).enumerate() {
                assert_eq!(
                    *got, want as f32,
                    "{cell:?} glyph {glyph} zone {zone}: table {got}, counted {want}"
                );
            }
            // The sum and the variance, again by plain f64 arithmetic.
            let sum: f64 = want.iter().sum();
            let mean = sum / 6.0;
            let variance: f64 = want.iter().map(|m| (m - mean) * (m - mean)).sum();
            assert!(
                (f64::from(row.sum) - sum).abs() < 1e-5,
                "{cell:?} glyph {glyph}: sum {} against {sum}",
                row.sum
            );
            assert!(
                (f64::from(row.variance) - variance).abs() < 1e-5,
                "{cell:?} glyph {glyph}: variance {} against {variance}",
                row.variance
            );
            visible += usize::from(row.is_visible());
        }
        assert_eq!(visible, 94, "{cell:?}: ASCII 8 x 8 has 94 visible glyphs");
        assert_eq!(table.to_floats().len(), 128 * 8);
    }
}
