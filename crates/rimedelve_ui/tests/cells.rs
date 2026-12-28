//! Cells, the append-only atlas, the text frame and the CPU rasteriser.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::atlas::{TILES_PER_ROW, TOFU_SLOT, TileRect, UiAtlas, rasterise};
use rimedelve_ui::cell::{UiBuffer, UiCell, Width, ink};
use rimedelve_ui::font::TILE_BYTES;
use rimedelve_ui::layout::Rect;

const INK: [u8; 3] = ink::INK;
const BG: [u8; 3] = ink::BACKGROUND;

#[test]
fn overwriting_half_a_pair_blanks_the_other_half() {
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(8, 1);
    assert_eq!(buf.put_char(&atlas, 2, 0, '雪', INK, BG), 2);
    assert_eq!(buf.get(2, 0).map(|c| c.width), Some(Width::Lead));
    assert_eq!(buf.get(3, 0).map(|c| c.width), Some(Width::Tail));
    // Overwrite the tail: the lead goes blank.
    buf.put(3, 0, UiCell::blank(INK, BG));
    assert_eq!(buf.get(2, 0), Some(UiCell::blank(INK, BG)));
    // Overwrite the lead: the tail goes blank.
    buf.put_char(&atlas, 2, 0, '雪', INK, BG);
    buf.put(2, 0, UiCell::blank(INK, BG));
    assert_eq!(buf.get(3, 0), Some(UiCell::blank(INK, BG)));
    // A wide glyph written over the tail of another wide glyph blanks that one's lead.
    buf.put_char(&atlas, 0, 0, '雪', INK, BG);
    buf.put_char(&atlas, 1, 0, '雪', INK, BG);
    assert_eq!(buf.get(0, 0), Some(UiCell::blank(INK, BG)));
    assert_eq!(buf.get(1, 0).map(|c| c.width), Some(Width::Lead));
    assert_eq!(buf.get(2, 0).map(|c| c.width), Some(Width::Tail));
    // Filling over half a pair blanks the other half too.
    buf.fill(Rect::new(2, 0, 1, 1), UiCell::blank(INK, BG));
    assert_eq!(buf.get(1, 0), Some(UiCell::blank(INK, BG)));
}

#[test]
fn a_wide_glyph_at_the_right_edge_uses_a_head_spacer() {
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(5, 1);
    let used = buf.put_text(&atlas, 3, 0, "雪雪", INK, BG);
    // The first wide glyph takes columns 3 and 4, the last of the row. No column is left for the
    // second one, not even for a spacer.
    assert_eq!(used, 2);
    let mut buf = UiBuffer::new(5, 1);
    let used = buf.put_text(&atlas, 0, 0, "abcd雪", INK, BG);
    assert_eq!(used, 4, "the glyph that does not fit is not counted");
    let last = buf.get(4, 0).expect("last cell");
    assert_eq!(last.width, Width::Head);
    assert_eq!(buf.to_text(&atlas), "abcd ");
    // The clip rectangle is an edge too.
    let mut clipped = UiBuffer::new(8, 1);
    clipped.clip(Rect::new(0, 0, 3, 1));
    clipped.put_text(&atlas, 0, 0, "a雪雪", INK, BG);
    assert_eq!(clipped.get(1, 0).map(|c| c.width), Some(Width::Lead));
    assert_eq!(clipped.get(2, 0).map(|c| c.width), Some(Width::Tail));
    assert_eq!(
        clipped.get(3, 0),
        Some(UiCell::BLANK),
        "nothing is drawn past the clip"
    );
}

#[test]
fn put_text_returns_the_columns_it_used() {
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(20, 2);
    assert_eq!(buf.put_text(&atlas, 0, 0, "abc", INK, BG), 3);
    assert_eq!(buf.put_text(&atlas, 5, 0, "雪a雪", INK, BG), 5);
    assert_eq!(buf.put_text(&atlas, 0, 1, "", INK, BG), 0);
    // Text that runs past the edge stops there.
    assert_eq!(buf.put_text(&atlas, 18, 1, "abcdef", INK, BG), 2);
    // A row outside the buffer is nothing.
    assert_eq!(buf.put_text(&atlas, 0, 2, "abc", INK, BG), 0);
}

