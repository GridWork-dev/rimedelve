//! The authored ruin, `assets/levels/ruin/`: what the validator says of it, what the real sim does
//! on it with the party absent, and the same differential and mutation tests that `ruin.rs` runs
//! on fixtures, run here on the real floors.

use std::collections::VecDeque;
use std::error::Error;
use std::process::Command;

use rimedelve_game::{
    Command as Cmd, Compass, DoorState, Game, Level, Opened, PartyKind, Pos, Rules, STANDARD_RULES,
    Terrain, WaterState,
};
use rimedelve_tools::replay::campaign::RuinFiles;
use rimedelve_tools::validate::ruin::{
    Options, Report, check_best_case, check_spine, validate_level,
};
use rimedelve_world::reach;
use rimedelve_world::ruin::level_from_floors;

type TestResult = Result<(), Box<dyn Error>>;

/// The authored ruin as the files hold it.
fn files() -> Result<RuinFiles, Box<dyn Error>> {
    Ok(RuinFiles::load(
        "ruin",
        &rimedelve_tools::default_root(),
        false,
    )?)
}

fn rules() -> Result<Rules, Box<dyn Error>> {
    Ok(Rules::parse(STANDARD_RULES).map_err(|e| format!("rules: {e:?}"))?)
}

/// The standard rules with another starting torch.
fn rules_with_torch(start: u16) -> Result<Rules, Box<dyn Error>> {
    let text = STANDARD_RULES.replacen("start = 120 ", &format!("start = {start} "), 1);
    assert_ne!(
        text, STANDARD_RULES,
        "the torch line is where the test expects"
    );
    Ok(Rules::parse(&text).map_err(|e| format!("rules: {e:?}"))?)
}

fn report(rules: &Rules) -> Result<Report, Box<dyn Error>> {
    let level = files()?.level;
    Ok(validate_level(&level, rules, Options::default()).map_err(|v| v.to_string())?)
}

fn run(args: &[&str]) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let out = Command::new(env!("CARGO_BIN_EXE_rimedelve_tools"))
        .args(args)
        .output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

fn manifest_path() -> String {
    rimedelve_tools::default_root()
        .join("assets/levels/ruin/ruin.txt")
        .to_string_lossy()
        .into_owned()
}

// ---- what the validator says ---------------------------------------------------

#[test]
fn the_authored_ruin_validates_and_reports_its_design() -> TestResult {
    let r = report(&rules()?)?;
    // Pinned exactly, so that an edit of a floor cannot change one of these numbers unnoticed.
    assert_eq!((r.floors, r.stairs, r.rooms), (3, 2, 28));
    assert_eq!((r.caches, r.relics, r.enemy_spots), (13, 10, 17));
    assert_eq!((r.doors, r.ice_blocks, r.water), (5, 3, 26));
    // The cells the party can stand on with every door shut, every ice block closed and the water
    // liquid: 213 + 180 + 152 on the three floors, four of them stair cells (an independent flood
    // fill over the floor files gives the same).
    assert_eq!(r.spine_cells, 545);
    // The cells only the literal fill (water frozen) reaches: "needs ice".
    assert_eq!(r.needs_ice.len(), 128);
    assert!(
        r.gated_spots > 0,
        "something is behind a door, ice or water"
    );
    Ok(())
}

#[test]
fn rooms_in_range() -> TestResult {
    // The ruin is meant to have 20 to 40 rooms. The validator counts a room where it finds a
    // 3 x 3 patch of open cells, with doors, water and ice blocks closed.
    let r = report(&rules()?)?;
    assert!((20..=40).contains(&r.rooms), "{} rooms", r.rooms);
    Ok(())
}

#[test]
fn every_cache_and_relic_is_reachable_best_case() -> TestResult {
    // V3: with every door open, every ice block thawed and water walkable, no wall cuts anything
    // off.
    let level = files()?.level;
    check_best_case(&level).map_err(|v| v.to_string())?;
    Ok(())
}

#[test]
fn the_hall_freezes_within_eight_to_twenty_steps() -> TestResult {
    let r = report(&rules()?)?;
    let hall = r.hall.ok_or("the ruin has a flood hall")?;
    assert!(hall.cells >= 1, "{hall:?}");
    // A step is four ticks. Both bounds count: a hall that freezes in a step or two would be no
    // obstacle.
    let steps = hall.freeze_ticks.div_ceil(4);
    assert!((8..=20).contains(&steps), "{hall:?}: {steps} steps");
    Ok(())
}

