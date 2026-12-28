//! `rimedelve_tools validate-ruin` and `assign-ids`.
//!
//! The tests use small ruins drawn for one purpose each; `ruin_authored.rs` tests the ruin that
//! the game is played on. Every check from V0 to V6 has a test that makes it fail and reads its
//! name, except V2, which no ruin can fail. V1 is also held against two independent
//! implementations: an exhaustive search over every door and water state
//! (`validator_agrees_with_brute_force`) and the game's own `steps_home`
//! (`validator_agrees_with_steps_home`).

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

use rimedelve_game::fixtures::{
    BLOCKROOM, BRIDGE, DOORROOM, HALL, ISLANDLANDING, OPENLANDING, TWOFLOOR,
};
use rimedelve_game::{
    Command as Cmd, Compass, DoorState, Game, Level, Opened, PartyKind, Pos, Rules, STANDARD_RULES,
    Terrain, WaterState,
};
use rimedelve_tools::validate::ruin::{
    Options, Report, Violation, check_best_case, check_heat, check_literal_fill, check_placement,
    check_spine, longest_descent_ticks, rooms, validate_level, validate_texts,
};
use rimedelve_world::ruin::level_from_floors;

type TestResult = Result<(), Box<dyn Error>>;

// ---- helpers -----------------------------------------------------------------

/// The standard rules with `caches_total` set to the fixture's own `F` count.
fn rules_for(floors: &[&str]) -> Result<Rules, Box<dyn Error>> {
    let caches = floors.iter().map(|f| f.matches('F').count()).sum::<usize>();
    rules_with_caches(caches)
}

fn rules_with_caches(caches: usize) -> Result<Rules, Box<dyn Error>> {
    let text = STANDARD_RULES
        .replacen("caches_total = 13", &format!("caches_total = {caches}"), 1)
        .replacen(
            "fuel_caches = 4",
            &format!("fuel_caches = {}", caches.min(4)),
            1,
        );
    Ok(Rules::parse(&text).map_err(|e| format!("rules: {e:?}"))?)
}

fn manifest_for(floors: usize) -> String {
    (1..=floors)
        .map(|i| format!("floor {i} floor-{i} f{i}.txt\n"))
        .collect()
}

/// Gives the floor texts by the file names that `manifest_for` writes.
fn reader<'a>(floors: &'a [&'a str]) -> impl Fn(&str) -> Option<String> + 'a {
    move |name: &str| {
        let n: usize = name.strip_prefix('f')?.strip_suffix(".txt")?.parse().ok()?;
        floors.get(n.checked_sub(1)?).map(|t| (*t).to_string())
    }
}

fn validate_with(floors: &[&str], rules: &Rules, opts: Options) -> Result<Report, Violation> {
    let read = reader(floors);
    validate_texts(&manifest_for(floors.len()), None, &read, rules, opts)
}

fn validate(floors: &[&str]) -> Result<Report, Violation> {
    let rules = rules_for(floors).map_err(|e| Violation {
        check: "rules",
        message: e.to_string(),
    })?;
    validate_with(floors, &rules, Options::default())
}

fn level_of(floors: &[&str]) -> Result<Level, Box<dyn Error>> {
    let named: Vec<(String, String)> = floors
        .iter()
        .enumerate()
        .map(|(i, t)| (format!("floor-{}", i + 1), (*t).to_string()))
        .collect();
    Ok(level_from_floors(&named, None).map_err(|e| e.to_string())?)
}

fn expect_violation(floors: &[&str], check: &str) -> Result<Violation, Box<dyn Error>> {
    match validate(floors) {
        Err(v) if v.check == check => Ok(v),
        other => Err(format!("expected {check}, got {other:?}").into()),
    }
}

/// A one-wide corridor of a given row, walled above and below.
fn corridor(row: &str) -> String {
    let wall = "#".repeat(row.chars().count());
    format!("{wall}\n{row}\n{wall}\n")
}

/// A corridor floor and the floor its stair leads down to, of the same size. The stair arrives
/// there at x 2, with room to step off.
fn two(row: &str) -> [String; 2] {
    let width = row.chars().count();
    let wall = "#".repeat(width);
    let upper = format!(
        "{wall}\n#.<{}#\n{wall}\n",
        ".".repeat(width.saturating_sub(4))
    );
    [corridor(row), upper]
}

/// Where the stair of [`sealed_spine`] stands.
const SPINE_STAIR_X: usize = 22;

/// A door on the way to the stair, 17 tiles from it: outside the stair zone of 3, and far
/// enough that the stair's lamp (which warms a closed corridor a long way) does not hold it
/// open.
fn sealed_spine() -> [String; 2] {
    two(&format!("#@.E.D{}>.#", ".".repeat(SPINE_STAIR_X - 6)))
}

/// Every fixture that must validate, by name.
const FIXTURES: &[(&str, &[&str])] = &[
    ("TWOFLOOR", &TWOFLOOR),
    ("OPENLANDING", &OPENLANDING),
    ("DOORROOM", &[DOORROOM]),
    ("BRIDGE", &[BRIDGE]),
    ("HALL", &[HALL]),
    ("BLOCKROOM", &[BLOCKROOM]),
];

// ---- every fixture that should pass, passes -----------------------------------

/// The command accepts the authored ruin shipped with the game.
#[test]
fn the_authored_ruin_validates() -> TestResult {
    let manifest = rimedelve_tools::default_root().join("assets/levels/ruin/ruin.txt");
    let out = run(&["validate-ruin", path_str(&manifest)?])?;
    assert_eq!(out.0, Some(0), "{}", out.1);
    assert!(out.1.starts_with("ok\n"), "{}", out.1);
    Ok(())
}

/// `rescuex`, the small ruin that the replay tests play, is valid and its ids are current. It has
/// two caches and not the 13 of the standard rules, so the rules here are the standard ones with
/// the cache count changed.
#[test]
fn the_committed_fixture_ruin_validates_and_its_ids_are_current() -> TestResult {
    let dir = scratch("rescuex")?;
    let rules = dir.join("rules.txt");
    let text = STANDARD_RULES
        .replacen("caches_total = 13", "caches_total = 2", 1)
        .replacen("fuel_caches = 4", "fuel_caches = 2", 1);
    std::fs::write(&rules, text)?;
    let manifest = rimedelve_tools::default_root().join("assets/levels/fixtures/rescuex/ruin.txt");
    let (code, out) = run(&[
        "validate-ruin",
        path_str(&manifest)?,
        "--rules",
        path_str(&rules)?,
    ])?;
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("floors 2, rooms 3, stair pairs 1, doors 1"),
        "{out}"
    );
    let (code, out) = run(&["assign-ids", "--check", path_str(&manifest)?])?;
    assert_eq!(code, Some(0), "{out}");
    Ok(())
}