#[test]
fn a_missing_glyph_draws_tofu_and_is_counted() {
    let atlas = atlas_en();
    let mut buf = UiBuffer::new(8, 1);
    assert_eq!(buf.tofu_count(), 0);
    buf.put_text(&atlas, 0, 0, "a雪b\u{1F600}", INK, BG);
    assert_eq!(buf.tofu_count(), 2);
    assert_eq!(buf.get(1, 0).map(|c| c.slot), Some(TOFU_SLOT));
    assert_eq!(buf.to_text(&atlas), "a\u{FFFD}b\u{FFFD}    ");
    assert_eq!(atlas.slot_for('雪'), TOFU_SLOT);
}

#[test]
fn the_atlas_grows_by_appending_and_never_moves_a_slot() {
    // A pack with Chinese, Japanese and Korean characters is appended to an atlas in use. The new
    // characters draw as wide cells, and nothing earlier moves.
    let en = pack_en();
    let mut atlas = UiAtlas::from_pack(&en);
    let before_len = atlas.len();
    let before_tiles: Vec<Vec<u8>> = (0..before_len)
        .map(|s| atlas.tile(u16::try_from(s).expect("slot")).to_vec())
        .collect();
    let before_slots: Vec<(char, u16)> = en.chars().map(|c| (c, atlas.slot_for(c))).collect();
    atlas.clear_dirty();
    assert!(atlas.dirty().is_empty());

    let cjk = pack_cjk();
    let range = atlas.append_pack(&cjk).expect("the fixture fits");
    assert_eq!(
        usize::from(range.start),
        before_len,
        "new tiles go after the last one"
    );
    assert!(atlas.len() > before_len);

    // Every earlier slot and byte is unchanged.
    for (s, bytes) in before_tiles.iter().enumerate() {
        assert_eq!(
            atlas.tile(u16::try_from(s).expect("slot")),
            &bytes[..],
            "tile {s}"
        );
    }
    for (c, slot) in before_slots {
        assert_eq!(atlas.slot_for(c), slot, "{c:?}");
    }
    // The dirty rectangles cover exactly the new tiles.
    let mut covered = std::collections::BTreeSet::new();
    for TileRect { col, row, w, h } in atlas.dirty() {
        for r in row..row + h {
            for c in col..col + w {
                assert!(
                    covered.insert(r * TILES_PER_ROW + c),
                    "no tile is listed twice"
                );
            }
        }
    }
    let expect: std::collections::BTreeSet<u32> =
        (u32::from(range.start)..u32::from(range.end)).collect();
    assert_eq!(covered, expect);

    // The new characters draw as wide cells.
    let mut buf = UiBuffer::new(10, 1);
    assert_eq!(buf.put_text(&atlas, 0, 0, "雪あ", INK, BG), 4);
    assert_eq!(buf.tofu_count(), 0);
    let g = atlas.lookup('雪').expect("appended");
    assert_eq!(g.cells, 2);
    assert_eq!(
        buf.get(0, 0).map(|c| (c.width, c.slot)),
        Some((Width::Lead, g.slot))
    );
    assert_eq!(
        buf.get(1, 0).map(|c| (c.width, c.slot)),
        Some((Width::Tail, g.slot + 1))
    );
    // Appending the same pack again changes nothing.
    let len = atlas.len();
    let again = atlas.append_pack(&cjk).expect("nothing new");
    assert!(again.is_empty());
    assert_eq!(atlas.len(), len);
}

#[test]
fn a_full_atlas_gives_tofu_and_a_counted_overflow_not_a_panic() {
    let en = pack_en();
    // Room for the two reserved tiles and ten more.
    let small = UiAtlas::with_capacity(&en, 12);
    assert_eq!(small.len(), 12);
    assert!(
        small.overflow() > 0,
        "the glyphs that did not fit are counted"
    );
    let dropped =
        (0..en.glyph_count()).count() - en.chars().filter(|&c| small.lookup(c).is_some()).count();
    assert_eq!(small.overflow() as usize, dropped);
    let mut buf = UiBuffer::new(4, 1);
    // Some glyph of the pack is missing from the small atlas, and draws as tofu.
    let lost = en
        .chars()
        .find(|&c| small.lookup(c).is_none())
        .expect("one was dropped");
    buf.put_char(&small, 0, 0, lost, INK, BG);
    assert_eq!(buf.get(0, 0).map(|c| c.slot), Some(TOFU_SLOT));
    assert_eq!(buf.tofu_count(), 1);
    // Appending a pack that does not fit changes nothing and says so.
    let mut atlas = UiAtlas::with_capacity(&en, en.glyph_count() as u32 + 4);
    let len = atlas.len();
    let before = atlas.overflow();
    let err = atlas.append_pack(&pack_cjk()).expect_err("it does not fit");
    assert!(err.needed > err.free);
    assert_eq!(atlas.len(), len, "nothing was appended");
    assert!(
        atlas.overflow() > before,
        "the glyphs that did not fit are counted"
    );
}

