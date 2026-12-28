//! Doors, water, the freeze rule, Thaw and the hall whose boiler can be cut. These run on a ruin
//! descent ([`Game::ruin_descent`]); a plain game ([`Game::new`]) has none of it.

use rimedelve_proto::{Command, Compass, Event, ThawDenial, ThawTarget};
use rimedelve_sim::Pos;
use rimedelve_world::fixtures::{BLOCKROOM, BRIDGE, DOORROOM, HALL};
use rimedelve_world::{Level, parse_level};

use crate::game::{AMBIENT, Game, Position};
use crate::rules::{PartyKind, Rules, STANDARD_RULES};
use crate::terrain::{DoorState, Opened, Terrain, WaterState};
use crate::testkit::{play, set_torch};

/// The side room has a brazier at (7, 2) beside the door at (6, 2), so the door is
/// warm and still `Open` after the cold has settled in.
const WARMDOOR: &str = "###########\n#@.E..#...#\n#.....D*F.#\n#.....#...#\n###########\n";

/// The change to the rules that turns the braziers' light off, so that a cell beyond
/// the door of `WARMDOOR` is lit only by the party's torch.
const BRAZIER_DARK: (&str, &str) = ("brazier = 5", "brazier = 0");

/// A door and a water cell in the same warm side room, both `Open` / `Liquid`.
const MIXED: &str = "###########\n#@.E..#.~.#\n#.....D*F.#\n#.....#...#\n###########\n";

/// The water near the brazier stays liquid; the last water cell, at (11, 1), is frozen.
const BRIDGE_WARM: &str = "################\n#@.E*~~~~~~~.R.#\n################\n";

/// The party has sealed doors to the north, east and south. The way west is open and
/// leads to the exit in the corner.
const CROSS: &str = "#####\n#ED.#\n#.@D#\n#.D.#\n#####\n";

fn p(x: u16, y: u16) -> Pos {
    Pos { x, y, z: 0 }
}

fn level(text: &str) -> Level {
    parse_level(text).expect("level parses")
}

fn rules_start(start: u16) -> Rules {
    Rules::parse(&STANDARD_RULES.replacen("start = 120", &format!("start = {start}"), 1))
        .expect("rules parse")
}

fn ruin(text: &str) -> Game {
    ruin_on(text, Rules::standard().expect("rules"), &Opened::default())
}

fn ruin_on(text: &str, rules: Rules, opened: &Opened) -> Game {
    Game::ruin_descent(level(text), rules, PartyKind::Villagers, opened).expect("ruin descends")
}

fn door(g: &Game, x: u16, y: u16) -> DoorState {
    match g.terrain(p(x, y)) {
        Terrain::Door(s) => s,
        other => panic!("({x}, {y}) is {other:?}, not a door"),
    }
}

fn water(g: &Game, x: u16, y: u16) -> WaterState {
    match g.terrain(p(x, y)) {
        Terrain::Water(s) => s,
        other => panic!("({x}, {y}) is {other:?}, not water"),
    }
}

fn hold_cold(g: &mut Game, pos: Pos) {
    g.sim.set_source(pos, Some(AMBIENT)).expect("in bounds");
}

fn flat(steps: &[Vec<Event>]) -> Vec<Event> {
    steps.iter().flatten().cloned().collect()
}

fn sealed_events(events: &[Event]) -> Vec<Event> {
    events
        .iter()
        .filter(|e| matches!(e, Event::DoorSealed { .. }))
        .cloned()
        .collect()
}

#[test]
fn a_ruin_descent_starts_settled() {
    let g = ruin(DOORROOM);
    assert_eq!(g.sim.tick(), u64::from(g.rules.ice.settle_ticks));
    assert_eq!(door(&g, 6, 2), DoorState::Sealed, "nothing heats the door");
    assert!(g.sim.is_solid(p(6, 2)));
    // A plain game on the same level has no terrain, and the cold has not settled in.
    let old = Game::new(level(DOORROOM)).expect("game");
    assert_eq!(old.terrain(p(6, 2)), Terrain::Plain);
    assert_eq!(old.sim.tick(), 0);
    assert!(!old.sim.is_solid(p(6, 2)));
}

#[test]
fn a_door_seals_when_its_ice_reaches_the_value() {
    let mut g = ruin(WARMDOOR);
    assert_eq!(door(&g, 6, 2), DoorState::Open, "the brazier keeps it warm");
    assert_eq!(g.sim.ice(p(6, 2)), 0);
    hold_cold(&mut g, p(6, 2));
    let seals_at = u32::from(g.rules.ice.door_seals_at);
    // One tick of cold is one point of ice: the door seals in the step that
    // takes it to the value and not before.
    let steps = seals_at.div_ceil(4);
    for step in 1..steps {
        let events = g.apply(Command::Wait);
        assert!(sealed_events(&events).is_empty(), "step {step}");
        assert_eq!(door(&g, 6, 2), DoorState::Open);
    }
    let events = g.apply(Command::Wait);
    assert_eq!(
        sealed_events(&events),
        vec![Event::DoorSealed { x: 6, y: 2, z: 0 }]
    );
    assert_eq!(door(&g, 6, 2), DoorState::Sealed);
    assert!(g.sim.is_solid(p(6, 2)));
    // The seal is the last event before the closing `Ticked`.
    assert!(matches!(events[events.len() - 2], Event::DoorSealed { .. }));
    assert!(matches!(events.last(), Some(Event::Ticked { .. })));
}

