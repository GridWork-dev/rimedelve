//! Scripted games on the embedded levels. Each test builds a game from `embedded_level`, plays a
//! script with `parse_script` and checks where the party, its torch and its warmth end up. The
//! expected numbers follow from `rules.txt` and the level maps: a wanted change to either needs new
//! ones.
#![allow(clippy::expect_used, clippy::panic)]

use rimedelve_game::{
    Contact, Event, Game, HitSource, Outcome, Pos, Role, embedded_level, parse_level, parse_script,
};

const SMOKE: &str = "t.td...ccs......";
// Two ways through `grey-box`. Both end with `u`, the climb at the entrance.
const GREY_BOX_EXIT: &str =
    "eeeeddcccdddee.ddeeeddccccc.zzdddsccwwddwwdddeedccdddddddddddeeeddccccu";
const ROUTE_B: &str =
    "dcccsssssddccddddddddde.cccceeddddcccddddddddee.cceddddcc.zzcdddddddddwwwwwwweeeecu";
/// The first 33 actions of `GREY_BOX_EXIT`: both husks of the first hall are dead and the party stands
/// on (31, 6), at the door of the spitter's hall.
const GREY_BOX_SPITTER_HALL: &str = "eeeeddcccdddee.ddeeeddccccc.zzddd";

/// The state hash after `SMOKE` on `proving`, read from a run. It holds the hash of the rules, so
/// a changed value in `rules.txt` moves it, as a change to the level or the sim can: record it
/// again after a wanted change. `tests/replays/011-proving-smoke.replay` ends on the same value.
const PROVING_SMOKE_STATE: u64 = 0xaf99_5a86_d43b_f97c;

fn game(name: &str) -> Game {
    let text = embedded_level(name).expect("the level is embedded");
    Game::new(parse_level(text).expect("the level parses")).expect("the game builds")
}

fn run(g: &mut Game, script: &str) -> Vec<Vec<Event>> {
    parse_script(script)
        .into_iter()
        .map(|command| g.apply(command))
        .collect()
}

fn at(x: u16, y: u16) -> Pos {
    Pos { x, y, z: 0 }
}

fn warmth(g: &Game) -> [u8; 3] {
    g.members().map(|m| m.warmth)
}

/// The events of one action without the closing `Ticked`.
fn body(mut events: Vec<Event>) -> Vec<Event> {
    assert!(
        matches!(events.pop(), Some(Event::Ticked { .. })),
        "an accepted action ends in Ticked"
    );
    events
}

fn kinds_alive(g: &Game) -> Vec<(u16, u8)> {
    g.enemies().iter().map(|e| (e.id, e.kind)).collect()
}

#[test]
fn every_embedded_level_builds_a_game() {
    for name in ["scaffold", "scroll-test", "proving", "grey-box"] {
        let g = game(name);
        assert_eq!(g.outcome(), Outcome::Ongoing, "{name}");
    }
}

#[test]
fn proving_start_is_dark_and_quiet() {
    let g = game("proving");
    for view in g.enemies() {
        assert_eq!(
            g.sim().light(view.pos),
            0,
            "enemy {} stands in the dark",
            view.id
        );
        assert!(!view.hunting && !view.aiming);
    }
    assert_eq!(g.enemies().len(), 3);
    assert_eq!(g.torch(), 120);
    assert_eq!(g.outcome(), Outcome::Ongoing);
}

#[test]
fn proving_thermal_scan() {
    let mut g = game("proving");
    run(&mut g, "t.");
    assert_eq!(g.torch(), 118);
    assert_eq!(g.sim().tick(), 4);
    assert_eq!(
        g.contacts(),
        [Contact {
            id: 0,
            kind: 0,
            pos: at(9, 2),
            signal: 1
        }],
        "the shade and the spitter are absent"
    );
}

#[test]
fn proving_fight() {
    let mut g = game("proving");
    run(&mut g, "d...c");
    assert_eq!(g.torch(), 114);
    assert_eq!(g.sim().tick(), 20);
    assert_eq!(warmth(&g), [5, 4, 4]);
    let husk = g.enemies()[0];
    assert_eq!((husk.hp, husk.pos, husk.hunting), (1, at(5, 6), true));
}