#[test]
fn the_ids_file_is_what_assign_ids_would_write() -> TestResult {
    let (code, out) = run(&["assign-ids", "--check", &manifest_path()])?;
    assert_eq!(code, Some(0), "{out}");
    let (code, out) = run(&["validate-ruin", &manifest_path()])?;
    assert_eq!(code, Some(0), "{out}");
    assert!(out.starts_with("ok\n"), "{out}");
    Ok(())
}

// A longer torch gives the lamps more time to melt ice. The cold vents must keep the ice of the
// cisterns frozen for these longer descents too.
#[test]
fn the_ruin_stays_valid_for_a_torch_of_360() -> TestResult {
    report(&rules_with_torch(360)?).map_err(|e| format!("torch 360: {e}"))?;
    Ok(())
}

// The heat run of a torch of 720 is 7,844 ticks of the real sim over five layers. It is slow in a
// debug build, and it runs in the default test suite.
#[test]
fn the_ruin_stays_valid_for_a_torch_of_720() -> TestResult {
    report(&rules_with_torch(720)?).map_err(|e| format!("torch 720: {e}"))?;
    Ok(())
}

// ---- the real sim, the party absent --------------------------------------------

fn game() -> Result<Game, Box<dyn Error>> {
    Ok(Game::ruin_descent(
        files()?.level,
        rules()?,
        PartyKind::Villagers,
        &Opened::default(),
    )
    .map_err(|e| e.to_string())?)
}

#[test]
fn stair_zone_stays_warm_on_every_floor() -> TestResult {
    // The cells within `stair_zone` of a stair never ice over, so nothing can freeze shut where a
    // party arrives. Every one of the 2 000 ticks after the pre-age is looked at, so a cell that
    // froze and thawed again would be seen.
    let game = game()?;
    let zone = game.rules().ice.stair_zone;
    let mut sim = game.sim().clone();
    let level = game.level();
    let near = |p: Pos| {
        level.stairs.iter().any(|s| {
            s.from.z == p.z && p.x.abs_diff(s.from.x).max(p.y.abs_diff(s.from.y)) <= u16::from(zone)
        })
    };
    let dims = level.dims;
    let mut cells = Vec::new();
    for z in 0..dims.d {
        for y in 0..dims.h {
            for x in 0..dims.w {
                let p = Pos { x, y, z };
                if near(p) && !sim.is_solid(p) {
                    cells.push(p);
                }
            }
        }
    }
    assert!(cells.len() > 50, "{} cells in the zones", cells.len());
    for tick in 0..=2000 {
        for p in &cells {
            assert_eq!(sim.ice(*p), 0, "tick {tick}: {p:?} iced over");
        }
        sim.step();
    }
    Ok(())
}

/// The sim ice level at which a water cell is walkable ice, and at or below which it thaws.
fn thresholds(game: &Game) -> (u8, u8) {
    (
        game.rules().ice.water_freezes_at,
        game.rules().ice.water_thaws_at,
    )
}

#[test]
fn water_never_thaws_behind_the_party_on_the_authored_floors() -> TestResult {
    // The party is absent for 4 000 ticks: no water cell that is ice at step 0 falls to
    // `water_thaws_at`, with the boiler burning and, in a second run, cut at once. Every door and
    // ice block stays shut here, which holds the heat in; V5 of the validator opens them all.
    let game = game()?;
    let (freezes, thaws) = thresholds(&game);
    let level = game.level();
    let frozen: Vec<Pos> = level
        .water
        .iter()
        .copied()
        .filter(|p| game.terrain(*p) == Terrain::Water(WaterState::Ice))
        .collect();
    let hall: Vec<Pos> = level
        .water
        .iter()
        .copied()
        .filter(|p| game.terrain(*p) == Terrain::Water(WaterState::Liquid))
        .collect();
    assert!(!frozen.is_empty() && !hall.is_empty());
    for cut in [false, true] {
        let mut sim = game.sim().clone();
        if cut {
            let boiler = level.boiler.ok_or("a boiler")?;
            sim.set_source(boiler, None).map_err(|e| e.to_string())?;
        }
        for tick in 0..4000 {
            sim.step();
            for p in &frozen {
                assert!(sim.ice(*p) > thaws, "cut {cut}, tick {tick}: {p:?} thawed");
            }
            if cut && tick >= 80 {
                // The hall, once cut, is frozen inside the window and stays so.
                for p in &hall {
                    assert!(
                        sim.ice(*p) >= freezes,
                        "tick {tick}: the hall water {p:?} is not frozen after the cut"
                    );
                }
            }
        }
    }
    Ok(())
}

