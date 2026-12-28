//! The scale rule, the 80 by 24 minimum, the height of the drawn text, and pointer hit-testing.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::atlas::rasterise;
use rimedelve_ui::cell::{UiBuffer, ink};
use rimedelve_ui::grid::{
    Hit, MIN_COLS, MIN_ROWS, PAGE_CANVAS_MAX, PAGE_CANVAS_MIN, PxRect, largest_scale, page_canvas,
    page_canvas_drawing, pointer_cell, ui_grid,
};

#[test]
fn the_ui_scale_rule_gives_2_at_1280_by_800_3_at_1920_by_1080_and_5_at_2560_by_1440() {
    let g = ui_grid((1280, 800), 1, None);
    assert_eq!((g.scale, g.cols, g.rows), (2, 106, 33));
    assert_eq!(g.cell_px(), (12, 24));
    assert!(!g.below_minimum && !g.setting_refused);
    let g = ui_grid((1920, 1080), 1, None);
    assert_eq!((g.scale, g.cols, g.rows), (3, 106, 30));
    let g = ui_grid((2560, 1440), 1, None);
    assert_eq!((g.scale, g.cols, g.rows), (5, 85, 24));
    // A Retina case in logical points: a 1280 by 800 logical window at display factor 2 is
    // 2560 by 1600 pixels, the scale is 2 and the physical scale 2 times 2.
    let g = ui_grid((2560, 1600), 2, None);
    assert_eq!((g.scale, g.factor, g.pixel_scale()), (2, 2, 4));
    assert_eq!((g.cols, g.rows), (106, 33));
    assert_eq!(g.cell_px(), (24, 48));
    assert_eq!(g.size_px(), (106 * 24, 33 * 48));
    // At 1280 by 800 and factor one, scale two gives a 106 by 33 grid.
    assert_eq!(ui_grid((1280, 800), 1, None).cols, 106);
    // A factor of 0 is treated as 1.
    assert_eq!(ui_grid((1280, 800), 0, None).scale, 2);
}

#[test]
fn a_wide_short_window_cannot_fall_below_24_rows() {
    // 1920 by 480: the width alone would allow scale 4, but the height allows only 1.
    let g = ui_grid((1920, 480), 1, None);
    assert_eq!((g.scale, g.cols, g.rows), (1, 320, 40));
    assert!(g.rows >= MIN_ROWS as u16);
    // Scale 4 here would be 80 by 10.
    assert_eq!(largest_scale((1920, 480)), 1);
    // The smallest window for scale 2: 960 by 576 is exactly 80 by 24 cells.
    let g = ui_grid((960, 576), 1, None);
    assert_eq!((g.scale, g.cols, g.rows), (2, 80, 24));
    // Two different limits. Under 960 by 576 the rule picks scale 1 (capitals only 8 pixels high),
    // but the grid is still 80 by 24 or more, so `below_minimum` stays false: it is set only under
    // 480 by 288, where even scale 1 holds fewer than 80 by 24 cells.
    let g = ui_grid((959, 575), 1, None);
    assert_eq!(g.scale, 1);
    assert!(!g.below_minimum && g.cols >= 80 && g.rows >= 24);
    assert!(!ui_grid((480, 288), 1, None).below_minimum);
    assert!(ui_grid((479, 288), 1, None).below_minimum);
    assert!(ui_grid((480, 287), 1, None).below_minimum);
    let g = ui_grid((640, 480), 1, None);
    assert_eq!((g.scale, g.cols, g.rows), (1, 106, 40));
    assert!(
        !g.below_minimum,
        "640 by 480 still holds 80 by 24 at scale 1"
    );
    let g = ui_grid((400, 300), 1, None);
    assert!(g.below_minimum && g.scale == 1);
    assert_eq!((g.cols, g.rows), (66, 25));
    let g = ui_grid((0, 0), 1, None);
    assert!(g.below_minimum);
    assert_eq!((g.cols, g.rows), (0, 0));
}

