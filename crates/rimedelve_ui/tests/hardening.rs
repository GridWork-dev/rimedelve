//! Panels keep to their frame, layout and scale arithmetic never overflow, hostile assets are
//! bounded, and wrapping uses one separator test and checks kinsoku on the characters that really
//! end and start a line.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::atlas::{MAX_PIXEL_SCALE, UiAtlas, rasterise};
use rimedelve_ui::cell::{UiBuffer, UiCell, Width, ink};
use rimedelve_ui::font::{FontError, FontPack, MAX_GLYPHS};
use rimedelve_ui::gallery::{Entry, Env, PanelKind, render};
use rimedelve_ui::grid::{Hit, MAX_FACTOR, MAX_SCALE, PxRect, UiGrid, pointer_cell, ui_grid};
use rimedelve_ui::layout::{Rect, columns, frame, rows};
use rimedelve_ui::pseudo::{PSEUDO_TAG, pseudo_wide};
use rimedelve_ui::text::{Strings, Table, TextErrorKind};
use rimedelve_ui::wrap::{WrapRule, wrap};

const INK: [u8; 3] = ink::INK;
const BG: [u8; 3] = ink::BACKGROUND;

fn pseudo() -> Strings {
    let table = pseudo_wide(&read_root("assets/text/en.txt")).expect("pseudo-wide builds");
    Strings::load(
        &[
            ("pw.txt", table.as_str()),
            ("plural-one-other.txt", "one: n = 1\nother:\n"),
            ("wrap-words.txt", "mode = words\n"),
        ],
        PSEUDO_TAG,
    )
    .expect("the generated table loads")
}

fn xx() -> Strings {
    let (table, plural, wrap) = (
        fixture("xx.txt"),
        fixture("plural-other-only.txt"),
        fixture("wrap-cjk.txt"),
    );
    Strings::load(
        &[
            ("xx.txt", table.as_str()),
            ("plural-other-only.txt", plural.as_str()),
            ("wrap-cjk.txt", wrap.as_str()),
        ],
        "xx",
    )
    .expect("xx loads")
}

fn draw(panel: PanelKind, fixture: &str, strings: &Strings, cols: u32, rows: u32) -> UiBuffer {
    let atlas = atlas_cjk();
    let entry = Entry {
        name: "t".into(),
        panel,
        fixture: fixture.into(),
        locale: "x".into(),
        // At scale 1 a grid of `cols` by `rows` cells is this many pixels.
        window: (cols * 6, rows * 12),
    };
    render(
        &entry,
        &Env {
            strings,
            atlas: &atlas,
        },
    )
    .expect("renders")
}

/// The characters of one buffer row as `to_text` prints them.
fn row_text(buf: &UiBuffer, atlas: &UiAtlas, row: usize) -> String {
    buf.to_text(atlas)
        .split('\n')
        .nth(row)
        .expect("a row")
        .to_string()
}

/// The border of a framed panel at `rect` is intact: the frame characters in the right places and
/// no head spacer or wide half on any border cell.
fn assert_border(buf: &UiBuffer, atlas: &UiAtlas, rect: Rect, what: &str) {
    let ch = |col: u16, row: u16| {
        let cell = buf.get(col, row).expect("inside the buffer");
        assert_eq!(
            cell.width,
            Width::Narrow,
            "{what}: border cell ({col}, {row}) is narrow"
        );
        atlas.char_of(cell.slot)
    };
    let (left, top) = (rect.x, rect.y);
    let (right, bottom) = (rect.x + rect.w - 1, rect.y + rect.h - 1);
    for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
        assert_eq!(ch(x, y), '+', "{what}: corner ({x}, {y})");
    }
    for y in top + 1..bottom {
        assert_eq!(ch(left, y), '|', "{what}: left border, row {y}");
        assert_eq!(ch(right, y), '|', "{what}: right border, row {y}");
    }
    for x in left + 1..right {
        assert_eq!(ch(x, bottom), '-', "{what}: bottom border, column {x}");
        // The top border is the title and dashes: never a wide half or a head spacer.
        let top_cell = buf.get(x, top).expect("inside");
        assert!(
            matches!(top_cell.width, Width::Narrow | Width::Lead | Width::Tail),
            "{what}: top border cell {x}"
        );
    }
}