#[test]
fn the_report_counts_what_the_ruin_holds() -> TestResult {
    let report = validate(&TWOFLOOR).map_err(|v| v.to_string())?;
    assert_eq!((report.floors, report.stairs, report.rooms), (2, 1, 2));
    assert_eq!(
        (report.caches, report.relics, report.enemy_spots),
        (0, 0, 0)
    );
    let report = validate(&[BRIDGE]).map_err(|v| v.to_string())?;
    assert_eq!((report.water, report.relics, report.gated_spots), (3, 1, 1));
    // The relic is across the water: the literal fill reaches it, the binding one does not.
    assert!(report.needs_ice.contains(&Pos { x: 8, y: 1, z: 0 }));
    let report = validate(&[HALL]).map_err(|v| v.to_string())?;
    let hall = report.hall.ok_or("HALL has a hall")?;
    assert_eq!(
        hall.cells, 1,
        "only the water next to the boiler is liquid at step 0"
    );
    assert!(hall.freeze_ticks.div_ceil(4) <= 20, "{hall:?}");
    let lines = report.lines();
    assert!(
        lines.iter().any(|l| l.starts_with("hall: 1 water cells")),
        "{lines:?}"
    );
    Ok(())
}

// ---- V0 ------------------------------------------------------------------------

#[test]
fn a_door_beside_a_stair_fails_v0() -> TestResult {
    let near = two("#@.E.....D>.#");
    let v = expect_violation(&[&near[0], &near[1]], "V0")?;
    assert!(v.message.contains("stair zone"), "{v}");
    assert!(v.message.contains("floor 1"), "{v}");
    Ok(())
}

#[test]
fn a_door_beside_a_brazier_fails_v0s_sealed_door_check() -> TestResult {
    // The brazier holds the cells around it clear, so the door never seals: it could close
    // behind a party that walked through it.
    let v = expect_violation(&[&corridor("#@.E.*D....#")], "V0")?;
    assert!(v.message.contains("not sealed after the pre-age"), "{v}");
    Ok(())
}

#[test]
fn a_landing_with_no_first_step_fails_v0_and_v1() -> TestResult {
    let v = expect_violation(&ISLANDLANDING, "V0")?;
    assert!(v.message.contains("no legal first step"), "{v}");
    // V1 on its own agrees: the landing is not in the set that can get home.
    let level = level_of(&ISLANDLANDING)?;
    let v1 = check_spine(&level, None).err().ok_or("V1 fails")?;
    assert_eq!(v1.check, "V1");
    // The same stair with one open neighbour passes both.
    validate(&OPENLANDING).map_err(|v| v.to_string())?;
    check_spine(&level_of(&OPENLANDING)?, None).map_err(|v| v.to_string())?;
    Ok(())
}

#[test]
fn the_cache_count_is_compared_with_the_rules_key() -> TestResult {
    let twelve = corridor(&format!("#@.E.{}#", "F.".repeat(12)));
    let twelve = twelve.as_str();
    assert_eq!(twelve.matches('F').count(), 12);
    // Against the standard 13 the ruin fails V0.
    let rules = Rules::parse(STANDARD_RULES).map_err(|e| format!("{e:?}"))?;
    let v = validate_with(&[twelve], &rules, Options::default())
        .err()
        .ok_or("12 caches against 13 must fail")?;
    assert_eq!(v.check, "V0");
    assert!(
        v.message.contains("12 fuel caches") && v.message.contains("13"),
        "{v}"
    );
    // The same ruin with the key at 12 passes.
    validate_with(&[twelve], &rules_with_caches(12)?, Options::default())
        .map_err(|v| v.to_string())?;
    Ok(())
}

#[test]
fn a_boiler_whose_trigger_is_cut_off_fails_v0() -> TestResult {
    // The trigger sits behind a door: the binding fill does not reach it.
    let v = expect_violation(&[&corridor("#@.E.D.^.&~~~~#")], "V0")?;
    assert!(v.message.contains("trigger"), "{v}");
    Ok(())
}

#[test]
fn the_ids_file_must_be_what_assign_ids_would_write() -> TestResult {
    let floors: [&str; 1] = [DOORROOM];
    let rules = rules_for(&floors)?;
    let manifest = format!("{}ids ids.txt\n", manifest_for(1));
    let read = reader(&floors);
    // A file with an id for each feature, as `assign-ids` writes it, passes.
    let good = "door 0 floor-1 6 2\ncache 0 floor-1 8 2\n";
    validate_texts(&manifest, Some(good), &read, &rules, Options::default())
        .map_err(|v| v.to_string())?;
    // A file that names the same ids but would be rewritten (a retired id it forgot) fails.
    let stale = "door 0 floor-1 6 2\n";
    let v = validate_texts(&manifest, Some(stale), &read, &rules, Options::default())
        .err()
        .ok_or("a missing cache id must fail")?;
    assert_eq!(v.check, "V0");
    // A manifest that names an ids file nobody could read fails, and says so.
    let v = validate_texts(&manifest, None, &read, &rules, Options::default())
        .err()
        .ok_or("an unreadable ids file must fail")?;
    assert!(v.message.contains("ids"), "{v}");
    // A door that moved two tiles (inside the drift) keeps its id, so the old file is stale
    // for the new position and `assign-ids` would rewrite it.
    let moved = "door 0 floor-1 5 2\ncache 0 floor-1 8 2\n";
    let v = validate_texts(&manifest, Some(moved), &read, &rules, Options::default())
        .err()
        .ok_or("a moved door must fail until assign-ids runs")?;
    assert_eq!(v.check, "V0");
    Ok(())
}

// ---- V1 ------------------------------------------------------------------------

#[test]
fn sealedspine_fails_v1_and_names_the_cell_and_the_floor() -> TestResult {
    let [a, b] = sealed_spine();
    let v = expect_violation(&[&a, &b], "V1")?;
    assert!(
        v.message
            .contains(&format!("stair at ({SPINE_STAIR_X}, 1) on floor 1")),
        "{v}"
    );
    assert!(v.message.contains("landing at (2, 1) on floor 2"), "{v}");
    // The same ruin without the door passes.
    let open = two(&format!("#@.E.{}>.#", ".".repeat(SPINE_STAIR_X - 5)));
    validate(&[&open[0], &open[1]]).map_err(|v| v.to_string())?;
    Ok(())
}

#[test]
fn an_entrance_cut_off_from_the_start_fails_v1() -> TestResult {
    // A door between the start and the entrance, and no stair at all: nothing else says the
    // party is trapped from the first step.
    let v = expect_violation(&[&corridor("#@.D.E#")], "V1")?;
    assert!(v.message.contains("entrance at (5, 1) on floor 1"), "{v}");
    assert!(v.message.contains("start at (1, 1) on floor 1"), "{v}");
    validate(&[&corridor("#@..E#")]).map_err(|v| v.to_string())?;
    Ok(())
}

