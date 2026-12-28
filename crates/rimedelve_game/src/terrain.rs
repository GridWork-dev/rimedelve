//! The ruin's terrain: doors, water and ice blocks.
//!
//! The sim works out heat, ice and light; this module holds what the game decides from them. A door
//! is `Open`, `Sealed` or `Melted`; water is `Liquid` or `Ice`; an ice block is closed until a
//! `Thaw` opens it for good. Only a ruin descent ([`crate::Game::ruin_descent`]) has this state. In
//! a plain game ([`crate::Game::new`]) the same tiles are open floor.

use std::collections::BTreeMap;

use rimedelve_proto::Event;
use rimedelve_sim::hash::Fnv1a;
use rimedelve_sim::{Pos, Sim};
use rimedelve_world::{BlockId, DoorId, Level};

use crate::rules::Rules;

/// A door's state. `Sealed` is a solid cell in the sim; `Melted` is open for
/// good and the freeze rule never touches it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoorState {
    Open,
    Sealed,
    Melted,
}

/// Water is walkable only as ice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaterState {
    Liquid,
    Ice,
}

/// What a tile is made of beyond wall and floor. `Plain` is any other tile, and every tile of a
/// plain game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terrain {
    Plain,
    Door(DoorState),
    Water(WaterState),
    /// An ice block; `thawed` once a `Thaw` has opened it.
    IceBlock {
        thawed: bool,
    },
}

/// What earlier descents opened for good: the melted doors and the thawed ice blocks, by stable
/// id. A campaign keeps these lists in its [`crate::RuinState`]; without a campaign the caller
/// passes them to [`crate::Game::ruin_descent`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opened {
    pub doors: Vec<DoorId>,
    pub blocks: Vec<BlockId>,
}

#[derive(Debug, Clone, Copy)]
enum Slot {
    Door(usize),
    Water(usize),
    Block(usize),
}

/// The terrain state of one ruin descent; its vectors are parallel to
/// `Level::doors`, `Level::water` and `Level::ice_blocks`.
#[derive(Debug, Clone)]
pub(crate) struct TerrainState {
    pub(crate) doors: Vec<DoorState>,
    pub(crate) water: Vec<WaterState>,
    /// `true` once the block has been thawed.
    pub(crate) blocks: Vec<bool>,
    /// The boiler has been cut by the trigger.
    pub(crate) cut: bool,
    index: BTreeMap<(u16, u16, u16), Slot>,
    /// What the party last saw of each door, water cell and ice block, parallel to
    /// the vectors above. It begins as their state at the start of the descent. A
    /// cell is copied here whenever it is lit (`learn`), so what the map remembers
    /// changes only when the party sees the cell again. The map and
    /// `Game::thaw_target` read it. It is not part of the state hash.
    known_doors: Vec<DoorState>,
    known_water: Vec<WaterState>,
    known_blocks: Vec<bool>,
}

fn key(pos: Pos) -> (u16, u16, u16) {
    (pos.z, pos.y, pos.x)
}

