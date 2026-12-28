//! Tests of spawns, melee enemies, the Spitter and the enemy phase.

use rimedelve_proto::{Command, Compass, Event, HitSource, Outcome, Role};

use super::{Aim, Cooldown, Enemy, Hp, Mood};
use crate::game::{Game, GameError, Position};
use crate::testkit::{
    CORNER, LBEND, ORDER, at, game_on, husk, lane, level, over, play, queue, range5, range6,
    rules_with, set_torch, set_warmth, shade, slow, slow_husk_rules, spit, spit_near, thin,
    two_spit, warmth,
};
use rimedelve_sim::Pos;
use rimedelve_sim::hash::Fnv1a;

/// The events of one action without the closing `Ticked`.
fn body(mut events: Vec<Event>) -> Vec<Event> {
    assert!(
        matches!(events.pop(), Some(Event::Ticked { .. })),
        "an accepted action ends in Ticked"
    );
    events
}

/// Like `body`, with the torch events left out too.
fn core(events: Vec<Event>) -> Vec<Event> {
    body(events)
        .into_iter()
        .filter(|e| !matches!(e, Event::TorchBurned { .. }))
        .collect()
}

fn burned(spent: u16, left: u16) -> Event {
    Event::TorchBurned { spent, left }
}
fn noticed(id: u16, kind: u8) -> Event {
    Event::EnemyNoticed { id, kind }
}
fn moved(id: u16, kind: u8, x: u16, y: u16) -> Event {
    Event::EnemyMoved {
        id,
        kind,
        x,
        y,
        z: 0,
    }
}
fn aimed(id: u16, kind: u8) -> Event {
    Event::EnemyAimed { id, kind }
}
fn broken(id: u16, kind: u8) -> Event {
    Event::AimBroken { id, kind }
}
fn died(id: u16, kind: u8, x: u16, y: u16) -> Event {
    Event::EnemyDied {
        id,
        kind,
        x,
        y,
        z: 0,
    }
}
fn attacked(id: u16, kind: u8, damage: u8, left: u8) -> Event {
    Event::Attacked {
        id,
        kind,
        damage,
        left,
    }
}
fn hit(by: HitSource, member: Role, damage: u8, left: u8) -> Event {
    Event::PartyHit {
        by,
        member,
        damage,
        left,
    }
}
fn blow(id: u16, kind: u8, member: Role, damage: u8, left: u8) -> Event {
    hit(HitSource::Enemy { id, kind }, member, damage, left)
}
fn shot(id: u16, member: Role, damage: u8, left: u8) -> Event {
    hit(HitSource::Shot { id, kind: 1 }, member, damage, left)
}
fn bite(member: Role, left: u8) -> Event {
    hit(HitSource::Cold, member, 1, left)
}

fn first_enemy(g: &Game) -> crate::enemy::EnemyView {
    *g.enemies().first().expect("an enemy is alive")
}

fn enemy_entities(g: &Game) -> Vec<hecs::Entity> {
    g.enemy_entities().into_iter().map(|(_, e)| e).collect()
}

// ---- spawns ----

#[test]
fn an_unknown_spawn_letter_is_an_error() {
    let z = Game::new(level(&lane("@.z.E")));
    assert_eq!(
        z.err(),
        Some(GameError::UnknownSpawn {
            glyph: 'z',
            x: 3,
            y: 1
        })
    );
    // The standard rules have no enemy for these letters either.
    for glyph in ['e', 'b'] {
        let text = lane(&format!("@.{glyph}.E"));
        assert_eq!(
            Game::new(level(&text)).err(),
            Some(GameError::UnknownSpawn { glyph, x: 3, y: 1 })
        );
    }
    // A rules file without `h` leaves the husk letter unclaimed.
    let rules = rules_with("glyph = h", "glyph = k");
    let by_text = Game::with_rules(level(&lane("@.h.E")), rules);
    assert_eq!(
        by_text.err(),
        Some(GameError::UnknownSpawn {
            glyph: 'h',
            x: 3,
            y: 1
        })
    );
}

