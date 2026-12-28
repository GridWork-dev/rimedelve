//! Counts how many cells of the flat view change although what they show stands still. The limit is
//! zero: a wall that does not move must not flicker.
//!
//! Everything here runs on the CPU cell buffer, so it needs no GPU. Each move prints one
//! `GLYPH-CHANGE` line with its counts; `cargo test -- --nocapture` shows them.
//!
//! Two kinds of move are measured:
//!
//! - View moves (a pan in each of the eight directions, at tile sizes 1 and 2, and a zoom): the
//!   game state is the same, so the whole cell, glyph and both colours, must come out unchanged
//!   where the two frames overlap.
//! - State moves (a party step in each direction, a long walk, thermal sight switched on and off,
//!   the torch burning out): the light and the remembered layer change a cell's colour as they
//!   should, so these compare the glyph only. A cell that showed a glyph and is not the party must
//!   show the same glyph afterwards. A cell newly seen (`revealed`) is not a change; a shown cell
//!   that goes blank (`hidden`) is.
//!
//! One exception: when the torch burns out, heavy ice drawn `~` on lit floor becomes the floor `.`
//! in the remembered layer, which ignores ice (by design; a test in `world_view` checks it). The
//! scenery did not flicker there, the state of the world changed. These flips are counted apart as
//! `ice swaps`, only between `~` and `.`, and never against the limit.
//!
//! Not covered: things that move or change by themselves (enemies, doors, water). The two levels
//! used here have no enemies, and a door there is plain floor.

// clippy.toml's allow-expect-in-tests covers `#[test]` functions, not the helpers of an
// integration test, and a failed setup here should stop the run with its reason.
#![allow(clippy::expect_used)]

use rimedelve_game::{
    Game, Pos, SCAFFOLD_LEVEL, SCROLL_TEST_LEVEL, parse_level, parse_script, replay,
};
use rimedelve_render::{
    BLANK_GLYPH, CELL_SIZES, Camera, Cell, CellBuffer, DEFAULT_TARGET, PANEL_ROWS, View,
    compose_world_view, view_for, viewport_cells,
    world_view::{HEAVY_ICE, PANEL_BG},
};

/// The rows of a `rows`-high frame that show the world: all but the last [`PANEL_ROWS`], which
/// are the panel.
fn world_rows(rows: u16) -> u16 {
    rows.saturating_sub(PANEL_ROWS)
}

const ICE_GLYPH: u16 = b'~' as u16;
const FLOOR_GLYPH: u16 = b'.' as u16;

/// The eight pan directions as `(name, dx, dy)`; the camera moves by `(dx, dy)` cells.
const DIRECTIONS: [(&str, i32, i32); 8] = [
    ("north", 0, -1),
    ("north-east", 1, -1),
    ("east", 1, 0),
    ("south-east", 1, 1),
    ("south", 0, 1),
    ("south-west", -1, 1),
    ("west", -1, 0),
    ("north-west", -1, -1),
];

/// The script letter for each step direction, in the order of [`DIRECTIONS`].
const STEP_KEYS: [char; 8] = ['w', 'e', 'd', 'c', 's', 'z', 'a', 'q'];

fn game_on(level: &str, script: &str) -> Game {
    let level = parse_level(level).expect("level parses");
    replay(level, &parse_script(script)).expect("replay").0
}

fn scaffold(script: &str) -> Game {
    game_on(SCAFFOLD_LEVEL, script)
}

fn scroll(script: &str) -> Game {
    game_on(SCROLL_TEST_LEVEL, script)
}

/// How two buffers of the same size differ over a set of cells.
#[derive(Debug, Default, PartialEq, Eq)]
struct Change {
    /// Cells compared.
    total: usize,
    /// Cells that differ in any way (glyph or colour).
    cell: usize,
    /// Cells whose glyph differs.
    glyph: usize,
}

/// Counts how `a` and `b` differ at the cells for which `keep(index)` is true.
fn count_changes(a: &CellBuffer, b: &CellBuffer, keep: impl Fn(usize) -> bool) -> Change {
    assert_eq!((a.cols, a.rows), (b.cols, b.rows), "buffers of one size");
    let mut change = Change::default();
    for (i, (x, y)) in a.cells.iter().zip(&b.cells).enumerate() {
        if !keep(i) {
            continue;
        }
        change.total += 1;
        change.cell += usize::from(x != y);
        change.glyph += usize::from(x.glyph != y.glyph);
    }
    change
}

fn compose(game: &Game, cols: u16, rows: u16, tile: u16, camera: Camera) -> CellBuffer {
    compose_world_view(
        game,
        &View {
            cols,
            rows,
            camera,
            tile_cells: (tile, tile),
        },
    )
}

