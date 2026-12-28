//! The light and shadow side of the frame graph: the moon map, the torch and furnace distance
//! cubes (each measured from the point it was captured at, with a cap on the faces drawn in one
//! frame), and the light list the lighting pass reads. The furnace
//! is the one static fire that casts shadows, as a rule the one nearest the party.
//!
//! The CPU decisions (what to refresh this frame, from which origin, how many faces) are
//! `shadow.rs`'s schedule; this file turns them into render passes. Every pass is a fragment
//! shader and every read a `textureLoad`.

use super::binds::{CUBE, CUBE_FORMAT, DEPTH_FORMAT, MOON};
use super::resources::{Tex, make_tex, texture_group};
use super::scene_renderer::{MeshBuffers, module, pipeline, vertex_buffers};
use super::shadow::{
    CUBE_CLEAR, CUBE_FACES, CUBE_NEAR, CubeKind, FACES, FOV_K, MOON_ANGULAR_RADIUS, MoonMap, Plan,
    PlanInput, Published, Schedule, ShadowTier, cull_for_face_into, fnv1a,
};
use crate::scene::geometry::{Batch, INSTANCE_STRIDE, Inst, Mesh};
use crate::scene::lights::{LightFeed, PointLight};
use crate::scene::math::V3;
use crate::scene::snapshot::FrameSnapshot;

/// The light list's slots (the shader's `L_*` constants).
mod slot {
    pub const MOON_DIR: usize = 0;
    pub const MOON_COL: usize = 1;
    pub const SKY: usize = 2;
    pub const MAP0: usize = 3;
    pub const MAP1: usize = 4;
    pub const TORCH: usize = 5;
    pub const TORCH_COL: usize = 6;
    pub const TORCH_ORG: usize = 7;
    pub const FURN: usize = 8;
    pub const FURN_COL: usize = 9;
    pub const FURN_ORG: usize = 10;
    pub const FURN_CORG: usize = 11;
    pub const ACC: usize = 12;
}

/// The flag bits in the moon direction's `w` (the shader's `F_*`).
mod flag {
    pub const TORCH_CUBE: u32 = 2;
    pub const FURN_STATIC: u32 = 4;
    pub const FURN_CHARS: u32 = 8;
    pub const TORCH_ON: u32 = 16;
    pub const FURN_ON: u32 = 32;
    pub const MOON_SHADOW: u32 = 64;
    pub const CUBE_SHADOWS: u32 = 128;
}

/// Slots in the light list.
pub const LIGHT_SLOTS: usize = 32;
/// Bytes in the light list.
pub const LIGHT_BYTES: u64 = (LIGHT_SLOTS * 16) as u64;
/// Slots in a shadow pass's block.
const SU_SLOTS: usize = 8;
const SU_BYTES: u64 = (SU_SLOTS * 16) as u64;

/// A shadow cube: a 2D array of six `R16Float` faces.
struct CubeTex {
    texture: wgpu::Texture,
    array_view: wgpu::TextureView,
    face_views: Vec<wgpu::TextureView>,
}

fn make_cube(device: &wgpu::Device, label: &str, size: u32) -> CubeTex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: FACES,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CUBE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let array_view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let face_views = (0..FACES)
        .map(|layer| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    CubeTex {
        texture,
        array_view,
        face_views,
    }
}

/// One face's uniform block and its bind group.
struct FaceRes {
    buf: wgpu::Buffer,
    group: wgpu::BindGroup,
}

fn make_su(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, label: &str) -> FaceRes {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: SU_BYTES,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }],
    });
    FaceRes { buf, group }
}

/// A cube light's textures: one or two buffers, a depth scratch and a uniform block a face.
struct CubeSet {
    size: u32,
    cubes: Vec<CubeTex>,
    scratch: Tex,
    faces: Vec<FaceRes>,
}

impl CubeSet {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        label: &str,
        size: u32,
        buffers: usize,
    ) -> CubeSet {
        CubeSet {
            size,
            cubes: (0..buffers)
                .map(|_| make_cube(device, label, size))
                .collect(),
            scratch: make_tex(
                device,
                "cube depth scratch",
                (size, size),
                DEPTH_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            ),
            faces: (0..FACES).map(|_| make_su(device, layout, label)).collect(),
        }
    }
}

struct MoonRes {
    size: u32,
    map: Tex,
    su: FaceRes,
}

/// What a step of the shadow passes draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepKind {
    Moon,
    Face {
        cube: CubeKind,
        slot: usize,
        face: usize,
    },
}

