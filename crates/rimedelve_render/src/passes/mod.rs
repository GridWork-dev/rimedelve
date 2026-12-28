//! The GPU passes of the 3D scene renderer: one file per concern, each pass's WGSL in
//! `shaders/scene/`.
//!
//! A frame goes from a snapshot of the game through the shadow maps, the G-buffer and the lighting
//! (all three leave out what the player has not seen), the cell stage (gather, smooth, decide and,
//! on the full tier, clarity) and the final draw to the UI pass, which draws the panel rows.

pub mod binds;
pub mod budget;
pub mod cell;
pub mod cell_turn;
pub mod ctx;
pub mod lighting;
#[cfg(not(target_arch = "wasm32"))]
pub mod offscreen;
#[cfg(not(target_arch = "wasm32"))]
pub mod readback;
pub mod recovery;
pub mod resources;
pub mod scene_renderer;
pub mod scene_view;
pub mod shadow;
pub mod tier;
pub mod tier_select;
pub mod uniforms;
pub mod watchdog;

pub use ctx::{GpuContext, LimitsReport};
#[cfg(not(target_arch = "wasm32"))]
pub use offscreen::{RecoverStep, SceneSession};
pub use scene_renderer::{FrameStats, SceneError, SceneFrame, SceneRenderer};
pub use scene_view::SceneView;
pub use tier::Tier;

#[cfg(test)]
mod tests {
    /// The shader sources of the five main scene passes, by file name.
    const SHADERS: [(&str, &str); 5] = [
        ("gbuffer", include_str!("../../shaders/scene/gbuffer.wgsl")),
        ("light", include_str!("../../shaders/scene/light.wgsl")),
        ("gather", include_str!("../../shaders/scene/gather.wgsl")),
        ("decide", include_str!("../../shaders/scene/decide.wgsl")),
        (
            "final_draw",
            include_str!("../../shaders/scene/final_draw.wgsl"),
        ),
    ];

    fn prelude(source: &str) -> &str {
        let start = source
            .find("// ---- scene prelude")
            .expect("a prelude marker");
        let end = source
            .find("// ---- end of prelude ----")
            .expect("an end marker");
        &source[start..end]
    }

    #[test]
    fn every_pass_file_carries_the_same_prelude() {
        let first = prelude(SHADERS[0].1);
        for (name, source) in SHADERS {
            assert_eq!(
                prelude(source),
                first,
                "{name}.wgsl has a different prelude"
            );
        }
    }

    #[test]
    fn the_scene_shaders_write_flat_integer_outputs() {
        // integers cannot be interpolated, so every integer output says `flat`
        for (name, source) in SHADERS {
            for line in source.lines() {
                if line.contains("@location") && line.contains("vec4<u32>") {
                    assert!(line.contains("@interpolate(flat)"), "{name}: {line}");
                }
            }
        }
    }
}
