//! The GPU context: an adapter, a device made with the WebGPU default limits, and a report of what the adapter really offers.
//!
//! The default limits are the ones a browser grants unless asked for more, so a pass over 32
//! attachment bytes, 4 bind groups or 16 sampled textures fails here, on any machine, instead of in
//! a browser.

use super::budget;
use super::recovery::LossWatch;

/// The device, its queue, and what was found.
pub struct GpuContext {
    /// The device with the default limits.
    pub device: wgpu::Device,
    /// Its queue.
    pub queue: wgpu::Queue,
    /// The adapter's identity.
    pub info: wgpu::AdapterInfo,
    /// What the adapter offers and the device got.
    pub report: LimitsReport,
    /// Set by the device's lost callback: a surface reads it before it draws.
    pub lost: LossWatch,
}

/// A failure to get a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextError(pub String);

impl std::fmt::Display for ContextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no GPU device: {}", self.0)
    }
}

impl std::error::Error for ContextError {}

/// What the adapter offers and what the device was given: limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitsReport {
    /// Adapter name.
    pub name: String,
    /// Backend (`Metal`, `Vulkan`, `BrowserWebGpu`, ...).
    pub backend: String,
    /// Adapter kind.
    pub device_type: String,
    /// The adapter's own `max_color_attachment_bytes_per_sample`.
    pub adapter_attachment_bytes: u32,
    /// The device's (the WebGPU default, 32).
    pub device_attachment_bytes: u32,
    /// The adapter's `max_color_attachments`.
    pub adapter_attachments: u32,
    /// The device's `max_color_attachments`.
    pub device_attachments: u32,
    /// The device's `max_bind_groups`.
    pub bind_groups: u32,
    /// The device's `max_sampled_textures_per_shader_stage`.
    pub sampled_textures: u32,
    /// The device's `max_samplers_per_shader_stage`.
    pub samplers: u32,
    /// The device's `max_texture_dimension_2d`.
    pub texture_2d: u32,
}

impl LimitsReport {
    /// The lines the report prints, one fact each.
    pub fn lines(&self) -> Vec<String> {
        vec![
            format!(
                "adapter {} ({}, {})",
                self.name, self.backend, self.device_type
            ),
            format!(
                "max_color_attachment_bytes_per_sample adapter {} device {} (budget {})",
                self.adapter_attachment_bytes,
                self.device_attachment_bytes,
                budget::BYTES_PER_SAMPLE
            ),
            format!(
                "max_color_attachments adapter {} device {}",
                self.adapter_attachments, self.device_attachments
            ),
            format!(
                "device limits: bind groups {}, sampled textures {}, samplers {}, texture 2d {}",
                self.bind_groups, self.sampled_textures, self.samplers, self.texture_2d
            ),
        ]
    }
}

fn report_of(adapter: &wgpu::Adapter, device: &wgpu::Device) -> LimitsReport {
    let info = adapter.get_info();
    let (a, d) = (adapter.limits(), device.limits());
    LimitsReport {
        name: info.name.clone(),
        backend: format!("{:?}", info.backend),
        device_type: format!("{:?}", info.device_type),
        adapter_attachment_bytes: a.max_color_attachment_bytes_per_sample,
        device_attachment_bytes: d.max_color_attachment_bytes_per_sample,
        adapter_attachments: a.max_color_attachments,
        device_attachments: d.max_color_attachments,
        bind_groups: d.max_bind_groups,
        sampled_textures: d.max_sampled_textures_per_shader_stage,
        samplers: d.max_samplers_per_shader_stage,
        texture_2d: d.max_texture_dimension_2d,
    }
}

impl GpuContext {
    /// Requests the default adapter and a device.
    pub async fn new() -> Result<GpuContext, ContextError> {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .map_err(|e| ContextError(e.to_string()))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("rimedelve scene"),
                ..Default::default()
            })
            .await
            .map_err(|e| ContextError(e.to_string()))?;
        let report = report_of(&adapter, &device);
        let lost = LossWatch::new();
        lost.arm(&device);
        Ok(GpuContext {
            info: adapter.get_info(),
            device,
            queue,
            report,
            lost,
        })
    }

    /// [`GpuContext::new`], blocking. Not available in the browser.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_blocking() -> Result<GpuContext, ContextError> {
        pollster::block_on(GpuContext::new())
    }
}