struct Step {
    kind: StepKind,
    /// `(kit piece, first instance, count)` into the casters buffer.
    ranges: Vec<(u8, u32, u32)>,
}

/// Work counters of the shadow passes of one frame (faces rendered, triangles drawn).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShadowStats {
    /// Cube faces planned (and encoded as passes) this frame, all cubes together. A face whose
    /// cube is missing is not planned, so the two agree.
    pub cube_faces: u32,
    /// Triangles drawn by the moon pass and the cube faces.
    pub triangles: u64,
    /// Draw calls of the shadow passes.
    pub draws: u32,
    /// The torch cube's age in frames (since its capture began) at the lighting pass.
    pub torch_lag: Option<u64>,
    /// Whether the furnace's characters cube was left alone for lack of budget.
    pub characters_skipped: bool,
}

/// Casters of the frame's shadow passes, packed one after another in one buffer.
#[derive(Default)]
struct CasterSet {
    bytes: Vec<u8>,
}

impl CasterSet {
    /// Appends `insts`, grouped by piece, and returns their draw ranges.
    fn push(&mut self, insts: &[Inst]) -> Vec<(u8, u32, u32)> {
        let base = u32::try_from(self.bytes.len() as u64 / INSTANCE_STRIDE).unwrap_or(0);
        let batch = Batch::new(insts);
        self.bytes.extend_from_slice(&batch.bytes);
        batch
            .ranges
            .iter()
            .map(|(k, first, n)| (*k, base + first, *n))
            .collect()
    }
}

fn tris_of(ranges: &[(u8, u32, u32)], kit: &[Mesh]) -> u64 {
    ranges
        .iter()
        .map(|(k, _, n)| u64::from(*n) * u64::from(kit.get(usize::from(*k)).map_or(0, Mesh::tris)))
        .sum()
}

/// The shadow passes and the state that survives from frame to frame.
pub struct Lighting {
    tier: ShadowTier,
    schedule: Schedule,
    /// The schedule as it was before this frame's plan, so a frame whose draws are discarded (the
    /// caster buffer would not fit) can put it back: the schedule must not move past faces the GPU
    /// never drew.
    saved: Schedule,
    /// A smaller caster-buffer limit than the device's, for tests that force a discard.
    caster_limit: Option<u64>,
    shadows: bool,
    moon_pipe: wgpu::RenderPipeline,
    cube_pipe: wgpu::RenderPipeline,
    su_layout: wgpu::BindGroupLayout,
    tiles_layout: wgpu::BindGroupLayout,
    tiles_group: Option<wgpu::BindGroup>,
    moon: Option<MoonRes>,
    torch: Option<CubeSet>,
    fstatic: Option<CubeSet>,
    fchars: Option<CubeSet>,
    casters: Option<(wgpu::Buffer, u64)>,
    lights: wgpu::Buffer,
    dummy_depth: Tex,
    dummy_cube: CubeTex,
    /// The position of the fire whose cube is cast (by position: the list's indices move).
    shadowed_fire: Option<V3>,
    steps: Vec<Step>,
    plan: Plan,
    stats: ShadowStats,
    /// Storage the frame's casters are packed into, kept from frame to frame.
    caster_bytes: Vec<u8>,
    /// Storage one face's culled instances go through, kept from frame to frame.
    cull: Vec<Inst>,
}

/// How much closer than the current one another fire must be (metres) before the furnace's
/// cube moves to it.
const FIRE_HYSTERESIS: f32 = 2.0;