#[test]
fn an_open_door_near_heat_stays_open() {
    let mut g = ruin_on(WARMDOOR, rules_start(4000), &Opened::default());
    let events = flat(&play(&mut g, &".".repeat(500)));
    assert!(sealed_events(&events).is_empty());
    assert_eq!(door(&g, 6, 2), DoorState::Open);
    assert!(g.sim.tick() >= 2000, "at least 2000 ticks of cold went by");
}

#[test]
fn a_door_never_seals_on_the_party() {
    let mut g = ruin(WARMDOOR);
    // Along row 2 to (5, 2), then onto the door cell itself.
    play(&mut g, "cddd");
    let steps = play(&mut g, "d");
    assert_eq!(g.party().0, p(6, 2));
    assert!(
        steps
            .iter()
            .flatten()
            .any(|e| matches!(e, Event::Moved { .. }))
    );
    hold_cold(&mut g, p(6, 2));
    let events = flat(&play(&mut g, &".".repeat(14)));
    assert!(g.sim.ice(p(6, 2)) >= g.rules.ice.door_seals_at);
    assert!(sealed_events(&events).is_empty(), "it waits for the party");
    assert_eq!(door(&g, 6, 2), DoorState::Open);
    // The party steps off: the seal lands in that very step.
    let off = g.apply(Command::Move(Compass::W));
    assert_eq!(
        sealed_events(&off),
        vec![Event::DoorSealed { x: 6, y: 2, z: 0 }]
    );
    assert_eq!(door(&g, 6, 2), DoorState::Sealed);
}

#[test]
fn a_door_never_seals_on_an_enemy() {
    // The party is ten tiles from the door, well outside the husk's notice of 5.
    let text =
        "###############\n#@.E.......#h.#\n#..........D*.#\n#..........#..#\n###############\n";
    let mut g = ruin_on(text, rules_start(4000), &Opened::default());
    assert_eq!(door(&g, 11, 2), DoorState::Open);
    let husk = g.enemy_at(p(12, 1)).expect("the husk stands at (12, 1)");
    g.world
        .query_one_mut::<&mut Position>(husk)
        .expect("a position")
        .0 = p(11, 2);
    hold_cold(&mut g, p(11, 2));
    // Waits with the party far away: the husk does not notice it and stays put.
    let events = flat(&play(&mut g, &".".repeat(14)));
    assert_eq!(g.enemies()[0].pos, p(11, 2), "the husk did not move");
    assert!(g.sim.ice(p(11, 2)) >= g.rules.ice.door_seals_at);
    assert!(sealed_events(&events).is_empty(), "it waits for the husk");
    assert_eq!(door(&g, 11, 2), DoorState::Open);
    // The husk leaves; the next step seals the door.
    g.world
        .query_one_mut::<&mut Position>(husk)
        .expect("a position")
        .0 = p(13, 1);
    let events = g.apply(Command::Wait);
    assert_eq!(
        sealed_events(&events),
        vec![Event::DoorSealed { x: 11, y: 2, z: 0 }]
    );
}

#[test]
fn a_sealed_door_blocks_light_and_movement() {
    let mut g = ruin(DOORROOM);
    play(&mut g, "cddd");
    assert_eq!(g.party().0, p(5, 2));
    // The door's own face is lit; nothing beyond it is, and nothing beyond is seen.
    assert!(g.sim.light(p(6, 2)) > 0, "the face of the door");
    for (x, y) in [(7, 1), (7, 2), (8, 2), (9, 3)] {
        assert_eq!(g.sim.light(p(x, y)), 0, "({x}, {y}) is dark");
        assert!(!g.seen(p(x, y)), "({x}, {y}) is not seen");
    }
    // A move into the door is blocked and free.
    let before = g.state_hash();
    assert_eq!(g.apply(Command::Move(Compass::E)), vec![Event::Blocked]);
    assert_eq!(g.state_hash(), before);
    assert!(!g.can_enter(p(6, 2)));
}

#[test]
fn no_light_beyond_a_door_sealed_at_construction() {
    let g = ruin(DOORROOM);
    assert_eq!(door(&g, 6, 2), DoorState::Sealed);
    for y in 1..=3 {
        for x in 7..=9 {
            assert_eq!(g.sim.light(p(x, y)), 0, "({x}, {y})");
            assert!(!g.seen(p(x, y)), "({x}, {y})");
        }
    }
}

