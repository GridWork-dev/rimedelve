//! Enemies: their components, their spawn from the level, and the enemy phase, the part of a turn
//! in which they act. It comes after the party's action and the cold; a party that climbs out does
//! not wait for it.
//!
//! Enemies act in id order. They follow the shortest walk to the party, notice it along a line with
//! no wall on it, and hit from the next tile (melee) or aim first and then fire (ranged). Light
//! plays no part: they see just as well in the dark. Nothing is random.

use std::collections::{BTreeMap, BTreeSet};

use rimedelve_proto::{Compass, Event, HitSource};
use rimedelve_sim::Pos;
use rimedelve_sim::hash::Fnv1a;
use rimedelve_world::SpotId;

use crate::distance::{self, PathField};
use crate::game::{Game, GameError, Position, cell_key};
use crate::rules::{Rules, Strikes};

#[cfg(test)]
mod tests;

/// What the enemies' turns share within one enemy phase: the walking distances to
/// the party and who stands where (kept current as enemies move).
struct Pursuit<'a> {
    field: &'a PathField,
    places: &'a mut BTreeMap<(u16, u16, u16), hecs::Entity>,
}

/// Which enemy this is: its id (the id of its spot in the level) and its kind
/// index (the order of the `[enemy ..]` blocks in the rules).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Enemy {
    pub(crate) id: u16,
    pub(crate) kind: u8,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Hp(pub(crate) u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mood {
    Idle,
    Hunting,
}

/// Turns still to wait before the next action (a kind with `period` above 1).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cooldown(pub(crate) u8);

/// Turns spent aiming at the party (a ranged kind).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Aim(pub(crate) u8);

/// A living enemy as the renderer and the panel see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnemyView {
    pub id: u16,
    pub kind: u8,
    pub pos: Pos,
    pub hp: u8,
    pub hunting: bool,
    /// A ranged enemy with its aim raised.
    pub aiming: bool,
}

/// One enemy's state, read once at the start of its turn.
struct Snap {
    id: u16,
    kind: u8,
    pos: Pos,
    mood: Mood,
    cooldown: u8,
    aim: u8,
}

/// Spawns one entity per level spawn whose spot is in `spawned` (every spot, for a game with no
/// campaign). An enemy's id is its spot's id (`Level::ids.spots`): its place in reading order,
/// unless the level has an ids file that says otherwise.
pub(crate) fn spawn_all(
    world: &mut hecs::World,
    level: &rimedelve_world::Level,
    rules: &Rules,
    spawned: &[SpotId],
) -> Result<(), GameError> {
    for (index, &(pos, glyph)) in level.spawns.iter().enumerate() {
        let index16 = u16::try_from(index).map_err(|_| GameError::TooManyEnemies)?;
        let id = level.ids.spots.get(index).map_or(index16, |spot| spot.0);
        // A campaign leaves out the spots that are empty now, and a descent option
        // can pick fewer.
        if !spawned.contains(&SpotId(id)) {
            continue;
        }
        let kind = rules
            .enemy_for_glyph(glyph)
            .ok_or(GameError::UnknownSpawn {
                glyph,
                x: pos.x,
                y: pos.y,
            })?;
        let hp = rules.enemies.get(usize::from(kind)).map_or(1, |k| k.hp);
        world.spawn((
            Enemy { id, kind },
            Position(pos),
            Hp(hp),
            Mood::Idle,
            Cooldown(0),
            Aim(0),
        ));
    }
    Ok(())
}

impl Game {
    /// The living enemies, in id order.
    pub fn enemies(&self) -> Vec<EnemyView> {
        let mut views: Vec<EnemyView> = self
            .world
            .query::<(&Enemy, &Position, &Hp, &Mood, &Aim)>()
            .iter()
            .map(|(enemy, pos, hp, mood, aim)| EnemyView {
                id: enemy.id,
                kind: enemy.kind,
                pos: pos.0,
                hp: hp.0,
                hunting: *mood == Mood::Hunting,
                aiming: aim.0 > 0,
            })
            .collect();
        views.sort_by_key(|v| v.id);
        views
    }

