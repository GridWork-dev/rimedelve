//! The orthographic camera over the world-locked glyph lattice.
//!
//! World axes: `x` east, `y` up, `z` north (up the screen). A sim tile `(tx, ty)` covers
//! `x` in `[tx, tx + 1)` and `z` in `(-ty - 1, -ty]`, because the sim's `y` grows south.
//!
//! The camera looks down at a fixed pitch. The formulas here are for a camera that looks north;
//! [`super::turn`] has the other three resting orientations and the turns between them. The screen
//! is cut into lattice cells that are anchored to the world: a world point's screen coordinates
//! are `sx = x / CELL_WIDTH_M` and `sy = (y cos pitch + z sin pitch) / cell_height_m`, and its cell
//! is `(floor sx, floor sy)`, `sy` growing up the screen. The camera shows a window of whole
//! lattice cells, so a pan is a whole-cell move of the window and the same surface point keeps the
//! same absolute cell. The cell is 1/16 m (6.25 cm) wide, a power of two, so a pan never moves a
//! kit edge relative to a sample.

use super::math::{Mat4, V3, dot, ortho_basis, ortho_basis_inverse};
use super::turn::{Yaw, basis_of};
use crate::view::CellSize;

/// The camera's pitch, in degrees below the horizon.
pub const PITCH_DEG: f32 = 50.0;
/// A cell's width in metres at every zoom (1/16: sixteen cells to the metre).
pub const CELL_WIDTH_M: f32 = 1.0 / 16.0;
/// Half of the orthographic depth range, in metres: depth is `(f.p + R) / 2R`, with the camera's
/// origin in the screen plane (see `GridCamera::parts`). 256 holds a level 390 tiles deep.
pub const DEPTH_RANGE: f32 = 256.0;
/// Cells of margin on every side of the shown grid, so a sub-cell shift never shows an edge.
pub const MARGIN: u32 = 1;

/// The farthest a window's origin may be from the lattice's origin, in cells (about a million: far
/// beyond any level, and small enough that a sample's lattice index is still a whole number that
/// `f32` holds exactly).
pub const MAX_LATTICE: u32 = 1 << 20;

/// The pitch in radians.
pub fn pitch() -> f32 {
    PITCH_DEG.to_radians()
}

/// A cell's height on the screen in metres, from its aspect.
pub fn cell_height_m(cell: CellSize) -> f32 {
    CELL_WIDTH_M * cell.h as f32 / cell.w.max(1) as f32
}

/// The camera basis at `Deg0`: right, up the screen, forward (into the screen and down). A
/// camera at another yaw has its own ([`GridCamera::basis`], [`basis_of`]).
pub fn basis() -> [V3; 3] {
    let p = pitch();
    [
        [1.0, 0.0, 0.0],
        [0.0, p.cos(), p.sin()],
        [0.0, -p.sin(), p.cos()],
    ]
}

/// A window of the lattice: `cols x rows` cells whose top-left cell is `(x0, y0)` in absolute
/// lattice coordinates (`y0` is the top row's `floor(sy)`; rows below have smaller `y`), plus
/// the sub-cell shift the final draw applies, in device pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridCamera {
    /// Cell size in device pixels (the zoom).
    pub cell: CellSize,
    /// World grid columns (not counting the margin).
    pub cols: u16,
    /// World grid rows (not counting the margin or the panel).
    pub rows: u16,
    /// Absolute lattice `x` of the left column.
    pub x0: i32,
    /// Absolute lattice `y` of the top row.
    pub y0: i32,
    /// How far the grid is drawn left and up of its cell-aligned place, in device pixels, less
    /// than a cell: the camera's position inside its first cell. With a residual of `(3, 5)`
    /// every glyph is drawn 3 pixels further left and 5 further up than with `(0, 0)`. The
    /// final draw reads it that way (`gp = frag + cell + residual`), and a GPU test checks it.
    pub residual: (u32, u32),
    /// The camera's yaw. A resting orientation (a multiple of [`super::turn::QUARTER`]) has an
    /// exact basis; between two the camera is turning and the lattice is not world-locked.
    pub yaw: Yaw,
    /// How far the lattice is shifted from the world-locked one, right and up the screen, in
    /// 1/65536 of a cell, `0` to `65535`. Zero at rest: the lattice is anchored to the world. A
    /// turning camera pins the lattice to its pivot instead, so the cells near the pivot keep the
    /// content they had when the camera turned a little (a lattice anchored to the world's origin
    /// would slide across the pivot by cells a frame and change every glyph).
    pub phase: (u16, u16),
}

