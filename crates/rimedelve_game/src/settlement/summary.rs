//! The summary on return.
//!
//! A [`Summary`] is plain data: public numeric fields, and `lines`, a list of string keys with
//! numbers. No sentence lives here: whoever draws the summary has the text for each key. Fuel is
//! in thousandths of a unit throughout, the line arguments included, so no rounding hides a small
//! waste.
//!
//! It is built in one place, [`Summary::build`], from the descent's report, the campaign as it
//! stands after the return and the log of the away burn. The away burn is the run of surface ticks
//! that stands for the time a descent took; its log holds one [`BurnTick`] per tick.
//!
//! Two equations always hold, and the tests check them:
//! `end - start = produced + credited - burned - tick_waste` and `haul_waste = hauled - credited`.

use rimedelve_proto::Unlock;
use rimedelve_world::SiteId;

use super::first::unlock_bit;
use crate::campaign::{Campaign, DescentReport};
use crate::rules::{PartyKind, Rules};

/// One line of the summary: a string key and numbers (a site is its id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryLine {
    pub key: &'static str,
    pub args: Vec<i64>,
}

/// What one tick of the away burn did to the stock, in thousandths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BurnTick {
    /// The stock when the tick began (above zero: a tick at zero is not run).
    pub fuel_before: u32,
    /// What the working woodcutters made this tick.
    pub made: u64,
    /// The part over the cap that was lost.
    pub wasted: u32,
    /// The stock when the tick ended.
    pub fuel_after: u32,
}

impl BurnTick {
    /// What the furnace actually burned: `before + made - wasted - after`. It is the burn the rules
    /// give (`SettlementRules::burn_per_tick`) unless the stock hit zero, when it is what there was
    /// to burn.
    pub fn burned(&self) -> u64 {
        (u64::from(self.fuel_before) + self.made)
            .saturating_sub(u64::from(self.wasted))
            .saturating_sub(u64::from(self.fuel_after))
    }
}

/// What the away burn measured, handed to [`Summary::build`].
#[derive(Debug, Clone, Copy)]
pub struct Away<'a> {
    /// The hours a descent counts as away (`away_hours`).
    pub hours: u16,
    /// The surface ticks asked for: `away_hours * ticks_per_hour`, or 0 for a descent that never
    /// ended.
    pub ticks_asked: u32,
    /// One entry per tick that ran.
    pub log: &'a [BurnTick],
    /// The stock before the burn began.
    pub stock_start: u32,
    /// The villagers who were down in the ruin during the burn.
    pub workers_away: u16,
}

/// Splits a haul over the cap: the part credited and the part wasted, in thousandths (the haul is
/// added after the burn, capped, and the excess is wasted).
pub fn credit_haul(stock: u32, cap: u32, hauled: u64) -> (u32, u64) {
    let room = u64::from(cap.saturating_sub(stock));
    let credited = hauled.min(room);
    (
        u32::try_from(credited).unwrap_or(u32::MAX),
        hauled - credited,
    )
}

/// The `FuelWasted` events for `waste` thousandths lost over the cap: one event, or several
/// of at most `u32::MAX` each when a haul is bigger than an event can say, so the amounts of
/// the events always add up to the waste the summary holds.
pub fn fuel_wasted_events(waste: u64) -> Vec<rimedelve_proto::SurfaceEvent> {
    let mut left = waste;
    let mut events = Vec::new();
    while left > 0 {
        let milli = u32::try_from(left).unwrap_or(u32::MAX);
        events.push(rimedelve_proto::SurfaceEvent::FuelWasted { milli });
        left -= u64::from(milli);
    }
    events
}

/// The summary of one return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// The hours a descent counts as away, and the whole hours actually run.
    pub away_hours: u16,
    pub hours_run: u32,
    pub ticks_run: u32,
    pub stock_start_milli: u32,
    pub stock_end_milli: u32,
    pub burned_milli: u64,
    pub produced_milli: u64,
    /// Lost over the cap during the burn ticks.
    pub tick_waste_milli: u64,
    /// The gross haul: caches times `fuel_per_cache`, and who brought it.
    pub hauled_milli: u64,
    pub brought_by: PartyKind,
    pub credited_milli: u64,
    /// Lost over the cap when the haul was added.
    pub haul_waste_milli: u64,
    pub fuel_now_milli: u32,
    /// Whole days the fuel would last with the stokers now at work and no new fuel.
    pub days_left: u32,
    /// The burn stopped short: the fuel reached zero (or was zero).
    pub stopped_at_zero: bool,
    /// The burn stopped at zero and the haul lifted the stock above it.
    pub revived_by_haul: bool,
    pub dormant: Vec<SiteId>,
    pub workers_away: u16,
    pub workers_frozen: u16,
    /// Descents since the oldest frozen villager party froze.
    pub frozen_descents: u32,
    pub relics_found: u16,
    pub relics_stock: u32,
    pub lantern_owned: bool,
    pub lantern_price: u32,
    /// What this return opened.
    pub unlocked: Vec<Unlock>,
    pub lines: Vec<SummaryLine>,
}

