//! Tests of a ruin's characters, its floors and stairs, the ids, the manifest and reachability.

use rimedelve_sim::{Dims, Pos};

use crate::fixtures::{
    BLOCKROOM, BRIDGE, DOORROOM, HALL, ISLANDLANDING, OPENLANDING, TWOFLOOR, ruin_of,
};
use crate::floor::parse_floor;
use crate::ids::{
    BlockId, DoorId, IdEntry, IdKind, LevelIds, assign_ids as try_assign_ids,
    check_floor_stability, parse_ids, write_ids,
};
use crate::level::{
    GREY_BOX_LEVEL, LevelError, PROVING_LEVEL, SCAFFOLD_LEVEL, SCROLL_TEST_LEVEL, Stair,
    parse_level,
};
use crate::reach::{Passable, arrival, can_reach, place_frozen, reachable, stair_pair, worst_case};
use crate::ruin::{features_from_texts, level_from_floors, parse_manifest, parse_ruin};

fn at(x: u16, y: u16, z: u16) -> Pos {
    Pos { x, y, z }
}

/// `assign_ids` for the tests that do not run out of ids.
fn assign_ids(features: &[crate::ids::Feature], old: &[IdEntry], id_drift: u16) -> Vec<IdEntry> {
    try_assign_ids(features, old, id_drift).expect("ids are available")
}

fn in_set(level: &crate::level::Level, set: &[bool], p: Pos) -> bool {
    level
        .dims
        .index(p)
        .and_then(|i| set.get(i))
        .copied()
        .unwrap_or(false)
}

// ---- the characters -------------------------------------------------------

#[test]
fn every_feature_character_parses_into_its_list() {
    let text = "##########\n#@.E~I,F.#\n#R.V&^..<#\n#>.......#\n##########\n";
    let p = parse_floor(text, 0).expect("parses");
    assert_eq!(p.water, vec![at(4, 1, 0)]);
    assert_eq!(p.ice_blocks, vec![at(5, 1, 0)]);
    assert_eq!(p.sky, vec![at(6, 1, 0)]);
    assert_eq!(p.fuel, vec![at(7, 1, 0)]);
    assert_eq!(p.relics, vec![at(1, 2, 0)]);
    assert_eq!(p.vents, vec![at(3, 2, 0)]);
    assert_eq!(p.boilers, vec![at(4, 2, 0)]);
    assert_eq!(p.triggers, vec![at(5, 2, 0)]);
    assert_eq!(p.ups, vec![at(8, 2, 0)]);
    assert_eq!(p.downs, vec![at(1, 3, 0)]);
    // All of them are floor in the wall flags.
    assert_eq!(p.solid.iter().filter(|s| !**s).count(), 8 * 3);
}

#[test]
fn a_floor_is_on_its_layer() {
    let p = parse_floor("#@E#\n", 2).expect("parses");
    assert_eq!(p.starts, vec![at(1, 0, 4)], "floor 3 is layer 4");
    assert_eq!(parse_floor("#@E#\n", 200).expect("parses").starts[0].z, 400);
    assert_eq!(parse_floor("#@E#\n", 255).expect("parses").starts[0].z, 510);
}

#[test]
fn floor_errors_carry_line_and_column() {
    assert_eq!(
        parse_floor("###\n#X#\n", 0),
        Err(LevelError::UnknownChar {
            ch: 'X',
            line: 2,
            col: 2
        })
    );
    assert_eq!(
        parse_floor("###\n##\n", 0),
        Err(LevelError::Ragged { line: 2 })
    );
    assert_eq!(parse_floor("", 0), Err(LevelError::Empty));
}

#[test]
fn a_boiler_and_a_trigger_go_together() {
    assert_eq!(
        parse_level("#####\n#@E&#\n#####\n"),
        Err(LevelError::BoilerWithoutTrigger)
    );
    assert_eq!(
        parse_level("#####\n#@E^#\n#####\n"),
        Err(LevelError::TriggerWithoutBoiler)
    );
    assert_eq!(
        parse_level("######\n#@E&&#\n######\n"),
        Err(LevelError::MultipleBoilers)
    );
    assert_eq!(
        parse_level("######\n#@E^^#\n######\n"),
        Err(LevelError::MultipleTriggers)
    );
    let ok = parse_level("######\n#@E&^#\n######\n").expect("parses");
    assert_eq!(
        (ok.boiler, ok.trigger),
        (Some(at(3, 1, 0)), Some(at(4, 1, 0)))
    );
}