// ---- the cut-cell mutation test, on the authored floors ------------------------

/// The floor texts with the cell `(x, y)` of floor `f` (0-based) replaced by `with`.
fn mutated(
    floors: &[(String, String)],
    f: usize,
    x: usize,
    y: usize,
    with: char,
) -> Vec<(String, String)> {
    let mut out = floors.to_vec();
    let mut rows: Vec<Vec<char>> = out[f].1.lines().map(|l| l.chars().collect()).collect();
    rows[y][x] = with;
    out[f].1 = rows
        .iter()
        .map(|r| r.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    out
}

#[test]
fn mutating_a_cut_cell_of_the_authored_ruin_breaks_the_spine() -> TestResult {
    // For every plain floor cell of every floor: a cell is a cut cell when a wall on it breaks V1
    // (some stair or the entrance can no longer be reached and left). A door, an ice block or
    // water in a cut cell must break V1 too; in a cell that is not a cut cell, V1 still holds.
    // Both sides are asserted, so the test cannot pass by the luck of a chosen path. Every plain
    // cell gets a wall and all three closed kinds (891 cells, 3,564 evaluations of V1), which is
    // slow in a debug build.
    let named: Vec<(String, String)> = files()?
        .floors
        .iter()
        .map(|(name, _file, text)| (name.clone(), text.clone()))
        .collect();
    let holds = |floors: &[(String, String)]| -> Result<bool, Box<dyn Error>> {
        let level = level_from_floors(floors, None).map_err(|e| e.to_string())?;
        Ok(check_spine(&level, None).is_ok())
    };
    assert!(holds(&named)?, "the unmutated ruin holds");
    let (mut cuts, mut others) = (0, 0);
    for (f, (_, text)) in named.iter().enumerate() {
        for (y, row) in text.lines().enumerate() {
            for (x, c) in row.chars().enumerate() {
                if c != '.' {
                    continue;
                }
                let walled = holds(&mutated(&named, f, x, y, '#'))?;
                if walled {
                    others += 1;
                } else {
                    cuts += 1;
                }
                for with in ['D', 'I', '~'] {
                    assert_eq!(
                        holds(&mutated(&named, f, x, y, with))?,
                        walled,
                        "floor {} ({x}, {y}): {with} acts as a wall for the spine",
                        f + 1
                    );
                }
            }
        }
    }
    assert!(cuts > 0, "the spine has cut cells");
    assert!(
        others > cuts,
        "most cells are not cut cells ({others} against {cuts})"
    );
    Ok(())
}

// ---- the differential test against the game ------------------------------------

#[test]
fn validator_agrees_with_steps_home_on_the_authored_ruin() -> TestResult {
    // With every door sealed and water as a wall (liquid water blocks a move exactly as a wall
    // does), a party that walks to a cell has a way home exactly when V1 says the cell is in
    // the set. Every stair landing, and a sample of every other open cell, are asked.
    let real = files()?;
    let level = real.level.clone();
    let walled: Vec<(String, String)> = real
        .floors
        .iter()
        .map(|(name, _file, text)| (name.clone(), text.replace('~', "#")))
        .collect();
    let mut wlevel = level_from_floors(&walled, None).map_err(|e| e.to_string())?;
    // No enemies: a move into one is an attack, and the walk here is about walls and doors.
    wlevel.spawns.clear();
    wlevel.ids.spots.clear();
    let set = reach::worst_case(&level, &[], &[]);
    let in_set = |p: Pos| {
        level
            .dims
            .index(p)
            .and_then(|i| set.get(i))
            .copied()
            .unwrap_or(false)
    };
    let mut cells: Vec<Pos> = Vec::new();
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
    let stride = cells.len().div_ceil(80).max(1);
    // One game for all the walks, with a torch of 4 000 so that it does not run out on the way,
    // and no enemies: the test is about walls, doors and stairs.
    let rules = rules_with_torch(4000)?;
    let landings: Vec<Pos> = level.stairs.iter().map(|s| s.to).collect();
    let targets: Vec<Pos> = cells
        .iter()
        .step_by(stride)
        .chain(&landings)
        // Every door and every ice block, whatever the stride picked, so the gate-cell branch
        // below is always exercised.
        .chain(&level.doors)
        .chain(&level.ice_blocks)
        .copied()
        .collect();
    let says = game_walks_home(&wlevel, &rules, &targets)?;
    let (mut inside, mut outside, mut asked, mut gates) = (0, 0, 0, 0);
    for (p, game_says) in targets.iter().zip(says) {
        let validator_says = in_set(*p);
        assert_eq!(validator_says, game_says, "the cell {p:?}");
        if validator_says {
            inside += 1;
        } else {
            outside += 1;
            // A door or an ice block is itself outside the set (shut), but a party put on its
            // cell is not stuck: the rule never seals a door on an occupant. Those cells are
            // only asked the walking half (the game cannot walk there).
            if level.doors.contains(p) || level.ice_blocks.contains(p) {
                gates += 1;
                continue;
            }
            // The negative half: the game cannot walk a party to a cell outside the set, so the
            // party is put there (the level's start is that cell) and `steps_home()` is asked
            // there, and it must be `None`. Not "could not get there", but the rule's own answer.
            let mut placed = wlevel.clone();
            placed.start = *p;
            let game = Game::ruin_descent(
                placed,
                rules.clone(),
                PartyKind::Volunteers,
                &Opened::default(),
            )
            .map_err(|e| e.to_string())?;
            assert_eq!(game.party().0, *p, "the party stands on {p:?}");
            assert_eq!(game.steps_home(), None, "the cell {p:?} is outside the set");
            asked += 1;
        }
    }
    assert!(
        inside > 0 && outside > 0,
        "both sides: {inside} in, {outside} out"
    );
    assert_eq!(
        asked + gates,
        outside,
        "steps_home was asked on every outside cell that is not a door or an ice block"
    );
    assert!(asked >= 10, "the negative half asked {asked} cells");
    // All 5 doors and 3 ice blocks are targets, so at least eight gate cells were met (more when
    // the stride picked one twice).
    assert!(
        gates >= level.doors.len() + level.ice_blocks.len(),
        "gate cells met: {gates}"
    );
    Ok(())
}

/// Walks one party to each target in turn by the game's own moves (breadth first over
/// `step_landing` from where it stands) and asks `steps_home` there: `true` when it has a way
/// home, `false` when it has none or the cell cannot be reached.
fn game_walks_home(
    level: &Level,
    rules: &Rules,
    targets: &[Pos],
) -> Result<Vec<bool>, Box<dyn Error>> {
    let mut game = Game::ruin_descent(
        level.clone(),
        rules.clone(),
        PartyKind::Volunteers,
        &Opened::default(),
    )
    .map_err(|e| e.to_string())?;
    let dims = game.sim().dims();
    let cells = usize::try_from(dims.len())?;
    let mut answers = Vec::new();
    for &target in targets {
        let (start, _) = game.party();
        let mut prev: Vec<Option<(Pos, Compass)>> = vec![None; cells];
        let mut seen = vec![false; cells];
        let mut queue = VecDeque::from([start]);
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
        if !seen[dims.index(target).ok_or("target")?] {
            answers.push(false);
            continue;
        }
        let mut path = Vec::new();
        let mut at = target;
        while at != start {
            let (from, dir) = prev[dims.index(at).ok_or("at")?].ok_or("path")?;
            path.push(dir);
            at = from;
        }
        path.reverse();
        for dir in path {
            game.apply(Cmd::Move(dir));
        }
        assert_eq!(game.party().0, target);
        answers.push(game.steps_home().is_some());
    }
    Ok(answers)
}

// ---- what the doors look like at step 0 -----------------------------------------

#[test]
fn every_door_of_the_ruin_is_sealed_at_step_zero() -> TestResult {
    // The cold has already set in. The validator checks it on the real sim (V0); this reads it off
    // the game the client builds, so the first frame matches.
    let game = game()?;
    for door in &game.level().doors {
        assert_eq!(
            game.terrain(*door),
            Terrain::Door(DoorState::Sealed),
            "{door:?}"
        );
    }
    Ok(())
}
