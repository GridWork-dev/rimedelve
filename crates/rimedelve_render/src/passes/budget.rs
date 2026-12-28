//! The WebGPU limits every pass must fit: at most 32 colour attachment bytes per sample on the
//! spec's render-target cost table, at most 4 colour attachments, 4 bind groups, 16 sampled
//! textures and 16 samplers per stage. The numbers are counted from the pass definitions the
//! pipelines are built from.

use super::binds::{PASSES, PassDef};

/// The WebGPU default `maxColorAttachmentBytesPerSample`.
pub const BYTES_PER_SAMPLE: u32 = 32;
/// The strictest colour attachment count (compatibility mode).
pub const COLOR_ATTACHMENTS: usize = 4;
/// The default `maxBindGroups`.
pub const BIND_GROUPS: usize = 4;
/// The default `maxSampledTexturesPerShaderStage`.
pub const SAMPLED_TEXTURES: usize = 16;
/// The default `maxSamplersPerShaderStage`.
pub const SAMPLERS: usize = 16;

/// The WebGPU spec's "calculating color attachment bytes per sample": for each target in order,
/// round the running total up to a multiple of the format's component alignment, then add its pixel
/// byte cost. `None` if a format is not a colour target in the table. The cost and alignment come
/// from wgpu's copy of the table.
pub fn attachment_bytes(targets: &[wgpu::TextureFormat]) -> Option<u32> {
    let mut total = 0_u32;
    for format in targets {
        let cost = format.target_pixel_byte_cost()?;
        let align = format.target_component_alignment()?.max(1);
        total = total.div_ceil(align) * align + cost;
    }
    Some(total)
}

/// What one pass uses of each limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    /// The pass.
    pub name: &'static str,
    /// Colour attachment bytes per sample.
    pub bytes: u32,
    /// Colour attachments.
    pub attachments: usize,
    /// Bind groups.
    pub bind_groups: usize,
    /// Sampled textures.
    pub textures: usize,
    /// Samplers: always 0, because every pass reads its textures with `textureLoad`.
    pub samplers: usize,
}

/// The use of `pass`. A format that is not a colour target counts as over the limit.
pub fn usage(pass: &PassDef) -> Use {
    Use {
        name: pass.name,
        bytes: attachment_bytes(pass.targets).unwrap_or(u32::MAX),
        attachments: pass.targets.len(),
        bind_groups: pass.groups.len(),
        textures: pass
            .groups
            .iter()
            .flat_map(|g| g.iter())
            .filter(|b| b.is_texture())
            .count(),
        samplers: 0,
    }
}

/// The first limit a pass breaks, in words.
pub fn violation(u: &Use) -> Option<String> {
    let over = |what: &str, got: usize, max: usize| {
        (got > max).then(|| format!("{}: {what} {got} is over {max}", u.name))
    };
    if u.bytes > BYTES_PER_SAMPLE {
        return Some(format!(
            "{}: {} colour attachment bytes per sample is over {BYTES_PER_SAMPLE}",
            u.name, u.bytes
        ));
    }
    over("colour attachments", u.attachments, COLOR_ATTACHMENTS)
        .or_else(|| over("bind groups", u.bind_groups, BIND_GROUPS))
        .or_else(|| over("sampled textures", u.textures, SAMPLED_TEXTURES))
        .or_else(|| over("samplers", u.samplers, SAMPLERS))
}

/// The use of every pass in [`PASSES`], in encode order.
pub fn table() -> Vec<Use> {
    PASSES.iter().map(usage).collect()
}

/// A printable table, one line a pass.
pub fn report() -> String {
    let mut out = String::new();
    for u in table() {
        out.push_str(&format!(
            "{:<8} {:>2} bytes/sample  {} attachments  {} bind groups  {:>2} textures  {} samplers\n",
            u.name, u.bytes, u.attachments, u.bind_groups, u.textures, u.samplers
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::TextureFormat as F;

    #[test]
    fn the_limits_are_wgpus_defaults() {
        let d = wgpu::Limits::default();
        assert_eq!(BYTES_PER_SAMPLE, d.max_color_attachment_bytes_per_sample);
        assert_eq!(BIND_GROUPS as u32, d.max_bind_groups);
        assert_eq!(
            SAMPLED_TEXTURES as u32,
            d.max_sampled_textures_per_shader_stage
        );
        assert_eq!(SAMPLERS as u32, d.max_samplers_per_shader_stage);
        assert_eq!(
            COLOR_ATTACHMENTS as u32,
            wgpu::Limits::downlevel_defaults().max_color_attachments
        );
    }

    #[test]
    fn every_pass_fits_every_limit() {
        for u in table() {
            assert_eq!(violation(&u), None, "{u:?}");
        }
    }

    #[test]
    fn the_byte_cost_of_every_pass_is_the_expected_number() {
        let bytes: Vec<(&str, u32)> = table().iter().map(|u| (u.name, u.bytes)).collect();
        assert_eq!(
            bytes,
            vec![
                ("moon", 0),     // depth only
                ("cube", 2),     // an R16Float distance
                ("gbuffer", 20), // 16 plus the exact view distance, an R32Float
                ("light", 8),
                // two Rgba16Float (8 each) and an Rgba32Float (16): exactly the limit
                ("gather", 32),
                ("smooth", 16), // two Rgba16Float
                ("decide", 8),  // two Rgba8Uint, which cost 4 each, not 8
                ("clarity", 2), // one R16Float
                ("final", 8),
                ("ui", 8),
            ]
        );
    }

    #[test]
    fn the_checker_fails_a_pass_over_the_limit() {
        let over = Use {
            name: "over",
            bytes: attachment_bytes(&[F::Rgba32Float, F::Rgba32Float, F::R8Unorm]).unwrap_or(0),
            attachments: 3,
            bind_groups: 1,
            textures: 1,
            samplers: 0,
        };
        assert_eq!(over.bytes, 33);
        assert!(violation(&over).is_some_and(|v| v.contains("over 32")));
        let wide = Use {
            attachments: 5,
            bytes: 5,
            ..over.clone()
        };
        assert!(violation(&wide).is_some_and(|v| v.contains("colour attachments")));
        let groups = Use {
            bind_groups: 5,
            bytes: 8,
            ..over
        };
        assert!(violation(&groups).is_some_and(|v| v.contains("bind groups")));
    }

    #[test]
    fn a_depth_format_is_not_a_colour_target() {
        assert_eq!(attachment_bytes(&[F::Depth32Float]), None);
        assert_eq!(attachment_bytes(&[]), Some(0));
    }

    #[test]
    fn the_gather_and_lighting_stages_fit_the_default_binding_limits() {
        for name in ["light", "gather", "moon", "cube"] {
            let u = table().into_iter().find(|u| u.name == name).expect("pass");
            assert!(
                u.bind_groups <= 4 && u.textures <= 16 && u.samplers <= 16,
                "{u:?}"
            );
        }
    }
}