#[test]
fn a_one_floor_level_cannot_have_stairs() {
    assert!(matches!(
        parse_level("#####\n#@E>#\n#####\n"),
        Err(LevelError::StairInWrongFloor { floor: 0, .. })
    ));
    assert!(matches!(
        parse_level("#####\n#@E<#\n#####\n"),
        Err(LevelError::StairInWrongFloor { floor: 0, .. })
    ));
}

// ---- floors and stairs ----------------------------------------------------

#[test]
fn single_floor_levels_parse_without_a_manifest() {
    for text in [
        SCAFFOLD_LEVEL,
        SCROLL_TEST_LEVEL,
        PROVING_LEVEL,
        GREY_BOX_LEVEL,
    ] {
        let level = parse_level(text).expect("parses");
        assert_eq!(level.floors, 1);
        assert!(level.stairs.is_empty() && level.water.is_empty());
        assert!(level.fuel.is_empty() && level.relics.is_empty() && level.vents.is_empty());
        assert!(level.boiler.is_none() && level.trigger.is_none() && level.ice_blocks.is_empty());
        assert_eq!(level.dims.d, 1, "the sim hash covers dims, so d stays 1");
        assert_eq!(
            level.solid.len(),
            usize::from(level.dims.w) * usize::from(level.dims.h)
        );
    }
}

#[test]
fn layers_are_floor_slab_floor() {
    let level = ruin_of(&TWOFLOOR).expect("parses");
    assert_eq!(level.floors, 2);
    assert_eq!(level.dims, Dims { w: 7, h: 5, d: 3 }, "d = 2 * floors - 1");
    for y in 0..5 {
        for x in 0..7 {
            let i = level.dims.index(at(x, y, 1)).expect("on the grid");
            assert!(level.solid[i], "the slab at ({x}, {y}) is solid");
        }
    }
    let open = |p: Pos| !level.solid[level.dims.index(p).expect("on the grid")];
    assert!(
        open(at(1, 1, 0)) && open(at(1, 1, 2)),
        "floors have open cells"
    );
    // Three floors: layers 0, 2 and 4, slabs on 1 and 3.
    let three = ["#@E>#\n", "#<.>#\n", "#<..#\n"];
    let lvl = ruin_of(&three).expect("parses");
    assert_eq!(lvl.dims.d, 5);
    assert_eq!(lvl.floors, 3);
    assert_eq!(lvl.start.z, 0);
}

#[test]
fn stairs_pair_by_reading_order() {
    // Two `>` on floor 1 and two `<` on floor 2: first with first.
    let floors = [
        "#########\n#@E.>.>.#\n#########\n",
        "#########\n#.<...<.#\n#########\n",
    ];
    let level = ruin_of(&floors).expect("parses");
    let stair = |from: Pos| level.stairs.iter().find(|s| s.from == from).copied();
    assert_eq!(
        stair(at(4, 1, 0)),
        Some(Stair {
            from: at(4, 1, 0),
            to: at(2, 1, 2),
            down: true
        })
    );
    assert_eq!(
        stair(at(6, 1, 0)),
        Some(Stair {
            from: at(6, 1, 0),
            to: at(6, 1, 2),
            down: true
        })
    );
    assert_eq!(
        stair(at(2, 1, 2)),
        Some(Stair {
            from: at(2, 1, 2),
            to: at(4, 1, 0),
            down: false
        })
    );
    assert_eq!(level.stairs.len(), 4, "both directions of both pairs");
    assert_eq!(stair_pair(&level, at(6, 1, 2)), Some(at(6, 1, 0)));
    assert_eq!(arrival(&level, at(4, 1, 0)), at(2, 1, 2));
    assert_eq!(
        arrival(&level, at(3, 1, 0)),
        at(3, 1, 0),
        "a plain cell is itself"
    );
    // Sorted by (z, y, x) of `from`.
    let keys: Vec<(u16, u16, u16)> = level
        .stairs
        .iter()
        .map(|s| (s.from.z, s.from.y, s.from.x))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted);
}

#[test]
fn stair_errors_name_the_stair() {
    assert!(matches!(
        ruin_of(&["#@E>>#\n", "#<..#\n"]),
        Err(LevelError::StairUnpaired { floor: 0, .. })
    ));
    assert!(matches!(
        ruin_of(&["#@E>#\n", "#<.<#\n"]),
        Err(LevelError::StairUnpaired { floor: 1, .. })
    ));
    assert!(matches!(
        ruin_of(&["#@E<#\n", "#...#\n"]),
        Err(LevelError::StairInWrongFloor { floor: 0, .. })
    ));
    assert!(matches!(
        ruin_of(&["#@E>#\n", "#<>#\n"]),
        Err(LevelError::StairInWrongFloor { floor: 1, .. })
    ));
}

