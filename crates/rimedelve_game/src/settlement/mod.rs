//! The settlement on the surface: a furnace that warms a ring of ground around it, fuel that burns
//! down tick by tick, and seven work sites that wake and sleep as the ring reaches and leaves them.
//!
//! [`Settlement`] is plain data: public fields, `Clone`, `PartialEq`, no `Sim`, no `Rules` and no
//! `Surface` inside. No `Sim` lives on between ticks: each surface tick builds one from the map and
//! the stored temperatures, runs `sim_ticks_per_tick` sim ticks, reads the temperatures back and
//! drops it. The settlement's rules read only temperatures, and in the sim temperature never
//! depends on ice, so the ring is the one a long-lived sim would give. Nothing here reads a clock:
//! the surface advances only by [`SurfaceCommand::Tick`] and [`SurfaceCommand::FastForward`].
//!
//! Integers only, no unordered collections, and every stored field is in
//! [`Settlement::hash`].

mod first;
mod fuel;
mod jobs;
mod ring;
pub mod summary;
#[cfg(test)]
mod tests;
mod upgrade;

use std::fmt;

pub use first::{ALL_UNLOCKS, unlock_bit};
pub use jobs::Bonuses;
pub use summary::{BurnTick, Summary, SummaryLine};

use rimedelve_proto::{Job, SurfaceCommand, SurfaceEvent};
use rimedelve_sim::hash::Fnv1a;
use rimedelve_sim::{Dims, Pos, Sim, SimError, Temp};
use rimedelve_world::{SiteId, Surface};

use crate::game::AMBIENT;
use crate::rules::{Rules, SITE_COUNT, job_index, job_of};

/// One work site's state, in `Settlement::sites` (sorted by id).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteState {
    pub id: SiteId,
    pub job: Job,
    pub x: u16,
    pub y: u16,
    /// The tile is in the ring: nothing else makes a site warm.
    pub warm: bool,
    /// A villager is assigned to it ([`Settlement::staff`] sets this from the job order).
    pub staffed: bool,
}

/// The whole state of the settlement, as plain data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    /// The rules this settlement was built under (`Rules::hash`).
    pub rules_hash: u64,
    /// The map it was built on (`Surface::hash`: the walls, vents, sky, stairs,
    /// furnace and every site's place, job and id).
    pub map_hash: u64,
    pub dims: Dims,
    /// The furnace tile.
    pub furnace: Pos,
    /// Surface ticks since the campaign began.
    pub tick: u64,
    /// The furnace's fuel in thousandths of a unit, at most the rules' cap.
    pub fuel_milli: u32,
    /// The job priority, slot 1 first.
    pub order: [Job; SITE_COUNT],
    /// Every cell's temperature in index order `x + w * y`, in sixteenths of a
    /// degree. Starts at the ambient.
    pub temps: Vec<Temp>,
    /// The warm ring: for every cell, whether it is warm and connected to the furnace. It is stored
    /// because a cell already in the ring stays in it at a lower temperature than a new one needs.
    pub ring: Vec<bool>,
    /// The seven sites, sorted by id.
    pub sites: Vec<SiteState>,
    /// The relics the parties brought home and have not spent.
    pub relics: u32,
    /// Whether the deeper lantern is bought.
    pub lantern: bool,
    /// What is open, one bit per `Unlock`. [`Settlement::new`] opens everything,
    /// [`Settlement::new_first`] nothing.
    pub unlocks: u8,
    /// The number of the present descent attempt. A game carries the number it was made with, and
    /// `Campaign::abandon` advances this one, so a game that was given up cannot be brought home in
    /// place of a later one.
    pub attempt: u32,
}

/// Why a settlement could not be built or advanced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettlementError {
    /// The map has `found` sites of a job where the rules say `wanted`.
    SiteCount { job: Job, found: usize, wanted: u8 },
    /// The settlement was built under other rules or on another map than the
    /// ones passed in.
    WrongContent,
    /// `ring_off` is not above the ambient, so the walls would be warm.
    RingBelowAmbient,
    /// The surface tick counter is at the end of its range.
    TickOverflow,
    /// The sim refused the map.
    Sim(SimError),
}

impl fmt::Display for SettlementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettlementError::SiteCount { job, found, wanted } => write!(
                f,
                "the map has {found} {} sites where the rules say {wanted}",
                job.name()
            ),
            SettlementError::WrongContent => {
                write!(f, "the settlement was built on other rules or another map")
            }
            SettlementError::RingBelowAmbient => {
                write!(f, "ring_off is not above the surface's ambient temperature")
            }
            SettlementError::TickOverflow => write!(f, "the surface tick counter cannot advance"),
            SettlementError::Sim(e) => write!(f, "the surface sim refused the map: {e}"),
        }
    }
}

impl std::error::Error for SettlementError {}

impl From<SimError> for SettlementError {
    fn from(e: SimError) -> SettlementError {
        SettlementError::Sim(e)
    }
}