#[test]
fn proving_dim() {
    let mut g = game("proving");
    run(&mut g, "s.....");
    assert_eq!(g.torch(), 114);
    assert_eq!(warmth(&g), [6, 4, 0]);
    assert_eq!(g.profile().light, 3);
    let shade = g
        .enemies()
        .into_iter()
        .find(|e| e.kind == 2)
        .expect("shade");
    assert_eq!((shade.hp, shade.pos, shade.hunting), (4, at(4, 7), true));
}

#[test]
fn proving_frozen() {
    let mut g = game("proving");
    run(&mut g, &format!("s{}", ".".repeat(15)));
    assert_eq!(g.outcome(), Outcome::Frozen);
    assert_eq!(g.torch(), 104);
    assert_eq!(g.sim().tick(), 64);
    assert_eq!(warmth(&g), [0, 0, 0]);
    assert_eq!(g.party().0, at(3, 6));
}

#[test]
fn proving_smoke_script() {
    let mut g = game("proving");
    run(&mut g, SMOKE);
    assert_eq!(g.torch(), 103);
    assert_eq!(g.sim().tick(), 56);
    assert_eq!(warmth(&g), [5, 3, 0]);
    assert!(!g.thermal());
    let alive = g.enemies();
    assert!(alive.iter().all(|e| e.kind != 0), "the husk is dead");
    let spitter = alive.iter().find(|e| e.id == 1).expect("spitter");
    assert_eq!(
        (spitter.pos, spitter.hp, spitter.hunting),
        (at(14, 4), 3, false)
    );
    let shade = alive.iter().find(|e| e.id == 2).expect("shade");
    assert_eq!((shade.pos, shade.hp, shade.hunting), (at(5, 7), 4, true));
}

#[test]
fn route_a_climbs_out() {
    let mut g = game("grey-box");
    let steps = run(&mut g, GREY_BOX_EXIT);
    assert_eq!(steps.len(), 71);
    assert!(steps.iter().all(|s| s != &vec![Event::Blocked]));
    assert_eq!(g.outcome(), Outcome::Extracted);
    assert_eq!(g.torch(), 44);
    assert_eq!(g.sim().tick(), 284);
    assert_eq!(warmth(&g), [4, 4, 4]);
    assert_eq!(g.workers_home(), 7);
}

#[test]
fn route_b_climbs_out() {
    let mut g = game("grey-box");
    let steps = run(&mut g, ROUTE_B);
    assert_eq!(steps.len(), 83);
    assert!(steps.iter().all(|s| s != &vec![Event::Blocked]));
    assert_eq!(g.outcome(), Outcome::Extracted);
    assert_eq!(g.torch(), 29);
    assert_eq!(g.sim().tick(), 332);
    assert_eq!(warmth(&g), [5, 4, 1]);
}

#[test]
fn grey_box_the_baffle_keeps_the_spitter_asleep() {
    let mut g = game("grey-box");
    run(&mut g, GREY_BOX_SPITTER_HALL);
    assert_eq!(g.party().0, at(31, 6));
    assert_eq!(g.torch(), 83);
    assert_eq!(warmth(&g), [4, 4, 4]);
    run(&mut g, "ddddd");
    assert_eq!(g.party().0, at(36, 6), "in the tunnel");
    assert_eq!(g.torch(), 78);
    assert_eq!(warmth(&g), [4, 4, 4]);
    let spitter = g
        .enemies()
        .into_iter()
        .find(|e| e.id == 1)
        .expect("spitter");
    assert_eq!((spitter.pos, spitter.hunting), (at(39, 4), false));
    run(&mut g, "t.");
    assert_eq!(g.torch(), 76);
    assert_eq!(
        g.contacts(),
        [Contact {
            id: 1,
            kind: 1,
            pos: at(39, 4),
            signal: 2
        }],
        "one wall on the line from the tunnel"
    );
}