/// The camera that follows the party, at `tile` cells per tile, in a `cols x rows` frame.
fn follow_camera(game: &Game, cols: u16, rows: u16, tile: u16) -> Camera {
    let dims = game.level().dims;
    let (party, _) = game.party();
    let tile = i32::from(tile);
    Camera::follow(
        (i32::from(dims.w) * tile, i32::from(dims.h) * tile),
        (
            i32::from(party.x) * tile + tile / 2,
            i32::from(party.y) * tile + tile / 2,
        ),
        (cols, world_rows(rows)),
    )
}

/// Pans the camera by `(dx, dy)` and counts the overlap's cells that are not identical.
/// The panel rows are left out: they are not scenery.
fn pan_change(game: &Game, tile: u16, base: Camera, dx: i32, dy: i32) -> Change {
    const COLS: u16 = 80;
    const ROWS: u16 = 30;
    let a = compose(game, COLS, ROWS, tile, base);
    let b = compose(
        game,
        COLS,
        ROWS,
        tile,
        Camera {
            x: base.x + dx,
            y: base.y + dy,
        },
    );
    let mut change = Change::default();
    let world = i32::from(world_rows(ROWS));
    for row in 0..world {
        for col in 0..i32::from(COLS) {
            let (bc, br) = (col - dx, row - dy);
            if !(0..i32::from(COLS)).contains(&bc) || !(0..world).contains(&br) {
                continue;
            }
            let ia = usize::try_from(row * i32::from(COLS) + col).expect("small");
            let ib = usize::try_from(br * i32::from(COLS) + bc).expect("small");
            change.total += 1;
            change.cell += usize::from(a.cells[ia] != b.cells[ib]);
            change.glyph += usize::from(a.cells[ia].glyph != b.cells[ib].glyph);
        }
    }
    change
}

#[test]
fn the_panel_is_panel_rows_tall() {
    // The measurements leave the panel out by `PANEL_ROWS`. This checks that number against what
    // the world view really draws: the last PANEL_ROWS rows are on the panel colour, the rows
    // above are not, and the camera follows in the rows that remain.
    let game = scroll("ddddd");
    for rows in [PANEL_ROWS + 1, 12, 30] {
        let (buf, view) = client_frame(&game, 80, rows);
        let first_panel = usize::from(rows - PANEL_ROWS);
        for (i, cell) in buf.cells.iter().enumerate() {
            let on_panel = cell.bg == PANEL_BG;
            assert_eq!(
                on_panel,
                i / usize::from(buf.cols) >= first_panel,
                "rows {rows}: cell {i} is {} the panel colour",
                if on_panel { "on" } else { "off" }
            );
        }
        assert_eq!(
            view.camera,
            follow_camera(&game, 80, rows, 1),
            "rows {rows}: the camera follows in the world rows"
        );
    }
}

#[test]
fn the_counter_sees_a_changed_cell() {
    // The measurement must not pass by being blind: a changed glyph, a changed colour and an
    // untouched cell are each counted as they should be.
    let mut a = CellBuffer::new(3, 1);
    a.put(0, 0, Cell::ascii(b'#', [1, 2, 3], [0, 0, 0]));
    a.put(1, 0, Cell::ascii(b'.', [1, 2, 3], [0, 0, 0]));
    a.put(2, 0, Cell::ascii(b'~', [1, 2, 3], [0, 0, 0]));
    let mut b = a.clone();
    b.put(0, 0, Cell::ascii(b'+', [1, 2, 3], [0, 0, 0]));
    b.put(1, 0, Cell::ascii(b'.', [9, 9, 9], [0, 0, 0]));
    assert_eq!(
        count_changes(&a, &b, |_| true),
        Change {
            total: 3,
            cell: 2,
            glyph: 1
        }
    );
    assert_eq!(
        count_changes(&a, &b, |i| i == 2),
        Change {
            total: 1,
            cell: 0,
            glyph: 0
        }
    );
}

#[test]
fn panning_in_every_direction_changes_no_static_cell() {
    let scenes = [
        ("scaffold", scaffold("")),
        ("scaffold wwdwt", scaffold("wwdwt")),
        ("scroll-test walk", scroll(&"d".repeat(40))),
    ];
    let mut worst = 0;
    let mut compared = 0;
    for (scene, game) in &scenes {
        for tile in [1_u16, 2] {
            let base = follow_camera(game, 80, 30, tile);
            for (name, dx, dy) in DIRECTIONS {
                for distance in [1_i32, 3] {
                    let change = pan_change(game, tile, base, dx * distance, dy * distance);
                    println!(
                        "GLYPH-CHANGE pan {name} {distance}: {} of {} static cells changed ({scene}, tile {tile})",
                        change.cell, change.total
                    );
                    worst = worst.max(change.cell);
                    compared += change.total;
                }
            }
        }
    }
    assert!(compared > 10_000, "compared {compared} cells");
    assert_eq!(worst, 0, "a pan changed {worst} static cells");
}