impl GridCamera {
    /// The camera whose window is centred on the world point `focus`, snapped to a cell.
    pub fn centred_on(cell: CellSize, cols: u16, rows: u16, focus: V3) -> GridCamera {
        let (fx, fy) = screen_of(focus, cell);
        let cx = fx.floor() as i32;
        let cy = fy.floor() as i32;
        GridCamera {
            cell,
            cols,
            rows,
            x0: cx - i32::from(cols / 2),
            y0: cy + i32::from(rows / 2),
            residual: (0, 0),
            yaw: Yaw::default(),
            phase: (0, 0),
        }
    }

    /// The lattice's shift in cells, right and up the screen (see [`GridCamera::phase`]).
    pub fn phase_cells(&self) -> (f32, f32) {
        (
            f32::from(self.phase.0) / 65536.0,
            f32::from(self.phase.1) / 65536.0,
        )
    }

    /// This camera's basis: right, up the screen, forward. Bit for bit [`basis`] at `Deg0`.
    pub fn basis(&self) -> [V3; 3] {
        basis_of(self.yaw)
    }

    /// The screen coordinates, in cells, of a world point through this camera's basis.
    pub fn screen_of(&self, p: V3) -> (f32, f32) {
        screen_of_basis(&self.basis(), p, self.cell)
    }

    /// Whether the camera is between two resting orientations.
    pub fn turning(&self) -> bool {
        !self.yaw.is_rest()
    }

    /// The same camera moved by whole cells: `dx` right, `dy` up the screen (saturating at the
    /// ends of `i32`, which [`GridCamera::in_range`] refuses).
    pub fn panned(&self, dx: i32, dy: i32) -> GridCamera {
        GridCamera {
            x0: self.x0.saturating_add(dx),
            y0: self.y0.saturating_add(dy),
            ..*self
        }
    }

    /// Whether the window's origin is one the passes can draw: within [`MAX_LATTICE`] cells of the
    /// lattice's origin either way. Far beyond it `f32` could no longer hold a sample's lattice
    /// index exactly, and at the ends of `i32` the margin arithmetic would overflow; the renderer
    /// refuses such a camera.
    pub fn in_range(&self) -> bool {
        self.x0.unsigned_abs() <= MAX_LATTICE && self.y0.unsigned_abs() <= MAX_LATTICE
    }

    /// Cells in the G-buffer and the cell textures, margin included.
    pub fn grid_cells(&self) -> (u32, u32) {
        (
            u32::from(self.cols) + 2 * MARGIN,
            u32::from(self.rows) + 2 * MARGIN,
        )
    }