    /// The living enemies' entities in id order.
    fn enemy_entities(&self) -> Vec<(u16, hecs::Entity)> {
        let mut found: Vec<(u16, hecs::Entity)> = self
            .world
            .query::<(hecs::Entity, &Enemy)>()
            .iter()
            .map(|(entity, enemy)| (enemy.id, entity))
            .collect();
        found.sort_by_key(|&(id, _)| id);
        found
    }

    /// The living enemies into the state hash: the count, then per enemy in id
    /// order `id, kind, x, y, z, hp, mood, cooldown, aim`.
    pub(crate) fn hash_enemies(&self, h: &mut Fnv1a) {
        let mut rows: Vec<(u16, u8, Pos, u8, u8, u8, u8)> = self
            .world
            .query::<(&Enemy, &Position, &Hp, &Mood, &Cooldown, &Aim)>()
            .iter()
            .map(|(enemy, pos, hp, mood, cooldown, aim)| {
                let mood = match mood {
                    Mood::Idle => 0,
                    Mood::Hunting => 1,
                };
                (enemy.id, enemy.kind, pos.0, hp.0, mood, cooldown.0, aim.0)
            })
            .collect();
        rows.sort_by_key(|row| row.0);
        h.write_u64(rows.len() as u64);
        for (id, kind, pos, hp, mood, cooldown, aim) in rows {
            h.write_u16(id);
            h.write_u8(kind);
            h.write_u16(pos.x);
            h.write_u16(pos.y);
            h.write_u16(pos.z);
            h.write_u8(hp);
            h.write_u8(mood);
            h.write_u8(cooldown);
            h.write_u8(aim);
        }
    }

    /// The enemy standing on `pos`, if any.
    pub(crate) fn enemy_at(&self, pos: Pos) -> Option<hecs::Entity> {
        self.world
            .query::<(hecs::Entity, &Enemy, &Position)>()
            .iter()
            .find(|(_, _, at)| at.0 == pos)
            .map(|(entity, _, _)| entity)
    }

    /// Where every living enemy stands, as `(z, y, x)` keys in a sorted set: one
    /// pass over the enemies, then each lookup is a search, not a walk.
    pub(crate) fn enemy_cells(&self) -> BTreeSet<(u16, u16, u16)> {
        self.world
            .query::<(&Enemy, &Position)>()
            .iter()
            .map(|(_, at)| cell_key(at.0))
            .collect()
    }

    /// Where every living enemy stands, with who it is, for one enemy phase.
    fn enemy_places(&self) -> BTreeMap<(u16, u16, u16), hecs::Entity> {
        self.world
            .query::<(hecs::Entity, &Enemy, &Position)>()
            .iter()
            .map(|(entity, _, at)| (cell_key(at.0), entity))
            .collect()
    }

    fn enemy_snap(&self, entity: hecs::Entity) -> Option<Snap> {
        let mut query = self
            .world
            .query_one::<(&Enemy, &Position, &Mood, &Cooldown, &Aim)>(entity);
        let (enemy, pos, mood, cooldown, aim) = query.get().ok()?;
        Some(Snap {
            id: enemy.id,
            kind: enemy.kind,
            pos: pos.0,
            mood: *mood,
            cooldown: cooldown.0,
            aim: aim.0,
        })
    }

    fn set_mood(&mut self, entity: hecs::Entity, mood: Mood) {
        if let Ok(m) = self.world.query_one_mut::<&mut Mood>(entity) {
            *m = mood;
        }
    }

    fn set_aim(&mut self, entity: hecs::Entity, aim: u8) {
        if let Ok(a) = self.world.query_one_mut::<&mut Aim>(entity) {
            a.0 = aim;
        }
    }

