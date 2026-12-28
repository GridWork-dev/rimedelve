//! The globals block every scene pass reads: 32 `vec4` slots at `@group(0) @binding(0)`. The
//! slot numbers are the `U_*` constants at the top of the scene shaders (their prelude); a test
//! compares the two lists.

use super::tier::Tier;
use crate::cells::palette;
use crate::scene::camera::{CELL_WIDTH_M, DEPTH_RANGE, GridCamera, MARGIN, cell_height_m};
use crate::scene::math::{Mat4, V3, norm};
use crate::world_view::{LIGHT_SCALE, REMEMBERED};

/// Slots in the block.
pub const SLOTS: usize = 28;
/// Bytes in the block.
pub const BYTES: u64 = (SLOTS * 16) as u64;

/// World to clip, 4 slots.
pub const U_VP: usize = 0;
/// Clip to world, 4 slots.
pub const U_INVVP: usize = 4;
/// Unit vector towards the moon.
pub const U_MOON_DIR: usize = 8;
/// Moon radiance.
pub const U_MOON_COL: usize = 9;
/// Sky ambient radiance.
pub const U_AMBIENT: usize = 10;
/// G-buffer size in samples, samples per cell.
pub const U_GB: usize = 11;
/// Camera right and metres per sample along it.
pub const U_CAM_R: usize = 12;
/// Up the screen and metres per sample along it.
pub const U_CAM_U: usize = 13;
/// Forward and the full depth range.
pub const U_CAM_F: usize = 14;
/// Absolute lattice cell of grid column 0, row 0.
pub const U_LATTICE: usize = 15;
/// Level size in tiles.
pub const U_LEVEL: usize = 16;
/// Text strength.
pub const U_TEXT: usize = 17;
/// Cell size and grid shift in pixels.
pub const U_DEV: usize = 18;
/// The remembered layer's ink.
pub const U_REMEMBERED: usize = 19;
/// The palette background.
pub const U_BACKGROUND: usize = 20;
/// The palette ink.
pub const U_INK: usize = 21;
/// Light level scales, 2 slots.
pub const U_LIGHT_SCALE: usize = 22;
/// The quarter turn, 4 slots: the axes of the two resting orientations on either side of the
/// camera's yaw, then (turning, blend, lit as fixed, world keys), then (smooth the level, lattice
/// phase x, lattice phase y, unused). The phase is the pivot-pinned lattice's offset in cells.
pub const U_TURN: usize = 24;

/// The direction towards the moon. No shader reads the moon and sky slots of this block: the
/// lighting pass takes the moon and the sky from the frame's light list (`LightFeed`).
pub fn moon_dir() -> V3 {
    norm([-0.35, 0.8, -0.45])
}

/// The moon's radiance (see [`moon_dir`]).
pub const MOON_COLOUR: V3 = [0.62, 0.70, 0.95];
/// The sky's ambient radiance (see [`moon_dir`]).
pub const AMBIENT: V3 = [0.17, 0.20, 0.29];
/// The default text strength.
pub const TEXT_STRENGTH: f32 = 0.6;

/// The block's contents.
#[derive(Debug, Clone, PartialEq)]
pub struct Globals {
    /// The slots.
    pub v: [[f32; 4]; SLOTS],
}

impl Default for Globals {
    fn default() -> Globals {
        Globals {
            v: [[0.0; 4]; SLOTS],
        }
    }
}

fn rgb(c: [u8; 3]) -> [f32; 4] {
    let f = |b: u8| f32::from(b) / 255.0;
    [f(c[0]), f(c[1]), f(c[2]), 0.0]
}

impl Globals {
    /// Sets a slot; a slot past the block is ignored.
    pub fn set(&mut self, slot: usize, value: [f32; 4]) {
        if let Some(s) = self.v.get_mut(slot) {
            *s = value;
        }
    }

    /// Sets four slots from a column-major matrix.
    pub fn set_mat(&mut self, slot: usize, m: &Mat4) {
        for c in 0..4 {
            self.set(
                slot + c,
                [m[c * 4], m[c * 4 + 1], m[c * 4 + 2], m[c * 4 + 3]],
            );
        }
    }

    /// Sets the turn's slots for a camera and a policy.
    pub fn set_turn(&mut self, camera: &GridCamera) {
        let slots = super::cell_turn::turn_slots(camera);
        for (i, slot) in slots.into_iter().enumerate() {
            self.v[U_TURN + i] = slot;
        }
    }

    /// The block as bytes.
    pub fn bytes(&self) -> Vec<u8> {
        self.v
            .iter()
            .flat_map(|s| s.iter().flat_map(|f| f.to_le_bytes()))
            .collect()
    }

