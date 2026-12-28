//! The settlement's rules: the `[surface]`, `[fuel]`, `[job NAME]`, `[order]`, `[upgrade lantern]`
//! and `[first]` sections of `assets/data/rules.txt`.
//!
//! The parent module reads the file into sections and hands them to `parse` here. The keys
//! `start`, `cap` and `low` of `[fuel]` count whole units of fuel. The `_milli` methods below turn
//! them into thousandths, and everything the settlement does afterwards is in thousandths.

use rimedelve_proto::Job;
use rimedelve_sim::Temp;
use rimedelve_sim::hash::Fnv1a;
use rimedelve_world::{SiteKind, SurfaceLimits};

use super::{
    POSITIVE, RawSection, RulesError, SIGNED, SectionId, UNSIGNED, bad_value, fixed, percent,
};

/// Thousandths in one unit of fuel: the only value `[fuel] unit` may have.
pub const FUEL_UNIT: u32 = 1000;

/// How many work spots the settlement has (four jobs on seven sites).
pub const SITE_COUNT: usize = 7;

/// The most sim ticks one surface tick may run.
pub const MAX_SIM_TICKS_PER_TICK: u8 = 64;

/// The largest `torch_percent` allowed in `[first]`. It is a percent of the normal torch, so 200
/// doubles it.
const MAX_FIRST_TORCH_PERCENT: u16 = 1000;

pub(super) const SURFACE_KEYS: &[&str] = &[
    "ticks_per_hour",
    "real_ms_per_tick",
    "away_hours",
    "sim_ticks_per_tick",
    "furnace_full",
    "furnace_ember",
    "ring_on",
    "ring_off",
    "vent_gap",
    "max_fast_forward",
];
pub(super) const FUEL_KEYS: &[&str] = &["unit", "start", "burn_per_hour", "cap", "low"];
pub(super) const ORDER_KEYS: &[&str] = &[
    "slot1", "slot2", "slot3", "slot4", "slot5", "slot6", "slot7",
];
pub(super) const LANTERN_KEYS: &[&str] = &["relics", "torch_percent"];
pub(super) const FIRST_KEYS: &[&str] = &[
    "unlock_stoker",
    "unlock_torchmaker",
    "party_panel",
    "first_descent",
    "torch_percent",
    "floor_limit",
    "enemy_spots",
];

/// The keys of a `[job NAME]` section.
pub(super) fn job_keys(job: Job) -> &'static [&'static str] {
    match job {
        Job::Woodcutter => &["sites", "yield_per_tick"],
        Job::Stoker => &["sites", "burn_cut_percent"],
        Job::Torchmaker => &["sites", "torch_percent"],
        Job::Tender => &["sites", "warmth_bonus"],
    }
}

/// `[surface]`: the clock, the furnace's temperatures, the ring's threshold
/// and the map's checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceRules {
    /// Surface ticks in one surface hour.
    pub ticks_per_hour: u16,
    /// Real milliseconds between ticks while the surface runs; read only by
    /// the client's tick feeder, never by the game.
    pub real_ms_per_tick: u16,
    /// Surface hours a descent counts as away.
    pub away_hours: u16,
    /// Sim ticks run for each surface tick (1 to 64).
    pub sim_ticks_per_tick: u8,
    /// The furnace tile's temperature while it burns.
    pub furnace_full: Temp,
    /// Its temperature at zero fuel.
    pub furnace_ember: Temp,
    /// A cell is warm when it is above this.
    pub ring_on: Temp,
    /// A cell already in the ring stays while it is above this. The gap up to `ring_on` is the
    /// stay-in band; with both keys equal there is none.
    pub ring_off: Temp,
    /// Chebyshev tiles: a vent closer than this to the furnace is a map error.
    pub vent_gap: u16,
    /// The most ticks a direct `FastForward` command may run.
    pub max_fast_forward: u32,
}

