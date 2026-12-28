//! What the ruin remembers between descents ([`RuinState`]) and what one descent carries beside the
//! sim ([`RunState`]).
//!
//! The types that a campaign keeps are plain data: public fields, lists sorted by id, and no
//! reference to the rules or the level. So a campaign can be copied, compared and hashed. The rules
//! and the level are passed in as [`Content`] where they are needed. Nothing here uses a float, a
//! hash map or a clock, so the same input always gives the same result.

use rimedelve_sim::Pos;
use rimedelve_sim::hash::Fnv1a;
use rimedelve_world::{BlockId, CacheId, DoorId, Level, RelicId, SpotId};

use crate::campaign::Content;
use crate::haul::{Haul, SpotPhase};
use crate::rules::PartyKind;

/// One cache, relic or enemy spot between descents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotState {
    /// Whether the cache, relic or enemy is there at the start of the next descent.
    pub present: bool,
    /// The number of the descent that emptied it (0 while it is present). Restock
    /// refills the oldest first.
    pub emptied_at: u32,
}

impl SpotState {
    /// A spot that has never been emptied.
    pub const PRESENT: SpotState = SpotState {
        present: true,
        emptied_at: 0,
    };

    fn emptied(at: u32) -> SpotState {
        SpotState {
            present: false,
            emptied_at: at,
        }
    }
}

/// A party that froze in the ruin, kept as a marker. A villager party can be rescued. A volunteer
/// party cannot: its marker is cleared when the next descent begins, and its haul is lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrozenParty {
    /// Stable for the campaign: ids are never reused (a `u32` counter; no descent
    /// begins once it is spent, `DescentError::FrozenIdsExhausted`).
    pub id: u32,
    pub kind: PartyKind,
    pub pos: Pos,
    pub haul: Haul,
    /// The number of the descent in which it froze.
    pub since: u32,
    /// The number of the descent whose rescuers thawed it, until they climb out.
    pub pending: Option<u32>,
}

/// Everything the ruin keeps between descents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuinState {
    /// Descents finished so far; the next one is number `descents + 1`.
    pub descents: u32,
    /// Doors melted for good, by id, sorted.
    pub melted: Vec<DoorId>,
    /// Ice blocks thawed for good, by id, sorted.
    pub thawed_blocks: Vec<BlockId>,
    pub caches: Vec<(CacheId, SpotState)>,
    pub relics: Vec<(RelicId, SpotState)>,
    pub enemies: Vec<(SpotId, SpotState)>,
    /// Sorted by id.
    pub frozen: Vec<FrozenParty>,
    /// The id the next frozen party takes; `u32::MAX` means the ids are spent.
    pub next_frozen: u32,
    /// The cells seen in any earlier descent, in `Dims::index` order. They start the next descent
    /// as seen.
    pub seen: Vec<bool>,
}

impl RuinState {
    /// A ruin nobody has entered: every spot present, nothing seen or melted.
    pub fn new(content: &Content) -> RuinState {
        let level = content.ruin;
        let cells = usize::try_from(level.dims.len()).unwrap_or(0);
        let mut state = RuinState {
            descents: 0,
            melted: Vec::new(),
            thawed_blocks: Vec::new(),
            caches: level
                .ids
                .caches
                .iter()
                .map(|&id| (id, SpotState::PRESENT))
                .collect(),
            relics: level
                .ids
                .relics
                .iter()
                .map(|&id| (id, SpotState::PRESENT))
                .collect(),
            enemies: level
                .ids
                .spots
                .iter()
                .map(|&id| (id, SpotState::PRESENT))
                .collect(),
            frozen: Vec::new(),
            next_frozen: 0,
            seen: vec![false; cells],
        };
        state.sort();
        state
    }

    /// Puts every list back in id order and drops a repeated id (the first wins).
    pub(crate) fn sort(&mut self) {
        self.melted.sort();
        self.melted.dedup();
        self.thawed_blocks.sort();
        self.thawed_blocks.dedup();
        self.caches.sort_by_key(|(id, _)| *id);
        self.caches.dedup_by_key(|(id, _)| *id);
        self.relics.sort_by_key(|(id, _)| *id);
        self.relics.dedup_by_key(|(id, _)| *id);
        self.enemies.sort_by_key(|(id, _)| *id);
        self.enemies.dedup_by_key(|(id, _)| *id);
        self.frozen.sort_by_key(|f| f.id);
    }

    /// Whether the spot of `id` is present. An id that the state does not list
    /// counts as present.
    pub(crate) fn present<I: Ord + Copy>(spots: &[(I, SpotState)], id: I) -> bool {
        spots
            .binary_search_by_key(&id, |(i, _)| *i)
            .ok()
            .and_then(|at| spots.get(at))
            .is_none_or(|(_, s)| s.present)
    }

