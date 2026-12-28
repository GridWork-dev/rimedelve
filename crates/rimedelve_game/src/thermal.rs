//! Thermal sight: while it is on, the Scout feels warm enemies within range at the
//! end of each turn, through at most `thermal.max_walls` walls. It never shows
//! walls or rooms, and it marks no cell as seen.

use rimedelve_sim::Pos;
use rimedelve_sim::hash::Fnv1a;

use crate::distance;
use crate::game::Game;
use crate::rules::ThermalRules;

/// The strongest signal a contact gives.
pub const MAX_SIGNAL: u8 = 6;

/// A warm enemy that the last scan picked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contact {
    pub id: u16,
    pub kind: u8,
    pub pos: Pos,
    /// 1 (faint) to 6 (strong).
    pub signal: u8,
}

/// How strongly a body `distance` tiles away behind `walls` wall cells is
/// felt: `range + 1 - distance`, less `wall_loss` per wall, capped at 6. 0
/// means not sensed: too far, more than `max_walls` walls, or too faint.
pub fn signal(t: &ThermalRules, distance: u32, walls: u32) -> u8 {
    if distance > u32::from(t.range) || walls > u32::from(t.max_walls) {
        return 0;
    }
    let reach = u32::from(t.range) + 1 - distance;
    let loss = walls.saturating_mul(u32::from(t.wall_loss));
    let felt = reach.saturating_sub(loss).min(u32::from(MAX_SIGNAL));
    u8::try_from(felt).unwrap_or(MAX_SIGNAL)
}

impl Game {
    /// The contacts of the last scan, in enemy id order. Empty while thermal
    /// sight is off, and right after it is switched on.
    pub fn contacts(&self) -> &[Contact] {
        &self.contacts
    }

    /// Empties the list and then, only with thermal sight on, adds a contact for
    /// every living enemy that is warmer than `thermal.frost_threshold` and that
    /// the sight reaches. The walls are counted on the line from the party to the
    /// enemy, the same line by which an enemy notices the party.
    pub(crate) fn scan_thermal(&mut self) {
        self.contacts.clear();
        if !self.thermal {
            return;
        }
        let (party, _) = self.party();
        let mut found = Vec::new();
        for view in self.enemies() {
            let Some(kind) = self.rules.enemies.get(usize::from(view.kind)) else {
                continue;
            };
            if kind.warmth <= self.rules.thermal.frost_threshold {
                continue;
            }
            let away = distance::range(party, view.pos);
            let walls = distance::line_walls(&self.sim, party, view.pos);
            let felt = signal(&self.rules.thermal, away, walls);
            if felt >= 1 {
                found.push(Contact {
                    id: view.id,
                    kind: view.kind,
                    pos: view.pos,
                    signal: felt,
                });
            }
        }
        self.contacts = found;
    }