#[test]
fn spawns_become_enemies_in_reading_order() {
    let g = game_on(ORDER);
    let views = g.enemies();
    assert_eq!(views.len(), 2);
    assert_eq!((views[0].id, views[0].pos), (0, at(1, 1)));
    assert_eq!((views[1].id, views[1].pos), (1, at(1, 3)));
    for v in &views {
        assert_eq!((v.kind, v.hp, v.hunting, v.aiming), (0, 4, false, false));
    }
}

// ---- melee ----

#[test]
fn a_husk_notices_closes_and_attacks() {
    let mut g = game_on(&husk());
    let steps = play(&mut g, "...");
    assert_eq!(
        body(steps[0].clone()),
        vec![burned(1, 119), noticed(0, 0), moved(0, 0, 3, 1)]
    );
    assert_eq!(first_enemy(&g).pos, at(2, 1));
    assert_eq!(
        core(steps[1].clone()),
        vec![moved(0, 0, 2, 1)],
        "the second wait moves to x 2"
    );
    assert_eq!(
        body(steps[2].clone()),
        vec![burned(1, 117), blow(0, 0, Role::Guard, 1, 5)]
    );
}

#[test]
fn waiting_gives_the_first_strike() {
    let mut g = game_on(&husk());
    play(&mut g, "..dd");
    assert!(g.enemies().is_empty(), "the husk is dead");
    assert_eq!(warmth(&g)[0], 5);
    assert_eq!(g.torch(), 114);

    let mut g = game_on(&husk());
    play(&mut g, ".ddd");
    assert_eq!(g.party().0, at(2, 1), "the party moved to x 2");
    assert!(g.enemies().is_empty(), "the husk is dead");
    assert_eq!(warmth(&g)[0], 4);
}

#[test]
fn a_slow_kind_acts_every_second_step() {
    let mut g = Game::with_rules(level(&slow()), slow_husk_rules()).expect("game");
    let steps = play(&mut g, "....");
    assert_eq!(
        body(steps[0].clone()),
        vec![burned(1, 119), noticed(0, 0), moved(0, 0, 2, 1)]
    );
    assert_eq!(body(steps[1].clone()), vec![burned(1, 118)]);
    assert_eq!(
        body(steps[2].clone()),
        vec![burned(1, 117), blow(0, 0, Role::Guard, 1, 5)]
    );
    assert_eq!(body(steps[3].clone()), vec![burned(1, 116)]);
    assert_eq!(warmth(&g)[0], 5);
}

#[test]
fn the_shade_goes_for_the_back() {
    let mut g = game_on(&shade());
    let steps = play(&mut g, "..");
    assert!(
        steps[1].contains(&blow(0, 2, Role::Torchbearer, 1, 3)),
        "second wait: {:?}",
        steps[1]
    );
    assert_eq!(warmth(&g), [6, 4, 3]);
}

#[test]
fn an_enemy_cannot_cut_a_corner_either() {
    let mut g = game_on(CORNER);
    let first = play(&mut g, ".");
    assert!(first[0].contains(&moved(0, 0, 2, 2)), "{:?}", first[0]);
    assert_eq!(
        g.apply(Command::Move(Compass::SE)),
        vec![Event::Blocked],
        "the husk is across a wall corner"
    );
    let second = play(&mut g, ".");
    assert!(second[0].contains(&moved(0, 0, 1, 2)), "{:?}", second[0]);
    assert!(
        !second[0]
            .iter()
            .any(|e| matches!(e, Event::PartyHit { .. })),
        "no hit on wait 2"
    );
    let third = play(&mut g, ".");
    assert!(
        third[0].contains(&blow(0, 0, Role::Guard, 1, 5)),
        "{:?}",
        third[0]
    );
}

#[test]
fn an_enemy_cannot_pass_another() {
    let mut g = game_on(&queue());
    play(&mut g, ".");
    let views = g.enemies();
    assert_eq!((views[0].pos, views[1].pos), (at(2, 1), at(3, 1)));
    let second = play(&mut g, ".");
    assert_eq!(
        body(second[0].clone()),
        vec![burned(1, 118), blow(0, 0, Role::Guard, 1, 5)],
        "no EnemyMoved for id 1"
    );
    play(&mut g, "..");
    assert_eq!(g.party().0, at(1, 1));
    assert_eq!(warmth(&g)[0], 3);
    let views = g.enemies();
    assert_eq!(views[1].pos, at(3, 1), "husk 1 never got past husk 0");
    assert_eq!(views[1].hp, 4);
}

