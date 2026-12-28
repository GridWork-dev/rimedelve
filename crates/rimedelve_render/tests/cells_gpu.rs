//! GPU readback tests of the cell stage: the shape fit, the world-locked history, the three tiers,
//! the lit-shape glyph source and the CPU reference. They need a real
//! graphics adapter and check nothing by default; the README says how to switch them on.
//!
//! The tests also print what they count, mostly in lines that start with `GLYPH-CHANGE`.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used)]

use rimedelve_assets::shape::{self, ZONES};
use rimedelve_game::{Game, PROVING_LEVEL, parse_level, parse_script, replay};
use rimedelve_render::capture::{CaptureError, capture_settled};
use rimedelve_render::passes::cell::{CALM_SCALE, WARMUP_FRAMES};
use rimedelve_render::passes::offscreen::SceneSource;
use rimedelve_render::passes::readback::{halves, read_texture};
use rimedelve_render::passes::tier::{FULL, LOW, REDUCED, Tier};
use rimedelve_render::passes::{SceneSession, resources::Tex};
use rimedelve_render::scene::GridCamera;
use rimedelve_render::scene::materials::{
    self, COL_BIAS, COL_CALM, COL_EDGE, COL_HI, COL_LINE_COUNT, COL_LO, CandTable, IRON, PAVING,
    SNOW_FIXED, SNOW_LIT, TIMBER, VocabTable,
};
use rimedelve_render::scene::snapshot::{MaterialPlan, tile_of};
use rimedelve_render::{CELL_SIZES, CellSize, DEFAULT_CELL_SIZE};

fn game(script: &str) -> Game {
    let level = parse_level(PROVING_LEVEL).expect("level parses");
    replay(level, &parse_script(script)).expect("replay").0
}

fn session(g: &Game, tier: Tier, cell: CellSize, plan: MaterialPlan) -> SceneSession {
    let mut s = SceneSession::new(g, tier, 150, 53, cell).expect("a scene session");
    s.set_material_plan(g, plan);
    s
}

const COURTYARD_FIXED: MaterialPlan = MaterialPlan::Courtyard { snow: SNOW_FIXED };
const COURTYARD_LIT: MaterialPlan = MaterialPlan::Courtyard { snow: SNOW_LIT };

