//! Game rules: the command/event loop over the simulation.

pub mod campaign;
#[cfg(test)]
mod campaign_dormant_tests;
#[cfg(test)]
mod campaign_first_tests;
#[cfg(test)]
mod campaign_floor_tests;
mod campaign_return;
#[cfg(test)]
mod campaign_return_tests;
#[cfg(test)]
mod campaign_summary_tests;
mod campaign_surface;
#[cfg(test)]
mod campaign_surface_tests;
#[cfg(test)]
mod campaign_tests;
#[cfg(test)]
mod campaign_upgrade_tests;
pub mod distance;
pub mod enemy;
pub mod frozen;
#[cfg(test)]
mod frozen_tests;
pub mod game;
pub mod haul;
#[cfg(test)]
mod haul_tests;
pub mod party;
mod ruin_state;
pub mod rules;
pub mod settlement;
pub mod terrain;
#[cfg(test)]
mod terrain_tests;
#[cfg(test)]
mod testkit;
pub mod thermal;

pub use campaign::{
    Campaign, Content, Descending, DescentError, DescentOptions, DescentReport, FinishError,
    PARTY_SIZE, Pool, ReturnError, ReturnFailure, ReturnStep, Returned, RunningCost, SendError,
    SurfaceContent,
};
pub use enemy::EnemyView;
pub use game::{AMBIENT, Game, GameError, TICKS_PER_STEP, compass_of, parse_script, replay};
pub use haul::{Haul, ItemId, SpotPhase};
pub use party::{Member, Members, Profile, profile, workers_home};
pub use rimedelve_proto::{
    Command, Compass, Event, HitSource, Item, Outcome, Role, ThawDenial, ThawTarget, ThermalDenial,
};
pub use rimedelve_sim::hash::Fnv1a;
pub use rimedelve_sim::{Dims, Facing, Pos, Sim, SimError, Temp};
pub use rimedelve_world::fixtures;
pub use rimedelve_world::{
    GREY_BOX_LEVEL, Level, LevelError, PROVING_LEVEL, SCAFFOLD_LEVEL, SCROLL_TEST_LEVEL,
    check_connectivity, embedded_level, parse_level,
};
pub use ruin_state::{FrozenParty, RuinState, SpotState, restock};
pub use rules::{
    ColdRules, CostRules, EnemyKind, HaulRules, IceRules, LightRules, PartyKind, PartyRules,
    RestockRules, Rules, RulesError, RulesErrorKind, STANDARD_RULES, Strikes, ThawRules,
    ThermalRules, TorchRules, VillagerRules,
};
// The settlement: its commands and events, its rules and its state.
pub use rimedelve_proto::{Job, SurfaceCommand, SurfaceEvent, Unlock, Upgrade};
pub use rules::{
    FirstRules, FuelRules, JobRules, LanternRules, OrderRules, SITE_COUNT, SettlementRules,
    StokerRules, SurfaceRules, TenderRules, TorchmakerRules, WoodcutterRules,
};
pub use settlement::{BurnTick, Settlement, SettlementError, SiteState, Summary, SummaryLine};
pub use terrain::{DoorState, Opened, Terrain, WaterState};
pub use thermal::Contact;
