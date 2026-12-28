//! The surface map format.

use super::*;

/// The rules' counts and `vent_gap` as the standard `rules.txt` gives them
/// (3 woodcutters, 2 stokers, 1 torchmaker, 1 tender; 18 tiles). The
/// `rimedelve_game` tests pin that these are the rules' numbers.
const STANDARD: SurfaceLimits = SurfaceLimits {
    sites: [3, 2, 1, 1],
    vent_gap: 18,
};

/// The limits of the small fixture below: one site of each kind and a gap of 3.
const MINI_LIMITS: SurfaceLimits = SurfaceLimits {
    sites: [1, 1, 1, 1],
    vent_gap: 3,
};

/// A 10 x 8 surface with one of everything. The furnace is at (4, 3); the
/// nearest vents are 3 tiles away.
const MINI: &str = "\
##########
#V......V#
#..W..S..#
#...O....#
#..T..N..#
#,,....>.#
#V......V#
##########
";

fn at(x: u16, y: u16) -> Pos {
    Pos { x, y, z: 0 }
}

/// `MINI` with the character at `(x, y)` replaced.
fn mini_with(x: usize, y: usize, ch: char) -> String {
    with_char(MINI, x, y, ch)
}

/// `text` with the character at `(x, y)` replaced.
fn with_char(text: &str, x: usize, y: usize, ch: char) -> String {
    text.lines()
        .enumerate()
        .map(|(row, line)| {
            if row == y {
                line.chars()
                    .enumerate()
                    .map(|(col, c)| if col == x { ch } else { c })
                    .collect::<String>()
            } else {
                line.to_string()
            }
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

fn mini() -> Surface {
    parse_surface(MINI, None, &MINI_LIMITS).expect("the fixture parses")
}

#[test]
fn every_character_has_its_meaning() {
    let s = mini();
    assert_eq!(s.dims, Dims { w: 10, h: 8, d: 1 });
    // `#` is a wall and nothing else is.
    assert!(s.solid[0]);
    // Two full rows of ten and a wall at each end of the six rows between.
    assert_eq!(s.solid.iter().filter(|&&w| w).count(), 10 + 10 + 6 * 2);
    assert!(
        !s.solid[usize::from(s.dims.w) * 3 + 4],
        "the furnace tile is open"
    );
    // `O`, `>`, the four sites, `V` and `,`.
    assert_eq!(s.furnace, at(4, 3));
    assert_eq!(s.stairs, at(7, 5));
    let kinds: Vec<(Pos, SiteKind)> = s.sites.iter().map(|&(p, k, _)| (p, k)).collect();
    assert_eq!(
        kinds,
        [
            (at(3, 2), SiteKind::Woodcutter),
            (at(6, 2), SiteKind::Stoker),
            (at(3, 4), SiteKind::Torchmaker),
            (at(6, 4), SiteKind::Tender),
        ]
    );
    assert_eq!(s.vents, [at(1, 1), at(8, 1), at(1, 6), at(8, 6)]);
    assert_eq!(s.sky, [at(1, 5), at(2, 5)]);
}

#[test]
fn sky_tiles_parse() {
    let s = parse_surface(&mini_with(5, 2, ','), None, &MINI_LIMITS).expect("a sky tile");
    assert_eq!(s.sky, [at(5, 2), at(1, 5), at(2, 5)], "reading order");
    // Sky is open ground: not solid, and not a site.
    assert!(!s.solid[usize::from(s.dims.w) * 2 + 5]);
}

#[test]
fn every_error_has_its_line_and_column() {
    let parse = |t: &str| parse_surface(t, None, &MINI_LIMITS);
    assert_eq!(parse(""), Err(SurfaceError::Empty));
    assert_eq!(parse("\n\n"), Err(SurfaceError::Empty));
    // A short third line.
    let ragged = MINI.replacen("#..W..S..#", "#..W..S.#", 1);
    assert_eq!(parse(&ragged), Err(SurfaceError::Ragged { line: 3 }));
    // An unknown character: line and column count from 1.
    assert_eq!(
        parse(&mini_with(4, 2, 'x')),
        Err(SurfaceError::UnknownChar {
            ch: 'x',
            line: 3,
            col: 5
        })
    );
    // `@`, `E` and a space are not surface tiles.
    for ch in ['@', 'E', ' ', 'p', 'D', '*'] {
        assert!(
            matches!(
                parse(&mini_with(5, 4, ch)),
                Err(SurfaceError::UnknownChar { .. })
            ),
            "{ch:?}"
        );
    }
    assert_eq!(parse(&mini_with(4, 3, '.')), Err(SurfaceError::NoFurnace));
    assert_eq!(
        parse(&mini_with(5, 3, 'O')),
        Err(SurfaceError::ManyFurnaces { line: 4, col: 6 })
    );
    assert_eq!(parse(&mini_with(7, 5, '.')), Err(SurfaceError::NoStairs));
    assert_eq!(
        parse(&mini_with(8, 5, '>')),
        Err(SurfaceError::ManyStairs { line: 6, col: 9 })
    );
    // The rules say how many sites of each kind there must be.
    let two = SurfaceLimits {
        sites: [2, 1, 1, 1],
        ..MINI_LIMITS
    };
    assert_eq!(
        parse_surface(MINI, None, &two),
        Err(SurfaceError::SiteCount {
            kind: SiteKind::Woodcutter,
            found: 1,
            wanted: 2
        })
    );
    assert_eq!(
        parse(&mini_with(3, 2, 'S')),
        Err(SurfaceError::SiteCount {
            kind: SiteKind::Woodcutter,
            found: 0,
            wanted: 1
        })
    );
    // A vent nearer than the gap: the first in reading order is named.
    let wide = SurfaceLimits {
        vent_gap: 4,
        ..MINI_LIMITS
    };
    assert_eq!(
        parse_surface(MINI, None, &wide),
        Err(SurfaceError::VentTooClose { x: 1, y: 1 })
    );
    // Chebyshev: a vent exactly `vent_gap` away is fine.
    assert!(parse_surface(MINI, None, &MINI_LIMITS).is_ok());
}

#[test]
fn a_surface_too_big_is_refused() {
    let wide = format!("{}\n", ".".repeat(MAX_SIDE + 1));
    assert_eq!(
        parse_surface(&wide, None, &MINI_LIMITS),
        Err(SurfaceError::TooLarge)
    );
    let tall = ".\n".repeat(MAX_SIDE + 1);
    assert_eq!(
        parse_surface(&tall, None, &MINI_LIMITS),
        Err(SurfaceError::TooLarge)
    );
}

#[test]
fn the_authored_map_parses() {
    let s = Surface::standard(&STANDARD).expect("the authored map parses with the standard counts");
    assert_eq!(s.sites.len(), 7);
    let count = |k: SiteKind| s.sites.iter().filter(|&&(_, kind, _)| kind == k).count();
    assert_eq!(
        SiteKind::ALL.map(count),
        [3, 2, 1, 1],
        "woodcutters, stokers, torchmaker, tender"
    );
    assert!(!s.vents.is_empty());
    assert!(!s.sky.is_empty());
}

#[test]
fn sites_carry_stable_ids() {
    let s = Surface::standard(&STANDARD).expect("authored map");
    let mut ids: Vec<u16> = s.sites.iter().map(|&(_, _, id)| id.0).collect();
    let n = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), n, "every site has its own id");

    // The ids come from the file, not from reading order: the id follows the
    // site when the file says so.
    let ids_file =
        "site 5 surface 3 2\nsite 9 surface 6 2\nsite 2 surface 3 4\nsite 7 surface 6 4\n";
    let s = parse_surface(MINI, Some(ids_file), &MINI_LIMITS).expect("ids from the file");
    let got: Vec<u16> = s.sites.iter().map(|&(_, _, id)| id.0).collect();
    assert_eq!(got, [5, 9, 2, 7]);

    // A site with no line is an error naming the place.
    let missing = "site 0 surface 3 2\nsite 1 surface 6 2\nsite 2 surface 3 4\n";
    assert_eq!(
        parse_surface(MINI, Some(missing), &MINI_LIMITS),
        Err(SurfaceError::Ids(LevelError::IdMissing {
            kind: "site",
            floor: "surface".to_string(),
            x: 6,
            y: 4
        }))
    );
    // An id given twice, and two lines at one place.
    let twice = "site 0 surface 3 2\nsite 0 surface 6 2\nsite 2 surface 3 4\nsite 3 surface 6 4\n";
    assert_eq!(
        parse_surface(MINI, Some(twice), &MINI_LIMITS),
        Err(SurfaceError::Ids(LevelError::IdDuplicate {
            kind: "site",
            id: 0
        }))
    );
    // A site that moved: its line says the old place, so the new one has none.
    let moved = "site 0 surface 3 2\nsite 1 surface 6 2\nsite 2 surface 3 4\nsite 3 surface 5 4\n";
    assert!(matches!(
        parse_surface(MINI, Some(moved), &MINI_LIMITS),
        Err(SurfaceError::Ids(LevelError::IdMissing { .. }))
    ));
    // A line on another floor does not name a surface site.
    let floor = "site 0 surface 3 2\nsite 1 surface 6 2\nsite 2 surface 3 4\nsite 3 floor-1 6 4\n";
    assert!(matches!(
        parse_surface(MINI, Some(floor), &MINI_LIMITS),
        Err(SurfaceError::Ids(LevelError::IdMissing { .. }))
    ));
    // A live line for a site the map no longer has.
    let stale = "site 0 surface 3 2\nsite 1 surface 6 2\nsite 2 surface 3 4\nsite 3 surface 6 4\nsite 4 surface 2 2\n";
    assert_eq!(
        parse_surface(MINI, Some(stale), &MINI_LIMITS),
        Err(SurfaceError::IdStale { id: 4 })
    );
    // A retired id stays listed and breaks nothing.
    let retired = "site 0 surface 3 2\nsite 1 surface 6 2\nsite 2 surface 3 4\nsite 3 surface 6 4\nsite 4 retired\n";
    assert!(parse_surface(MINI, Some(retired), &MINI_LIMITS).is_ok());
    // A line that is not an ids line is an error with its line number.
    assert_eq!(
        parse_surface(MINI, Some("site x\n"), &MINI_LIMITS),
        Err(SurfaceError::Ids(LevelError::IdsFileBadLine { line: 1 }))
    );
    // No ids file at all: reading-order ids.
    let plain = mini();
    let got: Vec<u16> = plain.sites.iter().map(|&(_, _, id)| id.0).collect();
    assert_eq!(got, [0, 1, 2, 3]);
}

#[test]
fn an_ids_file_holds_sites_only() {
    // A door line in the surface's file is refused, with its line and column.
    let door = "# ids\nsite 0 surface 3 2\n  door 4 surface 1 1\nsite 1 surface 6 2\n";
    assert_eq!(
        parse_surface(MINI, Some(door), &MINI_LIMITS),
        Err(SurfaceError::IdsUnexpectedKind {
            line: 3,
            col: 3,
            kind: "door"
        })
    );
    // A kind word after a comment character is a comment, not a line.
    let ok =
        "site 0 surface 3 2\nsite 1 surface 6 2\nsite 2 surface 3 4\nsite 3 surface 6 4 # door 9\n";
    assert!(parse_surface(MINI, Some(ok), &MINI_LIMITS).is_ok());
    // A retired non-site id is no better.
    assert!(matches!(
        parse_surface(MINI, Some("cache 2 retired\n"), &MINI_LIMITS),
        Err(SurfaceError::IdsUnexpectedKind {
            line: 1,
            col: 1,
            kind: "cache"
        })
    ));
}

#[test]
fn the_map_fingerprint_covers_every_part_of_the_map() {
    let base = mini().hash();
    assert_eq!(base, mini().hash(), "the same map, the same fingerprint");
    let parse = |text: &str, limits: &SurfaceLimits| {
        parse_surface(text, None, limits)
            .expect("a variant parses")
            .hash()
    };
    let mut seen = vec![base];
    let mut check = |name: &str, h: u64| {
        assert!(
            !seen.contains(&h),
            "{name} left the fingerprint where it was"
        );
        seen.push(h);
    };
    // A wall, a vent moved, a sky tile, the stairs, the furnace and a swapped job.
    check("a wall", parse(&mini_with(5, 5, '#'), &MINI_LIMITS));
    let moved_vent = with_char(&mini_with(8, 6, '.'), 7, 6, 'V');
    check("a vent moved", parse(&moved_vent, &MINI_LIMITS));
    check("a sky tile", parse(&mini_with(5, 2, ','), &MINI_LIMITS));
    let stairs = with_char(&mini_with(7, 5, '.'), 8, 5, '>');
    check("the stairs moved", parse(&stairs, &MINI_LIMITS));
    let furnace = with_char(&mini_with(4, 3, '.'), 5, 3, 'O');
    check("the furnace moved", parse(&furnace, &MINI_LIMITS));
    // Two sites trade jobs: the places, the counts and the ids stay the same.
    let swapped = with_char(&mini_with(3, 2, 'S'), 6, 2, 'W');
    check("a swapped job", parse(&swapped, &MINI_LIMITS));
    // The ids matter, too.
    let with_ids = parse_surface(
        MINI,
        Some("site 5 surface 3 2\nsite 9 surface 6 2\nsite 2 surface 3 4\nsite 7 surface 6 4\n"),
        &MINI_LIMITS,
    )
    .expect("ids")
    .hash();
    check("other ids", with_ids);
}

#[test]
fn vents_are_held_at_ambient() {
    let ambient: Temp = -320;
    let s = mini();
    let mut sim = s.to_sim(ambient).expect("a sim");
    // The furnace is the settlement's to set, not the map's.
    assert_eq!(sim.temp(s.furnace), ambient);
    sim.set_source(s.furnace, Some(640)).expect("furnace");
    for _ in 0..1000 {
        sim.step();
    }
    for &v in &s.vents {
        assert_eq!(sim.temp(v), ambient, "a vent reads the ambient");
    }
    // Heat spread from the furnace; a wall is solid and the furnace tile is not.
    assert!(sim.temp(at(4, 2)) > ambient);
    assert!(sim.is_solid(at(0, 0)));
    assert!(!sim.is_solid(s.furnace));
}

#[test]
fn never_panics_on_junk() {
    // A small deterministic stream of bytes, no clock and no rand.
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as u32
    };
    let alphabet: Vec<char> = "#.OWSTNV,>\n x@é\u{0}".chars().collect();
    for _ in 0..300 {
        let len = (next() % 200) as usize;
        let text: String = (0..len)
            .map(|_| alphabet[(next() as usize) % alphabet.len()])
            .collect();
        let _ = parse_surface(&text, None, &STANDARD);
        let _ = parse_surface(&text, Some(&text), &MINI_LIMITS);
    }
    // Ragged, empty and huge.
    assert!(parse_surface("###\n##\n", None, &STANDARD).is_err());
    assert!(parse_surface("", Some("junk"), &STANDARD).is_err());
    assert!(parse_surface(&"#".repeat(100_000), None, &STANDARD).is_err());
}