#[test]
fn grey_box_a_peek_and_a_step_back_breaks_the_aim() {
    let mut g = game("grey-box");
    run(&mut g, GREY_BOX_SPITTER_HALL);
    let steps = run(&mut g, "ddddddd");
    assert_eq!(g.party().0, at(38, 6));
    assert!(
        steps[5].contains(&Event::EnemyNoticed { id: 1, kind: 1 }),
        "{:?}",
        steps[5]
    );
    assert!(
        steps[5].contains(&Event::EnemyMoved {
            id: 1,
            kind: 1,
            x: 39,
            y: 5,
            z: 0
        }),
        "out of position behind the corner, it walked: {:?}",
        steps[5]
    );
    assert!(
        steps[6].contains(&Event::EnemyAimed { id: 1, kind: 1 }),
        "{:?}",
        steps[6]
    );
    assert_eq!(g.torch(), 76);
    assert_eq!(warmth(&g), [4, 4, 4]);

    let back = run(&mut g, "a");
    assert_eq!(
        body(back[0].clone()),
        vec![
            Event::Moved {
                x: 37,
                y: 6,
                z: 0,
                facing: rimedelve_game::Compass::W
            },
            Event::TorchBurned { spent: 1, left: 75 },
            Event::AimBroken { id: 1, kind: 1 },
        ]
    );
    let wait = run(&mut g, ".");
    assert!(
        wait[0].contains(&Event::EnemyMoved {
            id: 1,
            kind: 1,
            x: 38,
            y: 6,
            z: 0
        }),
        "{:?}",
        wait[0]
    );
    let strike = run(&mut g, "d");
    assert_eq!(
        body(strike[0].clone()),
        vec![
            Event::Attacked {
                id: 1,
                kind: 1,
                damage: 3,
                left: 0
            },
            Event::EnemyDied {
                id: 1,
                kind: 1,
                x: 38,
                y: 6,
                z: 0
            },
            Event::TorchBurned { spent: 2, left: 72 },
        ]
    );
    assert_eq!(warmth(&g), [4, 4, 4]);
}

#[test]
fn grey_box_charging_through_the_gap_costs_the_guard() {
    let mut g = game("grey-box");
    run(&mut g, GREY_BOX_SPITTER_HALL);
    let steps = run(&mut g, "dddddddddd");
    assert_eq!(g.party().0, at(41, 6));
    let tenth = &steps[9];
    assert!(
        tenth.contains(&Event::PartyHit {
            by: HitSource::Shot { id: 1, kind: 1 },
            member: Role::Guard,
            damage: 2,
            left: 0
        }),
        "{tenth:?}"
    );
    assert!(tenth.contains(&Event::MemberDown {
        member: Role::Guard
    }));
    assert_eq!(warmth(&g), [0, 4, 4]);
    assert_eq!(g.torch(), 73);
    assert_eq!(g.sim().tick(), 172);
    let spitter = g
        .enemies()
        .into_iter()
        .find(|e| e.id == 1)
        .expect("spitter");
    assert_eq!((spitter.pos, spitter.hunting), (at(39, 5), true));
}

#[test]
fn grey_box_the_lure_kills_the_spitter_untouched() {
    let mut g = game("grey-box");
    run(&mut g, GREY_BOX_SPITTER_HALL);
    let steps = run(&mut g, "sccwwddw");
    assert_eq!(g.party().0, at(35, 7));
    assert_eq!(g.torch(), 74);
    assert_eq!(warmth(&g), [4, 4, 4]);
    assert!(
        g.enemies().iter().all(|e| e.kind != 1),
        "the spitter is dead"
    );
    assert_eq!(
        kinds_alive(&g),
        vec![(3, 2), (4, 2), (5, 0), (6, 2)],
        "four enemies live, ids 3 to 6"
    );
    for (n, events) in steps.iter().enumerate() {
        assert!(
            !events.iter().any(|e| matches!(e, Event::EnemyAimed { .. })),
            "step {n}: {events:?}"
        );
    }
}

#[test]
fn replay_is_deterministic_on_every_level() {
    let cases = [
        ("scaffold", "wwdwt..d"),
        ("scroll-test", "dddddddd.."),
        ("proving", SMOKE),
        ("grey-box", GREY_BOX_EXIT),
    ];
    for (name, script) in cases {
        let mut a = game(name);
        let mut b = game(name);
        let events_a = run(&mut a, script);
        let events_b = run(&mut b, script);
        assert_eq!(events_a, events_b, "{name}");
        assert_eq!(a.state_hash(), b.state_hash(), "{name}");
    }
}

#[test]
fn state_hash_is_stable_across_replays_of_the_smoke_script() {
    for _ in 0..2 {
        let mut g = game("proving");
        run(&mut g, SMOKE);
        assert_eq!(g.state_hash(), PROVING_SMOKE_STATE);
    }
}
