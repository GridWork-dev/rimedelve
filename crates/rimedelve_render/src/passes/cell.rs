//! The cell stage: the passes from the lit picture to the cell textures and the final draw.
//!
//! ```text
//! G-buffer + lit radiance -> gather (zones, edges) -> smooth (history) -> decide (glyph, ink,
//!   background) -> clarity (gain per cell, full tier) -> [final draw reads cells, atlas, gain]
//! ```
//!
//! What lives here: the world font's atlas and shape table (built by [`FontTable`] when the font or
//! the zoom's cell size changes), the vocabulary and candidate textures, the history (the smoothed
//! zones, the cell textures and the reference positions of the previous frame, copied after each
//! frame), the stage's own parameter uniform and its five pipelines. `SceneRenderer` calls
//! [`CellStage::ensure`] and [`CellStage::encode`] and draws the final pass with
//! [`CellStage::final_pipeline`] and [`CellStage::final_group`].
//!
//! **History.** Zone vectors are smoothed over time with a time constant of [`TAU_S`], read from
//! the previous frame at the same absolute lattice cell (the grid moves by whole cells with the
//! camera, so the read is shifted by the integer lattice move). A zoom, a resize and a font change
//! reset it, and [`CellStage::reset_history`] does so for a cut or a level change; the first
//! [`WARMUP_FRAMES`] frames after a reset are not settled and [`CellStage::settled`] says so.
//!
//! **The gate and the history.** Below the fit's spread gate a lit-shape cell on a live tile that
//! has history keeps its last glyph while it is one of its level's own, so a light's edge crossing
//! the gate does not swap a fitted glyph for the first guess (the glyph a hash picks from the
//! level's row) and back. A seeded, fixed or remembered cell takes the first guess there. An edge
//! cell draws its material's outline glyph, when the material has one.

use super::binds::{
    self, CAND_FORMAT, CELL_FORMATS, CLARITY, DECIDE, FINAL, GATHER, SHAPE_FORMAT, SMOOTH,
    SMOOTH_FORMATS,
};
use super::cell_turn::TurnTracker;
use super::resources::{TargetKey, Targets, Tex, make_tex, write_tex};
use super::scene_renderer::{SceneError, module, pipeline};
use super::tier::{GlyphChoice, Tier};
use crate::scene::camera::{GridCamera, MARGIN};
use crate::scene::fontload::{FontTable, SHAPE_ROW_TEXELS};
use crate::scene::materials::{CAND_WIDTH, COLUMNS, CandTable, VocabTable, vocabulary};
use crate::view::CellSize;
use rimedelve_assets::shape::{HOLD_BONUS, MIN_SPREAD};

/// The time constant of zone smoothing, in seconds.
pub const TAU_S: f32 = 0.12;
/// Frames after a reset or a change before the picture counts as settled: after 20 frames at 30 Hz
/// the smoothing has converged to within half a percent.
pub const WARMUP_FRAMES: u32 = 20;
/// How much a material's `calm` knob raises the spread gate of the shape fit: the gate is
/// `MIN_SPREAD * (1 + CALM_SCALE * calm)`, calm in 0 to 1.
pub const CALM_SCALE: f32 = 4.0;
/// A live lit-shape cell keeps its glyph until a clearly better shape fits. The margin
/// prevents light edges from swapping glyphs on small changes in brightness.
pub const LIT_HOLD_BONUS: f32 = 0.60;
/// The strength of the clarity gain at full darkness.
pub const CLARITY_STRENGTH: f32 = 0.6;
/// The render clock's default step: 30 Hz, the rate of the manual clock (`capture::CLOCK_HZ`).
pub const DEFAULT_DT_S: f32 = 1.0 / 30.0;

/// The cell stage's parameters, written to the uniform block the smooth, decide and clarity shaders
/// read (`B`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellParams {
    /// The smoothing's blend factor `k`.
    pub k: f32,
    /// The hold bonus.
    pub hold: f32,
    /// The hold bonus of a cell whose zones come from the lit picture (lit-shape, live).
    pub hold_lit: f32,
    /// The spread gate before the calm knob.
    pub min_spread: f32,
    /// The calm scale.
    pub calm_scale: f32,
    /// History read offset in cells: previous column = this column + `dx`.
    pub dx: i32,
    /// History read offset in rows.
    pub dy: i32,
    /// Whether the previous frame is usable.
    pub valid: bool,
    /// Whether the glyph choice is the fit (full and reduced) rather than the ramp (low).
    pub fit: bool,
    /// The clarity strength; 0 turns it off.
    pub clarity: f32,
}

/// Three vec4 uniforms.
pub const PARAMS_BYTES: u64 = 48;

