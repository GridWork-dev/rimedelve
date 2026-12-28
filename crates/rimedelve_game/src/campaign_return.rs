//! Coming home from a descent, and the first ten minutes: the start of a campaign from
//! [`Campaign::new_first`], in which the jobs, the party panel and the first descent open one after
//! another.
//!
//! [`Campaign::return_home`] takes a finished descent back in a fixed order:
//!
//! 1. the away burn runs, `away_hours * ticks_per_hour` surface ticks, **with the party still down
//!    the ruin**, so only the villagers who stayed home are at the sites; it stops at once if the
//!    fuel reaches zero;
//! 2. the descent's accounting is made (the ruin's memory and the report), the pool not yet moved;
//! 3. the haul is added to the stock, after the burn; what goes over the cap is wasted, not
//!    credited; the relics go to the relic stock;
//! 4. the party's members come home, a recovered frozen party's with them, and staffing follows (a
//!    party that froze stays out);
//! 5. the first return that brings a party home opens the tender site;
//! 6. the summary is built from what steps 1 to 5 measured.
//!
//! [`Returned::steps`] records the burn, the haul and the way home with the pool as it stood after
//! each, so a test can check the order from the state. A party that froze has no haul and does not
//! come home, so the burn alone moves the fuel. A game that will be refused is refused before the
//! burn, and handed back.

use std::fmt;

use rimedelve_proto::{Job, Outcome, SurfaceCommand, SurfaceEvent, Unlock};

use crate::campaign::{
    Campaign, Content, DescentOptions, DescentReport, FinishError, Pool, SurfaceContent,
};
use crate::game::Game;
use crate::ruin_state::RuinState;
use crate::rules::Rules;
use crate::settlement::summary::{Away, credit_haul, fuel_wasted_events};
use crate::settlement::{BurnTick, Settlement, SettlementError, Summary};

/// One step of a return, in the order it ran, with the pool as it stood after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnStep {
    /// The away burn ran `ticks` ticks, the party still out.
    AwayBurn { ticks: u32, pool: Pool },
    /// The haul was added to the stock: `credited` kept, `wasted` lost over the cap, both in
    /// thousandths. The party's members are not home yet.
    Haul {
        credited: u32,
        wasted: u64,
        pool: Pool,
    },
    /// The party's members came home (or froze, or stayed frozen), and any recovered party
    /// with them.
    PartyHome { pool: Pool },
}

/// What a return gives back: the descent's report, the summary the panel lays out, the
/// away burn's per-tick log the summary was built from, the steps in the order they ran
/// and the surface events of the whole return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Returned {
    pub report: DescentReport,
    pub summary: Summary,
    pub burn: Vec<BurnTick>,
    pub steps: Vec<ReturnStep>,
    pub events: Vec<SurfaceEvent>,
}

/// Why a return was refused. The campaign is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnError {
    /// The campaign has no settlement (it was built with `Campaign::new`).
    NoSettlement,
    /// The settlement's stored data disagrees with the rules, the map or the pool.
    Boundary(crate::campaign::ApplyError),
    /// The game is not the one this campaign sent.
    Finish(FinishError),
    /// The surface refused the burn.
    Settlement(SettlementError),
}

impl fmt::Display for ReturnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReturnError::NoSettlement => write!(f, "the campaign has no settlement"),
            ReturnError::Boundary(e) => e.fmt(f),
            ReturnError::Finish(e) => write!(f, "the game was refused: {e:?}"),
            ReturnError::Settlement(e) => e.fmt(f),
        }
    }
}

/// A refused return: the reason, and the game handed back so the caller still has the
/// descent (return it later, or drop it and call `Campaign::abandon`). The campaign is as it
/// was. The game is `None` only if the campaign refused it after the burn, which the check
/// before the burn rules out.
pub struct ReturnFailure {
    pub error: ReturnError,
    pub game: Option<Box<Game>>,
}

impl fmt::Debug for ReturnFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReturnFailure")
            .field("error", &self.error)
            .field("game", &self.game.as_ref().map(|_| "handed back"))
            .finish()
    }
}

impl fmt::Display for ReturnFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for ReturnFailure {}

impl Campaign {
    /// A campaign for the first ten minutes: [`Campaign::new_settled`] with nothing unlocked.
    pub fn new_first(content: &SurfaceContent) -> Result<Campaign, SettlementError> {
        let mut campaign = Campaign::new(&content.content);
        campaign.settlement = Some(Settlement::new_first(
            content.content.rules,
            content.surface,
        )?);
        campaign.restaff();
        Ok(campaign)
    }