    /// The block for one frame.
    pub fn for_frame(
        camera: &GridCamera,
        tier: &Tier,
        level: (u16, u16),
        text_strength: f32,
    ) -> Globals {
        let mut g = Globals::default();
        let (gw, gh) = camera.grid_cells();
        let (ssx, ssy) = tier.samples;
        let [r, u, f] = camera.basis(); // right, up the screen, forward: they turn with the camera
        g.set_mat(U_VP, &camera.view_proj());
        g.set_mat(U_INVVP, &camera.inverse_view_proj());
        let m = moon_dir();
        g.set(U_MOON_DIR, [m[0], m[1], m[2], 0.0]);
        g.set(
            U_MOON_COL,
            [MOON_COLOUR[0], MOON_COLOUR[1], MOON_COLOUR[2], 0.0],
        );
        g.set(U_AMBIENT, [AMBIENT[0], AMBIENT[1], AMBIENT[2], 0.0]);
        g.set(
            U_GB,
            [(gw * ssx) as f32, (gh * ssy) as f32, ssx as f32, ssy as f32],
        );
        g.set(U_CAM_R, [r[0], r[1], r[2], CELL_WIDTH_M / ssx as f32]);
        g.set(
            U_CAM_U,
            [u[0], u[1], u[2], cell_height_m(camera.cell) / ssy as f32],
        );
        g.set(U_CAM_F, [f[0], f[1], f[2], 2.0 * DEPTH_RANGE]);
        g.set(
            U_LATTICE,
            [
                (camera.x0 - MARGIN as i32) as f32,
                (camera.y0 + MARGIN as i32) as f32,
                0.0,
                0.0,
            ],
        );
        g.set(U_LEVEL, [f32::from(level.0), f32::from(level.1), 0.0, 0.0]);
        g.set(U_TEXT, [text_strength, 0.0, 0.0, 0.0]);
        g.set(
            U_DEV,
            [
                camera.cell.w as f32,
                camera.cell.h as f32,
                camera.residual.0 as f32,
                camera.residual.1 as f32,
            ],
        );
        g.set(U_REMEMBERED, rgb(REMEMBERED));
        g.set(U_BACKGROUND, rgb(palette::BACKGROUND));
        g.set(U_INK, rgb(palette::INK));
        let mut scale = [0.0_f32; 8];
        for (s, l) in scale.iter_mut().zip(LIGHT_SCALE.iter()) {
            *s = f32::from(*l) / 255.0;
        }
        scale[7] = 1.0;
        g.set(U_LIGHT_SCALE, [scale[0], scale[1], scale[2], scale[3]]);
        g.set(U_LIGHT_SCALE + 1, [scale[4], scale[5], scale[6], scale[7]]);
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::CellSize;

    /// The slot constants of the shader prelude, read from the WGSL text so the two lists
    /// cannot drift apart.
    fn prelude_slots(source: &str) -> Vec<(String, usize)> {
        source
            .lines()
            .filter_map(|l| {
                let rest = l.strip_prefix("const U_")?;
                let (name, tail) = rest.split_once(':')?;
                let value = tail.split('=').nth(1)?.trim().split('u').next()?.trim();
                Some((format!("U_{name}"), value.parse().ok()?))
            })
            .collect()
    }

    #[test]
    fn the_rust_slots_are_the_shader_slots() {
        let source = include_str!("../../shaders/scene/decide.wgsl");
        let slots = prelude_slots(source);
        let want = [
            ("U_VP", U_VP),
            ("U_INVVP", U_INVVP),
            ("U_MOON_DIR", U_MOON_DIR),
            ("U_MOON_COL", U_MOON_COL),
            ("U_AMBIENT", U_AMBIENT),
            ("U_GB", U_GB),
            ("U_CAM_R", U_CAM_R),
            ("U_CAM_U", U_CAM_U),
            ("U_CAM_F", U_CAM_F),
            ("U_LATTICE", U_LATTICE),
            ("U_LEVEL", U_LEVEL),
            ("U_TEXT", U_TEXT),
            ("U_DEV", U_DEV),
            ("U_REMEMBERED", U_REMEMBERED),
            ("U_BACKGROUND", U_BACKGROUND),
            ("U_INK", U_INK),
            ("U_LIGHT_SCALE", U_LIGHT_SCALE),
            ("U_TURN", U_TURN),
        ];
        assert_eq!(slots.len(), want.len(), "{slots:?}");
        for (name, slot) in want {
            assert!(
                slots.iter().any(|(n, s)| n == name && *s == slot),
                "{name} should be slot {slot}: {slots:?}"
            );
        }
    }

    #[test]
    fn the_block_is_448_bytes_and_carries_the_camera() {
        let cam = GridCamera::centred_on(CellSize { w: 8, h: 16 }, 40, 20, [10.5, 0.0, -6.5]);
        let g = Globals::for_frame(&cam, &crate::passes::tier::FULL, (40, 12), 0.5);
        assert_eq!(g.bytes().len() as u64, BYTES);
        assert_eq!(BYTES, 448);
        let (gw, gh) = cam.grid_cells();
        assert_eq!(g.v[U_GB], [(gw * 6) as f32, (gh * 12) as f32, 6.0, 12.0]);
        assert_eq!(g.v[U_DEV][..2], [8.0, 16.0]);
        assert_eq!(g.v[U_LEVEL][..2], [40.0, 12.0]);
        // the light scale is the CPU view's table over 255, then full at level 7
        assert_eq!(g.v[U_LIGHT_SCALE][1], 72.0 / 255.0);
        assert_eq!(g.v[U_LIGHT_SCALE + 1][2], 1.0);
        assert_eq!(g.v[U_LIGHT_SCALE + 1][3], 1.0);
    }

    #[test]
    fn a_slot_past_the_block_is_ignored() {
        let mut g = Globals::default();
        g.set(SLOTS, [1.0; 4]);
        assert_eq!(g, Globals::default());
    }
}
