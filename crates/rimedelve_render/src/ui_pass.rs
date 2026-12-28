//! The UI pass: the UI layer drawn after the world, opaque, at an integer scale, from a
//! [`UiBuffer`] and the UI atlas.
//!
//! `rimedelve_ui` hands over plain data: a grid of cells (a 16-bit atlas slot, ink and background)
//! and an atlas of 6 by 12 one-bit tiles. The pass uploads the atlas once, later only the rows
//! with new tiles, and each frame the two small cell textures; a fullscreen triangle then looks
//! every pixel up. It draws exactly what `rimedelve_ui::rasterise` draws on the CPU; a test reads
//! the pixels back and compares them. A clear cell ([`rimedelve_ui::UiCell::CLEAR`]) draws
//! nothing, so the world shows through wherever no panel is. A slot past the atlas's last tile
//! draws blank, as the CPU's `tile` does (the texture may still hold an older atlas's glyph
//! there).
//!
//! What the pass reads of `rimedelve_ui`, and nothing else: `UiBuffer` (its size and cells),
//! `cell::Width` (a `Head` cell, left over where a wide glyph did not fit, is blank), `UiAtlas`
//! (`len`, `tile`), the atlas layout constants `atlas::{ATLAS_PX, TILES_PER_ROW}` and the font's
//! tile size and bit reader `font::{TILE_W, TILE_H, tile_pixel}`.

use rimedelve_ui::atlas::{ATLAS_PX, TILES_PER_ROW};
use rimedelve_ui::cell::Width;
use rimedelve_ui::font::{TILE_H, TILE_W, tile_pixel};
use rimedelve_ui::{UiAtlas, UiBuffer};

/// Size in bytes of the shader's `Params` uniform: twelve `u32` (a uniform struct is a multiple
/// of sixteen bytes).
const PARAMS_SIZE: u64 = 48;

/// The UI layer to draw over a frame: the cells, the atlas that names their tiles, and where
/// and how large to draw them.
#[derive(Clone, Copy)]
pub struct UiLayer<'a> {
    pub buffer: &'a UiBuffer,
    pub atlas: &'a UiAtlas,
    /// Changes whenever `atlas` is a different atlas (a new locale), so the pass uploads it
    /// afresh. An atlas that only grew keeps its generation: the pass appends the new tiles.
    pub atlas_generation: u64,
    /// Target pixels per tile pixel: the UI scale times the display factor. 0 draws as 1.
    pub pixel_scale: u32,
    /// The target pixel where the grid's top-left cell starts.
    pub origin: (u32, u32),
}

struct CellTextures {
    cols: u16,
    rows: u16,
    ink: wgpu::Texture,
    bg: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// The pipeline, the atlas texture and the per-grid cell textures of the UI pass.
pub struct UiPass {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    atlas_texture: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    /// How many atlas tiles are on the GPU, and of which atlas.
    uploaded: usize,
    generation: Option<u64>,
    cells: Option<CellTextures>,
}

fn rgba_uint_texture(device: &wgpu::Device, cols: u16, rows: u16, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: u32::from(cols),
            height: u32::from(rows),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn write_texels(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    origin: (u32, u32),
    size: (u32, u32),
    bytes_per_texel: u32,
    bytes: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: origin.0,
                y: origin.1,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.0 * bytes_per_texel),
            rows_per_image: Some(size.1),
        },
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
}

fn texture_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

