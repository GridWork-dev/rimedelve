//! Frozen parties and their markers.
//!
//! A party whose three members are all down freezes, and the ruin keeps it as a marker. The marker
//! must stand where a later party can always reach it and get home again: with every door sealed
//! that is not melted, every ice block closed that is not thawed, and all water liquid (the
//! worst-case set of `rimedelve_world::reach`). If the tile where the party fell is in that set,
//! the marker stands there, and otherwise on the nearest tile that is. A marker is never an
//! obstacle: its tile stays walkable, enemies and parties pass over it, and thermal sight does not
//! show it.

use rimedelve_proto::Event;
use rimedelve_sim::Pos;
use rimedelve_sim::hash::Fnv1a;
use rimedelve_world::reach;

use crate::game::Game;
use crate::ruin_state::FrozenParty;
use crate::rules::PartyKind;

impl Game {
    /// The frozen parties the ruin holds, by id: the ones from earlier descents and, once this
    /// party has frozen, its own. The list also holds parties the player has not found. A view for
    /// the player may count them, but may draw a marker or offer it as a thaw target only where the
    /// party has seen the tile ([`Game::seen`]).
    pub fn markers(&self) -> &[FrozenParty] {
        &self.run.markers
    }

    /// The party has just frozen where it stands (`Outcome::Frozen`): record it as a marker. Only a
    /// descent that a campaign began keeps one. A thaw that was pending is cancelled: the party it
    /// would have brought home stays frozen where it was.
    pub(crate) fn place_marker(&mut self, events: &mut Vec<Event>) {
        if self.run.descent == 0 {
            return;
        }
        for party in &mut self.run.markers {
            party.pending = None;
        }
        let (fell, _) = self.party();
        let opened = self.opened();
        // The way home as this descent has it: a stair that a floor limit walled up is
        // a wall. No marker goes on a stair cell, because a party that steps onto one is
        // carried to its pair.
        let mut limited;
        let level = if self.sealed_stairs.is_empty() {
            &self.level
        } else {
            limited = self.level.clone();
            for &stair in &self.sealed_stairs {
                if let Some(slot) = limited
                    .dims
                    .index(stair)
                    .and_then(|i| limited.solid.get_mut(i))
                {
                    *slot = true;
                }
            }
            &limited
        };
        let mut set = reach::worst_case(level, &opened.doors, &opened.blocks);
        for stair in &self.level.stairs {
            if let Some(slot) = self
                .level
                .dims
                .index(stair.from)
                .and_then(|i| set.get_mut(i))
            {
                *slot = false;
            }
        }
        let placed = reach::place_frozen(level, &set, fell).unwrap_or(fell);
        // Ids are never reused: a descent does not begin once the counter is spent
        // (`DescentError::FrozenIdsExhausted`), so this one is below `u32::MAX`.
        let id = self.run.next_frozen;
        self.run.markers.push(FrozenParty {
            id,
            kind: self.kind,
            pos: placed,
            haul: self.haul(),
            since: self.run.descent,
            pending: None,
        });
        self.run.next_frozen = id.saturating_add(1);
        if placed != fell {
            events.push(Event::FrozenPlaced {
                fell_x: fell.x,
                fell_y: fell.y,
                fell_z: fell.z,
                x: placed.x,
                y: placed.y,
                z: placed.z,
            });
        }
    }

    /// The frozen villager party a `Thaw` at `cell` would take: the oldest (lowest id) of those
    /// standing there that no thaw has claimed yet. A volunteer party's marker is not a rescue
    /// target.
    pub(crate) fn thawable_marker(&self, cell: Pos) -> Option<&FrozenParty> {
        self.run
            .markers
            .iter()
            .filter(|m| m.pos == cell && m.kind == PartyKind::Villagers && m.pending.is_none())
            .min_by_key(|m| m.id)
    }

    /// A `Thaw` took the party at `cell`: it is thawed by this descent and comes home when the
    /// rescuers climb out. Until then it is still a marker in the ruin and its villagers are still
    /// frozen in the pool.
    pub(crate) fn thaw_marker(&mut self, cell: Pos) {
        let Some(id) = self.thawable_marker(cell).map(|m| m.id) else {
            return;
        };
        let descent = self.run.descent;
        if let Some(party) = self.run.markers.iter_mut().find(|m| m.id == id) {
            party.pending = Some(descent);
        }
    }

    /// The rescuers climbed out: every party a thaw of this descent claimed comes
    /// home with them (one `Recovered` event each). The campaign moves the villagers
    /// and the haul when the descent is finished.
    pub(crate) fn recover_thawed(&self, events: &mut Vec<Event>) {
        let members = crate::campaign::PARTY_SIZE;
        for _ in self.run.markers.iter().filter(|m| m.pending.is_some()) {
            events.push(Event::Recovered { members });
        }
    }

    /// The parties this descent has thawed, which come home if the rescuers climb out.
    pub fn thawed_parties(&self) -> Vec<FrozenParty> {
        self.run
            .markers
            .iter()
            .filter(|m| m.pending.is_some())
            .copied()
            .collect()
    }

    /// The marker part of the state hash: a count `u64`, then each marker's bytes in id order. A
    /// game with no marker hashes the count 0.
    pub(crate) fn hash_markers(&self, h: &mut Fnv1a) {
        h.write_u64(u64::try_from(self.run.markers.len()).unwrap_or(u64::MAX));
        for party in &self.run.markers {
            party.hash(h);
        }
    }

    /// The marker standing on `pos`, if any (the oldest, when two stand together).
    pub fn marker_at(&self, pos: Pos) -> Option<&FrozenParty> {
        self.run.markers.iter().find(|m| m.pos == pos)
    }
}
