//! GPU readback tests of the quarter turn: how many glyphs change from frame to frame, the re-lock
//! (the first frame at rest after a turn, drawn with no history), four turns that end where they
//! began, the steady picture after a turn, and an enemy in the dark, which must not change a byte
//! at any orientation or during a turn. They need a real graphics adapter and check
//! nothing by default; the README says how to switch them on.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used)]

mod support;

use rimedelve_game::Game;
use rimedelve_render::CellSize;
use rimedelve_render::passes::SceneSession;
use rimedelve_render::passes::tier::{FULL, LOW, REDUCED, Tier};
use rimedelve_render::scene::follow::{Orientation, camera_snapped_at_yaw};
use rimedelve_render::scene::materials::SNOW_FIXED;
use rimedelve_render::scene::snapshot::MaterialPlan;
use rimedelve_render::scene::turn::{TURN_DURATION_S, Turn, TurnDir, Yaw};
use rimedelve_render::world_view::PANEL_ROWS;
use support::planes::{Frame, all_seen, frame, game};

/// The fixed timestep of the turn tests: 1/60 s, so a 0.5 s turn is 30 frames.
const DT: f32 = 1.0 / 60.0;
/// Resting frames drawn before a turn, so the picture is settled (the renderer asks for 20).
const WARM: u32 = 25;
const COURTYARD: MaterialPlan = MaterialPlan::Courtyard { snow: SNOW_FIXED };
const C8: CellSize = CellSize { w: 8, h: 16 };

fn session(g: &Game, tier: Tier, cell: CellSize) -> SceneSession {
    let mut s = SceneSession::new(g, tier, 150, 53, cell).expect("a scene session");
    s.set_material_plan(g, COURTYARD);
    s.renderer.set_frame_dt(DT);
    s
}

/// The turn and the same snapped camera the window draws about its pivot.
struct CameraRig {
    pivot: [f32; 3],
    turn: Turn,
}

impl CameraRig {
    fn new(pivot: [f32; 3]) -> Self {
        Self {
            pivot,
            turn: Turn::new(Orientation::Deg0, TURN_DURATION_S),
        }
    }

    fn update(&mut self, pivot: [f32; 3], dt: f32) {
        self.pivot = pivot;
        self.turn.step(dt);
    }

    fn request_turn(&mut self, dir: TurnDir) -> bool {
        self.turn.request(dir)
    }

    fn cut_to(&mut self, orientation: Orientation) {
        self.turn.cut(orientation);
    }

    fn turning(&self) -> bool {
        self.turn.active()
    }

    fn camera(&self, cell: CellSize, cols: u16, rows: u16) -> rimedelve_render::scene::GridCamera {
        camera_snapped_at_yaw(self.pivot, cell, cols, rows, self.turn.yaw())
    }
}

/// Draws one frame through `rig` at its yaw and reads it back.
fn step(s: &mut SceneSession, g: &Game, rig: &mut CameraRig, pivot: [f32; 3]) -> Frame {
    rig.update(pivot, DT);
    let (cols, rows) = s.grid;
    let cam = rig.camera(s.cell, cols, rows - PANEL_ROWS);
    s.draw_edited(g, &cam, &all_seen).expect("frame");
    frame(s, &cam)
}

/// What one frame of a turn changed against the frame before it.
#[derive(Debug, Clone, Copy)]
struct Stat {
    yaw: u16,
    any: usize,
    covered: usize,
}

/// Every frame of one turn, from the first turn frame to the re-lock frame, and the frames after.
struct Trace {
    turn: Vec<Stat>,
    after: Vec<Stat>,
    /// The last frame before the turn, and the last frame drawn (with no tail, the re-lock frame).
    first: Frame,
    last: Frame,
}

fn stat(before: &Frame, now: &Frame) -> Stat {
    let (_, any) = now.changes(before);
    Stat {
        yaw: now.camera.yaw.units(),
        any,
        covered: now.covered(),
    }
}

/// The world's origin: a focus there gives the same grid origin at every orientation, so a history
/// kept across a re-lock would be read at shift (0, 0) instead of falling off the texture, and the
/// re-lock tests can tell a kept history from a dropped one.
const ORIGIN: [f32; 3] = [0.0; 3];

/// Draws a quarter turn `dir` from a settled resting frame, then `tail` frames more.
fn run_turn(s: &mut SceneSession, g: &Game, rig: &mut CameraRig, dir: TurnDir, tail: u32) -> Trace {
    let pivot = rimedelve_render::passes::SceneView::pivot_of(g);
    run_turn_about(s, g, rig, pivot, dir, tail)
}