/// `[fuel]`: some keys count whole units of fuel, some thousandths of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuelRules {
    /// Thousandths in one unit.
    pub unit: u32,
    /// The fuel at the start of a campaign, in units.
    pub start: u32,
    /// What the furnace burns an hour, in thousandths.
    pub burn_per_hour: u32,
    /// The most the furnace stores, in units.
    pub cap: u32,
    /// `FuelLow` is given at or below this, in units; display only.
    pub low: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WoodcutterRules {
    pub sites: u8,
    /// Thousandths of a unit one working woodcutter adds a tick.
    pub yield_per_tick: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StokerRules {
    pub sites: u8,
    /// Whole percent each working stoker cuts the furnace's burn by.
    pub burn_cut_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorchmakerRules {
    pub sites: u8,
    /// Whole percent each working torchmaker adds to a villager party's torch.
    pub torch_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenderRules {
    pub sites: u8,
    /// Warmth each working tender adds to every member of a villager party at departure.
    pub warmth_bonus: u8,
}

/// The four `[job NAME]` sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRules {
    pub woodcutter: WoodcutterRules,
    pub stoker: StokerRules,
    pub torchmaker: TorchmakerRules,
    pub tender: TenderRules,
}

impl JobRules {
    /// How many sites a job has.
    pub fn sites(&self, job: Job) -> u8 {
        match job {
            Job::Woodcutter => self.woodcutter.sites,
            Job::Stoker => self.stoker.sites,
            Job::Torchmaker => self.torchmaker.sites,
            Job::Tender => self.tender.sites,
        }
    }
}

/// `[order]`: the default priority, slot 1 first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderRules {
    pub slots: [Job; SITE_COUNT],
}

/// `[upgrade lantern]`: the one upgrade, bought with relics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanternRules {
    /// Relics the upgrade costs.
    pub relics: u16,
    /// Whole percent it adds to a villager party's torch.
    pub torch_percent: u8,
}

/// `[first]`: the surface ticks at which a new campaign opens its parts, and the options of its
/// first descent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstRules {
    pub unlock_stoker: u32,
    pub unlock_torchmaker: u32,
    pub party_panel: u32,
    pub first_descent: u32,
    /// The first descent's torch as a percent of the normal one.
    pub torch_percent: u16,
    pub floor_limit: u8,
    pub enemy_spots: u8,
}

/// Every settlement section, held by `Rules::settlement`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementRules {
    pub surface: SurfaceRules,
    pub fuel: FuelRules,
    pub jobs: JobRules,
    pub order: OrderRules,
    pub lantern: LanternRules,
    pub first: FirstRules,
}

impl SettlementRules {
    /// Thousandths in `units` of fuel. The loader checks that `cap` fits a `u32` in thousandths and
    /// that `start` and `low` are not above it; a value too large would saturate, not wrap.
    pub fn milli(&self, units: u32) -> u32 {
        units.saturating_mul(self.fuel.unit)
    }

    /// The fuel a campaign starts with, in thousandths.
    pub fn start_milli(&self) -> u32 {
        self.milli(self.fuel.start)
    }

    /// The most the furnace stores, in thousandths.
    pub fn cap_milli(&self) -> u32 {
        self.milli(self.fuel.cap)
    }

    /// The level at or below which `FuelLow` is given, in thousandths.
    pub fn low_milli(&self) -> u32 {
        self.milli(self.fuel.low)
    }

    /// The furnace's burn in one surface tick with `working_stokers` stokers
    /// at work, in thousandths: `burn_per_hour / ticks_per_hour`, then times
    /// `(100 - burn_cut_percent * working_stokers)`, then `/ 100`, in that order
    /// and with whole-number divisions. A cut of 100 or more burns nothing.
    ///
    /// Computed in `u64`, so no value the fields can hold overflows; the result
    /// is at most the base, which is a `u32`. The loader checks that the result
    /// stays at least 1 with every stoker at work and at most the cap.
    pub fn burn_per_tick(&self, working_stokers: u8) -> u32 {
        let base = u64::from(self.fuel.burn_per_hour) / u64::from(self.surface.ticks_per_hour);
        let cut = u64::from(self.jobs.stoker.burn_cut_percent) * u64::from(working_stokers);
        u32::try_from(base * 100u64.saturating_sub(cut) / 100).unwrap_or(u32::MAX)
    }

    /// What the woodcutters at work add in one tick, in thousandths:
    /// `yield_per_tick` for each of them, in `u64`. The loader checks that all the
    /// woodcutter sites together stay within the cap, so the part wasted over the
    /// cap in one tick fits a `u32`.
    pub fn yield_per_tick(&self, working_woodcutters: u8) -> u64 {
        u64::from(self.jobs.woodcutter.yield_per_tick) * u64::from(working_woodcutters)
    }