#[test]
fn a_hall_on_the_spine_fails_v1() -> TestResult {
    // The only way to the stair crosses the hall's water, which is liquid in the binding fill.
    let floors = two("#@.E.^..&~~~~~~~>.#");
    let v = expect_violation(&[&floors[0], &floors[1]], "V1")?;
    assert!(v.message.contains("binding fill"), "{v}");
    Ok(())
}

#[test]
fn a_floor_limit_checks_v1_as_that_descent_plays() -> TestResult {
    // A door on floor 1 stands between the entrance and the stair down. With a limit of 1 that
    // stair is a wall and floor 2 is not checked, so the door cuts nothing off.
    let [a, b] = sealed_spine();
    let rules = rules_for(&[&a, &b])?;
    let limited = Options {
        floor_limit: Some(1),
        ..Options::default()
    };
    validate_with(&[&a, &b], &rules, limited).map_err(|v| v.to_string())?;
    let v = validate_with(&[&a, &b], &rules, Options::default())
        .err()
        .ok_or("without the limit the door fails V1")?;
    assert_eq!(v.check, "V1");
    Ok(())
}

// ---- V2 ------------------------------------------------------------------------

#[test]
fn the_literal_fill_adds_exactly_the_water_only_cells() -> TestResult {
    // The water and the dry cells beyond it need ice; the door's wing is in neither fill.
    let level = level_of(&[&corridor("#@.E~~~..#")])?;
    let spine = check_spine(&level, None).map_err(|v| v.to_string())?;
    let extra = check_literal_fill(&level, &spine).map_err(|v| v.to_string())?;
    let want: Vec<Pos> = (4..=8).map(|x| Pos { x, y: 1, z: 0 }).collect();
    assert_eq!(
        extra, want,
        "the cells reached only across ice, cell for cell"
    );
    // A fill that treated water as a wall, or ignored ice, would have given [] here.
    assert!(!extra.is_empty());

    let level = level_of(&[&corridor("#@.E.D..~~..#")])?;
    let spine = check_spine(&level, None).map_err(|v| v.to_string())?;
    let extra = check_literal_fill(&level, &spine).map_err(|v| v.to_string())?;
    assert!(
        extra.is_empty(),
        "a door is shut in both fills, so nothing behind it needs ice: {extra:?}"
    );
    Ok(())
}

// ---- V3 ------------------------------------------------------------------------

#[test]
fn an_unreachable_cache_fails_v3() -> TestResult {
    let v = expect_violation(&[&corridor("#@.E.#F..#")], "V3")?;
    assert!(v.message.contains("fuel cache at (6, 1)"), "{v}");
    let level = level_of(&[&corridor("#@.E.#F..#")])?;
    assert_eq!(check_best_case(&level).err().map(|v| v.check), Some("V3"));
    Ok(())
}

// ---- V4 ------------------------------------------------------------------------

#[test]
fn placement_is_total_and_inside_the_set_on_every_fixture() -> TestResult {
    for (name, floors) in FIXTURES {
        let level = level_of(floors)?;
        let spine = check_spine(&level, None).map_err(|v| format!("{name}: {v}"))?;
        check_placement(&level, &level, &spine, None).map_err(|v| format!("{name}: {v}"))?;
    }
    // An empty set has nowhere to put a party: V4 says so.
    let level = level_of(&[DOORROOM])?;
    let nothing = vec![false; usize::try_from(level.dims.len())?];
    let v = check_placement(&level, &level, &nothing, None)
        .err()
        .ok_or("no set, no placement")?;
    assert_eq!(v.check, "V4");
    Ok(())
}

// ---- V5 and V6 -----------------------------------------------------------------

#[test]
fn v5_checks_whether_a_sealed_door_traps_enough_heat_to_melt_ice() -> TestResult {
    let text = corridor("#@.E.*........~.D.V#");
    let level = level_of(&[&text])?;
    let rules = rules_with_caches(0)?;
    let violation = check_heat(&level, &rules, Options::default())
        .err()
        .ok_or("a sealed door traps heat near the ice")?;
    assert_eq!(violation.check, "V5");
    assert!(
        violation
            .message
            .contains("with doors and ice blocks as at the start"),
        "{violation}"
    );
    Ok(())
}

#[test]
fn an_ice_bridge_near_a_stair_lamp_passes_the_spine_and_fails_the_heat_run() -> TestResult {
    // The stair's lamp, eight open cells from an ice bridge to an optional room with a relic: the
    // spine (entrance to stair and back) never needs the bridge, but the lamp's warm patch
    // grows until the bridge melts, so a party that crossed it would be cut off.
    let floors = two("#@.E.>........~~~.R.#");
    let level = level_of(&[&floors[0], &floors[1]])?;
    check_spine(&level, None).map_err(|v| v.to_string())?;
    let v = expect_violation(&[&floors[0], &floors[1]], "V5")?;
    assert!(v.message.contains("melts at tick"), "{v}");
    // With 24 open cells between the lamp and the bridge it stays frozen and the ruin passes: V5
    // runs the longest descent the rules allow, 1364 ticks, and in that time a lamp melts ice
    // across no more than 20 cells of a corridor.
    let far = two("#@.E.>........................~~~.R.#");
    validate(&[&far[0], &far[1]]).map_err(|v| v.to_string())?;
    Ok(())
}

/// A brazier and then `gap` open cells, an ice bridge and a relic beyond it.
fn bridge_beside_a_brazier(gap: usize) -> String {
    corridor(&format!("#@.E.*{}~~~.R.#", ".".repeat(gap)))
}

#[test]
fn v5_runs_the_longest_descent_the_rules_allow() -> TestResult {
    let rules = rules_with_caches(0)?;
    // The standard rules: a villager torch of 120 plus the torchmaker's 10 and the lantern's 25
    // percent is 162, the first descent doubles it to 324; the warmth 6 + 4 + 4 and the tender's 1
    // a member is 17 bites. 341 steps of 4 ticks. The base torch and the warmth alone would give
    // (120 + 14) * 4 = 536.
    assert_eq!(longest_descent_ticks(&rules), 341 * 4);
    // A bridge 13 open cells from a brazier melts at tick 586, so the ruin passes with a horizon
    // of 536 and fails with the real one.
    let text = bridge_beside_a_brazier(13);
    let level = level_of(&[&text])?;
    let short = Options {
        horizon_ticks: Some(536),
        ..Options::default()
    };
    validate_level(&level, &rules, short).map_err(|v| v.to_string())?;
    let v = validate_level(&level, &rules, Options::default())
        .err()
        .ok_or("the real horizon must fail it")?;
    assert_eq!(v.check, "V5");
    assert!(v.message.contains("melts at tick 586"), "{v}");
    // The horizon follows the rules: a bigger torch is a longer descent, a smaller one a shorter.
    let bigger =
        Rules::parse(&STANDARD_RULES.replacen("torch_percent = 200", "torch_percent = 400", 1))
            .map_err(|e| format!("{e:?}"))?;
    assert!(longest_descent_ticks(&bigger) > longest_descent_ticks(&rules));
    Ok(())
}