#[test]
fn no_light_beyond_a_door_that_seals_after_a_step() {
    let dark = Rules::parse(&STANDARD_RULES.replacen(BRAZIER_DARK.0, BRAZIER_DARK.1, 1))
        .expect("rules parse");
    // The party walks to (3, 2), waits and steps to (4, 2): with the door open, the
    // torch lights (9, 2) from (4, 2) and not from (3, 2).
    let walk = |cold: bool| {
        let mut g = ruin_on(WARMDOOR, dark.clone(), &Opened::default());
        assert_eq!(door(&g, 6, 2), DoorState::Open);
        if cold {
            hold_cold(&mut g, p(6, 2));
        }
        let mut events = flat(&play(&mut g, "cd"));
        events.extend(flat(&play(&mut g, &".".repeat(7))));
        assert_eq!(g.party().0, p(3, 2));
        assert_eq!(g.sim.light(p(9, 2)), 0, "too far for the torch");
        assert!(!g.seen(p(9, 2)));
        assert!(sealed_events(&events).is_empty());
        events.extend(g.apply(Command::Move(Compass::E)));
        (g, events)
    };
    let (open, events) = walk(false);
    assert!(sealed_events(&events).is_empty());
    assert!(
        open.sim.light(p(9, 2)) > 0,
        "the open door lets the light in"
    );
    assert!(open.seen(p(9, 2)));
    let (sealed, events) = walk(true);
    assert_eq!(
        sealed_events(&events),
        vec![Event::DoorSealed { x: 6, y: 2, z: 0 }]
    );
    assert_eq!(sealed.party().0, p(4, 2));
    assert_eq!(
        sealed.sim.light(p(9, 2)),
        0,
        "freeze, then relight: the sealed door stops the light of the same step"
    );
    assert!(!sealed.seen(p(9, 2)));
}

#[test]
fn thaw_opens_a_sealed_door_for_good() {
    let mut g = ruin(DOORROOM);
    play(&mut g, "cddd");
    assert_eq!(g.party(), (p(5, 2), Compass::E));
    assert_eq!(g.thaw_target(), Some(ThawTarget::Door { x: 6, y: 2, z: 0 }));
    let torch = g.torch();
    let price = g.rules.thaw_price(g.rules.thaw.block_percent);
    let events = g.apply(Command::Thaw);
    assert_eq!(
        events[..3],
        [
            Event::Thawed {
                target: ThawTarget::Door { x: 6, y: 2, z: 0 }
            },
            Event::DoorMelted { x: 6, y: 2, z: 0 },
            Event::TorchBurned {
                spent: price,
                left: torch - price
            },
        ],
        "{events:?}"
    );
    assert_eq!(g.torch(), torch - price);
    assert_eq!(door(&g, 6, 2), DoorState::Melted);
    assert!(!g.sim.is_solid(p(6, 2)));
    assert!(g.can_enter(p(6, 2)));
    // The party walks through.
    play(&mut g, "d");
    assert_eq!(g.party().0, p(6, 2));
    // Two later descents on the same ruin: still open, never sealed again, even
    // after 4000 ticks of cold.
    let opened = g.opened();
    assert_eq!(opened.doors.len(), 1);
    for _ in 0..2 {
        let mut next = ruin_on(DOORROOM, rules_start(1500), &opened);
        assert_eq!(door(&next, 6, 2), DoorState::Melted);
        assert!(!next.sim.is_solid(p(6, 2)));
        let events = flat(&play(&mut next, &".".repeat(1000)));
        assert!(next.sim.tick() >= 4000);
        assert!(sealed_events(&events).is_empty());
        assert_eq!(door(&next, 6, 2), DoorState::Melted);
        assert_eq!(next.opened(), opened);
    }
}

#[test]
fn thaw_needs_the_whole_price() {
    let price = |g: &Game| g.rules.thaw_price(g.rules.thaw.block_percent);
    let mut g = ruin(DOORROOM);
    play(&mut g, "cddd");
    let p6 = price(&g);
    assert_eq!(p6, 6);
    // One below the price: denied, free, nothing changes.
    set_torch(&mut g, p6 - 1);
    let before = g.state_hash();
    assert_eq!(
        g.apply(Command::Thaw),
        vec![Event::ThawDenied {
            why: ThawDenial::Torch
        }]
    );
    assert_eq!(g.state_hash(), before);
    assert_eq!(g.torch(), p6 - 1);
    assert_eq!(door(&g, 6, 2), DoorState::Sealed);
    // At the price: it works and leaves exactly the difference (here 0).
    set_torch(&mut g, p6);
    let events = g.apply(Command::Thaw);
    assert!(matches!(events[0], Event::Thawed { .. }), "{events:?}");
    assert_eq!(g.torch(), 0);
    assert!(events.contains(&Event::TorchOut));
    // Above the price: the torch drops by the price and no more.
    let mut g = ruin(DOORROOM);
    play(&mut g, "cddd");
    set_torch(&mut g, p6 + 2);
    g.apply(Command::Thaw);
    assert_eq!(g.torch(), 2);
}

