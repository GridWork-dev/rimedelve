//! Haul and pickups.
//!
//! A fuel cache (`F`) or a relic (`R`) is picked up by walking onto its cell. The party's haul is
//! a count of each; volunteers carry at most `haul.volunteers_fuel_caches` fuel caches and
//! villagers `haul.villagers_fuel_caches`, where 0 means no cap. A relic is never held back. A
//! pickup costs `cost.pickup`, burned with the move that made it. The spot then stays empty for the
//! rest of the descent, and a campaign records it as emptied when the descent has ended.

use rimedelve_proto::{Event, Item};
use rimedelve_sim::Pos;
use rimedelve_sim::hash::Fnv1a;
use rimedelve_world::{CacheId, RelicId};

use crate::game::Game;
use crate::rules::PartyKind;

/// What a party carries: a count of each kind of item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Haul {
    pub fuel_caches: u16,
    pub relics: u16,
}

impl Haul {
    /// Nothing carried.
    pub fn is_empty(self) -> bool {
        self.fuel_caches == 0 && self.relics == 0
    }

    /// Both hauls together; a count never wraps.
    pub fn plus(self, other: Haul) -> Haul {
        Haul {
            fuel_caches: self.fuel_caches.saturating_add(other.fuel_caches),
            relics: self.relics.saturating_add(other.relics),
        }
    }
}

/// One item of the ruin by its stable id. Ordered caches first, then relics, each by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemId {
    Cache(CacheId),
    Relic(RelicId),
}

/// Where a cache or relic spot stands in one descent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotPhase {
    /// Emptied before this descent began: nothing to take.
    Gone,
    /// Still there.
    Present,
    /// Taken in this descent: the party carries it.
    Carried,
}

impl SpotPhase {
    fn code(self) -> u8 {
        match self {
            SpotPhase::Gone => 0,
            SpotPhase::Present => 1,
            SpotPhase::Carried => 2,
        }
    }
}

impl Game {
    /// What the party has picked up in this descent. Items a thawed party brings
    /// home are counted by the campaign, not here.
    pub fn haul(&self) -> Haul {
        let count = |phases: &[SpotPhase]| {
            u16::try_from(phases.iter().filter(|p| **p == SpotPhase::Carried).count())
                .unwrap_or(u16::MAX)
        };
        Haul {
            fuel_caches: count(&self.run.fuel),
            relics: count(&self.run.relics),
        }
    }

    /// Every fuel cache spot of the level in reading order and whether a cache is still there to
    /// take. The list also names spots the party has never seen, so nothing that the player looks
    /// at may be drawn from it.
    pub fn fuel_spots(&self) -> Vec<(Pos, bool)> {
        self.level
            .fuel
            .iter()
            .zip(&self.run.fuel)
            .map(|(&pos, phase)| (pos, *phase == SpotPhase::Present))
            .collect()
    }

    /// Every relic spot of the level in reading order and whether a relic is still
    /// there to take. Like [`Game::fuel_spots`], it is not for a view the player sees.
    pub fn relic_spots(&self) -> Vec<(Pos, bool)> {
        self.level
            .relics
            .iter()
            .zip(&self.run.relics)
            .map(|(&pos, phase)| (pos, *phase == SpotPhase::Present))
            .collect()
    }

    /// The items taken in this descent, by id.
    pub fn taken(&self) -> Vec<ItemId> {
        let mut items: Vec<ItemId> = Vec::new();
        for (id, phase) in self.level.ids.caches.iter().zip(&self.run.fuel) {
            if *phase == SpotPhase::Carried {
                items.push(ItemId::Cache(*id));
            }
        }
        for (id, phase) in self.level.ids.relics.iter().zip(&self.run.relics) {
            if *phase == SpotPhase::Carried {
                items.push(ItemId::Relic(*id));
            }
        }
        items.sort();
        items
    }

    /// The fuel caches this party may carry; `None` means no cap.
    fn fuel_cap(&self) -> Option<u16> {
        let cap = match self.kind {
            PartyKind::Volunteers => self.rules.haul.volunteers_fuel_caches,
            PartyKind::Villagers => self.rules.haul.villagers_fuel_caches,
        };
        (cap > 0).then_some(u16::from(cap))
    }

    /// The party has just arrived on `cell`: take the cache or relic there if it
    /// is present and the cap allows. Returns the price of the pickup in torch units,
    /// which the caller adds to the price of the move. A cache the cap holds back
    /// stays, and `HaulFull` is given each time the party steps onto it.
    pub(crate) fn pick_up(&mut self, cell: Pos, events: &mut Vec<Event>) -> u16 {
        let mut cost = 0;
        if let Some(i) = self.level.fuel.iter().position(|&p| p == cell)
            && self.run.fuel.get(i) == Some(&SpotPhase::Present)
        {
            let carried = self.haul().fuel_caches;
            if self.fuel_cap().is_some_and(|cap| carried >= cap) {
                events.push(Event::HaulFull {
                    item: Item::FuelCache,
                });
            } else if let Some(phase) = self.run.fuel.get_mut(i) {
                *phase = SpotPhase::Carried;
                events.push(Event::PickedUp {
                    item: Item::FuelCache,
                });
                cost += self.rules.cost.pickup;
            }
        }
        if let Some(i) = self.level.relics.iter().position(|&p| p == cell)
            && let Some(phase) = self.run.relics.get_mut(i)
            && *phase == SpotPhase::Present
        {
            *phase = SpotPhase::Carried;
            events.push(Event::PickedUp { item: Item::Relic });
            cost += self.rules.cost.pickup;
        }
        cost
    }

    /// The haul part of the state hash: a count `u64` of spot entries, then the cache spots and
    /// then the relic spots, each kind in stable-id order (an id file need not keep reading
    /// order): its kind (0 cache, 1 relic), its stable id (`u16`) and its phase (0 gone, 1
    /// present, 2 carried). A level with no `F` or `R` hashes the count 0 and nothing else.
    pub(crate) fn hash_haul(&self, h: &mut Fnv1a) {
        let total = self.run.fuel.len().saturating_add(self.run.relics.len());
        h.write_u64(u64::try_from(total).unwrap_or(u64::MAX));
        let mut caches: Vec<(u16, u8)> = self
            .level
            .ids
            .caches
            .iter()
            .zip(&self.run.fuel)
            .map(|(id, phase)| (id.0, phase.code()))
            .collect();
        caches.sort_unstable();
        for (id, phase) in caches {
            h.write_u8(0);
            h.write_u16(id);
            h.write_u8(phase);
        }
        let mut relics: Vec<(u16, u8)> = self
            .level
            .ids
            .relics
            .iter()
            .zip(&self.run.relics)
            .map(|(id, phase)| (id.0, phase.code()))
            .collect();
        relics.sort_unstable();
        for (id, phase) in relics {
            h.write_u8(1);
            h.write_u16(id);
            h.write_u8(phase);
        }
    }
}
