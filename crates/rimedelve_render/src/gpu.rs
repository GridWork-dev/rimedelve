//! The wgpu glyph pass: draws a [`CellBuffer`] with one fullscreen fragment
//! shader. Per-cell data lives in textures; there are no compute pipelines and
//! no storage buffers, so the same pass can run on any backend.

use crate::cells::{CellBuffer, palette};
use crate::glyphs::{ATLAS_COLUMNS, GlyphAtlas};
use crate::ui_pass::{UiLayer, UiPass};
use crate::view::{CellSize, DEFAULT_CELL_SIZE, target_offset};
use std::fmt;

/// Size in bytes of the shader's `Params` uniform.
const PARAMS_SIZE: u64 = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// The grid has no cells, or a cell has no pixels.
    EmptyGrid,
    /// The grid or the glyph atlas is wider or taller than the GPU's texture
    /// limit allows.
    GridTooLarge,
    /// A window-sized frame is larger than the GPU allows: a side past the texture limit, or a
    /// readback buffer past the device's largest buffer.
    FrameTooLarge { width: u32, height: u32 },
    /// No graphics adapter is available.
    NoAdapter(String),
    /// The adapter refused to create a device.
    Device(String),
    /// wgpu reported a validation error while drawing.
    Validation(String),
    /// Reading the rendered pixels back failed.
    Readback(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::EmptyGrid => write!(f, "the cell grid has no cells"),
            RenderError::GridTooLarge => write!(f, "the cell grid exceeds the GPU texture limit"),
            RenderError::FrameTooLarge { width, height } => write!(
                f,
                "a {width}x{height} pixel frame is more than the GPU can draw and read back"
            ),
            RenderError::NoAdapter(why) => write!(f, "no graphics adapter: {why}"),
            RenderError::Device(why) => write!(f, "cannot create a graphics device: {why}"),
            RenderError::Validation(why) => write!(f, "wgpu validation error: {why}"),
            RenderError::Readback(why) => write!(f, "cannot read back the frame: {why}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// Where the grid sits inside a render target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridLayout {
    pub off_x: u32,
    pub off_y: u32,
}

/// The grid of `cols x rows` cells of size `cell`, centred in `target` with no
/// scaling, or `None` when the target has no area, the grid or a cell is empty,
/// or the grid does not fit. A `None` means: skip the frame.
pub fn grid_layout(cols: u16, rows: u16, cell: CellSize, target: (u32, u32)) -> Option<GridLayout> {
    if cols == 0 || rows == 0 || cell.w == 0 || cell.h == 0 {
        return None;
    }
    let (off_x, off_y) = target_offset(target, cell, (cols, rows))?;
    Some(GridLayout { off_x, off_y })
}

/// The grid of `cols x rows` cells of size `cell` with its top-left corner at `origin` in
/// `target`, or `None` when the grid or a cell is empty or the grid does not fit from there.
pub fn placed_layout(
    cols: u16,
    rows: u16,
    cell: CellSize,
    target: (u32, u32),
    origin: (u32, u32),
) -> Option<GridLayout> {
    if cols == 0 || rows == 0 || cell.w == 0 || cell.h == 0 {
        return None;
    }
    let right = u64::from(origin.0) + u64::from(cols) * u64::from(cell.w);
    let bottom = u64::from(origin.1) + u64::from(rows) * u64::from(cell.h);
    if right > u64::from(target.0) || bottom > u64::from(target.1) {
        return None;
    }
    Some(GridLayout {
        off_x: origin.0,
        off_y: origin.1,
    })
}

/// The per-cell textures for one grid size, and the bind group over them.
struct CellTextures {
    cols: u16,
    rows: u16,
    fg: wgpu::Texture,
    bg: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// The glyph atlas on the GPU, for one cell size.
struct AtlasTexture {
    cell: CellSize,
    view: wgpu::TextureView,
}

/// Draws cell buffers into render targets of one colour format.
pub struct Renderer {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    atlas: Option<AtlasTexture>,
    cells: Option<CellTextures>,
    /// The target format, for the UI pass built on the first UI draw.
    format: wgpu::TextureFormat,
    /// The UI pass: built when first asked to draw, so a renderer that never draws a UI layer
    /// (the settlement frame, `render_to_rgba`) pays for no pipeline and no 4 MiB atlas texture.
    ui: Option<UiPass>,
}

fn cell_texture(device: &wgpu::Device, cols: u16, rows: u16, label: &str) -> wgpu::Texture {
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

fn upload(queue: &wgpu::Queue, texture: &wgpu::Texture, cols: u16, rows: u16, bytes: &[u8]) {
    queue.write_texture(
        texture.as_image_copy(),
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(u32::from(cols) * 4),
            rows_per_image: Some(u32::from(rows)),
        },
        wgpu::Extent3d {
            width: u32::from(cols),
            height: u32::from(rows),
            depth_or_array_layers: 1,
        },
    );
}

/// Builds the built-in atlas for `cell` and uploads it. `None` when the atlas
/// has no glyphs (a zero or oversized cell) or is bigger than the device's
/// texture limit.
fn upload_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cell: CellSize,
) -> Option<AtlasTexture> {
    let atlas = GlyphAtlas::builtin(cell);
    let (width, height) = atlas.size();
    let limit = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > limit || height > limit {
        return None;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glyph atlas"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        atlas.pixels(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    Some(AtlasTexture {
        cell,
        view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
    })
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

impl Renderer {
    /// Builds the pipeline and the glyph atlas at [`DEFAULT_CELL_SIZE`] for
    /// targets of `format`. Use a non-sRGB format: the shader writes palette
    /// bytes straight through.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Renderer {
        let module = device.create_shader_module(wgpu::include_wgsl!("../shaders/glyph_grid.wgsl"));
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glyph grid bindings"),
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
            label: Some("glyph grid layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glyph grid"),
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
            label: Some("glyph grid params"),
            size: PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Renderer {
            pipeline,
            bind_group_layout,
            params,
            atlas: upload_atlas(device, queue, DEFAULT_CELL_SIZE),
            cells: None,
            format,
            ui: None,
        }
    }

    /// Clears `target` to the palette background: a frame whose world draws nothing (no world
    /// rows, a window too small for a cell) is still a whole opaque picture.
    pub fn clear(&self, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView) {
        let [r, g, b] = palette::BACKGROUND.map(|c| f64::from(c) / 255.0);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("clear"),
        });
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        queue.submit([encoder.finish()]);
    }

    /// Draws the UI layer over what `target` holds (call it after [`Renderer::draw`] or
    /// [`Renderer::draw_at`]; it keeps the world wherever a UI cell is clear). Returns the bytes
    /// of UI atlas uploaded.
    pub fn draw_ui(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer: &UiLayer<'_>,
        target: &wgpu::TextureView,
        target_size: (u32, u32),
    ) -> usize {
        let format = self.format;
        self.ui
            .get_or_insert_with(|| UiPass::new(device, format))
            .draw(device, queue, layer, target, target_size)
    }

    /// As [`Renderer::draw`], but with the grid's top-left cell at `origin` in the target
    /// instead of centred, which is how a docked layout is drawn: the world at the window's
    /// top-left and the UI layer over the rest. Draws nothing when the grid does not fit.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_at(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cells: &CellBuffer,
        cell: CellSize,
        origin: (u32, u32),
        target: &wgpu::TextureView,
        target_size: (u32, u32),
    ) {
        self.draw_placed(
            device,
            queue,
            cells,
            cell,
            Some(origin),
            target,
            target_size,
        );
    }

    /// Draws `cells` with cells of size `cell` into `target`, centred, with the
    /// palette background around it. Rebuilds the glyph atlas when `cell`
    /// changes. Returns without drawing when either target dimension is 0, when
    /// the grid is empty or larger than the target, when the cell has a zero
    /// side, or when the grid or the atlas exceeds the GPU's texture limit.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cells: &CellBuffer,
        cell: CellSize,
        target: &wgpu::TextureView,
        target_size: (u32, u32),
    ) {
        self.draw_placed(device, queue, cells, cell, None, target, target_size);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_placed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cells: &CellBuffer,
        cell: CellSize,
        origin: Option<(u32, u32)>,
        target: &wgpu::TextureView,
        target_size: (u32, u32),
    ) {
        let layout = match origin {
            None => grid_layout(cells.cols, cells.rows, cell, target_size),
            Some(origin) => placed_layout(cells.cols, cells.rows, cell, target_size, origin),
        };
        let Some(layout) = layout else {
            return;
        };
        if cells.cells.len() != usize::from(cells.cols) * usize::from(cells.rows) {
            return;
        }
        let limit = device.limits().max_texture_dimension_2d;
        if u32::from(cells.cols) > limit || u32::from(cells.rows) > limit {
            return;
        }
        if self.atlas.as_ref().map(|atlas| atlas.cell) != Some(cell) {
            self.atlas = upload_atlas(device, queue, cell);
            // The bind group names the old atlas.
            self.cells = None;
        }
        let Some(atlas) = self.atlas.as_ref() else {
            return;
        };
        if !self
            .cells
            .as_ref()
            .is_some_and(|c| c.cols == cells.cols && c.rows == cells.rows)
        {
            let fg = cell_texture(device, cells.cols, cells.rows, "cell glyph and foreground");
            let bg = cell_texture(device, cells.cols, cells.rows, "cell background");
            let fg_view = fg.create_view(&wgpu::TextureViewDescriptor::default());
            let bg_view = bg.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("glyph grid"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&fg_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&bg_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&atlas.view),
                    },
                ],
            });
            self.cells = Some(CellTextures {
                cols: cells.cols,
                rows: cells.rows,
                fg,
                bg,
                bind_group,
            });
        }
        let Some(textures) = self.cells.as_ref() else {
            return;
        };

        // The glyph index is two bytes: the low byte rides with the ink colour
        // and the high byte in the background's alpha.
        let mut fg_bytes = Vec::with_capacity(cells.cells.len() * 4);
        let mut bg_bytes = Vec::with_capacity(cells.cells.len() * 4);
        for c in &cells.cells {
            let [low, high] = c.glyph.to_le_bytes();
            fg_bytes.extend_from_slice(&[low, c.fg[0], c.fg[1], c.fg[2]]);
            bg_bytes.extend_from_slice(&[c.bg[0], c.bg[1], c.bg[2], high]);
        }
        upload(queue, &textures.fg, cells.cols, cells.rows, &fg_bytes);
        upload(queue, &textures.bg, cells.cols, cells.rows, &bg_bytes);

        let params = [
            u32::from(cells.cols),
            u32::from(cells.rows),
            cell.w,
            cell.h,
            ATLAS_COLUMNS,
            layout.off_x,
            layout.off_y,
            0,
        ];
        let mut params_bytes = Vec::with_capacity(PARAMS_SIZE as usize);
        for value in params {
            params_bytes.extend_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.params, 0, &params_bytes);

        let [r, g, b] = palette::BACKGROUND.map(|c| f64::from(c) / 255.0);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("glyph grid"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("glyph grid"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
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
    }
}