#[test]
fn the_start_and_entrance_belong_on_floor_one() {
    assert_eq!(
        ruin_of(&["#...>#\n", "#@E<#\n"]),
        Err(LevelError::StartNotOnFloorOne)
    );
    assert_eq!(
        ruin_of(&["#@..>#\n", "#E.<#\n"]),
        Err(LevelError::EntranceNotOnFloorOne)
    );
    assert_eq!(
        ruin_of(&["#@E.>#\n", "#@.<#\n"]),
        Err(LevelError::MultipleStarts)
    );
}

#[test]
fn a_smaller_floor_is_padded_with_walls() {
    let level = ruin_of(&["#@E.>#\n", "#<#\n"]).expect("parses");
    assert_eq!(level.dims, Dims { w: 6, h: 1, d: 3 });
    let i = level.dims.index(at(4, 0, 2)).expect("on the grid");
    assert!(level.solid[i], "the padding is wall");
}

#[test]
fn an_error_inside_a_floor_names_the_floor() {
    let named = vec![
        ("one".to_string(), "#@E>#\n".to_string()),
        ("two".to_string(), "#<X#\n".to_string()),
    ];
    match level_from_floors(&named, None) {
        Err(LevelError::InFloor { name, error }) => {
            assert_eq!(name, "two");
            assert!(matches!(
                *error,
                LevelError::UnknownChar {
                    ch: 'X',
                    line: 1,
                    col: 3
                }
            ));
        }
        other => panic!("{other:?}"),
    }
}

// ---- ids ------------------------------------------------------------------

fn feature(kind: IdKind, floor: &str, x: u16, y: u16) -> crate::ids::Feature {
    crate::ids::Feature {
        kind,
        floor: floor.to_string(),
        x,
        y,
    }
}

#[test]
fn single_floor_levels_keep_reading_order_ids_without_an_ids_file() {
    let grey = parse_level(GREY_BOX_LEVEL).expect("parses");
    let ids: Vec<u16> = grey.ids.spots.iter().map(|s| s.0).collect();
    assert_eq!(
        ids,
        (0..7).collect::<Vec<u16>>(),
        "seven spawns, ids 0 to 6"
    );
    assert_eq!(grey.ids.spots.len(), grey.spawns.len());
    assert_eq!(grey.ids.doors.len(), grey.doors.len());
    // The scaffold has a door: its id is 0.
    let scaffold = parse_level(SCAFFOLD_LEVEL).expect("parses");
    assert_eq!(scaffold.ids.doors, vec![DoorId(0)]);
    let level = ruin_of(&TWOFLOOR).expect("parses");
    assert!(level.ids.doors.is_empty() && level.ids.blocks.is_empty());
}

#[test]
fn ids_attach_in_reading_order() {
    let floors = vec![(
        "floor-1".to_string(),
        "#########\n#@E.D..D#\n#########\n".to_string(),
    )];
    let ids = "door 5 floor-1 7 1\ndoor 2 floor-1 4 1\n";
    let level = level_from_floors(&floors, Some(ids)).expect("parses");
    assert_eq!(level.doors, vec![at(4, 1, 0), at(7, 1, 0)]);
    assert_eq!(
        level.ids.doors,
        vec![DoorId(2), DoorId(5)],
        "parallel to the doors"
    );
}

#[test]
fn a_missing_or_duplicate_id_is_an_error() {
    let floors = vec![(
        "f".to_string(),
        "#########\n#@E.D..D#\n#########\n".to_string(),
    )];
    assert_eq!(
        level_from_floors(&floors, Some("door 1 f 4 1\n")),
        Err(LevelError::IdMissing {
            kind: "door",
            floor: "f".to_string(),
            x: 7,
            y: 1
        })
    );
    assert_eq!(
        level_from_floors(&floors, Some("door 1 f 4 1\ndoor 1 f 7 1\n")),
        Err(LevelError::IdDuplicate {
            kind: "door",
            id: 1
        })
    );
    assert_eq!(
        level_from_floors(&floors, Some("door 1 f 4 1\ndoor 2 f 4 1\ndoor 3 f 7 1\n")),
        Err(LevelError::IdDuplicate {
            kind: "door",
            id: 2
        }),
        "two ids at one place"
    );
    assert!(matches!(
        level_from_floors(&floors, Some("door one f 4 1\n")),
        Err(LevelError::IdsFileBadLine { line: 1 })
    ));
    assert!(matches!(
        level_from_floors(&floors, Some("# fine\nchest 1 f 4 1\n")),
        Err(LevelError::IdsFileBadLine { line: 2 })
    ));
    // A retired id is not a feature.
    let ok = level_from_floors(
        &floors,
        Some("door 1 f 4 1\ndoor 2 f 7 1\ndoor 9 retired\n"),
    );
    assert!(ok.is_ok());
}