    /// The first descent's options from `[first]`: the torch at `torch_percent` of the one the
    /// jobs build, the floors up to `floor_limit`, and the first `enemy_spots` present enemy spots
    /// of those floors in id order.
    pub fn first_descent_options(&self, content: &Content) -> DescentOptions {
        let f = &content.rules.settlement.first;
        let top = 2 * (u16::from(f.floor_limit).max(1) - 1);
        let level = content.ruin;
        let mut spots: Vec<_> = level
            .spawns
            .iter()
            .zip(&level.ids.spots)
            .filter(|((pos, _), id)| pos.z <= top && RuinState::present(&self.ruin.enemies, **id))
            .map(|(_, id)| *id)
            .collect();
        spots.sort();
        spots.truncate(usize::from(f.enemy_spots));
        DescentOptions {
            torch_percent: f.torch_percent,
            enemy_spots: Some(spots),
            floor_limit: Some(f.floor_limit),
        }
    }

    /// Whether the next descent is the campaign's first: the tender is not open yet and no
    /// descent has ended. A campaign built with `new_settled` has everything open and has no
    /// first descent.
    pub fn is_first_descent(&self) -> bool {
        self.ruin.descents == 0
            && self
                .settlement
                .as_ref()
                .is_some_and(|s| !s.unlocked(Unlock::Tender))
    }

    /// The options a descent is built with: the `[first]` options for the first descent, whatever
    /// the caller passes, and the caller's otherwise.
    pub(crate) fn effective_options(
        &self,
        content: &Content,
        asked: DescentOptions,
    ) -> DescentOptions {
        if self.is_first_descent() {
            self.first_descent_options(content)
        } else {
            asked
        }
    }

    /// Takes the finished descent home in the order the module docs give. The game must be the
    /// one `begin_descent` made. A refusal hands the game back ([`ReturnFailure`]) and changes
    /// nothing in the campaign.
    pub fn return_home(
        &mut self,
        content: &SurfaceContent,
        game: Game,
    ) -> Result<Returned, ReturnFailure> {
        let refuse = |error: ReturnError, game: Game| ReturnFailure {
            error,
            game: Some(Box::new(game)),
        };
        if self.settlement.is_none() {
            return Err(refuse(ReturnError::NoSettlement, game));
        }
        if let Err(e) = self.check_boundary(content) {
            return Err(refuse(ReturnError::Boundary(e), game));
        }
        if let Err(e) = self.check_finish(&game) {
            return Err(refuse(ReturnError::Finish(e), game));
        }
        self.return_flow(content, game)
            .map_err(|(error, game)| ReturnFailure { error, game })
    }

    fn return_flow(
        &mut self,
        content: &SurfaceContent,
        game: Game,
    ) -> Result<Returned, (ReturnError, Option<Box<Game>>)> {
        let rules = content.content.rules;
        let stock_start = self.settlement.as_ref().map_or(0, |s| s.fuel_milli);
        let away_ticks = u32::from(rules.settlement.surface.away_hours)
            * u32::from(rules.settlement.surface.ticks_per_hour);
        let void = game.outcome() == Outcome::Ongoing;
        let workers_away = self.pool.out;
        let mut events = Vec::new();
        let mut burn = Vec::new();
        let mut steps = Vec::new();

        // 1. The away burn, with the party still out. A void descent took no time.
        if !void {
            let ran = match self.run_clock(content, away_ticks, Some(&mut burn), &mut events, None)
            {
                Ok(ran) => ran,
                Err(e) => return Err((ReturnError::Settlement(e), Some(Box::new(game)))),
            };
            let at_zero = self.settlement.as_ref().is_some_and(|s| s.fuel_milli == 0);
            if (ran < away_ticks || at_zero)
                && let Some(s) = &self.settlement
            {
                events.push(SurfaceEvent::FastForwardStopped { at: s.tick });
            }
            steps.push(ReturnStep::AwayBurn {
                ticks: ran,
                pool: self.pool,
            });
        }

        // 2. The accounting: the ruin's memory and the report. The pool has not moved.
        let accounted = self
            .finish_accounting(&content.content, game)
            .map_err(ReturnError::Finish);
        let (report, pool_move) = match accounted {
            Ok(done) => done,
            Err(error) => return Err((error, None)),
        };

        // 3. The haul after the burn, and the relics.
        if !void && let Some(settlement) = &mut self.settlement {
            let stock = settlement.fuel_milli;
            let hauled = u64::from(report.haul.fuel_caches)
                * u64::from(rules.restock.fuel_per_cache)
                * u64::from(rules.settlement.fuel.unit);
            let (credited, waste) = credit_haul(stock, rules.settlement.cap_milli(), hauled);
            settlement.set_fuel_milli(rules, stock.saturating_add(credited));
            events.extend(fuel_wasted_events(waste));
            settlement.add_relics(report.haul.relics);
            steps.push(ReturnStep::Haul {
                credited,
                wasted: waste,
                pool: self.pool,
            });
        }

        // 4. The party comes home, and staffing follows.
        self.settle_pool(pool_move);
        self.restaff();
        steps.push(ReturnStep::PartyHome { pool: self.pool });

        // 5. The first return that brings a party home opens the tender.
        let mut unlocked = Vec::new();
        if report.outcome == Outcome::Extracted
            && let Some(settlement) = &mut self.settlement
            && settlement.grant(Unlock::Tender)
        {
            events.push(SurfaceEvent::Unlocked {
                unlock: Unlock::Tender,
            });
            unlocked.push(Unlock::Tender);
            self.restaff();
        }

        // 6. The summary.
        let away = Away {
            hours: rules.settlement.surface.away_hours,
            ticks_asked: if void { 0 } else { away_ticks },
            log: &burn,
            stock_start,
            workers_away,
        };
        let summary = Summary::build(rules, self, &away, &report, &unlocked);
        Ok(Returned {
            report,
            summary,
            burn,
            steps,
            events,
        })
    }