/// The frame of `game` on a `cols x rows` grid, the panel rows included, and the view it was drawn
/// from: one cell per tile, the camera on the party.
fn client_frame(game: &Game, cols: u16, rows: u16) -> (CellBuffer, View) {
    let view = view_for(game, cols, rows);
    (compose_world_view(game, &view), view)
}

/// The cell that shows tile `pos`, or `None` when the tile is off the screen or under the
/// panel. One cell per tile.
fn cell_of_tile(buf: &CellBuffer, view: &View, pos: Pos) -> Option<Cell> {
    let col = i32::from(pos.x) - view.camera.x;
    let row = i32::from(pos.y) - view.camera.y;
    if !(0..i32::from(buf.cols)).contains(&col)
        || !(0..i32::from(world_rows(buf.rows))).contains(&row)
    {
        return None;
    }
    let index = usize::try_from(row).ok()? * usize::from(buf.cols) + usize::try_from(col).ok()?;
    buf.cells.get(index).copied()
}

/// What a state move did to the tiles both frames show.
#[derive(Debug, Default, PartialEq, Eq)]
struct TileChange {
    /// Tiles on screen in both frames that showed a glyph before and are not the party's
    /// tile in either frame: the static glyphs.
    static_glyphs: usize,
    /// Of the static glyphs, the ones that changed, ice swaps aside. This is the number the
    /// budget bounds.
    glyph_changed: usize,
    /// Tiles of heavy ice that went from `~` (lit) to the floor `.` (only remembered) or back.
    /// Counted apart so the budget stays at zero for everything else.
    ice_swaps: usize,
    /// Of the static glyphs, the ones that went blank.
    hidden: usize,
    /// Of the static glyphs, the ones whose colour changed (the light moved). Printed, not checked.
    recoloured: usize,
    /// Tiles blank before that show a glyph now (newly seen, or thermal sight). Not a change.
    revealed: usize,
}

fn tile_change(before: &Game, after: &Game, cols: u16, rows: u16, ice_exempt: bool) -> TileChange {
    let (fa, va) = client_frame(before, cols, rows);
    let (fb, vb) = client_frame(after, cols, rows);
    let (party_a, _) = before.party();
    let (party_b, _) = after.party();
    let dims = before.level().dims;
    let mut out = TileChange::default();
    for y in 0..dims.h {
        for x in 0..dims.w {
            let pos = Pos { x, y, z: party_a.z };
            let (Some(a), Some(b)) = (cell_of_tile(&fa, &va, pos), cell_of_tile(&fb, &vb, pos))
            else {
                continue;
            };
            if pos == party_a || pos == party_b {
                continue;
            }
            if a.glyph == BLANK_GLYPH {
                out.revealed += usize::from(b.glyph != BLANK_GLYPH);
                continue;
            }
            out.static_glyphs += 1;
            // Only for a move that may flip ice (the caller says so), only between `~` and `.`,
            // and only on a tile that is heavy ice in the game state.
            let ice_swap = ice_exempt
                && matches!(
                    (a.glyph, b.glyph),
                    (ICE_GLYPH, FLOOR_GLYPH) | (FLOOR_GLYPH, ICE_GLYPH)
                )
                && (before.sim().ice(pos) > HEAVY_ICE || after.sim().ice(pos) > HEAVY_ICE);
            out.ice_swaps += usize::from(ice_swap);
            out.glyph_changed += usize::from(a.glyph != b.glyph && !ice_swap);
            out.hidden += usize::from(b.glyph == BLANK_GLYPH);
            out.recoloured += usize::from((a.fg, a.bg) != (b.fg, b.bg));
        }
    }
    out
}

fn report_and_check(name: &str, change: &TileChange, ice_allowed: bool) {
    if !ice_allowed {
        assert_eq!(
            change.ice_swaps, 0,
            "{name}: ice flipped on a move that may not flip it: {change:?}"
        );
    }
    println!(
        "GLYPH-CHANGE {name}: {} of {} static glyphs changed ({} revealed, {} hidden, {} recoloured, {} ice swaps)",
        change.glyph_changed,
        change.static_glyphs,
        change.revealed,
        change.hidden,
        change.recoloured,
        change.ice_swaps
    );
    assert_eq!(
        change.glyph_changed, 0,
        "{name}: static glyphs changed: {change:?}"
    );
}

#[test]
fn a_party_step_in_every_direction_keeps_the_static_glyphs() {
    // Start in the open room of the scroll-test level, away from every wall and the ice.
    let prefix = "ddddd";
    let before = scroll(prefix);
    for ((name, _, _), key) in DIRECTIONS.iter().zip(STEP_KEYS) {
        let after = scroll(&format!("{prefix}{key}"));
        assert_ne!(
            before.party().0,
            after.party().0,
            "the step {name} did not move the party; the line below would measure nothing"
        );
        let change = tile_change(&before, &after, 80, 30, false);
        assert!(change.static_glyphs > 100, "{name}: {change:?}");
        report_and_check(&format!("step {name}"), &change, false);
    }
}

