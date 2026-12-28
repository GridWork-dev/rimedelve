//! Jobs, staffing and priority.
//!
//! The workers are the villagers at home (`Pool::workers`). They fill the sites in priority order,
//! slot 1 first, one villager to a slot; each slot takes the next site of its job in id order, and
//! a slot whose job is not open yet is passed over. A site works only when it is warm and staffed:
//! the villager of a dormant site idles. Staffing follows from the order, the open jobs and the
//! head count alone, so it changes at once when they do, with nothing for the player to do.

use rimedelve_proto::Job;
use rimedelve_world::{SiteId, Surface};

use super::{Settlement, SettlementError};
use crate::rules::{PartyKind, Rules, SITE_COUNT, job_index};

/// What the jobs and the lantern give a party at the moment it leaves. The percents make the torch
/// larger and never raise a price.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bonuses {
    /// Whole percent added to the party's starting torch: each working
    /// torchmaker's share, plus the lantern's once it is bought.
    pub torch_percent: u16,
    /// Warmth added to each member: each working tender's share.
    pub warmth_bonus: u8,
}

impl Bonuses {
    /// No bonus: what a volunteer party gets.
    pub const NONE: Bonuses = Bonuses {
        torch_percent: 0,
        warmth_bonus: 0,
    };

    /// `base * (100 + torch_percent) / 100` in integers, never past what a
    /// `u16` holds. The percents are added to each other first and then to
    /// 100, so 10 and 25 on a base of 120 give `120 * 135 / 100` = 162.
    pub fn torch(self, base: u16) -> u16 {
        let torch = u64::from(base) * (100 + u64::from(self.torch_percent)) / 100;
        u16::try_from(torch).unwrap_or(u16::MAX)
    }
}

impl Settlement {
    /// How many sites of `job` work: they are warm and staffed.
    pub fn working(&self, job: Job) -> u8 {
        count(
            self.sites
                .iter()
                .filter(|s| s.job == job && s.warm && s.staffed),
        )
    }

    /// How many sites of `job` have a villager assigned, warm or not.
    pub fn staffed(&self, job: Job) -> u8 {
        count(self.sites.iter().filter(|s| s.job == job && s.staffed))
    }

    /// How many sites a villager is assigned to.
    pub fn staffed_count(&self) -> usize {
        self.sites.iter().filter(|s| s.staffed).count()
    }

    /// The villagers assigned to a dormant site: at work in name, idle in fact.
    pub fn idle_workers(&self) -> u16 {
        u16::from(count(self.sites.iter().filter(|s| s.staffed && !s.warm)))
    }

    /// The dormant sites (outside the ring), in id order.
    pub fn dormant(&self) -> Vec<SiteId> {
        self.sites
            .iter()
            .filter(|s| !s.warm)
            .map(|s| s.id)
            .collect()
    }

    /// Fills the sites in priority order with `workers` villagers, as described at the top of this
    /// file. When the villagers run out the remaining sites stand empty; villagers beyond the open
    /// sites have no work. The campaign calls this with `Pool::workers()` whenever the pool
    /// changes; `new` staffs the rules' starting villagers.
    pub fn staff(&mut self, workers: u16) {
        let flags = self.staffing_for(workers);
        for (s, staffed) in self.sites.iter_mut().zip(flags) {
            s.staffed = staffed;
        }
    }

    /// The staffed flag of every site, in `sites` order, that [`Settlement::staff`]
    /// gives `workers` villagers. The campaign compares it with the stored flags before it runs a
    /// command and refuses a settlement whose flags differ.
    pub fn staffing_for(&self, workers: u16) -> Vec<bool> {
        let mut flags = vec![false; self.sites.len()];
        let mut taken = [0usize; 4];
        // Villagers assigned so far. A slot whose job is not open yet is passed over without using
        // a villager, so nobody idles at home while an open site stands empty.
        let mut assigned = 0usize;
        for &job in &self.order {
            if assigned >= usize::from(workers) {
                break;
            }
            let k = &mut taken[usize::from(job_index(job))];
            let nth = *k;
            *k += 1;
            if !self.job_open(job) {
                continue;
            }
            let site = self
                .sites
                .iter()
                .enumerate()
                .filter(|(_, s)| s.job == job)
                .nth(nth);
            if let Some((i, _)) = site
                && let Some(flag) = flags.get_mut(i)
            {
                *flag = true;
                assigned += 1;
            }
        }
        flags
    }

    /// Replaces the order when it names every job exactly as often as it has sites; the villagers
    /// staffed stay as many as they were. Returns whether it was taken: a bad order is refused and
    /// changes nothing. A settlement used with other rules or another map is `WrongContent` and
    /// keeps its order.
    pub fn set_order(
        &mut self,
        rules: &Rules,
        surface: &Surface,
        order: [Job; SITE_COUNT],
    ) -> Result<bool, SettlementError> {
        self.check(rules, surface)?;
        let valid = Job::ALL.into_iter().all(|job| {
            order.iter().filter(|&&j| j == job).count()
                == usize::from(rules.settlement.jobs.sites(job))
        });
        if !valid {
            return Ok(false);
        }
        let workers = self.staffed_count();
        self.order = order;
        self.staff(u16::try_from(workers).unwrap_or(u16::MAX));
        Ok(true)
    }

    /// What a party of `kind` gets at the moment it leaves: each working torchmaker's percent and,
    /// once bought, the lantern's, on the torch, and each working tender's warmth on every member.
    /// It reads the sites' flags as they stand, so it is built **with the full pool still at
    /// home**: the caller asks before the pool changes, and a party already built keeps what it
    /// got when the jobs later stand empty. Volunteers get nothing.
    pub fn departure_bonuses(&self, rules: &Rules, kind: PartyKind) -> Bonuses {
        match kind {
            PartyKind::Volunteers => Bonuses::NONE,
            PartyKind::Villagers => {
                let jobs = &rules.settlement.jobs;
                let makers = u16::from(self.working(Job::Torchmaker));
                let lantern = if self.lantern {
                    u16::from(rules.settlement.lantern.torch_percent)
                } else {
                    0
                };
                Bonuses {
                    torch_percent: makers * u16::from(jobs.torchmaker.torch_percent) + lantern,
                    warmth_bonus: jobs
                        .tender
                        .warmth_bonus
                        .saturating_mul(self.working(Job::Tender)),
                }
            }
        }
    }
}

fn count<'a>(sites: impl Iterator<Item = &'a super::SiteState>) -> u8 {
    u8::try_from(sites.count()).unwrap_or(u8::MAX)
}
