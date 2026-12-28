//! Shadow data and the cube update schedule in plain CPU code (no GPU types): the tier's shadow
//! knobs, the moon map's fit to a level, the cube faces, and the per-frame schedule. The schedule
//! caps the cube faces drawn in a frame and keeps one capture origin for each complete refresh.
//!
//! The moon casts its shadows through one depth map. The torch and one fire of the level, called
//! the furnace here, cast theirs through distance cubes: a cube holds the distance from the light
//! to the nearest surface in every direction.
//!
//! The GPU side (textures, pipelines, the encoding of the passes) is `lighting.rs`.

use crate::scene::geometry::Inst;
use crate::scene::math::{V3, add, dot, norm, scale, sub};

/// Faces of a cube.
pub const FACES: u32 = 6;
/// Cube faces are rendered with a field of view a little wider than 90 degrees (94.0), so the
/// taps of a filter near a face's edge stay on the face. `K` is the tangent of the half angle
/// (`tan 47.0 degrees = 1.0724`).
pub const FOV_K: f32 = 1.0724;
/// Nearest distance a cube face draws, metres.
pub const CUBE_NEAR: f32 = 0.05;
/// What a distance cube holds where no surface was drawn.
pub const CUBE_CLEAR: f32 = 1000.0;
/// The least height the moon map's depth range covers, metres; the map reaches the level's
/// tallest instance when that is higher ([`crate::scene::FrameSnapshot::top`]).
pub const TOP_OF_WORLD: f32 = 6.0;
/// The moon's apparent radius for the contact-hardening penumbra, radians.
pub const MOON_ANGULAR_RADIUS: f32 = 0.035;

/// The shadow knobs of a quality tier, as plain data. [`ShadowTier::for_name`] finds them by the
/// tier's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowTier {
    /// The tier's name.
    pub name: &'static str,
    /// Moon map size in texels.
    pub moon_map: u32,
    /// Whether the moon map's penumbra widens with the blocker's distance (contact hardening).
    pub moon_soft: bool,
    /// Torch cube face size in texels.
    pub torch_cube: u32,
    /// Torch cube faces rendered per frame; six is a full refresh every frame.
    pub torch_faces_per_frame: u32,
    /// Furnace cube face size in texels.
    pub furnace_cube: u32,
    /// Whether the furnace has a second, characters-only cube redrawn every frame.
    pub furnace_characters: bool,
    /// Most cube faces rendered in any one frame, all cubes together, after the first frame of a
    /// fresh light state (that frame draws up to [`ShadowTier::cold_faces`]).
    pub cap_faces: u32,
}

/// The full tier: furnace static (cached) plus characters cube, torch cube at 256 every frame.
pub const FULL: ShadowTier = ShadowTier {
    name: "full",
    moon_map: 2048,
    moon_soft: true,
    torch_cube: 256,
    torch_faces_per_frame: 6,
    furnace_cube: 256,
    furnace_characters: true,
    cap_faces: 12,
};
/// The reduced tier: furnace static only, torch cube refreshed 3 faces a frame (a full refresh
/// every second frame). The cap is the furnace's one-off refresh of 6 plus the torch's 3.
pub const REDUCED: ShadowTier = ShadowTier {
    name: "reduced",
    moon_map: 1024,
    moon_soft: false,
    torch_cube: 256,
    torch_faces_per_frame: 3,
    furnace_cube: 256,
    furnace_characters: false,
    cap_faces: 9,
};
/// The low tier: torch cube at 128, 2 faces a frame (a full refresh every third frame). The
/// cap is the furnace's refresh of 6 plus the torch's 2.
pub const LOW: ShadowTier = ShadowTier {
    name: "low",
    moon_map: 512,
    moon_soft: false,
    torch_cube: 128,
    torch_faces_per_frame: 2,
    furnace_cube: 128,
    furnace_characters: false,
    cap_faces: 8,
};

impl ShadowTier {
    /// The shadow knobs of the tier called `name`; the full tier for a name nobody knows.
    pub fn for_name(name: &str) -> ShadowTier {
        match name {
            "reduced" => REDUCED,
            "low" => LOW,
            _ => FULL,
        }
    }

    /// Frames a full refresh of the torch cube takes.
    pub fn refresh_frames(&self) -> u32 {
        FACES.div_ceil(self.torch_faces_per_frame.clamp(1, FACES))
    }

    /// Whether the knobs make sense: sizes are powers of two, the torch gets one to six faces a
    /// frame, and the cap has room for the furnace's one-off refresh (6 faces) and the torch's
    /// share beside it.
    pub fn is_valid(&self) -> bool {
        self.moon_map.is_power_of_two()
            && self.torch_cube.is_power_of_two()
            && self.furnace_cube.is_power_of_two()
            && (1..=FACES).contains(&self.torch_faces_per_frame)
            && self.cap_faces >= FACES + self.torch_faces_per_frame
    }

    /// The most cube faces the first frame of a fresh light state may draw. The state is fresh
    /// while no cube has been published since the schedule was reset: after a start, a cut (the
    /// view jumps), a new floor, a new dressing of the level, a shadows toggle or a tier change.
    /// That frame draws every cube of the tier whole: the static cube, the torch's and, in the full
    /// tier, the characters cube. Every other frame keeps to the cap.
    pub fn cold_faces(&self) -> u32 {
        FACES * (2 + u32::from(self.furnace_characters))
    }

    /// The oldest a published torch cube gets, in frames since its capture began: a refresh
    /// that takes `k` frames completes `k - 1` frames after it starts, and the next one
    /// completes `k` frames after that.
    pub fn worst_lag(&self) -> u64 {
        u64::from(2 * self.refresh_frames() - 2)
    }
}

// ---- the moon map ------------------------------------------------------------------------

/// The moon map: one oblique orthographic depth map over the whole level, projected along the
/// moon's direction onto the ground. A point `p` has the map coordinates `u = p.x - p.y * kx` and
/// `v = p.z - p.y * kz` (the ground point its moon ray reaches). Its depth along the ray is
/// `(wmax - p.L) / (wmax - wmin)`, where `p.L` is the dot product with the direction to the moon.
///
/// The map is fitted to the level, not to the view, and its origin sits on a multiple of the texel,
/// a power of two in metres. So a surface point has the same texel, and the same depth, whatever
/// the camera does, and a texel never crawls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoonMap {
    /// Unit vector towards the moon. A vertical part below 0.3 is raised to about 0.3, so that a
    /// low moon does not stretch the map without end.
    pub dir: V3,
    /// Shear of `u` with height.
    pub kx: f32,
    /// Shear of `v` with height.
    pub kz: f32,
    /// `u` of the map's left edge.
    pub u0: f32,
    /// `v` of the map's top edge.
    pub v0: f32,
    /// Side of the map in metres, a power of two.
    pub s: f32,
    /// Texel size in metres, `s / n`.
    pub t: f32,
    /// Side of the map in texels.
    pub n: u32,
    /// Smallest `p.L` of the level's box.
    pub wmin: f32,
    /// Largest `p.L` of the level's box.
    pub wmax: f32,
}