#[test]
fn enemies_act_in_id_order() {
    let mut g = game_on(ORDER);
    let first = play(&mut g, ".");
    let events = &first[0];
    let index = |wanted: &Event| {
        events
            .iter()
            .position(|e| e == wanted)
            .expect("the event is there")
    };
    assert!(index(&noticed(0, 0)) < index(&moved(0, 0, 2, 1)));
    assert!(index(&moved(0, 0, 2, 1)) < index(&noticed(1, 0)));
    assert!(index(&noticed(1, 0)) < index(&moved(1, 0, 2, 2)));
    let views = g.enemies();
    assert_eq!((views[0].pos, views[1].pos), (at(2, 1), at(2, 2)));
    let second = play(&mut g, ".");
    let hits: Vec<Event> = second[0]
        .iter()
        .filter(|e| matches!(e, Event::PartyHit { .. }))
        .copied()
        .collect();
    assert_eq!(
        hits,
        vec![blow(0, 0, Role::Guard, 1, 5), blow(1, 0, Role::Guard, 1, 4)]
    );
}

#[test]
fn an_attack_wakes_a_sleeper() {
    let mut g = game_on("######\n#@h.E#\n######\n");
    let events = g.apply(Command::Move(Compass::E));
    assert_eq!(
        body(events),
        vec![
            attacked(0, 0, 3, 1),
            noticed(0, 0),
            burned(2, 118),
            blow(0, 0, Role::Guard, 1, 5),
        ]
    );
}

#[test]
fn a_hunter_beyond_its_chase_goes_back_to_sleep_quietly() {
    let text = lane(".......h.@.........................E");
    let mut g = Game::with_rules(level(&text), slow_husk_rules()).expect("game");
    let steps = play(&mut g, &"d".repeat(21));
    assert_eq!(
        body(steps[0].clone()),
        vec![
            Event::Moved {
                x: 11,
                y: 1,
                z: 0,
                facing: Compass::E
            },
            burned(1, 119),
            noticed(0, 0),
            moved(0, 0, 9, 1),
        ]
    );
    assert_eq!(g.party().0, at(31, 1), "the walk is 13 steps long");
    let view = first_enemy(&g);
    assert_eq!(view.pos, at(18, 1));
    assert!(!view.hunting, "chase is 12: it went back to sleep");
    let quiet = play(&mut g, ".....");
    for events in quiet {
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::EnemyNoticed { .. } | Event::EnemyMoved { .. })),
            "{events:?}"
        );
    }
}

#[test]
fn killed_enemies_leave_the_state_hash_and_the_list() {
    let text = "######\n#@h.E#\n######\n";
    let mut g = game_on(text);
    let before = g.state_hash();
    play(&mut g, "dd");
    assert!(g.enemies().is_empty());
    assert_ne!(g.state_hash(), before);
    // The same script on a new game gives the same hash.
    let mut again = game_on(text);
    play(&mut again, "dd");
    assert_eq!(again.state_hash(), g.state_hash());
    assert_eq!(enemy_entities(&g).len(), 0);

    // The enemy part of the hash is exactly an empty list: the count 0 and
    // nothing after it, as an independently built payload says. A dead enemy
    // left in the hash would add its row.
    let payload = |game: &Game| {
        let mut h = Fnv1a::new();
        game.hash_enemies(&mut h);
        h.finish()
    };
    let mut empty = Fnv1a::new();
    empty.write_u64(0);
    assert_eq!(payload(&g), empty.finish());
    assert_ne!(
        payload(&game_on(text)),
        empty.finish(),
        "alive, it is a row"
    );
}

