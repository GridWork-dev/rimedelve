//! Integer heat, ice and light simulation. No dependencies, no floating point.

pub mod grid;
pub mod hash;
pub mod sim;
#[cfg(test)]
mod testkit;

pub use grid::{Dims, Facing, Pos};
pub use sim::{Sim, SimError, Temp};
