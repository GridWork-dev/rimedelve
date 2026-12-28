//! GPU readback tests of light and shadows. They need a real graphics adapter and check
//! nothing by default; the README says how to switch them on.
//!
//! The scenes are real games, most of them on two levels of `assets/levels`: `proving.txt` and
//! `courtyard.txt`. The rules themselves light the courtyard's open sky and its fires, so no test
//! needs a stand-in for them. A test that must look at one light alone edits the light list of the
//! frame (`SceneSession::draw_full`); it never touches the game.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used)]

use rimedelve_game::fixtures::{TWOFLOOR, ruin_of};
use rimedelve_game::{Game, PROVING_LEVEL, Pos, parse_level, parse_script, replay};
use rimedelve_render::passes::SceneSession;
use rimedelve_render::passes::readback::{floats, halves, read_layer, read_texture};
use rimedelve_render::passes::shadow::{self, ShadowTier};
use rimedelve_render::passes::tier::FULL;
use rimedelve_render::scene::camera::sample_world;
use rimedelve_render::scene::geometry::Inst;
use rimedelve_render::scene::materials::{ENEMY, WALL};
use rimedelve_render::scene::math::{V3, norm, transform_point};
use rimedelve_render::scene::snapshot::{tile_centre, tile_of};
use rimedelve_render::scene::{Dressing, FrameSnapshot, GridCamera, LightFeed};
use rimedelve_render::world_view::REMEMBERED;
use rimedelve_render::{CellSize, PANEL_ROWS, luma, palette};

const COURTYARD: &str = include_str!("../../../assets/levels/courtyard.txt");
const CELL: CellSize = CellSize { w: 8, h: 16 };

fn game(level: &str, script: &str) -> Game {
    let level = parse_level(level).expect("level parses");
    replay(level, &parse_script(script)).expect("replay").0
}

/// A session, a game and a camera on a focus (the party unless given).
struct Rig {
    s: SceneSession,
    g: Game,
    cam: GridCamera,
}

fn rig(level: &str, script: &str, grid: (u16, u16), cell: CellSize, focus: Option<V3>) -> Rig {
    let g = game(level, script);
    let s = SceneSession::new(&g, FULL, grid.0, grid.1, cell).expect("a scene session");
    let cam = match focus {
        Some(f) => GridCamera::centred_on(cell, grid.0, grid.1 - PANEL_ROWS, f),
        None => s.camera_for(&g),
    };
    Rig { s, g, cam }
}

type Edit<'a> = &'a dyn Fn(&mut FrameSnapshot);
type Lights<'a> = &'a dyn Fn(&mut LightFeed);

impl Rig {
    fn frames(&mut self, n: usize, edit: Edit<'_>, lights: Lights<'_>) {
        for _ in 0..n {
            self.s
                .draw_full(&self.g, &self.cam, edit, lights)
                .expect("a frame");
        }
    }

    fn cells(&self) -> (usize, usize, Vec<u8>, Vec<u8>) {
        let t = self.s.renderer.targets().expect("a frame was drawn");
        let (w, h) = t.cell_fg.size;
        let read = |tex: &rimedelve_render::passes::resources::Tex| {
            read_texture(&self.s.ctx.device, &self.s.ctx.queue, &tex.texture, w, h, 4)
                .expect("readback")
        };
        (w as usize, h as usize, read(&t.cell_fg), read(&t.cell_bg))
    }

    fn gbuffer(&self) -> Gb {
        let t = self.s.renderer.targets().expect("a frame was drawn");
        let (w, h) = t.lit.size;
        let read = |tex: &rimedelve_render::passes::resources::Tex, bpp| {
            read_texture(
                &self.s.ctx.device,
                &self.s.ctx.queue,
                &tex.texture,
                w,
                h,
                bpp,
            )
            .expect("readback")
        };
        Gb {
            w: w as usize,
            h: h as usize,
            lit: halves(&read(&t.lit, 8)),
            exact: floats(&read(&t.exact, 4)),
            normal: read(&t.normal, 4),
        }
    }

    /// The radiance and rules-gate alpha the lighting pass wrote at the sample that shows the
    /// ground point `p`; the sample's own position must be within 6 cm of `p`.
    fn lit_at(&self, p: V3) -> [f32; 4] {
        let gb = self.gbuffer();
        let ndc = transform_point(&self.cam.view_proj(), p);
        let px = ((ndc[0] * 0.5 + 0.5) * gb.w as f32).floor().max(0.0) as usize;
        let py = ((0.5 - ndc[1] * 0.5) * gb.h as f32).floor().max(0.0) as usize;
        let i = py.min(gb.h - 1) * gb.w + px.min(gb.w - 1);
        let hit = sample_world(&self.cam, FULL.samples, (px as u32, py as u32), gb.exact[i]);
        let off =
            ((hit[0] - p[0]).powi(2) + (hit[1] - p[1]).powi(2) + (hit[2] - p[2]).powi(2)).sqrt();
        assert!(
            off < 0.06,
            "the sample at {p:?} shows {hit:?}, {off} m away"
        );
        [
            gb.lit[i * 4],
            gb.lit[i * 4 + 1],
            gb.lit[i * 4 + 2],
            gb.lit[i * 4 + 3],
        ]
    }
}

struct Gb {
    w: usize,
    h: usize,
    lit: Vec<f32>,
    exact: Vec<f32>,
    normal: Vec<u8>,
}

fn sum(c: [f32; 4]) -> f32 {
    c[0] + c[1] + c[2]
}

fn oct_decode(e: [f32; 2]) -> [f32; 3] {
    let f = [e[0] * 2.0 - 1.0, e[1] * 2.0 - 1.0];
    let mut n = [f[0], f[1], 1.0 - f[0].abs() - f[1].abs()];
    let t = (-n[2]).max(0.0);
    n[0] += if n[0] >= 0.0 { -t } else { t };
    n[1] += if n[1] >= 0.0 { -t } else { t };
    norm(n)
}

/// No torch, no moon, no sky: only the fires stay in the list.
fn only_fires(feed: &mut LightFeed) {
    feed.torch = None;
    feed.sky.moon_colour = [0.0; 3];
    feed.sky.ambient = [0.0; 3];
}

fn only_torch(feed: &mut LightFeed) {
    feed.fires.clear();
    feed.sky.moon_colour = [0.0; 3];
    feed.sky.ambient = [0.0; 3];
}

/// The sum of the lighting pass's live floor (`LIVE_FLOOR` in `light.wgsl`): a live sample in
/// the deepest shadow reads this and no less.
const FLOOR_SUM: f32 = 0.040 + 0.046 + 0.062;

fn none(_: &mut FrameSnapshot) {}
fn same(_: &mut LightFeed) {}

fn box_on(x: u16, y: u16, height: f32) -> impl Fn(&mut FrameSnapshot) {
    move |snap: &mut FrameSnapshot| {
        snap.instances.push(Inst::boxed(
            WALL,
            128,
            tile_centre(x, y, height / 2.0),
            [1.0, height, 1.0],
        ));
    }
}

fn cell_diff(
    a: &(usize, usize, Vec<u8>, Vec<u8>),
    b: &(usize, usize, Vec<u8>, Vec<u8>),
) -> (usize, usize) {
    // (cells differing at all, cells whose ink or background is more than 2 steps off)
    let mut any = 0;
    let mut far = 0;
    for i in 0..a.0 * a.1 {
        let at = i * 4;
        let (fa, fb) = (&a.2[at..at + 4], &b.2[at..at + 4]);
        let (ba, bb) = (&a.3[at..at + 4], &b.3[at..at + 4]);
        if fa != fb || ba != bb {
            any += 1;
            let worst = fa[1..4]
                .iter()
                .zip(&fb[1..4])
                .chain(ba[..3].iter().zip(&bb[..3]))
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap_or(0);
            if worst > 2 {
                far += 1;
            }
        }
    }
    (any, far)
}

// ---- the rules gate with real lights -----------------------------------------------------------

