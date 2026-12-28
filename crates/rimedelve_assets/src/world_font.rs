//! The world font atlas: which glyphs the world draws, how the font is fitted into a cell, and the
//! baked atlas the shape table and the renderer read.
//!
//! **Glyph ids.** A vocabulary names glyphs by atlas id (`vocab`). ASCII characters have the same
//! ids as in the plain 8 x 8 atlas of the flat view (`rimedelve_render::GlyphAtlas`):
//!
//! | ids | Unicode | what |
//! |---|---|---|
//! | 0 to 127 | U+0000 to U+007F | ASCII; the 33 control codes (0 to 31 and 127) are blank |
//! | 128 | U+00B7 | middle dot for snow |
//! | 129 to 256 | U+2500 to U+257F | box drawing, 128 glyphs |
//! | 257 to 288 | U+2580 to U+259F | block elements, 32 glyphs |
//!
//! The set only grows at the end, so an id never changes meaning. The atlas is
//! [`ATLAS_COLUMNS`] glyphs wide, 5 rows for 289 glyphs; the 31 slots after the last glyph are
//! blank.
//!
//! **The fit.** One rule for every size. The advance of `M` is exactly the cell width, so the
//! horizontal scale is `cell_w / advance`. The vertical scale is the horizontal one times
//! `stretch / 1000`; 1000 keeps the proportions of the font. The box from the font's ascender to
//! its descender (`hhea` table) is centred vertically in the cell, and the baseline is rounded to a
//! whole pixel. There is no hinting; edges are grey with linear coverage, and each glyph is clipped
//! to its cell.
//!
//! JetBrains Mono's line box is 1.32 em tall and a cell is 2 advances (1.2 em) tall, so a stretch
//! of 1000 already crops a little of the box. A box line or a block still reaches both edges, and a
//! stretch above 1000 crops more.

use crate::error::{AssetError, AssetErrorKind, whole};
use crate::font::{Font, Placement};
use crate::shape::AtlasView;

/// Glyphs per atlas row (the same as `rimedelve_render::GlyphAtlas`).
pub const ATLAS_COLUMNS: u32 = 64;
/// Glyphs in the world atlas.
pub const GLYPH_COUNT: u16 = 289;
/// The id of the middle dot, U+00B7.
pub const MIDDLE_DOT: u16 = 128;
/// The id of U+2500, the first box-drawing glyph.
pub const BOX_FIRST: u16 = 129;
/// The id of U+2580, the first block element.
pub const BLOCK_FIRST: u16 = 257;

/// The cell sizes the game draws at, from the farthest zoom to the nearest (`CELL_SIZES` in
/// `rimedelve_render`).
pub const CELL_SIZES: [(u32, u32); 4] = [(6, 12), (8, 16), (12, 24), (16, 32)];

/// The character an id draws, or `None` for a blank glyph (a control code, or an id past
/// the set).
pub fn glyph_char(id: u16) -> Option<char> {
    match id {
        0..=31 | 127 => None,
        32..=126 => char::from_u32(u32::from(id)),
        MIDDLE_DOT => Some('\u{00B7}'),
        BOX_FIRST..=256 => char::from_u32(0x2500 + u32::from(id - BOX_FIRST)),
        BLOCK_FIRST..=288 => char::from_u32(0x2580 + u32::from(id - BLOCK_FIRST)),
        _ => None,
    }
}

/// The id that draws `c`, if the set holds it. The inverse of [`glyph_char`].
pub fn char_id(c: char) -> Option<u16> {
    let code = u32::from(c);
    let id = match code {
        32..=126 => code,
        0xB7 => u32::from(MIDDLE_DOT),
        0x2500..=0x257F => u32::from(BOX_FIRST) + code - 0x2500,
        0x2580..=0x259F => u32::from(BLOCK_FIRST) + code - 0x2580,
        _ => return None,
    };
    u16::try_from(id).ok()
}

/// A baked atlas: 8-bit coverage, `ATLAS_COLUMNS` glyphs per row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Atlas {
    /// The pixels, `width * height` bytes, 0 empty and 255 inked.
    pub pixels: Vec<u8>,
    /// Width in pixels, `ATLAS_COLUMNS * cell_w`.
    pub width: u32,
    /// Height in pixels, `rows * cell_h`.
    pub height: u32,
    /// Glyph cell width.
    pub cell_w: u32,
    /// Glyph cell height.
    pub cell_h: u32,
}

impl Atlas {
    /// The atlas as the shape-table builder reads it.
    pub fn view(&self) -> AtlasView<'_> {
        AtlasView {
            pixels: &self.pixels,
            width: self.width,
            height: self.height,
            columns: ATLAS_COLUMNS,
            cell_w: self.cell_w,
            cell_h: self.cell_h,
            glyphs: u32::from(GLYPH_COUNT),
        }
    }
}