    /// The contacts into the state hash: the count, then per contact `id, signal`.
    pub(crate) fn hash_contacts(&self, h: &mut Fnv1a) {
        h.write_u64(self.contacts.len() as u64);
        for contact in &self.contacts {
            h.write_u16(contact.id);
            h.write_u8(contact.signal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;
    use crate::rules::{Rules, STANDARD_RULES};
    use crate::testkit::{at, game_on, husk, lane, level, play, set_torch, set_warmth, thin};
    use crate::{Command, Event, Role};
    use rimedelve_world::SCAFFOLD_LEVEL;

    fn standard() -> Rules {
        Rules::parse(STANDARD_RULES).expect("standard rules parse")
    }

    fn contact(id: u16, kind: u8, x: u16, y: u16, signal: u8) -> Contact {
        Contact {
            id,
            kind,
            pos: at(x, y),
            signal,
        }
    }

    #[test]
    fn signal_falls_with_distance_and_walls() {
        let rules = standard();
        let t = &rules.thermal;
        assert_eq!(signal(t, 1, 0), 6);
        assert_eq!(signal(t, 3, 0), 4);
        assert_eq!(signal(t, 6, 0), 1);
        assert_eq!(signal(t, 7, 0), 0);
        assert_eq!(signal(t, 2, 1), 3);
        assert_eq!(signal(t, 4, 1), 1);
        assert_eq!(signal(t, 5, 1), 0);
        assert_eq!(
            signal(t, 1, 2),
            0,
            "two walls is more than the sight reaches"
        );
        assert_eq!(signal(t, 0, 0), 6, "capped at 6");
        assert_eq!(signal(t, u32::MAX, 0), 0, "another floor is never sensed");
        assert_eq!(signal(t, 1, u32::MAX), 0, "no overflow on absurd walls");
    }

    #[test]
    fn a_peek_costs_a_step() {
        let mut g = game_on(&lane("@.....h....E"));
        let toggle = g.apply(Command::ToggleThermal);
        assert_eq!(toggle, vec![Event::ThermalSet { on: true }]);
        assert!(g.contacts().is_empty(), "switching on shows nothing yet");
        assert_eq!(g.torch(), 120);
        g.apply(Command::Wait);
        assert_eq!(g.torch(), 118, "the wait costs 2 with the sight on");
        assert_eq!(g.contacts(), [contact(0, 0, 7, 1, 1)]);
    }

    #[test]
    fn thermal_reaches_one_wall_not_two() {
        let mut g = game_on(&lane("@#h........E"));
        play(&mut g, "t.");
        assert_eq!(g.contacts(), [contact(0, 0, 3, 1, 3)]);

        let mut g = game_on(&lane("@##h.......E"));
        play(&mut g, "t.");
        assert!(g.contacts().is_empty());
    }

    #[test]
    fn range_is_six() {
        let mut g = game_on(&lane("@......h...E"));
        play(&mut g, "t.");
        assert!(g.contacts().is_empty(), "the husk is 7 tiles off");
    }

    #[test]
    fn cold_bodies_are_invisible() {
        let mut g = game_on(&lane("@...s......E"));
        play(&mut g, "t.");
        assert!(g.contacts().is_empty(), "a shade gives off nothing");
    }

    #[test]
    fn a_spitter_behind_one_wall_shows_on_thermal_and_cannot_shoot() {
        let mut g = game_on(&thin());
        g.apply(Command::ToggleThermal);
        for step in play(&mut g, ".....") {
            assert!(
                !step.iter().any(|e| matches!(
                    e,
                    Event::PartyHit { .. } | Event::EnemyAimed { .. } | Event::EnemyNoticed { .. }
                )),
                "{step:?}"
            );
            assert_eq!(g.contacts(), [contact(0, 1, 5, 1, 1)]);
        }
        assert_eq!(g.torch(), 110, "each wait costs 2");
        assert!(!g.enemies()[0].hunting);

        let mut g = game_on(&lane("@##.p....E"));
        play(&mut g, "t.");
        assert!(
            g.contacts().is_empty(),
            "two walls hide it from the sight too"
        );
    }

    #[test]
    fn toggling_clears_the_list() {
        let mut g = game_on(&lane("@.....h....E"));
        play(&mut g, "t.");
        assert_eq!(g.contacts().len(), 1);
        g.apply(Command::ToggleThermal);
        assert!(g.contacts().is_empty(), "off clears it");
        g.apply(Command::ToggleThermal);
        assert!(g.contacts().is_empty(), "on starts empty again");
    }

    #[test]
    fn contacts_follow_the_enemies_each_step() {
        let mut g = game_on(&husk());
        g.apply(Command::ToggleThermal);
        g.apply(Command::Wait);
        assert_eq!(g.contacts(), [contact(0, 0, 3, 1, 5)]);
        g.apply(Command::Wait);
        assert_eq!(g.contacts(), [contact(0, 0, 2, 1, 6)]);
    }

    #[test]
    fn the_torch_going_out_or_the_scout_going_down_empties_the_list() {
        let mut g = game_on(&lane("@.....h....E"));
        play(&mut g, "t.");
        assert_eq!(g.contacts().len(), 1);
        set_torch(&mut g, 1);
        g.apply(Command::Wait);
        assert!(!g.thermal());
        assert!(g.contacts().is_empty(), "thermal went off with the torch");

        let mut g = game_on(&lane("@.....h....E"));
        play(&mut g, "t.");
        set_warmth(&mut g, Role::Scout, 0);
        g.apply(Command::Wait);
        assert!(!g.thermal(), "no Scout, no sight");
        assert!(g.contacts().is_empty(), "thermal went off with the Scout");
    }

    #[test]
    fn no_structure_is_sensed() {
        let seen_cells = |script: &str| {
            let mut g = Game::new(level(SCAFFOLD_LEVEL)).expect("game");
            play(&mut g, script);
            let d = g.sim().dims();
            let mut cells = Vec::new();
            for y in 0..d.h {
                for x in 0..d.w {
                    cells.push(g.seen(at(x, y)));
                }
            }
            cells
        };
        assert_eq!(seen_cells("wwdw"), seen_cells("twwdw"));
    }

    #[test]
    fn contacts_are_in_the_state_hash() {
        let mut g = game_on(&lane("@.....h....E"));
        play(&mut g, "t.");
        let base = g.state_hash();
        let mut stronger = g.contacts[0];
        stronger.signal += 1;
        g.contacts = vec![stronger];
        assert_ne!(g.state_hash(), base, "the signal is hashed");
        g.contacts.clear();
        assert_ne!(g.state_hash(), base, "the count is hashed");
    }
}