impl Lighting {
    /// Builds the two shadow pipelines and the dummy textures the lighting pass binds when a
    /// shadow map is absent. `su_layout` is the layout of a shadow pass's uniform block,
    /// `tiles_layout` the one-`Uint`-texture layout.
    pub fn new(
        device: &wgpu::Device,
        tier: ShadowTier,
        su_layout: wgpu::BindGroupLayout,
        tiles_layout: wgpu::BindGroupLayout,
    ) -> Lighting {
        let m_moon = module(
            device,
            "shadow moon",
            include_str!("../../shaders/scene/shadow_moon.wgsl"),
        );
        let m_cube = module(
            device,
            "shadow cube",
            include_str!("../../shaders/scene/shadow_cube.wgsl"),
        );
        let buffers = vertex_buffers();
        let moon_pipe = pipeline(
            device,
            &MOON,
            &m_moon,
            &[&su_layout, &tiles_layout],
            &[],
            &buffers,
            None,
        );
        let cube_pipe = pipeline(
            device,
            &CUBE,
            &m_cube,
            &[&su_layout, &tiles_layout],
            &[],
            &buffers,
            None,
        );
        let lights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("light list"),
            size: LIGHT_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let dummy_depth = make_tex(
            device,
            "no moon map",
            (1, 1),
            DEPTH_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        Lighting {
            tier,
            schedule: Schedule::new(tier),
            saved: Schedule::new(tier),
            caster_limit: None,
            shadows: true,
            moon_pipe,
            cube_pipe,
            su_layout,
            tiles_layout,
            tiles_group: None,
            moon: None,
            torch: None,
            fstatic: None,
            fchars: None,
            casters: None,
            lights,
            dummy_depth,
            dummy_cube: make_cube(device, "no cube", 1),
            shadowed_fire: None,
            steps: Vec::new(),
            plan: Plan::default(),
            stats: ShadowStats::default(),
            caster_bytes: Vec::new(),
            cull: Vec::new(),
        }
    }

    /// The shadow knobs in use.
    pub fn tier(&self) -> ShadowTier {
        self.tier
    }

    /// Changes the shadow knobs: the maps and cubes are rebuilt on the next frame and every cube
    /// starts again.
    pub fn set_tier(&mut self, tier: ShadowTier) {
        if tier != self.tier {
            self.tier = tier;
            self.schedule = Schedule::new(tier);
            self.moon = None;
            self.torch = None;
            self.fstatic = None;
            self.fchars = None;
        }
    }

    /// Whether shadows are drawn (the moon map and the cubes).
    pub fn shadows(&self) -> bool {
        self.shadows
    }

    /// Turns every shadow on or off.
    pub fn set_shadows(&mut self, on: bool) {
        if on != self.shadows {
            // every cube starts again: none of the old ones may be sampled
            self.schedule.reset();
        }
        self.shadows = on;
    }

    /// Limits the caster buffer to `limit` bytes (never above the device's), so a test can force
    /// the frame that draws no shadows; `None` is the device's limit.
    pub fn set_caster_limit(&mut self, limit: Option<u64>) {
        self.caster_limit = limit;
    }

    /// Work counters of the last frame's shadow passes.
    pub fn stats(&self) -> ShadowStats {
        self.stats
    }

    /// The last frame's plan: which faces were drawn and which cubes were sampled.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The position of the fire whose cube is cast this frame, if any.
    pub fn shadowed_fire(&self) -> Option<V3> {
        self.shadowed_fire
    }

    /// Binds the tile texture the shadow passes read (after the tile texture is made or
    /// replaced).
    pub fn set_tiles(&mut self, device: &wgpu::Device, tiles: &wgpu::TextureView) {
        self.tiles_group = Some(texture_group(
            device,
            "shadow inputs",
            &self.tiles_layout,
            &[tiles],
        ));
    }

    fn ensure_resources(&mut self, device: &wgpu::Device, need_torch: bool, need_furnace: bool) {
        let t = self.tier;
        if self.moon.as_ref().map(|m| m.size) != Some(t.moon_map) {
            self.moon = Some(MoonRes {
                size: t.moon_map,
                map: make_tex(
                    device,
                    "moon map",
                    (t.moon_map, t.moon_map),
                    DEPTH_FORMAT,
                    wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC,
                ),
                su: make_su(device, &self.su_layout, "moon map block"),
            });
        }
        if need_torch && self.torch.as_ref().map(|c| c.size) != Some(t.torch_cube) {
            self.torch = Some(CubeSet::new(
                device,
                &self.su_layout,
                "torch cube",
                t.torch_cube,
                2,
            ));
        }
        if need_furnace {
            if self.fstatic.as_ref().map(|c| c.size) != Some(t.furnace_cube) {
                self.fstatic = Some(CubeSet::new(
                    device,
                    &self.su_layout,
                    "furnace static cube",
                    t.furnace_cube,
                    2,
                ));
            }
            if t.furnace_characters && self.fchars.as_ref().map(|c| c.size) != Some(t.furnace_cube)
            {
                self.fchars = Some(CubeSet::new(
                    device,
                    &self.su_layout,
                    "furnace characters cube",
                    t.furnace_cube,
                    1,
                ));
            }
        }
    }

    /// The furnace's cache key: what its static cube depends on.
    fn furnace_key(cube: u32, snap: &FrameSnapshot, light: &PointLight) -> u64 {
        // the static data is hashed once, with the dressing
        let mut h = fnv1a(0, &snap.static_key.to_le_bytes());
        for c in light.pos.iter().chain([light.radius].iter()) {
            h = fnv1a(h, &c.to_bits().to_le_bytes());
        }
        h = fnv1a(h, &cube.to_le_bytes());
        // the seen tiles round the fire: the cube discards geometry on a tile that is not seen
        let (w, hgt) = (i64::from(snap.dims.0), i64::from(snap.dims.1));
        let r = light.radius.ceil() as i64 + 1;
        let (cx, cy) = (light.pos[0].floor() as i64, (-light.pos[2]).floor() as i64);
        for ty in (cy - r).max(0)..=(cy + r).min(hgt - 1) {
            for tx in (cx - r).max(0)..=(cx + r).min(w - 1) {
                let seen = snap.tiles.get((ty * w + tx) as usize).map_or(0, |t| t[1]);
                h = fnv1a(h, &[seen]);
            }
        }
        h
    }

    /// Plans the frame's shadow work, writes every uniform block and caster list, and writes
    /// the light list. Call once a frame before [`Lighting::encode_shadows`].
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        snap: &FrameSnapshot,
        feed: &LightFeed,
        kit: &[Mesh],
    ) {
        let t = self.tier;
        // which fire the furnace cube is cast from
        let focus = snap.focus;
        let best = feed.nearest_fire(focus);
        let d2 = |i: usize| {
            feed.fires.get(i).map_or(f32::MAX, |f| {
                ((f.pos[0] - focus[0]).powi(2) + (f.pos[2] - focus[2]).powi(2)).sqrt()
            })
        };
        // the shadowed fire is remembered by its position, not its place in the list: the list
        // loses and gains fires as tiles are seen, and an index would then name another fire
        let current = self
            .shadowed_fire
            .and_then(|p| feed.fires.iter().position(|f| f.pos == p));
        let chosen = match (current, best) {
            (Some(cur), Some(b)) if cur != b && d2(b) + FIRE_HYSTERESIS < d2(cur) => Some(b),
            (Some(cur), _) => Some(cur),
            (None, b) => b,
        };
        let fire = chosen.and_then(|i| feed.fires.get(i).map(|f| (i, *f)));
        self.shadowed_fire = fire.map(|(_, f)| f.pos);
        let torch = feed.torch;
        self.ensure_resources(
            device,
            torch.is_some() && self.shadows,
            fire.is_some() && self.shadows,
        );

        // the schedule
        let key = match &fire {
            Some((_, f)) => Self::furnace_key(self.tier.furnace_cube, snap, f),
            None => 0,
        };
        self.steps.clear();
        self.stats = ShadowStats::default();
        self.plan = if self.shadows {
            self.schedule
                .observe(&snap.drawn_figures(), snap.static_key);
            self.saved.clone_from(&self.schedule);
            self.schedule.plan(PlanInput {
                torch: torch.map(|l| l.pos),
                furnace: fire.map(|(_, f)| f.pos),
                furnace_key: key,
            })
        } else {
            Plan::default()
        };
        let mut plan = self.plan.clone();
        let level = snap.dims;
        let mut casters = CasterSet {
            bytes: std::mem::take(&mut self.caster_bytes),
        };
        casters.bytes.clear();

        let map = MoonMap::fit(level, feed.sky.moon_dir, t.moon_map, snap.top());
        if self.shadows
            && let Some(m) = self.moon.as_ref()
        {
            let block = [
                [map.u0, map.v0, 2.0 / map.s, map.kx],
                [
                    map.kz,
                    map.wmax,
                    1.0 / map.depth_metres(),
                    f32::from(level.0),
                ],
                [map.dir[0], map.dir[1], map.dir[2], f32::from(level.1)],
            ];
            queue.write_buffer(&m.su.buf, 0, &f32_bytes(&block));
            let ranges = casters.push(&snap.instances);
            self.steps.push(Step {
                kind: StepKind::Moon,
                ranges,
            });
        }

        // the cube faces
        let statics_end = snap.static_len.min(snap.instances.len());
        let (statics, figures) = snap.instances.split_at(statics_end);
        for job in &plan.jobs {
            let (set, insts, first, radius, skip) = match job.cube {
                CubeKind::Torch => (
                    self.torch.as_ref(),
                    &snap.instances[..],
                    0,
                    torch.map_or(0.0, |l| l.radius),
                    snap.party_instance,
                ),
                CubeKind::FurnaceStatic => (
                    self.fstatic.as_ref(),
                    statics,
                    0,
                    fire.map_or(0.0, |(_, f)| f.radius),
                    None,
                ),
                CubeKind::FurnaceCharacters => (
                    self.fchars.as_ref(),
                    figures,
                    statics_end,
                    fire.map_or(0.0, |(_, f)| f.radius),
                    None,
                ),
            };
            let Some(set) = set else {
                continue;
            };
            for face in job.first..job.first + job.count {
                let Some(res) = set.faces.get(face as usize) else {
                    continue;
                };
                let Some(f) = CUBE_FACES.get(face as usize) else {
                    continue;
                };
                let block = [
                    [f.right[0], f.right[1], f.right[2], 0.0],
                    [f.up[0], f.up[1], f.up[2], 0.0],
                    [f.fwd[0], f.fwd[1], f.fwd[2], 0.0],
                    [CUBE_NEAR, radius + 1.0, FOV_K, 0.0],
                    [job.origin[0], job.origin[1], job.origin[2], 0.0],
                    [f32::from(level.0), f32::from(level.1), 0.0, 0.0],
                ];
                queue.write_buffer(&res.buf, 0, &f32_bytes(&block));
                cull_for_face_into(&mut self.cull, insts, job.origin, radius, face, skip, first);
                let ranges = casters.push(&self.cull);
                self.steps.push(Step {
                    kind: StepKind::Face {
                        cube: job.cube,
                        slot: job.slot as usize,
                        face: face as usize,
                    },
                    ranges,
                });
            }
        }

        // upload the casters
        let need = (casters.bytes.len() as u64).max(INSTANCE_STRIDE);
        // A frame whose casters cannot fit one buffer neither draws nor samples shadow maps.
        let max_buffer = self
            .caster_limit
            .map_or(device.limits().max_buffer_size, |l| {
                l.min(device.limits().max_buffer_size)
            });
        let casters_fit = need <= max_buffer;
        if !casters_fit {
            self.steps.clear();
            self.plan = Plan::default();
            plan = Plan::default();
            casters.bytes.clear();
            if self.shadows {
                // nothing was drawn, so the schedule goes back to where it was: it must not
                // publish or advance past faces the GPU never saw. The next plan holds the cap on
                // faces in a frame, even if it is a first frame, which may otherwise draw every
                // cube whole: so the same oversize batch is not tried for ever.
                self.schedule.clone_from(&self.saved);
                self.schedule.forgo_cold();
            }
        }
        let need = need.min(max_buffer);
        if self.casters.as_ref().is_none_or(|(_, cap)| *cap < need) {
            let cap = need.next_power_of_two().min(max_buffer);
            self.casters = Some((
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shadow casters"),
                    size: cap,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                cap,
            ));
        }
        if let Some((buf, _)) = self.casters.as_ref()
            && !casters.bytes.is_empty()
        {
            queue.write_buffer(buf, 0, &casters.bytes);
        }
        self.caster_bytes = casters.bytes;

        // counters
        self.stats = ShadowStats {
            cube_faces: self
                .steps
                .iter()
                .filter(|s| matches!(s.kind, StepKind::Face { .. }))
                .count() as u32,
            triangles: self.steps.iter().map(|s| tris_of(&s.ranges, kit)).sum(),
            draws: self.steps.iter().map(|s| s.ranges.len() as u32).sum(),
            torch_lag: plan.torch.map(|p| p.lag),
            characters_skipped: plan.characters_skipped,
        };

        // the light list
        let block = self.light_block(feed, &map, &plan, fire, snap, self.shadows && casters_fit);
        queue.write_buffer(&self.lights, 0, &f32_bytes(&block));
    }