impl Settlement {
    /// A new settlement: the fuel at its start, the furnace burning and every
    /// other cell at the ambient, so the ring grows from the furnace outwards.
    /// The rules' starting villagers staff the sites.
    pub fn new(rules: &Rules, surface: &Surface) -> Result<Settlement, SettlementError> {
        check_content_counts(rules, surface)?;
        let s = &rules.settlement;
        if s.surface.ring_off <= AMBIENT {
            return Err(SettlementError::RingBelowAmbient);
        }
        let cells = usize::from(surface.dims.w) * usize::from(surface.dims.h);
        let mut sites: Vec<SiteState> = surface
            .sites
            .iter()
            .map(|&(p, kind, id)| SiteState {
                id,
                job: job_of(kind),
                x: p.x,
                y: p.y,
                warm: false,
                staffed: false,
            })
            .collect();
        sites.sort_by_key(|site| site.id);
        let mut out = Settlement {
            rules_hash: rules.hash(),
            map_hash: surface.hash(),
            dims: surface.dims,
            furnace: surface.furnace,
            tick: 0,
            fuel_milli: s.start_milli().min(s.cap_milli()),
            order: s.order.slots,
            temps: vec![AMBIENT; cells],
            ring: vec![false; cells],
            sites,
            relics: 0,
            lantern: false,
            unlocks: first::ALL_UNLOCKS,
            attempt: 0,
        };
        out.staff(rules.villagers.start);
        out.sync_furnace(rules);
        out.read_ring(rules);
        Ok(out)
    }

    /// The index of a cell in `temps` and `ring`.
    pub(crate) fn index(&self, p: Pos) -> Option<usize> {
        if p.z != 0 {
            return None;
        }
        self.dims.index(p)
    }

    /// Whether this settlement was built under these rules: the stored rules hash is theirs.
    /// [`Settlement::check`] tests the map as well; this is for a caller that has no map, such as
    /// the start of a descent.
    pub fn check_rules(&self, rules: &Rules) -> Result<(), SettlementError> {
        if self.rules_hash == rules.hash() {
            Ok(())
        } else {
            Err(SettlementError::WrongContent)
        }
    }

    /// Whether this settlement was built on these rules and this map: the rules
    /// hash and the whole map's fingerprint are the ones stored, the stored sites
    /// are the map's (same id, job and place), and the stored vectors fit the map.
    /// The stored sites must also be in strictly ascending id order, as `new` leaves
    /// them: the order decides which site of a job is staffed first, the order of
    /// the site events and the hash, so a permuted copy is refused.
    /// Every command checks this before it changes anything.
    pub(crate) fn check(&self, rules: &Rules, surface: &Surface) -> Result<(), SettlementError> {
        let same_sites = self.sites.len() == surface.sites.len()
            && surface.sites.iter().all(|&(p, kind, id)| {
                self.sites
                    .iter()
                    .any(|s| s.id == id && s.job == job_of(kind) && s.x == p.x && s.y == p.y)
            });
        let cells = usize::from(surface.dims.w) * usize::from(surface.dims.h);
        if self.rules_hash != rules.hash()
            || self.map_hash != surface.hash()
            || self.dims != surface.dims
            || self.furnace != surface.furnace
            || self.temps.len() != cells
            || self.ring.len() != cells
            || !same_sites
            || !self.sites.windows(2).all(|w| w[0].id < w[1].id)
        {
            return Err(SettlementError::WrongContent);
        }
        Ok(())
    }

    /// Applies one surface command. `Tick` and `FastForward` run the clock;
    /// `SetOrder` takes a complete order; `BuyUpgrade` spends relics on the
    /// upgrade and is free and denied without enough. Never panics: a wrong
    /// pairing of settlement, rules and map is an error and changes nothing.
    pub fn apply(
        &mut self,
        rules: &Rules,
        surface: &Surface,
        cmd: SurfaceCommand,
    ) -> Result<Vec<SurfaceEvent>, SettlementError> {
        // Every command, `SetOrder` and `BuyUpgrade` included, validates its content
        // before it mutates anything.
        self.check(rules, surface)?;
        let mut events = Vec::new();
        match cmd {
            // `check` ran at the top of this function.
            SurfaceCommand::Tick => self.advance_checked(rules, surface, &mut events)?,
            SurfaceCommand::FastForward { ticks } => {
                let cap = rules.settlement.surface.max_fast_forward;
                let asked = ticks.min(cap);
                let ran = self.run_ticks(rules, surface, asked, &mut events)?;
                // Stopped short, or standing at zero: say where.
                if ran < ticks || self.fuel_milli == 0 {
                    events.push(SurfaceEvent::FastForwardStopped { at: self.tick });
                }
            }
            SurfaceCommand::SetOrder { order } => {
                if self.set_order(rules, surface, order)? {
                    events.push(SurfaceEvent::OrderSet);
                }
            }
            SurfaceCommand::BuyUpgrade { upgrade } => {
                if self.buy_upgrade(rules, surface, upgrade)? {
                    events.push(SurfaceEvent::UpgradeBought { upgrade });
                }
            }
        }
        Ok(events)
    }

