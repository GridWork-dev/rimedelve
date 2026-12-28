//! Wrapping by cells, kinsoku as data, layout, frames, the meter and the fit rule.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::cell::{UiBuffer, UiCell, ink};
use rimedelve_ui::layout::{
    ASCII_FRAME, Anchor, Candidate, Rect, anchor, columns, fit, fit_to_cells, frame, meter, rows,
};
use rimedelve_ui::text::{Args, Strings};
use rimedelve_ui::wrap::{WrapMode, WrapRule, wrap};

fn lines(atlas: &rimedelve_ui::UiAtlas, text: &str, width: usize, rule: &WrapRule) -> Vec<String> {
    wrap(atlas, text, width, rule)
        .into_iter()
        .map(|l| l.text)
        .collect()
}

fn cjk_rule() -> WrapRule {
    WrapRule::parse(&fixture("wrap-cjk.txt")).expect("the fixture rule parses")
}

#[test]
fn words_wrap_at_spaces() {
    let atlas = atlas_en();
    let rule = WrapRule::words();
    assert_eq!(
        lines(&atlas, "the quick brown fox", 10, &rule),
        ["the quick", "brown fox"]
    );
    assert_eq!(
        lines(&atlas, "the quick brown fox", 9, &rule),
        ["the quick", "brown fox"]
    );
    assert_eq!(
        lines(&atlas, "the quick brown fox", 8, &rule),
        ["the", "quick", "brown", "fox"]
    );
    assert_eq!(
        lines(&atlas, "the quick brown fox", 40, &rule),
        ["the quick brown fox"]
    );
    // Runs of spaces collapse at a break and are kept inside a line; explicit newlines break.
    assert_eq!(lines(&atlas, "a   b", 3, &rule), ["a", "b"]);
    assert_eq!(lines(&atlas, "a   b", 5, &rule), ["a   b"]);
    assert_eq!(lines(&atlas, "one\n\ntwo", 10, &rule), ["one", "", "two"]);
    assert_eq!(lines(&atlas, "", 10, &rule), [""]);
    assert!(
        wrap(&atlas, "anything", 0, &rule).is_empty(),
        "no width, no lines"
    );
    // The cells of a line are reported.
    let l = wrap(&atlas, "the quick brown fox", 10, &rule);
    assert_eq!(l.iter().map(|l| l.cells).collect::<Vec<_>>(), [9, 9]);
    assert_eq!(rule.mode, WrapMode::Words);
}

#[test]
fn cells_wrap_breaks_between_wide_glyphs_but_not_inside_one() {
    let atlas = atlas_cjk();
    let rule = cjk_rule();
    assert_eq!(rule.mode, WrapMode::Cells);
    // Five wide glyphs in a width of five cells: two per line, never a half.
    let l = wrap(&atlas, "雪雪雪雪雪", 5, &rule);
    assert_eq!(
        l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        ["雪雪", "雪雪", "雪"]
    );
    assert_eq!(l.iter().map(|l| l.cells).collect::<Vec<_>>(), [4, 4, 2]);
    // A glyph wider than the line gets a line of its own; the wrap still ends.
    let l = wrap(&atlas, "雪雪", 1, &rule);
    assert_eq!(
        l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        ["雪", "雪"]
    );
    // Narrow and wide mixed: the break lands between whole characters, every character kept.
    let text = "ab雪cd雪ef";
    for width in 1..=12 {
        let l = wrap(&atlas, text, width, &rule);
        let joined: String = l.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(joined, text, "width {width}: nothing lost or split");
        for line in &l {
            let one_glyph = line.text.chars().count() == 1;
            assert!(line.cells <= width || one_glyph, "width {width}: {line:?}");
        }
    }
}

