//! Level parsing and validation.

pub mod fixtures;
pub mod floor;
pub mod ids;
pub mod level;
pub mod reach;
pub mod ruin;
#[cfg(test)]
mod ruin_authored_tests;
#[cfg(test)]
mod ruin_tests;
pub mod surface;

pub use ids::SiteId;
pub use ids::{BlockId, CacheId, DoorId, IdKind, LevelIds, RelicId, SpotId};
pub use level::{
    BOILER_TEMP, GREY_BOX_LEVEL, Level, LevelError, PROVING_LEVEL, SCAFFOLD_LEVEL,
    SCROLL_TEST_LEVEL, Stair, check_connectivity, embedded_level, parse_level,
};
pub use reach::Passable;
pub use rimedelve_sim::{Dims, Facing, Pos, Sim, SimError, Temp};
pub use ruin::{
    Manifest, RUIN_FLOORS, RUIN_IDS, RUIN_MANIFEST, parse_manifest, parse_ruin, ruin_level,
};
pub use surface::{
    SETTLEMENT_IDS, SETTLEMENT_MAP, SiteKind, Surface, SurfaceError, SurfaceLimits, parse_surface,
};