    /// A state hash over every stored field (FNV-1a, little endian, each vector with its length
    /// first): the rules hash and the map hash, the map's size and furnace, the tick, the fuel, the
    /// order, the temperatures, the sites with their flags in id order, the relics, the lantern,
    /// the unlocks, the attempt and the ring. No sim is part of it, so two settlements with equal
    /// fields have equal hashes.
    pub fn hash(&self) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u64(self.rules_hash);
        h.write_u64(self.map_hash);
        h.write_u16(self.dims.w);
        h.write_u16(self.dims.h);
        h.write_u16(self.dims.d);
        h.write_u16(self.furnace.x);
        h.write_u16(self.furnace.y);
        h.write_u16(self.furnace.z);
        h.write_u64(self.tick);
        h.write_u64(u64::from(self.fuel_milli));
        for job in self.order {
            h.write_u8(job_index(job));
        }
        h.write_u64(self.temps.len() as u64);
        for &t in &self.temps {
            h.write_i16(t);
        }
        h.write_u64(self.sites.len() as u64);
        for s in &self.sites {
            h.write_u16(s.id.0);
            h.write_u8(job_index(s.job));
            h.write_u16(s.x);
            h.write_u16(s.y);
            h.write_u8(u8::from(s.warm));
            h.write_u8(u8::from(s.staffed));
        }
        h.write_u64(u64::from(self.relics));
        h.write_u8(u8::from(self.lantern));
        h.write_u8(self.unlocks);
        h.write_u64(u64::from(self.attempt));
        h.write_u64(self.ring.len() as u64);
        for &r in &self.ring {
            h.write_u8(u8::from(r));
        }
        h.finish()
    }

    /// The furnace's source temperature for the current fuel: the full heat while any fuel is
    /// left, the ember at zero.
    fn furnace_temp(&self, rules: &Rules) -> Temp {
        let s = &rules.settlement.surface;
        if self.fuel_milli > 0 {
            s.furnace_full
        } else {
            s.furnace_ember
        }
    }

    /// Makes the furnace tile read its source temperature now, as
    /// `Sim::set_source` does: the tile changes in the tick the fuel does, its
    /// neighbours follow by diffusion.
    pub(crate) fn sync_furnace(&mut self, rules: &Rules) {
        let temp = self.furnace_temp(rules);
        if let Some(i) = self.index(self.furnace)
            && let Some(cell) = self.temps.get_mut(i)
        {
            *cell = temp;
        }
    }

    /// A sim of the surface as it stands: the walls, the vents, the furnace, the stored
    /// temperatures, and light from the furnace (`light.furnace` while fuel is left, `light.ember`
    /// at zero) and from the open-sky tiles (`light.sky`). It holds no ice, because the settlement
    /// stores none. Its hash is a checksum of the surface; the settlement screen draws from the
    /// stored fields instead.
    pub fn sim(&self, rules: &Rules, surface: &Surface) -> Result<Sim, SettlementError> {
        self.check(rules, surface)?;
        let mut sim = self.build_sim(rules, surface)?;
        let furnace_light = if self.fuel_milli > 0 {
            rules.light.furnace
        } else {
            rules.light.ember
        };
        let mut lights: Vec<(Pos, u8)> = vec![(self.furnace, furnace_light)];
        if rules.light.sky > 0 {
            lights.extend(surface.sky.iter().map(|&p| (p, rules.light.sky)));
        }
        sim.relight(&lights);
        Ok(sim)
    }

    /// The sim a tick starts from: the map's walls and vents, every stored temperature, and the
    /// furnace held at its source temperature.
    fn build_sim(&self, rules: &Rules, surface: &Surface) -> Result<Sim, SettlementError> {
        let mut sim = surface.to_sim(AMBIENT)?;
        for (i, &t) in self.temps.iter().enumerate() {
            sim.set_temp(cell_pos(self.dims.w, i), t)?;
        }
        sim.set_source(self.furnace, Some(self.furnace_temp(rules)))?;
        Ok(sim)
    }
}

/// The position of the cell at index `i` of a map `w` tiles wide.
pub(crate) fn cell_pos(w: u16, i: usize) -> Pos {
    let w = usize::from(w).max(1);
    Pos {
        x: u16::try_from(i % w).unwrap_or(0),
        y: u16::try_from(i / w).unwrap_or(0),
        z: 0,
    }
}

/// The map must have the rules' count of sites of each job.
pub(crate) fn check_content_counts(
    rules: &Rules,
    surface: &Surface,
) -> Result<(), SettlementError> {
    for job in Job::ALL {
        let found = surface
            .sites
            .iter()
            .filter(|&&(_, kind, _)| job_of(kind) == job)
            .count();
        let wanted = rules.settlement.jobs.sites(job);
        if found != usize::from(wanted) {
            return Err(SettlementError::SiteCount { job, found, wanted });
        }
    }
    Ok(())
}
