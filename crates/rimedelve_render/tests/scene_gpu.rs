//! GPU readback tests of the 3D scene: its G-buffer, its cells and its final pixels. They need a
//! real graphics adapter and check nothing by default; the README says how to switch them on.
//!
//! The tests also print what they count, in lines that start with a word such as `GLYPH-CHANGE`.

#![cfg(not(target_arch = "wasm32"))]
// Helpers in an integration-test file are not `#[test]` functions, so the test allowance in
// clippy.toml does not reach them.
#![allow(clippy::expect_used)]

use rimedelve_game::{
    GREY_BOX_LEVEL, Game, PROVING_LEVEL, SCAFFOLD_LEVEL, parse_level, parse_script, replay,
};
use rimedelve_render::passes::readback::{floats, halves, read_texture};
use rimedelve_render::passes::tier::FULL;
use rimedelve_render::passes::{SceneSession, budget};
use rimedelve_render::scene::GridCamera;
use rimedelve_render::scene::snapshot::tile_of;
use rimedelve_render::world_view::REMEMBERED;
use rimedelve_render::{CELL_SIZES, CellSize, DEFAULT_CELL_SIZE, PANEL_ROWS, luma, palette};

fn game(level: &str, script: &str) -> Game {
    let level = parse_level(level).expect("level parses");
    replay(level, &parse_script(script)).expect("replay").0
}