    /// Marks the spot of `id` emptied by descent `at`; an unlisted id is added.
    pub(crate) fn empty<I: Ord + Copy>(spots: &mut Vec<(I, SpotState)>, id: I, at: u32) {
        match spots.binary_search_by_key(&id, |(i, _)| *i) {
            Ok(i) => {
                if let Some(slot) = spots.get_mut(i) {
                    slot.1 = SpotState::emptied(at);
                }
            }
            Err(i) => spots.insert(i, (id, SpotState::emptied(at))),
        }
    }

    /// The phase of every cache spot at the start of a descent, in the order of the
    /// level's own ids. An id with no entry here is present.
    pub(crate) fn cache_phases(&self, level: &Level) -> Vec<SpotPhase> {
        level
            .ids
            .caches
            .iter()
            .map(|&id| phase(RuinState::present(&self.caches, id)))
            .collect()
    }

    /// The same for the relic spots.
    pub(crate) fn relic_phases(&self, level: &Level) -> Vec<SpotPhase> {
        level
            .ids
            .relics
            .iter()
            .map(|&id| phase(RuinState::present(&self.relics, id)))
            .collect()
    }

    /// The hash of everything the ruin keeps (FNV-1a, little endian, lists in id
    /// order), so two ruins that differ in any field differ here.
    pub fn hash(&self) -> u64 {
        let mut h = Fnv1a::new();
        write_u32(&mut h, self.descents);
        h.write_u64(len(self.melted.len()));
        for id in &self.melted {
            h.write_u16(id.0);
        }
        h.write_u64(len(self.thawed_blocks.len()));
        for id in &self.thawed_blocks {
            h.write_u16(id.0);
        }
        hash_spots(&mut h, self.caches.iter().map(|(id, s)| (id.0, *s)));
        hash_spots(&mut h, self.relics.iter().map(|(id, s)| (id.0, *s)));
        hash_spots(&mut h, self.enemies.iter().map(|(id, s)| (id.0, *s)));
        h.write_u64(len(self.frozen.len()));
        for party in &self.frozen {
            party.hash(&mut h);
        }
        write_u32(&mut h, self.next_frozen);
        h.write_u64(len(self.seen.len()));
        for chunk in self.seen.chunks(8) {
            let mut byte = 0_u8;
            for (bit, seen) in chunk.iter().enumerate() {
                if *seen {
                    byte |= 1 << bit;
                }
            }
            h.write_u8(byte);
        }
        h.finish()
    }
}

fn phase(present: bool) -> SpotPhase {
    if present {
        SpotPhase::Present
    } else {
        SpotPhase::Gone
    }
}

/// Hashes a `u32` as four bytes, little endian. `Fnv1a` has no writer for this width.
pub(crate) fn write_u32(h: &mut Fnv1a, v: u32) {
    h.write(&v.to_le_bytes());
}