fn draw_n(s: &mut SceneSession, g: &Game, cam: &GridCamera, n: u32) {
    for _ in 0..n {
        s.draw(g, cam).expect("frame");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellData {
    glyph: u16,
    ink: [u8; 3],
    bg: [u8; 3],
}

struct Planes {
    w: usize,
    h: usize,
    fg: Vec<u8>,
    bg: Vec<u8>,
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

fn read(s: &SceneSession, tex: &Tex, bytes: u32) -> Vec<u8> {
    read_texture(
        &s.ctx.device,
        &s.ctx.queue,
        &tex.texture,
        tex.size.0,
        tex.size.1,
        bytes,
    )
    .expect("readback")
}

fn planes(s: &SceneSession) -> Planes {
    let t = s.renderer.targets().expect("a frame was drawn");
    Planes {
        w: t.cell_fg.size.0 as usize,
        h: t.cell_fg.size.1 as usize,
        fg: read(s, &t.cell_fg, 4),
        bg: read(s, &t.cell_bg, 4),
    }
}

/// A cell's rule state: whether the tile it shows is lit now or only remembered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    Remembered,
    Live,
}

#[derive(Debug, Clone, Copy)]
struct Seen {
    material: u8,
    rule: Rule,
    glyph: u16,
    /// Within two cells of a figure (the party or an enemy): an outline against a figure moves
    /// with the figure, which is not light.
    near_figure: bool,
}

/// Marks every tile as seen, so a step of the walk never reveals geometry, and whether a cell is
/// live or remembered depends on the light alone.
fn all_seen(snap: &mut rimedelve_render::scene::FrameSnapshot) {
    for t in &mut snap.tiles {
        t[1] = 1;
    }
}

/// Per grid cell: what the frame shows of it, `None` for a blank or unseen cell.
fn rule_plane(s: &SceneSession) -> Vec<Option<Seen>> {
    let t = s.renderer.targets().expect("targets");
    let p = planes(s);
    let (cw, _) = t.pos.size;
    let pos = rimedelve_render::passes::readback::floats(&read(s, &t.pos, 16));
    let (gw, _) = t.normal.size;
    let normals = read(s, &t.normal, 4);
    let tiles_tex = s.renderer.tile_texture().expect("tiles");
    let tiles = read(s, tiles_tex, 4);
    let tw = tiles_tex.size.0 as usize;
    let ssx = s.renderer.tier().samples.0;
    let ssy = s.renderer.tier().samples.1;
    let mut out = vec![None; p.w * p.h];
    for r in 0..p.h {
        for c in 0..p.w {
            let at = (r * cw as usize + c) * 4;
            let flags = pos[at + 3];
            if flags < 0.5 {
                continue;
            }
            let packed = (flags + 0.5) as u32 - 1;
            let ref_i = packed & 127;
            let (sx, sy) = (c as u32 * ssx + ref_i % ssx, r as u32 * ssy + ref_i / ssx);
            let n4 = &normals[((sy * gw + sx) * 4) as usize..][..4];
            let n = oct_decode([f32::from(n4[0]) / 255.0, f32::from(n4[1]) / 255.0]);
            let (px, pz) = (pos[at] - n[0] * 0.01, pos[at + 2] - n[2] * 0.01);
            let (tx, ty) = tile_of(px, pz);
            let Ok(tx) = usize::try_from(tx) else {
                continue;
            };
            let Ok(ty) = usize::try_from(ty) else {
                continue;
            };
            let Some(texel) = tiles.get((ty * tw + tx) * 4..(ty * tw + tx) * 4 + 4) else {
                continue;
            };
            let (light, seen) = (texel[0], texel[1]);
            if seen == 0 {
                continue;
            }
            out[r * p.w + c] = Some(Seen {
                material: n4[2],
                rule: if light == 0 {
                    Rule::Remembered
                } else {
                    Rule::Live
                },
                glyph: p.cell(c, r).glyph,
                near_figure: false,
            });
        }
    }
    // mark the cells within two cells of a figure's cell
    let figures: Vec<(i32, i32)> = (0..p.h)
        .flat_map(|r| (0..p.w).map(move |c| (c, r)))
        .filter(|&(c, r)| {
            out[r * p.w + c]
                .is_some_and(|s| (materials::PARTY..=materials::ENEMY).contains(&s.material))
        })
        .map(|(c, r)| (c as i32, r as i32))
        .collect();
    for (fc, fr) in figures {
        for r in (fr - 2).max(0)..=(fr + 2).min(p.h as i32 - 1) {
            for c in (fc - 2).max(0)..=(fc + 2).min(p.w as i32 - 1) {
                if let Some(seen) = out[r as usize * p.w + c as usize].as_mut() {
                    seen.near_figure = true;
                }
            }
        }
    }
    out
}

fn oct_decode(e: [f32; 2]) -> [f32; 3] {
    let f = [e[0] * 2.0 - 1.0, e[1] * 2.0 - 1.0];
    let mut n = [f[0], f[1], 1.0 - f[0].abs() - f[1].abs()];
    let t = (-n[2]).max(0.0);
    n[0] += if n[0] >= 0.0 { -t } else { t };
    n[1] += if n[1] >= 0.0 { -t } else { t };
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    [n[0] / len, n[1] / len, n[2] / len]
}

fn vocab() -> rimedelve_assets::Vocabulary {
    materials::vocabulary().expect("glyphs.txt parses")
}

/// Whether material `m` is lit-shape: its glyph follows the lit picture. Every other material is
/// called fixed: its glyph comes from its own colour, so a change of light never changes it.
fn lit_shape(m: u8) -> bool {
    static LIT: std::sync::OnceLock<Vec<bool>> = std::sync::OnceLock::new();
    let lit = LIT.get_or_init(|| {
        let v = vocab();
        (0..=v.materials.len())
            .map(|i| u8::try_from(i).is_ok_and(|id| materials::is_lit_shape(&v, id)))
            .collect()
    });
    lit.get(usize::from(m)).copied().unwrap_or(false)
}

// ---- A pan changes no cell across tiers, zoom levels and materials ----------------------

/// One pan: (direction, changed cells, compared cells, misaligned control). The control counts the
/// cells that differ when the two frames are compared one column out of step.
type PanRow = (&'static str, usize, usize, usize);

/// The courtyard, plus a gallery that puts every material of the vocabulary in the frame: the
/// fourteen floor slabs nearest the party (seen, lit, not under it) take one material each, all but
/// the party's and the enemy's, in id order, and an enemy figure stands on the next slab. The
/// courtyard alone draws no floor or wall material and only one of the two snows, and its exit or
/// an enemy may be out of view. With the gallery in every frame a check can ask for all 16
/// materials.
///
/// With `enemy_twin` six more enemy figures stand on the slabs after the first. At a turned
/// orientation a figure can stand behind a wall; the twins keep the enemy's material in the frame.
fn gallery_twinned(snap: &mut rimedelve_render::scene::FrameSnapshot, enemy_twin: bool) {
    use rimedelve_render::scene::geometry::Inst;
    use rimedelve_render::scene::snapshot::{FIGURE_HEIGHT, SLAB, tile_of};
    let party = snap.instances[snap.party_instance.expect("the party's figure")].pos;
    let mut slabs: Vec<(f32, usize)> = (0..snap.static_len)
        .filter(|&i| snap.instances[i].scale[1] == SLAB)
        .filter(|&i| {
            let p = snap.instances[i].pos;
            let (tx, ty) = tile_of(p[0], p[2]);
            let (Ok(tx), Ok(ty)) = (usize::try_from(tx), usize::try_from(ty)) else {
                return false;
            };
            let texel = snap.tiles[ty * usize::from(snap.dims.0) + tx];
            texel[0] > 0 && texel[1] == 1
        })
        .map(|i| {
            let p = snap.instances[i].pos;
            ((p[0] - party[0]).powi(2) + (p[2] - party[2]).powi(2), i)
        })
        .filter(|(d, _)| *d > 0.25)
        .collect();
    slabs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ids = (1..=16_u8).filter(|m| *m != materials::PARTY && *m != materials::ENEMY);
    for (m, (_, i)) in ids.zip(slabs.iter()) {
        snap.instances[*i].mat = m;
    }
    let enemy_slab = slabs.get(14).expect("a slab for the enemy").1;
    let p = snap.instances[enemy_slab].pos;
    snap.figure_ids.push(0x7000);
    snap.instances.push(Inst::boxed(
        materials::ENEMY,
        128,
        [p[0], FIGURE_HEIGHT / 2.0, p[2]],
        [0.5, FIGURE_HEIGHT, 0.5],
    ));
    if enemy_twin {
        // six twins on the next six slabs, so at least one is in view from any side of a wall
        assert!(slabs.len() >= 21, "slabs for the enemy's twins");
        for (k, (_, slab)) in slabs.iter().skip(15).take(6).enumerate() {
            let p = snap.instances[*slab].pos;
            snap.figure_ids.push(0x7001 + k as u32);
            snap.instances.push(Inst::boxed(
                materials::ENEMY,
                128,
                [p[0], FIGURE_HEIGHT / 2.0, p[2]],
                [0.5, FIGURE_HEIGHT, 0.5],
            ));
        }
    }
}

/// The gallery without the enemy twins.
fn gallery(snap: &mut rimedelve_render::scene::FrameSnapshot) {
    gallery_twinned(snap, false);
}

/// The materials the frame shows, by the reference material the gather chose for each cell. The
/// grid's outer ring is left out: a pan moves part of it out of the comparison.
fn reference_materials(s: &SceneSession) -> Vec<u8> {
    let t = s.renderer.targets().expect("targets");
    let (w, h) = t.pos.size;
    let pos = rimedelve_render::passes::readback::floats(&read(s, &t.pos, 16));
    let mut ids = Vec::new();
    for r in 1..h.saturating_sub(1) {
        for c in 1..w.saturating_sub(1) {
            let flags = pos[((r * w + c) * 4 + 3) as usize];
            if flags >= 0.5 {
                let packed = (flags + 0.5) as u32 - 1;
                ids.push(((packed >> 7) & 255) as u8);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Pans one cell in each of eight directions from a settled frame. Returns one row per direction
/// and the materials the base frame shows.
///
/// With `fresh`, every frame compared is the first after a history reset. It has no previous glyph
/// and no smoothing, so its glyphs come from the scores alone, with a hash to break ties.
fn pan_changes(
    tier: Tier,
    cell: CellSize,
    plan: MaterialPlan,
    fresh: bool,
    orientation: rimedelve_render::scene::follow::Orientation,
) -> (Vec<PanRow>, Vec<u8>) {
    let g = game("");
    let mut s = session(&g, tier, cell, plan);
    let base = if orientation == rimedelve_render::scene::follow::Orientation::Deg0 {
        s.camera_for(&g)
    } else {
        s.camera_at_yaw(&g, rimedelve_render::scene::turn::Yaw::of(orientation))
    };
    // Every frame carries the gallery, so all 16 materials are in it. At a turned orientation a
    // figure can stand behind a wall, so there the gallery also has the enemy twins.
    let twin = orientation != rimedelve_render::scene::follow::Orientation::Deg0;
    let draw = |s: &mut SceneSession, cam: &GridCamera| {
        s.draw_edited(&g, cam, &|snap| gallery_twinned(snap, twin))
            .expect("frame");
    };
    for _ in 0..WARMUP_FRAMES + 3 {
        draw(&mut s, &base);
    }
    if fresh {
        s.renderer.reset_history();
        draw(&mut s, &base);
    }
    let p0 = planes(&s);
    let ids = reference_materials(&s);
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
        // each direction from the settled base: the moved frame is drawn once, from the
        // base's history, so what it shows is what the history shift reads. The scene is
        // static, so the history is the same fixed point after a moved frame and one base
        // frame puts the window back.
        if fresh {
            s.renderer.reset_history();
        } else {
            draw(&mut s, &base);
        }
        draw(&mut s, &base.panned(dx, dy));
        let p1 = planes(&s);
        let (mut changed, mut compared, mut control) = (0, 0, 0);
        for r in 0..p0.h as i32 {
            for c in 0..p0.w as i32 {
                let (c1, r1) = (c - dx, r + dy);
                if c1 < 0 || r1 < 0 || c1 >= p1.w as i32 || r1 >= p1.h as i32 {
                    continue;
                }
                compared += 1;
                if p0.cell(c as usize, r as usize) != p1.cell(c1 as usize, r1 as usize) {
                    changed += 1;
                }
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
    (out, ids)
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_pan_changes_no_cell_in_every_tier_zoom_direction_and_material() {
    check_static_cells_during_pan(
        rimedelve_render::scene::follow::Orientation::Deg0,
        &[FULL, REDUCED, LOW],
    );
}

// The same matrix at each of the other three resting orientations, one test for each orientation
// and tier, so that no single test runs for long. `g2` in the names stands for the rule of this
// section: a pan changes no cell.
macro_rules! check_pan_at {
    ($name:ident, $orientation:ident, $tier:ident) => {
        #[test]
        #[cfg_attr(
            not(feature = "gpu-tests"),
            ignore = "requires a graphics adapter; enable gpu-tests"
        )]
        fn $name() {
            check_static_cells_during_pan(
                rimedelve_render::scene::follow::Orientation::$orientation,
                &[$tier],
            );
        }
    };
}
check_pan_at!(static_cells_hold_at_deg90_in_the_full_tier, Deg90, FULL);
check_pan_at!(
    static_cells_hold_at_deg90_in_the_reduced_tier,
    Deg90,
    REDUCED
);
check_pan_at!(static_cells_hold_at_deg90_in_the_low_tier, Deg90, LOW);
check_pan_at!(static_cells_hold_at_deg180_in_the_full_tier, Deg180, FULL);
check_pan_at!(
    static_cells_hold_at_deg180_in_the_reduced_tier,
    Deg180,
    REDUCED
);
check_pan_at!(static_cells_hold_at_deg180_in_the_low_tier, Deg180, LOW);
check_pan_at!(static_cells_hold_at_deg270_in_the_full_tier, Deg270, FULL);
check_pan_at!(
    static_cells_hold_at_deg270_in_the_reduced_tier,
    Deg270,
    REDUCED
);
check_pan_at!(static_cells_hold_at_deg270_in_the_low_tier, Deg270, LOW);

fn check_static_cells_during_pan(
    orientation: rimedelve_render::scene::follow::Orientation,
    tiers: &[Tier],
) {
    let at = if orientation == rimedelve_render::scene::follow::Orientation::Deg0 {
        String::new()
    } else {
        format!(" at {orientation:?}")
    };
    let all: Vec<u8> = (1..=16).collect();
    let mut total = 0;
    for tier in tiers.iter().copied() {
        for cell in CELL_SIZES {
            for plan in [COURTYARD_LIT, COURTYARD_FIXED] {
                for fresh in [false, true] {
                    let (rows, ids) = pan_changes(tier, cell, plan, fresh, orientation);
                    // every one of the 16 materials is in this tier's frame at this zoom (not a
                    // union over the matrix: a material missing at one zoom fails here)
                    assert_eq!(
                        ids, all,
                        "{} {}x{} {}: the frame holds materials {ids:?}",
                        tier.name, cell.w, cell.h, fresh
                    );
                    for (name, changed, compared, control) in rows {
                        println!(
                            "GLYPH-CHANGE gpu pan {name} {} {}x{} {} {}{at}: {changed} of {compared} cells changed (misaligned control: {control})",
                            tier.name,
                            cell.w,
                            cell.h,
                            if plan == COURTYARD_LIT {
                                "snow-lit"
                            } else {
                                "snow-fixed"
                            },
                            if fresh { "no history" } else { "with history" },
                        );
                        assert!(compared > 6000, "a pan compares most of the grid");
                        assert!(
                            control > 100,
                            "the comparison can fail: a misaligned pan changes {control} cells"
                        );
                        total += changed;
                    }
                }
            }
        }
    }
    println!("GLYPH-CHANGE gpu pan total over every tier, zoom, direction{at}: {total}");
    assert_eq!(total, 0);
}

/// Frames per move in a torch walk, or five moves per second.
const STEP_EVERY: u32 = 6;

/// The proving level with every tile seen, the slab at tile (6, 5) of material `slab_mat` (a fixed
/// one) and, with `figure`, an enemy standing on it. Leaving the figure out stands for an enemy
/// that went dark: no enemy is drawn on a tile without light.
fn with_enemy(snap: &mut rimedelve_render::scene::FrameSnapshot, slab_mat: u8, figure: bool) {
    use rimedelve_render::scene::geometry::Inst;
    use rimedelve_render::scene::snapshot::{FIGURE_HEIGHT, SLAB, tile_centre};
    all_seen(snap);
    let slab = tile_centre(6, 5, -SLAB / 2.0);
    for i in &mut snap.instances[..snap.static_len] {
        if i.pos == slab {
            i.mat = slab_mat;
        }
    }
    if figure {
        snap.figure_ids.push(7);
        snap.instances.push(Inst::boxed(
            materials::ENEMY,
            128,
            tile_centre(6, 5, FIGURE_HEIGHT / 2.0),
            [0.5, FIGURE_HEIGHT, 0.5],
        ));
    }
}

/// An enemy that is drawn for a while and then is not (it went dark) leaves the cells it covered
/// with what a fresh session draws there. The zone kind alone cannot tell the two surfaces apart
/// (a figure and a fixed or remembered cell are both kind 0), so the history is also keyed to the
/// material: otherwise the enemy's zones would fade out over about 20 frames, and the hold bonus
/// could keep the enemy's glyph.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_figure_that_goes_dark_leaves_what_a_fresh_session_draws() {
    // the material under the enemy: several fixed ones, because the fit engages on some and not on
    // others (a flat albedo never reaches the spread gate, so its glyph does not read the history)
    let fixed = [
        materials::FLOOR,
        materials::WALL,
        PAVING,
        materials::GROUND,
        TIMBER,
        materials::CLOTH,
        IRON,
        SNOW_FIXED,
    ];
    let (mut compared_all, mut differ_all) = (0, 0);
    for (tier, slab_mat) in [FULL, REDUCED]
        .into_iter()
        .flat_map(|t| fixed.into_iter().map(move |m| (t, m)))
    {
        let g = game("");
        let mut s = session(&g, tier, DEFAULT_CELL_SIZE, COURTYARD_LIT);
        let cam = s.camera_for(&g);
        for _ in 0..WARMUP_FRAMES + 2 {
            s.draw_edited(&g, &cam, &|sn| with_enemy(sn, slab_mat, true))
                .expect("frame");
        }
        let covered: Vec<usize> = rule_plane(&s)
            .iter()
            .enumerate()
            .filter(|(_, c)| c.is_some_and(|c| c.material == materials::ENEMY))
            .map(|(i, _)| i)
            .collect();
        assert!(!covered.is_empty(), "the enemy is on screen");
        s.draw_edited(&g, &cam, &|sn| with_enemy(sn, slab_mat, false))
            .expect("frame");
        let after = rule_plane(&s);
        let mut fresh = session(&g, tier, DEFAULT_CELL_SIZE, COURTYARD_LIT);
        fresh
            .draw_edited(&g, &cam, &|sn| with_enemy(sn, slab_mat, false))
            .expect("frame");
        let reference = rule_plane(&fresh);
        let w = cam.grid_cells().0 as usize;
        let (mut compared, mut differ, mut exposed_differ) = (0, 0, 0);
        for (i, (a, b)) in after.iter().zip(&reference).enumerate() {
            let (Some(a), Some(b)) = (a, b) else { continue };
            // a lit-shape cell near the enemy's shadow has a different lit picture and so a
            // different glyph with or without history; only fixed and remembered cells are held
            // to a fresh session's glyph
            if lit_shape(a.material) && a.rule == Rule::Live {
                continue;
            }
            // A cell within two steps of the enemy's was partly covered by it (the box is 1.2 m
            // tall, so its silhouette spills past the cells it fronts): its raw zones changed
            // with the enemy's leaving, and smoothing eases such a change in by design (it is no
            // change of surface or visibility). Only the cells the enemy covered, whose surface
            // changed, and the cells farther off, whose input did not change, are held exact.
            let ring = covered.iter().any(|&c| {
                let dx = (c % w).abs_diff(i % w);
                let dy = (c / w).abs_diff(i / w);
                dx.max(dy) <= 2
            });
            if ring && !covered.contains(&i) {
                continue;
            }
            compared += 1;
            if a.glyph != b.glyph || a.material != b.material {
                differ += 1;
                exposed_differ += usize::from(covered.contains(&i));
            }
        }
        println!(
            "GLYPH-CHANGE gpu figure goes dark {} over material {slab_mat}: {} cells were the enemy; {differ} of {compared} fixed or remembered cells differ from a fresh session ({exposed_differ} of the enemy's)",
            tier.name,
            covered.len()
        );
        assert!(compared > 2000, "{compared} cells");
        compared_all += compared;
        differ_all += differ;
    }
    assert!(compared_all > 30_000);
    assert_eq!(
        differ_all, 0,
        "a cell a figure left keeps glyphs a fresh session would not draw"
    );
}

/// The glyph of every cell of the last frame, for comparing two frames of one session.
fn glyphs(s: &SceneSession) -> Vec<u16> {
    let p = planes(s);
    (0..p.h)
        .flat_map(|r| (0..p.w).map(move |c| (c, r)))
        .map(|(c, r)| p.cell(c, r).glyph)
        .collect()
}

/// After an event (a step, say) the game window draws frames until the picture is settled, so the
/// picture it shows is the one a later redraw shows, and a redraw with nothing changed draws one
/// frame and changes no glyph. Walks the proving level's corridor one step at a time through
/// `draw_settled`, which draws as the window does.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn an_event_frame_is_drawn_until_settled_and_a_redraw_changes_no_glyph() {
    use rimedelve_render::passes::scene_view::SETTLE_CAP;
    let level = parse_level(PROVING_LEVEL).expect("level");
    let mut g = Game::new(level).expect("game");
    let mut s = session(&g, FULL, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    let cam = s.camera_for(&g);
    s.draw_settled(&g, &cam).expect("first frame");
    assert!(s.renderer.settled());
    let (mut most, mut repeat_changes) = (0, 0);
    for cmd in parse_script("sssssdddd") {
        g.apply(cmd);
        let cam = s.camera_for(&g);
        let frames = s.draw_settled(&g, &cam).expect("event frame");
        most = most.max(frames);
        assert_eq!(frames, WARMUP_FRAMES, "an event settles in the warm-up");
        assert!(s.renderer.settled());
        let shown = glyphs(&s);
        // a redraw with nothing changed: one frame, the same glyphs (the swap chain gets a
        // picture; the zones blend by nothing)
        assert_eq!(s.draw_settled(&g, &cam).expect("repeat"), 1);
        repeat_changes += glyphs(&s)
            .iter()
            .zip(&shown)
            .filter(|(a, b)| a != b)
            .count();
        draw_n(&mut s, &g, &cam, 5);
        repeat_changes += glyphs(&s)
            .iter()
            .zip(&shown)
            .filter(|(a, b)| a != b)
            .count();
    }
    println!(
        "GLYPH-CHANGE gpu event frames: most frames drawn for an event {most} (cap {SETTLE_CAP}); glyphs changed by redraws with no change: {repeat_changes}"
    );
    assert!(most < SETTLE_CAP, "the cap is never reached on the walk");
    assert_eq!(repeat_changes, 0);
    // the fixed and remembered glyphs are a fresh session's
    let rules = rule_plane(&s);
    let cam = s.camera_for(&g);
    let mut fresh = session(&g, FULL, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    fresh.draw_settled(&g, &cam).expect("fresh frame");
    let reference = rule_plane(&fresh);
    let (mut compared, mut differ, mut lit_differ, mut lit_compared) = (0, 0, 0, 0);
    for (a, b) in rules.iter().zip(&reference) {
        let (Some(a), Some(b)) = (a, b) else { continue };
        let moved = a.material != b.material || a.glyph != b.glyph;
        if lit_shape(a.material) && a.rule == Rule::Live {
            lit_compared += 1;
            lit_differ += usize::from(moved);
        } else {
            compared += 1;
            differ += usize::from(moved);
        }
    }
    println!(
        "GLYPH-CHANGE gpu event frames against a fresh session: fixed and remembered {differ} of {compared} cells differ; live lit-shape {lit_differ} of {lit_compared} (these may differ: the hold bonus, or the rule below the spread gate, can keep an earlier glyph)"
    );
    assert!(compared > 2000);
    assert_eq!(differ, 0);
    // the control: one frame per event leaves a picture that later frames still change
    let level = parse_level(PROVING_LEVEL).expect("level");
    let mut g = Game::new(level).expect("game");
    let mut s = session(&g, FULL, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    let cam = s.camera_for(&g);
    s.draw_settled(&g, &cam).expect("first frame");
    let mut unsettled_changes = 0;
    for cmd in parse_script("sssss") {
        g.apply(cmd);
        let cam = s.camera_for(&g);
        s.draw(&g, &cam).expect("one frame");
        let shown = glyphs(&s);
        draw_n(&mut s, &g, &cam, WARMUP_FRAMES);
        unsettled_changes += glyphs(&s)
            .iter()
            .zip(&shown)
            .filter(|(a, b)| a != b)
            .count();
    }
    println!(
        "GLYPH-CHANGE gpu event frames control: one frame per event, then {WARMUP_FRAMES} more with no change: {unsettled_changes} glyphs changed"
    );
    assert!(
        unsettled_changes > 0,
        "the control can fail: an unsettled frame moves"
    );
}

/// A camera at an extreme lattice origin (a saturated focus) is refused with an error and never
/// panics, and the next ordinary frame draws. A camera at the edge of the range still draws.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_camera_at_an_extreme_origin_never_panics_and_the_next_frame_draws() {
    let g = game("");
    let mut s = session(&g, FULL, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    let base = s.camera_for(&g);
    draw_n(&mut s, &g, &base, 2);
    for (x0, y0) in [
        (i32::MIN, 0),
        (i32::MAX, 0),
        (0, i32::MIN),
        (0, i32::MAX),
        (i32::MIN, i32::MAX),
        (i32::MAX, i32::MIN),
        (i32::MIN + 1, i32::MAX - 1),
    ] {
        let cam = GridCamera { x0, y0, ..base };
        let outcome = s.draw(&g, &cam);
        println!("extreme camera ({x0}, {y0}): {outcome:?}");
        assert!(
            outcome.is_err_and(|e| e.contains("too far")),
            "an out-of-range camera is refused by name"
        );
        s.draw(&g, &base).expect("an ordinary frame after it");
    }
    // the edge of the range still draws, with no history to read (it is a jump)
    let edge = GridCamera {
        x0: rimedelve_render::scene::camera::MAX_LATTICE as i32,
        y0: -(rimedelve_render::scene::camera::MAX_LATTICE as i32),
        ..base
    };
    assert!(edge.in_range());
    s.draw(&g, &edge).expect("the edge of the range draws");
    s.draw(&g, &base).expect("and back");
}

// ---- clarity, history and the settled flag ----------------------------------------------------

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn clarity_changes_colour_never_a_glyph() {
    let g = game("");
    let mut on = session(&g, FULL, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    let off_tier = Tier {
        clarity: false,
        ..FULL
    };
    let mut off = session(&g, off_tier, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    let cam = on.camera_for(&g);
    draw_n(&mut on, &g, &cam, WARMUP_FRAMES + 2);
    draw_n(&mut off, &g, &cam, WARMUP_FRAMES + 2);
    let (a, b) = (planes(&on), planes(&off));
    let (mut glyph_diff, mut colour_diff) = (0, 0);
    for r in 0..a.h {
        for c in 0..a.w {
            let (x, y) = (a.cell(c, r), b.cell(c, r));
            glyph_diff += usize::from(x.glyph != y.glyph);
            colour_diff += usize::from(x.ink != y.ink || x.bg != y.bg);
        }
    }
    println!(
        "GLYPH-CHANGE gpu clarity on vs off: {glyph_diff} of {} glyphs differ; the pixels differ (control)",
        a.w * a.h
    );
    assert_eq!(glyph_diff, 0, "clarity never changes a glyph");
    // the cell colours are the decide pass's and are equal; the gain acts in the final draw,
    // so the control is the final picture
    assert_eq!(colour_diff, 0);
    let (pa, pb) = (
        on.read_pixels().expect("px"),
        off.read_pixels().expect("px"),
    );
    assert_ne!(
        pa, pb,
        "clarity changes some pixels, or the test proves nothing"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn history_is_unsettled_until_it_warms_and_a_capture_before_that_fails() {
    let g = game("");
    let s = session(&g, FULL, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    let mut source = SceneSource {
        session: s,
        game: g,
        camera: None,
    };
    match capture_settled(&mut source, WARMUP_FRAMES - 1) {
        Err(CaptureError::NotSettled { rendered }) => assert_eq!(rendered, WARMUP_FRAMES - 1),
        other => panic!("a capture before the history warms must fail, got {other:?}"),
    }
    // the source keeps the history of the refused capture, so reset it first: this capture then
    // needs the whole warm-up, and asks for two frames more
    source.session.renderer.reset_history();
    let got = capture_settled(&mut source, WARMUP_FRAMES + 2).expect("settled capture");
    println!(
        "HISTORY settled after {} frames (asked {})",
        got.settled_after, got.rendered
    );
    assert_eq!(got.settled_after, WARMUP_FRAMES);
    // a reset makes it unsettled again
    source.session.renderer.reset_history();
    assert!(!source.session.renderer.settled());
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_warm_up_is_long_enough_for_the_picture_to_stop_changing() {
    // a lit-shape scene whose torch changes between the first frame and the second: the
    // history converges, and from the warm-up on the picture does not change
    let g0 = game("");
    let g1 = game("dd");
    let mut s = session(&g0, FULL, DEFAULT_CELL_SIZE, COURTYARD_LIT);
    let cam = s.camera_for(&g0);
    draw_n(&mut s, &g0, &cam, 1);
    let first = planes(&s);
    for _ in 0..WARMUP_FRAMES {
        s.draw(&g1, &cam).expect("frame");
    }
    let a = planes(&s);
    s.draw(&g1, &cam).expect("frame");
    let b = planes(&s);
    let moved = (0..a.h)
        .flat_map(|r| (0..a.w).map(move |c| (c, r)))
        .filter(|&(c, r)| first.cell(c, r).glyph != a.cell(c, r).glyph)
        .count();
    let after = (0..a.h)
        .flat_map(|r| (0..a.w).map(move |c| (c, r)))
        .filter(|&(c, r)| a.cell(c, r) != b.cell(c, r))
        .count();
    println!(
        "HISTORY the scene changed {moved} glyphs; {after} cells differ between frame {WARMUP_FRAMES} and the next"
    );
    assert!(moved > 0, "the scene did change");
    assert_eq!(after, 0, "settled frames are stable");
}

// ---- the fonts ---------------------------------------------------------------------------

// ---- the CPU reference against the GPU, on a real frame ------------------------------------

fn hash3(x: i32, y: i32, z: i32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca6b)
        ^ (z as u32).wrapping_mul(0xc2b2_ae35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    h
}

/// Re-decides every cell of the last frame on the CPU, from the smoothed zones the GPU wrote,
/// with `rimedelve_assets::shape::choose_with_hold`, and compares the glyph. Returns (compared,
/// mismatched, fit cells, held cells).
fn parity(
    tier: Tier,
    plan: MaterialPlan,
    cell: CellSize,
    script: &str,
    fresh: bool,
) -> (usize, usize, usize, usize) {
    let g = game(script);
    let mut s = session(&g, tier, cell, plan);
    let cam = s.camera_for(&g);
    draw_n(&mut s, &g, &cam, WARMUP_FRAMES);
    if fresh {
        // no history for the frame compared: its glyphs come from the scores and the tie hash alone
        s.renderer.reset_history();
    }
    // one more frame, with the previous frame's cells held for the hold bonus
    let before = planes(&s);
    s.draw(&g, &cam).expect("frame");
    let r = parity_check(&s, tier, &cam, &before);
    (r.compared, r.mismatched, r.fits, r.held)
}

/// What one frame's comparison with the CPU reference found.
///
/// The gate, here and below, is the least difference between a cell's brightest and darkest zone at
/// which a shape is fitted. Below it a cell draws its first guess (the glyph a hash picks from its
/// weight level's) or keeps its last glyph.
#[derive(Default, Clone, Copy)]
struct ParityCounts {
    compared: usize,
    mismatched: usize,
    fits: usize,
    held: usize,
    /// Below the gate, a lit-shape cell with history whose last glyph is a candidate and is not
    /// the first guess: the reference keeps it.
    kept: usize,
    /// Below the gate, a lit-shape cell with history whose last glyph is not a candidate of the
    /// current level: the reference draws the first guess.
    not_candidate: usize,
}

/// Compares the last frame drawn with the CPU reference, given the cell planes of the frame
/// before it (the camera has not moved between them, so the grids line up).
fn parity_check(s: &SceneSession, tier: Tier, cam: &GridCamera, before: &Planes) -> ParityCounts {
    let now = planes(s);
    let t = s.renderer.targets().expect("targets");
    let stage = s.renderer.cell_stage();
    let (sa, sb) = stage.smoothed().expect("smoothed zones");
    let za = halves(&read(s, sa, 8));
    let zb = halves(&read(s, sb, 8));
    let pos = rimedelve_render::passes::readback::floats(&read(s, &t.pos, 16));
    let lit = halves(&read(s, &t.lit, 8));
    let (lw, _) = t.lit.size;
    let table = stage.font_table().expect("font table");
    let vocab_file = vocab();
    let vt = VocabTable::build(&vocab_file);
    let cands = CandTable::build(&vocab_file, tier.fit_levels as usize);
    let (ssx, ssy) = tier.samples;
    let origin = (cam.x0 - 1, cam.y0 + 1);
    let mut out = ParityCounts::default();
    for r in 0..now.h {
        for c in 0..now.w {
            let at = (r * now.w + c) * 4;
            let flags = pos[at + 3];
            if flags < 0.5 {
                continue;
            }
            let packed = (flags + 0.5) as u32 - 1;
            let (ref_i, matr) = (packed & 127, ((packed >> 7) & 255) as u8);
            let (is_edge, edge_kind) = ((packed >> 15) & 1 == 1, ((packed >> 17) & 7) as usize);
            let (sx, sy) = (c as u32 * ssx + ref_i % ssx, r as u32 * ssy + ref_i / ssx);
            let lit_a = lit[((sy * lw + sx) * 4 + 3) as usize];
            if lit_a < 0.125 {
                continue;
            }
            let zones = [
                za[at],
                za[at + 1],
                za[at + 2],
                za[at + 3],
                zb[at],
                zb[at + 1],
            ];
            // the zone tag (smooth.wgsl): bit 0 the zone kind, bit 1 seeded; the rest the
            // material and visibility. `kind` is the zone kind, 0 or 1, plus 2 if seeded.
            let (mean_alb, tag) = (zb[at + 2], zb[at + 3] as u32);
            let kind = (tag & 1) as f32 + (tag & 2) as f32;
            let col = |m: usize| f32::from(vt.column(matr, m));
            let (lo, hi) = (
                col(COL_LO) / 1000.0,
                (col(COL_HI) / 1000.0).max(col(COL_LO) / 1000.0 + 0.001),
            );
            let bias = col(COL_BIAS) as i32 - 8;
            let level = ((((mean_alb - lo) / (hi - lo)).clamp(0.0, 0.999) * 8.0).floor() as i32
                + bias)
                .clamp(0, 7) as usize;
            let h = hash3(origin.0 + c as i32, origin.1 - r as i32, i32::from(matr));
            let mut glyph = vt.glyph(matr, level, (h & 7) as usize);
            if tier.glyph_choice == rimedelve_render::passes::tier::GlyphChoice::Fit && !is_edge {
                let spread = zones.iter().copied().fold(f32::MIN, f32::max)
                    - zones.iter().copied().fold(f32::MAX, f32::min);
                let calm = col(COL_CALM) / 1000.0;
                if spread >= shape::MIN_SPREAD * (1.0 + CALM_SCALE * calm) {
                    let list = cands.list(matr, level);
                    let prev = (kind < 1.5).then(|| before.cell(c, r).glyph);
                    let zs: [f32; ZONES] = zones;
                    let hold = if kind > 0.5 {
                        rimedelve_render::passes::cell::LIT_HOLD_BONUS
                    } else {
                        shape::HOLD_BONUS
                    };
                    if let Some(choice) =
                        shape::choose_with_hold(&table.shapes, &zs, list, prev, h, hold)
                    {
                        glyph = choice.glyph;
                        out.fits += 1;
                        out.held += usize::from(choice.held);
                    }
                } else if kind > 0.5 && kind < 1.5 {
                    // below the gate a lit-shape cell with history keeps its last glyph while it
                    // is one of the current level's candidates
                    let last = before.cell(c, r).glyph;
                    if cands.list(matr, level).contains(&last) {
                        out.kept += usize::from(last != glyph);
                        glyph = last;
                    } else {
                        out.not_candidate += 1;
                    }
                }
            }
            if is_edge && vt.column(matr, COL_LINE_COUNT) > 0 {
                let k = if edge_kind >= 1 { edge_kind } else { 5 };
                glyph = vt.column(matr, COL_EDGE + k - 1);
            }
            out.compared += 1;
            if now.cell(c, r).glyph != glyph {
                out.mismatched += 1;
            }
        }
    }
    out
}

/// The CPU reference against the GPU on every frame of a walk, the camera held, so the last glyph
/// of a lit-shape cell below the gate is often not its first guess. A shader that took the first
/// guess below the gate, or kept the last glyph without the candidate test, disagrees with the
/// reference here; the static frames of the next test cannot tell.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_decide_pass_agrees_with_the_cpu_reference_through_a_walk() {
    let mut not_candidate_all = 0;
    for tier in [FULL, REDUCED] {
        let level = parse_level(PROVING_LEVEL).expect("level");
        let mut g = Game::new(level).expect("game");
        let mut s = session(&g, tier, DEFAULT_CELL_SIZE, COURTYARD_LIT);
        let cmds = parse_script(&format!("sssss{}", "d".repeat(24)));
        let cam = s.camera_for(&g);
        for _ in 0..WARMUP_FRAMES {
            s.draw_edited(&g, &cam, &all_seen).expect("frame");
        }
        let mut total = ParityCounts::default();
        for frame in 0..48u32 {
            if frame % STEP_EVERY == 0 && ((frame / STEP_EVERY) as usize) < cmds.len() {
                g.apply(cmds[(frame / STEP_EVERY) as usize]);
            }
            let before = planes(&s);
            s.draw_edited(&g, &cam, &all_seen).expect("frame");
            let r = parity_check(&s, tier, &cam, &before);
            total.compared += r.compared;
            total.mismatched += r.mismatched;
            total.fits += r.fits;
            total.held += r.held;
            total.kept += r.kept;
            total.not_candidate += r.not_candidate;
        }
        println!(
            "PARITY walk {}: {} cells compared over 48 frames, {} fitted, {} held, {} below the gate with a kept last glyph that is not the first guess, {} whose last glyph is not a candidate, {} mismatches against the CPU reference",
            tier.name,
            total.compared,
            total.fits,
            total.held,
            total.kept,
            total.not_candidate,
            total.mismatched
        );
        assert!(total.compared > 100_000);
        assert!(
            total.kept > 100,
            "the walk meets {} kept glyphs that differ from the first guess",
            total.kept
        );
        assert_eq!(
            total.mismatched, 0,
            "{}: the GPU and the reference disagree",
            tier.name
        );

        // the negative case: a figure leaves, and some cells below the gate meet a last glyph
        // that is not a candidate of their level, which the reference (and so the shader) must
        // not keep
        let g = game("");
        let mut s = session(&g, tier, DEFAULT_CELL_SIZE, COURTYARD_LIT);
        let cam = s.camera_for(&g);
        for _ in 0..WARMUP_FRAMES + 2 {
            s.draw_edited(&g, &cam, &gallery_with(true)).expect("frame");
        }
        let mut left = ParityCounts::default();
        for _ in 0..12 {
            let before = planes(&s);
            s.draw_edited(&g, &cam, &gallery_with(false))
                .expect("frame");
            let r = parity_check(&s, tier, &cam, &before);
            left.mismatched += r.mismatched;
            left.not_candidate += r.not_candidate;
            left.kept += r.kept;
        }
        println!(
            "PARITY figure leaves {}: {} below the gate with a last glyph that is not a candidate, {} kept, {} mismatches against the CPU reference",
            tier.name, left.not_candidate, left.kept, left.mismatched
        );
        assert_eq!(
            left.mismatched, 0,
            "{}: the GPU and the reference disagree after a figure left",
            tier.name
        );
        not_candidate_all += left.not_candidate;
    }
    assert!(
        not_candidate_all > 0,
        "the negative case is not met: no last glyph outside the candidates"
    );
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_decide_pass_agrees_with_the_cpu_reference_on_real_frames() {
    let mut total = (0, 0, 0, 0);
    let mut fresh_fitted = 0;
    for fresh in [false, true] {
        for (tier, cell, script) in [
            (FULL, DEFAULT_CELL_SIZE, ""),
            (FULL, CELL_SIZES[0], "sssss"),
            (FULL, CELL_SIZES[3], "sd"),
            (REDUCED, DEFAULT_CELL_SIZE, ""),
            (LOW, DEFAULT_CELL_SIZE, ""),
        ] {
            let r = parity(tier, COURTYARD_LIT, cell, script, fresh);
            println!(
                "PARITY {} {}x{} {}: {} cells compared, {} fitted, {} held, {} glyph mismatches against the CPU reference",
                tier.name,
                cell.w,
                cell.h,
                if fresh { "no history" } else { "with history" },
                r.0,
                r.2,
                r.3,
                r.1
            );
            if fresh {
                assert_eq!(r.3, 0, "a cell with no history holds nothing");
                fresh_fitted += r.2;
            }
            total = (total.0 + r.0, total.1 + r.1, total.2 + r.2, total.3 + r.3);
        }
    }
    assert!(
        fresh_fitted > 2000,
        "the best-score and hash path was compared on {fresh_fitted} cells"
    );
    assert!(total.0 > 40_000);
    assert!(total.2 > 4000, "the fit engaged on {} cells", total.2);
    // Exact: no mismatch on any frame drawn here. (On another GPU f32 rounding could carry a score
    // across the 1e-5 tie cutoff, and this would fail with a shader that is not wrong.)
    assert_eq!(
        total.1, 0,
        "{} of {} cells disagree with the CPU reference",
        total.1, total.0
    );
}

/// The gallery with every tile seen. Without `figure` its enemy is taken out again, as if it had
/// left. A figure that leaves turns the cells it outlined from edge cells into ordinary ones and
/// changes the level of the cells it partly covered, so a lit-shape cell below the gate meets a
/// last glyph that is not one of its level's candidates.
fn gallery_with(figure: bool) -> impl Fn(&mut rimedelve_render::scene::FrameSnapshot) {
    move |sn| {
        all_seen(sn);
        gallery(sn);
        if !figure {
            sn.instances.pop();
            sn.figure_ids.pop();
        }
    }
}
