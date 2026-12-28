//! A fixed scenario whose end state is known, so a change to the simulation's rules shows at once.

use crate::grid::{Dims, Pos};
use crate::sim::{Sim, Temp};

/// Steps the golden scenario runs for.
pub const GOLDEN_STEPS: u32 = 64;

/// Hash of the golden scenario after [`GOLDEN_STEPS`] steps.
pub const GOLDEN_HASH: u64 = 0xbb51_d4bf_b4b5_2a22;

const GOLDEN_AMBIENT: Temp = -320;
const GOLDEN_SOURCE: Temp = 640;

/// An 8 x 8 x 1 room with solid borders and one heat source that also gives light.
pub fn golden_scenario() -> Sim {
    let dims = Dims { w: 8, h: 8, d: 1 };
    let mut sim = Sim::with_valid_dims(dims, GOLDEN_AMBIENT);
    // Every position below is a constant inside the 8 x 8 x 1 grid, so the setters cannot fail.
    for i in 0..8u16 {
        for p in [
            Pos { x: i, y: 0, z: 0 },
            Pos { x: i, y: 7, z: 0 },
            Pos { x: 0, y: i, z: 0 },
            Pos { x: 7, y: i, z: 0 },
        ] {
            assert!(sim.set_solid(p, true).is_ok());
        }
    }
    let source = Pos { x: 2, y: 2, z: 0 };
    assert!(sim.set_source(source, Some(GOLDEN_SOURCE)).is_ok());
    sim.relight(&[(source, 6)]);
    sim
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_hash_matches() {
        let mut sim = golden_scenario();
        for _ in 0..GOLDEN_STEPS {
            sim.step();
        }
        assert_eq!(sim.hash(), GOLDEN_HASH);
    }
}