#[test]
fn v5_also_runs_from_a_descent_that_starts_with_every_block_open() -> TestResult {
    // A brazier, an ice block, then 18 open cells and the bridge. From a first descent's start
    // the block shields the bridge while the cold ices it (ice 255 all along), so it takes the
    // heat longer than the longest descent to melt it: the first run passes. A later descent
    // settles with the block already thawed, heat has passed it for 256 ticks, and the same
    // bridge is within reach of the longest descent: only the second run fails.
    let rules = rules_with_caches(0)?;
    let text = corridor(&format!("#@.E.*I{}~~~.R.#", ".".repeat(18)));
    let level = level_of(&[&text])?;
    let v = validate_level(&level, &rules, Options::default())
        .err()
        .ok_or("the second start must fail it")?;
    assert_eq!(v.check, "V5");
    assert!(
        v.message
            .contains("a descent that starts with every door and ice block opened"),
        "the first start passed and the second failed: {v}"
    );
    // The two starts, by the game's own constructor: the bridge is frozen at step 0 in both, so
    // it is the bridge the run watches; in the second the block is thawed from step 0.
    let frozen = |opened: &Opened| -> Result<usize, Box<dyn Error>> {
        let game = Game::ruin_descent(level.clone(), rules.clone(), PartyKind::Villagers, opened)
            .map_err(|e| e.to_string())?;
        Ok(level
            .water
            .iter()
            .filter(|p| game.terrain(**p) == Terrain::Water(WaterState::Ice))
            .count())
    };
    let everything = Opened {
        doors: level.ids.doors.clone(),
        blocks: level.ids.blocks.clone(),
    };
    assert_eq!(frozen(&Opened::default())?, 3);
    assert_eq!(frozen(&everything)?, 3);
    // Farther off, 20 cells, both starts hold.
    let text = corridor(&format!("#@.E.*I{}~~~.R.#", ".".repeat(20)));
    validate_level(&level_of(&[&text])?, &rules, Options::default()).map_err(|v| v.to_string())?;
    Ok(())
}

#[test]
fn v0_checks_the_doors_from_the_later_start_too() -> TestResult {
    // A brazier, an ice block, a door, all in a row: from a first descent's start the block shuts
    // the heat off from the door (sealed); from a start with the block thawed the door is warm
    // and stays open, so the door could close behind a party in a later descent.
    let rules = rules_with_caches(0)?;
    let text = corridor("#@.E.*I.D.....#");
    let level = level_of(&[&text])?;
    let game = Game::ruin_descent(
        level.clone(),
        rules.clone(),
        PartyKind::Villagers,
        &Opened::default(),
    )
    .map_err(|e| e.to_string())?;
    assert_eq!(
        game.terrain(level.doors[0]),
        Terrain::Door(DoorState::Sealed)
    );
    let v = validate_level(&level, &rules, Options::default())
        .err()
        .ok_or("the later start must fail it")?;
    assert_eq!(v.check, "V0");
    assert!(v.message.contains("every ice block thawed"), "{v}");
    Ok(())
}

#[test]
fn a_floor_limit_does_not_check_floors_the_descent_cannot_enter() -> TestResult {
    // Three floors with a stair between each; a descent limited to floor 1 never sees floors 2
    // and 3. V4 must skip them: floor 3 has no cell near it where a party could be placed.
    let w = 13;
    let wall = "#".repeat(w);
    let floor1 = format!("{wall}\n#@.E.>{}#\n{wall}\n", ".".repeat(w - 7));
    let floor2 = format!("{wall}\n#.<..{}>.#\n{wall}\n", ".".repeat(w - 8));
    let floor3 = format!("{wall}\n#.<{}#\n{wall}\n", ".".repeat(w - 4));
    let floors = [floor1.as_str(), floor2.as_str(), floor3.as_str()];
    let rules = rules_for(&floors)?;
    let limited = Options {
        floor_limit: Some(1),
        ..Options::default()
    };
    let report = validate_with(&floors, &rules, limited).map_err(|v| v.to_string())?;
    // The report counts what floor 1 holds, not the three floors.
    assert_eq!((report.floors, report.stairs), (1, 0));
    assert!(report.needs_ice.is_empty());
    // Without the limit the whole ruin is checked and it passes too.
    let report = validate_with(&floors, &rules, Options::default()).map_err(|v| v.to_string())?;
    assert_eq!((report.floors, report.stairs), (3, 2));
    // `check_placement` itself skips the layers a limit leaves out.
    let level = level_of(&floors)?;
    let spine = check_spine(&level, Some(1)).map_err(|v| v.to_string())?;
    let sealed = {
        let mut sealed = level.clone();
        for s in level.stairs.iter().filter(|s| s.down && s.from.z == 0) {
            let i = level.dims.index(s.from).ok_or("stair")?;
            sealed.solid[i] = true;
        }
        sealed
    };
    check_placement(&level, &sealed, &spine, Some(1)).map_err(|v| v.to_string())?;
    assert!(
        check_placement(&level, &sealed, &spine, None).is_err(),
        "without the limit the floors beyond it have nowhere to place a party"
    );
    Ok(())
}

#[test]
fn a_hall_that_does_not_freeze_in_its_window_fails_v6() -> TestResult {
    let rules = rules_for(&[HALL])?;
    let slow = Options {
        hall_window_steps: 10,
        ..Options::default()
    };
    let v = validate_with(&[HALL], &rules, slow)
        .err()
        .ok_or("the hall takes more than 10 steps")?;
    assert_eq!(v.check, "V6");
    assert!(
        v.message.contains("10 steps after the boiler is cut"),
        "{v}"
    );
    validate_with(&[HALL], &rules, Options::default()).map_err(|v| v.to_string())?;
    Ok(())
}

#[test]
fn a_boiler_with_no_liquid_water_has_no_hall() -> TestResult {
    // Every water cell is far from the boiler and frozen at step 0.
    let text = corridor("#@.E.^.&..............................~~~#");
    let v = expect_violation(&[&text], "V6")?;
    assert!(v.message.contains("no hall"), "{v}");
    Ok(())
}

// ---- rooms ---------------------------------------------------------------------