#[test]
fn to_text_prints_a_wide_glyph_once() {
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(6, 2);
    buf.put_text(&atlas, 0, 0, "a雪b", INK, BG);
    buf.put_text(&atlas, 1, 1, "あ", INK, BG);
    assert_eq!(buf.to_text(&atlas), "a雪b  \n あ   ");
}

#[test]
fn the_checksum_covers_width_and_colour() {
    let atlas = atlas_cjk();
    let mut a = UiBuffer::new(4, 1);
    let mut b = UiBuffer::new(4, 1);
    assert_eq!(a.checksum(), b.checksum());
    a.put_char(&atlas, 0, 0, 'x', INK, BG);
    b.put_char(&atlas, 0, 0, 'x', INK, BG);
    assert_eq!(a.checksum(), b.checksum());
    // A different ink, a different background, a different width flag: all different.
    let base = a.checksum();
    let mut ink_changed = b.clone();
    ink_changed.put_char(&atlas, 0, 0, 'x', ink::ICE, BG);
    assert_ne!(ink_changed.checksum(), base);
    let mut bg_changed = b.clone();
    bg_changed.put_char(&atlas, 0, 0, 'x', INK, ink::DIM);
    assert_ne!(bg_changed.checksum(), base);
    let mut head = b.clone();
    head.put(
        0,
        0,
        UiCell {
            slot: 0,
            width: Width::Head,
            ink: INK,
            bg: BG,
        },
    );
    let mut narrow_blank = b.clone();
    narrow_blank.put(0, 0, UiCell::blank(INK, BG));
    assert_ne!(
        head.checksum(),
        narrow_blank.checksum(),
        "a head spacer is not a blank"
    );
    // The size counts too.
    assert_ne!(
        UiBuffer::new(4, 1).checksum(),
        UiBuffer::new(2, 2).checksum()
    );
}

/// The picture of a capital H in Fusion Pixel 12px (cap height 8, ink 5 wide), written out by hand
/// from the BDF's bitmap rows `88 88 88 F8 88 88 88 88` standing on the baseline (row 10).
const H_ART: [&str; 12] = [
    "......", "......", "#...#.", "#...#.", "#...#.", "#####.", "#...#.", "#...#.", "#...#.",
    "#...#.", "......", "......",
];

#[test]
fn rasterise_matches_an_independent_bit_pattern() {
    let pack = pack_en();
    let atlas = UiAtlas::from_pack(&pack);
    let g = pack.glyph('H').expect("H");
    // Expected pixels from the pack's raw bits, by plain bit arithmetic (row-major, 6 bits a row,
    // most significant bit first), and from the hand-written picture.
    let bits = pack.tiles(g);
    let raw = |x: usize, y: usize| {
        let bit = y * 6 + x;
        bits[bit / 8] & (0x80 >> (bit % 8)) != 0
    };
    for (y, row) in H_ART.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            assert_eq!(raw(x, y), ch == '#', "the pack's H at ({x}, {y})");
        }
    }
    let ink = [200, 100, 50];
    let bg = [1, 2, 3];
    let mut buf = UiBuffer::new(1, 1);
    buf.put_char(&atlas, 0, 0, 'H', ink, bg);
    for scale in 1u32..=3 {
        let r = rasterise(&buf, &atlas, scale);
        assert_eq!((r.width, r.height), (6 * scale, 12 * scale));
        assert_eq!(r.rgba.len(), (r.width * r.height * 4) as usize);
        for py in 0..r.height {
            for px in 0..r.width {
                let on = raw((px / scale) as usize, (py / scale) as usize);
                let at = ((py * r.width + px) * 4) as usize;
                let want = if on { ink } else { bg };
                assert_eq!(
                    &r.rgba[at..at + 3],
                    &want,
                    "scale {scale} pixel ({px}, {py})"
                );
                assert_eq!(r.rgba[at + 3], 255);
            }
        }
    }
    // A wide glyph rasterises its two tiles side by side.
    let cjk = pack_cjk();
    let atlas = UiAtlas::from_pack(&cjk);
    let g = cjk.glyph('Ａ').expect("full-width A");
    let tiles = cjk.tiles(g).to_vec();
    let mut buf = UiBuffer::new(2, 1);
    buf.put_char(&atlas, 0, 0, 'Ａ', ink, bg);
    let r = rasterise(&buf, &atlas, 1);
    assert_eq!((r.width, r.height), (12, 12));
    for py in 0..12usize {
        for px in 0..12usize {
            let (tile, x) = (px / 6, px % 6);
            let bit = py * 6 + x;
            let on = tiles[tile * TILE_BYTES + bit / 8] & (0x80 >> (bit % 8)) != 0;
            let at = (py * 12 + px) * 4;
            assert_eq!(
                &r.rgba[at..at + 3],
                &if on { ink } else { bg },
                "({px}, {py})"
            );
        }
    }
    // A scale of 0 draws as 1, and an enormous picture is refused, not allocated.
    assert_eq!(rasterise(&buf, &atlas, 0).width, 12);
    let huge = UiBuffer::new(4000, 1000);
    assert_eq!(rasterise(&huge, &atlas, 8).rgba.len(), 0);
}