/// Guard on the span search below: no level needs a bigger map (a level is at most 65535 tiles
/// a side).
const MOON_SPAN_GUARD: f32 = 1_048_576.0;

impl MoonMap {
    /// The map of a level of `dims` tiles at `n` texels a side, for geometry up to `top` metres
    /// (at least [`TOP_OF_WORLD`]: the floor of the range).
    pub fn fit(dims: (u16, u16), dir: V3, n: u32, top: f32) -> MoonMap {
        let (w, h) = (f32::from(dims.0), f32::from(dims.1));
        let xs = (0.0, w);
        let zs = (-h, 0.0);
        let top = top.max(TOP_OF_WORLD);
        let mut d = norm(dir);
        if d[1] < 0.3 {
            d[1] = 0.3;
            d = norm(d);
        }
        let (kx, kz) = (d[0] / d[1], d[2] / d[1]);
        let mut umin = f32::MAX;
        let mut umax = f32::MIN;
        let mut vmin = f32::MAX;
        let mut vmax = f32::MIN;
        let mut wmin = f32::MAX;
        let mut wmax = f32::MIN;
        for x in [xs.0, xs.1] {
            for z in [zs.0, zs.1] {
                for y in [-0.2, top] {
                    let (u, v) = (x - y * kx, z - y * kz);
                    umin = umin.min(u);
                    umax = umax.max(u);
                    vmin = vmin.min(v);
                    vmax = vmax.max(v);
                    let wv = dot([x, y, z], d);
                    wmin = wmin.min(wv);
                    wmax = wmax.max(wv);
                }
            }
        }
        let extent = (umax - umin).max(vmax - vmin);
        let n_f = n.max(1) as f32;
        // The smallest power-of-two side that holds the extent and the snapping slack: the
        // texture stays `n` texels, so a bigger level gets coarser texels and nothing falls
        // outside the map.
        let mut s = 8.0_f32;
        while s < MOON_SPAN_GUARD && extent + 2.0 * (s / n_f) > s {
            s *= 2.0;
        }
        let t = s / n_f;
        MoonMap {
            dir: d,
            kx,
            kz,
            u0: (umin / t).floor() * t,
            v0: (vmin / t).floor() * t,
            s,
            t,
            n,
            wmin,
            wmax,
        }
    }

    /// The map coordinates of a world point, in texels.
    pub fn texel(&self, p: V3) -> (f32, f32) {
        let (u, v) = (p[0] - p[1] * self.kx, p[2] - p[1] * self.kz);
        ((u - self.u0) / self.t, (v - self.v0) / self.t)
    }

    /// The depth a world point has in the map, 0 at the moon's end of the box to 1 at the far end.
    pub fn depth(&self, p: V3) -> f32 {
        (self.wmax - dot(p, self.dir)) / (self.wmax - self.wmin).max(1e-6)
    }

    /// Metres per unit of depth.
    pub fn depth_metres(&self) -> f32 {
        (self.wmax - self.wmin).max(1e-6)
    }
}

// ---- the cube faces ------------------------------------------------------------------------

/// A cube face's basis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    /// Right on the face.
    pub right: V3,
    /// Up on the face.
    pub up: V3,
    /// Out of the face.
    pub fwd: V3,
}

/// The six faces: +x, -x, +y, -y, +z, -z. The shader's lookup holds the same table.
pub const CUBE_FACES: [Face; 6] = [
    Face {
        right: [0.0, 0.0, -1.0],
        up: [0.0, 1.0, 0.0],
        fwd: [1.0, 0.0, 0.0],
    },
    Face {
        right: [0.0, 0.0, 1.0],
        up: [0.0, 1.0, 0.0],
        fwd: [-1.0, 0.0, 0.0],
    },
    Face {
        right: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, -1.0],
        fwd: [0.0, 1.0, 0.0],
    },
    Face {
        right: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        fwd: [0.0, -1.0, 0.0],
    },
    Face {
        right: [1.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fwd: [0.0, 0.0, 1.0],
    },
    Face {
        right: [-1.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fwd: [0.0, 0.0, -1.0],
    },
];

/// Where a direction `v` from a cube's centre lands: the face, and the texel position
/// (`x` across, `y` down) on a face of `size` texels. The CPU twin of the shader's lookup.
pub fn cube_lookup(v: V3, size: u32) -> (u32, f32, f32) {
    let a = [v[0].abs(), v[1].abs(), v[2].abs()];
    let face = if a[0] >= a[1] && a[0] >= a[2] {
        if v[0] >= 0.0 { 0 } else { 1 }
    } else if a[1] >= a[2] {
        if v[1] >= 0.0 { 2 } else { 3 }
    } else if v[2] >= 0.0 {
        4
    } else {
        5
    };
    let f = CUBE_FACES[face as usize];
    let along = dot(v, f.fwd).max(1e-6);
    let x = dot(v, f.right) / (along * FOV_K);
    let y = dot(v, f.up) / (along * FOV_K);
    let s = size as f32;
    (face, (x * 0.5 + 0.5) * s, (0.5 - y * 0.5) * s)
}

/// Whether the sphere (`centre`, `rad`) may reach face `face` of a cube at `origin` with light
/// radius `radius`: inside the light's radius and not wholly outside the face's frustum.
pub fn sphere_reaches_face(origin: V3, radius: f32, face: u32, centre: V3, rad: f32) -> bool {
    let v = sub(centre, origin);
    let dist = dot(v, v).sqrt();
    if dist > radius + rad {
        return false;
    }
    let Some(f) = CUBE_FACES.get(face as usize) else {
        return false;
    };
    let along = dot(v, f.fwd);
    if along < -rad {
        return false;
    }
    let norm_m = (1.0 + FOV_K * FOV_K).sqrt();
    for side in [f.right, scale(f.right, -1.0), f.up, scale(f.up, -1.0)] {
        // distance to the plane `side . v = K * fwd . v`
        if (dot(v, side) - FOV_K * along) / norm_m > rad {
            return false;
        }
    }
    true
}

/// Whether `p` lies inside the box of instance `i`. A fire sits inside the box of the prop it burns
/// in, and that prop is left out of the fire's own cube.
pub fn inside_instance(i: &Inst, p: V3) -> bool {
    let d = sub(p, i.pos);
    let (s, c) = i.yaw.sin_cos();
    let lx = d[0] * c - d[2] * s;
    let lz = d[0] * s + d[2] * c;
    lx.abs() <= i.scale[0] * 0.5 && d[1].abs() <= i.scale[1] * 0.5 && lz.abs() <= i.scale[2] * 0.5
}

/// The instances that can cast onto face `face` of a cube: inside the light's radius, inside the
/// face's frustum, not holding the light itself, and not index `skip`, where `first` is the index
/// of `insts[0]`. Returned in input order.
pub fn cull_for_face(
    insts: &[Inst],
    origin: V3,
    radius: f32,
    face: u32,
    skip: Option<usize>,
    first: usize,
) -> Vec<Inst> {
    let mut out = Vec::new();
    cull_for_face_into(&mut out, insts, origin, radius, face, skip, first);
    out
}

/// [`cull_for_face`] into `out`, which is cleared first (so a caller can reuse its storage).
pub fn cull_for_face_into(
    out: &mut Vec<Inst>,
    insts: &[Inst],
    origin: V3,
    radius: f32,
    face: u32,
    skip: Option<usize>,
    first: usize,
) {
    out.clear();
    out.extend(
        insts
            .iter()
            .enumerate()
            .filter(|(idx, i)| {
                Some(first + *idx) != skip
                    && !inside_instance(i, origin)
                    && sphere_reaches_face(origin, radius, face, i.pos, i.radius())
            })
            .map(|(_, i)| *i),
    );
}

// ---- the schedule ----------------------------------------------------------------------------

/// The cubes the schedule drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CubeKind {
    /// The torch's cube, refreshed `torch_faces_per_frame` faces a frame.
    Torch,
    /// The furnace's static cube, cached until its key changes.
    FurnaceStatic,
    /// The furnace's characters-only cube, redrawn whole each frame in the full tier.
    FurnaceCharacters,
}