#[test]
fn blocked_attacks_are_free() {
    let mut g = game_on(CORNER);
    play(&mut g, ".");
    let facing = g.party().1;
    let (torch, tick, hash) = (g.torch(), g.sim().tick(), g.state_hash());
    assert_eq!(g.apply(Command::Move(Compass::SE)), vec![Event::Blocked]);
    assert_eq!(
        (g.torch(), g.sim().tick(), g.state_hash()),
        (torch, tick, hash)
    );
    assert_eq!(g.party().1, facing, "the facing is kept too");
}

#[test]
fn many_hunters_never_share_a_tile() {
    let text = "#########\n#hhhhh..#\n#h..@..E#\n#hhhh...#\n#########\n";
    let mut g = game_on(text);
    for role in Role::ALL {
        set_warmth(&mut g, role, 200);
    }
    assert_eq!(g.enemies().len(), 10);
    for step in 0..20 {
        g.apply(Command::Wait);
        let views = g.enemies();
        let party = g.party().0;
        for (i, a) in views.iter().enumerate() {
            assert_ne!(a.pos, party, "step {step}: an enemy is on the party");
            for b in views.iter().skip(i + 1) {
                assert_ne!(a.pos, b.pos, "step {step}: two enemies share a tile");
            }
        }
    }
}

#[test]
fn state_hash_covers_enemies() {
    fn hash_after(change: impl Fn(&mut Game, hecs::Entity)) -> u64 {
        let mut g = game_on(ORDER);
        let entity = *enemy_entities(&g).first().expect("an enemy");
        change(&mut g, entity);
        g.state_hash()
    }
    let base = game_on(ORDER).state_hash();
    let changed = [
        hash_after(|g, e| g.world.query_one_mut::<&mut Hp>(e).expect("hp").0 = 1),
        hash_after(|g, e| *g.world.query_one_mut::<&mut Mood>(e).expect("mood") = Mood::Hunting),
        hash_after(|g, e| {
            g.world
                .query_one_mut::<&mut Position>(e)
                .expect("position")
                .0 = Pos { x: 2, y: 1, z: 0 }
        }),
        hash_after(|g, e| g.world.query_one_mut::<&mut Cooldown>(e).expect("cd").0 = 1),
        hash_after(|g, e| g.world.query_one_mut::<&mut Aim>(e).expect("aim").0 = 1),
    ];
    for (n, h) in changed.iter().enumerate() {
        assert_ne!(*h, base, "change {n} left the hash alone");
    }
    for (i, a) in changed.iter().enumerate() {
        for b in changed.iter().skip(i + 1) {
            assert_ne!(a, b, "two different changes hash alike");
        }
    }
    // The Enemy component is only a label; it is read, never written.
    let g = game_on(ORDER);
    let e = enemy_entities(&g)[0];
    assert_eq!(g.world.get::<&Enemy>(e).expect("label").id, 0);
}

#[test]
fn a_husk_that_brings_the_scout_down_switches_thermal_off() {
    let mut g = game_on(&husk());
    set_warmth(&mut g, Role::Guard, 0);
    set_warmth(&mut g, Role::Scout, 1);
    g.apply(Command::ToggleThermal);
    assert!(g.thermal());
    let steps = play(&mut g, "...");
    assert_eq!(
        body(steps[2].clone()),
        vec![
            burned(2, 114),
            blow(0, 0, Role::Scout, 1, 0),
            Event::MemberDown {
                member: Role::Scout
            },
            Event::ThermalSet { on: false },
        ]
    );
    assert!(!g.thermal());
    assert!(!g.profile().thermal);
}

// ---- the Spitter ----

#[test]
fn a_spitter_notices_aims_then_fires() {
    let mut g = game_on(&spit());
    let steps = play(&mut g, "......");
    assert_eq!(
        body(steps[0].clone()),
        vec![burned(1, 119), noticed(0, 1), moved(0, 1, 6, 1)],
        "6 tiles is outside its range of 5"
    );
    assert_eq!(body(steps[1].clone()), vec![burned(1, 118), aimed(0, 1)]);
    assert_eq!(
        body(steps[2].clone()),
        vec![burned(1, 117), shot(0, Role::Guard, 2, 4)]
    );
    assert_eq!(core(steps[3].clone()), vec![aimed(0, 1)]);
    assert_eq!(core(steps[4].clone()), vec![shot(0, Role::Guard, 2, 2)]);
    assert_eq!(warmth(&g), [2, 4, 4]);
    let view = first_enemy(&g);
    assert_eq!(
        view.pos,
        at(6, 1),
        "it does not close in while it has a line"
    );
    assert!(view.aiming);
}