#[test]
fn panels_never_overwrite_their_own_frame() {
    let atlas = atlas_cjk();
    // The smallest test canvas: 14 by 8 cells, pseudo-wide, where every line must be cut.
    let strings = pseudo();
    let buf = draw(PanelKind::Party, "start", &strings, 14, 8);
    assert_eq!((buf.cols(), buf.rows()), (14, 8));
    let rect = Rect::new(0, 0, 14, 8);
    assert_border(&buf, &atlas, rect, "party at 14x8 pw");
    // No head spacer is left on the border columns (the frame is whole at its edges).
    for y in 0..8u16 {
        for x in [0u16, 13] {
            assert_ne!(
                buf.get(x, y).expect("cell").width,
                Width::Head,
                "head at ({x}, {y})"
            );
        }
    }
    // The torch line does not fit in the 12 cells inside the frame: it is cut to whole glyphs and
    // an ellipsis, and the right border stays in its place.
    assert_eq!(row_text(&buf, &atlas, 1), "|ｔｏｒｃｈ… |");
    // The home line takes the exact short form.
    assert_eq!(row_text(&buf, &atlas, 5), "|７／７      |");
    // The workers line is fitted too: cut with an ellipsis, border intact.
    assert_eq!(row_text(&buf, &atlas, 6), "|７　ｗｏｒ… |");
    // The member lines: the text is cut to one glyph and an ellipsis, and the meter takes columns
    // 5 to 12, up to the border.
    for (row, name) in [(2usize, 'Ｇ'), (3, 'Ｓ'), (4, 'Ｔ')] {
        let text = row_text(&buf, &atlas, row);
        assert!(text.starts_with(&format!("|{name}…")), "{text}");
        assert!(text.ends_with('|'), "{text}");
    }
    // The same at every width from 3 to 44 cells, both wide locales, both panels.
    for strings in [pseudo(), xx()] {
        for panel in [PanelKind::Party, PanelKind::Log] {
            let fixture = if panel == PanelKind::Party {
                "mid-fight"
            } else {
                "long-name"
            };
            for cols in 3..=44u32 {
                let buf = draw(panel, fixture, &strings, cols, 12);
                let (w, h) = (buf.cols(), buf.rows());
                assert_eq!((u32::from(w), u32::from(h)), (cols, 12));
                let rect = if panel == PanelKind::Party {
                    Rect::new(0, h - 8, w, 8)
                } else {
                    Rect::new(0, 0, w, h)
                };
                if w >= 3 {
                    assert_border(
                        &buf,
                        &atlas,
                        rect,
                        &format!("{panel:?} at {cols} cells, {}", strings.locale()),
                    );
                }
            }
        }
    }
}

#[test]
fn a_clipped_write_never_splits_a_wide_pair_across_the_clip_edge() {
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(10, 1);
    buf.put_text(&atlas, 3, 0, "雪", INK, BG); // cells 3 and 4
    let before = buf.clone();
    // The clip starts at column 4: the tail is inside it, the lead outside.
    buf.clip(Rect::new(4, 0, 6, 1));
    buf.put(4, 0, UiCell::blank(INK, BG));
    assert_eq!(
        buf.cells(),
        before.cells(),
        "overwriting the tail from inside the clip is refused"
    );
    assert_eq!(
        buf.put_text(&atlas, 4, 0, "ab", INK, BG),
        0,
        "a text starting on the tail draws nothing"
    );
    buf.fill(Rect::new(0, 0, 10, 1), UiCell::blank(ink::DIM, ink::PANEL));
    // The fill covers the clip except the half-pair cell: the lead (column 3) is untouched, the
    // tail (column 4) too, the rest of the clip is filled.
    assert_eq!(buf.get(3, 0), before.get(3, 0));
    assert_eq!(buf.get(4, 0), before.get(4, 0));
    assert_eq!(buf.get(5, 0).map(|c| c.bg), Some(ink::PANEL));
    // A wide glyph written over a pair that crosses the edge is refused whole.
    let mut buf = before.clone();
    buf.clip(Rect::new(0, 0, 4, 1));
    assert_eq!(buf.put_char(&atlas, 3, 0, 'あ', INK, BG), 0);
    assert_eq!(
        buf.get(3, 0),
        before.get(3, 0),
        "the cell inside the clip is kept, because its pair crosses the clip edge"
    );
    assert_eq!(
        buf.get(4, 0),
        before.get(4, 0),
        "and nothing outside the clip changed"
    );
    buf.unclip();
    // Inside the clip, an overwrite still blanks the partner (both halves are inside).
    let mut buf = before.clone();
    buf.clip(Rect::new(0, 0, 10, 1));
    buf.put(3, 0, UiCell::blank(INK, BG));
    assert_eq!(buf.get(4, 0), Some(UiCell::blank(INK, BG)));
    assert_eq!(buf.clip_rect(), Rect::new(0, 0, 10, 1));
}