impl CellParams {
    /// Packs the three `vec4<f32>` uniforms.
    pub fn bytes(&self) -> Vec<u8> {
        let f = |b: bool| if b { 1.0_f32 } else { 0.0 };
        let slots: [[f32; 4]; 3] = [
            [self.k, self.hold, self.min_spread, self.calm_scale],
            [self.dx as f32, self.dy as f32, f(self.valid), f(self.fit)],
            [self.clarity, self.hold_lit, 0.0, 0.0],
        ];
        slots
            .iter()
            .flat_map(|s| s.iter().flat_map(|v| v.to_le_bytes()))
            .collect()
    }
}

/// What a history is keyed to: when any of it changes the history is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryKey {
    /// The targets' size and samples.
    pub targets: TargetKey,
    /// The cell size in pixels.
    pub cell: CellSize,
}

/// The history bookkeeping, pure (no GPU): whether the previous frame can be read, where, and
/// how many frames have run since the last reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct History {
    key: Option<HistoryKey>,
    origin: Option<(i32, i32)>,
    frames: u32,
    /// Frames drawn since the world last changed (see [`History::note_change`]).
    calm: u32,
}

/// What one frame reads of its history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryRead {
    /// Whether there is a previous frame to read.
    pub valid: bool,
    /// Column offset into the previous frame.
    pub dx: i32,
    /// Row offset into the previous frame.
    pub dy: i32,
}

/// The lattice cell of grid column 0, row 0 (margin included): `x` grows right, `y` up. `None`
/// when the camera is so far out that the margin overflows (a saturated focus): such a frame has
/// no history to read, and nothing panics.
pub fn grid_origin(camera: &GridCamera) -> Option<(i32, i32)> {
    Some((
        camera.x0.checked_sub(MARGIN as i32)?,
        camera.y0.checked_add(MARGIN as i32)?,
    ))
}

/// The farthest a history read may reach, in cells either way: more than a grid is wide or high at
/// the default texture limit, so a jump beyond it has nothing to read and is read as no history.
pub const MAX_HISTORY_SHIFT: i64 = 4096;

impl History {
    /// Forgets everything: the next frame has no history and the counts restart.
    pub fn reset(&mut self) {
        *self = History::default();
    }

    /// Marks that what the world shows changed (a step, a figure, the light, a turning camera): the
    /// picture is not settled again until [`WARMUP_FRAMES`] frames have blended it in.
    pub fn note_change(&mut self) {
        self.calm = 0;
    }

    /// The read for a frame at `origin` under `key`, and the history after the frame. A
    /// changed key resets first. The frame count counts frames drawn since the reset.
    pub fn advance(&mut self, key: HistoryKey, origin: (i32, i32), enabled: bool) -> HistoryRead {
        self.advance_checked(key, Some(origin), enabled)
    }

    /// [`History::advance`] for an origin that may not exist: `None`, a jump larger than
    /// [`MAX_HISTORY_SHIFT`], or an origin the arithmetic cannot hold reads as no history. The
    /// shifts are computed in 64 bits, so no extreme input overflows.
    pub fn advance_checked(
        &mut self,
        key: HistoryKey,
        origin: Option<(i32, i32)>,
        enabled: bool,
    ) -> HistoryRead {
        if self.key != Some(key) {
            self.reset();
        }
        let shift = match (origin, self.origin) {
            (Some(now), Some(before)) => {
                let dx = i64::from(now.0) - i64::from(before.0);
                let dy = i64::from(before.1) - i64::from(now.1);
                (dx.abs() <= MAX_HISTORY_SHIFT && dy.abs() <= MAX_HISTORY_SHIFT)
                    .then_some((dx as i32, dy as i32))
            }
            _ => None,
        };
        let read = HistoryRead {
            valid: enabled && self.key.is_some() && shift.is_some(),
            dx: shift.map_or(0, |s| s.0),
            dy: shift.map_or(0, |s| s.1),
        };
        self.key = Some(key);
        self.origin = origin;
        self.frames = self.frames.saturating_add(1);
        self.calm = self.calm.saturating_add(1);
        read
    }

    /// The read for a turn frame, where the lattice's origin means nothing (the camera is between
    /// two orientations): the same screen cell of the previous frame, no shift. The origin the
    /// history last saw is kept. A changed key resets first, as in [`History::advance`].
    pub fn advance_in_place(&mut self, key: HistoryKey, enabled: bool) -> HistoryRead {
        // A constant origin: a reset in mid-turn (a zoom, a resize, a font change) leaves none,
        // and `None` would read as "no history" for the rest of the turn. The turn's frames
        // compare the same screen cell, so any one origin is the right one and the history
        // resumes on the frame after the reset.
        let origin = self.origin.unwrap_or((0, 0));
        self.advance_checked(key, Some(origin), enabled)
    }

