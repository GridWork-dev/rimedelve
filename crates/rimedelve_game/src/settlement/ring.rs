//! The warm ring and the sites.
//!
//! The ring is the set of cells connected to the furnace, over open ground, that the heat sim
//! reads above `ring_on` (-10 degrees C); a cell that was in the ring last tick also stays while
//! it is above `ring_off` (-11 degrees C). This stay-in band keeps a site at the front of the ring
//! from flickering; with the two keys equal there is no band. The order in which the cells are
//! visited cannot change the set. The ring is read once per surface tick.
//!
//! A site is warm exactly when its tile is in the ring, so it wakes only when
//! the ring reaches it and sleeps when the ring leaves it. A refuel never makes
//! a site warm by itself.
//!
//! Walls are never in the ring: they start at the ambient, the sim never changes their temperature,
//! and `Settlement::new` refuses a `ring_off` at or below the ambient.

use rimedelve_sim::Pos;
use rimedelve_world::Surface;

use super::{Settlement, cell_pos};
use crate::rules::Rules;

/// What reading the ring changed.
pub(super) struct RingRead {
    pub old_radius: u16,
    pub new_radius: u16,
    /// `(site id, now warm)` for every site whose flag flipped, in id order.
    pub flips: Vec<(u16, bool)>,
}

impl Settlement {
    /// Recomputes the ring from the stored temperatures and the sites' warm
    /// flags from the ring.
    pub(super) fn read_ring(&mut self, rules: &Rules) -> RingRead {
        let s = &rules.settlement.surface;
        let (on, off) = (s.ring_on, s.ring_off);
        let old_radius = self.ring_radius();
        let w = usize::from(self.dims.w);
        let h = usize::from(self.dims.h);

        let qualifies =
            |temps: &[i16], old: &[bool], i: usize| temps[i] > on || (old[i] && temps[i] > off);
        let mut next = vec![false; self.ring.len()];
        if let Some(start) = self.index(self.furnace)
            && qualifies(&self.temps, &self.ring, start)
        {
            next[start] = true;
            let mut stack = vec![start];
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                let mut visit = |j: usize| {
                    if !next[j] && qualifies(&self.temps, &self.ring, j) {
                        next[j] = true;
                        stack.push(j);
                    }
                };
                if x > 0 {
                    visit(i - 1);
                }
                if x + 1 < w {
                    visit(i + 1);
                }
                if y > 0 {
                    visit(i - w);
                }
                if y + 1 < h {
                    visit(i + w);
                }
            }
        }
        self.ring = next;

        let mut flips = Vec::new();
        for site in &mut self.sites {
            let warm = self
                .dims
                .index(Pos {
                    x: site.x,
                    y: site.y,
                    z: 0,
                })
                .is_some_and(|i| self.ring[i]);
            if warm != site.warm {
                site.warm = warm;
                flips.push((site.id.0, warm));
            }
        }
        RingRead {
            old_radius,
            new_radius: self.ring_radius(),
            flips,
        }
    }

    /// The ring's cells, connected to the furnace, in reading order.
    pub fn ring_cells(&self) -> Vec<Pos> {
        let w = self.dims.w;
        self.ring
            .iter()
            .enumerate()
            .filter(|&(_, &r)| r)
            .map(|(i, _)| cell_pos(w, i))
            .collect()
    }

    /// The ring's largest Chebyshev distance from the furnace, in tiles. It is 0 when the ring is
    /// the furnace's own tile, and when there is no ring (a furnace at or below the threshold).
    pub fn ring_radius(&self) -> u16 {
        let w = self.dims.w;
        self.ring
            .iter()
            .enumerate()
            .filter(|&(_, &r)| r)
            .map(|(i, _)| {
                let p = cell_pos(w, i);
                p.x.abs_diff(self.furnace.x)
                    .max(p.y.abs_diff(self.furnace.y))
            })
            .max()
            .unwrap_or(0)
    }

    /// The ring cells that have an open four-neighbour outside the ring: the
    /// rim where cleared ground meets the cold. A wall is not a cold
    /// neighbour. Reading order.
    pub fn edge_cells(&self, surface: &Surface) -> Vec<Pos> {
        let (w, h) = (usize::from(self.dims.w), usize::from(self.dims.h));
        let cold_open = |j: usize| !self.ring[j] && !surface.solid.get(j).copied().unwrap_or(true);
        self.ring_cells()
            .into_iter()
            .filter(|p| {
                let (x, y) = (usize::from(p.x), usize::from(p.y));
                let i = x + w * y;
                (x > 0 && cold_open(i - 1))
                    || (x + 1 < w && cold_open(i + 1))
                    || (y > 0 && cold_open(i - w))
                    || (y + 1 < h && cold_open(i + w))
            })
            .collect()
    }

    /// The melted core, which the settlement screen draws as bare ground: the ring cells above 0
    /// degrees C that are connected to the furnace through cells above 0. The ring starts at -10,
    /// so it also holds cells that are still below freezing. May be empty. Reading order.
    pub fn melted_cells(&self) -> Vec<Pos> {
        let (w, h) = (usize::from(self.dims.w), usize::from(self.dims.h));
        let mut melted = vec![false; self.ring.len()];
        let warm = |i: usize| self.ring[i] && self.temps[i] > 0;
        if let Some(start) = self.index(self.furnace)
            && warm(start)
        {
            melted[start] = true;
            let mut stack = vec![start];
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                let mut visit = |j: usize| {
                    if !melted[j] && warm(j) {
                        melted[j] = true;
                        stack.push(j);
                    }
                };
                if x > 0 {
                    visit(i - 1);
                }
                if x + 1 < w {
                    visit(i + 1);
                }
                if y > 0 {
                    visit(i - w);
                }
                if y + 1 < h {
                    visit(i + w);
                }
            }
        }
        melted
            .iter()
            .enumerate()
            .filter(|&(_, &m)| m)
            .map(|(i, _)| cell_pos(self.dims.w, i))
            .collect()
    }
}
