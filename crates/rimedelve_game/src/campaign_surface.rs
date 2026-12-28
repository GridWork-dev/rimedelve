//! The campaign's settlement: the mode, the content with a surface, and `Campaign::apply`, the
//! wrapper over [`Settlement::apply`] that feeds staffing from the pool.
//!
//! The settlement lives in [`Campaign::settlement`] as plain data. It is optional: a campaign built
//! with [`Campaign::new`] is the ruin alone, with no surface, and one built with
//! [`Campaign::new_settled`] has the settlement around its descents. Staffing is a function of the
//! order and `Pool::workers`, so the campaign re-staffs after every call that moves a villager
//! (`begin_descent`, `finish_descent`, `abandon`) and after every surface command, and the player
//! never has to.

use std::fmt;

use rimedelve_proto::{SurfaceCommand, SurfaceEvent};
use rimedelve_world::Surface;

use crate::campaign::{Campaign, Content, DescentError};
use crate::rules::{PartyKind, Rules};
use crate::settlement::{Bonuses, Settlement, SettlementError};

/// How the campaign ends. Fixed when the campaign starts: nothing changes it. There is one mode;
/// the enum is `non_exhaustive` so that another can be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Mode {
    /// Running out of fuel shrinks the warm ring and never ends the game.
    Standard,
}

impl Mode {
    /// The byte the campaign's state hash holds for the mode.
    pub(crate) fn code(self) -> u8 {
        match self {
            Mode::Standard => 0,
        }
    }
}

/// The content of a campaign with a surface: the rules and the ruin of [`Content`], and the
/// surface map. Borrowed, like `Content`. It is a wrapper rather than a third field of `Content`,
/// so that a campaign without a surface needs no map.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceContent<'a> {
    pub content: Content<'a>,
    pub surface: &'a Surface,
}

impl<'a> Content<'a> {
    /// This content with the surface map of the settlement.
    pub fn with_surface(self, surface: &'a Surface) -> SurfaceContent<'a> {
        SurfaceContent {
            content: self,
            surface,
        }
    }
}

/// Why a surface command was not run. The campaign is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyError {
    /// The campaign has no settlement (it was built with `Campaign::new`).
    NoSettlement,
    /// A party is down the ruin. The surface does not tick then: a descent counts as a flat number
    /// of surface hours away, which the return runs as one burn, so a tick now would count the
    /// time twice.
    DescentOn,
    /// The settlement's staffed flags are not what the pool's workers give in its
    /// order (a campaign rebuilt from data that disagrees with itself).
    StaleStaffing,
    /// The settlement was built on other rules or another map, or its tick
    /// counter cannot advance.
    Settlement(SettlementError),
}