/// [`run_turn`] about `pivot`.
fn run_turn_about(
    s: &mut SceneSession,
    g: &Game,
    rig: &mut CameraRig,
    pivot: [f32; 3],
    dir: TurnDir,
    tail: u32,
) -> Trace {
    let mut prev = step(s, g, rig, pivot);
    for _ in 0..WARM {
        prev = step(s, g, rig, pivot);
    }
    let first = frame_clone(&prev);
    assert!(rig.request_turn(dir));
    let mut turn = Vec::new();
    while rig.turning() {
        let now = step(s, g, rig, pivot);
        turn.push(stat(&prev, &now));
        prev = now;
        assert!(turn.len() < 200, "the turn never ended");
    }
    let mut after = Vec::new();
    for _ in 0..tail {
        let now = step(s, g, rig, pivot);
        after.push(stat(&prev, &now));
        prev = now;
    }
    Trace {
        turn,
        after,
        first,
        last: prev,
    }
}

fn frame_clone(f: &Frame) -> Frame {
    Frame {
        w: f.w,
        h: f.h,
        fg: f.fg.clone(),
        bg: f.bg.clone(),
        pos: f.pos.clone(),
        material: f.material.clone(),
        zones: f.zones.clone(),
        camera: f.camera,
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_turn_moves_in_every_frame_and_ends_at_its_target() {
    let g = game("");
    let mut s = session(&g, FULL, C8);
    let mut rig = CameraRig::new(rimedelve_render::passes::SceneView::pivot_of(&g));
    let t = run_turn(&mut s, &g, &mut rig, TurnDir::Right, 6);
    assert_eq!(t.turn.len(), 30, "a half second at 60 Hz is 30 frames");
    // the yaw advances every frame and the last frame is the target orientation exactly
    for w in t.turn.windows(2) {
        assert!(
            w[1].yaw > w[0].yaw,
            "no frame without progress: {:?}",
            t.turn
        );
    }
    assert_eq!(t.last.camera.yaw, Yaw::of(Orientation::Deg90));
    assert!(
        t.turn.iter().all(|s| s.covered > 1000),
        "the picture is not empty"
    );
}

// ---- the re-lock, four turns home, steady after a turn ----------------------------------------

/// The cell planes and the smoothed zones of a frame as one byte vector, margin included.
fn bytes(f: &Frame) -> Vec<u8> {
    let mut v = f.fg.clone();
    v.extend_from_slice(&f.bg);
    // the smoothed zones too: they are the history the next frame reads, so a frame that kept a
    // turn's history differs here even where the glyphs happen to agree
    v.extend_from_slice(&f.zones);
    v
}

fn differing(a: &Frame, b: &Frame) -> usize {
    bytes(a)
        .iter()
        .zip(bytes(b).iter())
        .filter(|(x, y)| x != y)
        .count()
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_first_locked_frame_after_a_turn_is_a_fresh_render_at_that_orientation_in_every_tier() {
    let g = game("");
    // about the world's origin, where a kept history would be read at shift (0, 0): the equality
    // below fails if the re-lock does not drop the turn's history
    for tier in [FULL, REDUCED, LOW] {
        for dir in [TurnDir::Right, TurnDir::Left] {
            let mut s = session(&g, tier, C8);
            let mut rig = CameraRig::new(ORIGIN);
            let t = run_turn_about(&mut s, &g, &mut rig, ORIGIN, dir, 0);
            let target = dir.apply(Orientation::Deg0);
            assert_eq!(t.last.camera.yaw, Yaw::of(target));
            assert_eq!(
                (t.first.camera.x0, t.first.camera.y0),
                (t.last.camera.x0, t.last.camera.y0),
                "the same grid origin at both orientations"
            );
            // a fresh render: a new device, the camera cut to the orientation, one frame
            let mut fresh = session(&g, tier, C8);
            let mut rig2 = CameraRig::new(ORIGIN);
            rig2.cut_to(target);
            let f = step(&mut fresh, &g, &mut rig2, ORIGIN);
            let n = differing(&t.last, &f);
            // the two orientations are not the same picture, or the equality says nothing
            let apart = differing(&t.first, &f);
            println!(
                "GLYPH-CHANGE gpu relock {} {dir:?}: {n} differing bytes of {} (the locked frame against a fresh render at {target:?}; the start frame differs from it in {apart})",
                tier.name,
                bytes(&f).len()
            );
            assert!(apart > 1000, "{} {dir:?}: two different views", tier.name);
            assert!(f.covered() > 1000, "{} {dir:?}: not empty", tier.name);
            assert_eq!(n, 0, "{} {dir:?}", tier.name);
        }
    }
}

/// A cut (no turn) from a settled orientation to another draws a frame equal to a fresh render at
/// the new one, because the history of the old orientation is thrown away; a stage that kept it
/// would blend in a picture a quarter turn off. The low tier keeps no history, so it is left out.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_cut_to_another_orientation_draws_a_fresh_frame_in_the_tiers_with_history() {
    let g = game("");
    // about the world's origin, for the reason the re-lock test gives
    for tier in [FULL, REDUCED] {
        let mut s = session(&g, tier, C8);
        let mut rig = CameraRig::new(ORIGIN);
        let mut before = step(&mut s, &g, &mut rig, ORIGIN);
        for _ in 0..=WARM {
            before = step(&mut s, &g, &mut rig, ORIGIN);
        }
        rig.cut_to(Orientation::Deg90);
        let cut = step(&mut s, &g, &mut rig, ORIGIN);
        assert_eq!(
            (before.camera.x0, before.camera.y0),
            (cut.camera.x0, cut.camera.y0),
            "the same grid origin at both orientations"
        );
        let mut fresh = session(&g, tier, C8);
        let mut rig2 = CameraRig::new(ORIGIN);
        rig2.cut_to(Orientation::Deg90);
        let f = step(&mut fresh, &g, &mut rig2, ORIGIN);
        let n = differing(&cut, &f);
        let apart = differing(&before, &f);
        println!(
            "GLYPH-CHANGE gpu cut {}: {n} differing bytes of {} (the frame after a cut to Deg90 against a fresh render; the frame before differs from it in {apart})",
            tier.name,
            bytes(&f).len()
        );
        assert!(apart > 1000, "{}: two different views", tier.name);
        assert_eq!(n, 0, "{}", tier.name);
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn four_turns_in_a_row_return_to_the_starting_frame_in_every_tier() {
    let g = game("");
    let pivot = rimedelve_render::passes::SceneView::pivot_of(&g);
    for tier in [FULL, REDUCED, LOW] {
        let mut s = session(&g, tier, C8);
        let mut rig = CameraRig::new(pivot);
        let mut first = None;
        let mut last = None;
        for turn in 0..4 {
            let t = run_turn(&mut s, &g, &mut rig, TurnDir::Right, 0);
            if turn == 0 {
                first = Some(frame_clone(&t.first));
            }
            last = Some(t.last);
        }
        let (first, last) = (first.expect("a first frame"), last.expect("a last frame"));
        assert_eq!(last.camera.yaw, Yaw::of(Orientation::Deg0));
        assert_eq!(last.camera, first.camera, "the same camera, bit for bit");
        // the planes only: the starting frame is settled and the last is a re-lock frame, so
        // their zone tags differ by the "seeded" bit though they are the same picture
        let planes = |f: &Frame| {
            let mut v = f.fg.clone();
            v.extend_from_slice(&f.bg);
            v
        };
        let n = planes(&first)
            .iter()
            .zip(planes(&last).iter())
            .filter(|(x, y)| x != y)
            .count();
        println!(
            "GLYPH-CHANGE gpu four turns {}: {n} differing bytes of {} (the frame after four turns against the starting frame)",
            tier.name,
            planes(&first).len()
        );
        assert_eq!(n, 0, "{}", tier.name);
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn from_three_frames_after_a_turn_no_cell_changes_in_every_tier() {
    let g = game("");
    let pivot = rimedelve_render::passes::SceneView::pivot_of(&g);
    for tier in [FULL, REDUCED, LOW] {
        let mut s = session(&g, tier, C8);
        let mut rig = CameraRig::new(pivot);
        let t = run_turn(&mut s, &g, &mut rig, TurnDir::Right, 10);
        let early: Vec<usize> = t.after.iter().take(3).map(|s| s.any).collect();
        let late: usize = t.after.iter().skip(3).map(|s| s.any).sum();
        println!(
            "GLYPH-CHANGE gpu steady {}: cells changed in the 3 frames after the turn {early:?}, from the 4th frame on {late} over {} frames",
            tier.name,
            t.after.len().saturating_sub(3)
        );
        assert_eq!(late, 0, "{}", tier.name);
        assert!(t.after.len() >= 10);
    }
}

// ---- the re-lock on the paths a window takes --------------------------------------------------

/// A half float as a number (the zone tags are read back as `Rgba16Float`).
fn half(lo: u8, hi: u8) -> f32 {
    let h = u16::from_le_bytes([lo, hi]);
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 31);
    let man = f32::from(h & 1023);
    match exp {
        0 => sign * man * 2.0_f32.powi(-24),
        31 => sign * f32::INFINITY,
        _ => sign * (1.0 + man / 1024.0) * 2.0_f32.powi(exp - 15),
    }
}

/// The smoothed zones' tag of every cell of a frame (the gather's: kind, 4 when live, 8 times the
/// material, and 2 when the cell was seeded afresh this frame), `None` where no surface shows.
fn tags(f: &Frame) -> Vec<Option<u32>> {
    let texels = f.w * f.h;
    let b = &f.zones[texels * 8..];
    (0..texels)
        .map(|i| {
            let v = half(b[i * 8 + 6], b[i * 8 + 7]);
            (v > -0.5).then_some(v as u32)
        })
        .collect()
}

/// A fresh session's one frame at `orientation` about the origin at `cell`.
fn fresh_at(g: &Game, tier: Tier, cell: CellSize, orientation: Orientation) -> Frame {
    let mut s = session(g, tier, cell);
    let mut rig = CameraRig::new(ORIGIN);
    rig.cut_to(orientation);
    step(&mut s, g, &mut rig, ORIGIN)
}

/// Settles a session at rest about the origin.
fn warmed(g: &Game, tier: Tier, cell: CellSize) -> (SceneSession, CameraRig) {
    let mut s = session(g, tier, cell);
    let mut rig = CameraRig::new(ORIGIN);
    for _ in 0..=WARM {
        step(&mut s, g, &mut rig, ORIGIN);
    }
    (s, rig)
}

/// Draws frames until the rig rests; returns the last frame (the re-lock).
fn finish_turn(s: &mut SceneSession, g: &Game, rig: &mut CameraRig) -> Frame {
    let mut last = step(s, g, rig, ORIGIN);
    let mut n = 0;
    while rig.turning() {
        last = step(s, g, rig, ORIGIN);
        n += 1;
        assert!(n < 200, "the turn never ended");
    }
    last
}

fn assert_same_as_fresh(
    label: &str,
    got: &Frame,
    g: &Game,
    tier: Tier,
    cell: CellSize,
    o: Orientation,
) {
    let f = fresh_at(g, tier, cell, o);
    let n = differing(got, &f);
    println!(
        "GLYPH-CHANGE gpu relock {label}: {n} differing bytes of {} (against a fresh render at {o:?})",
        bytes(&f).len()
    );
    assert_eq!(got.camera.yaw, Yaw::of(o), "{label}: at rest");
    assert!(f.covered() > 1000, "{label}: not empty");
    assert_eq!(n, 0, "{label}");
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_re_lock_frame_seeds_every_cell_afresh_in_the_tiers_with_history() {
    let g = game("");
    for tier in [FULL, REDUCED] {
        let mut s = session(&g, tier, C8);
        let mut rig = CameraRig::new(ORIGIN);
        // no tail: the last frame is the re-lock frame itself, the first the window presents
        let t = run_turn_about(&mut s, &g, &mut rig, ORIGIN, TurnDir::Right, 0);
        let tags = tags(&t.last);
        let covered: Vec<u32> = tags.iter().flatten().copied().collect();
        let fresh = covered.iter().filter(|t| *t & 2 != 0).count();
        println!(
            "GLYPH-CHANGE gpu relock tags {}: {fresh} of {} covered cells seeded afresh on the re-lock frame",
            tier.name,
            covered.len()
        );
        assert!(covered.len() > 1000);
        assert_eq!(fresh, covered.len(), "{}: every cell is seeded", tier.name);
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_queued_turn_relocks_at_each_orientation_in_every_tier() {
    let g = game("");
    for tier in [FULL, REDUCED, LOW] {
        let (mut s, mut rig) = warmed(&g, tier, C8);
        assert!(rig.request_turn(TurnDir::Right));
        assert!(!rig.request_turn(TurnDir::Right), "the second press queues");
        // the first turn ends at Deg90, where one frame rests before the queued turn begins
        let mid = finish_turn(&mut s, &g, &mut rig);
        assert_same_as_fresh(
            &format!("{} queued, first end", tier.name),
            &mid,
            &g,
            tier,
            C8,
            Orientation::Deg90,
        );
        // the queued turn starts on the next frame and runs on its own
        let first = step(&mut s, &g, &mut rig, ORIGIN);
        assert!(rig.turning(), "the queued turn runs");
        assert!(first.camera.yaw != Yaw::of(Orientation::Deg90));
        let end = finish_turn(&mut s, &g, &mut rig);
        assert_same_as_fresh(
            &format!("{} queued, second end", tier.name),
            &end,
            &g,
            tier,
            C8,
            Orientation::Deg180,
        );
    }
}

/// A zoom in the middle of a turn: the window's cell size changes and the turn goes on. A new cell
/// size drops the history in mid-turn, and the turn must still end on the frame a fresh render
/// gives. (The re-lock tests above are the ones that check the reset at the end of a turn.)
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_zoom_in_the_middle_of_a_turn_still_ends_on_a_fresh_frame_in_every_tier() {
    let g = game("");
    // the window keeps its size in pixels (1200 x 832): 8 x 16 cells, 150 x 52 of them, then
    // 16 x 32 cells, 75 x 26 of them
    let zoomed = rimedelve_render::CELL_SIZES[3];
    assert_eq!((zoomed.w, zoomed.h), (16, 32));
    let window = |tier: Tier, cols: u16, rows: u16, cell: CellSize| {
        let mut s = SceneSession::new(&g, tier, cols, rows, cell).expect("a scene session");
        s.set_material_plan(&g, COURTYARD);
        s.renderer.set_frame_dt(DT);
        s
    };
    for tier in [FULL, REDUCED, LOW] {
        let mut s = window(tier, 150, 52, C8);
        let mut rig = CameraRig::new(ORIGIN);
        for _ in 0..=WARM {
            step(&mut s, &g, &mut rig, ORIGIN);
        }
        assert!(rig.request_turn(TurnDir::Right));
        for _ in 0..10 {
            step(&mut s, &g, &mut rig, ORIGIN);
        }
        assert!(rig.turning());
        // the window zooms: a new cell size, a new lattice, the turn goes on
        s.cell = zoomed;
        s.grid = (75, 26);
        let end = finish_turn(&mut s, &g, &mut rig);
        let mut fresh = window(tier, 75, 26, zoomed);
        let mut rig2 = CameraRig::new(ORIGIN);
        rig2.cut_to(Orientation::Deg90);
        let f = step(&mut fresh, &g, &mut rig2, ORIGIN);
        let n = differing(&end, &f);
        println!(
            "GLYPH-CHANGE gpu relock {} zoom mid-turn: {n} differing bytes of {} (against a fresh render at Deg90, 16 x 32 cells)",
            tier.name,
            bytes(&f).len()
        );
        assert_eq!(end.camera.yaw, Yaw::of(Orientation::Deg90));
        assert!(f.covered() > 300, "{}: not empty", tier.name);
        assert_eq!(n, 0, "{}", tier.name);
    }
}

/// A tier change in the middle of a turn makes a new renderer with no history at all, and the turn
/// must still end on the frame a fresh render gives.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_tier_change_in_the_middle_of_a_turn_still_ends_on_a_fresh_frame() {
    use rimedelve_render::passes::SceneRenderer;
    use rimedelve_render::passes::binds::OUT_FORMAT;
    let g = game("");
    for (from, to) in [(FULL, REDUCED), (REDUCED, FULL), (FULL, LOW)] {
        let (mut s, mut rig) = warmed(&g, from, C8);
        assert!(rig.request_turn(TurnDir::Right));
        for _ in 0..10 {
            step(&mut s, &g, &mut rig, ORIGIN);
        }
        assert!(rig.turning());
        // the window changes tier
        s.renderer = SceneRenderer::new(&s.ctx.device, &s.ctx.queue, to, OUT_FORMAT)
            .expect("a renderer at the new tier");
        s.renderer.set_frame_dt(DT);
        let end = finish_turn(&mut s, &g, &mut rig);
        assert_same_as_fresh(
            &format!("{} to {} mid-turn", from.name, to.name),
            &end,
            &g,
            to,
            C8,
            Orientation::Deg90,
        );
    }
}

/// What the window presents at the end of a turn: the native loop draws the resting frame with
/// `render_settled` (frames until the picture is settled), so the last submission is the one
/// shown. It must equal a fresh window's settled frame at that orientation.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_settled_frame_a_window_presents_at_the_end_of_a_turn_equals_a_fresh_one() {
    let g = game("");
    for tier in [FULL, REDUCED] {
        for dir in [TurnDir::Right, TurnDir::Left] {
            let (mut s, mut rig) = warmed(&g, tier, C8);
            assert!(rig.request_turn(dir));
            let (cols, rows) = s.grid;
            let mut cam;
            let mut n = 0;
            loop {
                rig.update(ORIGIN, DT);
                cam = rig.camera(s.cell, cols, rows - PANEL_ROWS);
                if rig.turning() {
                    s.draw_edited(&g, &cam, &all_seen).expect("frame");
                } else {
                    break;
                }
                n += 1;
                assert!(n < 200);
            }
            // the endpoint, as the native loop draws it
            let drawn = s.draw_settled(&g, &cam).expect("settled");
            assert!(
                drawn > 1,
                "the settled draw runs more than one frame: {drawn}"
            );
            let end = frame(&s, &cam);
            let target = dir.apply(Orientation::Deg0);
            let mut fresh = session(&g, tier, C8);
            let mut rig2 = CameraRig::new(ORIGIN);
            rig2.cut_to(target);
            rig2.update(ORIGIN, DT);
            let cam2 = rig2.camera(fresh.cell, cols, rows - PANEL_ROWS);
            fresh.draw_settled(&g, &cam2).expect("settled");
            let f = frame(&fresh, &cam2);
            let d = differing(&end, &f);
            println!(
                "GLYPH-CHANGE gpu settled end {} {dir:?}: {d} differing bytes of {} after {drawn} frames",
                tier.name,
                bytes(&f).len()
            );
            assert_eq!(d, 0, "{} {dir:?}", tier.name);
        }
    }
}

// ---- remembered cells during a turn -----------------------------------------------------------

/// A cell the player remembers (tag bit 2, "live", is clear) shows its own fixed glyph, so while
/// the camera turns it may not take anything from the previous frame: a rotation can put another
/// surface of the same material under the cell, and the cell would blend that surface's zones and
/// hold its glyph. A session with a long history and a fresh one must agree on every remembered
/// cell of a mid-turn frame.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_remembered_cell_takes_no_history_while_the_camera_turns() {
    let g = game("");
    let pivot = rimedelve_render::passes::SceneView::pivot_of(&g);
    for tier in [FULL, REDUCED] {
        let mut s = session(&g, tier, C8);
        let mut rig = CameraRig::new(pivot);
        for _ in 0..=WARM {
            step(&mut s, &g, &mut rig, pivot);
        }
        assert!(rig.request_turn(TurnDir::Right));
        let mut mid = step(&mut s, &g, &mut rig, pivot);
        for _ in 0..12 {
            mid = step(&mut s, &g, &mut rig, pivot);
        }
        assert!(rig.turning());
        // a fresh session draws the same camera once
        let mut fresh = session(&g, tier, C8);
        fresh
            .draw_edited(&g, &mid.camera, &all_seen)
            .expect("frame");
        let f = frame(&fresh, &mid.camera);
        let (ta, tb) = (tags(&mid), tags(&f));
        let (mut remembered, mut differ, mut live_differ) = (0, 0, 0);
        for (c, r) in mid.window() {
            let i = r * mid.w + c;
            let (Some(a), Some(b)) = (ta[i], tb[i]) else {
                continue;
            };
            if a & 4 == 0 && b & 4 == 0 {
                remembered += 1;
                differ += usize::from(mid.cell(c, r) != f.cell(c, r));
            } else {
                live_differ += usize::from(mid.cell(c, r) != f.cell(c, r));
            }
        }
        println!(
            "GLYPH-CHANGE gpu remembered {}: {differ} of {remembered} remembered cells differ from a history-free frame mid-turn ({live_differ} live cells differ)",
            tier.name
        );
        assert!(
            remembered > 100,
            "{}: the fixture has remembered cells",
            tier.name
        );
        assert_eq!(differ, 0, "{}", tier.name);
    }
}

// ---- an enemy in the dark changes nothing, at rest and during a turn --------------------------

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
fn an_enemy_in_the_dark_changes_nothing_at_any_orientation_or_during_a_turn() {
    use rimedelve_game::{PROVING_LEVEL, parse_level, parse_script, replay};
    let with = game("");
    let in_the_dark: Vec<_> = with
        .enemies()
        .into_iter()
        .filter(|e| with.sim().light(e.pos) == 0)
        .collect();
    assert!(
        !in_the_dark.is_empty(),
        "the proving level has an enemy in the dark"
    );
    let (cols, rows) = (140u16, 50u16);
    let cell = CellSize { w: 6, h: 12 };
    let world_bytes = (usize::from(cols) * 6) * (usize::from(rows - PANEL_ROWS) * 12) * 4;
    for script in ["", "t"] {
        let a = replay(
            parse_level(PROVING_LEVEL).expect("parses"),
            &parse_script(script),
        )
        .expect("replay")
        .0;
        let mut starts = PROVING_LEVEL.to_string();
        for e in &in_the_dark {
            starts = level_without(&starts, e.pos.x, e.pos.y);
        }
        let b = replay(parse_level(&starts).expect("parses"), &parse_script(script))
            .expect("replay")
            .0;
        let lit = |g: &Game| {
            g.enemies()
                .iter()
                .filter(|e| g.sim().light(e.pos) > 0)
                .count()
        };
        // both games show the same enemies (the removed ones were hidden): if not, the test
        // compares two different pictures and says nothing
        assert_eq!(
            lit(&a),
            lit(&b),
            "script {script:?}: the two games show the same number of enemies"
        );
        let mut sa = SceneSession::new(&a, FULL, cols, rows, cell).expect("a session");
        let mut sb = SceneSession::new(&b, FULL, cols, rows, cell).expect("a session");
        for s in [&mut sa, &mut sb] {
            s.renderer.set_frame_dt(DT);
        }
        let pivot = rimedelve_render::passes::SceneView::pivot_of(&a);
        let mut ra = CameraRig::new(pivot);
        let mut rb = CameraRig::new(pivot);
        let mut compared = 0;
        let mut worst = 0;
        // draws one frame of both worlds through their rigs (asking for a turn first when `turn`);
        // returns the world bytes that differ and whether the camera is still turning after it
        let mut both = |sa: &mut SceneSession, sb: &mut SceneSession, turn: bool| {
            for (s, g, rig) in [(&mut *sa, &a, &mut ra), (&mut *sb, &b, &mut rb)] {
                if turn {
                    rig.request_turn(TurnDir::Right);
                }
                rig.update(pivot, DT);
                let cam = rig.camera(s.cell, cols, rows - PANEL_ROWS);
                s.draw(g, &cam).expect("frame");
            }
            let (pa, pb) = (
                sa.read_pixels().expect("pixels"),
                sb.read_pixels().expect("pixels"),
            );
            let d = pa[..world_bytes]
                .iter()
                .zip(&pb[..world_bytes])
                .filter(|(x, y)| x != y)
                .count();
            (d, ra.turning())
        };
        // four quarter turns: three frames at rest at each orientation, then every frame of the
        // turn (the last of them the re-lock)
        for _turn in 0..4 {
            for _ in 0..3 {
                worst = worst.max(both(&mut sa, &mut sb, false).0);
                compared += 1;
            }
            let (d, mut turning) = both(&mut sa, &mut sb, true);
            worst = worst.max(d);
            compared += 1;
            while turning {
                let (d, t) = both(&mut sa, &mut sb, false);
                worst = worst.max(d);
                compared += 1;
                turning = t;
            }
        }
        println!(
            "HIDDEN-ENEMY turns script {script:?}: worst {worst} differing bytes of {world_bytes} over {compared} frames (four quarter turns, rest and turning; {} hidden enemies removed)",
            in_the_dark.len()
        );
        assert_eq!(worst, 0, "script {script:?}");
    }
}

/// An enemy that was lit, with history of its figure and its shadow, and goes dark: the world must
/// be byte for byte the world of a game that never had it, from the first frame it is dark,
/// through a turn. The proving level starts with every enemy in the dark, so the search finds a
/// script after which one of them is lit and the game without it shows one enemy fewer; the test
/// draws that state, then the start state (the enemy dark again: the party is back where it began
/// and its torch with it).
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn an_enemy_that_leaves_the_light_leaves_no_figure_or_shadow_during_a_turn() {
    use rimedelve_game::{PROVING_LEVEL, parse_level, parse_script, replay};
    let lit = |g: &Game| {
        g.enemies()
            .iter()
            .filter(|e| g.sim().light(e.pos) > 0)
            .count()
    };
    let start = game("");
    let in_the_dark: Vec<_> = start
        .enemies()
        .into_iter()
        .filter(|e| start.sim().light(e.pos) == 0)
        .collect();
    assert!(
        !in_the_dark.is_empty(),
        "the proving level has an enemy in the dark"
    );
    let play = |text: &str, script: &str| {
        replay(parse_level(text).expect("parses"), &parse_script(script))
            .expect("replay")
            .0
    };
    let mut found = None;
    'search: for script in [
        "d", "dd", "ddd", "dddd", "ddddd", "dddddd", "a", "aa", "aaa", "aaaa", "w", "ww", "www",
        "s", "ss", "sss", "ssss", "e", "ee", "c", "cc", "z", "zz", "q", "qq",
    ] {
        let moved = play(PROVING_LEVEL, script);
        for e in &in_the_dark {
            let without = level_without(PROVING_LEVEL, e.pos.x, e.pos.y);
            let (b0, b1) = (play(&without, ""), play(&without, script));
            if lit(&start) == lit(&b0) && lit(&moved) == lit(&b1) + 1 {
                found = Some((script, without, e.pos.x, e.pos.y));
                break 'search;
            }
        }
    }
    let (script, without, x, y) = found.expect("a script that takes an enemy into the light");
    println!("HIDDEN-ENEMY lit to dark: script {script:?} lights the enemy at ({x}, {y})");
    // a1 and b1: the enemy is lit (in a1 only); a0 and b0: it is dark again
    let (a1, b1) = (play(PROVING_LEVEL, script), play(&without, script));
    let (a0, b0) = (start, play(&without, ""));
    assert_eq!(lit(&a0), lit(&b0), "the same enemies show once it is dark");
    // from here on the names follow the order of drawing: a0 and b0 come first (the enemy is lit in
    // a0), then a1 and b1 (it is dark in a1)
    let (a0, a1, b0, b1) = (a1, a0, b1, b0);

    let (cols, rows) = (140u16, 50u16);
    let cell = CellSize { w: 6, h: 12 };
    let world_bytes = (usize::from(cols) * 6) * (usize::from(rows - PANEL_ROWS) * 12) * 4;
    let mut sa = SceneSession::new(&a0, FULL, cols, rows, cell).expect("a session");
    let mut sb = SceneSession::new(&b0, FULL, cols, rows, cell).expect("a session");
    for s in [&mut sa, &mut sb] {
        s.renderer.set_frame_dt(DT);
    }
    let pivot0 = rimedelve_render::passes::SceneView::pivot_of(&a0);
    let pivot1 = rimedelve_render::passes::SceneView::pivot_of(&a1);
    let mut ra = CameraRig::new(pivot0);
    let mut rb = CameraRig::new(pivot0);
    // draws one frame of both sessions; returns the world bytes that differ and whether a camera
    // is still turning
    let mut both = |sa: &mut SceneSession,
                    sb: &mut SceneSession,
                    ga: &Game,
                    gb: &Game,
                    pivot: [f32; 3],
                    turn: bool| {
        for (s, g, rig) in [(&mut *sa, ga, &mut ra), (&mut *sb, gb, &mut rb)] {
            if turn {
                rig.request_turn(TurnDir::Right);
            }
            rig.update(pivot, DT);
            let cam = rig.camera(s.cell, cols, rows - PANEL_ROWS);
            s.draw(g, &cam).expect("frame");
        }
        let (pa, pb) = (
            sa.read_pixels().expect("pixels"),
            sb.read_pixels().expect("pixels"),
        );
        let d = pa[..world_bytes]
            .iter()
            .zip(&pb[..world_bytes])
            .filter(|(x, y)| x != y)
            .count();
        (d, ra.turning() || rb.turning())
    };
    // while the enemy is lit the two worlds differ (its figure and shadow show, with history)
    let mut apart = 0;
    for _ in 0..8 {
        apart = both(&mut sa, &mut sb, &a0, &b0, pivot0, false).0;
    }
    println!("HIDDEN-ENEMY lit to dark: {apart} world bytes differ while the enemy is lit");
    assert!(apart > 0, "the lit enemy shows in the picture");
    // it goes dark; a turn begins at once; every frame must equal the game without it
    let mut worst = 0;
    let mut frames = 0;
    let mut first = true;
    let mut turning = true;
    let mut after = 0;
    while turning || after < 6 {
        let (d, t) = both(&mut sa, &mut sb, &a1, &b1, pivot1, first);
        worst = worst.max(d);
        frames += 1;
        after += u32::from(!turning);
        first = false;
        turning = t;
        assert!(frames < 200, "the turn never ended");
    }
    println!(
        "HIDDEN-ENEMY lit to dark: worst {worst} differing bytes of {world_bytes} over {frames} frames (the move, a quarter turn, and the settle)"
    );
    assert_eq!(
        worst, 0,
        "no figure and no shadow of the enemy that went dark"
    );
}