    /// The matrix and its origin and scales: the window with its margin fills clip space.
    ///
    /// The origin lies in the screen plane (no component along the view direction), so a surface's
    /// depth is `(f.p + R) / 2R` whatever the camera does: a pan moves the clip `x` and `y` of
    /// every vertex by exact multiples of a power of two and leaves `z` bit for bit as it was. The
    /// lighting pass rebuilds a sample's world position from its absolute lattice index and this
    /// depth, so a lit colour that depends on position is the same in every pan.
    fn parts(&self) -> (V3, [f32; 3]) {
        let (gw, gh) = self.grid_cells();
        let ch = cell_height_m(self.cell);
        // Window centre in lattice units, margin included.
        let (phx, phy) = self.phase_cells(); // 0 at rest
        let sx_c = self.x0 as f32 + f32::from(self.cols) / 2.0 + phx;
        // Rows run from y0 + 1 (top margin) down to y0 - rows (bottom margin).
        let sy_c = self.y0 as f32 - f32::from(self.rows) / 2.0 + 1.0 + phy;
        // The origin is `right * ox + up * oy` in the camera's own basis (at `Deg0` that is
        // `(ox, oy cos p, oy sin p)`).
        let [r, u, _] = self.basis();
        let (ox, oy) = (sx_c * CELL_WIDTH_M, sy_c * ch);
        let o = [
            r[0] * ox + u[0] * oy,
            r[1] * ox + u[1] * oy,
            r[2] * ox + u[2] * oy,
        ];
        let scales = [
            2.0 / (gw as f32 * CELL_WIDTH_M),
            2.0 / (gh as f32 * ch),
            1.0 / (2.0 * DEPTH_RANGE),
        ];
        (o, scales)
    }

    /// World to clip.
    pub fn view_proj(&self) -> Mat4 {
        let (o, s) = self.parts();
        let mut m = ortho_basis(self.basis(), o, s, DEPTH_RANGE);
        // `f.o` is zero by construction; say so exactly instead of letting `dot` round it.
        m[14] = DEPTH_RANGE * s[2];
        m
    }

    /// Clip to world.
    pub fn inverse_view_proj(&self) -> Mat4 {
        let (o, s) = self.parts();
        ortho_basis_inverse(self.basis(), o, s, DEPTH_RANGE)
    }

    /// The absolute lattice cell of a world point.
    pub fn lattice_of(&self, p: V3) -> (i32, i32) {
        let (sx, sy) = self.screen_of(p);
        let (phx, phy) = self.phase_cells(); // The lattice's own shift, 0 at rest
        ((sx - phx).floor() as i32, (sy - phy).floor() as i32)
    }

    /// The grid column and row of an absolute lattice cell, or `None` outside the shown
    /// window (margin excluded).
    pub fn cell_of(&self, lx: i32, ly: i32) -> Option<(u16, u16)> {
        let col = i64::from(lx) - i64::from(self.x0);
        let row = i64::from(self.y0) - i64::from(ly);
        if col < 0 || row < 0 || col >= i64::from(self.cols) || row >= i64::from(self.rows) {
            return None;
        }
        Some((u16::try_from(col).ok()?, u16::try_from(row).ok()?))
    }
}

/// The world position of G-buffer sample `(px, py)` of `camera` (grid coordinates, margin
/// included) at `samples` per cell, given its view distance `d = f . p` in metres. It uses the
/// sample's absolute lattice index and nothing of the camera's own floats, so the same absolute
/// sample gives the same bits in every pan: the CPU twin of the lighting pass's `world_exact`.
pub fn sample_world(camera: &GridCamera, samples: (u32, u32), px: (u32, u32), d: f32) -> V3 {
    let [r, u, f] = camera.basis(); // The camera's own basis
    let (ssx, ssy) = (samples.0 as i32, samples.1 as i32);
    let lat_x = camera.x0 - MARGIN as i32;
    let lat_y = camera.y0 + MARGIN as i32;
    let (phx, phy) = camera.phase_cells(); // 0 at rest
    let sx = (lat_x * ssx + px.0 as i32) as f32 + 0.5 + phx * samples.0 as f32;
    let sy = ((lat_y + 1) * ssy - px.1 as i32) as f32 - 0.5 + phy * samples.1 as f32;
    let x = sx * (CELL_WIDTH_M / samples.0 as f32);
    let uu = sy * (cell_height_m(camera.cell) / samples.1 as f32);
    [
        r[0] * x + u[0] * uu + f[0] * d,
        r[1] * x + u[1] * uu + f[1] * d,
        r[2] * x + u[2] * uu + f[2] * d,
    ]
}

/// Screen coordinates, in cells, of a world point at a zoom, for the camera at `Deg0`.
pub fn screen_of(p: V3, cell: CellSize) -> (f32, f32) {
    let ph = pitch();
    (
        p[0] / CELL_WIDTH_M,
        (p[1] * ph.cos() + p[2] * ph.sin()) / cell_height_m(cell),
    )
}