#[test]
fn ids_survive_a_move_and_retire_a_far_one() {
    let before = vec![
        feature(IdKind::Door, "floor-1", 4, 1),
        feature(IdKind::Door, "floor-1", 10, 1),
    ];
    let first = assign_ids(&before, &[], 3);
    assert_eq!(
        write_ids(&first),
        "door 0 floor-1 4 1\ndoor 1 floor-1 10 1\n",
        "the first run gives reading-order ids"
    );
    // The first door moved two tiles: it keeps id 0.
    let moved = vec![
        feature(IdKind::Door, "floor-1", 6, 1),
        feature(IdKind::Door, "floor-1", 10, 1),
    ];
    let second = assign_ids(&moved, &first, 3);
    assert_eq!(
        write_ids(&second),
        "door 0 floor-1 6 1\ndoor 1 floor-1 10 1\n"
    );
    // Moved far (ten tiles): the old id is retired and a new one is given.
    let far = vec![
        feature(IdKind::Door, "floor-1", 16, 1),
        feature(IdKind::Door, "floor-1", 10, 1),
    ];
    let third = assign_ids(&far, &first, 3);
    assert_eq!(
        write_ids(&third),
        "door 0 retired\ndoor 1 floor-1 10 1\ndoor 2 floor-1 16 1\n"
    );
}

#[test]
fn ids_are_never_reused() {
    let a = vec![
        feature(IdKind::Cache, "f", 1, 1),
        feature(IdKind::Cache, "f", 5, 1),
    ];
    let first = assign_ids(&a, &[], 3);
    // The second cache is removed, then another is added elsewhere.
    let b = vec![feature(IdKind::Cache, "f", 1, 1)];
    let second = assign_ids(&b, &first, 3);
    assert_eq!(write_ids(&second), "cache 0 f 1 1\ncache 1 retired\n");
    let c = vec![
        feature(IdKind::Cache, "f", 1, 1),
        feature(IdKind::Cache, "f", 20, 3),
    ];
    let third = assign_ids(&c, &second, 3);
    assert_eq!(
        write_ids(&third),
        "cache 0 f 1 1\ncache 1 retired\ncache 2 f 20 3\n",
        "id 1 stays retired; the new cache is 2"
    );
    // And once more: still stable.
    assert_eq!(assign_ids(&c, &third, 3), third);
}

#[test]
fn an_id_never_changes_floor() {
    let a = vec![feature(IdKind::Door, "floor-1", 4, 1)];
    let first = assign_ids(&a, &[], 3);
    // The door appears on floor 2 at the same place: a new door, the old one retires.
    let b = vec![feature(IdKind::Door, "floor-2", 4, 1)];
    let second = assign_ids(&b, &first, 3);
    assert_eq!(write_ids(&second), "door 0 retired\ndoor 1 floor-2 4 1\n");
    assert_eq!(check_floor_stability(&first, &second), Ok(()));
    // The checker names an id that did move.
    let old = parse_ids("door 0 floor-1 4 1\n").expect("parses");
    let bad = parse_ids("door 0 floor-2 4 1\n").expect("parses");
    assert_eq!(
        check_floor_stability(&old, &bad),
        Err(LevelError::IdFloorChanged {
            kind: "door",
            id: 0
        })
    );
}

#[test]
fn an_exact_match_beats_a_neighbour_that_moved_onto_it() {
    let first = assign_ids(
        &[
            feature(IdKind::Door, "f", 4, 1),
            feature(IdKind::Door, "f", 6, 1),
        ],
        &[],
        3,
    );
    // Door 0 moved onto x = 5; door 1 stayed at 6. Door 1 keeps its id.
    let second = assign_ids(
        &[
            feature(IdKind::Door, "f", 5, 1),
            feature(IdKind::Door, "f", 6, 1),
        ],
        &first,
        3,
    );
    assert_eq!(write_ids(&second), "door 0 f 5 1\ndoor 1 f 6 1\n");
}