    /// Frames drawn since the last reset.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Whether the picture is settled: the history has warmed up since the last reset and
    /// [`WARMUP_FRAMES`] frames have run since the world last changed. A capture before this
    /// fails.
    pub fn settled(&self) -> bool {
        self.frames >= WARMUP_FRAMES && self.calm >= WARMUP_FRAMES
    }
}

/// The smoothing's blend factor for a step of `dt_s`: `1 - exp(-dt / tau)`.
pub fn blend_factor(dt_s: f32) -> f32 {
    1.0 - (-dt_s.max(0.0) / TAU_S).exp()
}

struct Layouts {
    gather: wgpu::BindGroupLayout,
    smooth: wgpu::BindGroupLayout,
    decide: wgpu::BindGroupLayout,
    clarity: wgpu::BindGroupLayout,
    finalp: wgpu::BindGroupLayout,
}

struct Pipes {
    gather: wgpu::RenderPipeline,
    smooth: wgpu::RenderPipeline,
    decide: wgpu::RenderPipeline,
    clarity: wgpu::RenderPipeline,
    finalp: wgpu::RenderPipeline,
}

/// Targets the stage owns, at one target size.
struct Sized {
    key: TargetKey,
    smooth_a: Tex,
    smooth_b: Tex,
    prev_a: Tex,
    prev_b: Tex,
    prev_fg: Tex,
    prev_bg: Tex,
    gain: Tex,
}

impl Sized {}

struct Groups {
    gather: wgpu::BindGroup,
    smooth: wgpu::BindGroup,
    decide: wgpu::BindGroup,
    clarity: wgpu::BindGroup,
    finalp: wgpu::BindGroup,
}

/// The world font on the GPU for one cell size.
struct WorldTex {
    cell: CellSize,
    atlas: Tex,
    shape: Tex,
}

const SAMPLED_COPY: wgpu::TextureUsages =
    wgpu::TextureUsages::TEXTURE_BINDING.union(wgpu::TextureUsages::COPY_DST);

fn entry(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource }
}

fn view(t: &Tex) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::TextureView(&t.view)
}

fn bind(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    entries: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let list: Vec<wgpu::BindGroupEntry<'_>> = entries
        .iter()
        .enumerate()
        .map(|(i, r)| entry(u32::try_from(i).unwrap_or(0), r.clone()))
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &list,
    })
}

fn load_clear() -> wgpu::LoadOp<wgpu::Color> {
    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
}

/// The cell stage.
pub struct CellStage {
    tier: Tier,
    layouts: Layouts,
    pipes: Pipes,
    params: wgpu::Buffer,
    vocab: Tex,
    cand: Tex,
    gain_unit: Tex,
    world: Option<WorldTex>,
    sized: Option<Sized>,
    groups: Option<Groups>,
    history: History,
    /// The turn bookkeeping.
    turns: TurnTracker,
    dt_s: f32,
    /// Blend by nothing this frame: a repeat of a settled frame draws the same glyphs.
    hold_still: bool,
    last_params: Option<CellParams>,
    last_table: Option<FontTable>,
}