#[test]
fn range_five_aims_at_once_and_range_six_walks_first() {
    let mut g = game_on(&range5());
    let steps = play(&mut g, ".");
    assert_eq!(core(steps[0].clone()), vec![noticed(0, 1), aimed(0, 1)]);
    assert_eq!(first_enemy(&g).pos, at(9, 1), "no EnemyMoved");

    let mut g = game_on(&range6());
    let steps = play(&mut g, ".");
    assert_eq!(
        core(steps[0].clone()),
        vec![noticed(0, 1), moved(0, 1, 9, 1)]
    );
    assert!(!first_enemy(&g).aiming);
}

#[test]
fn stepping_out_of_range_breaks_the_aim() {
    let mut g = game_on(&range5());
    let first = play(&mut g, ".");
    assert!(first[0].contains(&aimed(0, 1)));
    let step = g.apply(Command::Move(Compass::W));
    assert_eq!(
        body(step),
        vec![
            Event::Moved {
                x: 3,
                y: 1,
                z: 0,
                facing: Compass::W
            },
            burned(1, 118),
            broken(0, 1),
        ]
    );
    let view = first_enemy(&g);
    assert!(!view.aiming);
    assert_eq!(view.pos, at(9, 1), "lowering the aim was its whole turn");
    let next = play(&mut g, ".");
    assert!(next[0].contains(&moved(0, 1, 8, 1)), "{:?}", next[0]);
}

#[test]
fn an_adjacent_spitter_still_aims_and_fires() {
    let mut g = game_on(&spit_near());
    let steps = play(&mut g, "..");
    assert_eq!(core(steps[0].clone()), vec![noticed(0, 1), aimed(0, 1)]);
    assert_eq!(core(steps[1].clone()), vec![shot(0, Role::Guard, 2, 4)]);

    let mut g = game_on(&spit_near());
    let step = g.apply(Command::Move(Compass::E));
    assert_eq!(
        body(step),
        vec![attacked(0, 1, 3, 0), died(0, 1, 2, 1), burned(2, 118)],
        "it dies first and does not hit"
    );
}

#[test]
fn charging_a_spitter_across_open_floor_costs_two_shots() {
    let mut g = game_on(&spit());
    let steps = play(&mut g, "dddddd");
    assert_eq!(
        body(steps[0].clone()),
        vec![
            Event::Moved {
                x: 2,
                y: 1,
                z: 0,
                facing: Compass::E
            },
            burned(1, 119),
            noticed(0, 1),
            aimed(0, 1),
        ]
    );
    let shots: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter(|(_, ev)| ev.iter().any(|e| matches!(e, Event::PartyHit { .. })))
        .map(|(n, _)| n + 1)
        .collect();
    assert_eq!(shots, vec![2, 4], "shots land on actions 2 and 4");
    assert_eq!(
        body(steps[5].clone()),
        vec![attacked(0, 1, 3, 0), died(0, 1, 7, 1), burned(2, 113)]
    );
    assert_eq!(warmth(&g), [2, 4, 4]);
    assert_eq!(g.sim().tick(), 24);
}

#[test]
fn a_wall_breaks_the_line_and_the_spitter_walks_into_a_blow() {
    let mut g = game_on(LBEND);
    let steps = play(&mut g, "ds....w");
    assert_eq!(
        body(steps[0].clone()),
        vec![
            Event::Moved {
                x: 5,
                y: 1,
                z: 0,
                facing: Compass::E
            },
            burned(1, 119),
            noticed(0, 1),
            aimed(0, 1),
        ]
    );
    assert_eq!(
        body(steps[1].clone()),
        vec![
            Event::Moved {
                x: 5,
                y: 2,
                z: 0,
                facing: Compass::S
            },
            burned(1, 118),
            broken(0, 1),
        ]
    );
    for (n, x) in [(2, 2), (3, 3), (4, 4), (5, 5)] {
        let events = &steps[n];
        let enemy_events: Vec<&Event> = events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::EnemyMoved { .. } | Event::EnemyAimed { .. } | Event::PartyHit { .. }
                )
            })
            .collect();
        assert_eq!(enemy_events, vec![&moved(0, 1, x, 1)], "action {}", n + 1);
    }
    assert_eq!(
        body(steps[6].clone()),
        vec![attacked(0, 1, 3, 0), died(0, 1, 5, 1), burned(2, 112)]
    );
    assert_eq!(warmth(&g), [6, 4, 4]);
    assert_eq!(g.sim().tick(), 28);
}