#[test]
fn rooms_are_areas_with_a_three_by_three_core() -> TestResult {
    // Two 5 x 5 rooms joined by a one-wide corridor and a door: two rooms, not three.
    let text = "###############\n#.....###.....#\n#.....###.....#\n#@.E........D.#\n#.....###.....#\n#.....###.....#\n###############\n";
    assert_eq!(rooms(&level_of(&[text])?), 2);
    assert_eq!(
        rooms(&level_of(&[&corridor("#@.E.......#")])?),
        0,
        "a corridor is no room"
    );
    Ok(())
}

// ---- the brute-force cross-check -----------------------------------------------

/// A world for the independent search: two floors as grids of characters.
struct World {
    floors: [Vec<Vec<char>>; 2],
}

impl World {
    fn new(f1: &str, f2: &str) -> World {
        let grid = |t: &str| {
            t.lines()
                .map(|l| l.chars().collect::<Vec<char>>())
                .collect()
        };
        World {
            floors: [grid(f1), grid(f2)],
        }
    }

    fn cell(&self, f: usize, x: i32, y: i32) -> Option<char> {
        let row = self.floors.get(f)?.get(usize::try_from(y).ok()?)?;
        row.get(usize::try_from(x).ok()?).copied()
    }

    fn find(&self, f: usize, ch: char) -> Option<(usize, i32, i32)> {
        for (y, row) in self.floors.get(f)?.iter().enumerate() {
            for (x, c) in row.iter().enumerate() {
                if *c == ch {
                    return Some((f, i32::try_from(x).ok()?, i32::try_from(y).ok()?));
                }
            }
        }
        None
    }

    /// Whether the party can stand on a cell. Bit `i` of `mask` says whether the `i`th door or
    /// water cell is open; doors and water are counted together in reading order.
    fn passable(&self, mask: u32, f: usize, x: i32, y: i32) -> bool {
        match self.cell(f, x, y) {
            None | Some('#') => false,
            Some('D' | '~') => {
                let mut index = 0u32;
                for (fy, row) in self.floors[f].iter().enumerate() {
                    for (fx, c) in row.iter().enumerate() {
                        if matches!(c, 'D' | '~') {
                            if i32::try_from(fx) == Ok(x) && i32::try_from(fy) == Ok(y) {
                                return mask >> index & 1 == 1;
                            }
                            index += 1;
                        }
                    }
                }
                false
            }
            Some(_) => true,
        }
    }

    /// Every cell a party standing on `from` can walk to, by the game's rules: eight moves, a
    /// diagonal needs both orthogonal cells passable, and a stair cell carries the party to its
    /// pair (arriving there does not carry it back).
    fn reach(&self, mask: u32, from: (usize, i32, i32)) -> Vec<(usize, i32, i32)> {
        let mut seen = vec![from];
        let mut queue = vec![from];
        while let Some((f, x, y)) = queue.pop() {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if (dx, dy) == (0, 0) {
                        continue;
                    }
                    if !self.passable(mask, f, x + dx, y + dy) {
                        continue;
                    }
                    if dx != 0
                        && dy != 0
                        && (!self.passable(mask, f, x + dx, y)
                            || !self.passable(mask, f, x, y + dy))
                    {
                        continue;
                    }
                    let target = (f, x + dx, y + dy);
                    let landing = match self.cell(f, target.1, target.2) {
                        Some('>') => self.find(1, '<'),
                        Some('<') => self.find(0, '>'),
                        _ => Some(target),
                    };
                    if let Some(l) = landing
                        && !seen.contains(&l)
                    {
                        seen.push(l);
                        queue.push(l);
                    }
                }
            }
        }
        seen
    }

    /// Both stair landings are reachable from the start and get back to the entrance.
    fn usable(&self, mask: u32) -> Option<bool> {
        let start = self.find(0, '@')?;
        let exit = self.find(0, 'E')?;
        let from_start = self.reach(mask, start);
        for landing in [self.find(1, '<')?, self.find(0, '>')?] {
            if !from_start.contains(&landing) || !self.reach(mask, landing).contains(&exit) {
                return Some(false);
            }
        }
        Some(true)
    }

    fn toggles(&self) -> u32 {
        let n = self.floors[0]
            .iter()
            .flatten()
            .filter(|c| matches!(c, 'D' | '~'))
            .count();
        u32::try_from(n).unwrap_or(0)
    }

    /// The worst case, by enumeration: usable in every state of every door and water cell.
    fn worst_case_usable(&self) -> Option<bool> {
        for mask in 0..(1u32 << self.toggles()) {
            if !self.usable(mask)? {
                return Some(false);
            }
        }
        Some(true)
    }
}

/// A random floor 1 with a start, an entrance, a `>` and up to 8 doors and water cells.
fn random_floor(seed: u64) -> String {
    let (w, h) = (10usize, 6usize);
    let mut rng = SplitMix64::new(seed);
    let mut grid = vec![vec!['#'; w]; h];
    for row in grid.iter_mut().take(h - 1).skip(1) {
        for c in row.iter_mut().take(w - 1).skip(1) {
            *c = if rng.below(100) < 20 { '#' } else { '.' };
        }
    }
    // A random interior cell.
    let cell = |rng: &mut SplitMix64| {
        let x = 1 + usize::try_from(rng.below(u64::try_from(w - 2).unwrap_or(1))).unwrap_or(0);
        let y = 1 + usize::try_from(rng.below(u64::try_from(h - 2).unwrap_or(1))).unwrap_or(0);
        (x, y)
    };
    // The three features go on distinct cells; a wall under one is opened.
    for ch in ['@', 'E', '>'] {
        loop {
            let (x, y) = cell(&mut rng);
            if !matches!(grid[y][x], '@' | 'E' | '>') {
                grid[y][x] = ch;
                break;
            }
        }
    }
    // Up to 8 doors and water cells on open cells.
    let toggles = rng.below(9);
    for _ in 0..toggles {
        let ch = if rng.below(2) == 0 { 'D' } else { '~' };
        let (x, y) = cell(&mut rng);
        if grid[y][x] == '.' {
            grid[y][x] = ch;
        }
    }
    grid.iter()
        .map(|r| r.iter().collect::<String>() + "\n")
        .collect()
}

#[test]
fn validator_agrees_with_brute_force() -> TestResult {
    let upper = "##########\n#........#\n#.<......#\n#........#\n#........#\n##########\n";
    let (mut usable, mut broken, mut skipped) = (0, 0, 0);
    for seed in 0..300u64 {
        let f1 = random_floor(seed);
        // A floor the format refuses (no route at all from start to exit, say) is skipped.
        let Ok(level) = level_of(&[&f1, upper]) else {
            skipped += 1;
            continue;
        };
        let world = World::new(&f1, upper);
        let brute = world
            .worst_case_usable()
            .ok_or("the floor has its features")?;
        let verdict = check_spine(&level, None).is_ok();
        assert_eq!(verdict, brute, "seed {seed}:\n{f1}");
        if brute {
            usable += 1;
        } else {
            broken += 1;
        }
    }
    // The test is not vacuous: both verdicts occur, on many floors.
    assert!(
        usable >= 20 && broken >= 20,
        "usable {usable}, broken {broken}, skipped {skipped}"
    );
    Ok(())
}