/// The two cell planes of the last frame: glyph, ink and background per cell, margin included.
struct Planes {
    w: usize,
    h: usize,
    fg: Vec<u8>,
    bg: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellData {
    glyph: u16,
    ink: [u8; 3],
    bg: [u8; 3],
}

impl Planes {
    fn cell(&self, c: usize, r: usize) -> CellData {
        let at = (r * self.w + c) * 4;
        CellData {
            glyph: u16::from(self.fg[at]) | (u16::from(self.bg[at + 3]) << 8),
            ink: [self.fg[at + 1], self.fg[at + 2], self.fg[at + 3]],
            bg: [self.bg[at], self.bg[at + 1], self.bg[at + 2]],
        }
    }
}

fn planes(s: &SceneSession) -> Planes {
    let t = s.renderer.targets().expect("a frame was drawn");
    let (w, h) = t.cell_fg.size;
    let read = |tex: &rimedelve_render::passes::resources::Tex| {
        read_texture(&s.ctx.device, &s.ctx.queue, &tex.texture, w, h, 4).expect("readback")
    };
    Planes {
        w: w as usize,
        h: h as usize,
        fg: read(&t.cell_fg),
        bg: read(&t.cell_bg),
    }
}

fn session(game: &Game, cols: u16, rows: u16, cell: CellSize) -> SceneSession {
    SceneSession::new(game, FULL, cols, rows, cell).expect("a scene session")
}

fn centred(s: &SceneSession, g: &Game) -> GridCamera {
    s.camera_for(g)
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_limits_report_prints_and_every_pass_fits_32_bytes() {
    let g = game(SCAFFOLD_LEVEL, "");
    let s = session(&g, 40, 20, DEFAULT_CELL_SIZE);
    for line in s.ctx.report.lines() {
        println!("LIMITS {line}");
    }
    print!("{}", budget::report());
    assert!(s.ctx.report.device_attachment_bytes >= budget::BYTES_PER_SAMPLE);
    for u in budget::table() {
        assert_eq!(budget::violation(&u), None, "{u:?}");
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_frame_draws_with_no_validation_error_and_covers_the_floor() {
    let g = game(PROVING_LEVEL, "");
    let mut s = session(&g, 80, 30, DEFAULT_CELL_SIZE);
    let cam = centred(&s, &g);
    s.draw(&g, &cam).expect("0 validation errors");
    let t = s.renderer.targets().expect("targets");
    let (w, h) = t.normal.size;
    let n = read_texture(&s.ctx.device, &s.ctx.queue, &t.normal.texture, w, h, 4).expect("normal");
    let covered = n.chunks(4).filter(|p| p[3] == 255).count();
    println!("GBUFFER covered {covered} of {} samples", n.len() / 4);
    // the view is the camera's window over a level, so most samples hit a floor or a wall
    assert!(covered * 10 > (n.len() / 4) * 7, "{covered} covered");
    // the neutral dressing uses only the first five materials of the vocabulary
    assert!(
        n.chunks(4)
            .filter(|p| p[3] == 255)
            .all(|p| (1..=5).contains(&p[2]))
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_same_frame_renders_to_identical_bytes_twice_and_on_a_fresh_device() {
    let g = game(PROVING_LEVEL, "sdd");
    let mut a = session(&g, 80, 30, DEFAULT_CELL_SIZE);
    let (_, _, first) = a.capture(&g).expect("frame");
    let (_, _, second) = a.capture(&g).expect("frame");
    let differing = first.iter().zip(&second).filter(|(x, y)| x != y).count();
    println!(
        "DETERMINISM same session: {differing} differing bytes of {}",
        first.len()
    );
    assert_eq!(differing, 0);
    let mut b = session(&g, 80, 30, DEFAULT_CELL_SIZE);
    let (_, _, third) = b.capture(&g).expect("frame");
    let differing = first.iter().zip(&third).filter(|(x, y)| x != y).count();
    println!(
        "DETERMINISM fresh device: {differing} differing bytes of {}",
        first.len()
    );
    assert_eq!(differing, 0);
}

/// Pans by one cell in each of eight directions, with the lights frozen, and counts glyph, ink and
/// background changes in cells both frames hold. Returns (direction, changed cells, compared cells,
/// cells that differ in the misaligned control) for each direction.
fn pan_changes(
    level: &str,
    script: &str,
    cell: CellSize,
    grid: (u16, u16),
) -> Vec<(&'static str, usize, usize, usize)> {
    let g = game(level, script);
    let mut s = session(&g, grid.0, grid.1, cell);
    let base = centred(&s, &g);
    // a few frames first, so that the frame the pans start from has history behind it
    for _ in 0..3 {
        s.draw(&g, &base).expect("frame");
    }
    let p0 = planes(&s);
    // The grid must hold real content, or "0 changes" would prove nothing: several distinct glyphs,
    // enough outline glyphs (| - _ ' / \) and the party's `@`.
    let glyphs: Vec<u16> = (0..p0.h)
        .flat_map(|r| (0..p0.w).map(move |c| (c, r)))
        .map(|(c, r)| p0.cell(c, r).glyph)
        .collect();
    let distinct: std::collections::BTreeSet<u16> = glyphs.iter().copied().collect();
    let outlines = glyphs
        .iter()
        .filter(|g| [124, 45, 95, 39, 47, 92].contains(*g))
        .count();
    assert!(
        distinct.len() >= 6,
        "only {} distinct glyphs: {distinct:?}",
        distinct.len()
    );
    assert!(outlines >= 20, "only {outlines} outline cells");
    assert!(
        glyphs.contains(&u16::from(b'@')),
        "the party's figure is in the grid"
    );
    let dirs: [(&str, i32, i32); 8] = [
        ("east", 1, 0),
        ("west", -1, 0),
        ("north", 0, 1),
        ("south", 0, -1),
        ("north-east", 1, 1),
        ("north-west", -1, 1),
        ("south-east", 1, -1),
        ("south-west", -1, -1),
    ];
    let mut out = Vec::new();
    for (name, dx, dy) in dirs {
        let moved = base.panned(dx, dy);
        s.draw(&g, &moved).expect("frame");
        let p1 = planes(&s);
        let (mut changed, mut compared, mut control) = (0, 0, 0);
        for r in 0..p0.h as i32 {
            for c in 0..p0.w as i32 {
                // the same absolute lattice cell in the panned grid
                let (c1, r1) = (c - dx, r + dy);
                if c1 < 0 || r1 < 0 || c1 >= p1.w as i32 || r1 >= p1.h as i32 {
                    continue;
                }
                compared += 1;
                if p0.cell(c as usize, r as usize) != p1.cell(c1 as usize, r1 as usize) {
                    changed += 1;
                }
                // control: one cell off the right alignment, which must show changes
                let c2 = c1 + 1;
                if c2 < p1.w as i32
                    && p0.cell(c as usize, r as usize) != p1.cell(c2 as usize, r1 as usize)
                {
                    control += 1;
                }
            }
        }
        out.push((name, changed, compared, control));
    }
    out
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_pan_changes_no_cell_in_eight_directions_at_four_zooms() {
    let mut total_changed = 0;
    for cell in CELL_SIZES {
        for (name, changed, compared, control) in pan_changes(PROVING_LEVEL, "sdd", cell, (150, 53))
        {
            println!(
                "GLYPH-CHANGE gpu pan {name} at {}x{}: {changed} of {compared} cells changed (misaligned control: {control})",
                cell.w, cell.h
            );
            assert!(compared > 6000, "a pan compares most of the grid");
            assert!(
                control > 100,
                "the comparison can fail: a misaligned pan changes {control} cells"
            );
            total_changed += changed;
        }
    }
    assert_eq!(total_changed, 0);
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_pan_changes_no_cell_on_the_grey_box_level() {
    let mut total = 0;
    for (name, changed, compared, control) in
        pan_changes(GREY_BOX_LEVEL, "", DEFAULT_CELL_SIZE, (150, 53))
    {
        println!(
            "GLYPH-CHANGE gpu pan {name} (grey-box): {changed} of {compared} cells changed (misaligned control: {control})"
        );
        assert!(control > 100);
        total += changed;
    }
    assert_eq!(total, 0);
}

/// The level `text` with the enemy that starts at tile `(x, y)` removed.
fn level_without(text: &str, x: u16, y: u16) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let line = lines.get_mut(usize::from(y)).expect("a row of the level");
    let mut chars: Vec<char> = line.chars().collect();
    assert!(chars[usize::from(x)].is_ascii_lowercase(), "an enemy spawn");
    chars[usize::from(x)] = '.';
    *line = chars.into_iter().collect();
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn an_enemy_in_the_dark_does_not_change_the_picture() {
    let with = game(PROVING_LEVEL, "");
    let hidden: Vec<_> = with
        .enemies()
        .into_iter()
        .filter(|e| with.sim().light(e.pos) == 0)
        .collect();
    assert!(
        !hidden.is_empty(),
        "the proving level has an enemy in the dark"
    );
    let (cols, rows) = (140, 50);
    let mut s = session(&with, cols, rows, CellSize { w: 6, h: 12 });
    let mut worlds = Vec::new();
    for script in ["", "t"] {
        let a = game(PROVING_LEVEL, script);
        // the same level with every enemy that starts in the dark removed from its spawns
        let mut starts = PROVING_LEVEL.to_string();
        for e in with
            .enemies()
            .iter()
            .filter(|e| with.sim().light(e.pos) == 0)
        {
            starts = level_without(&starts, e.pos.x, e.pos.y);
        }
        let b = replay(parse_level(&starts).expect("parses"), &parse_script(script))
            .expect("replay")
            .0;
        // neither picture may show a hidden enemy: the sim must not have walked one into the light
        let lit_a = a
            .enemies()
            .iter()
            .filter(|e| a.sim().light(e.pos) > 0)
            .count();
        let lit_b = b
            .enemies()
            .iter()
            .filter(|e| b.sim().light(e.pos) > 0)
            .count();
        if lit_a != lit_b {
            println!("HIDDEN-ENEMY script {script:?}: an enemy walked into the light; skipped");
            continue;
        }
        let cam = centred(&s, &a);
        // each picture is a first frame: the second must not blend the first's zone history
        s.renderer.reset_history();
        s.draw(&a, &cam).expect("frame");
        let pa = s.read_pixels().expect("pixels");
        s.renderer.reset_history();
        s.draw(&b, &cam).expect("frame");
        let pb = s.read_pixels().expect("pixels");
        let world_bytes =
            (u32::from(cols) * 6) as usize * ((u32::from(rows - PANEL_ROWS)) * 12) as usize * 4;
        let differing = pa[..world_bytes]
            .iter()
            .zip(&pb[..world_bytes])
            .filter(|(x, y)| x != y)
            .count();
        println!(
            "HIDDEN-ENEMY script {script:?}: {differing} differing bytes of {world_bytes} (world area; {} hidden enemies removed)",
            hidden.len()
        );
        worlds.push(differing);
    }
    assert!(!worlds.is_empty());
    assert!(worlds.iter().all(|d| *d == 0));
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn no_feedback_the_hashes_are_equal_after_600_frames() {
    let g = game(PROVING_LEVEL, "sdd");
    let before = (g.state_hash(), g.sim().hash());
    let mut s = session(&g, 60, 24, DEFAULT_CELL_SIZE);
    let cam = centred(&s, &g);
    for i in 0..600 {
        s.draw(&g, &cam.panned(i % 3 - 1, 0)).expect("frame");
        if i % 50 == 0 {
            s.ctx
                .device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
        }
    }
    let after = (g.state_hash(), g.sim().hash());
    println!(
        "NO-FEEDBACK state {:016x} sim {:016x} before; {:016x} {:016x} after 600 frames",
        before.0, before.1, after.0, after.1
    );
    assert_eq!(before, after);
}

// ---- the rules gate on the GPU planes -----------------------------------------------------

fn oct_decode(e: [f32; 2]) -> [f32; 3] {
    let f = [e[0] * 2.0 - 1.0, e[1] * 2.0 - 1.0];
    let mut n = [f[0], f[1], 1.0 - f[0].abs() - f[1].abs()];
    let t = (-n[2]).max(0.0);
    n[0] += if n[0] >= 0.0 { -t } else { t };
    n[1] += if n[1] >= 0.0 { -t } else { t };
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    [n[0] / len, n[1] / len, n[2] / len]
}

/// What `cells_with_tiles` read of one cell that has a reference surface.
struct Referenced {
    /// The tile the reference surface belongs to (the lighting pass's own rule).
    tile: (i32, i32),
    /// The reference sample's material id.
    material: u8,
    cell: CellData,
}

/// The cells that have a reference surface, and in a second list the cells that have none.
fn cells_with_tiles(s: &SceneSession) -> (Vec<Referenced>, Vec<CellData>) {
    let t = s.renderer.targets().expect("targets");
    let p = planes(s);
    let (cw, ch) = t.pos.size;
    let pos = floats(
        &read_texture(&s.ctx.device, &s.ctx.queue, &t.pos.texture, cw, ch, 16).expect("pos"),
    );
    let (gw, gh) = t.normal.size;
    let normals =
        read_texture(&s.ctx.device, &s.ctx.queue, &t.normal.texture, gw, gh, 4).expect("normal");
    let (ssx, _ssy) = FULL.samples;
    let mut out = Vec::new();
    let mut empty = Vec::new();
    for r in 0..p.h {
        for c in 0..p.w {
            let at = (r * p.w + c) * 4;
            let flags = pos[at + 3];
            if flags < 0.5 {
                empty.push(p.cell(c, r));
                continue;
            }
            let packed = (flags + 0.5) as u32 - 1;
            let ref_i = packed & 127;
            let (sx, sy) = (
                c as u32 * ssx + ref_i % ssx,
                r as u32 * FULL.samples.1 + ref_i / ssx,
            );
            let n4 = &normals[((sy * gw + sx) * 4) as usize..][..4];
            let n = oct_decode([f32::from(n4[0]) / 255.0, f32::from(n4[1]) / 255.0]);
            let (px, pz) = (pos[at] - n[0] * 0.01, pos[at + 2] - n[2] * 0.01);
            out.push(Referenced {
                tile: tile_of(px, pz),
                material: n4[2],
                cell: p.cell(c, r),
            });
        }
    }
    (out, empty)
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_rules_gate_unseen_is_blank_remembered_is_dim_and_live_is_brighter() {
    // walk so that the torch pool has left tiles it lit before: remembered tiles exist
    let g = game(PROVING_LEVEL, "sddddsd");
    let mut s = session(&g, 120, 44, CellSize { w: 6, h: 12 });
    let cam = centred(&s, &g);
    s.draw(&g, &cam).expect("frame");
    let (cells, empty) = cells_with_tiles(&s);
    let dims = g.level().dims;
    let z = g.party().0.z;
    let (mut remembered, mut live) = (0, 0);
    // Geometry on a tile the player has not seen is discarded by the G-buffer pass, so no cell
    // has a reference surface on one; the cells that have no surface at all (unseen tiles and
    // outside the level) are the blank cell on the palette background.
    let unseen = empty.len();
    let mut dimmest_live = 255_u8;
    let mut bad = Vec::new();
    for cell in &empty {
        if (cell.glyph, cell.ink, cell.bg) != (32, palette::INK, palette::BACKGROUND) {
            bad.push(format!("an empty cell shows {cell:?}"));
        }
    }
    for Referenced {
        tile: (tx, ty),
        material,
        cell,
    } in &cells
    {
        if *tx < 0 || *ty < 0 || *tx >= i32::from(dims.w) || *ty >= i32::from(dims.h) {
            bad.push(format!("a surface outside the level at ({tx},{ty})"));
            continue;
        }
        let pos = rimedelve_game::Pos {
            x: *tx as u16,
            y: *ty as u16,
            z,
        };
        let (seen, light) = (g.seen(pos), g.sim().light(pos));
        if !seen {
            // no surface of an unseen tile reaches a cell
            bad.push(format!("unseen tile ({tx},{ty}) has a reference surface"));
        } else if light == 0 {
            remembered += 1;
            // every seen tile with no sim light uses REMEMBERED and the background ...
            if (cell.ink, cell.bg) != (REMEMBERED, palette::BACKGROUND) {
                bad.push(format!("remembered tile ({tx},{ty}) shows {cell:?}"));
            }
            // ... and carries no figure (the party's and the enemies' boxes are materials 4, 5)
            if [
                rimedelve_render::scene::materials::PARTY,
                rimedelve_render::scene::materials::ENEMY,
            ]
            .contains(material)
            {
                bad.push(format!("remembered tile ({tx},{ty}) shows a figure"));
            }
        } else {
            live += 1;
            dimmest_live = dimmest_live.min(luma(cell.ink));
            // a live tile never reads as the remembered layer
            if cell.ink == REMEMBERED {
                bad.push(format!("live tile ({tx},{ty}) shows the remembered ink"));
            }
        }
    }
    println!(
        "RULES-GATE cells: {unseen} unseen, {remembered} remembered, {live} live; bad {}; REMEMBERED luma {} dimmest live ink luma {dimmest_live}",
        bad.len(),
        luma(REMEMBERED)
    );
    assert!(bad.is_empty(), "{:?}", &bad[..bad.len().min(5)]);
    assert!(
        unseen > 0 && remembered > 0 && live > 0,
        "the scene shows all three states"
    );
    // the remembered ink stays darker than the dimmest live ink
    assert!(
        luma(REMEMBERED) < dimmest_live,
        "{} vs {dimmest_live}",
        luma(REMEMBERED)
    );
}

// ---- colour: tone mapped once, bytes written straight through ------------------------------

/// The decide shader's `tone`, on the CPU (the same constants and order).
fn tone(c0: [f32; 3]) -> [f32; 3] {
    let lw = [0.2126, 0.7152, 0.0722];
    let dot = |a: [f32; 3]| a[0] * lw[0] + a[1] * lw[1] + a[2] * lw[2];
    let c = c0.map(|v| v * 0.72);
    let l = dot(c);
    let lt = l * (1.0 + l / 4.0) / (1.0 + l);
    let k = lt / l.max(1e-5);
    let mut x = c.map(|v| v * k);
    let m = 1.0_f32.max(x[0].max(x[1].max(x[2])));
    x = x.map(|v| v / m);
    x = x.map(|v| lt + (v - lt) * 1.12);
    let s = {
        let t = ((l - 1.4) / (4.0 - 1.4)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t) * 0.5
    };
    let warm = [1.0, 0.96, 0.86];
    x = [0, 1, 2].map(|i| x[i] + (warm[i] - x[i]) * s);
    x = x.map(|v| v.clamp(0.0, 1.0));
    let mut gx = x.map(|v| v.powf(1.0 / 2.2));
    let lg = dot(gx);
    let l2 = (0.32 + (lg - 0.32) * 1.35).clamp(0.0, 1.0);
    let k2 = l2 / lg.max(1e-3);
    gx = gx.map(|v| v * k2);
    gx.map(|v| v.min(1.0))
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn colour_is_tone_mapped_once_and_written_straight_to_a_non_srgb_target() {
    // light levels 0 to 6 and tile tints make a brightness gradient across the floor
    let g = game(PROVING_LEVEL, "sdd");
    let cell = CellSize { w: 6, h: 12 };
    let mut s = session(&g, 100, 40, cell);
    s.text_strength = 0.0; // ink equals background, so one colour per cell
    let cam = centred(&s, &g);
    s.draw(&g, &cam).expect("frame");
    let t = s.renderer.targets().expect("targets");
    let p = planes(&s);
    let (gw, gh) = t.lit.size;
    let lit =
        halves(&read_texture(&s.ctx.device, &s.ctx.queue, &t.lit.texture, gw, gh, 8).expect("lit"));
    let (cw, ch) = t.pos.size;
    let pos = floats(
        &read_texture(&s.ctx.device, &s.ctx.queue, &t.pos.texture, cw, ch, 16).expect("pos"),
    );
    let pixels = s.read_pixels().expect("pixels");
    let (pw, _) = s.size();
    let ssx = FULL.samples.0;
    let (mut checked, mut worst, mut max_pixel_step) = (0_u32, 0_i32, 0_i32);
    let mut distinct = std::collections::BTreeSet::new();
    for r in 0..p.h {
        for c in 0..p.w {
            let at = (r * p.w + c) * 4;
            if pos[at + 3] < 0.5 {
                continue;
            }
            let packed = (pos[at + 3] + 0.5) as u32 - 1;
            let ref_i = packed & 127;
            let (sx, sy) = (
                c as u32 * ssx + ref_i % ssx,
                r as u32 * FULL.samples.1 + ref_i / ssx,
            );
            let l = &lit[((sy * gw + sx) * 4) as usize..][..4];
            if l[3] < 0.5 {
                continue; // the remembered layer and unseen cells carry fixed colours
            }
            let want = tone([l[0], l[1], l[2]]).map(|v| (v * 255.0 + 0.5) as i32);
            let got = p.cell(c, r);
            assert_eq!(got.ink, got.bg, "text strength 0 gives one colour");
            for (w, g) in want.iter().zip(got.ink) {
                worst = worst.max((w - i32::from(g)).abs());
            }
            distinct.insert(got.ink);
            checked += 1;
            // the final pixels of the cell are those bytes exactly: nothing re-encodes them
            // (visible cells only: the grid has a one-cell margin)
            if (1..p.w - 1).contains(&c) && (1..p.h - 1).contains(&r) {
                let (px, py) = ((c - 1) as u32 * cell.w, (r - 1) as u32 * cell.h);
                for (dx, dy) in [(0, 0), (cell.w - 1, cell.h - 1), (cell.w / 2, cell.h / 2)] {
                    let o = (((py + dy) * pw + px + dx) * 4) as usize;
                    for k in 0..3 {
                        max_pixel_step = max_pixel_step
                            .max((i32::from(pixels[o + k]) - i32::from(got.ink[k])).abs());
                    }
                }
            }
        }
    }
    println!(
        "GRADIENT {checked} live cells, {} distinct colours; worst tone error {worst} steps; worst final-pixel error {max_pixel_step} steps",
        distinct.len()
    );
    assert!(checked > 500 && distinct.len() > 5, "a gradient to check");
    assert!(
        worst <= 1,
        "decide crushed or shifted a colour by {worst} steps"
    );
    assert_eq!(
        max_pixel_step, 0,
        "the final draw changed bytes: double encoding"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn control_a_lit_enemy_does_change_the_picture() {
    // the tests of hidden enemies prove something only if the picture can show an enemy at all
    let with = game(PROVING_LEVEL, "sdd");
    let lit: Vec<_> = with
        .enemies()
        .into_iter()
        .filter(|e| with.sim().light(e.pos) > 0)
        .collect();
    assert!(!lit.is_empty(), "an enemy is in the light after the walk");
    let mut bare = PROVING_LEVEL.to_string();
    for (pos, _) in &with.level().spawns {
        bare = level_without(&bare, pos.x, pos.y);
    }
    let without = replay(parse_level(&bare).expect("parses"), &parse_script("sdd"))
        .expect("replay")
        .0;
    let (cols, rows) = (140, 50);
    let mut s = session(&with, cols, rows, CellSize { w: 6, h: 12 });
    let cam = centred(&s, &with);
    s.draw(&with, &cam).expect("frame");
    let a = s.read_pixels().expect("pixels");
    s.draw(&without, &cam).expect("frame");
    let b = s.read_pixels().expect("pixels");
    let world = (u32::from(cols) * 6) as usize * (u32::from(rows - PANEL_ROWS) * 12) as usize * 4;
    let differing = a[..world]
        .iter()
        .zip(&b[..world])
        .filter(|(x, y)| x != y)
        .count();
    println!("HIDDEN-ENEMY control: {differing} differing bytes with a lit enemy removed");
    assert!(differing > 1000);
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_bgra_canvas_format_draws_and_an_srgb_target_is_refused() {
    use rimedelve_render::passes::resources::make_tex;
    use rimedelve_render::passes::{GpuContext, SceneError, SceneRenderer, SceneView};
    let g = game(PROVING_LEVEL, "sdd");
    let ctx = GpuContext::new_blocking().expect("a device");
    // A browser canvas usually prefers Bgra8Unorm. The G-buffer's own Rgba8Unorm target must
    // not follow the output format.
    let mut r = SceneRenderer::new(
        &ctx.device,
        &ctx.queue,
        FULL,
        wgpu::TextureFormat::Bgra8Unorm,
    )
    .expect("a renderer for a bgra target");
    let (cols, rows) = (60_u16, 24_u16);
    let cell = DEFAULT_CELL_SIZE;
    let target = make_tex(
        &ctx.device,
        "bgra target",
        (u32::from(cols) * cell.w, u32::from(rows) * cell.h),
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let view = SceneView::new(&g);
    let cam = view.camera_for(&g, cell, cols, rows).expect("a camera");
    let scope = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
    view.render(&mut r, &ctx.device, &ctx.queue, &g, &cam, &target.view)
        .expect("draws");
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{error:?}");
    let srgb = SceneRenderer::new(
        &ctx.device,
        &ctx.queue,
        FULL,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    );
    assert!(matches!(srgb, Err(SceneError::SrgbTarget)));
}

// ---- unseen geometry never reaches the picture, and a remembered tile never shows a figure ----

/// The world-area bytes of the session's target (the panel rows are the CPU view's).
fn world_bytes(s: &SceneSession) -> usize {
    let (w, _) = s.size();
    w as usize * 4 * ((s.grid.1 - PANEL_ROWS) as usize * s.cell.h as usize)
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn unseen_geometry_cannot_change_what_is_visible() {
    use rimedelve_render::scene::geometry::Inst;
    use rimedelve_render::scene::materials::WALL;
    use rimedelve_render::scene::snapshot::tile_centre;
    use rimedelve_render::scene::{Dressing, FrameSnapshot};
    let g = game(PROVING_LEVEL, "sdd");
    let snap = FrameSnapshot::build(&g, &Dressing::from_game(&g));
    let (w, h) = snap.dims;
    let (party, _) = g.party();
    let seen =
        |x: u16, y: u16| snap.tiles[usize::from(y) * usize::from(w) + usize::from(x)][1] == 1;
    // Tiles near the party with a seen, open tile directly north of them: on screen a tall box
    // there stands in front of what is visible. On an unseen tile (all of them are tried) the box
    // must change nothing; on the nearest seen one it must show.
    let z = party.z;
    let open_north = |x: u16, y: u16| !g.sim().is_solid(rimedelve_game::Pos { x, y: y - 1, z });
    let dist = |x: u16, y: u16| x.abs_diff(party.x) + y.abs_diff(party.y);
    let mut unseen_spots: Vec<(u16, u16)> = Vec::new();
    let mut seen_spot: Option<(u16, u16)> = None;
    for y in 1..h {
        for x in 0..w {
            if dist(x, y) > 8
                || (x, y) == (party.x, party.y)
                || !seen(x, y - 1)
                || !open_north(x, y)
            {
                continue;
            }
            if !seen(x, y) {
                unseen_spots.push((x, y));
            } else if seen_spot.is_none_or(|(sx, sy)| dist(x, y) < dist(sx, sy)) {
                seen_spot = Some((x, y));
            }
        }
    }
    assert!(
        !unseen_spots.is_empty(),
        "an unseen tile south of a seen one"
    );
    let (sx, sy) = seen_spot.expect("a seen tile south of a seen one");
    let mut s = session(&g, 140, 50, CellSize { w: 6, h: 12 });
    let cam = centred(&s, &g);
    let box_at = |x: u16, y: u16| {
        move |snap: &mut FrameSnapshot| {
            snap.instances.push(Inst::boxed(
                WALL,
                128,
                tile_centre(x, y, 4.0),
                [1.0, 8.0, 1.0],
            ));
        }
    };
    // a few frames first, so that every frame compared has history behind it
    for _ in 0..3 {
        s.draw(&g, &cam).expect("frame");
    }
    let base = s.read_pixels().expect("pixels");
    let n = world_bytes(&s);
    let diff = |a: &[u8], b: &[u8]| a[..n].iter().zip(&b[..n]).filter(|(x, y)| x != y).count();
    // a tall box on every unseen tile that stands south of a seen one, one at a time
    let mut total = 0;
    for &(ux, uy) in &unseen_spots {
        s.draw_edited(&g, &cam, &box_at(ux, uy)).expect("frame");
        let d = diff(&base, &s.read_pixels().expect("pixels"));
        println!("UNSEEN-GEOMETRY tall box on unseen tile ({ux},{uy}): {d} differing world bytes");
        total += d;
    }
    s.draw_edited(&g, &cam, &box_at(sx, sy)).expect("frame");
    let control = diff(&base, &s.read_pixels().expect("pixels"));
    println!(
        "UNSEEN-GEOMETRY {} boxes on unseen tiles: {total} differing bytes in all; control, a box on seen tile ({sx},{sy}): {control}",
        unseen_spots.len()
    );
    assert_eq!(total, 0, "unseen geometry changed the picture");
    assert!(
        control > 100,
        "the comparison can fail: a box on a seen tile shows"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_dark_enemy_on_a_remembered_tile_is_not_drawn() {
    // Wait four turns, step east twice and west once: a tile that was lit goes dark again with an
    // enemy still standing on it (seen, sim light 0).
    let script = "....dda";
    let with = game(PROVING_LEVEL, script);
    let z = with.party().0.z;
    let dark_seen: Vec<_> = with
        .enemies()
        .into_iter()
        .filter(|e| {
            let p = rimedelve_game::Pos {
                x: e.pos.x,
                y: e.pos.y,
                z,
            };
            with.seen(p) && with.sim().light(p) == 0
        })
        .collect();
    assert!(
        !dark_seen.is_empty(),
        "an enemy stands on a remembered, dark tile"
    );
    let mut text = PROVING_LEVEL.to_string();
    for e in &dark_seen {
        let (pos, _) = with.level().spawns[usize::from(e.id)];
        text = level_without(&text, pos.x, pos.y);
    }
    let without = replay(parse_level(&text).expect("parses"), &parse_script(script))
        .expect("replay")
        .0;
    assert_eq!(
        with.party().0,
        without.party().0,
        "removing the enemy left the walk alone"
    );
    let lit = |g: &Game| {
        g.enemies()
            .iter()
            .filter(|e| g.sim().light(e.pos) > 0)
            .count()
    };
    assert_eq!(lit(&with), lit(&without), "no other lit enemy differs");
    let (cols, rows) = (140, 50);
    let mut s = session(&with, cols, rows, CellSize { w: 6, h: 12 });
    let cam = centred(&s, &with);
    // each picture is a first frame: the second must not blend the first's zone history
    s.renderer.reset_history();
    s.draw(&with, &cam).expect("frame");
    let a = s.read_pixels().expect("pixels");
    s.renderer.reset_history();
    s.draw(&without, &cam).expect("frame");
    let b = s.read_pixels().expect("pixels");
    let n = world_bytes(&s);
    let differing = a[..n].iter().zip(&b[..n]).filter(|(x, y)| x != y).count();
    println!(
        "HIDDEN-ENEMY remembered tile: {differing} differing world bytes with {} remembered-dark enemies removed",
        dark_seen.len()
    );
    assert_eq!(differing, 0);
}

// ---- the residual, a resize and a frame the device cannot hold ----------------------------

/// One frame of `g` on `r` into a fresh target of `cols x rows` cells, as bytes. Any wgpu
/// validation error fails the draw.
fn frame_bytes(
    ctx: &rimedelve_render::passes::GpuContext,
    r: &mut rimedelve_render::passes::SceneRenderer,
    g: &Game,
    cell: CellSize,
    cols: u16,
    rows: u16,
) -> Result<Vec<u8>, String> {
    use rimedelve_render::passes::SceneView;
    use rimedelve_render::passes::resources::make_tex;
    let view = SceneView::new(g);
    let cam = view
        .camera_for(g, cell, cols, rows)
        .ok_or("no camera for this size")?;
    let target = make_tex(
        &ctx.device,
        "probe target",
        (u32::from(cols) * cell.w, u32::from(rows) * cell.h),
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let scope = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let drawn = view.render(r, &ctx.device, &ctx.queue, g, &cam, &target.view);
    let captured = pollster::block_on(scope.pop());
    drawn.map_err(|e| e.to_string())?;
    if let Some(e) = captured {
        return Err(format!("validation error: {e}"));
    }
    read_texture(
        &ctx.device,
        &ctx.queue,
        &target.texture,
        target.size.0,
        target.size.1,
        4,
    )
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_residual_shifts_the_grid_left_and_up_by_those_pixels() {
    let g = game(PROVING_LEVEL, "sdd");
    let cell = CellSize { w: 8, h: 16 };
    let mut s = session(&g, 70, 30, cell);
    let cam = centred(&s, &g);
    s.draw(&g, &cam).expect("frame");
    let zero = s.read_pixels().expect("pixels");
    let mut shifted = cam;
    shifted.residual = (3, 5);
    s.draw(&g, &shifted).expect("frame");
    let moved = s.read_pixels().expect("pixels");
    let (w, _) = s.size();
    let (w, world_h) = (
        w as usize,
        (s.grid.1 - PANEL_ROWS) as usize * cell.h as usize,
    );
    let (mut compared, mut differing) = (0, 0);
    for y in 0..world_h - 5 {
        for x in 0..w - 3 {
            // a pixel of the shifted frame is the zero-residual frame's pixel 3 right, 5 down
            let (a, b) = ((y * w + x) * 4, ((y + 5) * w + x + 3) * 4);
            compared += 1;
            if moved[a..a + 4] != zero[b..b + 4] {
                differing += 1;
            }
        }
    }
    // control: the opposite sign must not match
    let mut wrong = 0;
    for y in 5..world_h {
        for x in 3..w {
            let (a, b) = ((y * w + x) * 4, ((y - 5) * w + x - 3) * 4);
            if moved[a..a + 4] != zero[b..b + 4] {
                wrong += 1;
            }
        }
    }
    println!(
        "RESIDUAL (3,5): {differing} of {compared} pixels differ from the shifted zero frame; opposite sign: {wrong}"
    );
    assert_eq!(differing, 0);
    assert!(
        wrong > 1000,
        "the check can fail: the opposite sign differs"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_failed_resize_leaves_the_renderer_whole_and_the_next_draw_is_right() {
    use rimedelve_render::passes::resources::make_tex;
    use rimedelve_render::passes::{GpuContext, SceneRenderer, SceneView};
    let g = game(PROVING_LEVEL, "sdd");
    let ctx = GpuContext::new_blocking().expect("a device");
    let mut r = SceneRenderer::new(
        &ctx.device,
        &ctx.queue,
        FULL,
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .expect("renderer");
    let cell = CellSize { w: 8, h: 16 };
    frame_bytes(&ctx, &mut r, &g, cell, 60, 24).expect("first frame");
    // a new grid size with a cell size no atlas can be made for: the draw fails, and the renderer
    // must not keep targets of the new size without an atlas to match
    let view = SceneView::new(&g);
    let bad_cell = CellSize { w: 300, h: 16 };
    let bad_cam = view.camera_for(&g, bad_cell, 70, 26).expect("a camera");
    let small = make_tex(
        &ctx.device,
        "unused",
        (16, 16),
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let failed = view.render(&mut r, &ctx.device, &ctx.queue, &g, &bad_cam, &small.view);
    assert!(failed.is_err(), "no atlas for a 300 pixel cell");
    // the same new grid size with the old, valid cell size
    let after =
        frame_bytes(&ctx, &mut r, &g, cell, 70, 26).expect("a valid draw after a failed one");
    let mut fresh = SceneRenderer::new(
        &ctx.device,
        &ctx.queue,
        FULL,
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .expect("renderer");
    let want = frame_bytes(&ctx, &mut fresh, &g, cell, 70, 26).expect("fresh frame");
    println!(
        "RESIZE failed then valid: {} differing bytes of {}",
        after.iter().zip(&want).filter(|(a, b)| a != b).count(),
        want.len()
    );
    assert!(
        after == want,
        "the draw after a failed resize differs from a fresh renderer's"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn one_renderer_through_several_zooms_and_sizes_equals_fresh_renderers() {
    use rimedelve_render::passes::{GpuContext, SceneRenderer};
    let g = game(PROVING_LEVEL, "sdd");
    let ctx = GpuContext::new_blocking().expect("a device");
    let mut reused = SceneRenderer::new(
        &ctx.device,
        &ctx.queue,
        FULL,
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .expect("renderer");
    let steps = [
        (CellSize { w: 8, h: 16 }, 60_u16, 24_u16),
        (CellSize { w: 12, h: 24 }, 40, 20),
        (CellSize { w: 6, h: 12 }, 80, 30),
        (CellSize { w: 16, h: 32 }, 30, 16),
        (CellSize { w: 8, h: 16 }, 90, 34),
        (CellSize { w: 8, h: 16 }, 60, 24),
    ];
    for (cell, cols, rows) in steps {
        let got = frame_bytes(&ctx, &mut reused, &g, cell, cols, rows).expect("reused frame");
        let mut fresh = SceneRenderer::new(
            &ctx.device,
            &ctx.queue,
            FULL,
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("renderer");
        let want = frame_bytes(&ctx, &mut fresh, &g, cell, cols, rows).expect("fresh frame");
        let differing = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        println!(
            "RESIZE {}x{} cells of {}x{}: {differing} differing bytes against a fresh renderer",
            cols, rows, cell.w, cell.h
        );
        assert!(got == want, "{cols}x{rows} at {}x{}", cell.w, cell.h);
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_frame_too_large_for_the_device_is_refused_before_anything_is_allocated() {
    use rimedelve_render::passes::{GpuContext, SceneError, SceneRenderer};
    let g = game(PROVING_LEVEL, "");
    let ctx = GpuContext::new_blocking().expect("a device");
    let mut r = SceneRenderer::new(
        &ctx.device,
        &ctx.queue,
        FULL,
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .expect("renderer");
    // 4000 columns at 6 samples a cell is a 24,000 sample wide G-buffer: over the 8,192 limit,
    // though a texture with one texel for each of the 4000 x 40 cells would fit
    let view = rimedelve_render::passes::SceneView::new(&g);
    let cam = view
        .camera_for(&g, CellSize { w: 6, h: 12 }, 4000, 40)
        .expect("a camera");
    let snap = rimedelve_render::scene::FrameSnapshot::build(
        &g,
        &rimedelve_render::scene::Dressing::from_game(&g),
    );
    assert_eq!(
        r.check_size(&ctx.device, &cam, snap.dims),
        Err(SceneError::TooLarge)
    );
    let target = rimedelve_render::passes::resources::make_tex(
        &ctx.device,
        "unused",
        (16, 16),
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let drawn = view.render(&mut r, &ctx.device, &ctx.queue, &g, &cam, &target.view);
    assert!(matches!(drawn, Err(SceneError::TooLarge)));
    assert!(
        r.targets().is_none(),
        "nothing was allocated for the refused frame"
    );
    // and a normal size passes the check
    let ok = view
        .camera_for(&g, CellSize { w: 8, h: 16 }, 100, 40)
        .expect("a camera");
    assert_eq!(r.check_size(&ctx.device, &ok, snap.dims), Ok(()));
}