#[test]
fn walking_far_keeps_the_remembered_layer_in_place() {
    // Every step of a long walk, so the remembered layer is as big as it gets. A remembered
    // cell must keep its glyph at every step, not only at the first.
    let script = "d".repeat(30);
    let mut total_static = 0;
    let mut revealed = 0;
    for n in 0..script.len() {
        let before = scroll(&script[..n]);
        let after = scroll(&script[..=n]);
        let change = tile_change(&before, &after, 80, 30, false);
        assert_eq!(change.glyph_changed, 0, "step {n}: {change:?}");
        assert_eq!(change.ice_swaps, 0, "step {n}: {change:?}");
        total_static += change.static_glyphs;
        revealed += change.revealed;
    }
    println!(
        "GLYPH-CHANGE walk east 30 steps: 0 of {total_static} static glyphs changed ({revealed} revealed)"
    );
    assert!(total_static > 1000, "measured {total_static} glyphs");
    assert!(revealed > 0, "the walk revealed nothing");
}

#[test]
fn the_thermal_swap_keeps_the_static_glyphs() {
    let before = scroll("ddddd");
    let on = scroll("dddddt");
    let off = scroll("dddddtt");
    let to_on = tile_change(&before, &on, 80, 30, false);
    assert!(to_on.static_glyphs > 100, "{to_on:?}");
    report_and_check("thermal on", &to_on, false);
    // Back to the frame before thermal: nothing that showed then may differ now.
    let round_trip = tile_change(&before, &off, 80, 30, false);
    report_and_check("thermal round trip", &round_trip, false);
    // What thermal sight shows is not remembered, so it leaves again when the sight goes off:
    // exactly the cells it revealed, no more.
    let to_off = tile_change(&on, &off, 80, 30, false);
    println!(
        "GLYPH-CHANGE thermal off: {} thermal-only cells left again ({} were revealed)",
        to_off.hidden, to_on.revealed
    );
    assert_eq!(
        to_off.hidden, to_on.revealed,
        "turning thermal off hid something thermal had not revealed"
    );
}

#[test]
fn the_torch_burning_out_keeps_the_static_glyphs() {
    // The torch goes out: the light colour fades to the remembered layer, the glyphs stay.
    let mut lit = "d".repeat(30);
    let mut nearly_out = lit.clone();
    nearly_out.push_str(&".".repeat(89));
    lit.push_str(&".".repeat(90));
    let before = scroll(&nearly_out);
    let after = scroll(&lit);
    assert_eq!(after.torch(), 0, "the torch is out");
    assert!(before.torch() > 0, "the torch was still burning");
    // The one move that may flip heavy ice between `~` and `.`.
    let change = tile_change(&before, &after, 80, 30, true);
    assert!(change.static_glyphs > 100, "{change:?}");
    report_and_check("torch out", &change, true);
}

#[test]
fn zooming_keeps_the_static_glyphs() {
    // Zoom changes how many cells fit, not what a tile looks like. Compare every pair of
    // neighbouring zoom steps, in and out, on the tiles both frames show.
    let game = scroll("ddddd");
    for pair in CELL_SIZES.windows(2) {
        let (small, large) = (pair[0], pair[1]);
        let (cols_s, rows_s) = viewport_cells(DEFAULT_TARGET, small);
        let (cols_l, rows_l) = viewport_cells(DEFAULT_TARGET, large);
        let (fs, vs) = client_frame(&game, cols_s, rows_s);
        let (fl, vl) = client_frame(&game, cols_l, rows_l);
        let (party, _) = game.party();
        let dims = game.level().dims;
        let mut compared = 0;
        let mut changed = 0;
        for y in 0..dims.h {
            for x in 0..dims.w {
                let pos = Pos { x, y, z: party.z };
                let (Some(a), Some(b)) = (cell_of_tile(&fs, &vs, pos), cell_of_tile(&fl, &vl, pos))
                else {
                    continue;
                };
                if pos == party {
                    continue;
                }
                compared += 1;
                changed += usize::from(a != b);
            }
        }
        for (name, from, to) in [("in", small, large), ("out", large, small)] {
            println!(
                "GLYPH-CHANGE zoom {name} {}x{} to {}x{}: {changed} of {compared} static cells changed",
                from.w, from.h, to.w, to.h
            );
        }
        assert!(compared > 100, "compared {compared} tiles");
        assert_eq!(
            changed, 0,
            "zoom {small:?} to {large:?} changed {changed} of {compared} cells"
        );
    }
}