/// Renders `cells` offscreen on the default adapter and returns
/// `(width, height, rgba)` with `cols * cell.w` by `rows * cell.h` pixels.
/// Not available in the browser, where GPU readback cannot block.
#[cfg(not(target_arch = "wasm32"))]
pub fn render_to_rgba(
    cells: &CellBuffer,
    cell: CellSize,
) -> Result<(u32, u32, Vec<u8>), RenderError> {
    // The arguments are checked before the adapter is opened: a bad call is a bad call on a
    // machine with no GPU too, and must not read as "no adapter".
    frame_pixels(cells, cell)?;
    OffscreenRenderer::new()?.render(cells, cell)
}

/// The size in pixels of `cells` drawn at `cell`, or why it cannot be drawn.
#[cfg(not(target_arch = "wasm32"))]
fn frame_pixels(cells: &CellBuffer, cell: CellSize) -> Result<(u32, u32), RenderError> {
    if cells.cols == 0 || cells.rows == 0 || cell.w == 0 || cell.h == 0 {
        return Err(RenderError::EmptyGrid);
    }
    let pixels = |count: u16, side: u32| {
        u32::try_from(u64::from(count) * u64::from(side)).map_err(|_| RenderError::GridTooLarge)
    };
    Ok((pixels(cells.cols, cell.w)?, pixels(cells.rows, cell.h)?))
}