impl CellStage {
    /// Builds the stage's pipelines and tables for `tier`. `globals` is the scene's globals
    /// layout (group 0 of every pass); `out_format` is the final draw's target format.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tier: Tier,
        globals: &wgpu::BindGroupLayout,
        out_format: wgpu::TextureFormat,
    ) -> Result<CellStage, SceneError> {
        let vocab = vocabulary().map_err(|e| SceneError::Vocabulary(e.to_string()))?;
        let table = VocabTable::build(&vocab);
        let cand = CandTable::build(&vocab, tier.fit_levels as usize);
        let layouts = Layouts {
            gather: binds::layout(device, "gather inputs", binds::GATHER_INPUTS),
            smooth: binds::layout(device, "smooth inputs", binds::SMOOTH_INPUTS),
            decide: binds::layout(device, "decide inputs", binds::DECIDE_INPUTS),
            clarity: binds::layout(device, "clarity inputs", binds::CLARITY_INPUTS),
            finalp: binds::layout(device, "final inputs", binds::FINAL_INPUTS),
        };
        let constants = [
            ("SSX", f64::from(tier.samples.0)),
            ("SSY", f64::from(tier.samples.1)),
        ];
        let m = |label: &str, source: &str| module(device, label, source);
        let m_gather = m("gather", include_str!("../../shaders/scene/gather.wgsl"));
        let m_smooth = m("smooth", include_str!("../../shaders/scene/smooth.wgsl"));
        let m_decide = m("decide", include_str!("../../shaders/scene/decide.wgsl"));
        let m_clarity = m("clarity", include_str!("../../shaders/scene/clarity.wgsl"));
        let m_final = m("final", include_str!("../../shaders/scene/final_draw.wgsl"));
        let pipes = Pipes {
            gather: pipeline(
                device,
                &GATHER,
                &m_gather,
                &[globals, &layouts.gather],
                &constants,
                &[],
                None,
            ),
            smooth: pipeline(
                device,
                &SMOOTH,
                &m_smooth,
                &[globals, &layouts.smooth],
                &[],
                &[],
                None,
            ),
            decide: pipeline(
                device,
                &DECIDE,
                &m_decide,
                &[globals, &layouts.decide],
                &[],
                &[],
                None,
            ),
            clarity: pipeline(
                device,
                &CLARITY,
                &m_clarity,
                &[globals, &layouts.clarity],
                &[],
                &[],
                None,
            ),
            finalp: pipeline(
                device,
                &FINAL,
                &m_final,
                &[globals, &layouts.finalp],
                &[],
                &[],
                Some(out_format),
            ),
        };
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cell params"),
            size: PARAMS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let vocab_tex = make_tex(
            device,
            "vocabulary",
            (COLUMNS as u32, table.rows),
            binds::VOCAB_FORMAT,
            SAMPLED_COPY,
        );
        let bytes: Vec<u8> = table.texels.iter().flat_map(|t| t.to_le_bytes()).collect();
        write_tex(queue, &vocab_tex, 2, &bytes);
        let cand_tex = make_tex(
            device,
            "candidates",
            (CAND_WIDTH as u32, cand.rows),
            CAND_FORMAT,
            SAMPLED_COPY,
        );
        let bytes: Vec<u8> = cand.texels.iter().flat_map(|t| t.to_le_bytes()).collect();
        write_tex(queue, &cand_tex, 2, &bytes);
        let gain_unit = make_tex(
            device,
            "clarity off",
            (1, 1),
            binds::CLARITY_FORMAT,
            SAMPLED_COPY,
        );
        // half-precision 1.0
        write_tex(queue, &gain_unit, 2, &0x3c00_u16.to_le_bytes());
        Ok(CellStage {
            tier,
            layouts,
            pipes,
            params,
            vocab: vocab_tex,
            cand: cand_tex,
            gain_unit,
            world: None,
            sized: None,
            groups: None,
            history: History::default(),
            turns: TurnTracker::default(),
            dt_s: DEFAULT_DT_S,
            hold_still: false,
            last_params: None,
            last_table: None,
        })
    }

    /// The render clock's step for the next frames, seconds (default 1/30).
    pub fn set_dt(&mut self, dt_s: f32) {
        if dt_s.is_finite() && dt_s > 0.0 {
            self.dt_s = dt_s;
        }
    }

    /// Drops the history after a cut or level change.
    pub fn reset_history(&mut self) {
        self.history.reset();
        self.turns.reset();
    }

    /// Whether the camera's yaw is between two orientations or is not the last frame's: such a
    /// frame is never held still.
    pub fn yaw_moves(&self, camera: &GridCamera) -> bool {
        self.turns.moves(camera.yaw)
    }

    /// Marks that the world shows something new (the renderer compares the frame's change key
    /// with the last one): the picture is not settled until [`WARMUP_FRAMES`] more frames.
    pub fn note_change(&mut self) {
        self.history.note_change();
    }

    /// Holds the zones still for the next frame (blend factor 0): the frame repeats the last
    /// one's glyphs exactly. Only a settled picture is held still.
    pub fn set_hold_still(&mut self, still: bool) {
        self.hold_still = still;
    }

    /// Whether the picture is settled (see [`History::settled`]).
    pub fn settled(&self) -> bool {
        self.history.settled()
    }

    /// The parameters of the last frame, for tests.
    pub fn last_params(&self) -> Option<CellParams> {
        self.last_params
    }

    /// The font table of the current cell size, for tests.
    pub fn font_table(&self) -> Option<&FontTable> {
        self.last_table.as_ref()
    }

    /// The smoothed zone textures of the last frame (zones 0 to 3; zones 4 and 5, the albedo
    /// mean and the zone kind), for the tests that repeat the glyph choice on the CPU.
    pub fn smoothed(&self) -> Option<(&Tex, &Tex)> {
        self.sized.as_ref().map(|s| (&s.smooth_a, &s.smooth_b))
    }

    /// The final draw's pipeline.
    pub fn final_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipes.finalp
    }

    /// The final draw's bind group: the cell textures, the world atlas, the clarity gain.
    pub fn final_group(&self) -> Option<&wgpu::BindGroup> {
        self.groups.as_ref().map(|g| &g.finalp)
    }

    /// Makes the stage's resources match this frame: the font table for the cell size, the
    /// stage's targets at the targets' size, and the bind groups over them. Everything is
    /// prepared before the stage changes, so a failure leaves it as it was.
    pub fn ensure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        t: &Targets,
        cell: CellSize,
    ) -> Result<(), SceneError> {
        let mut dirty = self.groups.is_none();
        let new_world = if self.world.as_ref().map(|w| w.cell) == Some(cell) {
            None
        } else {
            let table = FontTable::build((cell.w, cell.h)).map_err(|_| SceneError::NoAtlas)?;
            let (aw, ah) = table.size();
            let (texels, rows) = table.shape_texels();
            let limit = device.limits().max_texture_dimension_2d;
            if aw == 0 || ah == 0 || aw > limit || ah > limit || SHAPE_ROW_TEXELS > limit {
                return Err(SceneError::NoAtlas);
            }
            let atlas = make_tex(
                device,
                "world atlas",
                (aw, ah),
                binds::ATLAS_FORMAT,
                SAMPLED_COPY,
            );
            write_tex(queue, &atlas, 1, &table.pixels);
            let shape = make_tex(
                device,
                "shape table",
                (SHAPE_ROW_TEXELS, rows),
                SHAPE_FORMAT,
                SAMPLED_COPY,
            );
            let bytes: Vec<u8> = texels.iter().flat_map(|f| f.to_le_bytes()).collect();
            write_tex(queue, &shape, 16, &bytes);
            Some((WorldTex { cell, atlas, shape }, table))
        };
        let new_sized = if self.sized.as_ref().map(|s| s.key) == Some(t.key) {
            None
        } else {
            let c = t.key.grid;
            let mk = |label: &str, f: wgpu::TextureFormat, extra: wgpu::TextureUsages| {
                make_tex(
                    device,
                    label,
                    c,
                    f,
                    wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC
                        | extra,
                )
            };
            let prev =
                |label: &str, f: wgpu::TextureFormat| make_tex(device, label, c, f, SAMPLED_COPY);
            Some(Sized {
                key: t.key,
                smooth_a: mk(
                    "smoothed zones a",
                    SMOOTH_FORMATS[0],
                    wgpu::TextureUsages::empty(),
                ),
                smooth_b: mk(
                    "smoothed zones b",
                    SMOOTH_FORMATS[1],
                    wgpu::TextureUsages::empty(),
                ),
                prev_a: prev("previous zones a", SMOOTH_FORMATS[0]),
                prev_b: prev("previous zones b", SMOOTH_FORMATS[1]),
                prev_fg: prev("previous cell glyph and ink", CELL_FORMATS[0]),
                prev_bg: prev("previous cell background", CELL_FORMATS[1]),
                gain: mk(
                    "clarity gain",
                    binds::CLARITY_FORMAT,
                    wgpu::TextureUsages::empty(),
                ),
            })
        };
        if let Some((w, table)) = new_world {
            self.world = Some(w);
            self.last_table = Some(table);
            self.history.reset();
            dirty = true;
        }
        if let Some(s) = new_sized {
            self.sized = Some(s);
            self.history.reset();
            dirty = true;
        }
        if dirty {
            self.rebuild_groups(device, t);
        }
        Ok(())
    }

    fn rebuild_groups(&mut self, device: &wgpu::Device, t: &Targets) {
        let (Some(w), Some(s)) = (self.world.as_ref(), self.sized.as_ref()) else {
            return;
        };
        let params = wgpu::BindingResource::Buffer(self.params.as_entire_buffer_binding());
        let gain = if self.tier.clarity {
            &s.gain
        } else {
            &self.gain_unit
        };
        self.groups = Some(Groups {
            gather: bind(
                device,
                "gather inputs",
                &self.layouts.gather,
                &[
                    view(&t.normal),
                    view(&t.exact),
                    view(&t.albedo),
                    view(&t.lit),
                    view(&self.vocab),
                ],
            ),
            smooth: bind(
                device,
                "smooth inputs",
                &self.layouts.smooth,
                &[
                    view(&t.zones_a),
                    view(&t.zones_b),
                    view(&s.prev_a),
                    view(&s.prev_b),
                    params.clone(),
                ],
            ),
            decide: bind(
                device,
                "decide inputs",
                &self.layouts.decide,
                &[
                    view(&s.smooth_a),
                    view(&s.smooth_b),
                    view(&t.pos),
                    view(&t.lit),
                    view(&self.vocab),
                    view(&self.cand),
                    view(&w.shape),
                    view(&s.prev_fg),
                    view(&s.prev_bg),
                    params.clone(),
                ],
            ),
            clarity: bind(
                device,
                "clarity inputs",
                &self.layouts.clarity,
                &[view(&t.cell_fg), view(&t.cell_bg), params],
            ),
            finalp: bind(
                device,
                "final inputs",
                &self.layouts.finalp,
                &[
                    view(&t.cell_fg),
                    view(&t.cell_bg),
                    view(&w.atlas),
                    view(gain),
                ],
            ),
        });
    }

    /// Encodes the stage's passes after the lit radiance is written, and the history copies
    /// after them.
    pub fn encode(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        globals: &wgpu::BindGroup,
        t: &Targets,
        camera: &GridCamera,
    ) {
        let (Some(s), Some(g), Some(w)) = (
            self.sized.as_ref(),
            self.groups.as_ref(),
            self.world.as_ref(),
        ) else {
            return;
        };
        let key = HistoryKey {
            targets: t.key,
            cell: w.cell,
        };
        // the turn tracker decides what this frame reads: a resting camera the same lattice cell,
        // a turning one what the policy says, the frame that ends a turn nothing (cell_turn.rs)
        let turn = self.turns.advance(
            &mut self.history,
            key,
            grid_origin(camera),
            self.tier.history,
            camera.yaw,
        );
        let read = turn.read;
        let params = CellParams {
            k: if self.hold_still {
                0.0
            } else {
                blend_factor(self.dt_s)
            },
            hold: HOLD_BONUS,
            hold_lit: LIT_HOLD_BONUS,
            min_spread: MIN_SPREAD,
            calm_scale: CALM_SCALE,
            dx: read.dx,
            dy: read.dy,
            valid: read.valid,
            fit: self.tier.glyph_choice == GlyphChoice::Fit,
            clarity: if self.tier.clarity {
                CLARITY_STRENGTH
            } else {
                0.0
            },
        };
        queue.write_buffer(&self.params, 0, &params.bytes());
        self.last_params = Some(params);
        let full = |encoder: &mut wgpu::CommandEncoder,
                    label: &'static str,
                    targets: &[&wgpu::TextureView],
                    pipe: &wgpu::RenderPipeline,
                    group: &wgpu::BindGroup| {
            let attachments: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = targets
                .iter()
                .map(|v| {
                    Some(wgpu::RenderPassColorAttachment {
                        view: v,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: load_clear(),
                            store: wgpu::StoreOp::Store,
                        },
                    })
                })
                .collect();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, globals, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..3, 0..1);
        };
        full(
            encoder,
            "gather",
            &[&t.zones_a.view, &t.zones_b.view, &t.pos.view],
            &self.pipes.gather,
            &g.gather,
        );
        full(
            encoder,
            "smooth",
            &[&s.smooth_a.view, &s.smooth_b.view],
            &self.pipes.smooth,
            &g.smooth,
        );
        full(
            encoder,
            "decide",
            &[&t.cell_fg.view, &t.cell_bg.view],
            &self.pipes.decide,
            &g.decide,
        );
        if self.tier.clarity {
            full(
                encoder,
                "clarity",
                &[&s.gain.view],
                &self.pipes.clarity,
                &g.clarity,
            );
        }
        // the history: this frame's smoothed zones and cells become the next frame's previous
        let (cw, ch) = t.key.grid;
        let extent = wgpu::Extent3d {
            width: cw,
            height: ch,
            depth_or_array_layers: 1,
        };
        for (from, to) in [
            (&s.smooth_a, &s.prev_a),
            (&s.smooth_b, &s.prev_b),
            (&t.cell_fg, &s.prev_fg),
            (&t.cell_bg, &s.prev_bg),
        ] {
            encoder.copy_texture_to_texture(
                from.texture.as_image_copy(),
                to.texture.as_image_copy(),
                extent,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(cell: CellSize) -> HistoryKey {
        HistoryKey {
            targets: TargetKey {
                grid: (10, 8),
                samples: (6, 12),
            },
            cell,
        }
    }

    const C8: CellSize = CellSize { w: 8, h: 16 };

    #[test]
    fn the_first_frame_has_no_history_and_the_next_reads_the_move() {
        let mut h = History::default();
        let k = key(C8);
        let r = h.advance(k, (100, 50), true);
        assert!(!r.valid);
        assert_eq!(h.frames(), 1);
        // the camera pans one cell east and two cells north: the grid origin x grows by 1 and
        // y by 2; the previous column of this column is one to the right, the previous row
        // two rows down (rows count down as y grows)
        let r = h.advance(k, (101, 52), true);
        assert_eq!(
            r,
            HistoryRead {
                valid: true,
                dx: 1,
                dy: -2
            }
        );
    }

    #[test]
    fn a_changed_key_resets_and_a_disabled_tier_never_reads() {
        let mut h = History::default();
        let k = key(C8);
        h.advance(k, (0, 0), true);
        h.advance(k, (0, 0), true);
        assert_eq!(h.frames(), 2);
        let other = key(CellSize { w: 12, h: 24 });
        let r = h.advance(other, (0, 0), true);
        assert!(!r.valid, "a zoom is a new lattice");
        assert_eq!(h.frames(), 1, "the count restarted");
        let mut low = History::default();
        low.advance(k, (0, 0), false);
        assert!(!low.advance(k, (0, 0), false).valid);
    }

    #[test]
    fn a_reset_in_mid_turn_does_not_switch_history_off_for_the_rest_of_the_turn() {
        // a turn's frames carry no lattice origin, so a zoom that resets the history in mid-turn
        // leaves none; the frames after it must still read their history
        let mut h = History::default();
        let k = key(C8);
        // a resting frame sets the origin, the first turn frame reads the same screen cell
        h.advance(k, (4, 9), true);
        let r = h.advance_in_place(k, true);
        assert_eq!(
            r,
            HistoryRead {
                valid: true,
                dx: 0,
                dy: 0
            }
        );
        // the zoom: a new key resets, so this frame has nothing to read
        let zoomed = key(CellSize { w: 12, h: 24 });
        let r = h.advance_in_place(zoomed, true);
        assert!(!r.valid, "the zoom frame itself has no history");
        // the next frame of the turn reads the zoom frame's, at the same screen cell
        let r = h.advance_in_place(zoomed, true);
        assert_eq!(
            r,
            HistoryRead {
                valid: true,
                dx: 0,
                dy: 0
            },
            "the turn's history resumes on the frame after a reset"
        );
        // and a reset with no origin at all (a fresh history) does the same
        let mut fresh = History::default();
        assert!(!fresh.advance_in_place(k, true).valid);
        assert!(fresh.advance_in_place(k, true).valid);
    }

    #[test]
    fn settled_needs_the_warm_up_frames_and_a_reset_clears_it() {
        let mut h = History::default();
        let k = key(C8);
        for _ in 0..WARMUP_FRAMES - 1 {
            h.advance(k, (0, 0), true);
            assert!(!h.settled());
        }
        h.advance(k, (0, 0), true);
        assert!(h.settled());
        h.reset();
        assert!(!h.settled());
        assert_eq!(h.frames(), 0);
    }

    #[test]
    fn a_change_unsettles_the_picture_until_the_warm_up_has_run_again() {
        let mut h = History::default();
        let k = key(C8);
        for _ in 0..WARMUP_FRAMES {
            h.advance(k, (0, 0), true);
        }
        assert!(h.settled());
        h.note_change();
        assert!(!h.settled(), "a change unsettles it at once");
        for _ in 0..WARMUP_FRAMES - 1 {
            h.advance(k, (0, 0), true);
            assert!(!h.settled());
        }
        h.advance(k, (0, 0), true);
        assert!(h.settled(), "settled again after the warm-up frames");
        assert_eq!(h.frames(), 2 * WARMUP_FRAMES, "a change keeps the history");
    }

    #[test]
    fn extreme_camera_origins_read_as_no_history_and_never_overflow() {
        let k = key(C8);
        let far = |x0: i32, y0: i32| GridCamera {
            cell: C8,
            cols: 10,
            rows: 8,
            x0,
            y0,
            residual: (0, 0),
            yaw: crate::scene::turn::Yaw::default(),
            phase: (0, 0),
        };
        // the margin cannot be added to a saturated origin
        assert_eq!(grid_origin(&far(i32::MIN, 0)), None);
        assert_eq!(grid_origin(&far(0, i32::MAX)), None);
        assert!(grid_origin(&far(0, 0)).is_some());
        let mut h = History::default();
        h.advance(k, (0, 0), true);
        // no origin: no history, and the history forgets where it was
        assert!(!h.advance_checked(k, None, true).valid);
        assert!(!h.advance_checked(k, Some((0, 0)), true).valid);
        assert!(h.advance_checked(k, Some((1, 0)), true).valid);
        // a jump beyond the window is no history; a jump from one extreme to the other too
        let r = h.advance_checked(k, Some((1 + MAX_HISTORY_SHIFT as i32 + 1, 0)), true);
        assert!(!r.valid);
        h.advance_checked(k, Some((i32::MAX, i32::MAX)), true);
        let r = h.advance_checked(k, Some((i32::MIN, i32::MIN)), true);
        assert!(!r.valid);
        assert_eq!((r.dx, r.dy), (0, 0));
        // the edge of the window still reads
        h.advance_checked(k, Some((0, 0)), true);
        let r = h.advance_checked(k, Some((MAX_HISTORY_SHIFT as i32, 0)), true);
        assert!(r.valid);
    }

    #[test]
    fn the_warm_up_is_long_enough_for_the_smoothing_to_converge() {
        // after WARMUP_FRAMES at 30 Hz the leftover share of a step is under half a percent
        let k = blend_factor(DEFAULT_DT_S);
        assert!(k > 0.0 && k < 1.0);
        let left = (1.0 - k).powi(i32::try_from(WARMUP_FRAMES).unwrap_or(20));
        assert!(left < 0.005, "{left}");
        // a longer step blends more; no step at all blends nothing
        assert!(blend_factor(0.1) > blend_factor(0.01));
        assert_eq!(blend_factor(0.0), 0.0);
        assert_eq!(blend_factor(-1.0), 0.0);
    }

    #[test]
    fn the_params_block_is_seven_slots_in_the_order_the_shaders_read() {
        let p = CellParams {
            k: 0.25,
            hold: 0.08,
            hold_lit: 0.3,
            min_spread: 0.05,
            calm_scale: 4.0,
            dx: -3,
            dy: 2,
            valid: true,
            fit: false,
            clarity: 0.6,
        };
        let b = p.bytes();
        assert_eq!(b.len() as u64, PARAMS_BYTES);
        assert_eq!(b.len(), 48);
        let f = |b: &[u8], i: usize| {
            f32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])
        };
        assert_eq!(
            [f(&b, 0), f(&b, 1), f(&b, 2), f(&b, 3)],
            [0.25, 0.08, 0.05, 4.0]
        );
        assert_eq!(
            [f(&b, 4), f(&b, 5), f(&b, 6), f(&b, 7)],
            [-3.0, 2.0, 1.0, 0.0]
        );
        assert_eq!([f(&b, 8), f(&b, 9)], [0.6, 0.3]);
    }

    #[test]
    fn the_cell_shaders_carry_the_scene_prelude_and_the_tone_copies_agree() {
        let sources = [
            ("gather", include_str!("../../shaders/scene/gather.wgsl")),
            ("smooth", include_str!("../../shaders/scene/smooth.wgsl")),
            ("decide", include_str!("../../shaders/scene/decide.wgsl")),
            ("clarity", include_str!("../../shaders/scene/clarity.wgsl")),
        ];
        let cut = |s: &str, from: &str, to: &str| -> String {
            let a = s.find(from).expect("start marker");
            let b = s.find(to).expect("end marker");
            s[a..b].to_string()
        };
        let reference = cut(
            include_str!("../../shaders/scene/final_draw.wgsl"),
            "// ---- scene prelude",
            "// ---- end of prelude ----",
        );
        for (name, source) in sources {
            assert_eq!(
                cut(
                    source,
                    "// ---- scene prelude",
                    "// ---- end of prelude ----"
                ),
                reference,
                "{name}.wgsl has a different prelude"
            );
        }
        let tone = |s: &str| cut(s, "// ---- tone (", "// ---- end of tone ----");
        assert_eq!(tone(sources[0].1), tone(sources[2].1));
    }

    #[test]
    fn the_stage_shaders_agree_with_the_vocabulary_table_columns() {
        use crate::scene::materials::{
            COL_BIAS, COL_CALM, COL_EDGE, COL_HI, COL_LINE_COUNT, COL_LO, COL_SOURCE,
        };
        let decide = include_str!("../../shaders/scene/decide.wgsl");
        let gather = include_str!("../../shaders/scene/gather.wgsl");
        let want = |src: &str, name: &str, value: usize| {
            let line = format!("const {name}: u32 = {value}u;");
            assert!(src.contains(&line), "missing `{line}`");
        };
        want(decide, "COL_LO", COL_LO);
        want(decide, "COL_HI", COL_HI);
        want(decide, "COL_LINE_COUNT", COL_LINE_COUNT);
        want(decide, "COL_BIAS", COL_BIAS);
        want(decide, "COL_CALM", COL_CALM);
        want(decide, "COL_EDGE", COL_EDGE);
        want(gather, "COL_SOURCE", COL_SOURCE);
        // the candidate rows are as wide as the shader's reads assume (count, then ids)
        assert_eq!(CAND_WIDTH, 32);
    }
}