#[test]
fn thaw_with_nothing_there_is_free() {
    let mut g = ruin(DOORROOM);
    assert_eq!(g.thaw_target(), None);
    let before = g.state_hash();
    let torch = g.torch();
    assert_eq!(
        g.apply(Command::Thaw),
        vec![Event::ThawDenied {
            why: ThawDenial::NothingThere
        }]
    );
    assert_eq!(g.state_hash(), before);
    assert_eq!(g.torch(), torch);
    // A plain game never has anything to thaw, even beside a `D`.
    let mut old = Game::new(level(DOORROOM)).expect("game");
    play(&mut old, "cddd");
    assert_eq!(old.thaw_target(), None);
    assert_eq!(
        old.apply(Command::Thaw),
        vec![Event::ThawDenied {
            why: ThawDenial::NothingThere
        }]
    );
}

#[test]
fn thaw_picks_the_faced_target_then_an_orthogonal_one_in_n_e_s_w_order() {
    let mut g = ruin(CROSS);
    // Sealed doors at N (2, 1), E (3, 2) and S (2, 3); the party starts facing N.
    for (x, y) in [(2, 1), (3, 2), (2, 3)] {
        assert_eq!(door(&g, x, y), DoorState::Sealed, "({x}, {y})");
    }
    assert_eq!(g.party(), (p(2, 2), Compass::N));
    assert_eq!(g.thaw_target(), Some(ThawTarget::Door { x: 2, y: 1, z: 0 }));
    // Turn east: out west and back.
    play(&mut g, "ad");
    assert_eq!(g.party(), (p(2, 2), Compass::E));
    let first = g.apply(Command::Thaw);
    assert_eq!(
        first[0],
        Event::Thawed {
            target: ThawTarget::Door { x: 3, y: 2, z: 0 }
        },
        "the faced door goes first, though N comes first in the order"
    );
    // East is melted now: N, then S.
    assert_eq!(g.thaw_target(), Some(ThawTarget::Door { x: 2, y: 1, z: 0 }));
    g.apply(Command::Thaw);
    assert_eq!(g.thaw_target(), Some(ThawTarget::Door { x: 2, y: 3, z: 0 }));
    g.apply(Command::Thaw);
    assert_eq!(g.thaw_target(), None);
}

#[test]
fn a_door_in_a_side_wall_can_be_thawed_without_facing_it() {
    let text = "#######\n#@...E#\n###D###\n#######\n";
    let mut g = ruin(text);
    play(&mut g, "dd");
    assert_eq!(g.party(), (p(3, 1), Compass::E));
    assert_eq!(g.thaw_target(), Some(ThawTarget::Door { x: 3, y: 2, z: 0 }));
    let events = g.apply(Command::Thaw);
    assert!(events.contains(&Event::DoorMelted { x: 3, y: 2, z: 0 }));
}

#[test]
fn water_freezes_and_carries_the_party() {
    let mut g = ruin(BRIDGE);
    for x in 5..=7 {
        assert_eq!(water(&g, x, 1), WaterState::Ice, "x = {x}");
    }
    // Walk across to the relic's cell on the far side.
    play(&mut g, "dddddddd");
    assert_eq!(g.party().0, p(9, 1));
    // Nothing thaws behind the party in the next 2000 ticks.
    let mut long = ruin_on(BRIDGE, rules_start(4000), &Opened::default());
    let events = flat(&play(&mut long, &format!("dddddddd{}", ".".repeat(500))));
    assert_eq!(long.party().0, p(9, 1));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::WaterThawed { .. } | Event::WaterFroze { .. })),
        "the bridge is frozen and stays so"
    );
}

#[test]
fn a_move_into_liquid_is_blocked_and_free() {
    let mut g = ruin(BRIDGE_WARM);
    assert_eq!(water(&g, 5, 1), WaterState::Liquid, "beside the brazier");
    assert_eq!(water(&g, 11, 1), WaterState::Ice, "far from the brazier");
    play(&mut g, "dd");
    assert_eq!(g.party().0, p(3, 1));
    // The brazier cell is open floor; step onto it and face the water.
    play(&mut g, "d");
    assert_eq!(g.party().0, p(4, 1));
    let before = g.state_hash();
    let torch = g.torch();
    assert_eq!(g.apply(Command::Move(Compass::E)), vec![Event::Blocked]);
    assert_eq!(
        g.state_hash(),
        before,
        "free: nothing moved, burned or ticked"
    );
    assert_eq!(g.torch(), torch);
    assert!(!g.can_enter(p(5, 1)));
    assert!(g.can_enter(p(11, 1)), "frozen water is floor");
}