// ---- the differential test against the game ------------------------------------

#[test]
fn validator_agrees_with_steps_home() -> TestResult {
    // The game's own rule: on a ruin with every door sealed and every water cell as a wall
    // (liquid water blocks a move exactly as a wall does, corners included), a party that
    // walks to each stair landing has a way home exactly when V1 says the landing is in the set.
    let [sealed_a, sealed_b] = sealed_spine();
    let cases: Vec<(String, Vec<String>)> = vec![
        (
            "TWOFLOOR".into(),
            TWOFLOOR.iter().map(|s| (*s).to_string()).collect(),
        ),
        (
            "OPENLANDING".into(),
            OPENLANDING.iter().map(|s| (*s).to_string()).collect(),
        ),
        (
            "ISLANDLANDING".into(),
            ISLANDLANDING.iter().map(|s| (*s).to_string()).collect(),
        ),
        ("SEALEDSPINE".into(), vec![sealed_a, sealed_b]),
        ("WATERSPINE".into(), two("#@.E.~~~..>.#").to_vec()),
    ];
    let mut runs: Vec<(String, Level, Level, Rules)> = Vec::new();
    for (name, floors) in cases {
        let refs: Vec<&str> = floors.iter().map(String::as_str).collect();
        // The game on the same ruin, water as walls.
        let walled: Vec<String> = floors.iter().map(|f| f.replace('~', "#")).collect();
        let walled_refs: Vec<&str> = walled.iter().map(String::as_str).collect();
        runs.push((
            name,
            level_of(&refs)?,
            level_of(&walled_refs)?,
            rules_for(&walled_refs)?,
        ));
    }
    // `rescuex`: no water, a door, two floors.
    let rescuex = rimedelve_tools::replay::campaign::RuinFiles::load(
        "rescuex",
        &rimedelve_tools::default_root(),
        false,
    )?
    .level;
    let standard = Rules::parse(STANDARD_RULES).map_err(|e| format!("{e:?}"))?;
    runs.push(("RESCUEX".into(), rescuex.clone(), rescuex, standard));
    for (name, level, wlevel, rules) in runs {
        let spine = reach_set(&level)?;
        // Every landing, and then the whole set: a sample of every non-solid cell (all of them on
        // a small ruin, every few on RESCUEX), each walked to by the game's own moves. A cell
        // the game cannot reach, or from which `steps_home` is `None`, is outside the set; one
        // inside has a way home. Both sides of the line are asked about.
        let mut cells: Vec<Pos> = level.stairs.iter().map(|s| s.to).collect();
        let dims = level.dims;
        for z in 0..dims.d {
            for y in 0..dims.h {
                for x in 0..dims.w {
                    let p = Pos { x, y, z };
                    if dims.index(p).is_some_and(|i| !level.solid[i]) {
                        cells.push(p);
                    }
                }
            }
        }
        let stride = cells.len().div_ceil(60).max(1);
        let mut inside = 0;
        for p in cells
            .iter()
            .step_by(stride)
            .chain(level.stairs.iter().map(|s| &s.to))
        {
            let validator_says = spine_has(&level, &spine, *p);
            let game_says = game_walks_home(&wlevel, &rules, *p)?;
            assert_eq!(validator_says, game_says, "{name}: the cell {p:?}");
            inside += usize::from(validator_says);
        }
        assert!(inside > 0, "{name}: the sample has cells inside the set");
    }
    Ok(())
}

fn reach_set(level: &Level) -> Result<Vec<bool>, Box<dyn Error>> {
    // `check_spine` fails on an unusable stair; the set itself is the worst-case fill.
    Ok(rimedelve_world::reach::worst_case(level, &[], &[]))
}

fn spine_has(level: &Level, set: &[bool], p: Pos) -> bool {
    level
        .dims
        .index(p)
        .and_then(|i| set.get(i))
        .copied()
        .unwrap_or(false)
}

/// Walks the party to `landing` by the game's own moves (breadth first over
/// `Game::step_landing`), then asks `steps_home`. `false` when the landing cannot be reached.
fn game_walks_home(level: &Level, rules: &Rules, landing: Pos) -> Result<bool, Box<dyn Error>> {
    let mut game = Game::ruin_descent(
        level.clone(),
        rules.clone(),
        PartyKind::Volunteers,
        &Opened::default(),
    )
    .map_err(|e| e.to_string())?;
    let dims = game.sim().dims();
    let cells = usize::try_from(dims.len())?;
    let (start, _) = game.party();
    let mut prev: Vec<Option<(Pos, Compass)>> = vec![None; cells];
    let mut seen = vec![false; cells];
    let mut queue = std::collections::VecDeque::from([start]);
    seen[dims.index(start).ok_or("start")?] = true;
    while let Some(at) = queue.pop_front() {
        for dir in Compass::ALL {
            let Some(next) = game.step_landing(at, dir) else {
                continue;
            };
            let i = dims.index(next).ok_or("landing")?;
            if !seen[i] {
                seen[i] = true;
                prev[i] = Some((at, dir));
                queue.push_back(next);
            }
        }
    }
    if !seen[dims.index(landing).ok_or("landing")?] {
        return Ok(false);
    }
    let mut path = Vec::new();
    let mut at = landing;
    while at != start {
        let (from, dir) = prev[dims.index(at).ok_or("at")?].ok_or("path")?;
        path.push(dir);
        at = from;
    }
    path.reverse();
    for dir in path {
        game.apply(Cmd::Move(dir));
    }
    assert_eq!(game.party().0, landing);
    Ok(game.steps_home().is_some())
}

// ---- cut cells -----------------------------------------------------------------