/// Faces to render this frame into one cube.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceJob {
    /// Which cube.
    pub cube: CubeKind,
    /// Which of the cube's two buffers receives the faces (always 0 for the characters cube).
    pub slot: u32,
    /// First face to render.
    pub first: u32,
    /// How many faces, from `first`.
    pub count: u32,
    /// The capture origin the faces are measured from.
    pub origin: V3,
}

/// What the lighting pass samples this frame: the published buffer of a cube, the origin it
/// was captured from, and how many frames ago that capture began.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Published {
    /// Which buffer.
    pub slot: u32,
    /// The capture origin: the lighting pass measures from here, not from the live light.
    pub origin: V3,
    /// Frames between the start of the capture and this frame.
    pub lag: u64,
}

/// One frame's plan.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// Faces to render, in priority order.
    pub jobs: Vec<FaceJob>,
    /// The torch cube to sample, if a complete one exists.
    pub torch: Option<Published>,
    /// The furnace's static cube to sample, if a complete one exists.
    pub furnace_static: Option<Published>,
    /// The furnace's characters cube to sample, if there is one.
    pub furnace_characters: Option<Published>,
    /// Whether the characters cube was left alone this frame for lack of budget.
    pub characters_skipped: bool,
}

impl Plan {
    /// Cube faces rendered this frame.
    pub fn faces(&self) -> u32 {
        self.jobs.iter().map(|j| j.count).sum()
    }
}

/// What the schedule is told each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanInput {
    /// The torch's world position, `None` while it is out.
    pub torch: Option<V3>,
    /// The furnace's world position, `None` when the party has seen no fire on this floor.
    pub furnace: Option<V3>,
    /// What the furnace's static cube was built from (the static instances, the furnace, the
    /// seen tiles in its radius, the cube size): a different key means the cube is stale.
    pub furnace_key: u64,
}

#[derive(Debug, Clone)]
struct Building {
    next: u32,
    origin: V3,
    started: u64,
    key: u64,
    /// The figures any face of this cube was drawn with (sorted).
    figs: Vec<u32>,
}

#[derive(Debug, Clone)]
struct Done {
    slot: u32,
    origin: V3,
    started: u64,
    key: u64,
    /// The figures the cube holds (sorted): one the rules stop drawing invalidates it.
    figs: Vec<u32>,
}

/// Whether every id of the sorted `a` is in the sorted `b`.
fn subset(a: &[u32], b: &[u32]) -> bool {
    let mut j = 0;
    for x in a {
        while j < b.len() && b[j] < *x {
            j += 1;
        }
        if j >= b.len() || b[j] != *x {
            return false;
        }
    }
    true
}

/// Adds the sorted `add` to the sorted `into`, keeping it sorted and without repeats.
fn merge_ids(into: &mut Vec<u32>, add: &[u32]) {
    if subset(add, into) {
        return;
    }
    into.extend_from_slice(add);
    into.sort_unstable();
    into.dedup();
}

#[derive(Debug, Clone, Default)]
struct Refresh {
    building: Option<Building>,
    done: Option<Done>,
    /// The slot the next refresh renders into (the one the published cube is not in).
    spare: u32,
}

/// The cube schedule: the cap, the capture origin and the double buffering.
///
/// The torch's cube and the furnace's static cube have two buffers each. A cube is refreshed some
/// faces a frame from one capture origin, into the buffer the lighting pass does not read. When its
/// six faces are in, that buffer is published with its origin and the other one becomes the spare.
/// The previous complete cube stays in use until then, so a moving torch's shadow lags a little (at
/// most [`ShadowTier::worst_lag`] frames), but no cube ever mixes two origins. The characters cube
/// is drawn whole or not at all, so it needs one buffer only.
#[derive(Debug, Clone)]
pub struct Schedule {
    tier: ShadowTier,
    frame: u64,
    torch: Refresh,
    furnace: Refresh,
    characters: Option<Done>,
    /// The sorted identities of the figures drawn this frame ([`Schedule::observe`]).
    figures: Vec<u32>,
    /// The static geometry's key the cubes were built under.
    statics: Option<u64>,
    /// Whether any cube of any kind has been published since the schedule was last reset. While
    /// it is false the light state is fresh and the first frame draws every cube whole.
    published: bool,
}

impl Schedule {
    /// A schedule for `tier`, at frame 0.
    pub fn new(tier: ShadowTier) -> Schedule {
        Schedule {
            tier,
            frame: 0,
            torch: Refresh::default(),
            furnace: Refresh::default(),
            characters: None,
            figures: Vec::new(),
            statics: None,
            published: false,
        }
    }