#[test]
fn the_ids_file_round_trips() {
    let text = "# a comment\ndoor 3 f 4 1\ndoor 2 retired\nspot 0 g 1 2 # trailing\n";
    let entries = parse_ids(text).expect("parses");
    assert_eq!(entries.len(), 3);
    let written = write_ids(&entries);
    assert_eq!(written, "door 2 retired\ndoor 3 f 4 1\nspot 0 g 1 2\n");
    assert_eq!(parse_ids(&written).expect("parses"), {
        let mut sorted = entries.clone();
        sorted.sort_by_key(|e: &IdEntry| (e.kind, e.id));
        sorted
    });
}

#[test]
fn features_come_out_floor_by_floor_in_reading_order() {
    let floors = vec![
        ("a".to_string(), "####\n#@E>\n#I.#\n".to_string()),
        ("b".to_string(), "####\n#<hD\n####\n".to_string()),
    ];
    let features = features_from_texts(&floors).expect("parses");
    let kinds: Vec<(IdKind, &str)> = features
        .iter()
        .map(|f| (f.kind, f.floor.as_str()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (IdKind::Block, "a"),
            (IdKind::Door, "b"),
            (IdKind::Spot, "b"),
        ],
        "floor a first; within a floor doors, caches, relics, spots, blocks"
    );
}

// ---- the manifest ---------------------------------------------------------

#[test]
fn a_manifest_names_floors_in_order_and_an_ids_file() {
    let m = parse_manifest(
        "# the ruin\nfloor 1 first f1.txt\nfloor 2 second f2.txt # deeper\nids ids.txt\n",
    )
    .expect("parses");
    assert_eq!(
        m.floors,
        vec![
            ("first".to_string(), "f1.txt".to_string()),
            ("second".to_string(), "f2.txt".to_string())
        ]
    );
    assert_eq!(m.ids.as_deref(), Some("ids.txt"));
    assert_eq!(m.id_drift, None);
    assert_eq!(
        parse_manifest("floor 1 a b\nid_drift 5\n").map(|m| m.id_drift),
        Ok(Some(5))
    );
    assert_eq!(
        parse_manifest("floor 1 a b\nid_drift 5\nid_drift 6\n"),
        Err(LevelError::UnknownManifestLine { line: 3 })
    );
    assert_eq!(
        parse_manifest("floor 1 a b\nid_drift many\n"),
        Err(LevelError::UnknownManifestLine { line: 2 })
    );
    assert_eq!(
        parse_manifest("floor 2 x y\n"),
        Err(LevelError::FloorMissing { floor: 1 })
    );
    assert_eq!(
        parse_manifest("# nothing\n"),
        Err(LevelError::FloorMissing { floor: 1 })
    );
    assert_eq!(
        parse_manifest("floor 1 a b\nwall 1\n"),
        Err(LevelError::UnknownManifestLine { line: 2 })
    );
    assert_eq!(
        parse_manifest("floor one a b\n"),
        Err(LevelError::UnknownManifestLine { line: 1 })
    );
    assert_eq!(
        parse_manifest("floor 1 a b\nids x\nids y\n"),
        Err(LevelError::UnknownManifestLine { line: 3 })
    );
}

#[test]
fn parse_ruin_reads_floors_through_the_callback() {
    let manifest = "floor 1 top top.txt\nfloor 2 low low.txt\nids ids.txt\n";
    let ids = "door 7 top 4 0\n";
    let read = |name: &str| match name {
        "top.txt" => Some("#@E>D#\n".to_string()),
        "low.txt" => Some("#<...#\n".to_string()),
        _ => None,
    };
    let level = parse_ruin(manifest, Some(ids), &read).expect("parses");
    assert_eq!(level.floors, 2);
    assert_eq!(level.ids.doors, vec![DoorId(7)]);
    assert_eq!(
        parse_ruin(manifest, None, &read),
        Err(LevelError::IdsFileUnreadable)
    );
    let missing = |name: &str| if name == "top.txt" { read(name) } else { None };
    assert_eq!(
        parse_ruin(manifest, Some(ids), &missing),
        Err(LevelError::FloorMissing { floor: 2 })
    );
    // No `ids` line: reading-order ids.
    let bare =
        parse_ruin("floor 1 top top.txt\nfloor 2 low low.txt\n", None, &read).expect("parses");
    assert_eq!(bare.ids.doors, vec![DoorId(0)]);
}