/// On a ruin with a loop and a way to the stair that is one cell wide: a door, an ice block or
/// water breaks V1 exactly on the cells that the way to the stair cannot do without.
#[test]
fn mutating_a_cut_cell_breaks_it() -> TestResult {
    let floor1 = "#############\n#@.E........#\n#.#########.#\n#...........#\n#####.#######\n#####>#######\n#############\n";
    let floor2 = "#############\n#.<.........#\n#############\n#############\n#############\n#############\n#############\n";
    let rows: Vec<Vec<char>> = floor1.lines().map(|l| l.chars().collect()).collect();
    let (mut cuts, mut spares) = (0, 0);
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.iter().enumerate() {
            if *c != '.' {
                continue;
            }
            // Independent: does walling this cell off cut the stair from the entrance?
            let mut walled = rows.clone();
            walled[y][x] = '#';
            let text: String = walled
                .iter()
                .map(|r| r.iter().collect::<String>() + "\n")
                .collect();
            let world = World::new(&text, floor2);
            let is_cut = !world.usable(0).ok_or("features")?;
            for mutant in ['D', 'I', '~'] {
                let mut grid = rows.clone();
                grid[y][x] = mutant;
                let text: String = grid
                    .iter()
                    .map(|r| r.iter().collect::<String>() + "\n")
                    .collect();
                let level = level_of(&[&text, floor2])?;
                let spine = check_spine(&level, None);
                if is_cut {
                    assert_eq!(
                        spine.err().map(|v| v.check),
                        Some("V1"),
                        "{mutant} at ({x}, {y}) must break the spine"
                    );
                    assert!(
                        validate(&[&text, floor2]).is_err(),
                        "{mutant} at ({x}, {y})"
                    );
                } else {
                    assert!(
                        spine.is_ok(),
                        "{mutant} at ({x}, {y}) is not a cut cell:\n{text}"
                    );
                }
            }
            if is_cut {
                cuts += 1;
            } else {
                spares += 1;
            }
        }
    }
    // Both sides are tested: a corridor cell breaks the ruin, a loop cell does not.
    assert!(cuts >= 2 && spares >= 10, "cuts {cuts}, spares {spares}");
    Ok(())
}

// ---- the command line ----------------------------------------------------------

fn run(args: &[&str]) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let out = Command::new(env!("CARGO_BIN_EXE_rimedelve_tools"))
        .args(args)
        .env_remove("RIMEDELVE_BLESS")
        .output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

fn path_str(p: &Path) -> Result<&str, Box<dyn Error>> {
    p.to_str().ok_or_else(|| "path is not utf-8".into())
}

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!(
        "rimedelve_tools_ruin_{}_{name}",
        std::process::id()
    ));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Writes a ruin and a rules file with the right cache count into `dir`.
fn write_ruin(
    dir: &Path,
    floors: &[&str],
    ids: bool,
) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let mut manifest = manifest_for(floors.len());
    if ids {
        manifest.push_str("ids ids.txt\n");
    }
    std::fs::write(dir.join("ruin.txt"), manifest)?;
    for (i, f) in floors.iter().enumerate() {
        std::fs::write(dir.join(format!("f{}.txt", i + 1)), f)?;
    }
    let caches = floors.iter().map(|f| f.matches('F').count()).sum::<usize>();
    let rules = STANDARD_RULES
        .replacen("caches_total = 13", &format!("caches_total = {caches}"), 1)
        .replacen(
            "fuel_caches = 4",
            &format!("fuel_caches = {}", caches.min(4)),
            1,
        );
    std::fs::write(dir.join("rules.txt"), rules)?;
    Ok((dir.join("ruin.txt"), dir.join("rules.txt")))
}

fn require_manifest_rejection(dir: &Path, floor_name: &str) -> TestResult {
    let (manifest, rules) = write_ruin(dir, &[DOORROOM], true)?;
    let manifest_path = path_str(&manifest)?;
    let rules_path = path_str(&rules)?;
    let (code, output) = run(&["assign-ids", manifest_path])?;
    assert_eq!(code, Some(0), "{output}");
    let ids = std::fs::read(dir.join("ids.txt"))?;
    std::fs::write(
        &manifest,
        format!("floor 1 floor-1 {floor_name}\nids ids.txt\n"),
    )?;
    let output = [
        run(&["validate-ruin", manifest_path, "--rules", rules_path])?,
        run(&["assign-ids", manifest_path])?,
    ];
    assert!(
        output
            .iter()
            .all(|(code, message)| *code == Some(1) && message.contains(floor_name)),
        "{floor_name}: validate-ruin and assign-ids should reject the floor: {output:?}"
    );
    assert_eq!(std::fs::read(dir.join("ids.txt"))?, ids);
    Ok(())
}

#[test]
fn manifest_commands_reject_a_parent_floor_path() -> TestResult {
    let root = scratch("floor_parent")?;
    let dir = root.join("manifest");
    std::fs::create_dir(&dir)?;
    std::fs::write(root.join("floor.txt"), DOORROOM)?;
    require_manifest_rejection(&dir, "../floor.txt")
}

#[test]
fn manifest_commands_reject_an_absolute_floor_path() -> TestResult {
    let root = scratch("floor_absolute")?;
    let dir = root.join("manifest");
    std::fs::create_dir(&dir)?;
    let floor = root.join("floor.txt");
    std::fs::write(&floor, DOORROOM)?;
    require_manifest_rejection(&dir, path_str(&floor)?)
}

#[cfg(unix)]
#[test]
fn manifest_commands_reject_a_link_to_another_folder() -> TestResult {
    let root = scratch("floor_link")?;
    let dir = root.join("manifest");
    std::fs::create_dir(&dir)?;
    std::fs::write(root.join("floor.txt"), DOORROOM)?;
    std::os::unix::fs::symlink(&root, dir.join("linked"))?;
    require_manifest_rejection(&dir, "linked/floor.txt")?;
    std::os::unix::fs::symlink(root.join("floor.txt"), dir.join("floor-link.txt"))?;
    require_manifest_rejection(&dir, "floor-link.txt")
}

#[test]
fn exit_codes() -> TestResult {
    let dir = scratch("exit")?;
    let (manifest, rules) = write_ruin(&dir, &TWOFLOOR, false)?;
    let (code, out) = run(&[
        "validate-ruin",
        path_str(&manifest)?,
        "--rules",
        path_str(&rules)?,
    ])?;
    assert_eq!(code, Some(0), "{out}");
    assert!(out.starts_with("ok\n") && out.contains("floors 2"), "{out}");

    // A violation: exit 1 and the first one, with its check.
    let bad = scratch("exit_bad")?;
    let [a, b] = sealed_spine();
    let (manifest, rules) = write_ruin(&bad, &[&a, &b], false)?;
    let (code, out) = run(&[
        "validate-ruin",
        path_str(&manifest)?,
        "--rules",
        path_str(&rules)?,
    ])?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.starts_with("V1:"), "{out}");

    // A file that cannot be read is exit 1 as well (validate-level does the same).
    let (code, _) = run(&["validate-ruin", path_str(&dir.join("nothing.txt"))?])?;
    assert_eq!(code, Some(1));

    // Usage is exit 2.
    assert_eq!(run(&["validate-ruin"])?.0, Some(2));
    assert_eq!(run(&["validate-ruin", "a", "b"])?.0, Some(2));
    assert_eq!(run(&["validate-ruin", "a", "--nope"])?.0, Some(2));
    assert_eq!(
        run(&["validate-ruin", "a", "--floor-limit", "0"])?.0,
        Some(2)
    );
    assert_eq!(run(&["assign-ids"])?.0, Some(2));
    Ok(())
}