#[test]
fn the_scale_rule_is_the_largest_that_keeps_80_by_24_on_both_dimensions() {
    // A sweep over window sizes from 480 by 288 to 3840 by 2160 against a brute-force search.
    let mut checked = 0;
    for w in (480..=3840).step_by(37) {
        for h in (288..=2160).step_by(29) {
            let brute = (1..=64u32)
                .rev()
                .find(|&s| w / (6 * s) >= MIN_COLS && h / (12 * s) >= MIN_ROWS)
                .unwrap_or(0);
            assert_eq!(largest_scale((w, h)), brute, "{w}x{h}");
            let g = ui_grid((w, h), 1, None);
            assert_eq!(g.scale, brute.max(1), "{w}x{h}");
            assert!(
                u32::from(g.cols) >= MIN_COLS && u32::from(g.rows) >= MIN_ROWS,
                "{w}x{h}: {g:?}"
            );
            // One more would break the minimum on some dimension.
            let more = brute + 1;
            assert!(
                w / (6 * more) < MIN_COLS || h / (12 * more) < MIN_ROWS,
                "{w}x{h}"
            );
            checked += 1;
        }
    }
    assert!(checked > 5000);
    // Edge sizes are exact.
    for (w, h, s) in [
        (480, 288, 1),
        (959, 576, 1),
        (960, 575, 1),
        (960, 576, 2),
        (1440, 864, 3),
    ] {
        assert_eq!(ui_grid((w, h), 1, None).scale, s, "{w}x{h}");
    }
}

#[test]
fn the_text_size_setting_can_lower_the_scale_and_a_larger_value_is_refused() {
    // At 1920 by 1080 the rule gives 3; the setting may pick 1, 2 or 3.
    for s in 1u8..=3 {
        let g = ui_grid((1920, 1080), 1, Some(s));
        assert_eq!(g.scale, u32::from(s));
        assert!(!g.setting_refused);
        assert!(u32::from(g.cols) >= MIN_COLS && u32::from(g.rows) >= MIN_ROWS);
    }
    // 4 would drop below 80 by 24: refused, the automatic scale is used, and the grid says so.
    let g = ui_grid((1920, 1080), 1, Some(4));
    assert_eq!(g.scale, 3);
    assert!(g.setting_refused);
    // 0 is not a scale.
    let g = ui_grid((1920, 1080), 1, Some(0));
    assert!(g.setting_refused && g.scale == 3);
    // A setting equal to the automatic scale is not a refusal; `None` is automatic.
    assert!(!ui_grid((1280, 800), 1, Some(2)).setting_refused);
    assert_eq!(ui_grid((1280, 800), 1, Some(1)).cols, 213);
    // In a window too small for scale 2 the setting cannot ask for it.
    assert!(ui_grid((800, 400), 1, Some(2)).setting_refused);
}

#[test]
fn the_page_ui_grid_is_at_least_80_by_24_at_the_minimum_canvas() {
    // The minimum canvas is exactly 80 by 24 at scale 2.
    let g = ui_grid(PAGE_CANVAS_MIN, 1, None);
    assert_eq!((g.cols, g.rows, g.scale), (80, 24, 2));
    assert!(!g.below_minimum);
    // Before the page knows its window, and in a window that reports no size, the default is 1280
    // by 800: 106 by 33 cells.
    assert_eq!(page_canvas(None), (1280, 800));
    assert_eq!(page_canvas(Some((0, 0))), (1280, 800));
    assert_eq!(page_canvas(Some((1280, 0))), (1280, 800));
    let g = ui_grid(page_canvas(None), 1, None);
    assert_eq!((g.cols, g.rows, g.scale), (106, 33, 2));
    // The canvas fills the window, down to the minimum and up to the bound.
    assert_eq!(page_canvas(Some((1920, 1080))), (1920, 1080));
    assert_eq!(page_canvas(Some((800, 400))), (960, 576));
    assert_eq!(page_canvas(Some((1920, 500))), (1920, 576));
    assert_eq!(page_canvas(Some((100_000, 100_000))), (8192, 8192));
    // Whatever the window and the display factor, the UI holds 80 by 24, and it is never in the
    // below-minimum case. The physical canvas is the CSS canvas times the factor.
    for factor in [1u32, 2, 3] {
        for w in (0..=5000).step_by(37) {
            for h in (0..=3000).step_by(41) {
                let css = page_canvas(Some((w, h)));
                let g = ui_grid((css.0 * factor, css.1 * factor), factor, None);
                assert!(
                    g.cols >= MIN_COLS as u16 && g.rows >= MIN_ROWS as u16 && !g.below_minimum,
                    "window {w}x{h} at factor {factor}: canvas {css:?}, grid {}x{}",
                    g.cols,
                    g.rows
                );
            }
        }
    }
}