#[test]
fn layout_at_the_edge_of_u16_neither_panics_nor_collides() {
    let max = u16::MAX;
    // inset and frame at the last coordinate.
    for n in [0u16, 1, 2, 100, max] {
        let r = Rect::new(max, max, 3, 3).inset(n);
        assert!(n == 0 || r.is_empty(), "inset {n}: {r:?}");
        let _ = Rect::new(max, 0, 3, 3).inset(n);
        let _ = Rect::new(0, max, 3, 3).inset(n);
        let _ = Rect::new(max - 1, max - 1, max, max).inset(n);
    }
    assert_eq!(
        Rect::new(max, max, 3, 3).inset(1),
        Rect::new(max, max, 0, 0)
    );
    let atlas = atlas_en();
    let strings = Strings::english();
    let mut buf = UiBuffer::new(8, 8);
    let before = buf.clone();
    let inner = frame(
        &mut buf,
        &atlas,
        &strings,
        Rect::new(max, max, 3, 3),
        Some("panel.party"),
    );
    assert!(inner.is_empty());
    assert_eq!(buf, before, "a frame at the last coordinate writes nowhere");
    let _ = frame(
        &mut buf,
        &atlas,
        &strings,
        Rect::new(max - 1, 0, max, max),
        Some("panel.log"),
    );
    // Bands past the last coordinate are empty and sit at it; no two non-empty bands collide.
    let area = Rect::new(max - 5, max - 5, 10, 10);
    for bands in [
        columns(area, &[Some(3), Some(3), Some(3), None]),
        rows(area, &[Some(3), Some(3), Some(3), None]),
        columns(area, &[None, None, None, None, None]),
    ] {
        let live: Vec<Rect> = bands.iter().copied().filter(|b| !b.is_empty()).collect();
        for (i, a) in live.iter().enumerate() {
            for b in &live[i + 1..] {
                assert!(a.intersect(*b).is_empty(), "{a:?} overlaps {b:?}");
                assert!(a.x != b.x || a.y != b.y, "{a:?} and {b:?} share an origin");
            }
        }
        for b in bands.iter().filter(|b| b.is_empty()) {
            assert!(b.x == max || b.y == max || b.w == 0 || b.h == 0);
        }
    }
    let cols = columns(area, &[Some(3), Some(3), Some(3)]);
    assert_eq!(cols[0].x, max - 5);
    assert_eq!(cols[1].x, max - 2);
    assert!(
        cols[2].is_empty() && cols[2].x == max,
        "the third band has no place: {:?}",
        cols[2]
    );
    // 65,538 maximum-sized fixed bands: the sum is capped, nothing overflows.
    let many = vec![Some(max); 65_538];
    let bands = rows(Rect::new(0, 0, 10, max), &many);
    assert_eq!(bands.len(), 65_538);
    let total: u64 = bands.iter().map(|b| u64::from(b.h)).sum();
    assert_eq!(
        total,
        u64::from(max),
        "the bands share exactly the extent there is"
    );
    let bands = columns(Rect::new(max, 0, max, max), &[None, Some(max), None]);
    assert_eq!(bands.len(), 3);
}

#[test]
fn the_pack_count_is_capped_and_checked_before_allocating() {
    // A header that names more glyphs than there are scalar values is refused outright.
    let mut header = b"RDFP".to_vec();
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&[6, 12, 10, 2, 8, 6]);
    let with_count = |count: u32| {
        let mut b = header.clone();
        b.extend_from_slice(&count.to_le_bytes());
        b
    };
    assert_eq!(
        FontPack::parse(&with_count(u32::MAX)),
        Err(FontError::Count)
    );
    assert_eq!(
        FontPack::parse(&with_count(MAX_GLYPHS as u32 + 1)),
        Err(FontError::Count)
    );
    // A count the bytes cannot hold is refused before any entry is reserved.
    assert_eq!(
        FontPack::parse(&with_count(1_000_000)),
        Err(FontError::Count)
    );
    assert_eq!(FontPack::parse(&with_count(1)), Err(FontError::Count));
    // A pack with no glyphs and a large tail parses to an empty pack, and a pack whose index is bad
    // is refused before its tail is copied.
    let mut empty = with_count(0);
    empty.extend(std::iter::repeat_n(0u8, 3 * 1024 * 1024));
    let pack = FontPack::parse(&empty).expect("a pack with no glyphs");
    assert_eq!(pack.glyph_count(), 0);
    let mut bad = with_count(1);
    bad.extend_from_slice(&[0x41, 0, 0, 0, 3, 0, 0, 0, 0]); // width 3
    bad.extend(std::iter::repeat_n(0u8, 3 * 1024 * 1024));
    assert_eq!(FontPack::parse(&bad), Err(FontError::Width(3)));
    assert_eq!(MAX_GLYPHS, 0x10F800);
}