    /// Tells the schedule what the rules draw this frame, before [`Schedule::plan`]: the sorted
    /// identities of the drawn figures and the key of the static geometry.
    ///
    /// Any cube, published or part built, that holds a figure which is no longer drawn is dropped
    /// on the spot, and a new one starts from this frame: no shadow is better than the shadow of
    /// something the rules hide. A change of the static geometry (another floor) drops every cube.
    pub fn observe(&mut self, figures: &[u32], statics: u64) {
        if self.statics.is_some_and(|s| s != statics) {
            let frame = self.frame;
            *self = Schedule::new(self.tier);
            self.frame = frame;
        }
        self.statics = Some(statics);
        if self
            .torch
            .done
            .as_ref()
            .is_some_and(|d| !subset(&d.figs, figures))
        {
            self.torch.done = None;
        }
        if self
            .torch
            .building
            .as_ref()
            .is_some_and(|b| !subset(&b.figs, figures))
        {
            self.torch.building = None;
        }
        if self
            .characters
            .as_ref()
            .is_some_and(|d| !subset(&d.figs, figures))
        {
            self.characters = None;
        }
        self.figures.clear();
        self.figures.extend_from_slice(figures);
    }

    /// The tier's knobs.
    pub fn tier(&self) -> ShadowTier {
        self.tier
    }

    /// The frame the next [`Schedule::plan`] is for.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Ends the fresh light state without a first frame having drawn: the next plan keeps to the
    /// cap like any other (a missing torch cube is still drawn whole at once, which fits the cap).
    /// Used after a first frame whose draws were discarded because the casters did not fit one
    /// buffer: the schedule is put back, and a smaller batch is tried, not the same one.
    pub fn forgo_cold(&mut self) {
        self.published = true;
    }

    /// Forgets every cube (a size change, a level change, a cut).
    pub fn reset(&mut self) {
        *self = Schedule::new(self.tier);
    }

    /// Plans one frame and advances the clock.
    pub fn plan(&mut self, input: PlanInput) -> Plan {
        let frame = self.frame;
        self.frame += 1;
        let mut plan = Plan::default();
        let mut budget = self.tier.cap_faces;

        // The first frame of a fresh light state must already show the settled light.
        // Otherwise the next frames change it (no torch for a frame, the furnace unshadowed, no
        // characters cube): the eye sees a pop, and the cell stage's smoothing history starts from
        // a picture that is not the settled one.
        //  - A torch with no published cube (a start, a cut, a new floor, a relight, or a cube
        //    dropped because a figure it held left the drawn set) draws the cube whole, first in
        //    the budget. Its six faces fit every tier's cap, so this is no exception to the cap.
        //  - The one exception is the first frame of a fresh light state (`cold`, see
        //    `ShadowTier::cold_faces`), which draws every cube of the tier whole. Every other frame
        //    keeps to the cap, also when a fire comes into sight later or the static cube is stale
        //    (its key changed): the faces that do not fit wait for the next frame, and an old
        //    static cube stays in use meanwhile.
        let torch_whole = input.torch.is_some() && self.torch.done.is_none();
        let cold = !self.published && input.furnace.is_some();
        let torch_reserve = if torch_whole && !cold {
            // the faces the torch still needs, taken off the budget before the static cube sees it
            let have = self.torch.building.as_ref().map_or(0, |b| b.next);
            (FACES - have).min(budget)
        } else {
            0
        };
        budget -= torch_reserve;

        // 1. The furnace's static cube, when its key changed or it has none: a one-off.
        match input.furnace {
            Some(pos) => {
                let want = self
                    .furnace
                    .done
                    .as_ref()
                    .is_none_or(|d| d.key != input.furnace_key || d.origin != pos);
                let building_ok = self
                    .furnace
                    .building
                    .as_ref()
                    .is_some_and(|b| b.key == input.furnace_key && b.origin == pos);
                if want && !building_ok {
                    self.furnace.building = Some(Building {
                        next: 0,
                        origin: pos,
                        started: frame,
                        key: input.furnace_key,
                        figs: Vec::new(),
                    });
                }
                if let Some(b) = self.furnace.building.as_mut() {
                    let n = if cold {
                        FACES - b.next
                    } else {
                        (FACES - b.next).min(budget)
                    };
                    if n > 0 {
                        plan.jobs.push(FaceJob {
                            cube: CubeKind::FurnaceStatic,
                            slot: self.furnace.spare,
                            first: b.next,
                            count: n,
                            origin: b.origin,
                        });
                        b.next += n;
                        budget = budget.saturating_sub(n);
                    }
                    if b.next >= FACES {
                        self.furnace.done = Some(Done {
                            slot: self.furnace.spare,
                            origin: b.origin,
                            started: b.started,
                            key: b.key,
                            figs: Vec::new(),
                        });
                        self.furnace.spare = 1 - self.furnace.spare;
                        self.furnace.building = None;
                    }
                }
            }
            None => {
                self.furnace = Refresh::default();
                self.characters = None;
            }
        }

        // 2. The torch cube: `torch_faces_per_frame` faces, from one origin per refresh.
        match input.torch {
            Some(pos) => {
                if self.torch.building.is_none() {
                    self.torch.building = Some(Building {
                        next: 0,
                        origin: pos,
                        started: frame,
                        key: 0,
                        figs: Vec::new(),
                    });
                }
                if let Some(b) = self.torch.building.as_mut() {
                    let n = if torch_whole {
                        // no cube yet: the rest of it now (its share is already off the budget,
                        // or this is the cold frame, which is exempt)
                        FACES - b.next
                    } else {
                        self.tier
                            .torch_faces_per_frame
                            .clamp(1, FACES)
                            .min(FACES - b.next)
                            .min(budget)
                    };
                    if n > 0 {
                        plan.jobs.push(FaceJob {
                            cube: CubeKind::Torch,
                            slot: self.torch.spare,
                            first: b.next,
                            count: n,
                            origin: b.origin,
                        });
                        b.next += n;
                        if !torch_whole {
                            budget -= n;
                        }
                        // these faces are drawn with this frame's figures
                        merge_ids(&mut b.figs, &self.figures);
                    }
                    if b.next >= FACES {
                        self.torch.done = Some(Done {
                            slot: self.torch.spare,
                            origin: b.origin,
                            started: b.started,
                            key: 0,
                            figs: std::mem::take(&mut b.figs),
                        });
                        self.torch.spare = 1 - self.torch.spare;
                        self.torch.building = None;
                    }
                }
            }
            None => self.torch = Refresh::default(),
        }
        // a torch that is lit always has a published cube from here: a missing one was drawn
        // whole above (the lighting pass relies on it, and a test below checks it)
        debug_assert!(input.torch.is_none() || self.torch.done.is_some());

        // 3. The furnace's characters cube, whole, when the tier has one and the budget allows.
        if self.tier.furnace_characters
            && let Some(pos) = input.furnace
        {
            if budget >= FACES || cold {
                plan.jobs.push(FaceJob {
                    cube: CubeKind::FurnaceCharacters,
                    slot: 0,
                    first: 0,
                    count: FACES,
                    origin: pos,
                });
                self.characters = Some(Done {
                    slot: 0,
                    origin: pos,
                    started: frame,
                    key: 0,
                    figs: self.figures.clone(),
                });
            } else {
                // the budget went to a refresh: the old view holds last frame's figures, and
                // no shadow is better than a stale one
                self.characters = None;
                plan.characters_skipped = true;
            }
        }

        let published = |d: &Option<Done>| {
            d.as_ref().map(|d| Published {
                slot: d.slot,
                origin: d.origin,
                lag: frame - d.started,
            })
        };
        self.published |= self.torch.done.is_some() || self.furnace.done.is_some();
        plan.torch = published(&self.torch.done);
        plan.furnace_static = published(&self.furnace.done);
        plan.furnace_characters = published(&self.characters);
        plan
    }
}

