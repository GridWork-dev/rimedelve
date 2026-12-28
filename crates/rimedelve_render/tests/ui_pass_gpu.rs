//! The UI pass on a real GPU. The UI layer drawn over the world must be what
//! `rimedelve_ui::rasterise` draws, pixel for pixel, at every scale; a clear cell shows the world
//! and a panel hides it; the atlas uploads only what is new. These tests need a real graphics
//! adapter and check nothing by default; the README says how to switch them on. The pure placement
//! test always runs.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use rimedelve_game::{SCAFFOLD_LEVEL, parse_level, parse_script, replay};
use rimedelve_render::{
    CellBuffer, CellSize, OffscreenRenderer, UiLayer, compose_world_view, palette, placed_layout,
    view_for,
};
use rimedelve_ui::atlas::rasterise;
use rimedelve_ui::cell::{UiBuffer, UiCell, ink};
use rimedelve_ui::font::FontPack;
use rimedelve_ui::gallery::{Env, parse_gallery, render};
use rimedelve_ui::layout::Rect;
use rimedelve_ui::{Strings, UiAtlas, embedded};
use std::path::PathBuf;

const CELL: CellSize = CellSize { w: 8, h: 16 };

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn world(cols: u16, rows: u16) -> CellBuffer {
    let level = parse_level(SCAFFOLD_LEVEL).expect("scaffold parses");
    let (game, _) = replay(level, &parse_script("wwdwt")).expect("replay");
    compose_world_view(&game, &view_for(&game, cols, rows))
}

/// `base` with `raster` over it: where the raster's alpha is 255 its colour, else `base`.
fn composite(base: &[u8], width: u32, raster: &rimedelve_ui::atlas::Raster) -> Vec<u8> {
    let mut out = base.to_vec();
    for y in 0..raster.height {
        for x in 0..raster.width {
            let from = (y * raster.width + x) as usize * 4;
            let to = (y * width + x) as usize * 4;
            // The raster's alpha is 255 or 0: an opaque pixel replaces the world's, alpha too.
            if raster.rgba[from + 3] == 255 {
                out[to..to + 4].copy_from_slice(&raster.rgba[from..from + 4]);
            }
        }
    }
    out
}

fn english() -> (Strings, UiAtlas) {
    (Strings::english(), UiAtlas::from_pack(&embedded::pack_en()))
}

fn test_locale() -> (Strings, UiAtlas) {
    let fixtures = root().join("crates/rimedelve_ui/tests/fixtures");
    let read = |name: &str| std::fs::read_to_string(fixtures.join(name)).expect("a fixture");
    let (table, plural, wrap) = (
        read("xx.txt"),
        read("plural-other-only.txt"),
        read("wrap-cjk.txt"),
    );
    let strings = Strings::load(
        &[
            ("xx.txt", table.as_str()),
            ("plural-other-only.txt", plural.as_str()),
            ("wrap-cjk.txt", wrap.as_str()),
        ],
        "xx",
    )
    .expect("the test locale loads");
    let pack = FontPack::parse(&std::fs::read(fixtures.join("cjk-test.pack")).expect("the pack"))
        .expect("the pack parses");
    (strings, UiAtlas::from_pack(&pack))
}