#[test]
fn a_spitter_never_notices_through_a_wall() {
    let mut g = game_on(&thin());
    for (n, events) in play(&mut g, "......").into_iter().enumerate() {
        let spent = body(events);
        assert!(
            matches!(spent.as_slice(), [Event::TorchBurned { spent: 1, .. }]),
            "step {n}: {spent:?}"
        );
    }
    let view = first_enemy(&g);
    assert_eq!(view.pos, at(5, 1));
    assert!(!view.hunting);
    assert_eq!(warmth(&g), [6, 4, 4]);
}

#[test]
fn a_spitter_shoots_in_the_dark() {
    let mut g = game_on(&spit());
    set_torch(&mut g, 0);
    let steps = play(&mut g, "....");
    assert_eq!(
        body(steps[0].clone()),
        vec![bite(Role::Guard, 5), noticed(0, 1), moved(0, 1, 6, 1)]
    );
    assert_eq!(
        body(steps[1].clone()),
        vec![bite(Role::Guard, 4), aimed(0, 1)]
    );
    assert_eq!(
        body(steps[2].clone()),
        vec![bite(Role::Guard, 3), shot(0, Role::Guard, 2, 1)]
    );
    assert_eq!(
        body(steps[3].clone()),
        vec![
            bite(Role::Guard, 0),
            Event::MemberDown {
                member: Role::Guard
            },
            aimed(0, 1),
        ]
    );
    assert_eq!(warmth(&g), [0, 4, 4]);
    assert_eq!(g.sim().tick(), 16);
}

#[test]
fn shots_fly_over_other_enemies() {
    let mut g = game_on(&over());
    let steps = play(&mut g, "....");
    assert_eq!(
        body(steps[0].clone()),
        vec![
            burned(1, 119),
            noticed(0, 0),
            moved(0, 0, 3, 1),
            noticed(1, 1),
            aimed(1, 1),
        ]
    );
    assert_eq!(
        core(steps[1].clone()),
        vec![moved(0, 0, 2, 1), shot(1, Role::Guard, 2, 4)],
        "the husk stands on the line and does not stop the shot"
    );
    assert_eq!(
        core(steps[2].clone()),
        vec![blow(0, 0, Role::Guard, 1, 3), aimed(1, 1)]
    );
    assert_eq!(
        core(steps[3].clone()),
        vec![
            blow(0, 0, Role::Guard, 1, 2),
            shot(1, Role::Guard, 2, 0),
            Event::MemberDown {
                member: Role::Guard
            },
        ]
    );
    assert_eq!(g.enemies()[0].hp, 4, "the husk is never hurt by a shot");
}

#[test]
fn two_spitters_fire_in_id_order() {
    let mut g = game_on(&two_spit());
    let steps = play(&mut g, "....");
    assert_eq!(
        core(steps[0].clone()),
        vec![noticed(0, 1), aimed(0, 1), noticed(1, 1), aimed(1, 1)]
    );
    assert_eq!(
        core(steps[1].clone()),
        vec![shot(0, Role::Guard, 2, 4), shot(1, Role::Guard, 2, 2)]
    );
    assert_eq!(core(steps[2].clone()), vec![aimed(0, 1), aimed(1, 1)]);
    assert_eq!(
        core(steps[3].clone()),
        vec![
            shot(0, Role::Guard, 2, 0),
            Event::MemberDown {
                member: Role::Guard
            },
            shot(1, Role::Scout, 2, 2),
        ]
    );
}

