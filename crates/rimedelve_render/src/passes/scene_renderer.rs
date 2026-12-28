//! The GPU scene renderer. One frame runs these passes in order:
//!
//! ```text
//! snapshot -> shadow maps (moon, torch, one fire) -> G-buffer (seen tiles only) -> lighting
//!          -> cell stage (gather, smooth, decide, and clarity in the full tier)
//!          -> final draw (device pixels) -> UI pass (the panel rows, with the glyph grid shader)
//! ```
//!
//! Every pass is a fragment shader and every read is a `textureLoad`: no compute, no storage
//! buffers, no samplers. The renderer takes a read-only snapshot and draws into a target the
//! caller owns; nothing flows back to the game.

use super::binds::{self, GBUFFER, LIGHT, PassDef, UI};
use super::cell::CellStage; // Gather, smooth, decide, clarity and the final draw's inputs
use super::lighting::{Lighting, ShadowStats};
use super::resources::{AtlasTex, TargetKey, Targets, Tex, make_tiles, texture_group, write_tex};
use super::shadow::ShadowTier;
use super::tier::Tier;
use super::uniforms::{BYTES as GLOBALS_BYTES, Globals};
use crate::cells::{CellBuffer, palette};
use crate::scene::geometry::{Batch, INSTANCE_STRIDE, KINDS, Mesh, VERTEX_STRIDE, kit_meshes};
use crate::scene::{FrameSnapshot, GridCamera, LightFeed};
use crate::view::CellSize;
use crate::world_view::PANEL_ROWS;
use std::fmt;

/// Why the scene could not be built or drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneError {
    /// The tier's sample counts cannot be addressed by the gather.
    BadTier,
    /// The vocabulary file did not parse.
    Vocabulary(String),
    /// The grid or its G-buffer is bigger than the device's texture limit.
    TooLarge,
    /// The atlas for this cell size could not be built.
    NoAtlas,
    /// The level has no tiles.
    EmptyLevel,
    /// The target format is sRGB: the shaders write sRGB bytes themselves, so an sRGB target
    /// would encode them twice.
    SrgbTarget,
    /// The camera's window is farther from the lattice's origin than a frame can be drawn
    /// (`GridCamera::in_range`).
    CameraOutOfRange,
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SceneError::BadTier => write!(f, "the tier's sample counts are not valid"),
            SceneError::Vocabulary(m) => write!(f, "glyphs.txt: {m}"),
            SceneError::TooLarge => write!(f, "the grid is bigger than the device's texture limit"),
            SceneError::NoAtlas => write!(f, "no glyph atlas for this cell size"),
            SceneError::EmptyLevel => write!(f, "the level has no tiles"),
            SceneError::SrgbTarget => write!(f, "the target is sRGB; use a non-sRGB format"),
            SceneError::CameraOutOfRange => {
                write!(f, "the camera is too far from the lattice's origin to draw")
            }
        }
    }
}

impl std::error::Error for SceneError {}

/// What one frame draws.
pub struct SceneFrame<'a> {
    /// A read-only copy of what the game shows.
    pub snapshot: &'a FrameSnapshot,
    /// The window of the lattice to show.
    pub camera: GridCamera,
    /// The panel rows ([`PANEL_ROWS`] of them, `camera.cols` wide), from the CPU view.
    pub panel: &'a CellBuffer,
    /// Text strength: how far ink and background split around the lit colour.
    pub text_strength: f32,
    /// The frame's lights: the moon and sky, the torch, the static fires (from the game, read
    /// only).
    pub lights: &'a LightFeed,
}

/// Work counters of the last frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Geometry draw calls.
    pub draws: u32,
    /// Triangles drawn in the G-buffer pass.
    pub triangles: u64,
    /// G-buffer size in samples.
    pub gbuffer: (u32, u32),
    /// Cells in the grid, margin included.
    pub cells: u32,
    /// What the shadow passes did: cube faces rendered, triangles drawn, the torch cube's age.
    pub shadow: ShadowStats,
}

pub(super) struct MeshBuffers {
    pub(super) vertex: wgpu::Buffer,
    pub(super) index: wgpu::Buffer,
    pub(super) index_count: u32,
}