impl TerrainState {
    /// Reads the first state of every door, water cell and ice block from a sim in
    /// which the cold has already settled. A door in `opened` is `Melted`; any other
    /// door is `Sealed` (and solid in `sim`) when its ice has reached
    /// `door_seals_at`, else `Open`. Water is `Ice` from `water_freezes_at` on, else
    /// `Liquid`. A block in `opened` is thawed; the caller has already made the
    /// others solid.
    pub(crate) fn classify(
        level: &Level,
        rules: &Rules,
        sim: &mut Sim,
        opened: &Opened,
    ) -> TerrainState {
        let mut index = BTreeMap::new();
        let mut doors = Vec::with_capacity(level.doors.len());
        for (i, &pos) in level.doors.iter().enumerate() {
            index.insert(key(pos), Slot::Door(i));
            let melted = level
                .ids
                .doors
                .get(i)
                .is_some_and(|id| opened.doors.contains(id));
            doors.push(if melted {
                DoorState::Melted
            } else if sim.ice(pos) >= rules.ice.door_seals_at && sim.set_solid(pos, true).is_ok() {
                DoorState::Sealed
            } else {
                DoorState::Open
            });
        }
        let mut water = Vec::with_capacity(level.water.len());
        for (i, &pos) in level.water.iter().enumerate() {
            index.insert(key(pos), Slot::Water(i));
            water.push(if sim.ice(pos) >= rules.ice.water_freezes_at {
                WaterState::Ice
            } else {
                WaterState::Liquid
            });
        }
        let mut blocks = Vec::with_capacity(level.ice_blocks.len());
        for (i, &pos) in level.ice_blocks.iter().enumerate() {
            index.insert(key(pos), Slot::Block(i));
            blocks.push(
                level
                    .ids
                    .blocks
                    .get(i)
                    .is_some_and(|id| opened.blocks.contains(id)),
            );
        }
        TerrainState {
            known_doors: doors.clone(),
            known_water: water.clone(),
            known_blocks: blocks.clone(),
            doors,
            water,
            blocks,
            cut: false,
            index,
        }
    }

    /// Copies the live state of every door, water cell and ice block that is lit now
    /// into what the party remembers of it. Called after every relight.
    pub(crate) fn learn(&mut self, level: &Level, sim: &Sim) {
        for (i, &pos) in level.doors.iter().enumerate() {
            if sim.light(pos) > 0
                && let (Some(live), Some(known)) = (self.doors.get(i), self.known_doors.get_mut(i))
            {
                *known = *live;
            }
        }
        for (i, &pos) in level.water.iter().enumerate() {
            if sim.light(pos) > 0
                && let (Some(live), Some(known)) = (self.water.get(i), self.known_water.get_mut(i))
            {
                *known = *live;
            }
        }
        for (i, &pos) in level.ice_blocks.iter().enumerate() {
            if sim.light(pos) > 0
                && let (Some(live), Some(known)) =
                    (self.blocks.get(i), self.known_blocks.get_mut(i))
            {
                *known = *live;
            }
        }
    }

    /// What the party last saw at `pos` (see `learn`): the live state where it is
    /// lit, the remembered one elsewhere. `Plain` where there is no terrain.
    pub(crate) fn remembered(&self, pos: Pos) -> Terrain {
        match self.index.get(&key(pos)) {
            Some(&Slot::Door(i)) => self
                .known_doors
                .get(i)
                .map_or(Terrain::Plain, |&s| Terrain::Door(s)),
            Some(&Slot::Water(i)) => self
                .known_water
                .get(i)
                .map_or(Terrain::Plain, |&s| Terrain::Water(s)),
            Some(&Slot::Block(i)) => self
                .known_blocks
                .get(i)
                .map_or(Terrain::Plain, |&thawed| Terrain::IceBlock { thawed }),
            None => Terrain::Plain,
        }
    }

    /// What `pos` is made of.
    pub(crate) fn at(&self, pos: Pos) -> Terrain {
        match self.index.get(&key(pos)) {
            Some(&Slot::Door(i)) => self
                .doors
                .get(i)
                .map_or(Terrain::Plain, |&s| Terrain::Door(s)),
            Some(&Slot::Water(i)) => self
                .water
                .get(i)
                .map_or(Terrain::Plain, |&s| Terrain::Water(s)),
            Some(&Slot::Block(i)) => self
                .blocks
                .get(i)
                .map_or(Terrain::Plain, |&thawed| Terrain::IceBlock { thawed }),
            None => Terrain::Plain,
        }
    }

    /// Whether `pos` is liquid water: nobody may stand there.
    pub(crate) fn is_liquid(&self, pos: Pos) -> bool {
        self.at(pos) == Terrain::Water(WaterState::Liquid)
    }