/// Checks the rules gate on every covered sample of the frame: what the rules say of a tile (never
/// seen, remembered, lit now) decides what the lighting pass may write for it. Returns `(unseen,
/// remembered, live)` sample counts, and fails on any sample that breaks the gate.
fn gate_on_the_lit_plane(r: &Rig) -> (usize, usize, usize) {
    let gb = r.gbuffer();
    let z = r.g.party().0.z;
    let dims = r.g.level().dims;
    let (mut unseen, mut remembered, mut live) = (0, 0, 0);
    let mut bad = Vec::new();
    for py in 0..gb.h {
        for px in 0..gb.w {
            let i = py * gb.w + px;
            let rgba = &gb.lit[i * 4..i * 4 + 4];
            let n4 = &gb.normal[i * 4..i * 4 + 4];
            if n4[3] < 128 {
                // no surface: nothing was lit
                if rgba.iter().any(|c| *c != 0.0) {
                    bad.push(format!(
                        "sample ({px},{py}) has no surface but light {rgba:?}"
                    ));
                }
                continue;
            }
            let n = oct_decode([f32::from(n4[0]) / 255.0, f32::from(n4[1]) / 255.0]);
            let p = sample_world(&r.cam, FULL.samples, (px as u32, py as u32), gb.exact[i]);
            let (tx, ty) = tile_of(p[0] - n[0] * 0.01, p[2] - n[2] * 0.01);
            if tx < 0 || ty < 0 || tx >= i32::from(dims.w) || ty >= i32::from(dims.h) {
                bad.push(format!("a surface outside the level at ({tx},{ty})"));
                continue;
            }
            let pos = Pos {
                x: tx as u16,
                y: ty as u16,
                z,
            };
            let (seen, light) = (r.g.seen(pos), r.g.sim().light(pos));
            if !seen {
                // the G-buffer discards unseen geometry, so no sample may be covered here
                unseen += 1;
                bad.push(format!("unseen tile ({tx},{ty}) has a covered sample"));
            } else if light == 0 {
                // a seen tile with no sim light is the remembered layer and takes no live light
                remembered += 1;
                if rgba[..3].iter().any(|c| *c != 0.0) || (rgba[3] - 0.25).abs() > 1e-3 {
                    bad.push(format!("dark tile ({tx},{ty}) is lit: {rgba:?}"));
                }
            } else {
                live += 1;
                if (rgba[3] - 1.0).abs() > 1e-3 || rgba[..3].iter().any(|c| *c <= 0.0) {
                    bad.push(format!("live tile ({tx},{ty}) is not lit: {rgba:?}"));
                }
            }
        }
    }
    println!(
        "RULES-GATE lit plane: {unseen} covered samples on unseen tiles, {remembered} remembered, {live} live; {} bad",
        bad.len()
    );
    assert!(bad.is_empty(), "{:?}", &bad[..bad.len().min(5)]);
    (unseen, remembered, live)
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_rules_gate_holds_on_the_lit_plane_in_the_courtyard_and_the_proving_room() {
    // the courtyard from outside its gate, where the rules light the open sky and the fires
    let mut r = rig(COURTYARD, "", (150, 53), CELL, None);
    r.frames(3, &none, &same);
    let (unseen, _, live) = gate_on_the_lit_plane(&r);
    assert_eq!(unseen, 0);
    assert!(live > 10_000, "a lit courtyard: {live}");
    // the proving room after a walk: tiles the torch lit and left are remembered
    let mut p = rig(
        PROVING_LEVEL,
        "sddddsd",
        (120, 44),
        CellSize { w: 6, h: 12 },
        None,
    );
    p.frames(3, &none, &same);
    let (_, remembered, live) = gate_on_the_lit_plane(&p);
    assert!(
        remembered > 0 && live > 0,
        "{remembered} remembered, {live} live"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_dimmest_live_ink_stays_above_the_remembered_ink_in_the_courtyard() {
    // a live tile, shadowed or not, never reads dimmer than a remembered one
    for script in ["", "wwww"] {
        let mut r = rig(COURTYARD, script, (150, 53), CELL, None);
        r.frames(3, &none, &same);
        let cells = r.cells();
        let mut dimmest = 255_u8;
        let (mut live, mut blank, mut remembered, mut dark_bg) = (0, 0, 0, 0);
        // the cell planes hold only world rows (the panel is not in them); the last few are skipped
        for i in 0..cells.0 * (cells.1 - usize::from(PANEL_ROWS)) {
            let at = i * 4;
            let (ink, bg) = (
                [cells.2[at + 1], cells.2[at + 2], cells.2[at + 3]],
                [cells.3[at], cells.3[at + 1], cells.3[at + 2]],
            );
            // a live cell is neither the blank cell nor the remembered one; a live cell on the
            // dark background is still live, and it is the dimmest kind, so it stays in
            if cells.2[at] == 32 {
                blank += 1;
                continue;
            }
            if ink == REMEMBERED {
                remembered += 1;
                continue;
            }
            dark_bg += usize::from(bg == palette::BACKGROUND);
            live += 1;
            dimmest = dimmest.min(luma(ink));
        }
        println!(
            "REMEMBERED luma {} dimmest live ink luma {dimmest} over {live} live cells, {dark_bg} of them on the dark background; skipped {blank} blank and {remembered} remembered cells (courtyard '{script}')",
            luma(REMEMBERED)
        );
        assert!(live > 1000);
        assert!(
            luma(REMEMBERED) < dimmest,
            "{} vs {dimmest}",
            luma(REMEMBERED)
        );
    }
}

// ---- shadows respect the rules gate -----------------------------------------------------------

/// The lighting pass's output for the last frame of `s`, four halves a sample.
fn lit_plane(s: &SceneSession) -> Vec<f32> {
    let t = s.renderer.targets().expect("a frame was drawn");
    let (w, h) = t.lit.size;
    halves(&read_texture(&s.ctx.device, &s.ctx.queue, &t.lit.texture, w, h, 8).expect("readback"))
}

/// The lighting pass's output for the last frame of `s`, as the raw readback bytes (eight a
/// sample, half floats), for byte-for-byte comparisons.
fn lit_bytes(s: &SceneSession) -> Vec<u8> {
    let t = s.renderer.targets().expect("a frame was drawn");
    let (w, h) = t.lit.size;
    read_texture(&s.ctx.device, &s.ctx.queue, &t.lit.texture, w, h, 8).expect("readback")
}

/// A tall box on every unseen tile within `reach` of the party that touches a seen one, one at a
/// time: the picture must not change, because geometry on an unseen tile neither shows nor shadows.
/// A box on a seen tile is the control and must change it. Returns (unseen boxes tried, bytes they
/// changed, bytes the control changed).
fn unseen_boxes_cast_nothing(r: &mut Rig, reach: i32) -> (usize, usize, usize) {
    r.frames(3, &none, &same);
    let base = r.s.read_pixels().expect("pixels");
    let (w, _) = r.s.size();
    let n = w as usize * 4 * ((r.s.grid.1 - PANEL_ROWS) as usize * r.s.cell.h as usize);
    let diff = |a: &[u8], b: &[u8]| a[..n].iter().zip(&b[..n]).filter(|(x, y)| x != y).count();
    let snap = FrameSnapshot::build(&r.g, &rimedelve_render::scene::Dressing::from_game(&r.g));
    let (tw, th) = snap.dims;
    let seen = |x: i32, y: i32| {
        x >= 0
            && y >= 0
            && x < i32::from(tw)
            && y < i32::from(th)
            && snap.tiles[(y as usize) * usize::from(tw) + x as usize][1] == 1
    };
    let (party, _) = r.g.party();
    let focus = (i32::from(party.x), i32::from(party.y));
    let mut unseen_spots = Vec::new();
    let mut seen_spot = None;
    for y in 0..i32::from(th) {
        for x in 0..i32::from(tw) {
            if (x - focus.0).abs().max((y - focus.1).abs()) > reach {
                continue;
            }
            let touches = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .any(|(dx, dy)| seen(x + dx, y + dy));
            if !seen(x, y) && touches {
                unseen_spots.push((x as u16, y as u16));
            } else if seen(x, y)
                && (x, y) != focus
                && seen_spot.is_none()
                && !r.g.sim().is_solid(Pos {
                    x: x as u16,
                    y: y as u16,
                    z: party.z,
                })
                && (x - focus.0).abs() + (y - focus.1).abs() <= 3
            {
                seen_spot = Some((x as u16, y as u16));
            }
        }
    }
    let mut total = 0;
    for &(x, y) in &unseen_spots {
        r.frames(1, &box_on(x, y, 8.0), &same);
        total += diff(&base, &r.s.read_pixels().expect("pixels"));
    }
    let (sx, sy) = seen_spot.expect("a seen tile near the party");
    r.frames(1, &box_on(sx, sy, 8.0), &same);
    let control = diff(&base, &r.s.read_pixels().expect("pixels"));
    (unseen_spots.len(), total, control)
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn shadows_do_not_come_from_unseen_geometry_and_the_control_does() {
    // the proving room mid-walk, the courtyard with the party in the gate, and the courtyard with
    // the camera over the doorway of the tower
    for (name, level, script, focus) in [
        ("proving", PROVING_LEVEL, "sdd", None),
        ("courtyard gate", COURTYARD, "wwww", None),
        ("courtyard tower", COURTYARD, "", Some([11.5, 0.0, -5.0])),
    ] {
        let mut r = rig(level, script, (140, 50), CellSize { w: 6, h: 12 }, focus);
        let (spots, total, control) = unseen_boxes_cast_nothing(&mut r, 9);
        println!(
            "UNSEEN-SHADOWS {name}: {spots} boxes on unseen tiles: {total} differing bytes; control, a box on a seen tile: {control}"
        );
        assert!(spots > 0, "{name}: an unseen tile beside a seen one");
        assert_eq!(total, 0, "{name}: unseen geometry changed the picture");
        assert!(control > 100, "{name}: a box on a seen tile shows");
    }
}

// ---- the shadows themselves ------------------------------------------------------------------

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_moon_map_shadows_a_box_and_only_there() {
    // the moon in the east, so a shadow falls west along a row of the approach: clear of the south
    // wall, which hides the floor against it from this camera, and of the gate wall's own shadow
    let dir = norm([0.7, 0.65, 0.05]);
    let moon: &dyn Fn(&mut LightFeed) = &|f| {
        f.torch = None;
        f.fires.clear();
        f.sky.ambient = [0.0; 3];
        f.sky.moon_colour = [3.0; 3];
        f.sky.moon_dir = norm([0.7, 0.65, 0.05]);
    };
    let (bx, by) = (14_u16, 16_u16);
    let c = tile_centre(bx, by, 0.0);
    // where the moon ray through the box's axis at 1.2 m reaches the floor
    let h = 1.2 / dir[1];
    let shadow = [c[0] - dir[0] * h, 0.0, c[2] - dir[2] * h];
    let clear = [c[0] + 3.0, 0.0, c[2]];
    let mut r = rig(COURTYARD, "", (150, 53), CELL, None);
    let mut lit = |shadows: bool, boxed: bool| {
        r.s.renderer.set_shadows(shadows);
        if boxed {
            r.frames(3, &box_on(bx, by, 2.0), moon);
        } else {
            r.frames(3, &none, moon);
        }
        (sum(r.lit_at(shadow)), sum(r.lit_at(clear)))
    };
    let (open_s, open_c) = lit(true, false);
    let (on_s, on_c) = lit(true, true);
    let (bare_s, bare_c) = lit(false, false);
    let (off_s, off_c) = lit(false, true);
    println!(
        "MOON-SHADOW at the shadow point: no box {open_s:.3}, box {on_s:.3} (shadows off: {bare_s:.3} without, {off_s:.3} with the box); at a clear point {open_c:.3}, {on_c:.3} ({bare_c:.3}, {off_c:.3})"
    );
    assert!(
        open_s > FLOOR_SUM + 0.1,
        "the point is lit by the moon: {open_s}"
    );
    assert!(
        on_s < FLOOR_SUM + 0.01,
        "the box shades it to the live floor: {on_s} against {open_s}"
    );
    assert!(
        (off_s - bare_s).abs() < 0.03 * bare_s,
        "without shadows the box shades nothing"
    );
    assert!(
        (on_c - open_c).abs() < 0.03 * open_c,
        "and a clear point is untouched: {on_c} {open_c}"
    );
    assert!((off_c - bare_c).abs() < 0.03 * bare_c);
}

/// A level wider than 512 m: the moon map grows to the next power of two metres at the same texture
/// size, so the far end is shadowed too (the sky tiles there are seen from the first step).
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_level_wider_than_512_metres_is_shadowed_at_its_far_end() {
    let width = 600_usize;
    let wall = "#".repeat(width);
    let mut open = String::from("#");
    open.push_str(&".".repeat(560));
    open.push_str(&",".repeat(width - 2 - 560));
    open.push('#');
    let mut start = open.clone();
    start.replace_range(1..2, "@");
    let mut exit = open.clone();
    exit.replace_range(width - 2..width - 1, "E");
    let rows = [&wall, &open, &open, &start, &open, &exit, &wall];
    let text = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
    let dir = norm([0.7, 0.65, 0.05]);
    let moon: &dyn Fn(&mut LightFeed) = &|f| {
        f.torch = None;
        f.fires.clear();
        f.sky.ambient = [0.0; 3];
        f.sky.moon_colour = [3.0; 3];
        f.sky.moon_dir = norm([0.7, 0.65, 0.05]);
    };
    let (bx, by) = (590_u16, 3_u16);
    let c = tile_centre(bx, by, 0.0);
    let h = 1.2 / dir[1];
    let shadow_pt = [c[0] - dir[0] * h, 0.0, c[2] - dir[2] * h];
    let clear_pt = [c[0] + 3.0, 0.0, c[2]];
    let mut r = rig(&text, "", (150, 53), CELL, Some([c[0] - 1.0, 0.0, c[2]]));
    r.frames(3, &none, moon);
    let map = shadow::MoonMap::fit(snap_of(&r).dims, dir, shadow::FULL.moon_map, 0.0);
    let (open_s, open_c) = (sum(r.lit_at(shadow_pt)), sum(r.lit_at(clear_pt)));
    r.frames(3, &box_on(bx, by, 2.0), moon);
    let (on_s, on_c) = (sum(r.lit_at(shadow_pt)), sum(r.lit_at(clear_pt)));
    println!(
        "WIDE-LEVEL {width} m: map side {} m, texel {:.2} m; at the shadow point {open_s:.3} then {on_s:.3}; a clear point {open_c:.3} then {on_c:.3}",
        map.s, map.t
    );
    assert!(map.s > 512.0, "the map spans the level: {}", map.s);
    assert!(
        open_s > FLOOR_SUM + 0.1,
        "the moon lights the far end: {open_s}"
    );
    assert!(
        on_s < FLOOR_SUM + 0.01,
        "the box shades it: {on_s} against {open_s}"
    );
    assert!(
        (on_c - open_c).abs() < 0.03 * open_c,
        "and not a clear point"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_torch_cube_shadows_a_box_beside_the_party_and_only_there() {
    // a box one tile east of the party, taller than the torch is high (1.45 m); the party two
    // rows off the south wall, which would hide the floor beside it from this camera
    let mut r = rig(COURTYARD, "ww", (150, 53), CELL, None);
    let (party, _) = r.g.party();
    let east = tile_centre(party.x + 2, party.y, 0.0);
    let west = tile_centre(party.x - 2, party.y, 0.0);
    let boxed = box_on(party.x + 1, party.y, 1.8);
    let mut at = |shadows: bool, edit: Edit<'_>| {
        r.s.renderer.set_shadows(shadows);
        r.frames(3, edit, &only_torch);
        (sum(r.lit_at(east)), sum(r.lit_at(west)))
    };
    let (open_e, open_w) = at(true, &none);
    let (on_e, on_w) = at(true, &boxed);
    let (off_e, off_w) = at(false, &boxed);
    println!(
        "TORCH-CUBE east (behind the box) open {open_e:.3} shadowed {on_e:.3} unshadowed {off_e:.3}; west open {open_w:.3} {on_w:.3} {off_w:.3}"
    );
    assert!(open_e > 0.2, "the torch lights the point: {open_e}");
    // shadowed, a live tile falls to the live floor (starlight), never below
    assert!(
        open_e > FLOOR_SUM + 0.1,
        "the point is lit well above the floor"
    );
    assert!(
        on_e < FLOOR_SUM + 0.01,
        "the cube shadows it: {on_e} against {open_e}"
    );
    assert!(
        (off_e - open_e).abs() < 0.03 * open_e,
        "no shadows, no shade"
    );
    assert!(
        (on_w - open_w).abs() < 0.03 * open_w,
        "the far side is untouched: {on_w} {open_w}"
    );
    assert!((off_w - open_w).abs() < 0.03 * open_w);
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_furnace_static_cube_shadows_behind_the_ruined_wall() {
    // the furnace, which is the one fire that casts shadows, is the brazier on tile (14, 6). The
    // ruined wall is tiles 16 to 18 of row 8. The floor point behind the wall is as far from the
    // brazier as the one in front of it.
    let brazier = |f: &mut LightFeed| {
        only_fires(f);
        f.fires.retain(|l| (l.pos[0] - 14.5).abs() < 0.1);
        for l in &mut f.fires {
            l.radius = 6.0;
            l.colour = l.colour.map(|c| c * 40.0);
        }
    };
    let behind = [17.5, 0.0, -9.5];
    let front = [17.5, 0.0, -3.5];
    let mut r = rig(COURTYARD, "", (150, 53), CELL, Some([16.0, 0.0, -6.5]));
    let mut at = |shadows: bool| {
        r.s.renderer.set_shadows(shadows);
        r.frames(3, &none, &brazier);
        (sum(r.lit_at(behind)), sum(r.lit_at(front)))
    };
    let (on_b, on_f) = at(true);
    let (off_b, off_f) = at(false);
    println!(
        "FURNACE-STATIC behind the wall: shadows {on_b:.3} none {off_b:.3}; in front: {on_f:.3} {off_f:.3}; the last frame drew {} cube(s)",
        r.s.renderer.lighting().plan().jobs.len()
    );
    assert!(
        off_b > FLOOR_SUM + 0.1 && off_f > FLOOR_SUM + 0.1,
        "the brazier lights both points"
    );
    assert!(
        on_b < FLOOR_SUM + 0.01,
        "the wall shadows the point behind it: {on_b} against {off_b}"
    );
    assert!(
        (on_f - off_f).abs() < 0.03 * off_f,
        "not the point in front"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_furnace_characters_cube_shadows_the_party_and_only_when_the_tier_has_one() {
    // the party two tiles west of the brazier; a floor point west of the party is in its shadow
    let brazier = |f: &mut LightFeed| {
        only_fires(f);
        f.fires.retain(|l| (l.pos[0] - 14.5).abs() < 0.1);
        for l in &mut f.fires {
            l.radius = 6.0;
            l.colour = l.colour.map(|c| c * 8.0);
        }
    };
    let script = format!("{}d", "w".repeat(12));
    let mut r = rig(COURTYARD, &script, (150, 53), CELL, None);
    assert_eq!(
        (r.g.party().0.x, r.g.party().0.y),
        (12, 6),
        "the party stands by the brazier"
    );
    let shaded = [11.0, 0.0, -6.5];
    let clear = [11.0, 0.0, -4.5];
    let mut at = |tier: ShadowTier| {
        r.s.renderer.set_shadow_tier(tier);
        r.frames(3, &none, &brazier);
        (sum(r.lit_at(shaded)), sum(r.lit_at(clear)))
    };
    let with = at(shadow::FULL);
    let without = at(ShadowTier {
        furnace_characters: false,
        ..shadow::FULL
    });
    println!(
        "FURNACE-CHARACTERS west of the party: with the characters cube {:.3}, without {:.3}; a clear point {:.3} {:.3}",
        with.0, without.0, with.1, without.1
    );
    assert!(
        without.0 > 0.1,
        "the brazier lights the point: {}",
        without.0
    );
    assert!(
        with.0 < 0.6 * without.0,
        "the party shades it: {} against {}",
        with.0,
        without.0
    );
    assert!(
        (with.1 - without.1).abs() < 0.03 * without.1,
        "and not a point beside it"
    );
}

// ---- stale cubes, the cap and the lag ------------------------------------------------------

/// Walks the party in the courtyard's approach for 600 frames at each tier, one step every sixth
/// frame, then freezes it and compares the frame with a fresh renderer's draw of the same state
/// (every cube cleared, the same update schedule): no cell's ink or background may differ by more
/// than 2 steps in a channel.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_walk_of_600_frames_leaves_no_stale_cube_at_any_tier() {
    for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
        let mut r = rig(COURTYARD, "", (150, 53), CELL, None);
        r.s.renderer.set_shadow_tier(tier);
        let route = "a".repeat(7) + &"d".repeat(14) + &"a".repeat(7);
        let mut steps = route.chars().cycle();
        for frame in 0..600_u32 {
            if frame % 6 == 0
                && let Some(c) = steps.next()
            {
                for cmd in parse_script(&c.to_string()) {
                    r.g.apply(cmd);
                }
                r.cam = r.s.camera_for(&r.g);
            }
            r.s.view_mut().clock = frame as f32 / 60.0;
            r.frames(1, &none, &same);
        }
        // frozen: the clock stops and the cubes settle (a refresh takes `refresh_frames` frames, at
        // most three)
        r.s.view_mut().clock = 10.0;
        r.frames(4, &none, &same);
        let walked = r.cells();
        let mut fresh = SceneSession::new(&r.g, FULL, 150, 53, CELL).expect("a fresh session");
        fresh.renderer.set_shadow_tier(tier);
        fresh.view_mut().clock = 10.0;
        for _ in 0..4 {
            fresh.draw(&r.g, &r.cam).expect("frame");
        }
        let t = fresh.renderer.targets().expect("targets");
        let (w, h) = t.cell_fg.size;
        let read = |tex: &rimedelve_render::passes::resources::Tex| {
            read_texture(&fresh.ctx.device, &fresh.ctx.queue, &tex.texture, w, h, 4)
                .expect("readback")
        };
        let fresh_cells = (w as usize, h as usize, read(&t.cell_fg), read(&t.cell_bg));
        let (any, far) = cell_diff(&walked, &fresh_cells);
        // the lit plane too: every value within 1% and a hair
        let (a, b) = (lit_plane(&r.s), lit_plane(&fresh));
        let (mut worst, mut off) = (0.0_f32, 0_usize);
        for (x, y) in a.iter().zip(&b) {
            let d = (x - y).abs();
            worst = worst.max(d);
            off += usize::from(d > 0.004 + 0.01 * x.abs().max(y.abs()));
        }
        println!(
            "STALE-CUBE {} tier: after 600 frames of walking, {far} of {} cells differ from a fresh render by more than 2 steps ({any} by any); {off} lit-plane values off by more than 1% (worst {worst:.4})",
            tier.name,
            w * h
        );
        assert_eq!(far, 0, "{}: a cube held stale content", tier.name);
        assert_eq!(off, 0, "{}: the lit plane held stale content", tier.name);
    }
}

/// A face is cleared before it is drawn: an occluder that goes away stops shading once the cube
/// has refreshed, at every tier.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_cube_face_is_cleared_before_it_is_drawn_so_a_removed_box_stops_shading() {
    for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
        let mut r = rig(COURTYARD, "ww", (150, 53), CELL, None);
        r.s.renderer.set_shadow_tier(tier);
        let (party, _) = r.g.party();
        let boxed = box_on(party.x + 1, party.y, 1.8);
        r.frames(8, &boxed, &only_torch);
        let shaded = r.lit_at(tile_centre(party.x + 2, party.y, 0.0));
        r.frames(2 * tier.refresh_frames() as usize + 1, &none, &only_torch);
        let cleared = r.cells();
        let freed = r.lit_at(tile_centre(party.x + 2, party.y, 0.0));
        let mut fresh = SceneSession::new(&r.g, FULL, 150, 53, CELL).expect("fresh");
        fresh.renderer.set_shadow_tier(tier);
        for _ in 0..(2 * tier.refresh_frames() + 1) {
            fresh
                .draw_full(&r.g, &r.cam, &none, &only_torch)
                .expect("frame");
        }
        let t = fresh.renderer.targets().expect("targets");
        let (w, h) = t.cell_fg.size;
        let read = |tex: &rimedelve_render::passes::resources::Tex| {
            read_texture(&fresh.ctx.device, &fresh.ctx.queue, &tex.texture, w, h, 4)
                .expect("readback")
        };
        let reference = (w as usize, h as usize, read(&t.cell_fg), read(&t.cell_bg));
        let (any, far) = cell_diff(&cleared, &reference);
        println!(
            "CUBE-CLEAR {}: behind the box {:.3} while it stood, {:.3} after it left; {far} cells off a fresh render ({any} by any)",
            tier.name,
            sum(shaded),
            sum(freed)
        );
        assert!(
            sum(freed) > 2.0 * sum(shaded),
            "{}: the shade is gone",
            tier.name
        );
        assert_eq!(
            far, 0,
            "{}: the removed box left a shadow in the cube",
            tier.name
        );
    }
}

/// The cap and the lag, counted from the work the GPU frames really did over 600 frames of a walk:
/// after the first frame, which draws every cube whole, no frame renders more cube faces than its
/// tier's cap, and the torch cube the lighting pass samples is never older than the tier's worst
/// lag.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_cube_cap_and_the_torch_lag_hold_over_a_walk_at_every_tier() {
    for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
        let mut r = rig(COURTYARD, "", (150, 53), CELL, None);
        r.s.renderer.set_shadow_tier(tier);
        let route = "a".repeat(7) + &"d".repeat(14) + &"a".repeat(7);
        let mut steps = route.chars().cycle();
        let (mut worst_faces, mut worst_lag, mut total_faces, mut statics, mut tris) =
            (0_u32, 0_u64, 0_u64, 0_u32, 0_u64);
        let mut skipped = 0;
        let (mut first_cube, mut missing) = (None::<u32>, 0_u32);
        for frame in 0..600_u32 {
            if frame % 6 == 0
                && let Some(c) = steps.next()
            {
                for cmd in parse_script(&c.to_string()) {
                    r.g.apply(cmd);
                }
                r.cam = r.s.camera_for(&r.g);
            }
            r.frames(1, &none, &same);
            let st = r.s.renderer.stats().shadow;
            // frame 0 is the cold frame: every cube the tier has is drawn whole
            if frame > 0 {
                worst_faces = worst_faces.max(st.cube_faces);
            } else {
                assert_eq!(
                    st.cube_faces,
                    tier.cold_faces(),
                    "{}: the cold frame draws every cube whole",
                    tier.name
                );
            }
            total_faces += u64::from(st.cube_faces);
            tris += st.triangles;
            // a frame with no torch cube is a missing cube, not a lag of zero
            match st.torch_lag {
                Some(lag) => {
                    first_cube.get_or_insert(frame);
                    worst_lag = worst_lag.max(lag);
                }
                None => {
                    if first_cube.is_some() {
                        missing += 1;
                    }
                }
            }
            skipped += u32::from(st.characters_skipped);
            statics +=
                r.s.renderer
                    .lighting()
                    .plan()
                    .jobs
                    .iter()
                    .filter(|j| j.cube == shadow::CubeKind::FurnaceStatic)
                    .count() as u32;
            assert!(
                frame == 0 || st.cube_faces <= tier.cap_faces,
                "{} frame {frame}: {} faces over the cap {}",
                tier.name,
                st.cube_faces,
                tier.cap_faces
            );
        }
        println!(
            "CUBE-WORK {} tier: at most {worst_faces} faces in a frame (cap {}), mean {:.1}, {:.0} triangles a frame, the furnace's static cube drawn {statics} time(s), characters cube skipped {skipped}, torch cube lag at most {worst_lag} frame(s) (tier bound {})",
            tier.name,
            tier.cap_faces,
            total_faces as f64 / 600.0,
            tris as f64 / 600.0,
            tier.worst_lag()
        );
        // the tier's bound is reached and not exceeded
        assert_eq!(
            worst_lag,
            tier.worst_lag(),
            "{}: the torch shadow's worst lag",
            tier.name
        );
        assert!(
            first_cube == Some(0),
            "{}: the first torch cube came on frame {first_cube:?}",
            tier.name
        );
        assert_eq!(missing, 0, "{}: frames with no torch cube", tier.name);
        assert!(worst_faces > 0, "{}: cubes were drawn", tier.name);
        // redrawn only when the seen tiles round the furnace change (the torch reaching new
        // ground), not every frame
        assert!(
            statics <= 12,
            "{}: the static cube is cached, not redrawn: {statics}",
            tier.name
        );
    }
}

// ---- the rules gate at boundaries and when a figure leaves, and cleared texels -----------------

fn rig_of(g: Game, grid: (u16, u16), cell: CellSize) -> Rig {
    let s = SceneSession::new(&g, FULL, grid.0, grid.1, cell).expect("a scene session");
    let cam = s.camera_for(&g);
    Rig { s, g, cam }
}

fn snap_of(r: &Rig) -> FrameSnapshot {
    FrameSnapshot::build(&r.g, &Dressing::from_game(&r.g))
}

fn is_seen(s: &FrameSnapshot, x: i32, y: i32) -> bool {
    x >= 0
        && y >= 0
        && x < i32::from(s.dims.0)
        && y < i32::from(s.dims.1)
        && s.tiles[(y as usize) * usize::from(s.dims.0) + x as usize][1] == 1
}

fn in_level(s: &FrameSnapshot, x: i32, y: i32) -> bool {
    x >= 0 && y >= 0 && x < i32::from(s.dims.0) && y < i32::from(s.dims.1)
}

/// Seen open tiles within `reach` of the party that have an unseen neighbour in the level: the
/// tile and the direction `(dx, dy)` of that neighbour (`dy` grows south).
fn boundary_tiles(r: &Rig, reach: i32) -> Vec<((u16, u16), (i32, i32))> {
    let s = snap_of(r);
    let (party, _) = r.g.party();
    let mut out = Vec::new();
    for y in 0..i32::from(s.dims.1) {
        for x in 0..i32::from(s.dims.0) {
            let near = (x - i32::from(party.x))
                .abs()
                .max((y - i32::from(party.y)).abs());
            let solid = r.g.sim().is_solid(Pos {
                x: x as u16,
                y: y as u16,
                z: party.z,
            });
            if near > reach || !is_seen(&s, x, y) || solid {
                continue;
            }
            if let Some(d) = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .find(|(dx, dy)| in_level(&s, x + dx, y + dy) && !is_seen(&s, x + dx, y + dy))
            {
                out.push(((x as u16, y as u16), d));
            }
        }
    }
    out
}

/// Unseen tiles within `reach` of the party that have a seen tile on a diagonal: the tile and the
/// direction of that diagonal.
fn diagonal_tiles(r: &Rig, reach: i32) -> Vec<((u16, u16), (i32, i32))> {
    let s = snap_of(r);
    let (party, _) = r.g.party();
    let mut out = Vec::new();
    for y in 0..i32::from(s.dims.1) {
        for x in 0..i32::from(s.dims.0) {
            let near = (x - i32::from(party.x))
                .abs()
                .max((y - i32::from(party.y)).abs());
            if near > reach || is_seen(&s, x, y) {
                continue;
            }
            if let Some(d) = [(1, 1), (1, -1), (-1, 1), (-1, -1)]
                .into_iter()
                .find(|(dx, dy)| is_seen(&s, x + dx, y + dy))
            {
                out.push(((x as u16, y as u16), d));
            }
        }
    }
    out
}

/// Unseen tiles within `reach` of the party that touch a seen one, and one open seen tile beside
/// the party (the control).
fn unseen_and_control(r: &Rig, reach: i32) -> (Vec<(u16, u16)>, (u16, u16)) {
    let s = snap_of(r);
    let (party, _) = r.g.party();
    let focus = (i32::from(party.x), i32::from(party.y));
    let mut unseen = Vec::new();
    let mut control = None;
    for y in 0..i32::from(s.dims.1) {
        for x in 0..i32::from(s.dims.0) {
            if (x - focus.0).abs().max((y - focus.1).abs()) > reach {
                continue;
            }
            let touches = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .any(|(dx, dy)| is_seen(&s, x + dx, y + dy));
            let open = !r.g.sim().is_solid(Pos {
                x: x as u16,
                y: y as u16,
                z: party.z,
            });
            if !is_seen(&s, x, y) && touches {
                unseen.push((x as u16, y as u16));
            } else if is_seen(&s, x, y)
                && open
                && (x, y) != focus
                && control.is_none()
                && (x - focus.0).abs() + (y - focus.1).abs() <= 3
            {
                control = Some((x as u16, y as u16));
            }
        }
    }
    (unseen, control.expect("a seen open tile near the party"))
}

fn pixels_above_panel(r: &Rig) -> Vec<u8> {
    let (w, _) = r.s.size();
    let n = w as usize * 4 * ((r.s.grid.1 - PANEL_ROWS) as usize * r.s.cell.h as usize);
    r.s.read_pixels().expect("pixels")[..n].to_vec()
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).filter(|(x, y)| x != y).count()
}

/// The moon map's depths as the GPU holds them after the frame.
fn moon_depths(r: &Rig) -> (Vec<f32>, usize) {
    let (tex, n) = r.s.renderer.lighting().moon_map().expect("a moon map");
    let bytes = read_layer(
        &r.s.ctx.device,
        &r.s.ctx.queue,
        tex,
        (0, wgpu::TextureAspect::DepthOnly),
        (n, n),
        4,
    )
    .expect("readback");
    (floats(&bytes), n as usize)
}

fn depth_at(d: &(Vec<f32>, usize), map: &shadow::MoonMap, p: V3) -> f32 {
    let (tx, ty) = map.texel(p);
    let (x, y) = (
        (tx.floor().max(0.0) as usize).min(d.1 - 1),
        (ty.floor().max(0.0) as usize).min(d.1 - 1),
    );
    d.0[y * d.1 + x]
}

/// A figure the rules draw (an enemy stand-in) of `height` on tile `(x, y)`, with game id `id`.
fn figure(x: u16, y: u16, height: f32, id: u32) -> impl Fn(&mut FrameSnapshot) {
    move |snap: &mut FrameSnapshot| {
        snap.instances.push(Inst::boxed(
            ENEMY,
            128,
            tile_centre(x, y, height / 2.0),
            [0.5, height, 0.5],
        ));
        snap.figure_ids.push(id);
    }
}

/// The brazier at tile (14, 6) alone, bright (as in the characters-cube test).
fn brazier_alone(f: &mut LightFeed) {
    only_fires(f);
    f.fires.retain(|l| (l.pos[0] - 14.5).abs() < 0.1);
    for l in &mut f.fires {
        l.radius = 6.0;
        l.colour = l.colour.map(|c| c * 8.0);
    }
}

/// The rules gate on the moon map, read from the map's depths and not from the picture: the tile a
/// box stands on decides whether it is in the map. A box on a seen tile that borders unseen space
/// writes its moon-facing face into the map, whichever way the unseen neighbour lies; a box on an
/// unseen tile, diagonal to a seen one included, writes nothing.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_owner_tile_gate_keeps_a_seen_walls_shadow_at_the_boundary_and_drops_an_unseen_boxes() {
    let (mut total_seen, mut total_unseen) = (0, 0);
    for (name, level, script) in [
        ("proving", PROVING_LEVEL, "sdd"),
        ("courtyard", COURTYARD, "wwww"),
    ] {
        let mut r = rig(level, script, (140, 50), CellSize { w: 6, h: 12 }, None);
        r.frames(3, &none, &same);
        let dims = snap_of(&r).dims;
        let (mut seen_boxes, mut unseen_boxes) = (0, 0);
        for ((x, y), (dx, dy)) in boundary_tiles(&r, 9).into_iter().take(10) {
            // the moon on the unseen neighbour's side: the face towards it is the lit one
            let dir = norm([dx as f32 * 0.7, 0.65, -(dy as f32) * 0.7]);
            let moon = move |f: &mut LightFeed| f.sky.moon_dir = dir;
            r.frames(1, &box_on(x, y, 4.0), &moon);
            let map = shadow::MoonMap::fit(dims, dir, shadow::FULL.moon_map, 0.0);
            let c = tile_centre(x, y, 2.0);
            let p = [c[0] + dx as f32 * 0.5, 2.0, c[2] - dy as f32 * 0.5];
            let (stored, expected) = (depth_at(&moon_depths(&r), &map, p), map.depth(p));
            println!(
                "OWNER-GATE {name} seen box ({x},{y}) towards ({dx},{dy}): stored {stored:.4}, face {expected:.4}"
            );
            assert!(
                stored <= expected + 0.002,
                "{name}: the seen wall at ({x},{y}) lost the face towards its unseen neighbour ({dx},{dy}): {stored} against {expected}"
            );
            seen_boxes += 1;
        }
        for ((x, y), (sx, sy)) in diagonal_tiles(&r, 9).into_iter().take(10) {
            let dir = norm([sx as f32 * 0.5, 0.65, -(sy as f32) * 0.5]);
            let moon = move |f: &mut LightFeed| f.sky.moon_dir = dir;
            r.frames(1, &box_on(x, y, 4.0), &moon);
            let map = shadow::MoonMap::fit(dims, dir, shadow::FULL.moon_map, 0.0);
            let c = tile_centre(x, y, 4.0);
            let p = [c[0] + sx as f32 * 0.45, 4.0, c[2] - sy as f32 * 0.45];
            let (stored, expected) = (depth_at(&moon_depths(&r), &map, p), map.depth(p));
            assert!(
                stored > expected + 0.01,
                "{name}: the box on the unseen tile ({x},{y}) is in the map: {stored} against {expected}"
            );
            unseen_boxes += 1;
        }
        println!(
            "OWNER-GATE {name}: {seen_boxes} boxes on seen boundary tiles kept their face, {unseen_boxes} boxes on unseen diagonal tiles left no trace"
        );
        total_seen += seen_boxes;
        total_unseen += unseen_boxes;
    }
    // the courtyard is lit by the sky and has no boundary within reach; the proving room has both
    assert!(
        total_seen >= 10 && total_unseen >= 10,
        "{total_seen} seen, {total_unseen} unseen"
    );
}