/// A device and a glyph renderer kept between frames, so a capture of many frames or a clip
/// draws every frame on one device through the same pass as [`render_to_rgba`], which is this
/// type used once. Not available in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub struct OffscreenRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
}

#[cfg(not(target_arch = "wasm32"))]
impl OffscreenRenderer {
    /// The format of every offscreen frame: not sRGB, the shader writes palette bytes straight.
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// Opens the default adapter and builds the glyph pass.
    pub fn new() -> Result<OffscreenRenderer, RenderError> {
        pollster::block_on(async {
            let instance = wgpu::Instance::default();
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .map_err(|e| RenderError::NoAdapter(e.to_string()))?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor::default())
                .await
                .map_err(|e| RenderError::Device(e.to_string()))?;
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let renderer = Renderer::new(&device, &queue, Self::FORMAT);
            if let Some(error) = scope.pop().await {
                return Err(RenderError::Validation(error.to_string()));
            }
            Ok(OffscreenRenderer {
                device,
                queue,
                renderer,
            })
        })
    }

    /// Whether a frame of `window` pixels can be drawn and read back on this device: not empty,
    /// each side within the texture limit, and the readback buffer (rows padded to 256 bytes)
    /// within the device's largest buffer. Checked with `u64` maths, so a caller can refuse a
    /// huge window before it builds a grid for it.
    pub fn check_window(&self, window: (u32, u32)) -> Result<(), RenderError> {
        let (width, height) = window;
        if width == 0 || height == 0 {
            return Err(RenderError::EmptyGrid);
        }
        let too_large = Err(RenderError::FrameTooLarge { width, height });
        let limits = self.device.limits();
        if width.max(height) > limits.max_texture_dimension_2d {
            return too_large;
        }
        let padded_row =
            (u64::from(width) * 4).next_multiple_of(u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));
        match padded_row.checked_mul(u64::from(height)) {
            Some(bytes) if bytes <= limits.max_buffer_size => Ok(()),
            _ => too_large,
        }
    }

    /// A window-sized frame of the docked layout: `cells` at `cell` with their top-left corner at
    /// the window's top-left, the palette background elsewhere, then `ui` (when there is one) over
    /// the top. Returns `(width, height, rgba)` with `window` pixels. A screenshot of the flat
    /// view with its UI is made this way.
    pub fn render_window(
        &mut self,
        cells: &CellBuffer,
        cell: CellSize,
        ui: Option<&UiLayer<'_>>,
        window: (u32, u32),
    ) -> Result<(u32, u32, Vec<u8>), RenderError> {
        let (width, height) = window;
        self.check_window(window)?;
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen window frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        // The whole frame is the palette background first, so a world that draws nothing (no
        // rows, no room for a cell) still leaves an opaque picture.
        self.renderer.clear(&self.device, &self.queue, &view);
        self.renderer.draw_at(
            &self.device,
            &self.queue,
            cells,
            cell,
            (0, 0),
            &view,
            (width, height),
        );
        if let Some(layer) = ui {
            self.renderer
                .draw_ui(&self.device, &self.queue, layer, &view, (width, height));
        }
        let rgba = read_texture_rgba(&self.device, &self.queue, &target, width, height)?;
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(RenderError::Validation(error.to_string()));
        }
        Ok((width, height, rgba))
    }

    /// Draws `cells` at `cell` and returns `(width, height, rgba)` with `cols * cell.w` by
    /// `rows * cell.h` pixels. Frames of different sizes may follow one another.
    pub fn render(
        &mut self,
        cells: &CellBuffer,
        cell: CellSize,
    ) -> Result<(u32, u32, Vec<u8>), RenderError> {
        let (width, height) = frame_pixels(cells, cell)?;

        let limit = self.device.limits().max_texture_dimension_2d;
        let (atlas_w, atlas_h) = GlyphAtlas::builtin(cell).size();
        if width.max(height).max(atlas_w).max(atlas_h) > limit || atlas_w == 0 {
            return Err(RenderError::GridTooLarge);
        }

        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        self.renderer.draw(
            &self.device,
            &self.queue,
            cells,
            cell,
            &view,
            (width, height),
        );
        let rgba = read_texture_rgba(&self.device, &self.queue, &target, width, height)?;

        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(RenderError::Validation(error.to_string()));
        }
        Ok((width, height, rgba))
    }
}

