//! The simulation: heat, ice and light in a box of cells, in whole numbers only.
//!
//! A cell is open or a wall. It has a temperature in sixteenths of a degree Celsius, an ice level
//! and a light level (both 0 to 255), and up to six neighbours, one on each face.
//!
//! **Heat and ice** change once per tick, in [`Sim::step`]:
//!
//! 1. Every open cell gains one eighth of the temperature difference to each open neighbour. It
//!    warms beside a warmer cell and cools beside a colder one. Each eighth is rounded toward
//!    zero, and all differences are taken from the temperatures before the tick.
//! 2. Heat sources hold their heat: each is set back to its own temperature.
//! 3. In every open cell ice grows by one below zero degrees and shrinks by two above.
//!
//! **Light** needs no ticks. [`Sim::relight`] works it out anew from a list of lights: it drops by
//! one with every cell and stops at walls.
//!
//! Cold makes ice and heat melts it, but ice does not act back on heat or light.

use crate::grid::{Dims, Pos};
use crate::hash::Fnv1a;
use std::collections::VecDeque;
use std::fmt;

/// Temperature in sixteenths of a degree Celsius.
pub type Temp = i16;

/// Largest allowed volume: `1 << 22` cells.
const MAX_CELLS: u64 = 1 << 22;

/// A cell gains one eighth of the temperature difference to each open neighbour per tick. With six
/// neighbours at most that is six eighths of the way at most, so the exchange never leaves a cell
/// warmer than the warmest, or colder than the coldest, of itself and its neighbours.
const DIFFUSION_DIVISOR: i32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimError {
    /// A dimension is zero.
    EmptyDims,
    /// More than `1 << 22` cells.
    TooLarge,
    /// A position outside the grid.
    OutOfBounds,
}

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SimError::EmptyDims => write!(f, "grid has a zero dimension"),
            SimError::TooLarge => write!(f, "grid has more than {MAX_CELLS} cells"),
            SimError::OutOfBounds => write!(f, "position is outside the grid"),
        }
    }
}

impl std::error::Error for SimError {}

/// The whole state of the simulation. It holds whole numbers only, so the same inputs give the same
/// state on every target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sim {
    dims: Dims,
    ambient: Temp,
    tick: u64,
    temp: Vec<Temp>,
    ice: Vec<u8>,
    light: Vec<u8>,
    solid: Vec<bool>,
    source: Vec<Option<Temp>>,
}

impl Sim {
    /// A volume filled with `ambient`, no walls, no ice, no light.
    pub fn new(dims: Dims, ambient: Temp) -> Result<Sim, SimError> {
        if dims.is_empty() {
            return Err(SimError::EmptyDims);
        }
        if dims.len() > MAX_CELLS {
            return Err(SimError::TooLarge);
        }
        Ok(Sim::with_valid_dims(dims, ambient))
    }

    /// Allocates without validating; callers guarantee `0 < dims.len() <= MAX_CELLS`.
    pub(crate) fn with_valid_dims(dims: Dims, ambient: Temp) -> Sim {
        let n = usize::try_from(dims.len()).unwrap_or(0);
        Sim {
            dims,
            ambient,
            tick: 0,
            temp: vec![ambient; n],
            ice: vec![0; n],
            light: vec![0; n],
            solid: vec![false; n],
            source: vec![None; n],
        }
    }