/// A texel with no geometry holds `CUBE_CLEAR` (and the moon map's far depth): an occluder that
/// goes away leaves nothing behind in a cube face or the map. The torch cube's up face looks at
/// open sky, so only a figure held above the party fills its middle texel.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_removed_occluder_leaves_clear_texels_in_the_torch_cube_and_the_moon_map() {
    for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
        let mut r = rig(COURTYARD, "ww", (150, 53), CELL, None);
        r.s.renderer.set_shadow_tier(tier);
        let (party, _) = r.g.party();
        let dims = snap_of(&r).dims;
        let c = tile_centre(party.x, party.y, 3.0);
        let ceiling = move |s: &mut FrameSnapshot| {
            s.instances.push(Inst::boxed(WALL, 128, c, [0.8, 0.2, 0.8]));
            s.figure_ids.push(91);
        };
        let dir = norm([0.3, 0.8, 0.2]);
        let lights = move |f: &mut LightFeed| {
            only_torch(f);
            f.sky.moon_dir = dir;
        };
        let map = shadow::MoonMap::fit(dims, dir, tier.moon_map, 0.0);
        let under = [c[0], 2.9, c[2]];
        let torch_up = |r: &Rig| -> f32 {
            let slot =
                r.s.renderer
                    .lighting()
                    .plan()
                    .torch
                    .expect("a torch cube")
                    .slot as usize;
            let (tex, size) = r.s.renderer.lighting().torch_cube(slot).expect("the cube");
            let bytes = read_layer(
                &r.s.ctx.device,
                &r.s.ctx.queue,
                tex,
                (2, wgpu::TextureAspect::All),
                (size, size),
                2,
            )
            .expect("readback");
            halves(&bytes)[((size / 2) * size + size / 2) as usize]
        };
        r.frames(2 * tier.refresh_frames() as usize + 4, &ceiling, &lights);
        let (held, moon_held) = (torch_up(&r), depth_at(&moon_depths(&r), &map, under));
        assert!(
            (held - 1.45).abs() < 0.06,
            "{}: the figure above the torch is 1.45 m up: {held}",
            tier.name
        );
        assert!(
            moon_held <= map.depth(under) + 0.003,
            "{}: and in the moon map",
            tier.name
        );
        r.frames(2 * tier.refresh_frames() as usize + 3, &none, &lights);
        let (gone, moon_gone) = (torch_up(&r), depth_at(&moon_depths(&r), &map, under));
        println!(
            "CLEAR-TEXELS {}: up face centre {held:.3} m with the figure, {gone} after it left; moon map {moon_held:.4} then {moon_gone:.4}",
            tier.name
        );
        assert_eq!(
            gone,
            shadow::CUBE_CLEAR,
            "{}: the cube face kept the removed figure",
            tier.name
        );
        assert!(
            moon_gone > map.depth(under) + 0.01,
            "{}: the moon map kept the removed figure",
            tier.name
        );
    }
}