    /// What the surface map is checked against: the sites of each job and the
    /// vent gap.
    pub fn surface_limits(&self) -> SurfaceLimits {
        SurfaceLimits {
            sites: SiteKind::ALL.map(|k| self.jobs.sites(job_of(k))),
            vent_gap: self.surface.vent_gap,
        }
    }

    /// Feeds every value into `h`, in struct order.
    pub(super) fn write_hash(&self, h: &mut Fnv1a) {
        let s = &self.surface;
        h.write_u16(s.ticks_per_hour);
        h.write_u16(s.real_ms_per_tick);
        h.write_u16(s.away_hours);
        h.write_u8(s.sim_ticks_per_tick);
        h.write_i16(s.furnace_full);
        h.write_i16(s.furnace_ember);
        h.write_i16(s.ring_on);
        h.write_i16(s.ring_off);
        h.write_u16(s.vent_gap);
        h.write_u64(u64::from(s.max_fast_forward));
        let f = &self.fuel;
        for v in [f.unit, f.start, f.burn_per_hour, f.cap, f.low] {
            h.write_u64(u64::from(v));
        }
        let j = &self.jobs;
        h.write_u8(j.woodcutter.sites);
        h.write_u64(u64::from(j.woodcutter.yield_per_tick));
        h.write_u8(j.stoker.sites);
        h.write_u8(j.stoker.burn_cut_percent);
        h.write_u8(j.torchmaker.sites);
        h.write_u8(j.torchmaker.torch_percent);
        h.write_u8(j.tender.sites);
        h.write_u8(j.tender.warmth_bonus);
        for job in self.order.slots {
            h.write_u8(job_index(job));
        }
        h.write_u16(self.lantern.relics);
        h.write_u8(self.lantern.torch_percent);
        let first = &self.first;
        for v in [
            first.unlock_stoker,
            first.unlock_torchmaker,
            first.party_panel,
            first.first_descent,
        ] {
            h.write_u64(u64::from(v));
        }
        h.write_u16(first.torch_percent);
        h.write_u8(first.floor_limit);
        h.write_u8(first.enemy_spots);
    }
}

/// The job a map site of this kind belongs to. `rimedelve_world` has an enum of its own, so it does
/// not depend on `rimedelve_proto`.
pub fn job_of(kind: SiteKind) -> Job {
    match kind {
        SiteKind::Woodcutter => Job::Woodcutter,
        SiteKind::Stoker => Job::Stoker,
        SiteKind::Torchmaker => Job::Torchmaker,
        SiteKind::Tender => Job::Tender,
    }
}

/// A job's place in [`Job::ALL`], for hashing.
pub fn job_index(job: Job) -> u8 {
    match job {
        Job::Woodcutter => 0,
        Job::Stoker => 1,
        Job::Torchmaker => 2,
        Job::Tender => 3,
    }
}

fn surface_rules(section: &RawSection) -> Result<SurfaceRules, RulesError> {
    let ticks_per_hour = section.value("ticks_per_hour", POSITIVE)?;
    let real_ms_per_tick = section.value("real_ms_per_tick", POSITIVE)?;
    let away_hours: u16 = section.value("away_hours", POSITIVE)?;
    let (sim_ticks_per_tick, sim_line): (u8, usize) =
        section.num("sim_ticks_per_tick", POSITIVE)?;
    if sim_ticks_per_tick > MAX_SIM_TICKS_PER_TICK {
        return Err(bad_value(
            sim_line,
            "sim_ticks_per_tick",
            sim_ticks_per_tick,
        ));
    }
    let (furnace_full, full_line): (Temp, usize) = section.num("furnace_full", SIGNED)?;
    let (furnace_ember, ember_line): (Temp, usize) = section.num("furnace_ember", SIGNED)?;
    if furnace_ember >= furnace_full {
        return Err(bad_value(ember_line, "furnace_ember", furnace_ember));
    }
    let (ring_on, _): (Temp, usize) = section.num("ring_on", SIGNED)?;
    let (ring_off, off_line): (Temp, usize) = section.num("ring_off", SIGNED)?;
    // The two thresholds may be equal, which leaves no stay-in band, but `ring_off` is never the
    // higher one.
    if ring_off > ring_on {
        return Err(bad_value(off_line, "ring_off", ring_off));
    }
    // A furnace that cannot reach the threshold never makes a ring.
    if furnace_full <= ring_on {
        return Err(bad_value(full_line, "furnace_full", furnace_full));
    }
    let (max_fast_forward, ff_line): (u32, usize) = section.num("max_fast_forward", POSITIVE)?;
    let away_ticks = u32::from(away_hours) * u32::from(ticks_per_hour);
    if max_fast_forward < away_ticks {
        return Err(bad_value(ff_line, "max_fast_forward", max_fast_forward));
    }
    Ok(SurfaceRules {
        ticks_per_hour,
        real_ms_per_tick,
        away_hours,
        sim_ticks_per_tick,
        furnace_full,
        furnace_ember,
        ring_on,
        ring_off,
        vent_gap: section.value("vent_gap", POSITIVE)?,
        max_fast_forward,
    })
}