    pub fn dims(&self) -> Dims {
        self.dims
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Marks a cell as wall or open. Heat and light do not pass through walls.
    pub fn set_solid(&mut self, p: Pos, solid: bool) -> Result<(), SimError> {
        let i = self.dims.index(p).ok_or(SimError::OutOfBounds)?;
        self.solid[i] = solid;
        Ok(())
    }

    /// Out of bounds counts as solid.
    pub fn is_solid(&self, p: Pos) -> bool {
        self.dims.index(p).is_none_or(|i| self.solid[i])
    }

    /// Makes a cell hold `temp` after every step, or releases it with `None`.
    /// The cell takes the temperature at once, so a picture drawn before the next step shows it.
    pub fn set_source(&mut self, p: Pos, temp: Option<Temp>) -> Result<(), SimError> {
        let i = self.dims.index(p).ok_or(SimError::OutOfBounds)?;
        self.source[i] = temp;
        if let Some(t) = temp {
            self.temp[i] = t;
        }
        Ok(())
    }

    pub fn set_temp(&mut self, p: Pos, temp: Temp) -> Result<(), SimError> {
        let i = self.dims.index(p).ok_or(SimError::OutOfBounds)?;
        self.temp[i] = temp;
        Ok(())
    }

    /// Out of bounds reads the ambient temperature.
    pub fn temp(&self, p: Pos) -> Temp {
        self.dims.index(p).map_or(self.ambient, |i| self.temp[i])
    }

    /// Out of bounds reads 0.
    pub fn ice(&self, p: Pos) -> u8 {
        self.dims.index(p).map_or(0, |i| self.ice[i])
    }

    /// Out of bounds reads 0.
    pub fn light(&self, p: Pos) -> u8 {
        self.dims.index(p).map_or(0, |i| self.light[i])
    }

    /// Storage indices of the six face neighbours of `p` that lie inside the grid.
    fn neighbour_indices(&self, p: Pos) -> [Option<usize>; 6] {
        let d = self.dims;
        let at = |x: Option<u16>, y: Option<u16>, z: Option<u16>| match (x, y, z) {
            (Some(x), Some(y), Some(z)) => d.index(Pos { x, y, z }),
            _ => None,
        };
        [
            at(p.x.checked_sub(1), Some(p.y), Some(p.z)),
            at(p.x.checked_add(1), Some(p.y), Some(p.z)),
            at(Some(p.x), p.y.checked_sub(1), Some(p.z)),
            at(Some(p.x), p.y.checked_add(1), Some(p.z)),
            at(Some(p.x), Some(p.y), p.z.checked_sub(1)),
            at(Some(p.x), Some(p.y), p.z.checked_add(1)),
        ]
    }

    /// Advances one tick.
    ///
    /// 1. **Heat.** Each open cell gains `(neighbour - own) / 8` for each open neighbour, read from
    ///    the temperatures before the tick, so the order of the cells does not matter. The division
    ///    rounds toward zero: a difference under 8 (half a degree) moves nothing. Walls neither
    ///    give nor take heat.
    /// 2. **Sources.** Each cell with a source is set back to the temperature it holds.
    /// 3. **Ice.** Each open cell gains 1 ice if it is now below 0 degrees and loses 2 if it is
    ///    above, within 0 to 255. At exactly 0 degrees the ice stays as it is.
    pub fn step(&mut self) {
        let prev = self.temp.clone();
        let Dims { w, h, d } = self.dims;
        for z in 0..d {
            for y in 0..h {
                for x in 0..w {
                    let p = Pos { x, y, z };
                    let Some(i) = self.dims.index(p) else {
                        continue;
                    };
                    if self.solid[i] {
                        continue;
                    }
                    let here = i32::from(prev[i]);
                    let mut gain: i32 = 0;
                    for n in self.neighbour_indices(p).into_iter().flatten() {
                        if !self.solid[n] {
                            gain += (i32::from(prev[n]) - here) / DIFFUSION_DIVISOR;
                        }
                    }
                    let next = (here + gain).clamp(i32::from(Temp::MIN), i32::from(Temp::MAX));
                    self.temp[i] = i16::try_from(next).unwrap_or(Temp::MAX);
                }
            }
        }
        for (t, s) in self.temp.iter_mut().zip(&self.source) {
            if let Some(held) = s {
                *t = *held;
            }
        }
        for ((ice, &t), &solid) in self.ice.iter_mut().zip(&self.temp).zip(&self.solid) {
            if solid {
                continue;
            }
            if t < 0 {
                *ice = ice.saturating_add(1);
            } else if t > 0 {
                *ice = ice.saturating_sub(2);
            }
        }
        self.tick += 1;
    }

    /// Works the light out from nothing; the old light is dropped.
    ///
    /// Each `(pos, level)` in `lights` gives its own cell `level`. From there light spreads to the
    /// six neighbours and drops by one with every cell. Where several lights meet, the highest
    /// level wins. A wall is lit at one less than its brightest open neighbour but passes nothing
    /// on: light can only go round it. A light outside the grid is ignored.
    pub fn relight(&mut self, lights: &[(Pos, u8)]) {
        self.light.fill(0);
        let mut queue: VecDeque<usize> = VecDeque::new();
        for &(p, level) in lights {
            let Some(i) = self.dims.index(p) else {
                continue;
            };
            if level > self.light[i] {
                self.light[i] = level;
                queue.push_back(i);
            }
        }
        let Dims { w, h, .. } = self.dims;
        let (w, h) = (usize::from(w), usize::from(h));
        while let Some(i) = queue.pop_front() {
            if self.solid[i] {
                continue;
            }
            let level = self.light[i];
            if level <= 1 {
                continue;
            }
            let p = Pos {
                x: u16::try_from(i % w).unwrap_or(0),
                y: u16::try_from((i / w) % h).unwrap_or(0),
                z: u16::try_from(i / (w * h)).unwrap_or(0),
            };
            for n in self.neighbour_indices(p).into_iter().flatten() {
                if self.light[n] < level - 1 {
                    self.light[n] = level - 1;
                    queue.push_back(n);
                }
            }
        }
    }

    /// FNV-1a 64 over the dimensions, tick, temperatures, ice, light and solid
    /// flags, in index order `x + w * (y + h * z)`.
    pub fn hash(&self) -> u64 {
        let mut hasher = Fnv1a::new();
        hasher.write_u16(self.dims.w);
        hasher.write_u16(self.dims.h);
        hasher.write_u16(self.dims.d);
        hasher.write_u64(self.tick);
        for &t in &self.temp {
            hasher.write_i16(t);
        }
        hasher.write(&self.ice);
        hasher.write(&self.light);
        for &s in &self.solid {
            hasher.write_u8(u8::from(s));
        }
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: u16, y: u16, z: u16) -> Pos {
        Pos { x, y, z }
    }

    fn ambient_box(w: u16, h: u16, d: u16, ambient: Temp) -> Sim {
        Sim::new(Dims { w, h, d }, ambient).expect("valid dims")
    }

    /// Deterministic pseudo-random sequence so tests need no dependencies.
    fn lcg(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *state >> 33
    }

    #[test]
    fn new_rejects_zero_dims() {
        assert_eq!(
            Sim::new(Dims { w: 0, h: 4, d: 1 }, 0).err(),
            Some(SimError::EmptyDims)
        );
        assert_eq!(
            Sim::new(Dims { w: 4, h: 0, d: 1 }, 0).err(),
            Some(SimError::EmptyDims)
        );
        assert_eq!(
            Sim::new(Dims { w: 4, h: 4, d: 0 }, 0).err(),
            Some(SimError::EmptyDims)
        );
    }

    #[test]
    fn new_rejects_oversized_grids_and_accepts_the_limit() {
        // Exactly 1 << 22 cells is allowed; one more plane is not.
        assert!(
            Sim::new(
                Dims {
                    w: 2048,
                    h: 2048,
                    d: 1
                },
                0
            )
            .is_ok()
        );
        assert_eq!(
            Sim::new(
                Dims {
                    w: 2048,
                    h: 2048,
                    d: 2
                },
                0
            )
            .err(),
            Some(SimError::TooLarge)
        );
        // The product overflows u32 and usize arithmetic on small targets.
        assert_eq!(
            Sim::new(
                Dims {
                    w: u16::MAX,
                    h: u16::MAX,
                    d: u16::MAX
                },
                0
            )
            .err(),
            Some(SimError::TooLarge)
        );
    }

    #[test]
    fn out_of_bounds_reads_and_writes_are_safe() {
        let mut sim = ambient_box(3, 4, 2, -320);
        let before = sim.hash();
        let outside = [
            p(3, 0, 0),
            p(0, 4, 0),
            p(0, 0, 2),
            p(u16::MAX, u16::MAX, u16::MAX),
            p(u16::MAX, 0, 0),
        ];
        for q in outside {
            assert_eq!(sim.temp(q), -320, "temp at {q:?}");
            assert_eq!(sim.ice(q), 0, "ice at {q:?}");
            assert_eq!(sim.light(q), 0, "light at {q:?}");
            assert!(sim.is_solid(q), "solid at {q:?}");
            assert_eq!(sim.set_solid(q, true), Err(SimError::OutOfBounds));
            assert_eq!(sim.set_source(q, Some(100)), Err(SimError::OutOfBounds));
            assert_eq!(sim.set_temp(q, 5), Err(SimError::OutOfBounds));
        }
        sim.relight(&[(p(99, 99, 99), 6), (p(u16::MAX, 0, 0), 255)]);
        assert_eq!(sim.hash(), before, "failed writes must not change state");
        sim.step();
        assert_eq!(sim.tick(), 1);
    }

    #[test]
    fn closed_room_stays_within_initial_bounds() {
        let mut sim = ambient_box(6, 5, 3, 0);
        let mut seed = 7;
        let mut lo = i16::MAX;
        let mut hi = i16::MIN;
        for z in 0..3 {
            for y in 0..5 {
                for x in 0..6 {
                    let t = i16::try_from(lcg(&mut seed) % 1201).expect("fits") - 500;
                    sim.set_temp(p(x, y, z), t).expect("in bounds");
                    lo = lo.min(t);
                    hi = hi.max(t);
                }
            }
        }
        // A few interior walls so the test also covers solid cells.
        for q in [p(2, 2, 1), p(3, 2, 1), p(1, 3, 0)] {
            sim.set_solid(q, true).expect("in bounds");
        }
        for step in 0..200 {
            sim.step();
            for z in 0..3 {
                for y in 0..5 {
                    for x in 0..6 {
                        let t = sim.temp(p(x, y, z));
                        assert!(
                            (lo..=hi).contains(&t),
                            "step {step}: {t} at ({x},{y},{z}) outside {lo}..={hi}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn source_warms_neighbour_monotonically() {
        let mut sim = ambient_box(8, 3, 1, -320);
        sim.set_source(p(0, 1, 0), Some(640)).expect("in bounds");
        let next_to_source = p(1, 1, 0);
        let mut last = sim.temp(next_to_source);
        for step in 0..50 {
            sim.step();
            let now = sim.temp(next_to_source);
            assert!(now >= last, "step {step}: {now} fell below {last}");
            last = now;
        }
        assert!(last > -320, "neighbour ended at {last}, not above ambient");
        assert_eq!(sim.temp(p(0, 1, 0)), 640, "source holds its temperature");
    }

    #[test]
    fn walls_block_heat() {
        let mut sim = ambient_box(7, 5, 3, -320);
        for z in 0..3 {
            for y in 0..5 {
                sim.set_solid(p(3, y, z), true).expect("in bounds");
            }
        }
        sim.set_source(p(1, 2, 1), Some(640)).expect("in bounds");
        for _ in 0..100 {
            sim.step();
        }
        for z in 0..3 {
            for y in 0..5 {
                for x in 4..7 {
                    assert_eq!(sim.temp(p(x, y, z)), -320, "far side ({x},{y},{z}) warmed");
                }
            }
        }
        assert!(sim.temp(p(2, 2, 1)) > -320, "near side should warm");
    }

    #[test]
    fn extreme_neighbours_do_not_overflow() {
        let mut sim = ambient_box(2, 1, 1, 0);
        sim.set_temp(p(0, 0, 0), i16::MIN).expect("in bounds");
        sim.set_temp(p(1, 0, 0), i16::MAX).expect("in bounds");
        for _ in 0..10 {
            sim.step();
        }
        let cold = sim.temp(p(0, 0, 0));
        let hot = sim.temp(p(1, 0, 0));
        assert!(cold > i16::MIN, "cold side should warm, got {cold}");
        assert!(hot < i16::MAX, "hot side should cool, got {hot}");
        assert!(cold <= hot);

        // Three-dimensional corner case: a cell with six extreme neighbours.
        let mut cross = ambient_box(3, 3, 3, 0);
        for z in 0..3 {
            for y in 0..3 {
                for x in 0..3 {
                    let t = if (x + y + z) % 2 == 0 {
                        i16::MAX
                    } else {
                        i16::MIN
                    };
                    cross.set_temp(p(x, y, z), t).expect("in bounds");
                }
            }
        }
        for _ in 0..10 {
            cross.step();
        }
    }

    #[test]
    fn ice_grows_below_zero_and_melts_above() {
        let mut sim = ambient_box(1, 1, 1, 0);
        let q = p(0, 0, 0);
        sim.set_temp(q, -100).expect("in bounds");
        for n in 1..=10u8 {
            sim.step();
            assert_eq!(sim.ice(q), n);
        }
        for _ in 0..300 {
            sim.step();
        }
        assert_eq!(sim.ice(q), 255, "ice caps at 255");

        sim.set_temp(q, 0).expect("in bounds");
        sim.step();
        assert_eq!(sim.ice(q), 255, "exactly 0 changes nothing");

        sim.set_temp(q, 100).expect("in bounds");
        sim.step();
        assert_eq!(sim.ice(q), 253);
        for _ in 0..200 {
            sim.step();
        }
        assert_eq!(sim.ice(q), 0, "ice floors at 0");
    }

    #[test]
    fn light_falls_one_per_tile_and_stops_at_walls() {
        let mut open = ambient_box(10, 5, 1, -320);
        open.relight(&[(p(1, 2, 0), 5)]);
        assert_eq!(open.light(p(1, 2, 0)), 5);
        assert_eq!(open.light(p(2, 2, 0)), 4);
        assert_eq!(open.light(p(4, 2, 0)), 2, "three tiles away");
        assert_eq!(
            open.light(p(2, 3, 0)),
            3,
            "Manhattan distance, not Chebyshev"
        );
        assert_eq!(open.light(p(7, 2, 0)), 0, "level 5 lights five tiles only");

        let mut walled = ambient_box(10, 5, 1, -320);
        for y in 0..5 {
            walled.set_solid(p(3, y, 0), true).expect("in bounds");
        }
        walled.relight(&[(p(1, 2, 0), 5)]);
        assert_eq!(walled.light(p(2, 2, 0)), 4);
        assert_eq!(
            walled.light(p(3, 2, 0)),
            3,
            "wall cell is one less than its lit neighbour"
        );
        assert_eq!(walled.light(p(4, 2, 0)), 0, "behind the wall");
        assert_eq!(walled.light(p(5, 2, 0)), 0, "behind the wall");
    }

    #[test]
    fn relight_clears_old_light_and_takes_the_highest_source() {
        let mut sim = ambient_box(9, 1, 1, 0);
        sim.relight(&[(p(0, 0, 0), 4)]);
        assert_eq!(sim.light(p(3, 0, 0)), 1);
        sim.relight(&[(p(8, 0, 0), 3), (p(6, 0, 0), 5)]);
        assert_eq!(sim.light(p(3, 0, 0)), 2, "old light gone, new sources win");
        assert_eq!(sim.light(p(0, 0, 0)), 0);
        assert_eq!(sim.light(p(6, 0, 0)), 5);
        assert_eq!(sim.light(p(8, 0, 0)), 3, "higher of 3 and 5 - 2");
        sim.relight(&[]);
        assert_eq!(sim.light(p(6, 0, 0)), 0);
    }

    #[test]
    fn hash_is_stable_and_sensitive() {
        let build = || {
            let mut s = ambient_box(5, 4, 2, -320);
            s.set_solid(p(2, 2, 1), true).expect("in bounds");
            s.set_source(p(1, 1, 0), Some(500)).expect("in bounds");
            s.relight(&[(p(1, 1, 0), 4)]);
            s
        };
        let a = build();
        let b = build();
        assert_eq!(a.hash(), b.hash());
        assert_eq!(a.hash(), a.hash());

        let mut changed_temp = build();
        changed_temp.set_temp(p(4, 3, 1), -319).expect("in bounds");
        assert_ne!(changed_temp.hash(), a.hash());

        let mut changed_solid = build();
        changed_solid
            .set_solid(p(0, 0, 0), true)
            .expect("in bounds");
        assert_ne!(changed_solid.hash(), a.hash());

        let mut stepped = build();
        stepped.step();
        assert_ne!(stepped.hash(), a.hash());
        assert_eq!(stepped.tick(), 1);
    }
}