#[test]
fn ice_never_melts_under_the_party() {
    let mut g = ruin_on(BRIDGE, rules_start(4000), &Opened::default());
    // Onto the first ice cell, then warm it so its ice runs down to the thaw value.
    play(&mut g, "dd");
    play(&mut g, "d");
    assert_eq!(g.party().0, p(4, 1));
    play(&mut g, "d");
    assert_eq!(g.party().0, p(5, 1));
    assert_eq!(water(&g, 5, 1), WaterState::Ice);
    g.sim.set_source(p(5, 1), Some(640)).expect("in bounds");
    let events = flat(&play(&mut g, &".".repeat(40)));
    assert_eq!(g.sim.ice(p(5, 1)), 0, "the cell has no ice left");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::WaterThawed { x: 5, y: 1, z: 0 })),
        "it holds while the party stands there"
    );
    assert_eq!(water(&g, 5, 1), WaterState::Ice);
    // The party steps back onto the land: the water thaws in that step.
    let off = g.apply(Command::Move(Compass::W));
    assert!(
        off.contains(&Event::WaterThawed { x: 5, y: 1, z: 0 }),
        "{off:?}"
    );
    assert_eq!(water(&g, 5, 1), WaterState::Liquid);
}

#[test]
fn ice_never_melts_under_an_enemy() {
    let text = "##############\n#@.E.~~~.R...#\n#...h........#\n##############\n";
    let mut g = ruin_on(text, rules_start(4000), &Opened::default());
    let husk = g.enemy_at(p(4, 2)).expect("a husk at (4, 2)");
    // Put it on the last ice cell, six tiles from the party and so out of its
    // notice of 5, and warm that cell.
    g.world
        .query_one_mut::<&mut Position>(husk)
        .expect("a position")
        .0 = p(7, 1);
    g.sim.set_source(p(7, 1), Some(640)).expect("in bounds");
    let events = flat(&play(&mut g, &".".repeat(40)));
    assert_eq!(g.enemies()[0].pos, p(7, 1), "the husk stayed");
    assert_eq!(g.sim.ice(p(7, 1)), 0);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::WaterThawed { x: 7, y: 1, z: 0 })),
        "it holds under the husk"
    );
    g.world
        .query_one_mut::<&mut Position>(husk)
        .expect("a position")
        .0 = p(4, 2);
    let events = g.apply(Command::Wait);
    assert!(
        events.contains(&Event::WaterThawed { x: 7, y: 1, z: 0 }),
        "{events:?}"
    );
}

#[test]
fn the_boiler_lights_until_it_is_cut() {
    let mut g = ruin(HALL);
    assert!(!g.boiler_cut());
    // (11, 1) is three tiles from the boiler at (8, 1): its light is 1 there.
    assert_eq!(g.sim.light(p(11, 1)), 1, "the boiler lights the hall");
    play(&mut g, "ddd");
    assert_eq!(g.party().0, p(4, 1));
    assert_eq!(g.sim.light(p(11, 1)), 1, "still lit before the trigger");
    let events = g.apply(Command::Move(Compass::E));
    assert_eq!(g.party().0, p(5, 1));
    assert!(events.contains(&Event::BoilerCut), "{events:?}");
    assert!(g.boiler_cut());
    assert_eq!(
        g.sim.light(p(11, 1)),
        0,
        "dark behind the cut, in the same step"
    );
    assert_eq!(g.sim.light(p(5, 1)), g.profile().light);
}

#[test]
fn the_boiler_is_cut_by_the_first_trigger_only() {
    let mut g = ruin(HALL);
    let first = flat(&play(&mut g, "dddd"));
    assert_eq!(
        first
            .iter()
            .filter(|e| matches!(e, Event::BoilerCut))
            .count(),
        1
    );
    let again = flat(&play(&mut g, "ada"));
    assert!(
        !again.iter().any(|e| matches!(e, Event::BoilerCut)),
        "the trigger works once"
    );
    assert!(g.boiler_cut());
    // The boiler no longer holds its cell at a temperature.
    let boiler = g.level.boiler.expect("a boiler");
    assert!(g.sim.temp(boiler) < 640);
}

#[test]
fn the_hall_freezes_after_the_cut() {
    let mut g = ruin_on(HALL, rules_start(4000), &Opened::default());
    assert_eq!(water(&g, 9, 1), WaterState::Liquid);
    for x in 10..=17 {
        assert_eq!(water(&g, x, 1), WaterState::Ice, "x = {x}");
    }
    let mut cut_at = None;
    let mut froze_at = None;
    for step in 1..=60 {
        let command = if step <= 4 {
            Command::Move(Compass::E)
        } else {
            Command::Wait
        };
        let events = g.apply(command);
        if events.contains(&Event::BoilerCut) {
            cut_at = Some(step);
        }
        if events.contains(&Event::WaterFroze { x: 9, y: 1, z: 0 }) {
            froze_at = Some(step);
            break;
        }
    }
    let (cut, froze) = (cut_at.expect("the cut"), froze_at.expect("the freeze"));
    let steps = froze - cut + 1;
    assert!(
        (8..=20).contains(&steps),
        "the hall froze {steps} steps after the cut (expected 8 to 20)"
    );
    assert_eq!(water(&g, 9, 1), WaterState::Ice);
}