    fn light_block(
        &self,
        feed: &LightFeed,
        map: &MoonMap,
        plan: &Plan,
        fire: Option<(usize, PointLight)>,
        snap: &FrameSnapshot,
        sh: bool,
    ) -> [[f32; 4]; LIGHT_SLOTS] {
        let mut b = [[0.0_f32; 4]; LIGHT_SLOTS];
        let mut flags = 0_u32;
        let set = |b: &mut [[f32; 4]; LIGHT_SLOTS], i: usize, v: [f32; 4]| {
            if let Some(s) = b.get_mut(i) {
                *s = v;
            }
        };
        let v4 = |v: V3, w: f32| [v[0], v[1], v[2], w];
        if sh && self.moon.is_some() {
            flags |= flag::MOON_SHADOW | flag::CUBE_SHADOWS;
        }
        set(
            &mut b,
            slot::MOON_COL,
            v4(
                feed.sky.moon_colour,
                f32::from(u8::from(self.tier.moon_soft)),
            ),
        );
        set(&mut b, slot::SKY, v4(feed.sky.ambient, MOON_ANGULAR_RADIUS));
        set(&mut b, slot::MAP0, [map.u0, map.v0, map.t, map.n as f32]);
        set(
            &mut b,
            slot::MAP1,
            [map.kx, map.kz, map.wmax, 1.0 / map.depth_metres()],
        );
        // A torch without a cube would shine through walls. So with shadows on a lit torch has a
        // published cube on every frame: the schedule draws a missing one whole on the frame it is
        // wanted (its tests check this). The one exception is a frame whose casters do not fit the
        // buffer: its plan is empty, and the torch and the furnace light it without shadows.
        if let Some(t) = feed.torch {
            flags |= flag::TORCH_ON;
            set(&mut b, slot::TORCH, v4(t.pos, t.radius));
            let size = self.torch.as_ref().map_or(1, |c| c.size) as f32;
            set(&mut b, slot::TORCH_COL, v4(t.colour, size));
            if let (true, Some(p)) = (sh, plan.torch) {
                flags |= flag::TORCH_CUBE;
                set(&mut b, slot::TORCH_ORG, v4(p.origin, 0.0));
            }
        }
        if let Some((_, f)) = fire {
            flags |= flag::FURN_ON;
            set(&mut b, slot::FURN, v4(f.pos, f.radius));
            let ssize = self.fstatic.as_ref().map_or(1, |c| c.size) as f32;
            set(&mut b, slot::FURN_COL, v4(f.colour, ssize));
            let csize = self.fchars.as_ref().map_or(1, |c| c.size) as f32;
            if let (true, Some(p)) = (sh, plan.furnace_static) {
                flags |= flag::FURN_STATIC;
                set(&mut b, slot::FURN_ORG, v4(p.origin, csize));
            } else {
                set(&mut b, slot::FURN_ORG, v4([0.0; 3], csize));
            }
            if let (true, Some(p)) = (sh, plan.furnace_characters) {
                flags |= flag::FURN_CHARS;
                set(&mut b, slot::FURN_CORG, v4(p.origin, 0.0));
            }
        }
        let acc = feed.accents(fire.map(|(i, _)| i), snap.focus);
        for (i, a) in acc.iter().enumerate() {
            set(&mut b, slot::ACC + 2 * i, v4(a.pos, a.radius));
            set(&mut b, slot::ACC + 2 * i + 1, v4(a.colour, 0.0));
        }
        // the map's own direction (the moon is kept above the horizon there), so the pass that
        // drew the map and the lookup that reads it agree on depth
        set(&mut b, slot::MOON_DIR, v4(map.dir, flags as f32));
        b
    }