struct Layouts {
    globals: wgpu::BindGroupLayout,
    gbuffer: wgpu::BindGroupLayout,
    light: wgpu::BindGroupLayout,
    ui: wgpu::BindGroupLayout,
}

struct Pipes {
    gbuffer: wgpu::RenderPipeline,
    light: wgpu::RenderPipeline,
    ui: wgpu::RenderPipeline,
}

/// The G-buffer pass's bind group (the tile texture), rebuilt when the targets, the atlas or the
/// tile texture are replaced. (The cell stage's own groups are in [`CellStage`].)
struct Groups {
    gbuffer: wgpu::BindGroup,
}

struct TileTex {
    dims: (u16, u16),
    tex: Tex,
    last: Vec<u8>,
}

struct UiCells {
    cols: u32,
    fg: Tex,
    bg: Tex,
}

/// The scene renderer.
pub struct SceneRenderer {
    tier: Tier,
    /// The format the final draw and the UI pass write to (the warm-up's scratch target is made in
    /// it).
    out_format: wgpu::TextureFormat,
    layouts: Layouts,
    pipes: Pipes,
    meshes: Vec<MeshBuffers>,
    kit: Vec<Mesh>,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    cell: CellStage,
    /// What the last frame showed (the snapshot's change key and its lights): a frame that shows
    /// something else is a change, one that shows the same is a repeat.
    last_shown: Option<(u64, LightFeed)>,
    atlas: Option<AtlasTex>,
    tiles: Option<TileTex>,
    instances: Option<(wgpu::Buffer, u64)>,
    targets: Option<Targets>,
    groups: Option<Groups>,
    ui_params: wgpu::Buffer,
    ui_cells: Option<UiCells>,
    ui_group: Option<wgpu::BindGroup>,
    stats: FrameStats,
    lighting: Lighting,
}

pub(super) fn module(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

const MESH_ATTRS: [wgpu::VertexAttribute; 2] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 12,
        shader_location: 1,
    },
];

const INSTANCE_ATTRS: [wgpu::VertexAttribute; 4] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 2,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32,
        offset: 12,
        shader_location: 3,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 16,
        shader_location: 4,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint32,
        offset: 28,
        shader_location: 5,
    },
];

/// The two vertex buffers every kit draw reads: the mesh, then the per-instance data.
pub(super) fn vertex_buffers() -> [Option<wgpu::VertexBufferLayout<'static>>; 2] {
    [
        Some(wgpu::VertexBufferLayout {
            array_stride: VERTEX_STRIDE,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MESH_ATTRS,
        }),
        Some(wgpu::VertexBufferLayout {
            array_stride: INSTANCE_STRIDE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRS,
        }),
    ]
}

/// Builds one pass's pipeline from its definition: the layouts and colour targets are the
/// definition's, so the budget checks count what the pipeline really has.
pub(super) fn pipeline(
    device: &wgpu::Device,
    def: &PassDef,
    module: &wgpu::ShaderModule,
    layouts: &[&wgpu::BindGroupLayout],
    constants: &[(&str, f64)],
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    out_format: Option<wgpu::TextureFormat>,
) -> wgpu::RenderPipeline {
    let bgl: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(|l| Some(*l)).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(def.name),
        bind_group_layouts: &bgl,
        immediate_size: 0,
    });
    // The passes that write the caller's target name its format `OUT_FORMAT`; the caller's real
    // format (a canvas may prefer `Bgra8Unorm`) takes its place. Both cost 8 bytes a sample. Only
    // those passes get `Some`: the G-buffer's normal target is also `Rgba8Unorm` and must stay so.
    // A mistake here shows only where the caller's format is another one.
    let targets: Vec<Option<wgpu::ColorTargetState>> = def
        .targets
        .iter()
        .map(|f| {
            Some(
                match out_format {
                    Some(out) if *f == binds::OUT_FORMAT => out,
                    _ => *f,
                }
                .into(),
            )
        })
        .collect();
    let options = wgpu::PipelineCompilationOptions {
        constants,
        zero_initialize_workgroup_memory: true,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(def.name),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            compilation_options: options.clone(),
            buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fs_main"),
            compilation_options: options,
            targets: &targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: def.depth.map(|format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn color_attachment<'a>(
    view: &'a wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> Option<wgpu::RenderPassColorAttachment<'a>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        },
    })
}