#[test]
fn a_placed_grid_must_fit_from_its_origin() {
    let at = |cols, rows, target, origin| placed_layout(cols, rows, CELL, target, origin);
    assert_eq!(
        at(10, 5, (80, 80), (0, 0)).map(|l| (l.off_x, l.off_y)),
        Some((0, 0))
    );
    assert_eq!(
        at(10, 5, (100, 100), (20, 4)).map(|l| (l.off_x, l.off_y)),
        Some((20, 4))
    );
    assert!(
        at(10, 5, (80, 80), (1, 0)).is_none(),
        "one pixel past the right edge"
    );
    assert!(
        at(10, 5, (80, 79), (0, 0)).is_none(),
        "one pixel short below"
    );
    assert!(at(0, 5, (80, 80), (0, 0)).is_none(), "an empty grid");
    assert!(
        at(10, 5, (u32::MAX, u32::MAX), (u32::MAX, u32::MAX)).is_none(),
        "an origin at the end of the range does not overflow"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn gpu_ui_pixels_equal_the_cpu_rasterisation() {
    let entries = parse_gallery(
        &std::fs::read_to_string(root().join("tests/ui/gallery.txt")).expect("gallery"),
    )
    .expect("the gallery parses");
    let (en_strings, en_atlas) = english();
    let (xx_strings, xx_atlas) = test_locale();
    let mut gpu = OffscreenRenderer::new().expect("a GPU adapter");
    // A wide-glyph entry (the test locale), a HUD, a log and a party panel, each at three scales.
    for (name, generation) in [
        ("hud-fight-en", 1u64),
        ("log-fight-en", 1),
        ("party-mid-fight-en", 1),
        ("hud-fight-xx", 2),
    ] {
        let entry = entries
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("no gallery entry {name}"));
        let (strings, atlas) = if entry.locale == "xx" {
            (&xx_strings, &xx_atlas)
        } else {
            (&en_strings, &en_atlas)
        };
        let buffer = render(entry, &Env { strings, atlas }).expect("the entry renders");
        for scale in [1u32, 2, 3] {
            let raster = rasterise(&buffer, atlas, scale);
            let window = (raster.width, raster.height);
            let cells = world(10, 5);
            let (_, _, base) = gpu
                .render_window(&cells, CELL, None, window)
                .expect("the world draws");
            let layer = UiLayer {
                buffer: &buffer,
                atlas,
                atlas_generation: generation,
                pixel_scale: scale,
                origin: (0, 0),
            };
            let (w, h, with_ui) = gpu
                .render_window(&cells, CELL, Some(&layer), window)
                .expect("the UI draws");
            assert_eq!((w, h), window);
            let expected = composite(&base, w, &raster);
            // The whole RGBA buffers, lengths included: no pixel the comparison could skip.
            assert_eq!(
                expected.len(),
                with_ui.len(),
                "{name} at scale {scale}: the buffers are the same length"
            );
            assert_eq!(with_ui.len(), (w * h * 4) as usize);
            let differing = expected
                .chunks_exact(4)
                .zip(with_ui.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(
                differing, 0,
                "{name} at scale {scale}: {differing} pixels differ"
            );
            assert!(
                with_ui.chunks_exact(4).all(|px| px[3] == 255),
                "{name} at scale {scale}: every pixel is opaque"
            );
        }
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_clear_cell_shows_the_world_and_a_panel_hides_it() {
    let (strings, atlas) = english();
    let _ = strings;
    // A world of bright cells under a UI layer that is clear except for one panel.
    let mut cells = world(20, 6);
    for cell in &mut cells.cells {
        cell.glyph = u16::from(b'E');
        cell.fg = ink::HOT;
        cell.bg = [200, 0, 0];
    }
    let mut buffer = UiBuffer::new(20, 6);
    buffer.fill(buffer.bounds(), UiCell::CLEAR);
    let panel = UiCell::blank(ink::INK, ink::PANEL);
    buffer.fill(Rect::new(4, 1, 8, 3), panel);
    let scale = 2u32;
    let window = (20 * 6 * scale, 6 * 12 * scale);
    let mut gpu = OffscreenRenderer::new().expect("a GPU adapter");
    // The world is 160 by 96 pixels, drawn at the window's top-left; the rest is background.
    let (_, _, world_only) = gpu
        .render_window(&cells, CELL, None, window)
        .expect("the world draws");
    let layer = UiLayer {
        buffer: &buffer,
        atlas: &atlas,
        atlas_generation: 1,
        pixel_scale: scale,
        origin: (0, 0),
    };
    let (w, _, framed) = gpu
        .render_window(&cells, CELL, Some(&layer), window)
        .expect("the UI draws");
    let at = |x: u32, y: u32| ((y * w + x) * 4) as usize;
    // Inside the panel (cells 4..12 by 1..4 at 12 by 24 pixels): the panel colour.
    for (x, y) in [
        (4 * 12, 24),
        (11 * 12 + 11, 3 * 24 + 23),
        (7 * 12 + 5, 2 * 24 + 7),
    ] {
        assert_eq!(
            framed[at(x, y)..at(x, y) + 3],
            ink::PANEL,
            "panel pixel ({x}, {y})"
        );
        assert_ne!(
            world_only[at(x, y)..at(x, y) + 3],
            ink::PANEL,
            "the world under it was something else"
        );
    }
    // Outside it: exactly the world's pixels, everywhere.
    for y in 0..window.1 {
        for x in 0..window.0 {
            let (cx, cy) = (x / 12, y / 24);
            let in_panel = (4..12).contains(&cx) && (1..4).contains(&cy);
            if !in_panel {
                assert_eq!(
                    framed[at(x, y)..at(x, y) + 4],
                    world_only[at(x, y)..at(x, y) + 4],
                    "pixel ({x}, {y}) is the world's"
                );
            }
        }
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_world_drawn_at_the_origin_is_the_world_drawn_alone() {
    let cells = world(20, 6);
    let mut gpu = OffscreenRenderer::new().expect("a GPU adapter");
    let (w, h, plain) = gpu.render(&cells, CELL).expect("draws");
    let (w2, h2, placed) = gpu
        .render_window(&cells, CELL, None, (w, h))
        .expect("draws at the origin");
    assert_eq!((w, h), (w2, h2));
    assert_eq!(plain, placed, "a window the size of the grid is the grid");

    // In a window larger than the world the grid is at the top-left, not centred: its pixels
    // are the plain picture's at the same offsets, and the rest is the palette background.
    let (bw, bh) = (w + 64, h + 48);
    let (_, _, big) = gpu
        .render_window(&cells, CELL, None, (bw, bh))
        .expect("draws in a larger window");
    let background = [
        palette::BACKGROUND[0],
        palette::BACKGROUND[1],
        palette::BACKGROUND[2],
        255,
    ];
    for y in 0..bh {
        for x in 0..bw {
            let at = ((y * bw + x) * 4) as usize;
            if x < w && y < h {
                let from = ((y * w + x) * 4) as usize;
                assert_eq!(
                    big[at..at + 4],
                    plain[from..from + 4],
                    "world pixel ({x}, {y})"
                );
            } else {
                assert_eq!(big[at..at + 4], background, "background pixel ({x}, {y})");
            }
        }
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_slot_past_a_shorter_atlas_draws_blank_whatever_the_old_atlas_left() {
    // A long atlas (English plus the test pack, past one row of 341 tiles) and a glyph slot in
    // its second row of the texture.
    let cjk = FontPack::parse(
        &std::fs::read(root().join("crates/rimedelve_ui/tests/fixtures/cjk-test.pack"))
            .expect("pack"),
    )
    .expect("parses");
    let mut long = UiAtlas::from_pack(&embedded::pack_en());
    long.append_pack(&cjk).expect("fits");
    assert!(long.len() > 341, "the long atlas reaches a second row");
    let slot = (341..long.len() - 1)
        .map(|s| u16::try_from(s).expect("a slot"))
        .find(|s| long.tile(*s).iter().any(|b| *b != 0))
        .expect("a glyph in the second row");
    let short = UiAtlas::from_pack(&embedded::pack_en());
    assert!(
        usize::from(slot) >= short.len(),
        "past the short atlas's end"
    );

    let mut buffer = UiBuffer::new(4, 2);
    buffer.fill(buffer.bounds(), UiCell::blank(ink::INK, ink::PANEL));
    buffer.put(
        1,
        0,
        UiCell {
            slot,
            width: rimedelve_ui::cell::Width::Narrow,
            ink: ink::HOT,
            bg: ink::PANEL,
        },
    );
    let window = (4 * 6 * 2, 2 * 12 * 2);
    let cells = world(2, 1);
    let mut gpu = OffscreenRenderer::new().expect("a GPU adapter");
    let mut draw = |atlas: &UiAtlas, generation: u64| {
        gpu.render_window(
            &cells,
            CELL,
            Some(&UiLayer {
                buffer: &buffer,
                atlas,
                atlas_generation: generation,
                pixel_scale: 2,
                origin: (0, 0),
            }),
            window,
        )
        .expect("draws")
        .2
    };
    // First the long atlas: the glyph shows. Then the short one, a new generation: the texture
    // still holds the old glyph in that row, and the cell must draw as the CPU does, blank.
    let with_glyph = draw(&long, 1);
    let after_switch = draw(&short, 2);
    let raster_long = rasterise(&buffer, &long, 2);
    let raster_short = rasterise(&buffer, &short, 2);
    assert_ne!(
        raster_long.rgba, raster_short.rgba,
        "the glyph is what differs on the CPU"
    );
    assert_eq!(
        with_glyph, raster_long.rgba,
        "the long atlas draws the glyph"
    );
    assert_eq!(
        after_switch, raster_short.rgba,
        "the short atlas draws the cell blank"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn an_atlas_append_uploads_only_the_new_rows_of_tiles() {
    // A device of its own: the pass is driven directly so its uploads can be counted.
    let (device, queue) = pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .expect("a GPU adapter");
        adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .expect("a device")
    });
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test target"),
        size: wgpu::Extent3d {
            width: 480,
            height: 288,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut pass = rimedelve_render::UiPass::new(&device, format);
    let buffer = UiBuffer::new(80, 24);
    let mut atlas = UiAtlas::from_pack(&embedded::pack_en());
    let row_bytes = 341 * 6 * 12;
    let draw = |pass: &mut rimedelve_render::UiPass, atlas: &UiAtlas, generation: u64| {
        pass.draw(
            &device,
            &queue,
            &UiLayer {
                buffer: &buffer,
                atlas,
                atlas_generation: generation,
                pixel_scale: 1,
                origin: (0, 0),
            },
            &view,
            (480, 288),
        )
    };
    // The English pack is under 341 tiles: one row of tiles, once.
    assert!(atlas.len() < 341);
    assert_eq!(draw(&mut pass, &atlas, 1), row_bytes);
    assert_eq!(
        draw(&mut pass, &atlas, 1),
        0,
        "nothing new, nothing uploaded"
    );
    // An appended pack starts in the row where the old tiles end and runs on into the next ones:
    // only those rows are uploaded, not the whole atlas.
    let cjk = FontPack::parse(
        &std::fs::read(root().join("crates/rimedelve_ui/tests/fixtures/cjk-test.pack"))
            .expect("pack"),
    )
    .expect("parses");
    let before = atlas.len();
    atlas.append_pack(&cjk).expect("fits");
    // The rows of tiles the append touches: from the row the old last tile is in.
    let rows = (atlas.len() - 1) / 341 - before / 341 + 1;
    assert!(
        rows >= 2,
        "the append reaches a second row ({} tiles)",
        atlas.len()
    );
    assert!(
        rows * 341 * 12 < 2048 * 2048 / 6,
        "far less than the whole atlas"
    );
    assert_eq!(draw(&mut pass, &atlas, 1), rows * row_bytes);
    assert_eq!(draw(&mut pass, &atlas, 1), 0);
    // A different atlas (a new generation) is uploaded afresh, every row it uses.
    let all_rows = (atlas.len() - 1) / 341 + 1;
    assert_eq!(draw(&mut pass, &atlas, 2), all_rows * row_bytes);
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_layer_with_nothing_to_draw_draws_nothing() {
    let (_, atlas) = english();
    let empty = UiBuffer::new(0, 0);
    let layer = UiLayer {
        buffer: &empty,
        atlas: &atlas,
        atlas_generation: 1,
        pixel_scale: 0,
        origin: (0, 0),
    };
    let cells = world(10, 5);
    let mut gpu = OffscreenRenderer::new().expect("a GPU adapter");
    let (_, _, plain) = gpu
        .render_window(&cells, CELL, None, (80, 80))
        .expect("draws");
    let (_, _, with) = gpu
        .render_window(&cells, CELL, Some(&layer), (80, 80))
        .expect("draws");
    assert_eq!(plain, with);
}