#[test]
fn assign_ids_writes_only_a_plain_file_beside_the_manifest() -> TestResult {
    let dir = scratch("ids_names")?;
    let elsewhere = scratch("ids_names_elsewhere")?;
    let target = elsewhere.join("stolen.txt");
    for name in [
        format!(
            "../{}/stolen.txt",
            elsewhere
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("x")
        ),
        path_str(&target)?.to_string(),
        "sub/ids.txt".to_string(),
        "..".to_string(),
    ] {
        std::fs::write(dir.join("f1.txt"), DOORROOM)?;
        std::fs::write(
            dir.join("ruin.txt"),
            format!("floor 1 floor-1 f1.txt\nids {name}\n"),
        )?;
        let (code, out) = run(&["assign-ids", path_str(&dir.join("ruin.txt"))?])?;
        assert_eq!(code, Some(1), "{name}: {out}");
        assert!(out.contains("plain file name"), "{name}: {out}");
        assert!(!target.exists(), "{name}: nothing was written outside");
    }
    Ok(())
}

#[test]
fn the_flags_reach_the_checks() -> TestResult {
    // `--hall-window` is V6's window in steps: the HALL fixture freezes in 19.
    let dir = scratch("flags")?;
    let (manifest, rules) = write_ruin(&dir, &[HALL], false)?;
    let (m, r) = (path_str(&manifest)?, path_str(&rules)?);
    let (code, out) = run(&["validate-ruin", m, "--rules", r])?;
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("hall: 1 water cells, frozen 76 ticks (19 steps) after the cut"),
        "{out}"
    );
    let (code, out) = run(&["validate-ruin", m, "--rules", r, "--hall-window", "18"])?;
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.starts_with("V6:") && out.contains("18 steps after the boiler is cut"),
        "{out}"
    );
    // `--floor-limit` checks V1 for a descent that may enter only floors 1 to N: with a limit of 1
    // the stair behind the door is a wall, so the door cuts nothing off.
    let [a, b] = sealed_spine();
    let (manifest, rules) = write_ruin(&scratch("flags_limit")?, &[&a, &b], false)?;
    let (m, r) = (path_str(&manifest)?, path_str(&rules)?);
    assert_eq!(run(&["validate-ruin", m, "--rules", r])?.0, Some(1));
    assert_eq!(
        run(&["validate-ruin", m, "--rules", r, "--floor-limit", "1"])?.0,
        Some(0)
    );
    Ok(())
}

#[test]
fn assign_ids_writes_the_file_validate_ruin_then_accepts() -> TestResult {
    let dir = scratch("ids")?;
    let floors = [DOORROOM];
    let (manifest, rules) = write_ruin(&dir, &floors, true)?;
    let m = path_str(&manifest)?;
    let r = path_str(&rules)?;
    // No ids file yet: validate-ruin cannot read it and fails; assign-ids writes it.
    assert_eq!(run(&["validate-ruin", m, "--rules", r])?.0, Some(1));
    assert_eq!(
        run(&["assign-ids", "--check", m])?.0,
        Some(1),
        "it would change"
    );
    let (code, out) = run(&["assign-ids", m])?;
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(
        std::fs::read_to_string(dir.join("ids.txt"))?,
        "door 0 floor-1 6 2\ncache 0 floor-1 8 2\n"
    );
    assert_eq!(run(&["assign-ids", "--check", m])?.0, Some(0));
    assert_eq!(run(&["validate-ruin", m, "--rules", r])?.0, Some(0));

    // A feature added later gets the next id; the old ones keep theirs.
    let more = DOORROOM.replace("#...#\n###", "#.F.#\n###");
    std::fs::write(dir.join("f1.txt"), &more)?;
    let (code, _) = run(&["assign-ids", m])?;
    assert_eq!(code, Some(0));
    assert_eq!(
        std::fs::read_to_string(dir.join("ids.txt"))?,
        "door 0 floor-1 6 2\ncache 0 floor-1 8 2\ncache 1 floor-1 8 3\n"
    );
    // A removed feature is retired, never reused.
    std::fs::write(dir.join("f1.txt"), DOORROOM.replace('F', "."))?;
    let (code, _) = run(&["assign-ids", m])?;
    assert_eq!(code, Some(0));
    let text = std::fs::read_to_string(dir.join("ids.txt"))?;
    assert!(
        text.contains("cache 0 retired") && text.contains("cache 1 retired"),
        "{text}"
    );

    // A manifest with no ids line cannot be assigned ids.
    let plain = scratch("ids_plain")?;
    let (manifest, _) = write_ruin(&plain, &floors, false)?;
    assert_eq!(run(&["assign-ids", path_str(&manifest)?])?.0, Some(1));
    Ok(())
}

#[test]
fn validate_never_panics_on_junk() -> TestResult {
    let rules = Rules::parse(STANDARD_RULES).map_err(|e| format!("{e:?}"))?;
    let junk: Vec<String> = vec![
        String::new(),
        "\n\n".into(),
        "#".repeat(10_000),
        format!("{}\n{}\n", "#".repeat(70_000), "#".repeat(70_000)),
        "@E>".into(),
        "#@E#\n#>#".into(),
        "\u{0}\u{1}".into(),
    ];
    for text in &junk {
        let read = |_: &str| Some(text.clone());
        let _ = validate_texts(&manifest_for(1), None, &read, &rules, Options::default());
        let _ = validate_texts(&manifest_for(2), None, &read, &rules, Options::default());
    }
    // A manifest of junk is an error, not a panic.
    let read = |_: &str| None;
    for manifest in ["", "floor", "floor 1", "floor x y z", "ids", "\u{0}"] {
        assert!(validate_texts(manifest, None, &read, &rules, Options::default()).is_err());
    }
    // The smallest level, a start beside an entrance, does not panic the level checks.
    if let Ok(level) = level_of(&[&corridor("#@E#")]) {
        let _ = validate_level(&level, &rules, Options::default());
    }
    Ok(())
}

/// SplitMix64 (Steele, Lea and Flood): a 64-bit state that moves by a fixed
/// odd step, mixed on the way out.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> SplitMix64 {
        SplitMix64 { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value in `0..n` (multiply-shift, integer only). `n == 0` gives 0.
    pub fn below(&mut self, n: u64) -> u64 {
        let wide = u128::from(self.next_u64()) * u128::from(n);
        u64::try_from(wide >> 64).unwrap_or(0)
    }
}