/// A 64-bit FNV-1a over `bytes`, for cache keys (not a security hash).
pub fn fnv1a(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = seed ^ 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The point a ray from `from` towards `to` reaches at `t` of the way (a test helper kept with
/// the maths it checks).
pub fn lerp(from: V3, to: V3, t: f32) -> V3 {
    add(from, scale(sub(to, from), t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(tier: ShadowTier, frames: u64, torch_moves: bool) -> Vec<Plan> {
        let mut s = Schedule::new(tier);
        (0..frames)
            .map(|f| {
                s.plan(PlanInput {
                    torch: Some([f as f32 * if torch_moves { 0.1 } else { 0.0 }, 1.45, -3.0]),
                    furnace: Some([4.5, 1.2, -9.5]),
                    furnace_key: 7,
                })
            })
            .collect()
    }

    #[test]
    fn the_three_tiers_are_valid_and_their_refresh_intervals_are_one_two_three() {
        for t in [FULL, REDUCED, LOW] {
            assert!(t.is_valid(), "{}", t.name);
        }
        assert_eq!([FULL, REDUCED, LOW].map(|t| t.refresh_frames()), [1, 2, 3]);
        assert_eq!(ShadowTier::for_name("reduced"), REDUCED);
        assert_eq!(ShadowTier::for_name("anything"), FULL);
    }

    #[test]
    fn no_frame_renders_more_faces_than_the_cap_in_any_tier_but_the_cold_one() {
        for tier in [FULL, REDUCED, LOW] {
            let plans = run(tier, 600, true);
            // frame 0, the one frame that starts with no cube, draws every cube whole
            assert_eq!(plans[0].faces(), tier.cold_faces(), "{}", tier.name);
            assert!(plans[0].faces() > tier.cap_faces, "{}", tier.name);
            // every other frame holds the cap
            for (f, p) in plans.iter().enumerate().skip(1) {
                assert!(
                    p.faces() <= tier.cap_faces,
                    "{} frame {f}: {}",
                    tier.name,
                    p.faces()
                );
            }
        }
    }

    #[test]
    fn the_full_tier_renders_every_cube_whole_on_frame_0_then_twelve_faces_a_frame() {
        let plans = run(FULL, 50, true);
        // Frame 0: the static cube (6), the torch (6) and the characters cube (6): the picture of
        // frame 0 is the settled one
        assert_eq!(plans[0].faces(), 18);
        assert!(!plans[0].characters_skipped);
        assert!(plans[0].furnace_characters.is_some());
        assert!(
            plans[0]
                .jobs
                .iter()
                .any(|j| j.cube == CubeKind::FurnaceStatic)
        );
        // every later frame: torch 6 and characters 6, no static
        for p in &plans[1..] {
            assert_eq!(p.faces(), 12);
            assert!(p.jobs.iter().all(|j| j.cube != CubeKind::FurnaceStatic));
            assert!(!p.characters_skipped);
        }
    }

    #[test]
    fn frame_0_publishes_every_cube_the_tier_has_and_no_later_frame_adds_one() {
        // The picture must not change because a cube arrives: whatever the lighting pass samples
        // on a settled frame it samples on frame 0, in every tier.
        for tier in [FULL, REDUCED, LOW] {
            let plans = run(tier, 40, false);
            let have = |p: &Plan| {
                (
                    p.torch.is_some(),
                    p.furnace_static.is_some(),
                    p.furnace_characters.is_some(),
                )
            };
            for (f, p) in plans.iter().enumerate() {
                assert_eq!(have(p), have(&plans[39]), "{} frame {f}", tier.name);
            }
            assert_eq!(
                have(&plans[0]),
                (true, true, tier.furnace_characters),
                "{}",
                tier.name
            );
        }
    }

    #[test]
    fn a_changed_static_key_refreshes_it_again_and_nothing_else_does() {
        let mut s = Schedule::new(FULL);
        let at = |key| PlanInput {
            torch: None,
            furnace: Some([4.5, 1.2, -9.5]),
            furnace_key: key,
        };
        let statics = |p: &Plan| {
            p.jobs
                .iter()
                .filter(|j| j.cube == CubeKind::FurnaceStatic)
                .count()
        };
        assert_eq!(statics(&s.plan(at(1))), 1);
        for _ in 0..20 {
            assert_eq!(statics(&s.plan(at(1))), 0, "cached");
        }
        assert_eq!(statics(&s.plan(at(2))), 1, "a new key");
        assert_eq!(statics(&s.plan(at(2))), 0);
    }

    #[test]
    fn a_torch_refresh_keeps_one_origin_and_publishes_only_when_complete() {
        for tier in [REDUCED, LOW] {
            let plans = run(tier, 60, true);
            let mut origins: Vec<V3> = Vec::new();
            for p in &plans {
                for j in p.jobs.iter().filter(|j| j.cube == CubeKind::Torch) {
                    if j.first == 0 {
                        origins.clear();
                    }
                    origins.push(j.origin);
                    assert!(
                        origins.iter().all(|o| *o == j.origin),
                        "{}: one origin per refresh",
                        tier.name
                    );
                }
            }
            // what is published is always a whole refresh's origin and never mid-way: the origin
            // changes only on a frame whose torch job ended a refresh
            let mut last: Option<V3> = None;
            for p in &plans {
                if let Some(t) = p.torch {
                    if last.is_some_and(|l| l != t.origin) {
                        let ended = p
                            .jobs
                            .iter()
                            .any(|j| j.cube == CubeKind::Torch && j.first + j.count == FACES);
                        assert!(ended, "{}: published without finishing", tier.name);
                    }
                    last = Some(t.origin);
                }
            }
        }
    }

    #[test]
    fn the_torch_shadow_is_never_older_than_the_tiers_worst_lag() {
        // The lag is the number of frames since the capture of the sampled cube began. It is 0 in
        // the full tier and at most 2 in the reduced tier. The low tier draws 2 faces a frame, so a
        // refresh takes 3 frames and its cube gets up to 4 frames old. A frame with no published
        // cube is a missing cube, not a lag of zero: after the first refresh completes every frame
        // has one, and the first arrives within one interval.
        let lag = |t: ShadowTier| {
            let plans = run(t, 600, true);
            let first = plans
                .iter()
                .position(|p| p.torch.is_some())
                .expect("a cube is published");
            assert!(
                first < t.refresh_frames() as usize,
                "{}: first cube on frame {first}",
                t.name
            );
            for (f, p) in plans.iter().enumerate().skip(first) {
                assert!(p.torch.is_some(), "{}: no cube on frame {f}", t.name);
            }
            plans
                .iter()
                .filter_map(|p| p.torch.map(|c| c.lag))
                .max()
                .unwrap_or(u64::MAX)
        };
        // the greatest lag of each tier
        for (t, bound) in [(FULL, 0), (REDUCED, 2), (LOW, 4)] {
            assert_eq!(lag(t), bound, "{}", t.name);
            assert_eq!(lag(t), t.worst_lag(), "{}", t.name);
        }
    }

    #[test]
    fn a_cube_that_holds_a_figure_the_rules_stopped_drawing_is_dropped_at_once() {
        for tier in [FULL, REDUCED, LOW] {
            let mut s = Schedule::new(tier);
            let torch = PlanInput {
                torch: Some([1.0, 1.45, -3.0]),
                furnace: Some([4.5, 1.2, -9.5]),
                furnace_key: 7,
            };
            // an enemy (7) is drawn for 30 frames, so every cube has held it
            for _ in 0..30 {
                s.observe(&[7, u32::MAX], 1);
                s.plan(torch);
            }
            s.observe(&[7, u32::MAX], 1);
            let p = s.plan(torch);
            assert!(p.torch.is_some(), "{}: a published cube", tier.name);
            // the next frame it is not drawn: from here on no cube that held it is sampled
            s.observe(&[u32::MAX], 1);
            let p = s.plan(torch);
            assert!(
                p.torch.is_none_or(|c| c.lag == 0),
                "{}: a torch cube that held the enemy",
                tier.name
            );
            assert!(
                p.furnace_characters.is_none_or(|c| c.lag == 0),
                "{}: a characters cube from before",
                tier.name
            );
            // a cube sampled later was begun after the enemy left
            for _ in 0..12 {
                s.observe(&[u32::MAX], 1);
                let p = s.plan(torch);
                if let Some(c) = p.torch {
                    assert!(c.lag <= tier.worst_lag(), "{}", tier.name);
                }
            }
            // and the static cube, which holds no figure, stays
            assert!(s.plan(torch).furnace_static.is_some());
        }
    }

    #[test]
    fn the_characters_view_is_cleared_when_a_static_refresh_takes_the_budget() {
        let mut s = Schedule::new(FULL);
        let at = |key| PlanInput {
            torch: Some([1.0, 1.45, -3.0]),
            furnace: Some([4.5, 1.2, -9.5]),
            furnace_key: key,
        };
        for _ in 0..5 {
            s.observe(&[u32::MAX], 1);
            assert!(s.plan(at(1)).furnace_characters.is_some());
        }
        // a new key: the static cube and the torch take the whole budget this frame
        s.observe(&[u32::MAX], 1);
        let p = s.plan(at(2));
        assert!(p.characters_skipped);
        assert!(p.furnace_characters.is_none(), "no stale characters view");
    }

    #[test]
    fn another_floor_drops_every_cube() {
        for tier in [FULL, REDUCED, LOW] {
            let mut s = Schedule::new(tier);
            let on = PlanInput {
                torch: Some([1.0, 1.45, -3.0]),
                furnace: Some([4.5, 1.2, -9.5]),
                furnace_key: 7,
            };
            s.observe(&[u32::MAX], 1);
            s.plan(on);
            s.observe(&[u32::MAX], 1);
            assert!(s.plan(on).furnace_static.is_some());
            // another floor: a fresh light state, so the first frame draws every cube whole
            s.observe(&[u32::MAX], 2);
            let p = s.plan(PlanInput {
                furnace_key: 8,
                ..on
            });
            assert!(p.torch.is_some_and(|c| c.lag == 0), "{}", tier.name);
            assert!(
                p.furnace_static.is_some_and(|c| c.lag == 0),
                "{}",
                tier.name
            );
            assert_eq!(p.faces(), tier.cold_faces(), "{}", tier.name);
        }
    }

    #[test]
    fn a_missing_torch_cube_is_drawn_whole_the_frame_it_is_wanted_after_a_start_a_drop_a_relight_or_a_cut()
     {
        for tier in [FULL, REDUCED, LOW] {
            let on = PlanInput {
                torch: Some([1.0, 1.45, -3.0]),
                furnace: None,
                furnace_key: 0,
            };
            // the plan of the frame the event happens on: the torch cube is whole, current (lag 0),
            // published (so never dark and never lit without a cube), and the cap holds (no
            // static cube is in play)
            let whole = |s: &mut Schedule, input: PlanInput, what: &str| {
                let p = s.plan(input);
                let torch_faces: u32 = p
                    .jobs
                    .iter()
                    .filter(|j| j.cube == CubeKind::Torch)
                    .map(|j| j.count)
                    .sum();
                assert_eq!(torch_faces, FACES, "{}: {what}: a whole cube", tier.name);
                assert!(
                    p.torch.is_some_and(|c| c.lag == 0),
                    "{}: {what}: a current cube",
                    tier.name
                );
                assert!(
                    p.faces() <= tier.cap_faces,
                    "{}: {what}: the cap",
                    tier.name
                );
            };
            // frames, out of `n`, on which a lit torch has no published cube
            let missing = |s: &mut Schedule, n: usize, input: PlanInput| {
                (0..n)
                    .filter(|_| input.torch.is_some() && s.plan(input).torch.is_none())
                    .count()
            };
            let mut s = Schedule::new(tier);
            whole(&mut s, on, "a start");
            assert_eq!(missing(&mut s, 20, on), 0, "{}: settled", tier.name);
            // every frame has a cube, though the figures change
            s.observe(&[u32::MAX, 5], 1);
            assert_eq!(missing(&mut s, 20, on), 0, "{}: figures change", tier.name);
            // a figure the cube held leaves the drawn set: a whole new cube that frame
            s.observe(&[u32::MAX], 1);
            whole(&mut s, on, "a drop");
            assert_eq!(missing(&mut s, 20, on), 0, "{}: after a drop", tier.name);
            // the torch goes out and is lit again: whole at once, under the cap
            s.plan(PlanInput { torch: None, ..on });
            whole(&mut s, on, "a relight");
            // a cut
            s.reset();
            whole(&mut s, on, "a cut");
            assert_eq!(missing(&mut s, 20, on), 0, "{}: after a cut", tier.name);
        }
    }

    #[test]
    fn a_fire_that_comes_into_sight_mid_play_is_drawn_under_the_cap_and_whole_at_once() {
        // The torch has been published for a while and the level's fire is not seen (the light feed
        // skips unseen tiles, so the furnace is None). When it comes into sight the schedule is
        // not fresh: no frame, that one or after, draws more than the cap, and the static cube is
        // whole on that same frame (the cap has room for its 6 faces and the torch's share).
        for tier in [FULL, REDUCED, LOW] {
            let mut s = Schedule::new(tier);
            let torch_only = PlanInput {
                torch: Some([1.0, 1.45, -3.0]),
                furnace: None,
                furnace_key: 0,
            };
            let with_fire = PlanInput {
                furnace: Some([4.5, 1.2, -9.5]),
                furnace_key: 7,
                ..torch_only
            };
            for _ in 0..30 {
                s.observe(&[u32::MAX], 1);
                s.plan(torch_only);
            }
            let mut static_whole_after = None;
            for f in 0..12 {
                s.observe(&[u32::MAX], 1);
                let p = s.plan(with_fire);
                assert!(
                    p.faces() <= tier.cap_faces,
                    "{} frame {f}: {} faces over the cap {}",
                    tier.name,
                    p.faces(),
                    tier.cap_faces
                );
                if static_whole_after.is_none() && p.furnace_static.is_some() {
                    static_whole_after = Some(f);
                }
            }
            assert_eq!(
                static_whole_after,
                Some(0),
                "{}: the static cube is whole on the frame the fire is seen",
                tier.name
            );
            // the fire is lost (the furnace is None, which clears the furnace's cache) and regained
            // on the same floor, twice: every frame keeps to the cap and the static cube is whole
            // again on the frame it returns
            for round in 0..2 {
                for f in 0..5 {
                    s.observe(&[u32::MAX], 1);
                    let p = s.plan(torch_only);
                    assert!(
                        p.faces() <= tier.cap_faces && p.furnace_static.is_none(),
                        "{} round {round} lost frame {f}",
                        tier.name
                    );
                }
                for f in 0..6 {
                    s.observe(&[u32::MAX], 1);
                    let p = s.plan(with_fire);
                    assert!(
                        p.faces() <= tier.cap_faces,
                        "{} round {round} regained frame {f}: {} faces over the cap {}",
                        tier.name,
                        p.faces(),
                        tier.cap_faces
                    );
                    assert!(
                        p.furnace_static.is_some(),
                        "{} round {round} regained frame {f}: the static cube is whole at once",
                        tier.name
                    );
                }
            }
            // the fire comes into sight on the frame an enemy leaves the drawn set, so the torch's
            // whole rebuild takes its share first: the cap still holds and the static cube waits
            // two frames at most
            let mut s = Schedule::new(tier);
            for _ in 0..30 {
                s.observe(&[u32::MAX, 5], 1);
                s.plan(torch_only);
            }
            let mut whole_at = None;
            for f in 0..12 {
                s.observe(&[u32::MAX], 1);
                let p = s.plan(with_fire);
                assert!(
                    p.faces() <= tier.cap_faces,
                    "{} frame {f}: {} faces over the cap",
                    tier.name,
                    p.faces()
                );
                if whole_at.is_none() && p.furnace_static.is_some() {
                    whole_at = Some(f);
                }
            }
            assert!(
                whole_at.is_some_and(|f| f <= 2),
                "{}: the static cube is whole within 3 frames: {whole_at:?}",
                tier.name
            );
        }
    }

    #[test]
    fn a_discarded_plan_is_put_back_and_nothing_is_published_for_faces_never_drawn() {
        // The lighting pass saves the schedule before a plan and, when it discards the draws (the
        // casters do not fit one buffer), restores it and calls `forgo_cold`. A cube is then
        // published only after all six of its faces were in plans that were really drawn.
        for tier in [FULL, REDUCED, LOW] {
            let input = PlanInput {
                torch: Some([1.0, 1.45, -3.0]),
                furnace: Some([4.5, 1.2, -9.5]),
                furnace_key: 7,
            };
            let mut s = Schedule::new(tier);
            let (mut torch_drawn, mut static_drawn) = (0_u32, 0_u32);
            let (mut torch_ok, mut static_ok) = (false, false);
            for f in 0..14 {
                s.observe(&[u32::MAX], 1);
                let saved = s.clone();
                let p = s.plan(input);
                if f < 3 {
                    // discarded: nothing was drawn, nothing may have moved
                    s = saved;
                    s.forgo_cold();
                    continue;
                }
                assert!(
                    p.faces() <= tier.cap_faces,
                    "{} frame {f}: the capped plan after a discarded cold batch: {}",
                    tier.name,
                    p.faces()
                );
                for j in &p.jobs {
                    match j.cube {
                        CubeKind::Torch => torch_drawn += j.count,
                        CubeKind::FurnaceStatic => static_drawn += j.count,
                        CubeKind::FurnaceCharacters => {}
                    }
                }
                if p.torch.is_some() {
                    assert!(torch_drawn >= FACES, "{} frame {f}: torch", tier.name);
                    torch_ok = true;
                }
                if p.furnace_static.is_some() {
                    assert!(static_drawn >= FACES, "{} frame {f}: static", tier.name);
                    static_ok = true;
                }
            }
            assert!(torch_ok && static_ok, "{}: both cubes arrive", tier.name);
        }
    }

    #[test]
    fn a_dropped_torch_cube_and_a_stale_static_cube_in_one_frame_still_hold_the_cap() {
        // The torch cube is whole first; the static refresh takes what the cap leaves, so the
        // cap holds on any frame but the cold one. The old static cube stays in use meanwhile.
        for tier in [FULL, REDUCED, LOW] {
            let mut s = Schedule::new(tier);
            let at = |key| PlanInput {
                torch: Some([1.0, 1.45, -3.0]),
                furnace: Some([4.5, 1.2, -9.5]),
                furnace_key: key,
            };
            for _ in 0..30 {
                s.observe(&[u32::MAX, 5], 1);
                s.plan(at(1));
            }
            // an enemy leaves the drawn set on the frame the static key changes
            let mut worst = 0;
            for f in 0..12 {
                s.observe(&[u32::MAX], 1);
                let p = s.plan(at(2));
                worst = worst.max(p.faces());
                assert!(
                    p.torch.is_some_and(|c| c.lag <= tier.worst_lag()),
                    "{} frame {f}",
                    tier.name
                );
                assert!(
                    p.furnace_static.is_some(),
                    "{} frame {f}: the old static cube stays in use",
                    tier.name
                );
            }
            assert!(worst <= tier.cap_faces, "{}: {worst}", tier.name);
        }
    }

    #[test]
    fn id_sets_compare_as_subsets() {
        assert!(subset(&[], &[]));
        assert!(subset(&[2, 5], &[1, 2, 5, 9]));
        assert!(!subset(&[2, 6], &[1, 2, 5, 9]));
        assert!(!subset(&[3], &[]));
        let mut v = vec![1, 4];
        merge_ids(&mut v, &[2, 4]);
        assert_eq!(v, [1, 2, 4]);
    }

    #[test]
    fn two_buffers_alternate_and_the_published_one_is_never_the_one_being_drawn() {
        for tier in [FULL, REDUCED, LOW] {
            let mut s = Schedule::new(tier);
            for f in 0..200 {
                let p = s.plan(PlanInput {
                    torch: Some([f as f32, 1.45, -3.0]),
                    furnace: None,
                    furnace_key: 0,
                });
                if let (Some(published), Some(job)) =
                    (p.torch, p.jobs.iter().find(|j| j.cube == CubeKind::Torch))
                {
                    // a refresh that completes this frame publishes the buffer it drew into;
                    // otherwise the draw goes to the other buffer
                    let completes = job.first + job.count == FACES;
                    if completes {
                        assert_eq!(published.slot, job.slot);
                    } else {
                        assert_ne!(published.slot, job.slot, "{} frame {f}", tier.name);
                    }
                }
            }
        }
    }

    #[test]
    fn a_light_that_goes_out_drops_its_cube() {
        let mut s = Schedule::new(FULL);
        let on = PlanInput {
            torch: Some([0.0, 1.45, 0.0]),
            furnace: None,
            furnace_key: 0,
        };
        assert!(s.plan(on).torch.is_some());
        let off = PlanInput { torch: None, ..on };
        let p = s.plan(off);
        assert!(p.torch.is_none() && p.jobs.is_empty());
    }

    #[test]
    fn the_moon_map_is_a_power_of_two_snapped_to_its_texel() {
        // the last three do not fit a map of 512 m: the map grows and its texels get coarser
        for dims in [
            (24_u16, 20_u16),
            (68, 22),
            (120, 60),
            (300, 300),
            (600, 12),
            (2000, 12),
            (4000, 250),
        ] {
            let m = MoonMap::fit(dims, [-0.3, 0.8, 0.5], 2048, 0.0);
            assert!(pow2(m.s), "{dims:?}: {}", m.s);
            assert_eq!(m.u0 % m.t, 0.0);
            assert_eq!(m.v0 % m.t, 0.0);
            // every corner of the level's box lands inside the map
            for x in [0.0, f32::from(dims.0)] {
                for z in [-f32::from(dims.1), 0.0] {
                    for y in [0.0, 2.0, TOP_OF_WORLD] {
                        let (tx, ty) = m.texel([x, y, z]);
                        assert!(
                            tx >= 0.0 && ty >= 0.0 && tx < m.n as f32 && ty < m.n as f32,
                            "{dims:?} {x} {y} {z}: {tx} {ty}"
                        );
                        let d = m.depth([x, y, z]);
                        assert!((0.0..=1.0).contains(&d), "{d}");
                    }
                }
            }
        }
    }

    #[test]
    fn two_points_on_one_moon_ray_share_a_texel_and_the_one_nearer_the_moon_has_less_depth() {
        let m = MoonMap::fit((24, 20), [-0.3, 0.8, 0.5], 2048, 0.0);
        let p = [10.0, 0.0, -5.0];
        let q = lerp(p, add(p, scale(m.dir, 3.0)), 1.0);
        let (a, b) = (m.texel(p), m.texel(q));
        assert!(
            (a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() < 1e-2,
            "{a:?} {b:?}"
        );
        assert!(
            m.depth(q) < m.depth(p),
            "nearer the moon is a smaller depth"
        );
    }

    #[test]
    fn the_cube_lookup_covers_every_direction_and_stays_inside_the_face() {
        // the six axes land on their faces' centres
        let axes = [
            ([1.0, 0.0, 0.0], 0),
            ([-1.0, 0.0, 0.0], 1),
            ([0.0, 1.0, 0.0], 2),
            ([0.0, -1.0, 0.0], 3),
            ([0.0, 0.0, 1.0], 4),
            ([0.0, 0.0, -1.0], 5),
        ];
        for (v, face) in axes {
            let (f, x, y) = cube_lookup(v, 256);
            assert_eq!(f, face);
            assert!((x - 128.0).abs() < 1e-3 && (y - 128.0).abs() < 1e-3);
        }
        // a sweep of directions: the texel is always on the face (the field of view is wider
        // than 90 degrees, so the face's edge is a little inside its texels)
        for i in 0..2000 {
            let t = i as f32 * 0.0137;
            let v = [t.sin() * 2.0 - 0.3, (t * 1.7).cos(), (t * 2.3).sin() + 0.2];
            if dot(v, v) < 1e-4 {
                continue;
            }
            let (_, x, y) = cube_lookup(v, 256);
            assert!(
                (0.0..256.0).contains(&x) && (0.0..256.0).contains(&y),
                "{v:?} {x} {y}"
            );
        }
    }

    #[test]
    fn culling_keeps_what_can_reach_a_face_and_drops_the_rest() {
        let unit = |x: f32, y: f32, z: f32| Inst::boxed(1, 128, [x, y, z], [1.0, 1.0, 1.0]);
        let origin = [0.0, 1.0, 0.0];
        let insts = [
            unit(3.0, 1.0, 0.0),  // east, in range
            unit(-3.0, 1.0, 0.0), // west
            unit(30.0, 1.0, 0.0), // east, out of range
            unit(0.0, 1.0, 0.0),  // holds the light
        ];
        let east = cull_for_face(&insts, origin, 6.0, 0, None, 0);
        assert_eq!(east.len(), 1);
        assert_eq!(east[0].pos, [3.0, 1.0, 0.0]);
        let west = cull_for_face(&insts, origin, 6.0, 1, None, 0);
        assert_eq!(west.len(), 1);
        assert_eq!(west[0].pos, [-3.0, 1.0, 0.0]);
        // skipping index 0 (the bearer) removes the east piece
        assert!(cull_for_face(&insts, origin, 6.0, 0, Some(0), 0).is_empty());
        // an instance in the corner reaches the two faces it is next to
        let corner = [unit(2.5, 1.0, 2.5)];
        let hit: Vec<u32> = (0..6)
            .filter(|f| !cull_for_face(&corner, origin, 6.0, *f, None, 0).is_empty())
            .collect();
        assert_eq!(hit, vec![0, 4]);
    }

    fn pow2(x: f32) -> bool {
        x > 0.0 && (x.log2() - x.log2().round()).abs() < 1e-6
    }

    #[test]
    fn fnv_changes_with_every_byte() {
        let a = fnv1a(0, &[1, 2, 3]);
        assert_ne!(a, fnv1a(0, &[1, 2, 4]));
        assert_ne!(a, fnv1a(1, &[1, 2, 3]));
        assert_eq!(a, fnv1a(0, &[1, 2, 3]));
    }
}