/// Where the fit of the module docs puts glyphs for a `cell_w x cell_h` cell.
pub fn placement(
    font: &Font<'_>,
    cell_w: u32,
    cell_h: u32,
    stretch: u32,
) -> Result<Placement, AssetError> {
    let m = font
        .glyph_index('M')
        .and_then(|g| font.advance(g))
        .filter(|&a| a > 0)
        .ok_or_else(|| whole(AssetErrorKind::BadFont("no advance for `M`".into())))?;
    let scale_x = f64::from(cell_w) / f64::from(m);
    let scale_y = scale_x * f64::from(stretch) / 1000.0;
    let ascent = f64::from(font.ascender()) * scale_y;
    let descent = -f64::from(font.descender()) * scale_y;
    let baseline = ((f64::from(cell_h) - (ascent + descent)) / 2.0 + ascent + 0.5).floor();
    Ok(Placement {
        scale_x,
        scale_y,
        baseline,
    })
}

/// Rasterises the whole glyph set into an atlas. Fails when the font lacks a character of
/// the set, so a font swap cannot silently leave holes.
pub fn bake(font: &Font<'_>, cell_w: u32, cell_h: u32, stretch: u32) -> Result<Atlas, AssetError> {
    if cell_w == 0 || cell_h == 0 || cell_w > 256 || cell_h > 256 || stretch == 0 {
        return Err(whole(AssetErrorKind::BadBitmap(format!(
            "a {cell_w} x {cell_h} cell at stretch {stretch} is not bakeable"
        ))));
    }
    let place = placement(font, cell_w, cell_h, stretch)?;
    let rows = u32::from(GLYPH_COUNT).div_ceil(ATLAS_COLUMNS);
    let (width, height) = (ATLAS_COLUMNS * cell_w, rows * cell_h);
    let mut pixels = vec![0_u8; width as usize * height as usize];
    for id in 0..GLYPH_COUNT {
        let Some(c) = glyph_char(id) else { continue };
        let gid = font.glyph_index(c).ok_or_else(|| {
            whole(AssetErrorKind::BadFont(format!(
                "the font has no glyph for U+{:04X} (atlas id {id})",
                u32::from(c)
            )))
        })?;
        let cell = font.rasterize(gid, place, cell_w, cell_h)?;
        let (left, top) = (
            u32::from(id) % ATLAS_COLUMNS * cell_w,
            u32::from(id) / ATLAS_COLUMNS * cell_h,
        );
        for y in 0..cell_h {
            let from = (y * cell_w) as usize;
            let to = ((top + y) * width + left) as usize;
            if let (Some(src), Some(dst)) = (
                cell.get(from..from + cell_w as usize),
                pixels.get_mut(to..to + cell_w as usize),
            ) {
                dst.copy_from_slice(src);
            }
        }
    }
    Ok(Atlas {
        pixels,
        width,
        height,
        cell_w,
        cell_h,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const FONT: &[u8] =
        include_bytes!("../../../assets/fonts/world/JetBrainsMono-Regular.ttf");

    #[test]
    fn ids_and_characters_round_trip() {
        let mut seen = 0;
        for id in 0..GLYPH_COUNT {
            if let Some(c) = glyph_char(id) {
                assert_eq!(char_id(c), Some(id), "id {id} ({c:?})");
                seen += 1;
            }
        }
        // 289 ids, 33 control codes blank.
        assert_eq!(seen, 289 - 33);
        assert_eq!(glyph_char(65), Some('A'));
        assert_eq!(glyph_char(GLYPH_COUNT), None);
        assert_eq!(char_id('\u{2502}'), Some(BOX_FIRST + 2));
        assert_eq!(char_id('\u{2588}'), Some(BLOCK_FIRST + 8));
        assert_eq!(char_id('é'), None);
    }

    #[test]
    fn the_font_maps_every_glyph_of_the_set() {
        let font = Font::parse(FONT).expect("JetBrains Mono parses");
        assert_eq!(font.units_per_em(), 1000);
        assert_eq!((font.ascender(), font.descender()), (1020, -300));
        for id in 0..GLYPH_COUNT {
            if let Some(c) = glyph_char(id) {
                assert!(font.glyph_index(c).is_some(), "U+{:04X}", u32::from(c));
            }
        }
        let m = font.glyph_index('M').expect("M");
        assert_eq!(font.advance(m), Some(600), "a monospace font");
    }

    #[test]
    fn the_fit_puts_the_baseline_on_a_whole_pixel() {
        let font = Font::parse(FONT).expect("parses");
        let p = placement(&font, 8, 16, 1000).expect("fit");
        // 8 / 600 pixels per unit, a line box of 1320 units is 17.6 px, centred in 16 px.
        assert!((p.scale_x - 8.0 / 600.0).abs() < 1e-12);
        assert_eq!(p.scale_y, p.scale_x);
        assert_eq!(p.baseline, 13.0);
        assert!(bake(&font, 0, 16, 1000).is_err());
        assert!(bake(&font, 8, 16, 0).is_err());
    }

    fn fnv(bytes: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }

    #[test]
    fn the_atlas_is_pinned_byte_for_byte() {
        // FNV-1a of the raw pixels at every zoom size.
        let font = Font::parse(FONT).expect("font parses");
        let got: Vec<u64> = CELL_SIZES
            .iter()
            .map(|&(w, h)| fnv(&bake(&font, w, h, 1200).expect("atlas bakes").pixels))
            .collect();
        assert_eq!(
            got,
            [
                5_785_873_574_818_893_325,
                12_609_024_947_327_156_549,
                2_805_268_075_220_193_362,
                719_643_694_080_800_541
            ],
            "pixel hashes of the four world atlases"
        );
    }
}
