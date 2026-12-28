//! Textures and buffers the scene passes own, and the bind groups over them.

use super::binds::{
    ATLAS_FORMAT, CELL_FORMATS, DEPTH_FORMAT, GATHER_FORMATS, GBUFFER_FORMATS, LIT_FORMAT,
    TILE_FORMAT,
};
use super::tier::Tier;
use crate::glyphs::GlyphAtlas;
use crate::scene::GridCamera;
use crate::view::CellSize;

/// A texture and its default view.
pub struct Tex {
    /// The texture.
    pub texture: wgpu::Texture,
    /// Its default view.
    pub view: wgpu::TextureView,
    /// Width and height in texels.
    pub size: (u32, u32),
}

/// Usage for every render target: drawn into, sampled, and copied out for readback tests.
const TARGET_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC);

/// Creates a 2D texture and its view.
pub fn make_tex(
    device: &wgpu::Device,
    label: &str,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> Tex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0.max(1),
            height: size.1.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Tex {
        texture,
        view,
        size,
    }
}

/// Writes `bytes` (tightly packed rows of `bytes_per_texel`) into a whole 2D texture.
pub fn write_tex(queue: &wgpu::Queue, tex: &Tex, bytes_per_texel: u32, bytes: &[u8]) {
    let (w, h) = tex.size;
    if w == 0 || h == 0 {
        return;
    }
    queue.write_texture(
        tex.texture.as_image_copy(),
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * bytes_per_texel),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

/// What a set of targets was sized for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetKey {
    /// Grid size in cells, margin included.
    pub grid: (u32, u32),
    /// G-buffer samples per cell.
    pub samples: (u32, u32),
}

impl TargetKey {
    /// The key of a camera at a tier.
    pub fn of(camera: &GridCamera, tier: &Tier) -> TargetKey {
        TargetKey {
            grid: camera.grid_cells(),
            samples: tier.samples,
        }
    }

    /// The G-buffer's size in samples.
    pub fn gbuffer(&self) -> (u32, u32) {
        (self.grid.0 * self.samples.0, self.grid.1 * self.samples.1)
    }
}

/// The G-buffer, the lit picture, the gather pass's targets and the cell textures, all made for one
/// [`TargetKey`].
pub struct Targets {
    /// What they were sized for.
    pub key: TargetKey,
    /// Albedo, sRGB-encoded. The alpha is 0 and not read.
    pub albedo: Tex,
    /// Octahedral normal, material id, covered flag.
    pub normal: Tex,
    /// The exact view distance of each sample in metres: how far its point lies along the camera's
    /// forward axis.
    pub exact: Tex,
    /// Depth.
    pub depth: Tex,
    /// Lit radiance. The alpha says what the player knows of the spot: 0 nothing, 0.25 seen earlier
    /// but dark now, 1 lit.
    pub lit: Tex,
    /// Zone luminances 0 to 3.
    pub zones_a: Tex,
    /// Zone luminances 4 and 5.
    pub zones_b: Tex,
    /// Reference position and packed flags.
    pub pos: Tex,
    /// Cell texture 0: glyph low byte and ink.
    pub cell_fg: Tex,
    /// Cell texture 1: background and glyph high byte.
    pub cell_bg: Tex,
}

impl Targets {
    /// Allocates the targets for `key`.
    pub fn new(device: &wgpu::Device, key: TargetKey) -> Targets {
        let g = key.gbuffer();
        let c = key.grid;
        Targets {
            key,
            albedo: make_tex(device, "albedo", g, GBUFFER_FORMATS[0], TARGET_USAGE),
            normal: make_tex(
                device,
                "normal and material",
                g,
                GBUFFER_FORMATS[1],
                TARGET_USAGE,
            ),
            exact: make_tex(
                device,
                "exact view distance",
                g,
                GBUFFER_FORMATS[2],
                TARGET_USAGE,
            ),
            depth: make_tex(device, "depth", g, DEPTH_FORMAT, TARGET_USAGE),
            lit: make_tex(device, "lit radiance", g, LIT_FORMAT, TARGET_USAGE),
            zones_a: make_tex(device, "zones a", c, GATHER_FORMATS[0], TARGET_USAGE),
            zones_b: make_tex(device, "zones b", c, GATHER_FORMATS[1], TARGET_USAGE),
            pos: make_tex(
                device,
                "reference position",
                c,
                GATHER_FORMATS[2],
                TARGET_USAGE,
            ),
            cell_fg: make_tex(
                device,
                "cell glyph and ink",
                c,
                CELL_FORMATS[0],
                TARGET_USAGE,
            ),
            cell_bg: make_tex(device, "cell background", c, CELL_FORMATS[1], TARGET_USAGE),
        }
    }
}

/// The glyph atlas on the GPU, for one cell size.
pub struct AtlasTex {
    /// The cell size it was built for.
    pub cell: CellSize,
    /// The texture.
    pub tex: Tex,
}

impl AtlasTex {
    /// Builds and uploads the built-in atlas for `cell`; `None` when it has no glyphs or is
    /// bigger than the device allows.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, cell: CellSize) -> Option<AtlasTex> {
        let atlas = GlyphAtlas::builtin(cell);
        let (w, h) = atlas.size();
        let limit = device.limits().max_texture_dimension_2d;
        if w == 0 || h == 0 || w > limit || h > limit {
            return None;
        }
        let tex = make_tex(
            device,
            "glyph atlas",
            (w, h),
            ATLAS_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        write_tex(queue, &tex, 1, atlas.pixels());
        Some(AtlasTex { cell, tex })
    }
}

/// The tile texture for a level of `dims` tiles.
pub fn make_tiles(device: &wgpu::Device, dims: (u16, u16)) -> Tex {
    make_tex(
        device,
        "tiles",
        (u32::from(dims.0), u32::from(dims.1)),
        TILE_FORMAT,
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
    )
}

/// A bind group of texture views (and nothing else), in binding order.
pub fn texture_group(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    views: &[&wgpu::TextureView],
) -> wgpu::BindGroup {
    let entries: Vec<wgpu::BindGroupEntry<'_>> = views
        .iter()
        .enumerate()
        .map(|(i, v)| wgpu::BindGroupEntry {
            binding: u32::try_from(i).unwrap_or(0),
            resource: wgpu::BindingResource::TextureView(v),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}