#[test]
fn kinsoku_keeps_closing_marks_off_a_line_start() {
    let atlas = atlas_cjk();
    let rule = cjk_rule();
    assert!(rule.no_start().contains(&'、') && rule.no_end().contains(&'「'));
    let text = "雪は降り続き、村は静かに眠っている。「寒さが来る」と彼は言った。";
    for width in 4..=60 {
        let l = lines(&atlas, text, width, &rule);
        assert_eq!(l.concat(), text, "width {width}");
        for line in &l[1..] {
            let first = line.chars().next().expect("a line");
            assert!(
                !rule.no_start().contains(&first),
                "width {width}: {first:?} starts {line:?}"
            );
        }
        for line in &l[..l.len() - 1] {
            let last = line.chars().last().expect("a line");
            assert!(
                !rule.no_end().contains(&last),
                "width {width}: {last:?} ends {line:?}"
            );
        }
    }
    // The mark is pushed down with the character before it: width 12 would end the first line
    // with `き` and start the next with `、`.
    let l = lines(&atlas, "雪は降り続き、村は", 12, &rule);
    assert_eq!(l, ["雪は降り続", "き、村は"]);
    // The list is data: a rule with another list changes the result with no code change.
    let other = WrapRule::parse("mode = cells\nno-start = 村\n").expect("parses");
    let l = lines(&atlas, "雪は降り続き、村は", 14, &other);
    for line in &l[1..] {
        assert!(!line.starts_with('村'), "{l:?}");
    }
    assert!(
        WrapRule::parse("no-start = x\n").is_err(),
        "a rule needs its mode"
    );
    assert!(WrapRule::parse("mode = sideways\n").is_err());
    assert!(WrapRule::parse("mode = words\nbogus = 1\n").is_err());
}

#[test]
fn a_word_longer_than_the_line_is_cut_between_whole_characters() {
    let atlas = atlas_cjk();
    let rule = WrapRule::words();
    assert_eq!(
        lines(&atlas, "abcdefghij", 4, &rule),
        ["abcd", "efgh", "ij"]
    );
    assert_eq!(
        lines(&atlas, "ab abcdefghij", 4, &rule),
        ["ab", "abcd", "efgh", "ij"]
    );
    // A wide glyph inside the long word is never split.
    assert_eq!(lines(&atlas, "ab雪cd", 3, &rule), ["ab", "雪c", "d"]);
    // Every character survives at every width, and the long word is cut only at character edges.
    let text = "pneumonoultramicroscopic 雪の村 antidisestablishment";
    for width in 1..=30 {
        let l = lines(&atlas, text, width, &rule);
        assert_eq!(
            l.concat().replace(' ', ""),
            text.replace(' ', ""),
            "width {width}"
        );
    }
}

#[test]
fn layout_is_integer_and_stable() {
    let area = Rect::new(3, 2, 101, 31);
    let first = (
        rows(area, &[Some(2), None, None, Some(5)]),
        columns(area, &[None, Some(10), None]),
        anchor(area, 20, 6, Anchor::Center),
    );
    for _ in 0..100 {
        assert_eq!(
            (
                rows(area, &[Some(2), None, None, Some(5)]),
                columns(area, &[None, Some(10), None]),
                anchor(area, 20, 6, Anchor::Center)
            ),
            first
        );
    }
    // Bands tile the area exactly: the flexible ones share the rest, the first getting the extra.
    let bands = rows(area, &[Some(2), None, None, Some(5)]);
    assert_eq!(
        bands.iter().map(|b| b.h).collect::<Vec<_>>(),
        [2, 12, 12, 5]
    );
    assert_eq!(
        bands.iter().map(|b| u32::from(b.h)).sum::<u32>(),
        u32::from(area.h)
    );
    assert_eq!(bands[1].y, area.y + 2);
    assert_eq!(bands[3].bottom(), area.bottom());
    let cols = columns(area, &[None, Some(10), None]);
    assert_eq!(cols.iter().map(|c| c.w).collect::<Vec<_>>(), [46, 10, 45]);
    // Centring rounds down; an anchor shrinks to fit and stays inside.
    assert_eq!(
        anchor(area, 20, 6, Anchor::Center),
        Rect::new(3 + 40, 2 + 12, 20, 6)
    );
    assert_eq!(anchor(area, 500, 500, Anchor::Center), area);
    assert_eq!(
        anchor(area, 20, 6, Anchor::BottomRight),
        Rect::new(3 + 81, 2 + 25, 20, 6)
    );
    // Bands that ask for more than there is are cut, not wrapped around.
    let over = rows(Rect::new(0, 0, 10, 5), &[Some(4), Some(4), None]);
    assert_eq!(over.iter().map(|b| b.h).collect::<Vec<_>>(), [4, 1, 0]);
    // The end of the u16 range is safe.
    let edge = Rect::new(u16::MAX - 3, u16::MAX - 3, u16::MAX, u16::MAX);
    assert_eq!(edge.right(), u32::from(u16::MAX) * 2 - 3);
    let _ = rows(edge, &[None, None, Some(u16::MAX)]);
    let _ = anchor(edge, u16::MAX, u16::MAX, Anchor::BottomRight);
    assert!(edge.inset(40_000).is_empty());
    assert_eq!(
        Rect::new(0, 0, 5, 5).intersect(Rect::new(3, 3, 5, 5)),
        Rect::new(3, 3, 2, 2)
    );
    assert!(
        Rect::new(0, 0, 5, 5)
            .intersect(Rect::new(9, 9, 2, 2))
            .is_empty()
    );
}