#[test]
fn the_page_drawing_size_never_passes_the_surface_bound_whatever_the_ratio() {
    // The ratio is kept while the drawing fits: 1280 by 800 at 2 is 2560 by 1600.
    assert_eq!(page_canvas_drawing(Some((1280, 800)), 2), ((1280, 800), 2));
    assert_eq!(page_canvas_drawing(None, 3), ((1280, 800), 3));
    // The edges: 4096 CSS pixels at ratio 2 is exactly the bound, one more is not.
    assert_eq!(page_canvas_drawing(Some((4096, 800)), 2).1, 2);
    assert_eq!(page_canvas_drawing(Some((4097, 800)), 2).1, 1);
    // A 5000-pixel window at ratio 2 would be 10000 pixels: the ratio is lowered to 1.
    assert_eq!(page_canvas_drawing(Some((5000, 900)), 2), ((5000, 900), 1));
    // The height counts too, and so does a window past the CSS bound.
    assert_eq!(page_canvas_drawing(Some((1000, 4500)), 2).1, 1);
    assert_eq!(
        page_canvas_drawing(Some((100_000, 100_000)), 8),
        ((PAGE_CANVAS_MAX, PAGE_CANVAS_MAX), 1)
    );
    // A ratio of 0 is 1. A ratio of 99 is lowered to 8, the most a canvas 960 pixels wide can take
    // within the bound (the clamp to `MAX_FACTOR`, 16, comes first).
    assert_eq!(page_canvas_drawing(Some((800, 600)), 0).1, 1);
    assert_eq!(page_canvas_drawing(Some((800, 600)), 99).1, 8);
    assert_eq!(page_canvas_drawing(Some((100, 100)), 99).1, 8);
    // For every window and ratio the drawing is within the bound and the ratio is at least 1.
    for factor in [1u32, 2, 3, 4, 8] {
        for w in (0..=9000).step_by(97) {
            for h in (0..=9000).step_by(101) {
                let (css, f) = page_canvas_drawing(Some((w, h)), factor);
                assert!(f >= 1 && f <= factor.max(1));
                assert!(css.0 * f <= PAGE_CANVAS_MAX && css.1 * f <= PAGE_CANVAS_MAX);
            }
        }
    }
}

#[test]
fn ui_grid_is_106_by_33_at_1280_by_800_scale_2() {
    let g = ui_grid((1280, 800), 1, None);
    assert_eq!((g.cols, g.rows, g.scale), (106, 33, 2));
    // 106 columns of 12 pixels leave 8 pixels spare, 33 rows of 24 leave 8.
    assert_eq!(g.size_px(), (1272, 792));
}

#[test]
fn ui_text_is_at_least_9_pixels_high_at_1280_by_800() {
    // Text must be at least 9 pixels high in a 1280 by 800 window. The scale comes from the scale
    // rule, `rasterise` draws an H at that scale, and the test counts the rows from its first to
    // its last inked row. The x-height and the cell height are measured too, so the limit holds
    // whichever of the three is called the height of the text.
    let pack = pack_en();
    let atlas = rimedelve_ui::UiAtlas::from_pack(&pack);
    let grid = ui_grid((1280, 800), 1, None);
    let mut buf = UiBuffer::new(3, 1);
    buf.put_text(&atlas, 0, 0, "Hx", ink::INK, ink::BACKGROUND);
    let r = rasterise(&buf, &atlas, grid.pixel_scale());
    let inked_rows = |col: u32| {
        let rows: Vec<u32> = (0..r.height)
            .filter(|&y| {
                (col * 6 * grid.pixel_scale()..(col + 1) * 6 * grid.pixel_scale()).any(|x| {
                    let at = ((y * r.width + x) * 4) as usize;
                    r.rgba[at..at + 3] == ink::INK
                })
            })
            .collect();
        (
            rows.first().copied().unwrap_or(0),
            rows.last().copied().unwrap_or(0),
        )
    };
    let (top, bottom) = inked_rows(0);
    let cap_px = bottom - top + 1;
    let (xtop, xbottom) = inked_rows(1);
    let x_px = xbottom - xtop + 1;
    let cell_px = grid.cell_px().1;
    println!(
        "text at 1280x800: scale {}, capital H {cap_px} px, x-height {x_px} px, cell {cell_px} px",
        grid.scale
    );
    assert!(
        cap_px >= 9,
        "capital height {cap_px} px at scale {}",
        grid.scale
    );
    assert_eq!(
        cap_px,
        u32::from(pack.metrics().cap_height) * grid.scale,
        "the pack's cap height times the scale"
    );
    assert_eq!(x_px, u32::from(pack.metrics().x_height) * grid.scale);
    // The other two heights pass the limit as well.
    assert!(x_px >= 9 && cell_px >= 9);
    // At scale 1 the capitals would be 8 pixels high, under the limit.
    assert_eq!(u32::from(pack.metrics().cap_height), 8);
}