fn fuel_rules(section: &RawSection, ticks_per_hour: u16) -> Result<FuelRules, RulesError> {
    // The burn and the yield are thousandths whatever `unit` says, so `unit` must be 1000: any
    // other value would scale the stock, the cap and the low mark but not the burn.
    let (unit, unit_line): (u32, usize) = section.num("unit", POSITIVE)?;
    if unit != FUEL_UNIT {
        return Err(bad_value(unit_line, "unit", unit));
    }
    let start: u32 = section.value("start", UNSIGNED)?;
    let (burn_per_hour, burn_line): (u32, usize) = section.num("burn_per_hour", POSITIVE)?;
    // Under one thousandth a tick the furnace would burn nothing.
    if burn_per_hour < u32::from(ticks_per_hour) {
        return Err(bad_value(burn_line, "burn_per_hour", burn_per_hour));
    }
    let (cap, cap_line): (u32, usize) = section.num("cap", POSITIVE)?;
    if cap < start || cap.checked_mul(unit).is_none() {
        return Err(bad_value(cap_line, "cap", cap));
    }
    let (low, low_line): (u32, usize) = section.num("low", UNSIGNED)?;
    if low > cap {
        return Err(bad_value(low_line, "low", low));
    }
    Ok(FuelRules {
        unit,
        start,
        burn_per_hour,
        cap,
        low,
    })
}

/// The `sites` value of a job and the line it stands on.
fn job_sites(sections: &[RawSection], job: Job) -> Result<(u8, usize), RulesError> {
    section_of(sections, job)?.num("sites", UNSIGNED)
}

fn section_of(sections: &[RawSection], job: Job) -> Result<&RawSection, RulesError> {
    fixed(sections, &SectionId::Job(job))
}

fn job_rules(sections: &[RawSection]) -> Result<JobRules, RulesError> {
    let mut total: u16 = 0;
    let mut last_line = 0;
    for job in Job::ALL {
        let (sites, line) = job_sites(sections, job)?;
        total += u16::from(sites);
        last_line = line;
    }
    // One error, at the last job's `sites` line: the total is what is wrong.
    if usize::from(total) != SITE_COUNT {
        return Err(bad_value(last_line, "sites", total));
    }
    let wood = section_of(sections, Job::Woodcutter)?;
    let stoker = section_of(sections, Job::Stoker)?;
    let torchmaker = section_of(sections, Job::Torchmaker)?;
    let tender = section_of(sections, Job::Tender)?;
    let stoker_sites: u8 = stoker.value("sites", UNSIGNED)?;
    let (burn_cut_percent, cut_line): (u8, usize) = stoker.num("burn_cut_percent", UNSIGNED)?;
    // Every stoker at work together must still leave a burn.
    if u16::from(burn_cut_percent) * u16::from(stoker_sites) >= 100 {
        return Err(bad_value(cut_line, "burn_cut_percent", burn_cut_percent));
    }
    Ok(JobRules {
        woodcutter: WoodcutterRules {
            sites: wood.value("sites", UNSIGNED)?,
            yield_per_tick: wood.value("yield_per_tick", UNSIGNED)?,
        },
        stoker: StokerRules {
            sites: stoker_sites,
            burn_cut_percent,
        },
        torchmaker: TorchmakerRules {
            sites: torchmaker.value("sites", UNSIGNED)?,
            torch_percent: torchmaker.value("torch_percent", UNSIGNED)?,
        },
        tender: TenderRules {
            sites: tender.value("sites", UNSIGNED)?,
            warmth_bonus: tender.value("warmth_bonus", UNSIGNED)?,
        },
    })
}

