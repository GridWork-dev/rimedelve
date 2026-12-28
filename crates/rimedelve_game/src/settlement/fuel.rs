//! The fuel clock: the surface tick, the fuel step and the fast-forward.
//!
//! One surface tick, in this order:
//!
//! 1. a sim built from the stored temperatures runs `sim_ticks_per_tick` ticks,
//!    with the furnace held at the temperature the fuel gave at the tick's start;
//! 2. the fuel steps (below), reading the sites' flags as the last tick's ring
//!    left them;
//! 3. when the furnace went out in step 2, its tile takes the ember's temperature
//!    at once;
//! 4. the ring is read from the temperatures and the sites wake or sleep.
//!
//! The fuel step counts in whole thousandths of a unit. With fuel above 0 at the tick's start it
//! takes `burn_per_hour / ticks_per_hour`, times `(100 - burn_cut_percent * working_stokers)`,
//! divided by 100. It adds `yield_per_tick` for each working woodcutter and holds the result
//! within `0..=cap`; the part over the cap is lost. With fuel at 0 at the tick's start nothing is
//! burned and nothing is made, so woodcutters whose sites are still warm while the ring cools
//! cannot light the furnace again.

use rimedelve_proto::{Job, SurfaceEvent};
use rimedelve_world::Surface;

use super::{Settlement, SettlementError, cell_pos};
use crate::rules::Rules;

impl Settlement {
    /// Advances the surface by one surface tick and appends what happened to `events`, in the
    /// fixed order `Ticked`, `FuelWasted`, `FuelLow`, `FuelZero`, `RingChanged`, then site flips
    /// in id order.
    pub fn advance(
        &mut self,
        rules: &Rules,
        surface: &Surface,
        events: &mut Vec<SurfaceEvent>,
    ) -> Result<(), SettlementError> {
        self.check(rules, surface)?;
        self.advance_checked(rules, surface, events)
    }

    /// One surface tick for a caller that has already made [`Settlement::check`] on these rules and
    /// this map and has changed neither since (a fast-forward, a `Tick` command, the ticks a party
    /// was away). It is the same tick without hashing the rules and every cell of the map again,
    /// which matters because a campaign runs many thousands of ticks.
    pub(crate) fn advance_checked(
        &mut self,
        rules: &Rules,
        surface: &Surface,
        events: &mut Vec<SurfaceEvent>,
    ) -> Result<(), SettlementError> {
        let s = &rules.settlement;
        // A tick counter at the end of its range is refused before anything changes.
        let next_tick = self
            .tick
            .checked_add(1)
            .ok_or(SettlementError::TickOverflow)?;

        // 1. The sim.
        let mut sim = self.build_sim(rules, surface)?;
        for _ in 0..s.surface.sim_ticks_per_tick {
            sim.step();
        }
        let w = self.dims.w;
        for (i, t) in self.temps.iter_mut().enumerate() {
            *t = sim.temp(cell_pos(w, i));
        }
        self.tick = next_tick;
        events.push(SurfaceEvent::Ticked { tick: self.tick });

        // 2. The fuel.
        let before = self.fuel_milli;
        let wasted = self.fuel_step(rules);
        let after = self.fuel_milli;
        if wasted > 0 {
            events.push(SurfaceEvent::FuelWasted { milli: wasted });
        }
        let low = s.low_milli();
        if before > low && after <= low {
            events.push(SurfaceEvent::FuelLow { milli: after });
        }
        if before > 0 && after == 0 {
            events.push(SurfaceEvent::FuelZero);
        }

        // 3. The furnace tile follows the fuel at once.
        if (before > 0) != (after > 0) {
            self.sync_furnace(rules);
        }

        // 4. The ring and the sites.
        let read = self.read_ring(rules);
        if read.old_radius != read.new_radius {
            events.push(SurfaceEvent::RingChanged {
                radius: read.new_radius,
            });
        }
        for (site, warm) in read.flips {
            events.push(if warm {
                SurfaceEvent::SiteWoke { site }
            } else {
                SurfaceEvent::SiteDormant { site }
            });
        }
        Ok(())
    }

    /// Runs up to `ticks` surface ticks, stopping after the tick that takes
    /// the fuel to zero, or at once when it is already zero. Returns how many
    /// ticks ran. The events are those the single ticks would give. A run that
    /// would carry the tick counter past its range is `TickOverflow` before the first
    /// tick, so a refused run changes nothing.
    pub fn run_ticks(
        &mut self,
        rules: &Rules,
        surface: &Surface,
        ticks: u32,
        events: &mut Vec<SurfaceEvent>,
    ) -> Result<u32, SettlementError> {
        self.check(rules, surface)?;
        if self.tick.checked_add(u64::from(ticks)).is_none() {
            return Err(SettlementError::TickOverflow);
        }
        let mut ran = 0;
        while ran < ticks && self.fuel_milli > 0 {
            self.advance_checked(rules, surface, events)?;
            ran += 1;
        }
        Ok(ran)
    }

    /// Sets the fuel (capped) and makes the furnace tile read the matching
    /// source temperature now. The part over the cap is returned as wasted.
    pub fn set_fuel_milli(&mut self, rules: &Rules, milli: u32) -> u32 {
        let cap = rules.settlement.cap_milli();
        let was_burning = self.fuel_milli > 0;
        self.fuel_milli = milli.min(cap);
        if was_burning != (self.fuel_milli > 0) {
            self.sync_furnace(rules);
        }
        milli.saturating_sub(cap)
    }

    /// The fuel step of a tick. Returns the thousandths wasted over the cap.
    fn fuel_step(&mut self, rules: &Rules) -> u32 {
        if self.fuel_milli == 0 {
            return 0;
        }
        let s = &rules.settlement;
        let burn = i64::from(s.burn_per_tick(self.working(Job::Stoker)));
        let made =
            i64::try_from(s.yield_per_tick(self.working(Job::Woodcutter))).unwrap_or(i64::MAX);
        let cap = i64::from(s.cap_milli());
        let raw = i64::from(self.fuel_milli) + made - burn;
        self.fuel_milli = u32::try_from(raw.clamp(0, cap)).unwrap_or(0);
        u32::try_from((raw - cap).max(0)).unwrap_or(u32::MAX)
    }
}