/// An enemy the rules draw on one frame and not on the next casts no shadow from the next frame
/// on, at every tier, for the torch's cube and the furnace's characters cube. The receiver is a
/// floor point behind it, read from the lit plane; the reference is the same scene settled without
/// the enemy. The frame the enemy stands is the control: the receiver is in its shadow.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_figure_the_rules_stop_drawing_casts_no_shadow_from_the_next_frame_at_every_tier() {
    type LightsFn = fn(&mut LightFeed);
    // (name, script, the figure's tile and the receiver's, as offsets from the party, the lights)
    type Scene = (&'static str, &'static str, (i32, i32), (f32, f32), LightsFn);
    let scenes: [Scene; 2] = [
        // the torch's cube: a figure east of the party, the receiver behind it
        ("torch cube", "ww", (1, 0), (2.0, 0.0), only_torch),
        // the furnace's characters cube: the party two tiles west of the brazier, a figure north
        // of the party, off the party's own shadow, the receiver on the line from the brazier
        // through the figure (1 m west and 1.5 m north of the party's centre)
        (
            "characters cube",
            "wwwwwwwwwwwwd",
            (0, -1),
            (-1.0, 1.5),
            brazier_alone,
        ),
    ];
    for (name, script, fig, recv, lights) in scenes {
        for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
            if name == "characters cube" && !tier.furnace_characters {
                // only the full tier has a characters cube
                continue;
            }
            let mut r = rig(COURTYARD, script, (150, 53), CELL, None);
            r.s.renderer.set_shadow_tier(tier);
            let (party, _) = r.g.party();
            let at = |(dx, dy): (i32, i32)| {
                (
                    (i32::from(party.x) + dx) as u16,
                    (i32::from(party.y) + dy) as u16,
                )
            };
            let (ex, ey) = at(fig);
            let enemy = figure(ex, ey, 1.8, 77);
            let behind = [
                f32::from(party.x) + 0.5 + recv.0,
                0.0,
                -(f32::from(party.y) + 0.5) + recv.1,
            ];
            let settle = 2 * tier.refresh_frames() as usize + 6;
            r.frames(settle, &none, &lights);
            let open = sum(r.lit_at(behind));
            r.frames(settle, &enemy, &lights);
            let shaded = sum(r.lit_at(behind));
            // an enemy that stays drawn keeps its shadow (the control)
            assert!(
                shaded < 0.8 * open,
                "{name} {}: the figure shades the receiver: {shaded} against {open}",
                tier.name
            );
            for k in 1..=6 {
                r.frames(1, &none, &lights);
                let v = sum(r.lit_at(behind));
                println!(
                    "TRANSITION {name} {} frame N+{k}: {v:.3} (no enemy {open:.3}, with {shaded:.3})",
                    tier.name
                );
                // a dropped torch cube is drawn whole again the same frame, so from N+1 on the
                // receiver reads as in the scene without the enemy
                assert!(
                    (v - open).abs() < 0.04 * open,
                    "{name} {}: frame N+{k} still shows the hidden figure's shadow: {v} against {open}",
                    tier.name
                );
            }
        }
    }
}