#[cfg(not(target_arch = "wasm32"))]
mod loading {
    use super::*;
    use rimedelve_ui::files::{LoadError, MAX_TEXT_BYTES, load_locale};
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rimedelve_ui_hard_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn copy(from: &std::path::Path, to: &std::path::Path, names: &[&str]) {
        for n in names {
            std::fs::copy(from.join(n), to.join(n)).expect("copy");
        }
    }

    #[test]
    fn the_loader_reads_only_what_the_locale_needs_and_bounds_every_read() {
        let base = temp("bounded");
        let (text, fonts) = (base.join("text"), base.join("fonts"));
        std::fs::create_dir_all(&text).expect("dir");
        std::fs::create_dir_all(&fonts).expect("dir");
        copy(
            &fixtures(),
            &text,
            &["xx.txt", "plural-other-only.txt", "wrap-cjk.txt"],
        );
        copy(&fixtures(), &fonts, &["cjk-test.pack"]);
        std::fs::write(text.join("locales.txt"), "en\nxx\n").expect("list");
        // Huge unrelated files in the folder do not matter: they are never opened.
        let huge = vec![b'a'; usize::try_from(MAX_TEXT_BYTES).expect("fits") + 10];
        std::fs::write(text.join("junk.txt"), &huge).expect("junk");
        std::fs::write(text.join("other-plural-huge.txt"), &huge).expect("junk");
        let loaded = load_locale(&text, &fonts, "xx").expect("xx loads beside the junk");
        assert_eq!(loaded.strings.locale(), "xx");
        // A selected file over the limit is refused, whichever file it is.
        std::fs::write(text.join("plural-other-only.txt"), &huge).expect("big rule");
        let e = load_locale(&text, &fonts, "xx").expect_err("an oversized rule file");
        assert!(
            matches!(e, LoadError::Io(ref m) if m.contains("larger")),
            "{e}"
        );
        copy(&fixtures(), &text, &["plural-other-only.txt"]);
        std::fs::write(text.join("locales.txt"), &huge).expect("big list");
        assert!(matches!(
            load_locale(&text, &fonts, "xx"),
            Err(LoadError::Io(_))
        ));
        std::fs::write(text.join("locales.txt"), "en\nxx\n").expect("list");
        // The font read is bounded too: a pack file over 8 MB is refused unparsed.
        std::fs::write(fonts.join("cjk-test.pack"), vec![0u8; 8 * 1024 * 1024 + 1]).expect("pack");
        let e = load_locale(&text, &fonts, "xx").expect_err("an oversized pack");
        assert!(
            matches!(e, LoadError::Io(ref m) if m.contains("larger")),
            "{e}"
        );
        // A directory where a file belongs is not read.
        std::fs::remove_file(fonts.join("cjk-test.pack")).expect("remove");
        std::fs::create_dir(fonts.join("cjk-test.pack")).expect("a directory");
        assert!(matches!(
            load_locale(&text, &fonts, "xx"),
            Err(LoadError::Io(_))
        ));
        // A header cannot name a path outside the folder.
        std::fs::write(
            text.join("xx.txt"),
            "@locale xx\n@font ../../etc/passwd\n@plural other-only\nk = v\n",
        )
        .expect("table");
        let e = load_locale(&text, &fonts, "xx").expect_err("a path in the header");
        assert!(
            matches!(e, LoadError::Text(ref t) if matches!(t.kind, TextErrorKind::BadHeader(_))),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn header_names_that_become_file_names_are_validated() {
    for bad in [
        "@locale zz\n@font ../x\n",
        "@locale zz\n@font a/b\n",
        "@locale zz\n@font A\n",
        "@locale zz\n@font \n",
        "@locale zz\n@plural bad_name\n",
        "@locale zz\n@wrap a.b\n",
        "@locale ../zz\n",
        "@locale \n",
    ] {
        let e = Table::parse(bad).expect_err(bad);
        assert!(
            matches!(e.kind, TextErrorKind::BadHeader(_)),
            "{bad:?}: {e}"
        );
    }
    assert!(
        Table::parse("@locale zz-1\n@font fusion-pixel-12-latin\n@plural one-other\n@wrap words\n")
            .is_ok()
    );
}

#[test]
fn the_scale_and_the_cell_arithmetic_survive_u32_max() {
    for window in [(u32::MAX, u32::MAX), (u32::MAX, 0), (0, u32::MAX), (1, 1)] {
        for factor in [0, 1, 2, 16, 17, u32::MAX] {
            for setting in [None, Some(0u8), Some(1), Some(64), Some(255)] {
                let g = ui_grid(window, factor, setting);
                assert!(
                    g.scale >= 1 && g.scale <= MAX_SCALE,
                    "{window:?} {factor} {setting:?}: {g:?}"
                );
                assert!(g.factor >= 1 && g.factor <= MAX_FACTOR);
                let _ = (g.pixel_scale(), g.cell_px(), g.size_px());
                let world = PxRect {
                    x: i32::MIN,
                    y: i32::MIN,
                    w: u32::MAX,
                    h: u32::MAX,
                };
                for px in [(0, 0), (i32::MAX, i32::MAX), (i32::MIN, 5), (-1, -1)] {
                    let _ = pointer_cell(px, &g, world);
                }
            }
        }
    }
    let g = ui_grid((u32::MAX, u32::MAX), u32::MAX, None);
    assert_eq!((g.scale, g.factor), (MAX_SCALE, MAX_FACTOR));
    // A grid built by hand with absurd numbers is safe too.
    let wild = UiGrid {
        cols: u16::MAX,
        rows: u16::MAX,
        scale: u32::MAX,
        factor: u32::MAX,
        below_minimum: false,
        setting_refused: false,
    };
    let none = PxRect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    assert_eq!(wild.pixel_scale(), u32::MAX);
    assert_eq!(wild.cell_px(), (u32::MAX, u32::MAX));
    assert_eq!(wild.size_px(), (u32::MAX, u32::MAX));
    assert_eq!(pointer_cell((0, 0), &wild, none), Hit::Ui(0, 0));
    assert_eq!(
        pointer_cell((i32::MAX, i32::MAX), &wild, none),
        Hit::Ui(0, 0)
    );
    let zero = UiGrid {
        scale: 0,
        factor: 0,
        ..wild
    };
    // A scale of 0 is read as a cell of one pixel, so pixel (5, 5) is cell (5, 5).
    assert_eq!(pointer_cell((5, 5), &zero, none), Hit::Ui(5, 5));
    // The rasteriser: a scale of u32::MAX is clamped, and a picture past the pixel limit is empty.
    let atlas = atlas_en();
    let mut buf = UiBuffer::new(1, 1);
    buf.put_char(&atlas, 0, 0, 'H', INK, BG);
    let r = rasterise(&buf, &atlas, u32::MAX);
    assert_eq!(
        (r.width, r.height, r.rgba.len()),
        (0, 0, 0),
        "1024x is over the limit"
    );
    let small = UiBuffer::new(2, 2);
    // 2 by 2 cells at the largest scale is over the pixel limit: empty, not allocated.
    assert!(rasterise(&small, &atlas, MAX_PIXEL_SCALE).rgba.is_empty());
    // At a scale within it the picture is there, and a larger scale is clamped to the maximum.
    let r = rasterise(&small, &atlas, 100);
    assert_eq!((r.width, r.height), (6 * 100 * 2, 12 * 100 * 2));
    let big = UiBuffer::new(u16::MAX, 4);
    assert!(rasterise(&big, &atlas, 1_000).rgba.is_empty());
    assert!(rasterise(&big, &atlas, u32::MAX).rgba.is_empty());
}

#[test]
fn one_separator_test_serves_the_break_the_trim_and_the_skip() {
    let atlas = atlas_cjk();
    let words = WrapRule::words();
    let lines = |text: &str, width| -> Vec<String> {
        wrap(&atlas, text, width, &words)
            .into_iter()
            .map(|l| l.text)
            .collect()
    };
    // The pseudo-wide space is U+3000: a word that fits on the next line is not split.
    assert_eq!(
        lines("ｈｅｌｌｏ　ｗｏｒｌｄ", 12),
        ["ｈｅｌｌｏ", "ｗｏｒｌｄ"],
        "break at the ideographic space, trim it, skip it"
    );
    assert_eq!(
        lines("ａ　　　ｂ", 4),
        ["ａ", "ｂ"],
        "a run of separators collapses at a break"
    );
    assert_eq!(lines("ａ　ｂ", 6), ["ａ　ｂ"], "and is kept inside a line");
    // Mixed spaces.
    assert_eq!(lines("ab　cd ef", 5), ["ab", "cd ef"]);
    // The log of the gallery breaks the long name at a word, not in the middle of one.
    let strings = pseudo();
    let entry = Entry {
        name: "t".into(),
        panel: PanelKind::Log,
        fixture: "long-name".into(),
        locale: "pw".into(),
        window: (960, 576),
    };
    let buf = render(
        &entry,
        &Env {
            strings: &strings,
            atlas: &atlas,
        },
    )
    .expect("renders");
    let text = buf.to_text(&atlas);
    assert!(
        text.contains("Ｄｅｅｐｅｓｔ"),
        "the word 'deepest' is whole:\n{text}"
    );
}

#[test]
fn kinsoku_is_checked_on_the_characters_that_survive_the_break() {
    let atlas = atlas_en();
    let rule = WrapRule::parse("mode = words\nno-start = ,.\nno-end = (\n").expect("parses");
    let lines = |text: &str, width| -> Vec<String> {
        wrap(&atlas, text, width, &rule)
            .into_iter()
            .map(|l| l.text)
            .collect()
    };
    // A break at a space that would start the next line with a comma is not taken: the comma goes
    // with the word before it. The widths start at 5, which holds "two ," whole. A narrower line
    // has to cut the word, as the case below shows.
    for width in 5..=12 {
        for text in ["ab ,cd ef", "one two ,three", "a (b c", "aa (bb) cc"] {
            let l = lines(text, width);
            assert_eq!(
                l.concat().replace(' ', ""),
                text.replace(' ', ""),
                "width {width}: nothing lost from {text:?}"
            );
            for line in &l[1..] {
                let first = line.chars().next().expect("a line");
                assert!(
                    !rule.no_start().contains(&first),
                    "width {width}: {line:?} starts with {first:?} in {l:?}"
                );
            }
            for line in &l[..l.len() - 1] {
                let last = line.chars().last().expect("a line");
                assert!(
                    !rule.no_end().contains(&last),
                    "width {width}: {line:?} ends with {last:?} in {l:?}"
                );
            }
        }
    }
    // A concrete case: width 3 on "ab ,cd" cannot break after "ab" (the comma would start a
    // line), so it breaks inside the word before it.
    let l = lines("ab ,cd", 3);
    assert!(l.iter().all(|x| !x.starts_with(',')), "{l:?}");
}

#[test]
fn the_atlas_capacity_never_exceeds_the_default() {
    // A huge capacity asked for is clamped to what the 2048 by 2048 texture holds.
    let en = pack_en();
    let atlas = UiAtlas::with_capacity(&en, u32::MAX);
    assert!(atlas.len() <= rimedelve_ui::atlas::DEFAULT_CAPACITY as usize);
    assert_eq!(atlas.overflow(), 0);
}

#[test]
fn rasterised_cells_of_a_pair_at_the_edge_do_not_panic() {
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(3, 1);
    buf.put_text(&atlas, 0, 0, "雪あ", INK, BG);
    let r = rasterise(&buf, &atlas, 2);
    assert_eq!((r.width, r.height), (36, 24));
}

#[test]
fn a_panel_keeps_the_callers_clip() {
    use rimedelve_ui::gallery::{PartyView, draw_log, draw_party, log_fixture, party_fixture};
    let atlas = atlas_en();
    let strings = Strings::english();
    let env = Env {
        strings: &strings,
        atlas: &atlas,
    };
    let messages = log_fixture("fight").expect("fixture");
    let view: PartyView = party_fixture("start").expect("fixture");
    for draw in 0..2 {
        let mut buf = UiBuffer::new(40, 12);
        let before = buf.clone();
        // The caller allows only the left half; the panel is drawn over the whole buffer.
        let allowed = Rect::new(0, 0, 20, 12);
        buf.clip(allowed);
        let area = Rect::new(0, 0, 40, 12);
        if draw == 0 {
            draw_log(&mut buf, &env, area, &messages);
        } else {
            draw_party(&mut buf, &env, area, &view);
        }
        assert_eq!(buf.clip_rect(), allowed, "the caller's clip is restored");
        for row in 0..12u16 {
            for col in 20..40u16 {
                assert_eq!(
                    buf.get(col, row),
                    before.get(col, row),
                    "({col}, {row}) is outside the caller's clip"
                );
            }
        }
    }
}