#[test]
fn ice_blocks_are_solid_until_thawed() {
    let mut g = ruin(BLOCKROOM);
    assert_eq!(g.terrain(p(5, 1)), Terrain::IceBlock { thawed: false });
    assert!(g.sim.is_solid(p(5, 1)));
    play(&mut g, "ddd");
    assert_eq!(g.party().0, p(4, 1));
    assert_eq!(g.apply(Command::Move(Compass::E)), vec![Event::Blocked]);
    assert_eq!(
        g.thaw_target(),
        Some(ThawTarget::IceBlock { x: 5, y: 1, z: 0 })
    );
    let events = g.apply(Command::Thaw);
    assert_eq!(
        events[0],
        Event::Thawed {
            target: ThawTarget::IceBlock { x: 5, y: 1, z: 0 }
        }
    );
    assert!(!events.iter().any(|e| matches!(e, Event::DoorMelted { .. })));
    assert_eq!(g.terrain(p(5, 1)), Terrain::IceBlock { thawed: true });
    assert!(!g.sim.is_solid(p(5, 1)));
    play(&mut g, "d");
    assert_eq!(g.party().0, p(5, 1));
    // Every later descent starts with it open.
    let opened = g.opened();
    assert_eq!(opened.blocks.len(), 1);
    assert!(opened.doors.is_empty());
    let next = ruin_on(BLOCKROOM, Rules::standard().expect("rules"), &opened);
    assert_eq!(next.terrain(p(5, 1)), Terrain::IceBlock { thawed: true });
    assert!(!next.sim.is_solid(p(5, 1)));
    // And a descent with nothing opened has it closed again.
    assert!(ruin(BLOCKROOM).sim.is_solid(p(5, 1)));
}

#[test]
fn terrain_events_come_in_a_fixed_order() {
    let mut g = ruin(MIXED);
    assert_eq!(door(&g, 6, 2), DoorState::Open);
    assert_eq!(water(&g, 8, 1), WaterState::Liquid);
    hold_cold(&mut g, p(6, 2));
    hold_cold(&mut g, p(8, 1));
    let mut seen = Vec::new();
    for _ in 0..12 {
        let events = g.apply(Command::Wait);
        seen.extend(
            events
                .into_iter()
                .filter(|e| matches!(e, Event::DoorSealed { .. } | Event::WaterFroze { .. })),
        );
        if seen.len() >= 2 {
            break;
        }
    }
    // Both change in the same step; reading order puts the water (y = 1) first
    // although doors are processed first.
    assert_eq!(
        seen,
        vec![
            Event::WaterFroze { x: 8, y: 1, z: 0 },
            Event::DoorSealed { x: 6, y: 2, z: 0 },
        ]
    );
}

#[test]
fn state_hash_covers_terrain() {
    let base = ruin(MIXED).state_hash();
    let mut door_changed = ruin(MIXED);
    door_changed.terrain.as_mut().expect("terrain").doors[0] = DoorState::Melted;
    assert_ne!(door_changed.state_hash(), base);
    let mut sealed = ruin(MIXED);
    sealed.terrain.as_mut().expect("terrain").doors[0] = DoorState::Sealed;
    assert_ne!(sealed.state_hash(), base);
    assert_ne!(sealed.state_hash(), door_changed.state_hash());
    let mut water_changed = ruin(MIXED);
    water_changed.terrain.as_mut().expect("terrain").water[0] = WaterState::Ice;
    assert_ne!(water_changed.state_hash(), base);
    let mut cut = ruin(MIXED);
    cut.terrain.as_mut().expect("terrain").cut = true;
    assert_ne!(cut.state_hash(), base);
    let block_base = ruin(BLOCKROOM).state_hash();
    let mut thawed = ruin(BLOCKROOM);
    thawed.terrain.as_mut().expect("terrain").blocks[0] = true;
    assert_ne!(thawed.state_hash(), block_base);
}

#[test]
fn a_plain_game_treats_doors_and_water_as_floor() {
    let mut g = Game::new(level(DOORROOM)).expect("game");
    assert_eq!(g.terrain(p(6, 2)), Terrain::Plain);
    play(&mut g, "cdddd");
    assert_eq!(g.party().0, p(6, 2), "the party walks through the D");
    let mut b = Game::new(level(BRIDGE)).expect("game");
    assert_eq!(b.terrain(p(5, 1)), Terrain::Plain);
    play(&mut b, "ddddd");
    assert_eq!(
        b.party().0,
        p(6, 1),
        "water is floor without a ruin descent"
    );
}

// ---- what the party knows, and how it moves ----

/// A long room, 21 cells wide: the party starts at (1, 1) in the west, a wall at
/// column 14 has `feature` at (14, 2) (a door `D` or a water cell `~`) and a brazier
/// beside it at (15, 2) keeps it warm, so it starts open or liquid. The entrance is
/// in the east room at (18, 1), beyond the feature.
fn dark_room(feature: char) -> String {
    let wall = "#".repeat(21);
    let row1 = format!("#@.{}#.{}E.#", ".".repeat(11), "..");
    let row2 = format!("#{}{feature}*....#", ".".repeat(13));
    let row3 = format!("#{}#.....#", ".".repeat(13));
    format!("{wall}\n{row1}\n{row2}\n{row3}\n{wall}\n")
}