/// Screen coordinates, in cells, of a world point through `basis` (right `r`, up the screen `u`):
/// `x = r . p / CELL_WIDTH_M` and `y = u . p / cell_height_m`. The same bits as [`screen_of`] at
/// the `Deg0` basis.
pub fn screen_of_basis(basis: &[V3; 3], p: V3, cell: CellSize) -> (f32, f32) {
    (
        dot(basis[0], p) / CELL_WIDTH_M,
        dot(basis[1], p) / cell_height_m(cell),
    )
}

#[cfg(test)]
mod tests {
    use super::super::math::transform_point;
    use super::*;

    fn cam() -> GridCamera {
        GridCamera::centred_on(CellSize { w: 8, h: 16 }, 40, 20, [10.5, 0.0, -6.5])
    }

    #[test]
    fn a_sample_rebuilds_the_point_it_was_projected_from() {
        let c = cam();
        let ss = (6_u32, 12_u32);
        let [_, _, f] = basis();
        let (gw, gh) = c.grid_cells();
        // points inside the 2.5 m by 2.5 m window the camera shows
        for p in [
            [10.5_f32, 0.0, -6.5],
            [9.8, 1.0, -6.0],
            [11.2, 0.5, -7.2],
            [10.1, 2.0, -5.9],
        ] {
            let ndc = transform_point(&c.view_proj(), p);
            // the sample whose centre is nearest the point, and the point's view distance
            let fx = (ndc[0] * 0.5 + 0.5) * (gw * ss.0) as f32 - 0.5;
            let fy = (0.5 - ndc[1] * 0.5) * (gh * ss.1) as f32 - 0.5;
            let (px, py) = (fx.round() as u32, fy.round() as u32);
            let d = f[0] * p[0] + f[1] * p[1] + f[2] * p[2];
            let q = sample_world(&c, ss, (px, py), d);
            // at distance `d` along the view, and less than a sample off in `x`
            let along = f[0] * q[0] + f[1] * q[1] + f[2] * q[2];
            assert!((along - d).abs() < 1e-4, "{p:?}: {along} vs {d}");
            assert!(
                (q[0] - p[0]).abs() < CELL_WIDTH_M / ss.0 as f32,
                "{p:?} {q:?}"
            );
        }
    }