impl From<SettlementError> for ApplyError {
    fn from(e: SettlementError) -> ApplyError {
        ApplyError::Settlement(e)
    }
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::NoSettlement => write!(f, "the campaign has no settlement"),
            ApplyError::DescentOn => write!(f, "a party is down the ruin: the surface waits"),
            ApplyError::StaleStaffing => {
                write!(f, "the staffed sites do not match the villagers at home")
            }
            ApplyError::Settlement(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ApplyError {}

impl Campaign {
    /// A campaign with a settlement: every villager home and staffing the
    /// sites, the fuel at its start, the furnace burning, the ruin untouched,
    /// the mode standard.
    pub fn new_settled(content: &SurfaceContent) -> Result<Campaign, SettlementError> {
        let mut campaign = Campaign::new(&content.content);
        campaign.settlement = Some(Settlement::new(content.content.rules, content.surface)?);
        campaign.restaff();
        Ok(campaign)
    }

    /// Fills the sites from the pool's workers in the settlement's order.
    /// Does nothing without a settlement.
    pub(crate) fn restaff(&mut self) {
        let workers = self.pool.workers();
        if let Some(settlement) = &mut self.settlement {
            settlement.staff(workers);
        }
    }

    /// One surface command on the campaign's settlement. `Tick` and `FastForward` run the clock
    /// and are refused while a party is down. A `SetOrder` or `BuyUpgrade` that is not valid is
    /// denied: it costs nothing and gives no event. A command that fails or is denied leaves the
    /// whole campaign as it was.
    ///
    /// The stored data is checked first: the settlement must be the one built on these rules and
    /// this map, with its sites in id order, and its staffed flags must be exactly what the pool's
    /// workers give ([`ApplyError::StaleStaffing`]). So a campaign put together from its public
    /// fields never runs a tick with the wrong workers.
    pub fn apply(
        &mut self,
        content: &SurfaceContent,
        cmd: SurfaceCommand,
    ) -> Result<Vec<SurfaceEvent>, ApplyError> {
        if self.settlement.is_none() {
            return Err(ApplyError::NoSettlement);
        }
        let clock = matches!(
            cmd,
            SurfaceCommand::Tick | SurfaceCommand::FastForward { .. }
        );
        if clock && self.descending.is_some() {
            return Err(ApplyError::DescentOn);
        }
        self.check_boundary(content)?;
        // A command that is not unlocked yet is denied and costs nothing.
        if !self.offers(&cmd) {
            return Ok(Vec::new());
        }
        let rules = content.content.rules;
        let pending = self.settlement.as_ref().is_some_and(|s| !s.all_open());
        let mut events = match cmd {
            SurfaceCommand::FastForward { ticks } if pending => {
                self.fast_forward_first(content, ticks)?
            }
            _ => match &mut self.settlement {
                Some(s) => s.apply(rules, content.surface, cmd)?,
                None => return Err(ApplyError::NoSettlement),
            },
        };
        if cmd == SurfaceCommand::Tick {
            self.open_due_unlocks(rules, &mut events);
        }
        self.restaff();
        Ok(events)
    }

    /// Checks the stored settlement: built on these rules and this map, its sites in id order,
    /// and its staffed flags exactly what the pool's workers give
    /// ([`ApplyError::StaleStaffing`]). Changes nothing.
    pub(crate) fn check_boundary(&self, content: &SurfaceContent) -> Result<(), ApplyError> {
        let Some(settlement) = &self.settlement else {
            return Err(ApplyError::NoSettlement);
        };
        settlement.check(content.content.rules, content.surface)?;
        if settlement.staffing_for(self.pool.workers())
            != settlement
                .sites
                .iter()
                .map(|s| s.staffed)
                .collect::<Vec<_>>()
        {
            return Err(ApplyError::StaleStaffing);
        }
        Ok(())
    }

    /// What a party of `kind` would get if it left now: the torch percent and the warmth the jobs
    /// and the lantern give, from the sites as they stand, **with the full pool still at home**.
    /// Nothing without a settlement.
    pub fn departure_bonuses(&self, rules: &Rules, kind: PartyKind) -> Bonuses {
        self.settlement
            .as_ref()
            .map_or(Bonuses::NONE, |s| s.departure_bonuses(rules, kind))
    }

    /// [`Campaign::departure_bonuses`] for rules the settlement was built under: other rules are
    /// `WrongContent` and give nothing, so a changed bonus or lantern value (which moves the rules
    /// hash) never builds a party quietly.
    pub fn try_departure_bonuses(
        &self,
        rules: &Rules,
        kind: PartyKind,
    ) -> Result<Bonuses, SettlementError> {
        match &self.settlement {
            None => Ok(Bonuses::NONE),
            Some(s) => {
                s.check_rules(rules)?;
                Ok(s.departure_bonuses(rules, kind))
            }
        }
    }

    /// [`Campaign::try_departure_bonuses`] for `Game::descend`, which reads it before the pool
    /// changes: a failure comes back as a [`DescentError`].
    pub(crate) fn descent_bonuses(
        &self,
        rules: &Rules,
        kind: PartyKind,
    ) -> Result<Bonuses, DescentError> {
        self.try_departure_bonuses(rules, kind)
            .map_err(DescentError::Settlement)
    }
}
