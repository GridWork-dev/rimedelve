//! Haul and pickups.

use rimedelve_proto::{Command, Compass, Event, Item};
use rimedelve_sim::Pos;
use rimedelve_world::parse_level;

use crate::game::Game;
use crate::haul::{Haul, ItemId, SpotPhase};
use crate::rules::{PartyKind, Rules};
use crate::testkit::{lane, play, rules_with};

fn game(text: &str, kind: PartyKind) -> Game {
    Game::with_party(
        parse_level(text).expect("level parses"),
        Rules::standard().expect("rules"),
        kind,
    )
    .expect("game builds")
}

fn picked(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::PickedUp { .. }))
        .count()
}

fn full(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::HaulFull { .. }))
        .count()
}

fn p(x: u16) -> Pos {
    Pos { x, y: 1, z: 0 }
}

#[test]
fn walking_onto_a_cache_picks_it_up() {
    let mut g = game(&lane("@.F..E"), PartyKind::Villagers);
    assert_eq!(g.haul(), Haul::default());
    assert_eq!(g.fuel_spots(), vec![(p(3), true)]);
    let steps = play(&mut g, "dd");
    assert_eq!(picked(&steps[0]), 0, "the first step is not onto the cache");
    assert_eq!(steps[1].len(), 4, "{:?}", steps[1]);
    assert_eq!(
        steps[1][..3],
        [
            Event::Moved {
                x: 3,
                y: 1,
                z: 0,
                facing: Compass::E
            },
            Event::PickedUp {
                item: Item::FuelCache
            },
            Event::TorchBurned {
                spent: 1,
                left: 118
            },
        ]
    );
    assert!(matches!(steps[1][3], Event::Ticked { .. }));
    assert_eq!(
        g.haul(),
        Haul {
            fuel_caches: 1,
            relics: 0
        }
    );
    assert_eq!(g.fuel_spots(), vec![(p(3), false)]);
    // The spot stays empty for the rest of the descent: stepping off and on gives nothing.
    let again = play(&mut g, "ad.");
    assert_eq!(picked(&again.concat()), 0);
    assert_eq!(g.haul().fuel_caches, 1);
}

#[test]
fn a_relic_always_picks_up() {
    let mut g = game(&lane("@RR.E"), PartyKind::Volunteers);
    let steps = play(&mut g, "dd");
    assert_eq!(picked(&steps.concat()), 2);
    assert_eq!(
        g.haul(),
        Haul {
            fuel_caches: 0,
            relics: 2
        }
    );
    assert_eq!(g.relic_spots(), vec![(p(2), false), (p(3), false)]);
}

#[test]
fn volunteers_stop_at_two_caches() {
    let mut g = game(&lane("@FFF.E"), PartyKind::Volunteers);
    let steps = play(&mut g, "ddd");
    assert_eq!(picked(&steps.concat()), 2);
    assert_eq!(full(&steps[2]), 1, "the third cache is turned away");
    assert_eq!(g.haul().fuel_caches, 2);
    // The third cache is still there to see, and still turned away on the next visit.
    assert_eq!(
        g.fuel_spots(),
        vec![(p(2), false), (p(3), false), (p(4), true)]
    );
    let back = play(&mut g, "ad");
    assert_eq!(full(&back[1]), 1);
    assert_eq!(g.haul().fuel_caches, 2);
}

#[test]
fn villagers_have_no_cap() {
    let mut g = game(&lane("@FFFFF.E"), PartyKind::Villagers);
    let steps = play(&mut g, "ddddd");
    assert_eq!(picked(&steps.concat()), 5);
    assert_eq!(full(&steps.concat()), 0);
    assert_eq!(g.haul().fuel_caches, 5);
}

#[test]
fn a_cap_in_the_rules_text_is_obeyed() {
    // The standard rules give villagers no cap; here theirs is 1.
    let rules = rules_with("villagers_fuel_caches = 0", "villagers_fuel_caches = 1");
    let mut g = Game::with_party(
        parse_level(&lane("@FF.E")).expect("level"),
        rules,
        PartyKind::Villagers,
    )
    .expect("game");
    let steps = play(&mut g, "dd");
    assert_eq!(picked(&steps.concat()), 1);
    assert_eq!(full(&steps[1]), 1);
    // And a volunteer cap of 0 means no cap at all.
    let rules = rules_with("volunteers_fuel_caches = 2", "volunteers_fuel_caches = 0");
    let mut g = Game::with_party(
        parse_level(&lane("@FFFF.E")).expect("level"),
        rules,
        PartyKind::Volunteers,
    )
    .expect("game");
    play(&mut g, "dddd");
    assert_eq!(g.haul().fuel_caches, 4);
}

