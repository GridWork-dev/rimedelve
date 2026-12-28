//! The passes' formats and bindings as data, and the layouts built from them.
//!
//! One table describes each pass: its colour formats, its depth format and its bind groups.
//! The pipelines are built from these definitions, and the byte-cost and limit checks
//! (`budget.rs`) count from the same definitions, so the numbers the checks print are the
//! numbers of the real pipelines.

use wgpu::TextureFormat as Tf;

/// G-buffer colour targets: the albedo (sRGB-encoded by the hardware; its alpha is unused), then
/// the octahedral normal, material id and covered flag, then the sample's exact view distance in
/// metres, which the lighting pass builds a position from. 8 + 8 + 4 = 20 bytes on the WebGPU
/// spec's cost table.
pub const GBUFFER_FORMATS: [Tf; 3] = [Tf::Rgba8UnormSrgb, Tf::Rgba8Unorm, Tf::R32Float];
/// The G-buffer's depth.
pub const DEPTH_FORMAT: Tf = Tf::Depth32Float;
/// Lit radiance.
pub const LIT_FORMAT: Tf = Tf::Rgba16Float;
/// Cell gather: zones 0 to 3; zones 4 and 5 with the albedo mean and the zone kind; reference
/// position and flags. 8 + 8 + 16 = 32 bytes, exactly the WebGPU limit.
pub const GATHER_FORMATS: [Tf; 3] = [Tf::Rgba16Float, Tf::Rgba16Float, Tf::Rgba32Float];
/// Zone smoothing: the smoothed zones, laid out as in the gather's first two targets.
pub const SMOOTH_FORMATS: [Tf; 2] = [Tf::Rgba16Float, Tf::Rgba16Float];
/// Clarity: one gain per cell.
pub const CLARITY_FORMAT: Tf = Tf::R16Float;
/// The shape table: two RGBA32F texels per glyph, read with `textureLoad`.
pub const SHAPE_FORMAT: Tf = Tf::Rgba32Float;
/// The candidate lists.
pub const CAND_FORMAT: Tf = Tf::R16Uint;
/// Cell decide: the two cell textures the glyph grid pass reads.
pub const CELL_FORMATS: [Tf; 2] = [Tf::Rgba8Uint, Tf::Rgba8Uint];
/// The final draw's target (not sRGB: shaders write palette bytes straight through).
pub const OUT_FORMAT: Tf = Tf::Rgba8Unorm;
/// The glyph atlas.
pub const ATLAS_FORMAT: Tf = Tf::R8Unorm;
/// The vocabulary table.
pub const VOCAB_FORMAT: Tf = Tf::R16Uint;
/// The tile texture: light, seen, ice, heat.
pub const TILE_FORMAT: Tf = Tf::Rgba8Uint;
/// A cube shadow's face: the distance from the capture origin in metres, half precision.
pub const CUBE_FORMAT: Tf = Tf::R16Float;

/// One binding of a bind group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bind {
    /// A uniform buffer, visible to both stages.
    Uniform,
    /// A 2D float texture read with `textureLoad` (so never filtered).
    Float,
    /// A 2D unsigned-integer texture read with `textureLoad`.
    Uint,
    /// A 2D depth texture read with `textureLoad`.
    Depth,
    /// A 2D array of float textures (the six faces of a cube) read with `textureLoad`.
    FloatArray,
}

impl Bind {
    /// Whether the binding is a sampled texture.
    pub fn is_texture(self) -> bool {
        !matches!(self, Bind::Uniform)
    }
}

/// A group of just the globals uniform.
pub const GLOBALS: &[Bind] = &[Bind::Uniform];
/// The G-buffer pass reads the tile texture: geometry on a tile the player has not seen is
/// discarded there, so it neither shows nor hides what is behind it.
pub const GBUFFER_INPUTS: &[Bind] = &[Bind::Uint];
/// Lighting reads: albedo, normal and material, the exact view distance, the tile texture, the
/// light list, the moon map, the torch cube, the furnace's static and characters cubes.
pub const LIGHT_INPUTS: &[Bind] = &[
    Bind::Float,
    Bind::Float,
    Bind::Float,
    Bind::Uint,
    Bind::Uniform,
    Bind::Depth,
    Bind::FloatArray,
    Bind::FloatArray,
    Bind::FloatArray,
];
/// The moon and cube passes read the tile texture: geometry on an unseen tile casts nothing.
pub const SHADOW_INPUTS: &[Bind] = &[Bind::Uint];
/// Gather reads: normal and material, the exact view distance (the third G-buffer target, not the
/// depth buffer), albedo, lit radiance, the vocabulary.
pub const GATHER_INPUTS: &[Bind] = &[
    Bind::Float,
    Bind::Float,
    Bind::Float,
    Bind::Float,
    Bind::Uint,
];
/// Smoothing reads the raw zones, the previous smoothed zones and the cell parameters.
pub const SMOOTH_INPUTS: &[Bind] = &[
    Bind::Float,
    Bind::Float,
    Bind::Float,
    Bind::Float,
    Bind::Uniform,
];
/// Decide reads: smoothed zones a and b, position and flags, lit radiance, the vocabulary, the
/// candidate lists, the shape table, the previous frame's two cell textures and the parameters.
pub const DECIDE_INPUTS: &[Bind] = &[
    Bind::Float,
    Bind::Float,
    Bind::Float,
    Bind::Float,
    Bind::Uint,
    Bind::Uint,
    Bind::Float,
    Bind::Uint,
    Bind::Uint,
    Bind::Uniform,
];
/// Clarity reads: the two cell textures and the parameters.
pub const CLARITY_INPUTS: &[Bind] = &[Bind::Uint, Bind::Uint, Bind::Uniform];
/// The final draw reads: the two cell textures, the atlas and the clarity gain.
pub const FINAL_INPUTS: &[Bind] = &[Bind::Uint, Bind::Uint, Bind::Float, Bind::Float];
/// The UI pass (the panel rows, drawn by `glyph_grid.wgsl`): its params, the cell textures, the
/// atlas.
pub const UI_INPUTS: &[Bind] = &[Bind::Uniform, Bind::Uint, Bind::Uint, Bind::Float];