impl Summary {
    /// Builds the summary of a return from the away burn's log, the descent's report and the
    /// campaign after the return (`c`). Never panics: for a campaign with no settlement the
    /// dormant sites, the relic stock and the lantern are empty, 0 and not owned.
    pub fn build(
        rules: &Rules,
        c: &Campaign,
        away: &Away<'_>,
        report: &DescentReport,
        unlocked: &[Unlock],
    ) -> Summary {
        let s = &rules.settlement;
        let tick_waste: u64 = away.log.iter().map(|t| u64::from(t.wasted)).sum();
        let produced: u64 = away.log.iter().map(|t| t.made).sum();
        let burned: u64 = away.log.iter().map(BurnTick::burned).sum();
        let after_burn = away.log.last().map_or(away.stock_start, |t| t.fuel_after);
        let hauled = u64::from(report.haul.fuel_caches)
            * u64::from(rules.restock.fuel_per_cache)
            * u64::from(s.fuel.unit);
        let (credited, haul_waste) = credit_haul(after_burn, s.cap_milli(), hauled);
        let ticks_run = u32::try_from(away.log.len()).unwrap_or(u32::MAX);
        // Stopped short, or the last tick took the fuel to zero (a burn that asked for nothing
        // stops nowhere).
        let stopped = ticks_run < away.ticks_asked || (away.ticks_asked > 0 && after_burn == 0);
        let fuel_now = after_burn.saturating_add(credited).min(s.cap_milli());
        let set = c.settlement.as_ref();
        let stokers = set.map_or(0, |x| x.working(rimedelve_proto::Job::Stoker));
        let per_day = u64::from(s.burn_per_tick(stokers))
            .saturating_mul(u64::from(s.surface.ticks_per_hour))
            .saturating_mul(24)
            .max(1);
        let cost = c.running_cost();
        let mut out = Summary {
            away_hours: away.hours,
            hours_run: ticks_run / u32::from(s.surface.ticks_per_hour).max(1),
            ticks_run,
            stock_start_milli: away.stock_start,
            stock_end_milli: fuel_now,
            burned_milli: burned,
            produced_milli: produced,
            tick_waste_milli: tick_waste,
            hauled_milli: hauled,
            brought_by: report.kind,
            credited_milli: u64::from(credited),
            haul_waste_milli: haul_waste,
            fuel_now_milli: fuel_now,
            days_left: u32::try_from(u64::from(fuel_now) / per_day).unwrap_or(u32::MAX),
            stopped_at_zero: stopped,
            revived_by_haul: stopped && fuel_now > 0,
            dormant: set.map(|x| x.dormant()).unwrap_or_default(),
            workers_away: away.workers_away,
            workers_frozen: cost.workers_frozen,
            frozen_descents: cost.descents,
            relics_found: report.haul.relics,
            relics_stock: set.map_or(0, |x| x.relics),
            lantern_owned: set.is_some_and(|x| x.lantern),
            lantern_price: u32::from(s.lantern.relics),
            unlocked: unlocked.to_vec(),
            lines: Vec::new(),
        };
        out.lines = out.make_lines();
        out
    }

    /// The lines, in a fixed order. A line that has nothing to say (no waste, no
    /// frozen party, no dormant site) is left out.
    fn make_lines(&self) -> Vec<SummaryLine> {
        let n = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        let line = |key: &'static str, args: Vec<i64>| SummaryLine { key, args };
        let mut lines = vec![
            line(
                "summary.away",
                vec![i64::from(self.away_hours), i64::from(self.hours_run)],
            ),
            line(
                "summary.stock",
                vec![
                    i64::from(self.stock_start_milli),
                    i64::from(self.stock_end_milli),
                ],
            ),
            line("summary.fuel_burned", vec![n(self.burned_milli)]),
            line("summary.fuel_made", vec![n(self.produced_milli)]),
            line(
                "summary.fuel_hauled",
                vec![
                    n(self.hauled_milli),
                    match self.brought_by {
                        PartyKind::Villagers => 0,
                        PartyKind::Volunteers => 1,
                    },
                ],
            ),
            line("summary.fuel_credited", vec![n(self.credited_milli)]),
        ];
        let wasted = self.tick_waste_milli + self.haul_waste_milli;
        if wasted > 0 {
            lines.push(line("summary.fuel_wasted", vec![n(wasted)]));
        }
        lines.push(line(
            "summary.fuel_now",
            vec![i64::from(self.fuel_now_milli), i64::from(self.days_left)],
        ));
        if self.stopped_at_zero {
            lines.push(line(
                "summary.stopped_at_zero",
                vec![i64::from(self.hours_run), i64::from(self.revived_by_haul)],
            ));
        }
        if !self.dormant.is_empty() {
            lines.push(line(
                "summary.dormant",
                self.dormant.iter().map(|id| i64::from(id.0)).collect(),
            ));
        }
        if self.workers_away > 0 {
            lines.push(line(
                "summary.workers_away",
                vec![i64::from(self.workers_away)],
            ));
        }
        if self.workers_frozen > 0 {
            lines.push(line(
                "summary.frozen",
                vec![
                    i64::from(self.workers_frozen),
                    i64::from(self.frozen_descents),
                ],
            ));
        }
        lines.push(line(
            "summary.relics",
            vec![i64::from(self.relics_found), i64::from(self.relics_stock)],
        ));
        lines.push(line(
            "summary.upgrade",
            vec![
                i64::from(self.lantern_owned),
                i64::from(self.relics_stock),
                i64::from(self.lantern_price),
            ],
        ));
        for &u in &self.unlocked {
            lines.push(line("summary.unlocked", vec![i64::from(unlock_bit(u))]));
        }
        lines
    }
}
