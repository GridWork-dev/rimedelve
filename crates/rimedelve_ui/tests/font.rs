//! The font pack format, and what the English pack and the CJK test pack hold.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::font::{FontError, FontPack, FontPackBuilder, TILE_BYTES};
use rimedelve_ui::layout::ASCII_FRAME;

fn glyph_bits(rows: [&str; 12]) -> Vec<u8> {
    let mut tile = [0u8; TILE_BYTES];
    for (y, row) in rows.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            if ch == '#' {
                rimedelve_ui::font::set_tile_pixel(&mut tile, x as u8, y as u8);
            }
        }
    }
    tile.to_vec()
}

fn sample_builder() -> FontPackBuilder {
    let mut b = FontPackBuilder::new(10, 2, 8, 6);
    let h = glyph_bits([
        "......", "......", "#...#.", "#...#.", "#...#.", "#####.", "#...#.", "#...#.", "#...#.",
        "#...#.", "......", "......",
    ]);
    b.add('H', 1, h).expect("narrow glyph");
    let mut wide = glyph_bits([
        "######", "#.....", "#.....", "#.....", "#.....", "#.....", "#.....", "#.....", "#.....",
        "#.....", "#.....", "######",
    ]);
    wide.extend(glyph_bits([
        "######", ".....#", ".....#", ".....#", ".....#", ".....#", ".....#", ".....#", ".....#",
        ".....#", ".....#", "######",
    ]));
    b.add('雪', 2, wide).expect("wide glyph");
    b.add(' ', 1, vec![0; TILE_BYTES]).expect("space");
    b
}

#[test]
fn a_pack_round_trips_through_bake_and_parse() {
    let pack = sample_builder().build();
    let bytes = pack.encode();
    let back = FontPack::parse(&bytes).expect("a baked pack parses");
    assert_eq!(back, pack);
    assert_eq!(back.encode(), bytes);
    let g = back.glyph('H').expect("H is in the pack");
    assert_eq!(back.cells(g), 1);
    assert_eq!(back.char_of(g), Some('H'));
    assert!(back.glyph('Z').is_none());
}

#[test]
fn the_pack_bytes_are_deterministic() {
    let a = sample_builder().build().encode();
    let b = sample_builder().build().encode();
    assert_eq!(a, b);
    // The order glyphs were added in does not matter.
    let mut reversed = FontPackBuilder::new(10, 2, 8, 6);
    let original = sample_builder().build();
    for c in ['雪', ' ', 'H'] {
        let g = original.glyph(c).expect("glyph");
        reversed
            .add(c, original.cells(g), original.tiles(g).to_vec())
            .expect("add");
    }
    assert_eq!(reversed.build().encode(), a);
    // And the shipped pack re-encodes to itself.
    let shipped =
        std::fs::read(root().join("assets/fonts/fusion-pixel-12-latin.pack")).expect("pack");
    assert_eq!(pack_en().encode(), shipped);
}

#[test]
fn ascii_printables_are_all_present() {
    let pack = pack_en();
    for code in 0x20u32..=0x7e {
        let c = char::from_u32(code).expect("ascii");
        let g = pack
            .glyph(c)
            .unwrap_or_else(|| panic!("U+{code:04X} is missing"));
        assert_eq!(pack.cells(g), 1, "U+{code:04X} is one cell");
    }
}

#[test]
fn a_wide_glyph_is_two_consecutive_tiles() {
    let pack = pack_cjk();
    for c in ['雪', '나', 'あ', 'Ａ', '　'] {
        let g = pack
            .glyph(c)
            .unwrap_or_else(|| panic!("{c} is in the fixture pack"));
        assert_eq!(pack.cells(g), 2, "{c} is two cells");
        assert_eq!(pack.tiles(g).len(), 2 * TILE_BYTES, "{c} is two tiles");
    }
    // A full-width capital A has ink on both sides of the tile boundary: its left tile and
    // its right tile are both non-empty, in that order.
    let g = pack.glyph('Ａ').expect("full-width A");
    let tiles = pack.tiles(g);
    assert!(
        tiles[..TILE_BYTES].iter().any(|&b| b != 0),
        "left tile has ink"
    );
    assert!(
        tiles[TILE_BYTES..].iter().any(|&b| b != 0),
        "right tile has ink"
    );
    // The builder keeps a wide glyph's two tiles in the order given.
    let built = sample_builder().build();
    let g = built.glyph('雪').expect("wide");
    let tiles = built.tiles(g);
    assert!(built.pixel(g, 0, 0, 5), "the left tile has the left stroke");
    assert!(
        !built.pixel(g, 0, 5, 5),
        "the left tile's right edge is empty"
    );
    assert!(
        built.pixel(g, 1, 5, 5),
        "the right tile has the right stroke"
    );
    assert_eq!(tiles.len(), 18);
}