// ---- reachability ---------------------------------------------------------

#[test]
fn reach_worst_case_seals_doors_and_liquid_water() {
    let rooms = parse_level(DOORROOM).expect("parses");
    let set = worst_case(&rooms, &[], &[]);
    assert!(in_set(&rooms, &set, at(3, 1, 0)), "the entrance room is in");
    assert!(!in_set(&rooms, &set, at(6, 2, 0)), "the sealed door is not");
    assert!(!in_set(&rooms, &set, at(8, 2, 0)), "nor the F behind it");
    let melted = worst_case(&rooms, &[rooms.ids.doors[0]], &[]);
    assert!(in_set(&rooms, &melted, at(6, 2, 0)) && in_set(&rooms, &melted, at(8, 2, 0)));

    let bridge = parse_level(BRIDGE).expect("parses");
    let set = worst_case(&bridge, &[], &[]);
    assert!(in_set(&bridge, &set, at(4, 1, 0)), "the near bank");
    assert!(!in_set(&bridge, &set, at(5, 1, 0)), "liquid water is not");
    assert!(
        !in_set(&bridge, &set, at(9, 1, 0)),
        "the R on the far side is out"
    );
    // Frozen, the same level is whole.
    let frozen = Passable {
        water_walkable: bridge.water.clone(),
        ..Passable::default()
    };
    let all = reachable(&bridge, &frozen, bridge.start);
    assert!(in_set(&bridge, &all, at(9, 1, 0)));

    let blocks = parse_level(BLOCKROOM).expect("parses");
    assert!(!in_set(
        &blocks,
        &worst_case(&blocks, &[], &[]),
        at(7, 1, 0)
    ));
    assert!(in_set(
        &blocks,
        &worst_case(&blocks, &[], &[BlockId(0)]),
        at(7, 1, 0)
    ));
}

#[test]
fn reach_uses_step_on_transitions_not_a_direct_stair_link() {
    let level = ruin_of(&TWOFLOOR).expect("parses");
    let none = Passable::default();
    let from_start = reachable(&level, &none, level.start);
    let stair_down = at(3, 2, 0);
    let landing = at(3, 2, 2);
    // A neighbour of the `>` reaches the landing on floor 2.
    assert!(in_set(&level, &from_start, landing));
    // Nothing steps *onto* the `>` and stays: the `>` cell is reached only by
    // arriving from floor 2's `<` neighbours.
    let up_neighbour_only = reachable(&level, &none, at(1, 1, 2));
    assert!(
        in_set(&level, &up_neighbour_only, stair_down),
        "the way back lands on the `>`"
    );
    assert!(
        in_set(&level, &up_neighbour_only, at(1, 1, 0)),
        "and from there floor 1"
    );
    // The landing reaches its own neighbours: floor 2 is walkable.
    assert!(in_set(&level, &from_start, at(1, 1, 2)));
    // A party standing on the landing is in the worst-case set (it can walk off
    // and back on).
    let set = worst_case(&level, &[], &[]);
    assert!(in_set(&level, &set, landing) && in_set(&level, &set, at(5, 3, 2)));
}

#[test]
fn an_isolated_paired_landing_is_not_reachable_home() {
    let island = ruin_of(&ISLANDLANDING).expect("parses");
    let none = Passable::default();
    let forward = reachable(&island, &none, island.start);
    let landing = at(3, 2, 2);
    assert!(
        in_set(&island, &forward, landing),
        "the neighbour of the upper stair reaches the landing"
    );
    let home = can_reach(&island, &none, island.exit);
    assert!(
        !in_set(&island, &home, landing),
        "but the landing has no legal first step, so it cannot get home"
    );
    let set = worst_case(&island, &[], &[]);
    assert!(
        !in_set(&island, &set, landing),
        "a forward-only flood would wrongly include it"
    );
    assert!(in_set(&island, &set, at(1, 1, 0)));

    let open = ruin_of(&OPENLANDING).expect("parses");
    let set = worst_case(&open, &[], &[]);
    assert!(
        in_set(&open, &set, at(3, 2, 2)),
        "a landing with one open neighbour gets home"
    );
    assert!(in_set(&open, &set, at(4, 2, 2)));
}