#[test]
fn a_shot_that_freezes_the_party_ends_the_enemy_phase() {
    let mut g = game_on(&two_spit());
    set_warmth(&mut g, Role::Guard, 2);
    set_warmth(&mut g, Role::Scout, 0);
    set_warmth(&mut g, Role::Torchbearer, 0);
    let steps = play(&mut g, "..");
    assert_eq!(
        body(steps[1].clone()),
        vec![
            burned(1, 118),
            shot(0, Role::Guard, 2, 0),
            Event::MemberDown {
                member: Role::Guard
            },
            Event::DescentEnded {
                outcome: Outcome::Frozen,
                x: 1,
                y: 1,
                z: 0
            },
        ]
    );
    assert!(g.enemies()[1].aiming, "Spitter 1 did not fire");
    assert_eq!(
        g.world.get::<&Aim>(enemy_entities(&g)[1]).expect("aim").0,
        1
    );
    assert_eq!(g.outcome(), Outcome::Frozen);
}

#[test]
fn aim_zero_fires_without_a_telegraph() {
    let rules = rules_with("aim = 1", "aim = 0");
    let mut g = Game::with_rules(level(&spit()), rules).expect("game");
    let steps = play(&mut g, "...");
    assert_eq!(
        body(steps[0].clone()),
        vec![burned(1, 119), noticed(0, 1), moved(0, 1, 6, 1)]
    );
    assert_eq!(
        body(steps[1].clone()),
        vec![burned(1, 118), shot(0, Role::Guard, 2, 4)]
    );
    assert_eq!(
        body(steps[2].clone()),
        vec![burned(1, 117), shot(0, Role::Guard, 2, 2)]
    );
    for events in &steps {
        assert!(!events.iter().any(|e| matches!(e, Event::EnemyAimed { .. })));
    }
}

// ---- when the enemies get no turn ----

/// Walks east, attacking whatever stands in the way, until the party is on the
/// exit tile (at most ten actions).
fn walk_to_the_exit(g: &mut Game) {
    for _ in 0..10 {
        if g.party().0 == g.level().exit {
            return;
        }
        g.apply(Command::Move(Compass::E));
    }
}

/// Walks to the exit of `text` and climbs out: the climb gives the enemies no
/// turn. There is no hit, no step and no notice, and warmth and the enemy list are
/// as they were. With `hunter` set the level must leave an enemy alive.
fn assert_the_climb_gives_no_turn(text: &str, hunter: bool) {
    let mut g = game_on(text);
    walk_to_the_exit(&mut g);
    assert_eq!(g.party().0, g.level().exit, "{text}");
    assert_eq!(g.outcome(), Outcome::Ongoing, "{text}");
    let enemies = g.enemies();
    if hunter {
        assert!(!enemies.is_empty(), "a hunter is still about: {text}");
    }
    let before = warmth(&g);
    let events = g.apply(Command::Climb);
    assert!(
        matches!(
            events.as_slice(),
            [
                Event::TorchBurned { .. },
                Event::DescentEnded {
                    outcome: Outcome::Extracted,
                    ..
                },
                Event::Ticked { .. }
            ]
        ),
        "{text}: {events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(
            e,
            Event::PartyHit { .. } | Event::EnemyMoved { .. } | Event::EnemyNoticed { .. }
        )),
        "{text}: {events:?}"
    );
    assert_eq!(warmth(&g), before, "{text}");
    assert_eq!(g.enemies(), enemies, "{text}");
}

#[test]
fn a_hunter_at_the_exit_gets_no_turn_when_the_party_climbs_out() {
    // A husk next to the exit hits once as the party steps on it; the climb
    // itself must give it no second blow.
    assert_the_climb_gives_no_turn(&lane("@Eh"), true);
    // A husk two tiles beyond the exit closes in while the party walks there.
    assert_the_climb_gives_no_turn(&lane("@.E.h"), true);
    // The husk walks onto the exit first, so the party has to kill it to get there
    // and climbs out with no enemy left.
    assert_the_climb_gives_no_turn(&lane("@.Eh."), false);
}