/// Copies an `Rgba8Unorm` texture of `width x height` texels to the CPU and
/// waits for it.
#[cfg(not(target_arch = "wasm32"))]
fn read_texture_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, RenderError> {
    // Rows in a texture-to-buffer copy must start on a 256-byte boundary.
    let unpadded = width * 4;
    let padded = unpadded.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("offscreen readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("offscreen readback"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);

    let slice = staging.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| RenderError::Readback(e.to_string()))?;
    receiver
        .recv()
        .map_err(|e| RenderError::Readback(e.to_string()))?
        .map_err(|e| RenderError::Readback(e.to_string()))?;

    let mut rgba = Vec::with_capacity((unpadded * height) as usize);
    {
        let mapped = slice
            .get_mapped_range()
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        for row in mapped.chunks(padded as usize).take(height as usize) {
            rgba.extend_from_slice(&row[..unpadded as usize]);
        }
    }
    staging.unmap();
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bad call is refused before the adapter is opened, so it fails the same way with no
    /// GPU at all.
    #[test]
    fn a_bad_call_is_refused_before_an_adapter_is_asked_for() {
        let cell = CellSize { w: 8, h: 16 };
        let bad = [
            (CellBuffer::new(0, 5), cell),
            (CellBuffer::new(5, 0), cell),
            (CellBuffer::new(5, 5), CellSize { w: 0, h: 16 }),
            (CellBuffer::new(5, 5), CellSize { w: 8, h: 0 }),
        ];
        for (cells, size) in &bad {
            assert!(
                matches!(render_to_rgba(cells, *size), Err(RenderError::EmptyGrid)),
                "{}x{} at {}x{}",
                cells.cols,
                cells.rows,
                size.w,
                size.h
            );
        }
        assert!(matches!(
            frame_pixels(
                &CellBuffer::new(u16::MAX, 2),
                CellSize { w: u32::MAX, h: 1 }
            ),
            Err(RenderError::GridTooLarge)
        ));
        assert_eq!(
            frame_pixels(&CellBuffer::new(80, 30), cell).ok(),
            Some((640, 480))
        );
    }

    use crate::cells::{Cell, palette};
    use crate::view::DEFAULT_CELL_SIZE;
    use crate::world_view::{compose_world_view, view_for};
    use rimedelve_game::{SCAFFOLD_LEVEL, parse_level, parse_script, replay};

    const SMALL: CellSize = CellSize { w: 6, h: 12 };
    const LARGE: CellSize = CellSize { w: 16, h: 32 };

    fn snapshot_cells() -> CellBuffer {
        let level = parse_level(SCAFFOLD_LEVEL).expect("scaffold parses");
        let (game, _) = replay(level, &parse_script("wwdw")).expect("replay");
        compose_world_view(&game, &view_for(&game, 80, 30))
    }

    fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    fn test_device() -> (wgpu::Device, wgpu::Queue) {
        let instance = wgpu::Instance::default();
        pollster::block_on(async {
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .expect("adapter");
            adapter
                .request_device(&wgpu::DeviceDescriptor::default())
                .await
                .expect("device")
        })
    }

    fn target_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// What every pixel of `cells` drawn at `cell` must be, from the CPU atlas.
    fn assert_matches_reference(cells: &CellBuffer, cell: CellSize, rgba: &[u8]) {
        let atlas = GlyphAtlas::builtin(cell);
        let width = u32::from(cells.cols) * cell.w;
        let height = u32::from(cells.rows) * cell.h;
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let mut mismatches = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let index = (y / cell.h) as usize * usize::from(cells.cols) + (x / cell.w) as usize;
                let c = cells.cells[index];
                let colour = if atlas.pixel(c.glyph, x % cell.w, y % cell.h) {
                    c.fg
                } else {
                    c.bg
                };
                let expected = [colour[0], colour[1], colour[2], 255];
                if pixel(rgba, width, x, y) != expected && mismatches.len() < 5 {
                    mismatches.push((x, y, pixel(rgba, width, x, y), expected));
                }
            }
        }
        assert!(
            mismatches.is_empty(),
            "{cell:?}: first mismatches (x, y, got, want): {mismatches:?}"
        );
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn offscreen_frame_has_ink_and_background() {
        let cells = snapshot_cells();
        let (w, h, rgba) = render_to_rgba(&cells, DEFAULT_CELL_SIZE).expect("offscreen render");
        assert_eq!((w, h), (640, 480));
        assert_eq!(rgba.len(), 640 * 480 * 4);

        // The centre of a blank cell is exactly the background colour.
        let [r, g, b] = palette::BACKGROUND;
        assert_eq!(
            pixel(&rgba, w, 4, 8),
            [r, g, b, 255],
            "cell (0, 0) is blank"
        );

        // Find the lit wall nearest the party and look for ink in its 8 x 16 box.
        let party = cells
            .cells
            .iter()
            .position(|c| c.glyph == u16::from(b'>'))
            .expect("party glyph is on screen");
        let (pc, pr) = (party % 80, party / 80);
        let nearest = cells
            .cells
            .iter()
            .enumerate()
            .filter(|(_, c)| c.glyph == u16::from(b'#'))
            .min_by_key(|(i, _)| (i % 80).abs_diff(pc) + (i / 80).abs_diff(pr))
            .map(|(i, _)| i)
            .expect("a wall is lit");
        let (col, row) = (
            u32::try_from(nearest % 80).expect("fits"),
            u32::try_from(nearest / 80).expect("fits"),
        );
        // A lit wall's ink is the light-scaled ink colour, so read it from the cell.
        let [ir, ig, ib] = cells.cells[nearest].fg;
        let ink_pixels = (0..DEFAULT_CELL_SIZE.h)
            .flat_map(|y| (0..DEFAULT_CELL_SIZE.w).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                pixel(
                    &rgba,
                    w,
                    col * DEFAULT_CELL_SIZE.w + x,
                    row * DEFAULT_CELL_SIZE.h + y,
                ) == [ir, ig, ib, 255]
            })
            .count();
        assert!(ink_pixels > 0, "wall cell ({col}, {row}) has no ink pixels");
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn offscreen_frame_matches_a_cpu_reference() {
        let cells = snapshot_cells();
        for cell in [DEFAULT_CELL_SIZE, SMALL] {
            let (w, h, rgba) = render_to_rgba(&cells, cell).expect("offscreen render");
            assert_eq!(
                (w, h),
                (80 * cell.w, 30 * cell.h),
                "cols * cell.w by rows * cell.h"
            );
            assert_matches_reference(&cells, cell, &rgba);
        }
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn glyph_past_the_atlas_draws_empty_without_a_validation_error() {
        let mut cells = CellBuffer::new(2, 1);
        for (col, glyph) in [(0, 0xffff), (1, 0x0100)] {
            cells.put(
                col,
                0,
                Cell {
                    glyph,
                    fg: palette::INK,
                    bg: palette::EMBER,
                },
            );
        }
        // render_to_rgba draws inside a validation error scope and returns the
        // error if the scope pops one.
        let (w, h, rgba) = render_to_rgba(&cells, DEFAULT_CELL_SIZE).expect("no validation error");
        let [r, g, b] = palette::EMBER;
        for y in 0..h {
            for x in 0..w {
                assert_eq!(pixel(&rgba, w, x, y), [r, g, b, 255], "({x}, {y})");
            }
        }
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn draw_rebuilds_the_atlas_when_the_cell_size_changes() {
        let (device, queue) = test_device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut renderer = Renderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        let mut cells = CellBuffer::new(20, 8);
        cells.put_str(1, 1, "Rimedelve #~E@", palette::ICE);
        for cell in [DEFAULT_CELL_SIZE, SMALL, LARGE, DEFAULT_CELL_SIZE] {
            let (width, height) = (20 * cell.w, 8 * cell.h);
            let target = target_texture(&device, width, height);
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            renderer.draw(&device, &queue, &cells, cell, &view, (width, height));
            let rgba = read_texture_rgba(&device, &queue, &target, width, height)
                .expect("read back the frame");
            assert_matches_reference(&cells, cell, &rgba);
        }
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "validation error: {error:?}");
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn a_target_too_small_for_one_cell_skips_the_frame() {
        let (device, queue) = test_device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = target_texture(&device, 10, 10);
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut renderer = Renderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        // One 16 x 32 cell does not fit in 10 x 10 pixels, nor do 7 x 4 of them in 100 x 100.
        renderer.draw(
            &device,
            &queue,
            &CellBuffer::new(1, 1),
            LARGE,
            &view,
            (10, 10),
        );
        renderer.draw(
            &device,
            &queue,
            &CellBuffer::new(7, 4),
            LARGE,
            &view,
            (100, 100),
        );
        // Back at a size that fits, the renderer still works.
        renderer.draw(
            &device,
            &queue,
            &CellBuffer::new(1, 1),
            SMALL,
            &view,
            (10, 10),
        );
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "validation error: {error:?}");
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn draw_skips_zero_sized_undersized_and_malformed_input() {
        let (device, queue) = test_device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = target_texture(&device, 100, 100);
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut renderer = Renderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);

        let cell = DEFAULT_CELL_SIZE;
        let big = snapshot_cells(); // 80 x 30 cells = 640 x 480 pixels
        renderer.draw(&device, &queue, &big, cell, &view, (0, 100));
        renderer.draw(&device, &queue, &big, cell, &view, (100, 0));
        renderer.draw(&device, &queue, &big, cell, &view, (0, 0));
        renderer.draw(&device, &queue, &big, cell, &view, (100, 100));
        renderer.draw(
            &device,
            &queue,
            &CellBuffer::new(0, 0),
            cell,
            &view,
            (640, 480),
        );
        let mut malformed = CellBuffer::new(4, 4);
        malformed.cells.truncate(3);
        renderer.draw(&device, &queue, &malformed, cell, &view, (100, 100));
        // A cell size with a zero or an absurd side draws nothing and breaks nothing.
        for bad in [
            CellSize { w: 0, h: 16 },
            CellSize { w: 8, h: 0 },
            CellSize {
                w: u32::MAX,
                h: u32::MAX,
            },
        ] {
            renderer.draw(
                &device,
                &queue,
                &CellBuffer::new(4, 4),
                bad,
                &view,
                (100, 100),
            );
        }

        // The renderer is still healthy: a small grid that fits draws fine.
        let small = CellBuffer::new(4, 4);
        renderer.draw(&device, &queue, &small, cell, &view, (100, 100));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "validation error: {error:?}");
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn empty_grids_are_an_error_not_a_crash() {
        let cell = DEFAULT_CELL_SIZE;
        assert_eq!(
            render_to_rgba(&CellBuffer::new(0, 5), cell).err(),
            Some(RenderError::EmptyGrid)
        );
        assert_eq!(
            render_to_rgba(&CellBuffer::new(5, 0), cell).err(),
            Some(RenderError::EmptyGrid)
        );
        assert_eq!(
            render_to_rgba(&CellBuffer::new(5, 5), CellSize { w: 0, h: 16 }).err(),
            Some(RenderError::EmptyGrid)
        );
    }

    #[test]
    fn grid_layout_centres_and_skips() {
        let cell = DEFAULT_CELL_SIZE;
        // Exactly one grid: no offset.
        assert_eq!(
            grid_layout(80, 30, cell, (640, 480)),
            Some(GridLayout { off_x: 0, off_y: 0 })
        );
        // Extra room is split evenly around the grid; there is no scaling.
        assert_eq!(
            grid_layout(80, 30, cell, (700, 500)),
            Some(GridLayout {
                off_x: 30,
                off_y: 10
            })
        );
        assert_eq!(
            grid_layout(80, 30, cell, (1280, 960)),
            Some(GridLayout {
                off_x: 320,
                off_y: 240
            })
        );
        assert_eq!(
            grid_layout(106, 40, SMALL, (640, 480)),
            Some(GridLayout { off_x: 2, off_y: 0 })
        );
        // Zero-sized targets, empty grids and grids that do not fit are skipped.
        assert_eq!(grid_layout(80, 30, cell, (0, 480)), None);
        assert_eq!(grid_layout(80, 30, cell, (640, 0)), None);
        assert_eq!(grid_layout(80, 30, cell, (0, 0)), None);
        assert_eq!(grid_layout(0, 30, cell, (640, 480)), None);
        assert_eq!(grid_layout(80, 0, cell, (640, 480)), None);
        assert_eq!(grid_layout(80, 30, cell, (639, 480)), None);
        assert_eq!(grid_layout(80, 30, cell, (640, 479)), None);
        assert_eq!(
            grid_layout(1, 1, LARGE, (10, 10)),
            None,
            "zoomed in past the target"
        );
        // A zero cell size is skipped too.
        assert_eq!(
            grid_layout(80, 30, CellSize { w: 0, h: 16 }, (640, 480)),
            None
        );
        assert_eq!(
            grid_layout(80, 30, CellSize { w: 8, h: 0 }, (640, 480)),
            None
        );
        // The largest grid and target must not overflow.
        assert!(grid_layout(u16::MAX, u16::MAX, cell, (u32::MAX, u32::MAX)).is_some());
        assert!(grid_layout(u16::MAX, u16::MAX, LARGE, (u32::MAX, u32::MAX)).is_some());
        assert_eq!(
            grid_layout(
                u16::MAX,
                u16::MAX,
                CellSize {
                    w: u32::MAX,
                    h: u32::MAX
                },
                (u32::MAX, u32::MAX)
            ),
            None
        );
    }
}