    /// Encodes the frame's shadow passes: the moon map, then each planned cube face.
    pub(super) fn encode_shadows(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        meshes: &[MeshBuffers],
    ) {
        let (Some(tiles), Some((casters, _))) = (self.tiles_group.as_ref(), self.casters.as_ref())
        else {
            return;
        };
        for step in &self.steps {
            match step.kind {
                StepKind::Moon => {
                    let Some(m) = self.moon.as_ref() else {
                        continue;
                    };
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("moon map"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(depth_clear(&m.map.view)),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&self.moon_pipe);
                    pass.set_bind_group(0, &m.su.group, &[]);
                    pass.set_bind_group(1, tiles, &[]);
                    draw_ranges(&mut pass, meshes, casters, &step.ranges);
                }
                StepKind::Face { cube, slot, face } => {
                    let set = match cube {
                        CubeKind::Torch => self.torch.as_ref(),
                        CubeKind::FurnaceStatic => self.fstatic.as_ref(),
                        CubeKind::FurnaceCharacters => self.fchars.as_ref(),
                    };
                    let Some(set) = set else {
                        continue;
                    };
                    let (Some(c), Some(res)) = (set.cubes.get(slot), set.faces.get(face)) else {
                        continue;
                    };
                    let Some(view) = c.face_views.get(face) else {
                        continue;
                    };
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("cube face"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                // a face is cleared before it is drawn: to "nothing here", far
                                // beyond any light's radius
                                load: wgpu::LoadOp::Clear(wgpu::Color {
                                    r: f64::from(CUBE_CLEAR),
                                    g: 0.0,
                                    b: 0.0,
                                    a: 0.0,
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(depth_clear(&set.scratch.view)),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&self.cube_pipe);
                    pass.set_bind_group(0, &res.group, &[]);
                    pass.set_bind_group(1, tiles, &[]);
                    draw_ranges(&mut pass, meshes, casters, &step.ranges);
                }
            }
        }
    }

    /// The lighting pass's bind group over this frame's inputs.
    #[allow(clippy::too_many_arguments)]
    pub fn light_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        albedo: &wgpu::TextureView,
        normal: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        tiles: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        fn published_view<'a>(
            set: Option<&'a CubeSet>,
            p: Option<Published>,
            dummy: &'a CubeTex,
        ) -> &'a wgpu::TextureView {
            match (set, p) {
                (Some(s), Some(p)) => s
                    .cubes
                    .get(p.slot as usize)
                    .map_or(&dummy.array_view, |c| &c.array_view),
                _ => &dummy.array_view,
            }
        }
        fn tex(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            }
        }
        let dummy = &self.dummy_cube;
        let plan = &self.plan;
        let moon = self
            .moon
            .as_ref()
            .filter(|_| self.shadows)
            .map_or(&self.dummy_depth.view, |m| &m.map.view);
        let entries = [
            tex(0, albedo),
            tex(1, normal),
            tex(2, depth),
            tex(3, tiles),
            wgpu::BindGroupEntry {
                binding: 4,
                resource: self.lights.as_entire_binding(),
            },
            tex(5, moon),
            tex(6, published_view(self.torch.as_ref(), plan.torch, dummy)),
            tex(
                7,
                published_view(self.fstatic.as_ref(), plan.furnace_static, dummy),
            ),
            tex(
                8,
                published_view(self.fchars.as_ref(), plan.furnace_characters, dummy),
            ),
        ];
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("light inputs"),
            layout,
            entries: &entries,
        })
    }

    /// The torch cube texture of buffer `slot` and its face size, for the readback tests.
    pub fn torch_cube(&self, slot: usize) -> Option<(&wgpu::Texture, u32)> {
        let s = self.torch.as_ref()?;
        Some((&s.cubes.get(slot)?.texture, s.size))
    }

    /// The moon map's depth texture and its size.
    pub fn moon_map(&self) -> Option<(&wgpu::Texture, u32)> {
        let m = self.moon.as_ref()?;
        Some((&m.map.texture, m.size))
    }

    /// Forgets every cube (a cut, a level change): the next frame refreshes them all.
    pub fn reset(&mut self) {
        self.schedule.reset();
        self.shadowed_fire = None;
    }
}