/// The standard rules with the braziers' light off. They still give heat.
fn braziers_dark() -> Rules {
    Rules::parse(&STANDARD_RULES.replacen("brazier = 5", "brazier = 0", 1)).expect("rules parse")
}

#[test]
fn a_door_that_seals_in_the_dark_is_remembered_open_until_it_is_seen_again() {
    let text = dark_room('D');
    let mut g = ruin_on(&text, braziers_dark(), &Opened::default());
    let door = p(14, 2);
    assert_eq!(
        self::door(&g, 14, 2),
        DoorState::Open,
        "warm: open at the start"
    );
    hold_cold(&mut g, door);
    // Walk east until the torch lights the door (five cells away): seen, open.
    play(&mut g, "cddddddd");
    assert_eq!(g.party().0, p(9, 2));
    assert!(g.sim.light(door) > 0 && g.seen(door));
    assert_eq!(g.remembered_terrain(door), Terrain::Door(DoorState::Open));
    assert!(
        g.steps_home().is_some(),
        "the way home is open: the door is"
    );
    // Walk away: the door is dark from here on and seals in the dark at step 10.
    let mut events = Vec::new();
    for _ in 0..5 {
        events.extend(g.apply(Command::Move(Compass::W)));
    }
    assert!(
        events.contains(&Event::DoorSealed { x: 14, y: 2, z: 0 }),
        "it sealed while the party was away"
    );
    assert_eq!(g.sim.light(door), 0, "dark");
    assert_eq!(
        g.terrain(door),
        Terrain::Door(DoorState::Sealed),
        "the truth"
    );
    assert_eq!(
        g.remembered_terrain(door),
        Terrain::Door(DoorState::Open),
        "the map still shows what was last seen"
    );
    // The way home uses the door as it really is. So the player can tell that the way closed in
    // the dark: there is no number of steps any more.
    assert_eq!(g.steps_home(), None);
    assert_eq!(g.thaw_target(), None);
    // Back in the light the map learns it.
    play(&mut g, "ddddd");
    assert!(g.sim.light(door) > 0);
    assert_eq!(g.remembered_terrain(door), Terrain::Door(DoorState::Sealed));
}

#[test]
fn an_adjacent_door_that_seals_with_the_torch_out_is_not_a_thaw_target() {
    // The party stands beside a warm, open door, then its torch goes out and the door
    // seals in the dark: the party saw it open, so it is not named or thawed.
    let mut g = ruin_on(WARMDOOR, braziers_dark(), &Opened::default());
    play(&mut g, "cddd");
    assert_eq!(g.party().0, p(5, 2));
    assert_eq!(door(&g, 6, 2), DoorState::Open);
    assert_eq!(g.thaw_target(), None, "an open door is not a target");
    set_torch(&mut g, 0);
    hold_cold(&mut g, p(6, 2));
    let events = flat(&play(&mut g, &".".repeat(11)));
    assert!(events.contains(&Event::DoorSealed { x: 6, y: 2, z: 0 }));
    assert_eq!(g.sim.light(p(6, 2)), 0, "dark: no torch, no brazier light");
    assert_eq!(door(&g, 6, 2), DoorState::Sealed, "the truth");
    assert_eq!(
        g.remembered_terrain(p(6, 2)),
        Terrain::Door(DoorState::Open)
    );
    assert_eq!(g.thaw_target(), None, "the party has not seen it sealed");
    let before = g.state_hash();
    assert_eq!(
        g.apply(Command::Thaw),
        vec![Event::ThawDenied {
            why: ThawDenial::NothingThere
        }]
    );
    assert_eq!(g.state_hash(), before, "free");
}

#[test]
fn water_that_freezes_out_of_sight_is_remembered_liquid() {
    let text = dark_room('~');
    let mut g = ruin_on(&text, braziers_dark(), &Opened::default());
    let cell = p(14, 2);
    assert_eq!(water(&g, 14, 2), WaterState::Liquid);
    hold_cold(&mut g, cell);
    play(&mut g, "cddddddd");
    assert_eq!(
        g.remembered_terrain(cell),
        Terrain::Water(WaterState::Liquid)
    );
    let mut events = Vec::new();
    for _ in 0..5 {
        events.extend(g.apply(Command::Move(Compass::W)));
    }
    assert!(
        events.contains(&Event::WaterFroze { x: 14, y: 2, z: 0 }),
        "it froze while the party was away"
    );
    assert_eq!(g.terrain(cell), Terrain::Water(WaterState::Ice));
    assert_eq!(
        g.remembered_terrain(cell),
        Terrain::Water(WaterState::Liquid)
    );
    play(&mut g, "ddddd");
    assert_eq!(g.remembered_terrain(cell), Terrain::Water(WaterState::Ice));
}