    /// The freeze rule, run in every turn after the sim's ticks: an `Open` door
    /// whose cell's ice has reached `door_seals_at` seals, and a `Liquid` cell at
    /// `water_freezes_at` freezes; an `Ice` cell at or below `water_thaws_at` goes
    /// back to water. A door does not seal and ice does not thaw while someone
    /// stands on the cell (`occupied`). The events come in reading order
    /// `(z, y, x)`.
    pub(crate) fn freeze(
        &mut self,
        level: &Level,
        rules: &Rules,
        sim: &mut Sim,
        occupied: impl Fn(Pos) -> bool,
        events: &mut Vec<Event>,
    ) {
        let mut found: Vec<(Pos, Event)> = Vec::new();
        for (state, &pos) in self.doors.iter_mut().zip(&level.doors) {
            if *state == DoorState::Open
                && sim.ice(pos) >= rules.ice.door_seals_at
                && !occupied(pos)
                && sim.set_solid(pos, true).is_ok()
            {
                *state = DoorState::Sealed;
                found.push((
                    pos,
                    Event::DoorSealed {
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                    },
                ));
            }
        }
        for (state, &pos) in self.water.iter_mut().zip(&level.water) {
            let ice = sim.ice(pos);
            match *state {
                WaterState::Liquid if ice >= rules.ice.water_freezes_at => {
                    *state = WaterState::Ice;
                    found.push((
                        pos,
                        Event::WaterFroze {
                            x: pos.x,
                            y: pos.y,
                            z: pos.z,
                        },
                    ));
                }
                WaterState::Ice if ice <= rules.ice.water_thaws_at && !occupied(pos) => {
                    *state = WaterState::Liquid;
                    found.push((
                        pos,
                        Event::WaterThawed {
                            x: pos.x,
                            y: pos.y,
                            z: pos.z,
                        },
                    ));
                }
                _ => {}
            }
        }
        found.sort_by_key(|(pos, _)| key(*pos));
        events.extend(found.into_iter().map(|(_, event)| event));
    }

    /// This state's part of the state hash: the door states, the water states and
    /// the ice blocks, each a count and then `x y z state` per entry in reading
    /// order, and at the end whether the boiler is cut.
    pub(crate) fn hash(&self, level: &Level, h: &mut Fnv1a) {
        let part = |h: &mut Fnv1a, cells: &[Pos], states: &mut dyn Iterator<Item = u8>| {
            h.write_u64(u64::try_from(cells.len()).unwrap_or(u64::MAX));
            for (pos, state) in cells.iter().zip(states) {
                h.write_u16(pos.x);
                h.write_u16(pos.y);
                h.write_u16(pos.z);
                h.write_u8(state);
            }
        };
        part(
            h,
            &level.doors,
            &mut self.doors.iter().map(|s| match s {
                DoorState::Open => 0,
                DoorState::Sealed => 1,
                DoorState::Melted => 2,
            }),
        );
        part(
            h,
            &level.water,
            &mut self.water.iter().map(|s| match s {
                WaterState::Liquid => 0,
                WaterState::Ice => 1,
            }),
        );
        part(
            h,
            &level.ice_blocks,
            &mut self.blocks.iter().map(|&thawed| u8::from(thawed)),
        );
        h.write_u8(u8::from(self.cut));
    }

    /// The ids a later descent starts with already open: melted doors and thawed
    /// blocks.
    pub(crate) fn opened(&self, level: &Level) -> Opened {
        Opened {
            doors: self
                .doors
                .iter()
                .zip(&level.ids.doors)
                .filter(|(state, _)| **state == DoorState::Melted)
                .map(|(_, id)| *id)
                .collect(),
            blocks: self
                .blocks
                .iter()
                .zip(&level.ids.blocks)
                .filter(|(thawed, _)| **thawed)
                .map(|(_, id)| *id)
                .collect(),
        }
    }
}
