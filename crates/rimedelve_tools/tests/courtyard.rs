//! The courtyard level (`assets/levels/courtyard.txt`, a scene for testing the renderer) loads,
//! validates and plays. The tests assert the outcome and the shape of the level, never a state
//! hash: a hash would change with every tuning of the light values in `assets/data/rules.txt`, and
//! this level is not a test of the rules.

use rimedelve_game::{Outcome, PartyKind};
use rimedelve_tools::replay::{STANDARD_RULES_PATH, load_level, load_rules, parse_keys, play};
use rimedelve_world::{Dims, Pos, check_connectivity};
use std::error::Error;
use std::process::Command as Process;

type TestResult = Result<(), Box<dyn Error>>;

const LEVEL: &str = "assets/levels/courtyard.txt";

fn level_path() -> String {
    format!("{}/../../{LEVEL}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn the_level_loads_with_the_expected_geometry() -> TestResult {
    let root = rimedelve_tools::default_root();
    let level = load_level(LEVEL, &root)?;
    assert_eq!(level.dims, Dims { w: 24, h: 20, d: 1 });
    assert_eq!(
        level.start,
        Pos { x: 11, y: 18, z: 0 },
        "outside the gate, south of the river (y 16 and 17)"
    );
    assert_eq!(level.exit, Pos { x: 11, y: 2, z: 0 }, "in the tower room");
    assert_eq!(level.doors, vec![Pos { x: 11, y: 14, z: 0 }], "the gate");
    assert_eq!(
        level.sources,
        vec![
            (Pos { x: 14, y: 6, z: 0 }, 640),
            (Pos { x: 4, y: 9, z: 0 }, 640)
        ],
        "the brazier, then the furnace, in reading order"
    );
    assert!(level.spawns.is_empty(), "a calm scene without enemies");
    assert_eq!(
        level.sky.len(),
        312,
        "the yard and the approach are open sky"
    );
    for p in [level.start, level.exit, level.doors[0]] {
        assert!(!level.sky.contains(&p), "{p:?} is not a sky tile");
    }
    for (p, _) in &level.sources {
        assert!(!level.sky.contains(p), "a fire tile is a fire, not sky");
    }
    assert_eq!(check_connectivity(&level), Ok(()));
    Ok(())
}

/// The tower arch is exactly two tiles wide, (11, 4) and (12, 4), in a wall that runs from the
/// tower's corners. An edit that narrows or widens it changes the scene and fails here.
#[test]
fn the_tower_arch_is_two_tiles_wide() -> TestResult {
    let root = rimedelve_tools::default_root();
    let level = load_level(LEVEL, &root)?;
    let solid = |x: u16, y: u16| {
        level
            .dims
            .index(Pos { x, y, z: 0 })
            .is_some_and(|i| level.solid[i])
    };
    let row: Vec<bool> = (9..=14).map(|x| solid(x, 4)).collect();
    assert_eq!(
        row,
        [true, true, false, false, true, true],
        "row 4, x 9 to 14: the wall, the arch at x 11 and 12, the wall"
    );
    assert!(!solid(11, 4) && !solid(12, 4));
    // The room behind it and the yard in front are open at the arch's two columns.
    for x in [11, 12] {
        assert!(
            !solid(x, 3) && !solid(x, 5),
            "the arch at x {x} is a way through"
        );
    }
    Ok(())
}

#[test]
fn validate_level_accepts_it() -> TestResult {
    let out = Process::new(env!("CARGO_BIN_EXE_rimedelve_tools"))
        .args(["validate-level", &level_path()])
        .output()?;
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n");
    Ok(())
}

/// Walks through the gate, up the courtyard and through the tower arch to the exit, then climbs
/// out. The walk is 16 steps and the torch holds 120 units, one for each step, so the party gets
/// there long before the torch is out.
#[test]
fn the_party_walks_from_outside_the_gate_to_the_exit() -> TestResult {
    let root = rimedelve_tools::default_root();
    let level = load_level(LEVEL, &root)?;
    let rules = load_rules(STANDARD_RULES_PATH, &root)?;
    let keys = parse_keys(&format!("{}u", "w".repeat(16)))?;
    let run = play(level, rules, PartyKind::Villagers, &keys)?;
    assert_eq!(run.game.outcome(), Outcome::Extracted);
    Ok(())
}

/// A prop from the dressing is only decoration: it does not make its tile solid, so the party can
/// stand on the furnace's tile.
#[test]
fn a_prop_does_not_block_the_party() -> TestResult {
    let root = rimedelve_tools::default_root();
    let level = load_level(LEVEL, &root)?;
    let rules = load_rules(STANDARD_RULES_PATH, &root)?;
    // North from (11, 18) through the river and the gate to row 9, then west along it onto the
    // furnace tile (4, 9).
    let keys = parse_keys(&format!("{}{}", "w".repeat(9), "a".repeat(7)))?;
    let run = play(level, rules, PartyKind::Villagers, &keys)?;
    assert_eq!(run.game.outcome(), Outcome::Ongoing);
    let furnace = Pos { x: 4, y: 9, z: 0 };
    assert_eq!(
        run.game.party().0,
        furnace,
        "the party stands on the furnace tile"
    );
    // The dressing places the furnace prop on that same tile.
    Ok(())
}