fn order_rules(section: &RawSection, jobs: &JobRules) -> Result<OrderRules, RulesError> {
    let mut slots = [Job::Woodcutter; SITE_COUNT];
    let mut counts = [0u8; 4];
    for (i, slot) in slots.iter_mut().enumerate() {
        let key = ORDER_KEYS[i];
        let entry = section.entry(key)?;
        let job =
            Job::from_name(&entry.value).ok_or_else(|| bad_value(entry.line, key, &entry.value))?;
        let n = &mut counts[usize::from(job_index(job))];
        *n += 1;
        // Seven slots and seven sites: when no job is named more often than it
        // has sites, every job is named exactly as often.
        if *n > jobs.sites(job) {
            return Err(bad_value(entry.line, key, &entry.value));
        }
        *slot = job;
    }
    Ok(OrderRules { slots })
}

fn lantern_rules(section: &RawSection) -> Result<LanternRules, RulesError> {
    Ok(LanternRules {
        relics: section.value("relics", POSITIVE)?,
        torch_percent: percent(section, "torch_percent")?,
    })
}

fn first_rules(section: &RawSection) -> Result<FirstRules, RulesError> {
    let (torch_percent, line): (u16, usize) = section.num("torch_percent", POSITIVE)?;
    if torch_percent > MAX_FIRST_TORCH_PERCENT {
        return Err(bad_value(line, "torch_percent", torch_percent));
    }
    Ok(FirstRules {
        unlock_stoker: section.value("unlock_stoker", UNSIGNED)?,
        unlock_torchmaker: section.value("unlock_torchmaker", UNSIGNED)?,
        party_panel: section.value("party_panel", UNSIGNED)?,
        first_descent: section.value("first_descent", UNSIGNED)?,
        torch_percent,
        floor_limit: section.value("floor_limit", POSITIVE)?,
        enemy_spots: section.value("enemy_spots", POSITIVE)?,
    })
}

/// What one tick may burn and make, checked together because they meet in the fuel
/// step. With every stoker at work the burn must still be at least 1 (a positive base
/// that rounds to nothing would let the fuel never fall), the base burn must not
/// exceed the cap, and all the woodcutter sites together must not make more than the
/// cap in one tick, so the part wasted over the cap in a tick fits `FuelWasted`.
fn check_fuel_flow(
    sections: &[RawSection],
    surface: &SurfaceRules,
    fuel: &FuelRules,
    jobs: &JobRules,
) -> Result<(), RulesError> {
    let cap_milli = u64::from(fuel.cap) * u64::from(fuel.unit);
    let fuel_section = fixed(sections, &SectionId::Fuel)?;
    let burn_line = fuel_section.entry("burn_per_hour")?.line;
    let base = u64::from(fuel.burn_per_hour) / u64::from(surface.ticks_per_hour);
    let cut = u64::from(jobs.stoker.burn_cut_percent) * u64::from(jobs.stoker.sites);
    let least = base * 100u64.saturating_sub(cut) / 100;
    if least == 0 || base > cap_milli {
        return Err(bad_value(burn_line, "burn_per_hour", fuel.burn_per_hour));
    }
    let made = u64::from(jobs.woodcutter.yield_per_tick) * u64::from(jobs.woodcutter.sites);
    if made > cap_milli {
        let line = section_of(sections, Job::Woodcutter)?
            .entry("yield_per_tick")?
            .line;
        return Err(bad_value(
            line,
            "yield_per_tick",
            jobs.woodcutter.yield_per_tick,
        ));
    }
    Ok(())
}

/// Reads every settlement section out of the file's sections.
pub(super) fn parse(sections: &[RawSection]) -> Result<SettlementRules, RulesError> {
    let surface = surface_rules(fixed(sections, &SectionId::Surface)?)?;
    let fuel = fuel_rules(fixed(sections, &SectionId::Fuel)?, surface.ticks_per_hour)?;
    let jobs = job_rules(sections)?;
    check_fuel_flow(sections, &surface, &fuel, &jobs)?;
    let order = order_rules(fixed(sections, &SectionId::Order)?, &jobs)?;
    let lantern = lantern_rules(fixed(sections, &SectionId::UpgradeLantern)?)?;
    let first = first_rules(fixed(sections, &SectionId::First)?)?;
    Ok(SettlementRules {
        surface,
        fuel,
        jobs,
        order,
        lantern,
        first,
    })
}