    fn set_cooldown(&mut self, entity: hecs::Entity, cooldown: u8) {
        if let Ok(c) = self.world.query_one_mut::<&mut Cooldown>(entity) {
            c.0 = cooldown;
        }
    }

    /// The party strikes the enemy on `entity`: `Attacked`, then `EnemyDied`
    /// (the enemy is removed) or, for an idle survivor, `EnemyNoticed`.
    pub(crate) fn party_attack(
        &mut self,
        entity: hecs::Entity,
        damage: u8,
        events: &mut Vec<Event>,
    ) {
        let Some(snap) = self.enemy_snap(entity) else {
            return;
        };
        let left = match self.world.query_one_mut::<&mut Hp>(entity) {
            Ok(hp) => {
                hp.0 = hp.0.saturating_sub(damage);
                hp.0
            }
            Err(_) => return,
        };
        events.push(Event::Attacked {
            id: snap.id,
            kind: snap.kind,
            damage,
            left,
        });
        if left == 0 {
            events.push(Event::EnemyDied {
                id: snap.id,
                kind: snap.kind,
                x: snap.pos.x,
                y: snap.pos.y,
                z: snap.pos.z,
            });
            // The entity was just read, so despawning cannot fail; an error
            // would only mean it is already gone.
            let _ = self.world.despawn(entity);
        } else if snap.mood == Mood::Idle {
            self.set_mood(entity, Mood::Hunting);
            events.push(Event::EnemyNoticed {
                id: snap.id,
                kind: snap.kind,
            });
        }
    }

    /// Every living enemy on the party's floor takes its turn, in id order. It
    /// stops as soon as all members of the party are down.
    pub(crate) fn enemy_phase(&mut self, events: &mut Vec<Event>) {
        let entities = self.enemy_entities();
        let depth = entities
            .iter()
            .filter_map(|&(_, entity)| {
                let snap = self.enemy_snap(entity)?;
                self.rules
                    .enemies
                    .get(usize::from(snap.kind))
                    .map(|k| k.chase)
            })
            .max();
        let Some(depth) = depth else {
            return;
        };
        let (party, _) = self.party();
        // The distance field uses the enemies' own movement rule: liquid water and
        // solid cells are walls and an enemy never stands on a stair, so a route
        // never runs through a cell the walk will refuse. The party's cell is the
        // goal, whatever it is (a landing on a stair included).
        let field = PathField::with_walk(&self.sim, party, depth, &|p| !self.can_enter(p), &|p| {
            self.is_stair(p)
        });
        // Where everyone stands, indexed once for the phase and kept current as
        // enemies move (no enemy dies in this phase), so a candidate cell is one
        // search and not a walk over every enemy.
        let mut places = self.enemy_places();
        for (_, entity) in entities {
            if self.members_now().all_down() {
                break;
            }
            // Enemies stay on their floor: one on another floor gets no turn, so its state is
            // unchanged by what the party does here.
            if self.enemy_snap(entity).is_none_or(|s| s.pos.z != party.z) {
                continue;
            }
            let mut pursuit = Pursuit {
                field: &field,
                places: &mut places,
            };
            self.enemy_turn(entity, party, &mut pursuit, events);
        }
    }