#[test]
fn place_frozen_keeps_a_good_tile_and_moves_a_bad_one() {
    let bridge = parse_level(BRIDGE).expect("parses");
    let set = worst_case(&bridge, &[], &[]);
    // A good tile stays.
    assert_eq!(place_frozen(&bridge, &set, at(2, 1, 0)), Some(at(2, 1, 0)));
    // A tile in water: the nearest member of the set, the near bank.
    assert_eq!(place_frozen(&bridge, &set, at(6, 1, 0)), Some(at(4, 1, 0)));

    let rooms = parse_level(DOORROOM).expect("parses");
    let set = worst_case(&rooms, &[], &[]);
    // Behind a sealed door, or on it: the nearest cells of the entrance room are
    // (5, 1), (5, 2) and (5, 3), all as near by Chebyshev distance; the tie goes
    // to reading order (y, x), so (5, 1).
    assert_eq!(place_frozen(&rooms, &set, at(8, 2, 0)), Some(at(5, 1, 0)));
    assert_eq!(place_frozen(&rooms, &set, at(6, 2, 0)), Some(at(5, 1, 0)));
    assert_eq!(place_frozen(&rooms, &set, at(7, 1, 0)), Some(at(5, 1, 0)));

    // On the slab between floors 1 and 2, which counts as floor 1: the cell at the same place
    // there is the `>`, and it is in the set.
    let two = ruin_of(&TWOFLOOR).expect("parses");
    let set = worst_case(&two, &[], &[]);
    assert_eq!(place_frozen(&two, &set, at(3, 2, 1)), Some(at(3, 2, 0)));
    // A wall on floor 2 is moved to the nearest open cell of floor 2.
    assert_eq!(place_frozen(&two, &set, at(0, 0, 2)), Some(at(1, 1, 2)));
}

#[test]
fn place_frozen_falls_back_to_the_floor_above_and_gives_none_for_an_empty_set() {
    // Floor 2 has no cell in the set (an isolated landing): fall to the floor above.
    let island = ruin_of(&ISLANDLANDING).expect("parses");
    let set = worst_case(&island, &[], &[]);
    let placed = place_frozen(&island, &set, at(3, 2, 2)).expect("some cell");
    assert_eq!(placed.z, 0, "the floor above, the one nearer the entrance");
    // No cell in the set on any floor.
    let none = vec![false; 7 * 5 * 3];
    let level = ruin_of(&TWOFLOOR).expect("parses");
    assert_eq!(
        place_frozen(&level, &none, at(1, 1, 0)),
        None,
        "an empty set places nowhere"
    );
}