    #[test]
    fn the_same_absolute_sample_has_the_same_bits_in_every_pan() {
        let c = cam();
        let ss = (6_u32, 12_u32);
        // sample (30, 40) of the base camera is sample (30 - dx * 6, 40 + dy * 12) once the
        // window has moved by (dx, dy) cells
        let want = sample_world(&c, ss, (30, 40), 3.25);
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (3, -2), (-7, 5)] {
            let m = c.panned(dx, dy);
            let (qx, qy) = (30 - dx * 6, 40 + dy * 12);
            let got = sample_world(&m, ss, (qx as u32, qy as u32), 3.25);
            assert_eq!(got, want, "pan ({dx}, {dy})");
        }
    }

    #[test]
    fn a_pan_leaves_every_vertex_depth_bit_for_bit() {
        // depth is `(f.p + R) / 2R` with an origin in the screen plane: no pan moves it
        let c = cam();
        for p in [[10.5, 0.0, -6.5], [8.0, 1.0, -3.0], [12.9, 0.5, -9.0]] {
            let z = transform_point(&c.view_proj(), p)[2];
            for (dx, dy) in [(1, 0), (0, 1), (-3, 2), (9, -9)] {
                assert_eq!(
                    transform_point(&c.panned(dx, dy).view_proj(), p)[2],
                    z,
                    "{p:?} pan ({dx}, {dy})"
                );
            }
        }
    }

    #[test]
    fn a_point_projects_into_the_cell_the_lattice_says() {
        let c = cam();
        let m = c.view_proj();
        for p in [[10.5, 0.0, -6.5], [8.0, 1.0, -3.0], [12.9, 0.0, -9.0]] {
            let (lx, ly) = c.lattice_of(p);
            let ndc = transform_point(&m, p);
            let (gw, gh) = c.grid_cells();
            // fractional G-buffer column and row, margin included
            let gx = (ndc[0] * 0.5 + 0.5) * gw as f32;
            let gy = (0.5 - ndc[1] * 0.5) * gh as f32;
            let want_col = (lx - c.x0 + MARGIN as i32) as f32;
            let want_row = (c.y0 - ly + MARGIN as i32) as f32;
            assert!(
                gx >= want_col - 1e-3 && gx < want_col + 1.0 + 1e-3,
                "{p:?} {gx} {want_col}"
            );
            assert!(
                gy >= want_row - 1e-3 && gy < want_row + 1.0 + 1e-3,
                "{p:?} {gy} {want_row}"
            );
        }
    }

    #[test]
    fn a_pan_moves_the_window_by_whole_cells_and_keeps_absolute_cells() {
        let c = cam();
        let p = [11.2, 0.0, -5.0];
        let before = c.lattice_of(p);
        for (dx, dy) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
        ] {
            let moved = c.panned(dx, dy);
            assert_eq!(moved.lattice_of(p), before, "absolute cells do not move");
            let was = c.cell_of(before.0, before.1);
            let now = moved.cell_of(before.0, before.1);
            if let (Some((c0, r0)), Some((c1, r1))) = (was, now) {
                assert_eq!(i32::from(c0) - i32::from(c1), dx);
                assert_eq!(i32::from(r1) - i32::from(r0), dy);
            }
        }
    }

    #[test]
    fn the_cell_width_is_a_power_of_two_in_metres() {
        assert_eq!(CELL_WIDTH_M, 0.0625);
        assert_eq!(cell_height_m(CellSize { w: 8, h: 16 }), 0.125);
        assert_eq!(cell_height_m(CellSize { w: 12, h: 24 }), 0.125);
        assert_eq!(cell_height_m(CellSize { w: 6, h: 12 }), 0.125);
    }

    #[test]
    fn the_inverse_returns_world_points() {
        let c = cam();
        let p = [9.25, 0.5, -4.0];
        let back = transform_point(&c.inverse_view_proj(), transform_point(&c.view_proj(), p));
        for k in 0..3 {
            assert!((back[k] - p[k]).abs() < 1e-3, "{p:?} {back:?}");
        }
    }

    #[test]
    fn cell_of_is_none_outside_the_window() {
        let c = cam();
        assert_eq!(c.cell_of(c.x0, c.y0), Some((0, 0)));
        assert_eq!(c.cell_of(c.x0 - 1, c.y0), None);
        assert_eq!(c.cell_of(c.x0 + 40, c.y0), None);
        assert_eq!(c.cell_of(c.x0, c.y0 - 20), None);
    }

    #[test]
    fn extreme_origins_are_out_of_range_and_the_helpers_never_overflow() {
        let c = cam();
        assert!(c.in_range());
        let edge = GridCamera {
            x0: MAX_LATTICE as i32,
            y0: -(MAX_LATTICE as i32),
            ..c
        };
        assert!(edge.in_range());
        assert!(!edge.panned(1, 0).in_range());
        assert!(!edge.panned(0, -1).in_range());
        for (x0, y0) in [
            (i32::MIN, 0),
            (i32::MAX, 0),
            (0, i32::MIN),
            (0, i32::MAX),
            (i32::MIN, i32::MIN),
        ] {
            let far = GridCamera { x0, y0, ..c };
            assert!(!far.in_range(), "({x0}, {y0})");
            // none of these may panic with overflow checks on
            let _ = far.panned(i32::MAX, i32::MIN);
            let _ = far.panned(i32::MIN, i32::MAX);
            assert_eq!(far.cell_of(i32::MAX, i32::MIN), None);
            assert_eq!(far.cell_of(i32::MIN, i32::MAX), None);
        }
    }
}