    fn enemy_turn(
        &mut self,
        entity: hecs::Entity,
        party: Pos,
        pursuit: &mut Pursuit<'_>,
        events: &mut Vec<Event>,
    ) {
        let field = pursuit.field;
        let Some(snap) = self.enemy_snap(entity) else {
            return;
        };
        let Some(kind) = self.rules.enemies.get(usize::from(snap.kind)) else {
            return;
        };
        let (period, notice, chase) = (kind.period, kind.notice, kind.chase);
        let (damage, strikes, range, aim_limit) = (kind.damage, kind.strikes, kind.range, kind.aim);
        let (id, kind_index) = (snap.id, snap.kind);

        if snap.cooldown > 0 {
            self.set_cooldown(entity, snap.cooldown - 1);
            return;
        }
        let walk = field.get(snap.pos);
        let within_chase = walk.is_some_and(|d| d <= chase);
        if snap.mood == Mood::Idle {
            let near = distance::range(party, snap.pos) <= u32::from(notice);
            let clear = distance::line_walls(&self.sim, party, snap.pos) == 0;
            if near && clear && within_chase {
                self.set_mood(entity, Mood::Hunting);
                events.push(Event::EnemyNoticed {
                    id,
                    kind: kind_index,
                });
            } else {
                return;
            }
        } else if !within_chase {
            // Out of reach or walled off: back to sleep, quietly, and the aim
            // is gone. Its turn ends here with the cooldown untouched.
            self.set_mood(entity, Mood::Idle);
            self.set_aim(entity, 0);
            return;
        }
        let Some(walk) = walk else {
            return;
        };

        if range == 0 {
            if walk == 1 {
                self.enemy_hits(
                    HitSource::Enemy {
                        id,
                        kind: kind_index,
                    },
                    damage,
                    strikes,
                    events,
                );
            } else {
                self.enemy_steps(entity, &snap, walk, party, pursuit, events);
            }
        } else {
            let in_position = distance::range(party, snap.pos) <= u32::from(range)
                && distance::shot_clear(&self.sim, party, snap.pos);
            if in_position {
                if snap.aim < aim_limit {
                    let aim = snap.aim + 1;
                    self.set_aim(entity, aim);
                    if aim == 1 {
                        events.push(Event::EnemyAimed {
                            id,
                            kind: kind_index,
                        });
                    }
                } else {
                    self.enemy_hits(
                        HitSource::Shot {
                            id,
                            kind: kind_index,
                        },
                        damage,
                        strikes,
                        events,
                    );
                    self.set_aim(entity, 0);
                }
            } else if snap.aim > 0 {
                self.set_aim(entity, 0);
                events.push(Event::AimBroken {
                    id,
                    kind: kind_index,
                });
            } else {
                self.enemy_steps(entity, &snap, walk, party, pursuit, events);
            }
        }
        self.set_cooldown(entity, period.saturating_sub(1));
    }

    /// A blow or a shot lands on the member the kind aims at.
    fn enemy_hits(&mut self, by: HitSource, damage: u8, strikes: Strikes, events: &mut Vec<Event>) {
        if let Some(member) = self.members_now().target(strikes) {
            self.hurt(by, member, damage, events);
        }
    }

    /// One step toward the party: the first neighbour in compass order, free
    /// to stand on, with the smallest walking distance strictly below `walk`.
    fn enemy_steps(
        &mut self,
        entity: hecs::Entity,
        snap: &Snap,
        walk: u8,
        party: Pos,
        pursuit: &mut Pursuit<'_>,
        events: &mut Vec<Event>,
    ) {
        let (field, places) = (pursuit.field, &mut *pursuit.places);
        let mut best: Option<(u8, Pos)> = None;
        for dir in Compass::ALL {
            let Some(next) = self.walk_lane(snap.pos, dir) else {
                continue;
            };
            // An enemy never takes a stair and never stands on one, so the party
            // never arrives on an occupied landing.
            if next == party
                || self.is_stair(next)
                || !self.can_enter(next)
                || places.get(&cell_key(next)).is_some_and(|&e| e != entity)
            {
                continue;
            }
            let Some(steps) = field.get(next) else {
                continue;
            };
            if steps < walk && best.is_none_or(|(b, _)| steps < b) {
                best = Some((steps, next));
            }
        }
        let Some((_, next)) = best else {
            return;
        };
        if let Ok(pos) = self.world.query_one_mut::<&mut Position>(entity) {
            pos.0 = next;
        }
        places.remove(&cell_key(snap.pos));
        places.insert(cell_key(next), entity);
        events.push(Event::EnemyMoved {
            id: snap.id,
            kind: snap.kind,
            x: next.x,
            y: next.y,
            z: next.z,
        });
    }
}