#[test]
fn place_frozen_is_total_on_every_fixture_cell() {
    let mut levels = vec![
        parse_level(DOORROOM).expect("parses"),
        parse_level(BRIDGE).expect("parses"),
        parse_level(HALL).expect("parses"),
        parse_level(BLOCKROOM).expect("parses"),
        ruin_of(&TWOFLOOR).expect("parses"),
        ruin_of(&ISLANDLANDING).expect("parses"),
        ruin_of(&OPENLANDING).expect("parses"),
    ];
    levels.push(parse_level(PROVING_LEVEL).expect("parses"));
    for level in &levels {
        let set = worst_case(level, &[], &[]);
        assert!(set.iter().any(|s| *s), "the set is not empty");
        let d = level.dims;
        for z in 0..d.d {
            for y in 0..d.h {
                for x in 0..d.w {
                    let fell = at(x, y, z);
                    let placed = place_frozen(level, &set, fell)
                        .unwrap_or_else(|| panic!("{fell:?} is not placed"));
                    assert!(
                        in_set(level, &set, placed),
                        "{fell:?} landed outside the set at {placed:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn never_panics_on_junk_floors() {
    let wide = format!("{}\n", "#".repeat(usize::from(u16::MAX)));
    let _ = parse_floor(&wide, 0);
    let too_wide = format!("{}\n", "#".repeat(usize::from(u16::MAX) + 1));
    assert_eq!(parse_floor(&too_wide, 0), Err(LevelError::TooLarge));
    let long = format!("#@E{}\n", ".".repeat(10_000));
    let _ = parse_level(&long);
    for text in [
        "",
        "\n",
        "\n\n",
        "#",
        "#\n##\n",
        "@",
        "<",
        ">",
        "&^",
        "~~~",
        "\u{0}\u{e9}",
    ] {
        let _ = parse_level(text);
        let _ = ruin_of(&[text, text]);
        let _ = parse_manifest(text);
        let _ = parse_ids(text);
    }
    // A stair at the far edge of the widest rows.
    let edge = format!("{}>\n", "#".repeat(usize::from(u16::MAX) - 1));
    let _ = ruin_of(&[&edge, &edge]);
    // Seeded junk over the whole alphabet.
    let alphabet: Vec<char> = "#.@E D*,~IFRV&^<>ahp\n\r".chars().collect();
    let mut state: u64 = 99;
    for _ in 0..2000 {
        let mut one = String::new();
        let mut two = String::new();
        for text in [&mut one, &mut two] {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let len = usize::try_from((state >> 33) % 60).expect("small");
            for _ in 0..len {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let pick = usize::try_from((state >> 33) % alphabet.len() as u64).expect("small");
                text.push(alphabet[pick]);
            }
        }
        if let Ok(level) = ruin_of(&[&one, &two]) {
            let set = worst_case(&level, &[], &[]);
            let _ = place_frozen(&level, &set, level.start);
            let _ = level.to_sim(0);
        }
    }
}

// ---- sizes, floor names and running out of ids ----------------------------

#[test]
fn the_cell_limit_is_the_sims_own() {
    use crate::floor::MAX_CELLS;
    let at_limit = Dims {
        w: 2048,
        h: 2048,
        d: 1,
    };
    assert_eq!(at_limit.len(), MAX_CELLS);
    assert!(rimedelve_sim::Sim::new(at_limit, 0).is_ok());
    let over = Dims {
        w: 2049,
        h: 2048,
        d: 1,
    };
    assert_eq!(
        rimedelve_sim::Sim::new(over, 0).err(),
        Some(rimedelve_sim::SimError::TooLarge)
    );
}

#[test]
fn a_wide_floor_and_a_tall_floor_are_refused_before_anything_is_allocated() {
    // Each floor is small (60000 cells); stacked and padded they would be
    // 60000 x 60000 x 3 cells, about 10 gigabytes of wall flags.
    let wide = format!("{}\n", "#".repeat(60_000));
    let tall = "#\n".repeat(60_000);
    assert!(parse_floor(&wide, 0).is_ok());
    assert!(parse_floor(&tall, 1).is_ok());
    let floors = vec![("wide".to_string(), wide), ("tall".to_string(), tall)];
    assert_eq!(level_from_floors(&floors, None), Err(LevelError::TooLarge));
    // One floor over the limit by itself is refused at the parse.
    let big = format!("{}\n", "#".repeat(60_000)).repeat(70);
    assert_eq!(parse_floor(&big, 0), Err(LevelError::TooLarge));
}

#[test]
fn two_floors_with_one_name_are_refused() {
    let manifest = "floor 1 ground a.txt\nfloor 2 ground b.txt\n";
    assert_eq!(
        parse_manifest(manifest),
        Err(LevelError::DuplicateFloorName {
            name: "ground".to_string()
        })
    );
    let floors = vec![
        ("same".to_string(), TWOFLOOR[0].to_string()),
        ("same".to_string(), TWOFLOOR[1].to_string()),
    ];
    assert_eq!(
        level_from_floors(&floors, None),
        Err(LevelError::DuplicateFloorName {
            name: "same".to_string()
        })
    );
}

#[test]
fn ids_run_out_with_an_error_and_never_repeat() {
    // Reading-order ids: 65536 fit (0 to 65535), one more does not.
    assert!(LevelIds::reading_order(65_536, 0, 0, 0, 0).is_ok());
    assert_eq!(
        LevelIds::reading_order(65_537, 0, 0, 0, 0),
        Err(LevelError::IdsExhausted { kind: "door" })
    );
    // assign_ids: a file holding id 65535 (live or retired) leaves nothing to give.
    for old_text in ["door 65535 f 1 1\n", "door 65535 retired\n"] {
        let old = parse_ids(old_text).expect("parses");
        let features = vec![
            feature(IdKind::Door, "f", 1, 1),
            feature(IdKind::Door, "f", 9, 9),
        ];
        let result = try_assign_ids(&features, &old, 3);
        // The live one keeps its id; the new door has none left.
        assert_eq!(
            result,
            Err(LevelError::IdsExhausted { kind: "door" }),
            "{old_text}"
        );
    }
    // A single new door on an empty file takes id 0.
    let ok = try_assign_ids(&[feature(IdKind::Door, "f", 1, 1)], &[], 3).expect("ids");
    assert_eq!(write_ids(&ok), "door 0 f 1 1\n");
}
