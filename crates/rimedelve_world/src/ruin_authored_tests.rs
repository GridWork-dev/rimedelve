//! The authored ruin as the crate embeds it: what it holds, that the embedded ids are the ones
//! `assign-ids` would write, and that the first spot of floor 1 is the Husk the first descent
//! meets.

use rimedelve_sim::Pos;

use crate::ids::{SpotId, assign_ids, check_floor_stability, parse_ids, write_ids};
use crate::level::Level;
use crate::ruin::{RUIN_FLOORS, RUIN_IDS, RUIN_MANIFEST, features_from_texts, parse_manifest};
use crate::ruin_level;

fn level() -> Level {
    ruin_level().expect("the embedded ruin parses")
}

#[test]
fn the_embedded_ruin_holds_the_counts_of_its_design() {
    let l = level();
    assert_eq!(l.floors, 3);
    // Every floor is 44 x 26. Three floors and the two slabs between them make five layers.
    assert_eq!((l.dims.w, l.dims.h, l.dims.d), (44, 26, 5));
    assert_eq!(l.fuel.len(), 13);
    assert_eq!(l.relics.len(), 10);
    assert_eq!(l.spawns.len(), 17);
    assert_eq!(l.doors.len(), 5);
    assert_eq!(l.ice_blocks.len(), 3);
    assert_eq!(l.stairs.len(), 4, "two pairs, both directions");
    assert!(l.boiler.is_some() && l.trigger.is_some());
    // The entrance and the party's start are on floor 1.
    assert_eq!((l.exit.z, l.start.z), (0, 0));
    // Every enemy letter is a kind the rules know.
    assert!(l.spawns.iter().all(|(_, c)| matches!(c, 'h' | 'p' | 's')));
}

#[test]
fn the_first_spot_of_floor_one_is_a_husk() {
    // The first descent spawns the first `[first] enemy_spots` present spots of floor 1 in id
    // order: spot 0, which must be a Husk and the topmost enemy of the floor.
    let l = level();
    let (first_pos, first_kind) = l.spawns[0];
    assert_eq!(first_kind, 'h');
    assert_eq!(first_pos.z, 0);
    assert_eq!(l.ids.spots[0], SpotId(0));
    let on_floor_one: Vec<&(Pos, char)> = l.spawns.iter().filter(|(p, _)| p.z == 0).collect();
    assert!(on_floor_one.len() > 1, "floor 1 has more than the first");
    assert!(
        on_floor_one
            .iter()
            .skip(1)
            .all(|(p, _)| (p.y, p.x) > (first_pos.y, first_pos.x))
    );
}

#[test]
fn the_embedded_ids_are_what_assign_ids_would_write() {
    let manifest = parse_manifest(RUIN_MANIFEST).expect("the manifest parses");
    assert_eq!(manifest.ids.as_deref(), Some("ids.txt"));
    let floors: Vec<(String, String)> = manifest
        .floors
        .iter()
        .map(|(name, file)| {
            let text = RUIN_FLOORS
                .iter()
                .find(|(f, _)| f == file)
                .map(|(_, t)| (*t).to_string())
                .expect("every floor the manifest names is embedded");
            (name.clone(), text)
        })
        .collect();
    assert_eq!(floors.len(), RUIN_FLOORS.len());
    let old = parse_ids(RUIN_IDS).expect("the ids file parses");
    let features = features_from_texts(&floors).expect("the floors parse");
    let new = assign_ids(&features, &old, 3).expect("ids are available");
    check_floor_stability(&old, &new).expect("no id changed floor");
    assert_eq!(write_ids(&new), write_ids(&old));
    assert!(
        !RUIN_IDS.contains("retired"),
        "the ids file lists no retired id"
    );
}
