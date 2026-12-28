//! The first minutes of a campaign, in which the settlement opens part by part.
//!
//! A settlement built with [`Settlement::new_first`] starts with nothing unlocked: only `Tick` and
//! `SetOrder` are offered, and only the woodcutters' sites can be staffed. The `[first]` section
//! of the rules opens the stoker sites, the torchmaker site, the party panel and the first descent
//! at their surface ticks. The tender site opens when the first party comes home. A settlement
//! built with [`Settlement::new`] has everything open from the start.
//!
//! The unlock set is part of the settlement's state (`Settlement::unlocks`, one bit per
//! [`Unlock`]) and of its hash.

use rimedelve_proto::{Job, SurfaceCommand, Unlock};
use rimedelve_world::Surface;

use super::{Settlement, SettlementError};
use crate::rules::Rules;

/// Every unlock, as the bits of `Settlement::unlocks`.
pub const ALL_UNLOCKS: u8 = 0b1_1111;

/// The unlocks the surface clock opens, in the order they arrive.
const TIMED: [Unlock; 4] = [
    Unlock::Stoker,
    Unlock::Torchmaker,
    Unlock::PartyPanel,
    Unlock::FirstDescent,
];

/// The bit an unlock holds in `Settlement::unlocks`.
pub fn unlock_bit(unlock: Unlock) -> u8 {
    match unlock {
        Unlock::Stoker => 1,
        Unlock::Torchmaker => 2,
        Unlock::PartyPanel => 4,
        Unlock::Tender => 8,
        Unlock::FirstDescent => 16,
    }
}

impl Settlement {
    /// A settlement for a new player: the same as [`Settlement::new`] with nothing unlocked, so
    /// only the woodcutters are staffed and only `Tick` and `SetOrder` are offered until the
    /// schedule opens the rest.
    pub fn new_first(rules: &Rules, surface: &Surface) -> Result<Settlement, SettlementError> {
        let mut out = Settlement::new(rules, surface)?;
        out.unlocks = 0;
        out.staff(rules.villagers.start);
        Ok(out)
    }

    /// Whether `unlock` has been given.
    pub fn unlocked(&self, unlock: Unlock) -> bool {
        self.unlocks & unlock_bit(unlock) != 0
    }

    /// Whether everything is open (a settlement from [`Settlement::new`]).
    pub fn all_open(&self) -> bool {
        self.unlocks & ALL_UNLOCKS == ALL_UNLOCKS
    }

    /// Gives an unlock. Returns whether it was new. The caller re-staffs when a job
    /// opened (the campaign does, with the pool's workers).
    pub fn grant(&mut self, unlock: Unlock) -> bool {
        let new = !self.unlocked(unlock);
        self.unlocks |= unlock_bit(unlock);
        new
    }

    /// Whether the sites of `job` can be staffed: the woodcutters always, the others
    /// once their unlock is given.
    pub fn job_open(&self, job: Job) -> bool {
        match job {
            Job::Woodcutter => true,
            Job::Stoker => self.unlocked(Unlock::Stoker),
            Job::Torchmaker => self.unlocked(Unlock::Torchmaker),
            Job::Tender => self.unlocked(Unlock::Tender),
        }
    }

    /// The tick at which the clock opens `unlock`, from `[first]`. `None` for the tender, which
    /// opens when the first party comes home.
    pub fn unlock_tick(rules: &Rules, unlock: Unlock) -> Option<u64> {
        let f = &rules.settlement.first;
        match unlock {
            Unlock::Stoker => Some(u64::from(f.unlock_stoker)),
            Unlock::Torchmaker => Some(u64::from(f.unlock_torchmaker)),
            Unlock::PartyPanel => Some(u64::from(f.party_panel)),
            Unlock::FirstDescent => Some(u64::from(f.first_descent)),
            Unlock::Tender => None,
        }
    }

    /// The unlocks the clock has reached and the player has not been given yet, in the
    /// order they arrive.
    pub fn due_unlocks(&self, rules: &Rules) -> Vec<Unlock> {
        TIMED
            .into_iter()
            .filter(|&u| {
                !self.unlocked(u)
                    && Settlement::unlock_tick(rules, u).is_some_and(|t| self.tick >= t)
            })
            .collect()
    }

    /// Whether the unlocks given so far offer this command. The campaign denies any other: it
    /// costs nothing, changes nothing and gives no event.
    pub fn offers(&self, cmd: &SurfaceCommand) -> bool {
        match cmd {
            // The clock, and the job order, which is how the player assigns the villagers.
            SurfaceCommand::Tick | SurfaceCommand::SetOrder { .. } => true,
            // The upgrade and a direct fast-forward come with the party panel.
            SurfaceCommand::FastForward { .. } | SurfaceCommand::BuyUpgrade { .. } => {
                self.unlocked(Unlock::PartyPanel)
            }
        }
    }
}
