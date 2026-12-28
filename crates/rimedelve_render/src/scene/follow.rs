//! The cell-snapped camera and its four resting orientations.
//!
//! Axes are those of [`super::camera`]: `x` east, `y` up, `z` north (up the screen); a sim
//! tile `(tx, ty)` covers `x` in `[tx, tx + 1)` and `z` in `(-ty - 1, -ty]`.

use super::camera::{GridCamera, screen_of_basis};
use super::math::V3;
use super::turn::{Yaw, basis_of};
use crate::view::CellSize;

/// One of the four resting orientations of the camera, a quarter turn apart.
///
/// Each value has an exact integer quarter-turn basis ([`super::turn::quarter_axes`]); the
/// animated turn between two of them is [`super::turn::Turn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Orientation {
    /// North up the screen: the orientation the game starts at.
    #[default]
    Deg0,
    /// A quarter turn from [`Orientation::Deg0`].
    Deg90,
    /// A half turn from [`Orientation::Deg0`].
    Deg180,
    /// Three quarter turns from [`Orientation::Deg0`].
    Deg270,
}

impl Orientation {
    /// The number of quarter turns from `Deg0`: 0, 1, 2 or 3.
    pub const fn index(self) -> u8 {
        match self {
            Orientation::Deg0 => 0,
            Orientation::Deg90 => 1,
            Orientation::Deg180 => 2,
            Orientation::Deg270 => 3,
        }
    }

    /// The orientation `index` quarter turns from `Deg0`. The index wraps (`4` is `Deg0`), so
    /// every `u8` names an orientation and nothing panics.
    pub const fn from_index(index: u8) -> Orientation {
        match index % 4 {
            0 => Orientation::Deg0,
            1 => Orientation::Deg90,
            2 => Orientation::Deg180,
            _ => Orientation::Deg270,
        }
    }

    /// The orientation one quarter turn on (`Deg270` wraps to `Deg0`).
    pub fn next(self) -> Orientation {
        Orientation::from_index(self.index() + 1)
    }

    /// The orientation one quarter turn back (`Deg0` wraps to `Deg270`).
    pub fn prev(self) -> Orientation {
        Orientation::from_index(self.index() + 3)
    }
}

/// The cell-snapped camera at any yaw, which the game's window draws the scene with.
///
/// At a resting yaw it is [`GridCamera::centred_on`] through that orientation's basis: the focus
/// floored to a lattice cell, no residual, no phase. At `Deg0` that is the camera a screenshot is
/// drawn with (`SceneView::camera_for`), bit for bit, so the window shows what a screenshot of the
/// same state shows. Between two orientations the window's cells are those of the pivot-pinned
/// lattice: the focus sits in the window's middle cell at a fractional place
/// that moves smoothly from its place in the first resting camera to its place in the last, so the
/// picture glides the few device pixels between the two snapped cameras instead of jumping them at
/// either end. No device-pixel residual is used at all.
pub fn camera_snapped_at_yaw(
    focus: V3,
    cell: CellSize,
    cols: u16,
    rows: u16,
    yaw: Yaw,
) -> GridCamera {
    let focus = finite_or_zero(focus);
    let (sx, sy) = screen_of_basis(&basis_of(yaw), focus, cell);
    let (phase, rho) = if cell.w == 0 || cell.h == 0 {
        ((0, 0), (0.0, 0.0))
    } else {
        pinned_lattice(focus, cell, yaw)
    };
    let (phx, phy) = (f64::from(phase.0) / 65536.0, f64::from(phase.1) / 65536.0);
    // the focus's lattice cell in the shifted lattice: its coordinate less its place in the cell
    // (at rest `floor` of the f32 coordinate, as `centred_on` takes it)
    let cx = to_i32((f64::from(sx) - phx - rho.0).round() as i64);
    let cy = to_i32((f64::from(sy) - phy - rho.1).round() as i64);
    GridCamera {
        cell,
        cols,
        rows,
        x0: cx.saturating_sub(i32::from(cols / 2)),
        y0: cy.saturating_add(i32::from(rows / 2)),
        residual: (0, 0),
        yaw,
        phase,
    }
}