/// The torch never shines through a wall after a cube is dropped. A wall (a figure that stays
/// drawn) stands east of the party and the receiver is behind it, in its shadow. Another figure
/// leaves the drawn set, so the torch cube that held it is dropped: on every following frame the
/// receiver stays at the live floor, at every tier. The new cube is drawn whole the same frame; a
/// torch lit unshadowed after the drop would be bright.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_dropped_torch_cube_never_lights_a_walled_receiver() {
    for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
        let mut r = rig(COURTYARD, "ww", (150, 53), CELL, None);
        r.s.renderer.set_shadow_tier(tier);
        let (party, _) = r.g.party();
        let wall = figure(party.x + 1, party.y, 1.8, 5);
        let enemy = figure(party.x, party.y - 1, 1.8, 77);
        let both = move |s: &mut FrameSnapshot| {
            wall(s);
            enemy(s);
        };
        let behind = tile_centre(party.x + 2, party.y, 0.0);
        let settle = 2 * tier.refresh_frames() as usize + 6;
        // the control: with no wall the torch lights the receiver
        r.frames(settle, &none, &only_torch);
        let open = sum(r.lit_at(behind));
        assert!(
            open > FLOOR_SUM + 0.1,
            "{}: the torch lights it: {open}",
            tier.name
        );
        r.frames(settle, &both, &only_torch);
        let walled = sum(r.lit_at(behind));
        assert!(
            walled < FLOOR_SUM + 0.01,
            "{}: the wall shades the receiver: {walled}",
            tier.name
        );
        let wall_only = figure(party.x + 1, party.y, 1.8, 5);
        for k in 1..=2 * tier.refresh_frames() {
            r.frames(1, &wall_only, &only_torch);
            let v = sum(r.lit_at(behind));
            println!(
                "WALLED-RECEIVER {} frame N+{k}: {v:.3} (open {open:.3}, torch cube published {})",
                tier.name,
                r.s.renderer.lighting().plan().torch.is_some()
            );
            assert!(
                r.s.renderer.lighting().plan().torch.is_some(),
                "{}: frame N+{k}: a lit torch has a published cube",
                tier.name
            );
            assert!(
                v < FLOOR_SUM + 0.01,
                "{}: frame N+{k}: the torch shines through the wall: {v}",
                tier.name
            );
        }
    }
}