#[test]
fn a_frame_fits_inside_its_rect_at_every_size_from_3_by_3() {
    let atlas = atlas_en();
    let strings = Strings::english();
    for w in 0u16..=14 {
        for h in 0u16..=14 {
            let rect = Rect::new(3, 2, w, h);
            let mut buf = UiBuffer::new(24, 20);
            let before = buf.clone();
            let inner = frame(&mut buf, &atlas, &strings, rect, Some("panel.party"));
            // Nothing outside the rectangle changed.
            for row in 0..20u16 {
                for col in 0..24u16 {
                    if !rect.contains(col, row) {
                        assert_eq!(
                            buf.get(col, row),
                            before.get(col, row),
                            "{w}x{h} at ({col}, {row})"
                        );
                    }
                }
            }
            // The returned inside lies within the rectangle.
            assert!(
                inner.is_empty() || inner.intersect(rect) == inner,
                "{w}x{h}: {inner:?}"
            );
            if w >= 3 && h >= 3 {
                assert_eq!(inner, rect.inset(1));
                let ch = |col: u16, row: u16| {
                    let cell = buf.get(col, row).expect("inside");
                    atlas.char_of(cell.slot)
                };
                let (right, bottom) = (rect.x + w - 1, rect.y + h - 1);
                for c in [
                    (rect.x, rect.y),
                    (right, rect.y),
                    (rect.x, bottom),
                    (right, bottom),
                ] {
                    assert_eq!(ch(c.0, c.1), ASCII_FRAME.corner, "{w}x{h} corner");
                }
                // The inside is solid panel colour.
                for row in inner.y..inner.y + inner.h {
                    for col in inner.x..inner.x + inner.w {
                        assert_eq!(buf.get(col, row).expect("inside").bg, ink::PANEL);
                    }
                }
            } else {
                assert_eq!(inner, rect, "{w}x{h}: a tiny rectangle is only filled");
            }
        }
    }
    // The title sits on the top border, one blank either side, never on a corner, cut to fit.
    let mut buf = UiBuffer::new(30, 5);
    frame(
        &mut buf,
        &atlas,
        &strings,
        Rect::new(0, 0, 30, 5),
        Some("panel.party"),
    );
    assert!(
        buf.to_text(&atlas).starts_with("+ party -"),
        "{}",
        buf.to_text(&atlas)
    );
    let mut buf = UiBuffer::new(9, 4);
    frame(
        &mut buf,
        &atlas,
        &strings,
        Rect::new(0, 0, 9, 4),
        Some("panel.log"),
    );
    let top = buf.to_text(&atlas);
    let top = top.lines().next().expect("a row");
    assert_eq!(top.chars().next(), Some('+'));
    assert_eq!(
        top.chars().last(),
        Some('+'),
        "the corner is a corner: {top:?}"
    );
    // Wide glyphs near the border do not break the frame either.
    let cjk = atlas_cjk();
    let xx = {
        let table = fixture("xx.txt");
        let plural = fixture("plural-other-only.txt");
        let wrap_text = fixture("wrap-cjk.txt");
        Strings::load(
            &[
                ("xx.txt", table.as_str()),
                ("plural-other-only.txt", plural.as_str()),
                ("wrap-cjk.txt", wrap_text.as_str()),
            ],
            "xx",
        )
        .expect("xx")
    };
    for w in 3u16..12 {
        let mut buf = UiBuffer::new(12, 4);
        frame(
            &mut buf,
            &cjk,
            &xx,
            Rect::new(0, 0, w, 4),
            Some("panel.party"),
        );
        for (i, cell) in buf.cells().iter().enumerate() {
            if i % 12 >= usize::from(w) {
                assert_eq!(*cell, UiCell::BLANK, "w {w}: nothing right of the frame");
            }
        }
    }
}