/// The lattice phase and the place `rho` of the focus inside its lattice cell, in cells, right and
/// up the screen (`0` up to but not including `1`). At rest the place is the fractional part of
/// the focus's screen coordinate. The cell the focus is in is the lattice coordinate less `rho`,
/// rounded: taking it from `rho` and not from a `floor` of the shifted coordinate keeps the cell
/// from flipping when the quantised phase leaves the coordinate a hair under a whole number (a
/// focus at a tile's centre sits exactly on one).
fn pinned_lattice(focus: V3, cell: CellSize, yaw: Yaw) -> ((u16, u16), (f64, f64)) {
    let frac = |v: f64| v - v.floor();
    if yaw.is_rest() {
        let (x, y) = screen_of_basis(&basis_of(yaw), focus, cell);
        return ((0, 0), (frac(f64::from(x)), frac(f64::from(y))));
    }
    let units = yaw.units();
    let a =
        Yaw::from_units(u32::from(units / super::turn::QUARTER) * u32::from(super::turn::QUARTER));
    let b = a.turned(i32::from(super::turn::QUARTER));
    let t = f64::from(units % super::turn::QUARTER) / f64::from(super::turn::QUARTER);
    let coord = |y: Yaw| {
        let (x, v) = screen_of_basis(&basis_of(y), focus, cell);
        (f64::from(x), f64::from(v))
    };
    let (ax, ay) = coord(a);
    let (bx, by) = coord(b);
    let (nx, ny) = coord(yaw);
    // straight from the place at `a` to the place at `b`, not the shorter way round the cell: the
    // two resting windows put the pivot at those two places, and the picture glides between them
    // (going round the other way would carry it a whole cell off at one end)
    let way = |from: f64, to: f64| to - from;
    let rho = |from: f64, to: f64| frac(from) + way(frac(from), frac(to)) * t;
    let phase = |now: f64, from: f64, to: f64| {
        let p = frac(now) - rho(from, to);
        let p = p - p.floor();
        // 65536 is the same lattice as 0
        (p * 65536.0).round() as u32 % 65536
    };
    (
        (
            u16::try_from(phase(nx, ax, bx)).unwrap_or(0),
            u16::try_from(phase(ny, ay, by)).unwrap_or(0),
        ),
        (rho(ax, bx), rho(ay, by)),
    )
}

fn finite_or_zero(v: V3) -> V3 {
    v.map(|c| if c.is_finite() { c } else { 0.0 })
}

/// An `i64` as an `i32`, saturating.
fn to_i32(v: i64) -> i32 {
    i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::CELL_SIZES;

    #[test]
    fn orientation_indexes_cycle_and_wrap() {
        assert_eq!(Orientation::default(), Orientation::Deg0);
        for i in 0..=255u8 {
            let o = Orientation::from_index(i);
            assert_eq!(o.index(), i % 4);
            assert_eq!(o.next().prev(), o);
            assert_eq!(o.prev().next(), o);
            assert_eq!(o.next().index(), (i % 4 + 1) % 4);
            assert_eq!(o.prev().index(), (i % 4 + 3) % 4);
        }
        let mut o = Orientation::Deg0;
        for _ in 0..4 {
            o = o.next();
        }
        assert_eq!(o, Orientation::Deg0, "four quarter turns return");
        assert_eq!(Orientation::Deg0.prev(), Orientation::Deg270);
        assert_eq!(Orientation::Deg270.next(), Orientation::Deg0);
    }

    #[test]
    fn a_far_pivot_does_not_slide_the_lattice_across_it_while_turning() {
        // the pivot is 38 m from the world's origin: the world-locked lattice would slide across
        // it by up to about nine tenths of a cell for every unit of yaw; the pinned lattice moves
        // by less than a hundredth of a cell a unit (its share of the difference between the
        // pivot's places at the two ends)
        let cell = CELL_SIZES[1];
        let f = [37.3, 0.0, -9.1];
        let slide = |yaw: u16| -> f64 {
            let a = camera_snapped_at_yaw(f, cell, 40, 20, Yaw::from_units(u32::from(yaw)));
            let b = camera_snapped_at_yaw(f, cell, 40, 20, Yaw::from_units(u32::from(yaw) + 1));
            let place = |c: &GridCamera| {
                let p = f64::from(c.screen_of(f).0) - f64::from(c.phase_cells().0);
                p - p.floor()
            };
            let d = (place(&b) - place(&a)).abs();
            d.min(1.0 - d)
        };
        for u in [3_u16, 100, 400, 700, 1000] {
            assert!(slide(u) < 0.01, "{u}: {}", slide(u));
        }
        // and the world-locked lattice does slide, which is what the pin is for
        let free = |yaw: u16| -> f64 {
            let a = camera_snapped_at_yaw(f, cell, 40, 20, Yaw::from_units(u32::from(yaw)));
            let b = camera_snapped_at_yaw(f, cell, 40, 20, Yaw::from_units(u32::from(yaw) + 1));
            let place = |c: &GridCamera| {
                let p = f64::from(c.screen_of(f).0);
                p - p.floor()
            };
            let d = (place(&b) - place(&a)).abs();
            d.min(1.0 - d)
        };
        assert!(
            (0..8).any(|k| free(700 + 25 * k) > 0.1),
            "an unpinned lattice slides"
        );
    }
}