/// Cold start: the first frame with geometry on an unseen tile is the first frame without it, byte
/// for byte, at every tier. Every shadow cube is drawn for the first time in that frame
/// (`reset_shadows` puts the schedule back to frame 0, which draws every cube whole). The control,
/// a box on a seen tile, does change the frame.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_first_frame_with_an_unseen_box_equals_the_first_frame_without_it() {
    for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
        for (name, level, script) in [
            ("proving", PROVING_LEVEL, "sdd"),
            ("courtyard", COURTYARD, "wwww"),
        ] {
            let mut r = rig(level, script, (140, 50), CellSize { w: 6, h: 12 }, None);
            r.s.renderer.set_shadow_tier(tier);
            r.frames(3, &none, &same);
            let (unseen, control) = unseen_and_control(&r, 9);
            assert!(
                !unseen.is_empty(),
                "{name}: an unseen tile beside a seen one"
            );
            let first = |r: &mut Rig, edit: Edit<'_>| {
                r.s.renderer.reset_shadows();
                r.frames(1, edit, &same);
                pixels_above_panel(r)
            };
            let base = first(&mut r, &none);
            assert_eq!(
                differing(&base, &first(&mut r, &none)),
                0,
                "{name} {}: frame 0 is repeatable",
                tier.name
            );
            let mut total = 0;
            for &(x, y) in unseen.iter().take(12) {
                total += differing(&base, &first(&mut r, &box_on(x, y, 8.0)));
            }
            let moved = differing(&base, &first(&mut r, &box_on(control.0, control.1, 8.0)));
            println!(
                "COLD-START {name} {}: unseen boxes changed {total} bytes of frame 0; the control {moved}",
                tier.name
            );
            assert_eq!(total, 0, "{name} {}: frame 0 saw an unseen box", tier.name);
            assert!(
                moved > 100,
                "{name} {}: a box on a seen tile shows",
                tier.name
            );
        }
    }
}