#[test]
fn the_meter_shows_every_value_distinctly() {
    for cells in 2u16..=12 {
        let shown: Vec<String> = (0..=6).map(|v| meter(v, 6, cells)).collect();
        for s in &shown {
            assert_eq!(s.chars().count(), usize::from(cells));
        }
        // 0 of 6 is empty, 6 of 6 is full, and 1 of 6 differs from both; so does 5 of 6.
        assert_eq!(shown[0], ".".repeat(usize::from(cells)));
        assert_eq!(shown[6], "#".repeat(usize::from(cells)));
        assert_ne!(shown[1], shown[0], "{cells} cells: 1 of 6 is not empty");
        assert_ne!(shown[5], shown[6], "{cells} cells: 5 of 6 is not full");
        // Never shrinks as the value grows.
        let filled: Vec<usize> = shown.iter().map(|s| s.matches('#').count()).collect();
        assert!(filled.windows(2).all(|w| w[0] <= w[1]), "{filled:?}");
    }
    // With six cells every value of 0 to 6 is distinct.
    let six: BTreeSetOfStrings = (0..=6).map(|v| meter(v, 6, 6)).collect();
    assert_eq!(six.len(), 7);
    assert_eq!(meter(1, 6, 6), "#.....");
    assert_eq!(meter(3, 6, 6), "###...");
    // Odd corners: no cells, no max, a value over the max.
    assert_eq!(meter(3, 6, 0), "");
    assert_eq!(meter(3, 0, 4), "....");
    assert_eq!(meter(9, 6, 4), "####");
    assert_eq!(meter(u32::MAX, u32::MAX, 4), "####");
    assert_eq!(meter(u32::MAX - 1, u32::MAX, 4), "###.");
}

type BTreeSetOfStrings = std::collections::BTreeSet<String>;

#[test]
fn fit_prefers_the_short_variant_then_drops_by_priority_then_ellipsis() {
    let atlas = atlas_en();
    let strings = Strings::english();
    let args = Args::new().int("n", 3).int("total", 7);
    let home = Candidate {
        key: "hud.home",
        args: &args,
    };
    let just_home = [home.clone()];
    // The long text when it fits, the short variant when only that fits, then an ellipsis.
    assert_eq!(fit(&strings, &atlas, &just_home, 20), "home 3/7");
    assert_eq!(fit(&strings, &atlas, &just_home, 8), "home 3/7");
    assert_eq!(fit(&strings, &atlas, &just_home, 7), "3/7");
    assert_eq!(fit(&strings, &atlas, &just_home, 3), "3/7");
    assert_eq!(fit(&strings, &atlas, &just_home, 2), "3…");
    assert_eq!(fit(&strings, &atlas, &just_home, 1), "…");
    assert_eq!(fit(&strings, &atlas, &just_home, 0), "");
    // Candidates are tried in the panel's priority order, each long then short.
    let torch_args = Args::new().int("n", 12);
    let torch = Candidate {
        key: "hud.torch",
        args: &torch_args,
    };
    let order = [torch.clone(), home.clone()];
    assert_eq!(fit(&strings, &atlas, &order, 30), "torch 12");
    assert_eq!(
        fit(&strings, &atlas, &[home.clone(), torch.clone()], 5),
        "3/7"
    );
    // When no candidate fits, the last one's shortest text is cut with an ellipsis.
    assert_eq!(fit(&strings, &atlas, &order, 2), "3…");
    // A text with no short variant is cut to the width.
    assert_eq!(fit_to_cells(&atlas, "torch 12", 6), "torch…");
    assert_eq!(fit_to_cells(&atlas, "torch 12", 8), "torch 12");
    // A wide glyph is cut whole: five cells hold two wide glyphs and the ellipsis.
    let cjk = atlas_cjk();
    assert_eq!(fit_to_cells(&cjk, "雪雪雪雪", 5), "雪雪…");
    assert_eq!(fit_to_cells(&cjk, "雪雪雪雪", 4), "雪…");
    assert_eq!(fit_to_cells(&cjk, "雪雪雪雪", 8), "雪雪雪雪");
}