fn depth_clear(view: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(1.0),
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

fn draw_ranges(
    pass: &mut wgpu::RenderPass<'_>,
    meshes: &[MeshBuffers],
    casters: &wgpu::Buffer,
    ranges: &[(u8, u32, u32)],
) {
    for (kind, first, count) in ranges {
        if let Some(mesh) = meshes.get(usize::from(*kind)) {
            pass.set_vertex_buffer(0, mesh.vertex.slice(..));
            pass.set_vertex_buffer(1, casters.slice(..));
            pass.set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, *first..*first + *count);
        }
    }
}

/// `f32` slots as little-endian bytes.
fn f32_bytes<const N: usize>(slots: &[[f32; 4]; N]) -> Vec<u8> {
    slots
        .iter()
        .flat_map(|s| s.iter().flat_map(|f| f.to_le_bytes()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Dressing, snapshot::tile_centre};
    use rimedelve_game::{PROVING_LEVEL, parse_level, replay};

    fn snap() -> FrameSnapshot {
        let level = parse_level(PROVING_LEVEL).expect("level parses");
        let game = replay(level, &[]).expect("replay").0;
        FrameSnapshot::build(&game, &Dressing::from_game(&game))
    }

    #[test]
    fn the_furnace_key_follows_what_the_static_cube_depends_on() {
        let s = snap();
        let fire = PointLight {
            pos: tile_centre(8, 6, 1.2),
            colour: [1.0; 3],
            radius: 5.5,
        };
        let key = |s: &FrameSnapshot, cube: u32, light: &PointLight| {
            Lighting::furnace_key(cube, s, light)
        };
        let base = key(&s, 256, &fire);
        assert_eq!(base, key(&s, 256, &fire), "a pure function");
        // the figures are not in the static cube: moving the party changes nothing
        let mut moved = s.clone();
        if let Some(i) = moved.party_instance
            && let Some(p) = moved.instances.get_mut(i)
        {
            p.pos[0] += 1.0;
        }
        assert_eq!(base, key(&moved, 256, &fire));
        // a seen tile inside the fire's reach changes it; one far outside does not
        let (w, h) = s.dims;
        let at = |x: u16, y: u16| usize::from(y) * usize::from(w) + usize::from(x);
        let mut near = s.clone();
        let t = near.tiles.get_mut(at(8, 7)).expect("a tile");
        t[1] ^= 1;
        assert_ne!(base, key(&near, 256, &fire), "a seen tile in the radius");
        let mut far = s.clone();
        let far_tile = far.tiles.get_mut(at(w - 1, h - 1)).expect("a tile");
        far_tile[1] ^= 1;
        assert_eq!(
            base,
            key(&far, 256, &fire),
            "a seen tile far outside the radius"
        );
        // the static geometry (by the dressing's own key), the fire and the cube size each
        // change it
        let mut wall = s.clone();
        wall.static_key ^= 1;
        assert_ne!(base, key(&wall, 256, &fire));
        assert_ne!(
            base,
            key(
                &s,
                256,
                &PointLight {
                    radius: 6.0,
                    ..fire
                }
            )
        );
        assert_ne!(
            base,
            key(
                &s,
                256,
                &PointLight {
                    pos: tile_centre(9, 6, 1.2),
                    ..fire
                }
            )
        );
        assert_ne!(base, key(&s, 128, &fire));
    }

    #[test]
    fn the_light_slots_are_the_shaders_slots() {
        let source = include_str!("../../shaders/scene/light.wgsl");
        let read = |name: &str| -> usize {
            source
                .lines()
                .find_map(|l| {
                    let rest = l.strip_prefix(&format!("const {name}: u32 = "))?;
                    rest.split('u').next()?.trim().parse().ok()
                })
                .unwrap_or(usize::MAX)
        };
        let want = [
            ("L_MOON_DIR", slot::MOON_DIR),
            ("L_MOON_COL", slot::MOON_COL),
            ("L_SKY", slot::SKY),
            ("L_MAP0", slot::MAP0),
            ("L_MAP1", slot::MAP1),
            ("L_TORCH", slot::TORCH),
            ("L_TORCH_COL", slot::TORCH_COL),
            ("L_TORCH_ORG", slot::TORCH_ORG),
            ("L_FURN", slot::FURN),
            ("L_FURN_COL", slot::FURN_COL),
            ("L_FURN_ORG", slot::FURN_ORG),
            ("L_FURN_CORG", slot::FURN_CORG),
            ("L_ACC", slot::ACC),
        ];
        for (name, rust) in want {
            assert_eq!(read(name), rust, "{name}");
        }
        let flags = [
            ("F_TORCH_CUBE", flag::TORCH_CUBE),
            ("F_FURN_STATIC", flag::FURN_STATIC),
            ("F_FURN_CHARS", flag::FURN_CHARS),
            ("F_TORCH_ON", flag::TORCH_ON),
            ("F_FURN_ON", flag::FURN_ON),
            ("F_MOON_SHADOW", flag::MOON_SHADOW),
            ("F_CUBE_SHADOWS", flag::CUBE_SHADOWS),
        ];
        for (name, rust) in flags {
            assert_eq!(read(name), rust as usize, "{name}");
        }
        const { assert!(slot::ACC + 12 <= LIGHT_SLOTS) };
    }

    #[test]
    fn the_cube_face_table_in_the_shader_is_the_rust_table() {
        // the shader's `face_uv` switch, read as text: each case names the basis it overrides
        let source = include_str!("../../shaders/scene/light.wgsl");
        let table = [
            (
                "case 0",
                "right = vec3<f32>(0.0, 0.0, -1.0); fwd = vec3<f32>(1.0, 0.0, 0.0);",
            ),
            (
                "case 1",
                "right = vec3<f32>(0.0, 0.0, 1.0); fwd = vec3<f32>(-1.0, 0.0, 0.0);",
            ),
            (
                "case 2",
                "up = vec3<f32>(0.0, 0.0, -1.0); fwd = vec3<f32>(0.0, 1.0, 0.0);",
            ),
            (
                "case 3",
                "up = vec3<f32>(0.0, 0.0, 1.0); fwd = vec3<f32>(0.0, -1.0, 0.0);",
            ),
            (
                "default",
                "right = vec3<f32>(-1.0, 0.0, 0.0); fwd = vec3<f32>(0.0, 0.0, -1.0);",
            ),
        ];
        for (case, body) in table {
            assert!(
                source.contains(&format!("{case}: {{ {body} }}")),
                "{case} is not as the Rust table has it"
            );
        }
        // the Rust table, spelled the same way
        let want = [
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
            ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]),
            ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
            ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]),
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
        ];
        for (f, (r, u, w)) in CUBE_FACES.iter().zip(want) {
            assert_eq!((f.right, f.up, f.fwd), (r, u, w));
        }
        assert_eq!(
            format!("const FOV_K: f32 = {FOV_K:.4};"),
            "const FOV_K: f32 = 1.0724;"
        );
        assert!(source.contains("const FOV_K: f32 = 1.0724;"));
    }
}