/// A fire on another floor lights nothing on this one, even when its tile is seen (a brazier
/// lights its own tile, so it is seen from the first step).
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_fire_on_another_floor_lights_nothing_on_the_visible_floor() {
    let level = |floor2: &str, floor1: &str| {
        Game::new(ruin_of(&[floor1, floor2]).expect("the ruin parses")).expect("a game")
    };
    let with_fire = "#######\n#.*...#\n#..<..#\n#.....#\n#######\n";
    let without = TWOFLOOR[1];
    let picture = |g: Game| {
        let mut r = rig_of(g, (80, 30), CELL);
        r.frames(4, &none, &same);
        pixels_above_panel(&r)
    };
    let a = picture(level(with_fire, TWOFLOOR[0]));
    let b = picture(level(without, TWOFLOOR[0]));
    println!(
        "OTHER-FLOOR fire on floor 2: {} bytes differ on floor 1",
        differing(&a, &b)
    );
    assert_eq!(differing(&a, &b), 0, "a fire on floor 2 lit floor 1");
    // the control: the same fire on this floor does light it
    let near = "#######\n#@.E..#\n#..>*.#\n#.....#\n#######\n";
    let c = picture(level(without, near));
    let d = picture(level(without, TWOFLOOR[0]));
    assert!(differing(&c, &d) > 500, "a fire on this floor lights it");
}