#[test]
fn thaw_names_only_what_the_party_has_seen() {
    let mut g = ruin(DOORROOM);
    play(&mut g, "cddd");
    assert_eq!(g.thaw_target(), Some(ThawTarget::Door { x: 6, y: 2, z: 0 }));
    // Make the door's cell unseen: the thaw names nothing, and the refusal does not
    // tell that a door is there.
    let i = g.level.dims.index(p(6, 2)).expect("in bounds");
    g.seen[i] = false;
    assert_eq!(g.thaw_target(), None);
    let before = g.state_hash();
    assert_eq!(
        g.apply(Command::Thaw),
        vec![Event::ThawDenied {
            why: ThawDenial::NothingThere
        }]
    );
    assert_eq!(g.state_hash(), before, "free");
    // With nothing to thaw the answer is the same.
    let mut empty = ruin(DOORROOM);
    assert_eq!(empty.thaw_target(), None);
    assert_eq!(
        empty.apply(Command::Thaw),
        vec![Event::ThawDenied {
            why: ThawDenial::NothingThere
        }]
    );
}

#[test]
fn two_liquid_cells_block_the_diagonal_between_them() {
    let text = "######\n#@~..#\n#~*.E#\n######\n";
    let mut g = ruin(text);
    assert_eq!(water(&g, 2, 1), WaterState::Liquid);
    assert_eq!(water(&g, 1, 2), WaterState::Liquid);
    let before = g.state_hash();
    assert_eq!(g.apply(Command::Move(Compass::SE)), vec![Event::Blocked]);
    assert_eq!(g.state_hash(), before, "a blocked move is free");
    assert_eq!(g.steps_home(), None, "boxed in by water");
    assert!(g.walk_lane(p(1, 1), Compass::SE).is_none());
    // In a plain game the same cells are floor, and the diagonal works.
    let mut old = Game::new(level(text)).expect("game");
    assert_ne!(old.apply(Command::Move(Compass::SE)), vec![Event::Blocked]);
}

#[test]
fn an_enemy_behind_a_water_channel_routes_around_it() {
    // A warm column of water (4, 1) and (4, 2) between the husk and the party; the
    // way round is along row 3.
    let text = "#########\n#@.*~.h.#\n#..*~...#\n#..*...E#\n#########\n";
    let mut g = ruin_on(text, rules_start(400), &Opened::default());
    assert_eq!(water(&g, 4, 1), WaterState::Liquid);
    assert_eq!(water(&g, 4, 2), WaterState::Liquid);
    let events = flat(&play(&mut g, &".".repeat(30)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::EnemyMoved { y: 3, .. })),
        "the husk went round by row 3"
    );
    assert!(
        events.iter().any(|e| matches!(e, Event::PartyHit { .. })),
        "and reached the party"
    );
}

/// `reach::step_landing` repeats the rule by which the party moves: for every cell and
/// direction of a level it must agree with `Game::step_landing`.
fn assert_reach_agrees_with_movement(level: Level) {
    use rimedelve_world::reach::{Passable, STEPS, open_mask, step_landing};
    let everything_open = Passable {
        door_open: level.doors.clone(),
        water_walkable: level.water.clone(),
        blocks_open: level.ice_blocks.clone(),
    };
    let open = open_mask(&level, &everything_open);
    let g = Game::new(level.clone()).expect("game");
    let dirs: Vec<(Compass, (i32, i32))> = Compass::ALL.iter().map(|&c| (c, c.delta())).collect();
    assert_eq!(dirs.len(), STEPS.len());
    for z in (0..level.dims.d).step_by(2) {
        for y in 0..level.dims.h {
            for x in 0..level.dims.w {
                let from = Pos { x, y, z };
                let i = level.dims.index(from).expect("in bounds");
                if !open[i] {
                    continue;
                }
                for &(dir, delta) in &dirs {
                    assert_eq!(
                        step_landing(&level, &open, from, delta),
                        g.step_landing(from, dir),
                        "{from:?} by {dir:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn reachability_agrees_with_movement_next_to_stairs() {
    use rimedelve_world::fixtures::{ISLANDLANDING, OPENLANDING, TWOFLOOR, ruin_of};
    // Two stairs flank the cell a legal diagonal reaches.
    let flanked = [
        "#####\n#@>.#\n#>.E#\n#####\n",
        "#####\n#<<.#\n#...#\n#####\n",
    ];
    for floors in [&flanked, &TWOFLOOR, &ISLANDLANDING, &OPENLANDING] {
        assert_reach_agrees_with_movement(ruin_of(floors).expect("parses"));
    }
    for text in [DOORROOM, BRIDGE, BLOCKROOM, HALL] {
        assert_reach_agrees_with_movement(level(text));
    }
    // The diagonal onto (2, 2) from the start is legal: both neighbours are stairs,
    // which are open cells for the corner rule.
    let g = Game::new(ruin_of(&flanked).expect("parses")).expect("game");
    assert_eq!(g.step_landing(p(1, 1), Compass::SE), Some(p(2, 2)));
}