fn clear() -> wgpu::LoadOp<wgpu::Color> {
    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
}

impl SceneRenderer {
    /// Builds the pipelines and the tables for `tier`. `out_format` is the format the final
    /// draw and the UI pass write to: a non-sRGB 8-bit format (`Rgba8Unorm`, or the canvas's
    /// `Bgra8Unorm`), because shaders write palette bytes straight through.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tier: Tier,
        out_format: wgpu::TextureFormat,
    ) -> Result<SceneRenderer, SceneError> {
        if !tier.is_valid() {
            return Err(SceneError::BadTier);
        }
        if out_format.is_srgb() {
            return Err(SceneError::SrgbTarget);
        }
        let layouts = Layouts {
            globals: binds::layout(device, "globals", binds::GLOBALS),
            gbuffer: binds::layout(device, "gbuffer inputs", binds::GBUFFER_INPUTS),
            light: binds::layout(device, "light inputs", binds::LIGHT_INPUTS),
            ui: binds::layout(device, "ui inputs", binds::UI_INPUTS),
        };
        let cell = CellStage::new(device, queue, tier, &layouts.globals, out_format)?;
        let m_gbuffer = module(
            device,
            "gbuffer",
            include_str!("../../shaders/scene/gbuffer.wgsl"),
        );
        let m_light = module(
            device,
            "light",
            include_str!("../../shaders/scene/light.wgsl"),
        );
        let m_ui =
            device.create_shader_module(wgpu::include_wgsl!("../../shaders/glyph_grid.wgsl"));
        let vertex_buffers = vertex_buffers();
        let lighting = Lighting::new(
            device,
            ShadowTier::for_name(tier.name),
            layouts.globals.clone(),
            layouts.gbuffer.clone(),
        );
        let o = Some(out_format);
        let pipes = Pipes {
            gbuffer: pipeline(
                device,
                &GBUFFER,
                &m_gbuffer,
                &[&layouts.globals, &layouts.gbuffer],
                &[],
                &vertex_buffers,
                None,
            ),
            light: pipeline(
                device,
                &LIGHT,
                &m_light,
                &[&layouts.globals, &layouts.light],
                &[],
                &[],
                None,
            ),
            ui: pipeline(device, &UI, &m_ui, &[&layouts.ui], &[], &[], o),
        };
        let kit = kit_meshes();
        debug_assert_eq!(kit.len(), KINDS);
        let meshes = kit
            .iter()
            .map(|m| {
                let vbytes: Vec<u8> = m.verts.iter().flat_map(|f| f.to_le_bytes()).collect();
                let ibytes: Vec<u8> = m.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                let vertex = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("kit vertices"),
                    size: vbytes.len() as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let index = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("kit indices"),
                    size: ibytes.len() as u64,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                queue.write_buffer(&vertex, 0, &vbytes);
                queue.write_buffer(&index, 0, &ibytes);
                MeshBuffers {
                    vertex,
                    index,
                    index_count: u32::try_from(m.indices.len()).unwrap_or(0),
                }
            })
            .collect();
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: GLOBALS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &layouts.globals,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let ui_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(SceneRenderer {
            tier,
            out_format,
            layouts,
            pipes,
            meshes,
            kit,
            globals,
            globals_group,
            cell,
            last_shown: None,
            atlas: None,
            tiles: None,
            instances: None,
            targets: None,
            groups: None,
            ui_params,
            ui_cells: None,
            ui_group: None,
            stats: FrameStats::default(),
            lighting,
        })
    }

    /// The light and shadow state, including the last frame's plan.
    pub fn lighting(&self) -> &Lighting {
        &self.lighting
    }

    /// The light and shadow state, to change (a test limits the caster buffer through it).
    pub fn lighting_mut(&mut self) -> &mut Lighting {
        &mut self.lighting
    }

    /// Turns every shadow on or off (the moon map and the cubes).
    pub fn set_shadows(&mut self, on: bool) {
        self.lighting.set_shadows(on);
    }

    /// Changes the shadow knobs (map and cube sizes, the cube schedule, the cap).
    pub fn set_shadow_tier(&mut self, tier: ShadowTier) {
        self.lighting.set_tier(tier);
    }

    /// Forgets every cached cube: the next frame refreshes them all (a level change, a cut).
    pub fn reset_shadows(&mut self) {
        self.lighting.reset();
    }

    /// The tier the renderer was built for.
    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// The format the final draw and the UI pass write to.
    pub fn out_format(&self) -> wgpu::TextureFormat {
        self.out_format
    }

    /// Forgets what the frames drawn so far left behind (the zone history, the cube schedule, what
    /// the last frame showed) and keeps what they built (the targets, the atlas, the font table,
    /// the tile texture, the pipelines). After a warm-up frame the next frame shows what a fresh
    /// renderer's first frame would, with nothing left to build.
    pub fn forget_frames(&mut self) {
        self.cell.reset_history();
        self.lighting.reset();
        self.last_shown = None;
    }

    /// The render clock's step for the next frames, in seconds (default 1/30). The zone
    /// smoothing blends by it; a manual clock passes its fixed step.
    pub fn set_frame_dt(&mut self, dt_s: f32) {
        self.cell.set_dt(dt_s);
    }

    /// Drops the zone history: a cut, a level change (a zoom or a resize drops
    /// it by themselves).
    pub fn reset_history(&mut self) {
        self.cell.reset_history();
    }

    /// Whether the picture is settled: the history has warmed up since the last reset and
    /// [`WARMUP_FRAMES`](super::cell::WARMUP_FRAMES) frames have run since the world last changed.
    /// A capture before this is not a settled frame.
    pub fn settled(&self) -> bool {
        self.cell.settled()
    }

    /// The cell stage, for tests.
    pub fn cell_stage(&self) -> &CellStage {
        &self.cell
    }

    /// The render targets of the last frame (for readback).
    pub fn targets(&self) -> Option<&Targets> {
        self.targets.as_ref()
    }

    /// The tile texture of the last frame (for readback).
    pub fn tile_texture(&self) -> Option<&Tex> {
        self.tiles.as_ref().map(|t| &t.tex)
    }

    /// Work counters of the last frame.
    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// Whether a frame of `camera` over a level of `dims` tiles fits the device: the supersampled
    /// G-buffer, the cell textures, the panel's cell textures and the tile texture are each at most
    /// `max_texture_dimension_2d` on a side, and the level's rows fit the depth range.
    /// [`SceneRenderer::render`] checks this before it makes a texture, so nothing is allocated for
    /// a frame that cannot be drawn; the window and the web page then draw the CPU view instead.
    pub fn check_size(
        &self,
        device: &wgpu::Device,
        camera: &GridCamera,
        dims: (u16, u16),
    ) -> Result<(), SceneError> {
        if dims.0 == 0 || dims.1 == 0 {
            return Err(SceneError::EmptyLevel);
        }
        let limit = device.limits().max_texture_dimension_2d;
        let g = TargetKey::of(camera, &self.tier).gbuffer();
        let (cw, ch) = camera.grid_cells();
        let widest = g.0.max(g.1).max(cw).max(ch);
        let widest = widest
            .max(u32::from(camera.cols))
            .max(u32::from(dims.0))
            .max(u32::from(dims.1));
        if g.0 == 0 || g.1 == 0 || widest > limit {
            return Err(SceneError::TooLarge);
        }
        // the level's rows must fit into the orthographic depth range (see `DEPTH_RANGE`)
        if f32::from(dims.1) * 0.8 + 8.0 > crate::scene::camera::DEPTH_RANGE {
            return Err(SceneError::TooLarge);
        }
        Ok(())
    }

    fn ensure_resources(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &SceneFrame<'_>,
    ) -> Result<(), SceneError> {
        let snap = frame.snapshot;
        self.check_size(device, &frame.camera, snap.dims)?;
        let key = TargetKey::of(&frame.camera, &self.tier);
        // Every replacement is prepared first, and nothing of `self` changes until all of them
        // exist: a failure part way (an atlas the cell size cannot make) leaves the renderer as
        // it was, with its targets and bind groups still a matching set.
        let new_targets =
            (self.targets.as_ref().map(|t| t.key) != Some(key)).then(|| Targets::new(device, key));
        let new_atlas = if self.atlas.as_ref().map(|a| a.cell) == Some(frame.camera.cell) {
            None
        } else {
            Some(AtlasTex::new(device, queue, frame.camera.cell).ok_or(SceneError::NoAtlas)?)
        };
        let new_tiles = (self.tiles.as_ref().map(|t| t.dims) != Some(snap.dims)).then(|| TileTex {
            dims: snap.dims,
            tex: make_tiles(device, snap.dims),
            last: Vec::new(),
        });
        let rebuild = new_targets.is_some() || new_atlas.is_some() || new_tiles.is_some();
        // The cell stage is the last thing that can fail (its font table), so it is prepared over
        // the targets this frame will use before `self` takes any of the replacements: a failure
        // leaves the targets, the groups and the cell stage as they were, a matching set. If `self`
        // took the new targets first, a failure here would leave the cell stage's groups bound to
        // the old textures, and later frames would draw into textures nothing reads. No test covers
        // this order: the atlas for the same cell size is built just above and refuses first, so a
        // test cannot make only the font table fail.
        if let Some(t) = new_targets.as_ref().or(self.targets.as_ref()) {
            self.cell.ensure(device, queue, t, frame.camera.cell)?;
        }
        if let Some(t) = new_targets {
            self.targets = Some(t);
        }
        if let Some(a) = new_atlas {
            self.atlas = Some(a);
        }
        if let Some(t) = new_tiles {
            self.tiles = Some(t);
        }
        // The tile texture is rewritten only when the sim changed what it holds.
        if let Some(tiles) = self.tiles.as_mut() {
            let bytes = snap.tile_bytes();
            if tiles.last != bytes {
                write_tex(queue, &tiles.tex, 4, &bytes);
                tiles.last = bytes;
            }
        }
        if rebuild || self.groups.is_none() {
            self.rebuild_groups(device);
        }
        Ok(())
    }

    fn rebuild_groups(&mut self, device: &wgpu::Device) {
        let (Some(_), Some(_), Some(tiles)) = (
            self.targets.as_ref(),
            self.atlas.as_ref(),
            self.tiles.as_ref(),
        ) else {
            return;
        };
        self.groups = Some(Groups {
            gbuffer: texture_group(
                device,
                "gbuffer inputs",
                &self.layouts.gbuffer,
                &[&tiles.tex.view],
            ),
        });
        self.lighting.set_tiles(device, &tiles.tex.view);
        self.ui_group = None;
    }

    fn ensure_ui(&mut self, device: &wgpu::Device, cols: u32) {
        if self.ui_cells.as_ref().map(|c| c.cols) != Some(cols) {
            let size = (cols, u32::from(PANEL_ROWS));
            let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
            self.ui_cells = Some(UiCells {
                cols,
                fg: super::resources::make_tex(
                    device,
                    "ui glyph and ink",
                    size,
                    binds::CELL_FORMATS[0],
                    usage,
                ),
                bg: super::resources::make_tex(
                    device,
                    "ui background",
                    size,
                    binds::CELL_FORMATS[1],
                    usage,
                ),
            });
            self.ui_group = None;
        }
        if self.ui_group.is_none()
            && let (Some(cells), Some(atlas)) = (self.ui_cells.as_ref(), self.atlas.as_ref())
        {
            self.ui_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ui"),
                layout: &self.layouts.ui,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.ui_params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&cells.fg.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&cells.bg.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&atlas.tex.view),
                    },
                ],
            }));
        }
    }

    /// Draws one frame into `target`: the world area, `cols x rows` cells at the top left, then the
    /// panel rows under it. The target must be at least `cols * cell.w` wide and
    /// `(rows + PANEL_ROWS) * cell.h` high. Returns the submission, so the caller can wait for the
    /// GPU to finish it.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &SceneFrame<'_>,
        target: &wgpu::TextureView,
    ) -> Result<wgpu::SubmissionIndex, SceneError> {
        if !frame.camera.in_range() {
            return Err(SceneError::CameraOutOfRange);
        }
        let cam = &frame.camera;
        let cell: CellSize = cam.cell;
        self.ensure_resources(device, queue, frame)?;
        self.ensure_ui(device, u32::from(frame.camera.cols));
        // A frame that shows something new is not settled until the smoothing has blended it in; a
        // repeat of a settled frame blends nothing, so a redraw with no change draws the glyphs
        // the last frame drew.
        let snapshot = frame.snapshot;
        let shown = (snapshot.change_key(), frame.lights.clone());
        let changed = self.last_shown.as_ref() != Some(&shown);
        self.last_shown = Some(shown);
        if changed {
            self.cell.note_change();
        }
        // A frame whose yaw is not at rest, or differs from the last frame's, blends the zones as
        // any moving frame does. Holding still there would draw the first turn frame from the last
        // frame's zones with no blend at all.
        let yaw_moves = self.cell.yaw_moves(&frame.camera);
        self.cell
            .set_hold_still(!changed && !yaw_moves && self.cell.settled());

        // Per-frame data.
        let mut g = Globals::for_frame(cam, &self.tier, snapshot.dims, frame.text_strength);
        g.set_turn(cam);
        queue.write_buffer(&self.globals, 0, &g.bytes());
        let batch = Batch::new(&snapshot.instances);
        let need = (batch.bytes.len() as u64).max(INSTANCE_STRIDE);
        if self.instances.as_ref().is_none_or(|(_, cap)| *cap < need) {
            let cap = need.next_power_of_two();
            self.instances = Some((
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instances"),
                    size: cap,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                cap,
            ));
        }
        if let Some((buf, _)) = self.instances.as_ref() {
            queue.write_buffer(buf, 0, &batch.bytes);
        }
        self.stats = FrameStats {
            draws: batch.draws(),
            triangles: batch.tris(&self.kit),
            gbuffer: TargetKey::of(cam, &self.tier).gbuffer(),
            cells: {
                let (w, h) = cam.grid_cells();
                w * h
            },
            shadow: ShadowStats::default(),
        };
        self.lighting
            .prepare(device, queue, snapshot, frame.lights, &self.kit);
        self.stats.shadow = self.lighting.stats();
        self.upload_panel(queue, frame, cell);

        let (Some(t), Some(groups), Some(inst), Some(ui_group), Some(tiles)) = (
            self.targets.as_ref(),
            self.groups.as_ref(),
            self.instances.as_ref(),
            self.ui_group.as_ref(),
            self.tiles.as_ref(),
        ) else {
            return Err(SceneError::NoAtlas);
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("scene frame"),
        });
        // the shadow passes first: the moon map, then the cube faces the schedule chose
        self.lighting.encode_shadows(&mut encoder, &self.meshes);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gbuffer"),
                color_attachments: &[
                    color_attachment(&t.albedo.view, clear()),
                    color_attachment(&t.normal.view, clear()),
                    color_attachment(&t.exact.view, clear()),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipes.gbuffer);
            pass.set_bind_group(0, &self.globals_group, &[]);
            pass.set_bind_group(1, &groups.gbuffer, &[]);
            for (kind, first, count) in &batch.ranges {
                if let Some(mesh) = self.meshes.get(usize::from(*kind)) {
                    pass.set_vertex_buffer(0, mesh.vertex.slice(..));
                    pass.set_vertex_buffer(1, inst.0.slice(..));
                    pass.set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, *first..*first + *count);
                }
            }
        }
        let light_group = self.lighting.light_group(
            device,
            &self.layouts.light,
            &t.albedo.view,
            &t.normal.view,
            &t.exact.view,
            &tiles.tex.view,
        );
        self.fullscreen(
            &mut encoder,
            "light",
            &[&t.lit.view],
            &self.pipes.light,
            Some(&light_group),
        );
        // Gather, smooth, decide and (full tier) clarity, then the history copies
        self.cell
            .encode(queue, &mut encoder, &self.globals_group, t, cam);
        // The final draw covers the world area; the UI pass then draws the panel under it.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("final"),
                color_attachments: &[color_attachment(
                    target,
                    wgpu::LoadOp::Clear({
                        let [r, g, b] = palette::BACKGROUND.map(|c| f64::from(c) / 255.0);
                        wgpu::Color { r, g, b, a: 1.0 }
                    }),
                )],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let (w, h) = (u32::from(cam.cols) * cell.w, u32::from(cam.rows) * cell.h);
            if let Some(final_group) = self.cell.final_group() {
                pass.set_pipeline(self.cell.final_pipeline());
                pass.set_bind_group(0, &self.globals_group, &[]);
                pass.set_bind_group(1, final_group, &[]);
                pass.set_scissor_rect(0, 0, w, h);
                pass.draw(0..3, 0..1);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui"),
                color_attachments: &[color_attachment(target, wgpu::LoadOp::Load)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let y = u32::from(cam.rows) * cell.h;
            let (w, h) = (u32::from(cam.cols) * cell.w, u32::from(PANEL_ROWS) * cell.h);
            pass.set_pipeline(&self.pipes.ui);
            pass.set_bind_group(0, ui_group, &[]);
            pass.set_scissor_rect(0, y, w, h);
            pass.draw(0..3, 0..1);
        }
        Ok(queue.submit([encoder.finish()]))
    }

    fn fullscreen(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        targets: &[&wgpu::TextureView],
        pipeline: &wgpu::RenderPipeline,
        group: Option<&wgpu::BindGroup>,
    ) {
        let attachments: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = targets
            .iter()
            .map(|v| color_attachment(v, clear()))
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.globals_group, &[]);
        if let Some(g) = group {
            pass.set_bind_group(1, g, &[]);
        }
        pass.draw(0..3, 0..1);
    }

    /// Uploads the panel rows and the UI pass's params. The panel grid starts at the target
    /// pixel row where the world area ends.
    fn upload_panel(&self, queue: &wgpu::Queue, frame: &SceneFrame<'_>, cell: CellSize) {
        let Some(ui) = self.ui_cells.as_ref() else {
            return;
        };
        let cols = usize::try_from(ui.cols).unwrap_or(0);
        let rows = usize::from(PANEL_ROWS);
        let mut fg = vec![0_u8; cols * rows * 4];
        let mut bg = vec![0_u8; cols * rows * 4];
        let panel = frame.panel;
        // Take the last PANEL_ROWS rows of the buffer given; a narrower or shorter one leaves
        // blank (zero) cells, which the glyph grid pass draws as palette-black spaces.
        let first_row = usize::from(panel.rows).saturating_sub(rows);
        for row in 0..rows {
            for col in 0..cols {
                let src = (first_row + row) * usize::from(panel.cols) + col;
                let Some(c) = (col < usize::from(panel.cols)
                    && first_row + row < usize::from(panel.rows))
                .then(|| panel.cells.get(src))
                .flatten() else {
                    continue;
                };
                let [low, high] = c.glyph.to_le_bytes();
                let at = (row * cols + col) * 4;
                fg[at..at + 4].copy_from_slice(&[low, c.fg[0], c.fg[1], c.fg[2]]);
                bg[at..at + 4].copy_from_slice(&[c.bg[0], c.bg[1], c.bg[2], high]);
            }
        }
        write_tex(queue, &ui.fg, 4, &fg);
        write_tex(queue, &ui.bg, 4, &bg);
        let params = [
            ui.cols,
            u32::from(PANEL_ROWS),
            cell.w,
            cell.h,
            crate::glyphs::ATLAS_COLUMNS,
            0,
            u32::from(frame.camera.rows) * cell.h,
            0,
        ];
        let bytes: Vec<u8> = params.iter().flat_map(|p| p.to_le_bytes()).collect();
        queue.write_buffer(&self.ui_params, 0, &bytes);
    }
}