/// The furnace's static cube follows its key on the GPU: a walk that reveals tiles inside the
/// fire's reach redraws it exactly once per change of what it depends on, and after the walk the
/// cached cube gives the picture a fresh renderer gives. A box on a tile that is unseen at the
/// start is revealed on the way. It counts as static geometry (`static_len`), so it is drawn into
/// the static cube, whose shader has to leave it out until its tile is seen.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_furnace_static_cube_is_redrawn_once_per_key_change_and_matches_a_fresh_render() {
    // the proving room: down to the corridor row, then east towards the brazier at tile (30, 10),
    // the torch revealing the ground round it on the way
    let prefix = "sssss";
    let steps = "d".repeat(25);
    let steps = steps.as_str();
    let grid = (140, 50);
    let cell = CellSize { w: 6, h: 12 };
    // the tile: unseen before the walk, seen after it, near the brazier
    let after = format!("{prefix}{steps}");
    let (before_g, after_g) = (game(PROVING_LEVEL, prefix), game(PROVING_LEVEL, &after));
    let (s0, s1) = (
        FrameSnapshot::build(&before_g, &Dressing::from_game(&before_g)),
        FrameSnapshot::build(&after_g, &Dressing::from_game(&after_g)),
    );
    let mut spot = None;
    for dist in 1..=7_i32 {
        for y in 0..i32::from(s0.dims.1) {
            for x in 0..i32::from(s0.dims.0) {
                let near = (x - 30).abs().max((y - 10).abs());
                let open = !after_g.sim().is_solid(Pos {
                    x: x as u16,
                    y: y as u16,
                    z: after_g.party().0.z,
                });
                if near == dist
                    && open
                    && !is_seen(&s0, x, y)
                    && is_seen(&s1, x, y)
                    && spot.is_none()
                {
                    spot = Some((x as u16, y as u16));
                }
            }
        }
    }
    let (tx, ty) = spot.expect("a tile the walk reveals near the brazier");
    let statics = move |s: &mut FrameSnapshot| {
        s.instances.insert(
            s.static_len,
            Inst::boxed(WALL, 128, tile_centre(tx, ty, 1.5), [1.0, 3.0, 1.0]),
        );
        s.static_len += 1;
        if let Some(p) = s.party_instance.as_mut() {
            *p += 1;
        }
    };
    let mut r = rig(PROVING_LEVEL, prefix, grid, cell, None);
    let key_of = |r: &mut Rig| {
        let feed = r.s.view_mut().light_feed(&r.g);
        let snap = snap_of(r);
        let fire =
            r.s.renderer
                .lighting()
                .shadowed_fire()
                .and_then(|p| feed.fires.iter().find(|f| f.pos == p).copied());
        fire.map(|f| {
            let (cx, cy) = (f.pos[0].floor() as i32, (-f.pos[2]).floor() as i32);
            let rad = f.radius.ceil() as i32 + 1;
            let mut mask = Vec::new();
            for y in (cy - rad)..=(cy + rad) {
                for x in (cx - rad)..=(cx + rad) {
                    mask.push(is_seen(&snap, x, y));
                }
            }
            (f.pos.map(f32::to_bits), mask)
        })
    };
    let (mut redraws, mut expected, mut last) = (0, 0, None);
    for step in std::iter::once(' ').chain(steps.chars()) {
        if step != ' ' {
            for cmd in parse_script(&step.to_string()) {
                r.g.apply(cmd);
            }
            r.cam = r.s.camera_for(&r.g);
        }
        for _ in 0..4 {
            r.frames(1, &statics, &same);
            redraws +=
                r.s.renderer
                    .lighting()
                    .plan()
                    .jobs
                    .iter()
                    .filter(|j| j.cube == shadow::CubeKind::FurnaceStatic)
                    .map(|j| j.count)
                    .sum::<u32>()
                    / 6;
        }
        let key = key_of(&mut r);
        if key != last {
            expected += u32::from(key.is_some());
            last = key;
        }
    }
    println!(
        "FURNACE-KEY: {redraws} static redraws over the walk, {expected} key changes (box on tile ({tx},{ty}))"
    );
    assert!(
        expected >= 2,
        "the walk changes the key at least once beyond the start: {expected}"
    );
    assert_eq!(
        redraws, expected,
        "exactly one static redraw per key change"
    );
    // the cached cube against a fresh render of the same state
    r.frames(4, &statics, &same);
    let walked = r.cells();
    let mut fresh = SceneSession::new(&r.g, FULL, grid.0, grid.1, cell).expect("a fresh session");
    for _ in 0..4 {
        fresh
            .draw_full(&r.g, &r.cam, &statics, &same)
            .expect("frame");
    }
    let t = fresh.renderer.targets().expect("targets");
    let (w, h) = t.cell_fg.size;
    let read = |tex: &rimedelve_render::passes::resources::Tex| {
        read_texture(&fresh.ctx.device, &fresh.ctx.queue, &tex.texture, w, h, 4).expect("readback")
    };
    let reference = (w as usize, h as usize, read(&t.cell_fg), read(&t.cell_bg));
    let (any, far) = cell_diff(&walked, &reference);
    println!(
        "FURNACE-KEY: after the walk {far} cells differ from a fresh render by more than 2 steps ({any} by any)"
    );
    assert_eq!(far, 0, "the cached static cube is stale");
}

/// The first frame is the settled picture. With the camera, the world and the clock still, the lit
/// plane and the cells of frames 0 to 7 equal frame 8's byte for byte, at every tier and in four
/// scenes. A first frame that lacked the torch's cube or the characters cube would show a light
/// that the next frames change, and the cell stage's smoothing history would carry that on for a
/// while as a flicker. The party by the brazier is the scene where the characters cube is on the
/// picture.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn every_frame_from_the_first_is_the_settled_picture_at_every_tier() {
    let scenes: [(&str, &str, &str); 4] = [
        ("proving", PROVING_LEVEL, "sdd"),
        ("courtyard", COURTYARD, ""),
        ("courtyard moved", COURTYARD, "aaaaaa"),
        ("courtyard brazier", COURTYARD, "wwwwwwwwwwwwd"),
    ];
    for (name, level, script) in scenes {
        for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
            let mut r = rig(level, script, (150, 53), CELL, None);
            r.s.renderer.set_shadow_tier(tier);
            let mut frames = Vec::new();
            for _ in 0..9 {
                r.frames(1, &none, &same);
                frames.push((lit_bytes(&r.s), r.cells()));
            }
            let settled = frames.pop().expect("nine frames");
            for (f, (lit, cells)) in frames.iter().enumerate() {
                // the raw half-float readback: the same length and the same bytes
                assert_eq!(lit.len(), settled.0.len(), "{name} {} frame {f}", tier.name);
                assert_eq!(
                    (cells.0, cells.1, cells.2.len(), cells.3.len()),
                    (
                        settled.1.0,
                        settled.1.1,
                        settled.1.2.len(),
                        settled.1.3.len()
                    ),
                    "{name} {} frame {f}: cell planes",
                    tier.name
                );
                let lit_off = lit.iter().zip(&settled.0).filter(|(a, b)| a != b).count();
                let (any, _) = cell_diff(cells, &settled.1);
                println!(
                    "COLD-START {name} {} frame {f}: {lit_off} lit values and {any} cells differ from the settled frame",
                    tier.name
                );
                assert_eq!(lit_off, 0, "{name} {} frame {f}: lit plane", tier.name);
                assert_eq!(any, 0, "{name} {} frame {f}: cells", tier.name);
            }
        }
    }
}

/// A frame whose casters do not fit one buffer draws no shadows and the schedule does not move:
/// after three such frames at the start, the cubes still arrive complete, in frames that hold the
/// cap (only a first frame may draw every cube at once, and that is not tried again), and the
/// picture settles to the one a renderer that was never refused gives, byte for byte. If the
/// schedule moved on, the furnace's static cube would count as complete with no face drawn, and
/// nothing would draw it again.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_frame_that_draws_no_shadows_leaves_the_schedule_where_it_was() {
    // the party by the brazier, so the furnace's static and characters cubes are on the picture
    let script = format!("{}d", "w".repeat(12));
    for tier in [shadow::FULL, shadow::REDUCED, shadow::LOW] {
        let mut reference = rig(COURTYARD, &script, (150, 53), CELL, None);
        reference.s.renderer.set_shadow_tier(tier);
        reference.frames(12, &none, &same);
        let want = lit_bytes(&reference.s);

        let mut unshadowed = rig(COURTYARD, &script, (150, 53), CELL, None);
        unshadowed.s.renderer.set_shadow_tier(tier);
        unshadowed.s.renderer.set_shadows(false);
        unshadowed.frames(1, &none, &same);
        let want_unshadowed = lit_bytes(&unshadowed.s);

        let mut r = rig(COURTYARD, &script, (150, 53), CELL, None);
        r.s.renderer.set_shadow_tier(tier);
        r.s.renderer.lighting_mut().set_caster_limit(Some(1024));
        for f in 0..3 {
            r.frames(1, &none, &same);
            assert_eq!(
                differing(&lit_bytes(&r.s), &want_unshadowed),
                0,
                "{} refused frame {f}: all shadow sampling is disabled",
                tier.name
            );
            let plan = r.s.renderer.lighting().plan();
            assert!(
                plan.torch.is_none() && plan.furnace_static.is_none() && plan.jobs.is_empty(),
                "{} refused frame {f}: no cube is published or drawn",
                tier.name
            );
            assert_eq!(
                r.s.renderer.stats().shadow.cube_faces,
                0,
                "{} {f}",
                tier.name
            );
        }
        r.s.renderer.lighting_mut().set_caster_limit(None);
        for f in 0..12 {
            r.frames(1, &none, &same);
            let faces = r.s.renderer.stats().shadow.cube_faces;
            assert!(
                faces <= tier.cap_faces,
                "{} frame {f} after the refusals: {faces} faces over the cap {}",
                tier.name,
                tier.cap_faces
            );
        }
        let got = lit_bytes(&r.s);
        assert_eq!(got.len(), want.len(), "{}", tier.name);
        let off = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        println!(
            "REFUSED-FRAMES {} tier: after 3 refused frames and 12 more, {off} lit bytes differ from a renderer never refused",
            tier.name
        );
        assert_eq!(off, 0, "{}: the picture settles to the same one", tier.name);
    }
}
