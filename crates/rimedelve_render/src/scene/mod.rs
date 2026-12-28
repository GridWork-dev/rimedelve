//! The scene side of the GPU renderer: the camera over the lattice, kit geometry, the debug
//! dressing (plain boxes for a level's walls and floors), the materials, the lights, the font table
//! and the frame snapshot read from the game. Pure CPU code with no GPU types, so its tests need no
//! graphics card.

pub mod camera;
pub mod follow;
pub mod fontload;
pub mod geometry;
pub mod lights;
pub mod materials;
pub mod math;
pub mod snapshot;
pub mod turn;

pub use camera::GridCamera;
pub use lights::{LightFeed, PointLight, Sky};
pub use snapshot::{Dressing, FrameSnapshot};