fn len(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

fn hash_spots(h: &mut Fnv1a, spots: impl ExactSizeIterator<Item = (u16, SpotState)>) {
    h.write_u64(len(spots.len()));
    for (id, state) in spots {
        h.write_u16(id);
        h.write_u8(u8::from(state.present));
        write_u32(h, state.emptied_at);
    }
}

impl FrozenParty {
    /// One marker's bytes: id, kind, cell, haul, the descent it froze in, and then 0
    /// if no descent has thawed it, or 1 and the number of the descent that did.
    pub(crate) fn hash(&self, h: &mut Fnv1a) {
        write_u32(h, self.id);
        h.write_u8(match self.kind {
            PartyKind::Villagers => 0,
            PartyKind::Volunteers => 1,
        });
        h.write_u16(self.pos.x);
        h.write_u16(self.pos.y);
        h.write_u16(self.pos.z);
        h.write_u16(self.haul.fuel_caches);
        h.write_u16(self.haul.relics);
        write_u32(h, self.since);
        match self.pending {
            None => h.write_u8(0),
            Some(by) => {
                h.write_u8(1);
                write_u32(h, by);
            }
        }
    }
}

/// Whether `a` is within `radius` tiles (Chebyshev) of `b` on the same floor.
fn near(a: Pos, b: Pos, radius: u16) -> bool {
    a.z / 2 == b.z / 2 && a.x.abs_diff(b.x).max(a.y.abs_diff(b.y)) <= radius
}

/// Refills the spots that the next descent starts with. Nothing is random: the result depends only
/// on the ruin, the rules and the level.
///
/// - Nothing refills within `restock.exclusion` tiles (Chebyshev, same floor) of a stair or a
///   frozen party.
/// - Of the other emptied cache spots, up to `restock.fuel_caches` refill.
/// - Of the other emptied enemy spots, up to `ceil(emptied * enemy_spots_percent / 100)` refill.
///   Here `emptied` counts all emptied enemy spots, also those too close to a stair or a frozen
///   party.
/// - The spots that were emptied first refill first; ties go by spot id.
/// - Relics never refill.
pub fn restock(ruin: &mut RuinState, content: &Content) {
    let level = content.ruin;
    let rules = &content.rules.restock;
    let radius = u16::from(rules.exclusion);
    let frozen: Vec<Pos> = ruin.frozen.iter().map(|f| f.pos).collect();
    let blocked = |pos: Pos| {
        level.stairs.iter().any(|s| near(s.from, pos, radius))
            || frozen.iter().any(|&f| near(f, pos, radius))
    };
    let state_of = |spots: &[(u16, SpotState)], id: u16| -> Option<SpotState> {
        spots
            .binary_search_by_key(&id, |(i, _)| *i)
            .ok()
            .and_then(|at| spots.get(at))
            .map(|(_, s)| *s)
    };

    let caches: Vec<(u16, SpotState)> = ruin.caches.iter().map(|(id, s)| (id.0, *s)).collect();
    let mut free: Vec<(u32, CacheId)> = level
        .ids
        .caches
        .iter()
        .zip(&level.fuel)
        .filter_map(|(&id, &pos)| {
            let state = state_of(&caches, id.0)?;
            (!state.present && !blocked(pos)).then_some((state.emptied_at, id))
        })
        .collect();
    free.sort();
    for &(_, id) in free.iter().take(usize::from(rules.fuel_caches)) {
        if let Ok(at) = ruin.caches.binary_search_by_key(&id, |(i, _)| *i)
            && let Some(slot) = ruin.caches.get_mut(at)
        {
            slot.1 = SpotState::PRESENT;
        }
    }

    let enemies: Vec<(u16, SpotState)> = ruin.enemies.iter().map(|(id, s)| (id.0, *s)).collect();
    let emptied = ruin.enemies.iter().filter(|(_, s)| !s.present).count();
    let want = (u64::try_from(emptied).unwrap_or(u64::MAX) * u64::from(rules.enemy_spots_percent))
        .div_ceil(100);
    let mut free: Vec<(u32, SpotId)> = level
        .ids
        .spots
        .iter()
        .zip(&level.spawns)
        .filter_map(|(&id, &(pos, _))| {
            let state = state_of(&enemies, id.0)?;
            (!state.present && !blocked(pos)).then_some((state.emptied_at, id))
        })
        .collect();
    free.sort();
    let take = usize::try_from(want).unwrap_or(usize::MAX);
    for &(_, id) in free.iter().take(take) {
        if let Ok(at) = ruin.enemies.binary_search_by_key(&id, |(i, _)| *i)
            && let Some(slot) = ruin.enemies.get_mut(at)
        {
            slot.1 = SpotState::PRESENT;
        }
    }
}

/// What one descent keeps for its campaign, inside the [`crate::Game`]. A game with no campaign has
/// [`RunState::open`]: every spot present, nothing frozen, descent number 0.
#[derive(Debug, Clone)]
pub(crate) struct RunState {
    /// The number of this descent (1 for the first); 0 in a game with no campaign.
    pub(crate) descent: u32,
    /// Parallel to `Level::fuel`.
    pub(crate) fuel: Vec<SpotPhase>,
    /// Parallel to `Level::relics`.
    pub(crate) relics: Vec<SpotPhase>,
    /// The enemy spots that spawned an enemy in this descent, by id, sorted: the
    /// ones whose enemy is gone at the end were killed.
    pub(crate) spawned: Vec<SpotId>,
    /// The villagers at home while the descent is on, from the pool when it began;
    /// `None` in a game with no campaign.
    pub(crate) workers: Option<u16>,
    /// The frozen parties the ruin holds, from the ruin state when the descent began,
    /// plus the one this descent freezes, by id. Hashed.
    pub(crate) markers: Vec<FrozenParty>,
    /// The id the next frozen party takes. Hashed for a campaign descent.
    pub(crate) next_frozen: u32,
    /// What the campaign's state hashed to when this descent began: the token that
    /// binds the game to the descent that issued it (`Campaign::finish_descent`). An
    /// input, not state: it is not in the state hash.
    pub(crate) origin: u64,
    /// The settlement's descent attempt when this game was made: a game given up with `abandon` is
    /// refused later even when a replacement began from the same inputs. 0 for a campaign with no
    /// settlement. An input, not state: it is not in the state hash.
    pub(crate) attempt: u32,
}

impl RunState {
    /// Every cache and relic present and an enemy at every spot, for a game with no
    /// campaign.
    pub(crate) fn open(level: &Level) -> RunState {
        RunState {
            descent: 0,
            fuel: vec![SpotPhase::Present; level.fuel.len()],
            relics: vec![SpotPhase::Present; level.relics.len()],
            spawned: level.ids.spots.clone(),
            workers: None,
            markers: Vec::new(),
            next_frozen: 0,
            origin: 0,
            attempt: 0,
        }
    }
}