/// What one pass is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassDef {
    /// A short name, for labels and the budget table.
    pub name: &'static str,
    /// Colour targets in attachment order.
    pub targets: &'static [Tf],
    /// The depth attachment, if any.
    pub depth: Option<Tf>,
    /// Bind groups, each a list of bindings numbered from 0.
    pub groups: &'static [&'static [Bind]],
}

/// The G-buffer pass.
pub const GBUFFER: PassDef = PassDef {
    name: "gbuffer",
    targets: &GBUFFER_FORMATS,
    depth: Some(DEPTH_FORMAT),
    groups: &[GLOBALS, GBUFFER_INPUTS],
};
/// The moon map pass: depth only.
pub const MOON: PassDef = PassDef {
    name: "moon",
    targets: &[],
    depth: Some(DEPTH_FORMAT),
    groups: &[GLOBALS, SHADOW_INPUTS],
};
/// One face of a cube shadow: a distance and a depth scratch.
pub const CUBE: PassDef = PassDef {
    name: "cube",
    targets: &[CUBE_FORMAT],
    depth: Some(DEPTH_FORMAT),
    groups: &[GLOBALS, SHADOW_INPUTS],
};
/// The lighting pass.
pub const LIGHT: PassDef = PassDef {
    name: "light",
    targets: &[LIT_FORMAT],
    depth: None,
    groups: &[GLOBALS, LIGHT_INPUTS],
};
/// The cell gather.
pub const GATHER: PassDef = PassDef {
    name: "gather",
    targets: &GATHER_FORMATS,
    depth: None,
    groups: &[GLOBALS, GATHER_INPUTS],
};
/// The zone smoothing.
pub const SMOOTH: PassDef = PassDef {
    name: "smooth",
    targets: &SMOOTH_FORMATS,
    depth: None,
    groups: &[GLOBALS, SMOOTH_INPUTS],
};
/// The clarity gain (full tier).
pub const CLARITY: PassDef = PassDef {
    name: "clarity",
    targets: &[CLARITY_FORMAT],
    depth: None,
    groups: &[GLOBALS, CLARITY_INPUTS],
};
/// The cell decide.
pub const DECIDE: PassDef = PassDef {
    name: "decide",
    targets: &CELL_FORMATS,
    depth: None,
    groups: &[GLOBALS, DECIDE_INPUTS],
};
/// The final draw.
pub const FINAL: PassDef = PassDef {
    name: "final",
    targets: &[OUT_FORMAT],
    depth: None,
    groups: &[GLOBALS, FINAL_INPUTS],
};
/// The UI pass.
pub const UI: PassDef = PassDef {
    name: "ui",
    targets: &[OUT_FORMAT],
    depth: None,
    groups: &[UI_INPUTS],
};

/// Every pass the scene can encode, in order of first use in a frame.
pub const PASSES: [PassDef; 10] = [
    MOON, CUBE, GBUFFER, LIGHT, GATHER, SMOOTH, DECIDE, CLARITY, FINAL, UI,
];

/// The bind group layout entries of one group.
pub fn entries(binds: &[Bind]) -> Vec<wgpu::BindGroupLayoutEntry> {
    binds
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let binding = u32::try_from(i).unwrap_or(0);
            let (visibility, ty) = match b {
                Bind::Uniform => (
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                Bind::Float => (
                    wgpu::ShaderStages::FRAGMENT,
                    texture(wgpu::TextureSampleType::Float { filterable: false }),
                ),
                Bind::Uint => (
                    wgpu::ShaderStages::FRAGMENT,
                    texture(wgpu::TextureSampleType::Uint),
                ),
                Bind::Depth => (
                    wgpu::ShaderStages::FRAGMENT,
                    texture(wgpu::TextureSampleType::Depth),
                ),
                Bind::FloatArray => (
                    wgpu::ShaderStages::FRAGMENT,
                    texture_dim(
                        wgpu::TextureSampleType::Float { filterable: false },
                        wgpu::TextureViewDimension::D2Array,
                    ),
                ),
            };
            wgpu::BindGroupLayoutEntry {
                binding,
                visibility,
                ty,
                count: None,
            }
        })
        .collect()
}

fn texture(sample_type: wgpu::TextureSampleType) -> wgpu::BindingType {
    texture_dim(sample_type, wgpu::TextureViewDimension::D2)
}

fn texture_dim(
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type,
        view_dimension,
        multisampled: false,
    }
}

/// Creates the layout of one group.
pub fn layout(device: &wgpu::Device, label: &str, binds: &[Bind]) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries(binds),
    })
}