#[test]
fn a_pickup_costs_what_the_key_says() {
    let rules = rules_with("pickup = 0", "pickup = 2");
    let mut g = Game::with_party(
        parse_level(&lane("@FR.E")).expect("level"),
        rules,
        PartyKind::Villagers,
    )
    .expect("game");
    let start = g.torch();
    play(&mut g, "d");
    assert_eq!(
        g.torch(),
        start - 3,
        "one for the step and two for the cache"
    );
    play(&mut g, "d");
    assert_eq!(g.torch(), start - 6, "the relic costs the same");
    // A step onto a spot with nothing to take costs the step only.
    play(&mut g, "d");
    assert_eq!(g.torch(), start - 7);
}

#[test]
fn a_turned_away_cache_costs_the_step_only() {
    let rules = rules_with("pickup = 0", "pickup = 2");
    let mut g = Game::with_party(
        parse_level(&lane("@FFF.E")).expect("level"),
        rules,
        PartyKind::Volunteers,
    )
    .expect("game");
    play(&mut g, "ddd");
    let before = g.torch();
    play(&mut g, "d");
    assert_eq!(g.torch(), before - 1, "HaulFull is not a pickup");
}

#[test]
fn pickup_is_hashed() {
    let mut a = game(&lane("@.F..E"), PartyKind::Villagers);
    let mut b = game(&lane("@.F..E"), PartyKind::Villagers);
    assert_eq!(a.state_hash(), b.state_hash());
    // A cache that is gone from the start gives another hash than one that is present.
    b.run.fuel[0] = SpotPhase::Gone;
    assert_ne!(a.state_hash(), b.state_hash());
    // Taken is neither present nor gone.
    let before = a.state_hash();
    play(&mut a, "dd");
    assert_eq!(a.run.fuel[0], SpotPhase::Carried);
    let carried = a.state_hash();
    assert_ne!(before, carried);
    a.run.fuel[0] = SpotPhase::Gone;
    assert_ne!(carried, a.state_hash());
}

#[test]
fn a_level_with_no_spots_hashes_a_single_zero_count() {
    let g = game(&lane("@..E"), PartyKind::Villagers);
    let mut h = rimedelve_sim::hash::Fnv1a::new();
    g.hash_haul(&mut h);
    let mut zero = rimedelve_sim::hash::Fnv1a::new();
    zero.write_u64(0);
    assert_eq!(h.finish(), zero.finish());
}

#[test]
fn enemies_never_pick_up() {
    let mut g = game(&lane("@.F.h.E"), PartyKind::Villagers);
    // The party waits at the start. The husk notices it from four tiles away and walks west to
    // it, over the cache, which stays.
    let mut crossed = false;
    for _ in 0..8 {
        g.apply(Command::Wait);
        if g.enemies().iter().any(|e| e.pos == p(3)) {
            crossed = true;
            assert_eq!(g.fuel_spots(), vec![(p(3), true)], "the husk takes nothing");
        }
    }
    assert!(crossed, "the husk walked over the cache cell");
    assert_eq!(g.haul(), Haul::default());
}

#[test]
fn taken_lists_the_items_by_id() {
    let mut g = game(&lane("@RF.E"), PartyKind::Villagers);
    assert!(g.taken().is_empty());
    play(&mut g, "dd");
    let ids = &g.level().ids;
    assert_eq!(
        g.taken(),
        vec![ItemId::Cache(ids.caches[0]), ItemId::Relic(ids.relics[0]),]
    );
}

#[test]
fn a_blocked_move_picks_up_nothing() {
    let mut g = game(&lane("@F.E"), PartyKind::Villagers);
    let events = g.apply(Command::Move(Compass::N));
    assert_eq!(events, [Event::Blocked]);
    assert_eq!(g.haul(), Haul::default());
}