impl UiPass {
    /// Builds the pipeline for targets of `format` (not sRGB: the shader writes bytes straight)
    /// and the empty atlas texture.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> UiPass {
        let module = device.create_shader_module(wgpu::include_wgsl!("../shaders/ui_pass.wgsl"));
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui pass bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(PARAMS_SIZE),
                    },
                    count: None,
                },
                texture_entry(1, wgpu::TextureSampleType::Uint),
                texture_entry(2, wgpu::TextureSampleType::Uint),
                texture_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui pass layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui pass"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui pass params"),
            size: PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_PX,
                height: ATLAS_PX,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        UiPass {
            pipeline,
            bind_group_layout,
            params,
            atlas_texture,
            atlas_view,
            uploaded: 0,
            generation: None,
            cells: None,
        }
    }

    /// Uploads the atlas tiles the GPU does not have yet, a whole row of tiles at a time. A new
    /// generation, or an atlas smaller than what was uploaded, starts again from the first tile.
    /// Returns the bytes written.
    fn upload_atlas(&mut self, queue: &wgpu::Queue, layer: &UiLayer<'_>) -> usize {
        let len = layer.atlas.len();
        if self.generation != Some(layer.atlas_generation) || len < self.uploaded {
            self.uploaded = 0;
            self.generation = Some(layer.atlas_generation);
        }
        if len == self.uploaded {
            return 0;
        }
        let per_row = TILES_PER_ROW as usize;
        let (tw, th) = (usize::from(TILE_W), usize::from(TILE_H));
        let row_w = per_row * tw;
        let first_row = self.uploaded / per_row;
        let last_row = (len - 1) / per_row;
        let mut written = 0;
        for row in first_row..=last_row {
            let mut pixels = vec![0u8; row_w * th];
            for i in 0..per_row {
                let slot = row * per_row + i;
                if slot >= len {
                    break;
                }
                let Ok(slot) = u16::try_from(slot) else { break };
                let tile = layer.atlas.tile(slot);
                for y in 0..th {
                    for x in 0..tw {
                        let on = tile_pixel(
                            tile,
                            0,
                            u8::try_from(x).unwrap_or(u8::MAX),
                            u8::try_from(y).unwrap_or(u8::MAX),
                        );
                        pixels[y * row_w + i * tw + x] = if on { 255 } else { 0 };
                    }
                }
            }
            let (Ok(w), Ok(h), Ok(y0)) = (
                u32::try_from(row_w),
                u32::try_from(th),
                u32::try_from(row * th),
            ) else {
                break;
            };
            write_texels(queue, &self.atlas_texture, (0, y0), (w, h), 1, &pixels);
            written += pixels.len();
        }
        self.uploaded = len;
        written
    }

    /// Draws `layer` over what `target` holds (it loads the target, it does not clear it) and
    /// returns the bytes of atlas it had to upload (0 once the atlas is on the GPU, and only
    /// the new rows of tiles after an append). Returns 0 without drawing when the grid is
    /// empty, or larger than the device's texture limit, or the target has no area. Clear
    /// cells, and every pixel outside the grid, keep what was there.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer: &UiLayer<'_>,
        target: &wgpu::TextureView,
        target_size: (u32, u32),
    ) -> usize {
        let (cols, rows) = (layer.buffer.cols(), layer.buffer.rows());
        if cols == 0 || rows == 0 || target_size.0 == 0 || target_size.1 == 0 {
            return 0;
        }
        let limit = device.limits().max_texture_dimension_2d;
        if u32::from(cols) > limit || u32::from(rows) > limit || ATLAS_PX > limit {
            return 0;
        }
        if layer.buffer.cells().len() != usize::from(cols) * usize::from(rows) {
            return 0;
        }
        let atlas_bytes = self.upload_atlas(queue, layer);

        if !self
            .cells
            .as_ref()
            .is_some_and(|c| c.cols == cols && c.rows == rows)
        {
            let ink = rgba_uint_texture(device, cols, rows, "ui cell slot and ink");
            let bg = rgba_uint_texture(device, cols, rows, "ui cell background");
            let ink_view = ink.create_view(&wgpu::TextureViewDescriptor::default());
            let bg_view = bg.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ui pass"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&ink_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&bg_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                    },
                ],
            });
            self.cells = Some(CellTextures {
                cols,
                rows,
                ink,
                bg,
                bind_group,
            });
        }
        let Some(textures) = self.cells.as_ref() else {
            return atlas_bytes;
        };

        // The slot is two bytes: the low byte rides with the ink and the high byte in the
        // background's alpha. A `Head` cell is blank, whatever slot it holds.
        let mut ink_bytes = Vec::with_capacity(layer.buffer.cells().len() * 4);
        let mut bg_bytes = Vec::with_capacity(layer.buffer.cells().len() * 4);
        for c in layer.buffer.cells() {
            let slot = if c.width == Width::Head { 0 } else { c.slot };
            let [low, high] = slot.to_le_bytes();
            ink_bytes.extend_from_slice(&[low, c.ink[0], c.ink[1], c.ink[2]]);
            bg_bytes.extend_from_slice(&[c.bg[0], c.bg[1], c.bg[2], high]);
        }
        let size = (u32::from(cols), u32::from(rows));
        write_texels(queue, &textures.ink, (0, 0), size, 4, &ink_bytes);
        write_texels(queue, &textures.bg, (0, 0), size, 4, &bg_bytes);

        let params = [
            u32::from(cols),
            u32::from(rows),
            u32::from(TILE_W),
            u32::from(TILE_H),
            layer.pixel_scale.max(1),
            TILES_PER_ROW,
            layer.origin.0,
            layer.origin.1,
            u32::try_from(layer.atlas.len()).unwrap_or(u32::MAX),
            0,
            0,
            0,
        ];
        let mut params_bytes = Vec::with_capacity(PARAMS_SIZE as usize);
        for value in params {
            params_bytes.extend_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.params, 0, &params_bytes);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ui pass"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &textures.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
        atlas_bytes
    }
}