#[test]
fn metrics_come_from_the_font() {
    // The numbers of the font's own BDF file, as `assets/fonts/SOURCES.txt` records them. The
    // advance and the cell height are those of the 6 by 12 tile.
    let m = pack_en().metrics();
    assert_eq!(m.cap_height, 8, "cap height");
    assert_eq!(m.x_height, 6, "x-height");
    assert_eq!(m.advance, 6, "advance");
    assert_eq!(m.ascent, 10, "ascent");
    assert_eq!(m.descent, 2, "descent");
    assert_eq!(m.cell_height, 12, "cell height");
    assert_eq!(
        pack_cjk().metrics(),
        m,
        "the CJK test pack has the same metrics"
    );
}

#[test]
fn a_truncated_or_mutated_pack_is_an_error_never_a_panic() {
    let bytes = pack_en().encode();
    let mut rng = Lcg(0x5eed);
    let mut errors = 0;
    for round in 0..10_000 {
        let mut b = bytes.clone();
        match round % 3 {
            0 => {
                let keep = rng.below(b.len() as u64 + 1) as usize;
                b.truncate(keep);
            }
            1 => {
                for _ in 0..=rng.below(4) {
                    let at = rng.below(b.len() as u64) as usize;
                    b[at] ^= 1 << rng.below(8);
                }
            }
            _ => {
                // Mutate the header and the start of the index, where the structure lives.
                let at = rng.below(64.min(b.len() as u64)) as usize;
                b[at] = rng.below(256) as u8;
            }
        }
        match FontPack::parse(&b) {
            Err(_) => errors += 1,
            Ok(pack) => {
                // A pack that parses is safe to read.
                for c in pack.chars().collect::<Vec<_>>() {
                    let g = pack.glyph(c).expect("listed");
                    assert_eq!(pack.tiles(g).len(), usize::from(pack.cells(g)) * TILE_BYTES);
                }
            }
        }
    }
    assert!(errors > 1000, "many mutations are caught ({errors})");
    // And the specific errors are the typed ones.
    assert_eq!(FontPack::parse(b"FHF"), Err(FontError::TooShort));
    assert_eq!(FontPack::parse(&[0u8; 16]), Err(FontError::BadMagic));
    let mut wrong_version = bytes.clone();
    wrong_version[4] = 9;
    assert_eq!(FontPack::parse(&wrong_version), Err(FontError::Version(9)));
    let mut wrong_tile = bytes.clone();
    wrong_tile[6] = 8;
    assert_eq!(
        FontPack::parse(&wrong_tile),
        Err(FontError::TileSize {
            width: 8,
            height: 12
        })
    );
    let mut huge_count = bytes;
    huge_count[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(FontPack::parse(&huge_count), Err(FontError::Count));
}

#[test]
fn the_panel_frame_is_ascii_and_the_wide_box_glyphs_are_not_in_the_pack() {
    // Fusion Pixel 12px has the box-drawing block, but every glyph of it is 12 pixels wide, two
    // cells. A frame drawn with them would take two cells per edge piece, so the shipped frame is
    // the ASCII set `+`, `-` and `|`, which the English pack holds one cell wide, and the English
    // pack leaves the wide box glyphs out.
    let pack = pack_en();
    for c in [
        ASCII_FRAME.corner,
        ASCII_FRAME.horizontal,
        ASCII_FRAME.vertical,
    ] {
        let g = pack
            .glyph(c)
            .unwrap_or_else(|| panic!("{c} is in the pack"));
        assert_eq!(pack.cells(g), 1, "{c} is one cell wide");
    }
    for c in ['─', '│', '┌', '┐', '└', '┘'] {
        assert!(
            pack.glyph(c).is_none(),
            "{c} is two cells wide in the font, so it is not in the pack"
        );
    }
}