#[test]
fn cells_at_u16_max_do_nothing() {
    let atlas = atlas_en();
    let mut buf = UiBuffer::new(10, 10);
    let before = buf.checksum();
    buf.put(u16::MAX, u16::MAX, UiCell::blank(INK, BG));
    buf.put(u16::MAX, 0, UiCell::blank(INK, BG));
    buf.put_char(&atlas, u16::MAX, 0, 'x', INK, BG);
    assert_eq!(buf.put_text(&atlas, u16::MAX, 0, "abc", INK, BG), 0);
    assert_eq!(buf.put_text(&atlas, 0, u16::MAX, "abc", INK, BG), 0);
    buf.fill(
        Rect::new(u16::MAX, u16::MAX, u16::MAX, u16::MAX),
        UiCell::blank(INK, BG),
    );
    buf.fill(Rect::new(0, 0, u16::MAX, u16::MAX), UiCell::blank(INK, BG));
    buf.rect(
        Rect::new(u16::MAX - 1, u16::MAX - 1, u16::MAX, u16::MAX),
        UiCell::blank(INK, BG),
    );
    assert_eq!(buf.get(u16::MAX, u16::MAX), None);
    assert_eq!(
        buf.checksum(),
        before,
        "nothing outside the buffer changed anything"
    );
    // A text starting at the last column writes exactly one cell; a wide glyph there is a spacer.
    let cjk = atlas_cjk();
    let mut edge = UiBuffer::new(u16::MAX, 1);
    assert_eq!(edge.put_text(&cjk, u16::MAX - 1, 0, "aa", INK, BG), 1);
    assert_eq!(edge.put_text(&cjk, u16::MAX - 1, 0, "雪", INK, BG), 0);
    // A buffer asked for more than the cell limit is cut down rather than allocated.
    let big = UiBuffer::new(u16::MAX, u16::MAX);
    assert!(usize::from(big.cols()) * usize::from(big.rows()) <= rimedelve_ui::cell::MAX_CELLS);
}

#[test]
fn a_clear_cell_rasterises_to_alpha_zero_and_every_other_cell_is_opaque() {
    let atlas = atlas_en();
    let mut buf = UiBuffer::new(3, 1);
    buf.fill(buf.bounds(), UiCell::CLEAR);
    buf.put(1, 0, UiCell::blank(INK, BG));
    buf.put_char(&atlas, 2, 0, 'a', INK, BG);
    assert!(buf.get(0, 0).expect("cell").is_clear());
    assert!(!buf.get(1, 0).expect("cell").is_clear());
    for scale in [1u32, 2, 3] {
        let raster = rasterise(&buf, &atlas, scale);
        let cell_w = 6 * scale;
        for (i, px) in raster.rgba.chunks_exact(4).enumerate() {
            let x = u32::try_from(i).expect("small") % raster.width;
            if x / cell_w == 0 {
                assert_eq!(
                    px,
                    [0, 0, 0, 0],
                    "scale {scale} pixel {i}: a clear pixel is all zero"
                );
            } else {
                assert_eq!(
                    px[3], 255,
                    "scale {scale} pixel {i}: every other pixel is opaque"
                );
            }
        }
    }
    // A blank cell with black ink on black is clear by definition; black ink on a real
    // background, or a real ink on black, is not.
    assert!(UiCell::blank([0; 3], [0; 3]).is_clear());
    assert!(!UiCell::blank([0; 3], BG).is_clear());
    assert!(!UiCell::blank(INK, [0; 3]).is_clear());
    // The text frame of a clear cell is a space.
    assert_eq!(buf.to_text(&atlas).chars().next(), Some(' '));
}