fn world() -> PxRect {
    // A world rectangle for a 1280 by 800 window at scale 2: the top 608 pixels. It ends inside
    // UI row 25 (a row is 24 pixels), and the UI cells begin right below it.
    PxRect {
        x: 0,
        y: 0,
        w: 1280,
        h: 608,
    }
}

#[test]
fn pointer_cell_maps_pixels_to_cells_at_scales_1_2_and_3_and_with_a_display_factor_of_2() {
    // Scale 2, factor 1: a cell is 12 by 24 pixels.
    let g = ui_grid((1280, 800), 1, None);
    assert_eq!(pointer_cell((0, 700), &g, world()), Hit::Ui(0, 29));
    assert_eq!(pointer_cell((11, 700), &g, world()), Hit::Ui(0, 29));
    assert_eq!(pointer_cell((12, 700), &g, world()), Hit::Ui(1, 29));
    assert_eq!(
        pointer_cell((1271, 791), &g, world()),
        Hit::Ui(105, 32),
        "the last cell"
    );
    // The few pixels past the last cell are outside the grid.
    assert_eq!(pointer_cell((1272, 700), &g, world()), Hit::Outside);
    assert_eq!(pointer_cell((100, 792), &g, world()), Hit::Outside);
    // The world rectangle: its first and last pixel; the pixel row just below it is a UI cell's.
    assert_eq!(pointer_cell((0, 0), &g, world()), Hit::World);
    assert_eq!(pointer_cell((1279, 607), &g, world()), Hit::World);
    assert_eq!(pointer_cell((10, 608), &g, world()), Hit::Ui(0, 25));
    // A shorter world rectangle: the pixels it gives up belong to UI cells.
    let short = PxRect {
        x: 0,
        y: 0,
        w: 1280,
        h: 590,
    };
    assert_eq!(pointer_cell((10, 591), &g, short), Hit::Ui(0, 24));
    // Negative pixels and pixels past the window are outside.
    assert_eq!(pointer_cell((-1, 700), &g, world()), Hit::Outside);
    assert_eq!(pointer_cell((5, -3), &g, world()), Hit::Outside);
    assert_eq!(
        pointer_cell((i32::MAX, i32::MAX), &g, world()),
        Hit::Outside
    );
    assert_eq!(
        pointer_cell((i32::MIN, i32::MIN), &g, world()),
        Hit::Outside
    );
    // Scale 1 (a 640 by 480 window): 6 by 12 pixel cells.
    let g1 = ui_grid((640, 480), 1, None);
    let none = PxRect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    assert_eq!(pointer_cell((5, 11), &g1, none), Hit::Ui(0, 0));
    assert_eq!(pointer_cell((6, 12), &g1, none), Hit::Ui(1, 1));
    assert_eq!(pointer_cell((635, 479), &g1, none), Hit::Ui(105, 39));
    // Scale 3 (1920 by 1080): 18 by 36 pixel cells.
    let g3 = ui_grid((1920, 1080), 1, None);
    assert_eq!(pointer_cell((17, 35), &g3, none), Hit::Ui(0, 0));
    assert_eq!(pointer_cell((18, 36), &g3, none), Hit::Ui(1, 1));
    assert_eq!(pointer_cell((1907, 1079), &g3, none), Hit::Ui(105, 29));
    assert_eq!(pointer_cell((1908, 100), &g3, none), Hit::Outside);
    // A display factor of 2 (Retina): the pointer is in physical pixels, a cell is 24 by 48.
    let g2 = ui_grid((2560, 1600), 2, None);
    assert_eq!(g2.cell_px(), (24, 48));
    assert_eq!(pointer_cell((23, 47), &g2, none), Hit::Ui(0, 0));
    assert_eq!(pointer_cell((24, 48), &g2, none), Hit::Ui(1, 1));
    assert_eq!(pointer_cell((2543, 1583), &g2, none), Hit::Ui(105, 32));
    // The same logical point gives the same cell at factor 1 and factor 2.
    assert_eq!(
        pointer_cell((600, 500), &g, none),
        pointer_cell((1200, 1000), &g2, none)
    );
}