    /// Runs up to `ticks` surface ticks one by one, stopping when the fuel is zero, and opens
    /// the unlocks the clock reaches on the way (restaffing at once). `log`, when given, gets
    /// one [`BurnTick`] per tick that ran, and `observe` sees the campaign after each. Returns
    /// how many ran; on an error the settlement is as it was.
    pub(crate) fn run_clock(
        &mut self,
        content: &SurfaceContent,
        ticks: u32,
        log: Option<&mut Vec<BurnTick>>,
        events: &mut Vec<SurfaceEvent>,
        observe: Option<&mut dyn FnMut(&Campaign)>,
    ) -> Result<u32, SettlementError> {
        let saved = self.settlement.clone();
        let result = self.run_clock_inner(content, ticks, log, events, observe);
        if result.is_err() {
            self.settlement = saved;
        }
        result
    }

    fn run_clock_inner(
        &mut self,
        content: &SurfaceContent,
        ticks: u32,
        mut log: Option<&mut Vec<BurnTick>>,
        events: &mut Vec<SurfaceEvent>,
        mut observe: Option<&mut dyn FnMut(&Campaign)>,
    ) -> Result<u32, SettlementError> {
        let rules = content.content.rules;
        let Some(set) = self.settlement.as_ref() else {
            return Ok(0);
        };
        set.check(rules, content.surface)?;
        if set.tick.checked_add(u64::from(ticks)).is_none() {
            return Err(SettlementError::TickOverflow);
        }
        let mut ran = 0;
        while ran < ticks {
            let Some(set) = self.settlement.as_mut() else {
                break;
            };
            let before = set.fuel_milli;
            if before == 0 {
                break;
            }
            // The woodcutters at work as the last tick's ring left them: what this tick makes.
            let made = rules
                .settlement
                .yield_per_tick(set.working(Job::Woodcutter));
            let mark = events.len();
            // The settlement was checked on entry and nothing changes the rules or the map
            // between ticks, so a tick need not hash them again.
            set.advance_checked(rules, content.surface, events)?;
            ran += 1;
            if let Some(l) = log.as_deref_mut() {
                let wasted = events[mark..]
                    .iter()
                    .map(|e| match e {
                        SurfaceEvent::FuelWasted { milli } => *milli,
                        _ => 0,
                    })
                    .fold(0u32, u32::saturating_add);
                l.push(BurnTick {
                    fuel_before: before,
                    made,
                    wasted,
                    fuel_after: set.fuel_milli,
                });
            }
            self.open_due_unlocks(rules, events);
            if let Some(o) = observe.as_deref_mut() {
                o(self);
            }
        }
        Ok(ran)
    }

    /// Gives the unlocks the surface clock has reached, with their events, and
    /// re-staffs: a job that opened takes its villager from the pool at once.
    pub(crate) fn open_due_unlocks(&mut self, rules: &Rules, events: &mut Vec<SurfaceEvent>) {
        let Some(set) = self.settlement.as_mut() else {
            return;
        };
        let due = set.due_unlocks(rules);
        if due.is_empty() {
            return;
        }
        for unlock in due {
            if set.grant(unlock) {
                events.push(SurfaceEvent::Unlocked { unlock });
            }
        }
        self.restaff();
    }

    /// A direct fast-forward on a settlement that still has unlocks to give. It ticks and
    /// stops as `Settlement::apply` does, but one tick at a time, so a job that opens on the
    /// way is staffed for the ticks after it.
    pub(crate) fn fast_forward_first(
        &mut self,
        content: &SurfaceContent,
        ticks: u32,
    ) -> Result<Vec<SurfaceEvent>, SettlementError> {
        let cap = content.content.rules.settlement.surface.max_fast_forward;
        let mut events = Vec::new();
        let ran = self.run_clock(content, ticks.min(cap), None, &mut events, None)?;
        if let Some(s) = &self.settlement
            && (ran < ticks || s.fuel_milli == 0)
        {
            events.push(SurfaceEvent::FastForwardStopped { at: s.tick });
        }
        Ok(events)
    }

    /// Whether the unlocks given so far offer this command. One they do not offer is denied
    /// and costs nothing.
    pub(crate) fn offers(&self, cmd: &SurfaceCommand) -> bool {
        self.settlement.as_ref().is_none_or(|s| s.offers(cmd))
    }
}
