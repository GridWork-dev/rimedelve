//! The world view: the level drawn as one glyph per material, the enemies the
//! party can see, three panel rows, and a camera that scrolls over a world
//! larger than the screen.
//!
//! The glyph of a cell is fixed by what it is (wall, floor, exit, door, water) and never by how
//! bright it is; colour carries the light. Heavy ice on a floor shows only while the tile is lit.
//! Cells that were lit once and are dark now draw dim: the remembered layer, which never shows
//! enemies. An enemy is drawn only on a lit tile or where thermal sight has a contact; thermal
//! sight draws no structure. Integers only, so native and wasm agree.

use crate::cells::{BLANK_GLYPH, Cell, CellBuffer, palette};
use crate::panel::panel_lines_fit;
use crate::view::{Camera, View};
use rimedelve_game::{
    Compass, Contact, DoorState, EnemyView, Game, Outcome, Pos, Terrain, WaterState,
};

/// Ice above this amount draws as `~` on a lit floor.
pub const HEAVY_ICE: u8 = 128;
/// The panel is this many rows at the bottom of the grid.
pub const PANEL_ROWS: u16 = 3;
/// The ink of a lit enemy by kind index modulo 3: hot, ember, ice.
pub const ENEMY_INK: [[u8; 3]; 3] = [palette::HOT, palette::EMBER, palette::ICE];

/// Brightness of each light level 0 to 6, out of 255.
pub const LIGHT_SCALE: [u16; 7] = [0, 72, 104, 138, 172, 212, 255];
/// The panel row's background.
pub const PANEL_BG: [u8; 3] = [0x14, 0x1c, 0x25];
/// The ink of the remembered layer: `palette::DIM` at 45%, `#212930`, luma 39.
/// It must stay darker than every lit colour, so torchlight never reads dimmer than memory. The
/// dimmest lit colours are ember at light 1 (a sealed door), luma 47, and ink (floor and wall),
/// luma 49. A test checks floor, wall, exit and ice at every light level.
pub const REMEMBERED: [u8; 3] = [0x21, 0x29, 0x30];

/// `base` as seen at `light`: each channel times `LIGHT_SCALE[min(light, 6)]`
/// over 255. Light above 6 reads as 6.
pub fn lit(base: [u8; 3], light: u8) -> [u8; 3] {
    let scale = u32::from(LIGHT_SCALE[usize::from(light).min(LIGHT_SCALE.len() - 1)]);
    base.map(|channel| u8::try_from(u32::from(channel) * scale / 255).unwrap_or(u8::MAX))
}

/// `^ > v <` for the four cardinals and `/` or `\` for the diagonals: ASCII has no arrow for them,
/// so each stroke stands for two opposite facings.
fn party_glyph(facing: Compass) -> u8 {
    match facing {
        Compass::N => b'^',
        Compass::E => b'>',
        Compass::S => b'v',
        Compass::W => b'<',
        Compass::NE | Compass::SW => b'/',
        Compass::SE | Compass::NW => b'\\',
    }
}

/// The glyph of what a tile is made of, ignoring light and ice. The ruin's terrain has a glyph per
/// state: a sealed door `+`, an open or melted door `'`, liquid water `:` (not `~`, which is heavy
/// ice on a floor), ice over water `=` and a closed ice block `I`.
fn static_glyph(game: &Game, pos: Pos) -> u8 {
    // What the party last saw there, never the live state: a door that sealed in the dark still
    // draws open until it is lit again (hidden information).
    match game.remembered_terrain(pos) {
        Terrain::Door(DoorState::Sealed) => b'+',
        Terrain::Door(DoorState::Open | DoorState::Melted) => b'\'',
        Terrain::Water(WaterState::Liquid) => b':',
        Terrain::Water(WaterState::Ice) => b'=',
        Terrain::IceBlock { thawed: false } => b'I',
        Terrain::IceBlock { thawed: true } | Terrain::Plain => {
            if game.sim().is_solid(pos) {
                b'#'
            } else if pos == game.level().exit {
                b'E'
            } else {
                b'.'
            }
        }
    }
}

/// The glyph and base colour of a lit tile: heavy ice shows on lit floor only.
fn lit_material(game: &Game, pos: Pos) -> (u8, [u8; 3]) {
    let glyph = static_glyph(game, pos);
    match glyph {
        b'E' => (glyph, palette::HOT),
        b'+' => (glyph, palette::EMBER),
        b':' | b'=' | b'I' => (glyph, palette::ICE),
        b'.' if game.sim().ice(pos) > HEAVY_ICE => (b'~', palette::ICE),
        _ => (glyph, palette::INK),
    }
}

/// The cell for terrain tile `pos`: lit material, the remembered layer, or
/// nothing.
fn tile_cell(game: &Game, pos: Pos) -> Cell {
    let light = game.sim().light(pos);
    if light > 0 {
        let (glyph, base) = lit_material(game, pos);
        return Cell::ascii(glyph, lit(base, light), palette::BACKGROUND);
    }
    if game.seen(pos) {
        return Cell::ascii(static_glyph(game, pos), REMEMBERED, palette::BACKGROUND);
    }
    Cell::BLANK
}

/// The view of `game` on a `cols x rows` grid: one cell per tile, the last
/// [`PANEL_ROWS`] rows the panel, the camera following the party over the
/// world rows above it.
pub fn view_for(game: &Game, cols: u16, rows: u16) -> View {
    view_with_panel(game, cols, rows, PANEL_ROWS)
}

/// The view of `game` on a `cols x rows` grid in which every row is world (the HUD is the UI
/// layer's, on a grid of its own). The camera follows the party over all `rows`.
pub fn world_view_for(game: &Game, cols: u16, rows: u16) -> View {
    view_with_panel(game, cols, rows, 0)
}

fn view_with_panel(game: &Game, cols: u16, rows: u16, panel_rows: u16) -> View {
    let tile_cells = (1_u16, 1_u16);
    let dims = game.level().dims;
    let (party, _) = game.party();
    let clamp =
        |value: i64| i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX });
    let axis = |tiles: u16, party: u16, per_tile: u16| {
        let per_tile = i64::from(per_tile.max(1));
        (
            clamp(i64::from(tiles) * per_tile),
            clamp(i64::from(party) * per_tile + per_tile / 2),
        )
    };
    let (world_x, focus_x) = axis(dims.w, party.x, tile_cells.0);
    let (world_y, focus_y) = axis(dims.h, party.y, tile_cells.1);
    View {
        cols,
        rows,
        camera: Camera::follow(
            (world_x, world_y),
            (focus_x, focus_y),
            (cols, rows.saturating_sub(panel_rows)),
        ),
        tile_cells,
    }
}

/// The glyph of `enemy`: lowercase as the rules file spells it, a capital when it hunts and
/// `awareness` is on, which it is while the party's Scout stands.
fn enemy_glyph(game: &Game, enemy: &EnemyView, awareness: bool) -> u8 {
    let glyph = game
        .rules()
        .enemies
        .get(usize::from(enemy.kind))
        .and_then(|k| u8::try_from(u32::from(k.glyph)).ok())
        .unwrap_or(b'?');
    if enemy.hunting && awareness {
        glyph.to_ascii_uppercase()
    } else {
        glyph
    }
}

/// The cell of the enemy on `pos`, if the party can see it: its tile is lit
/// or thermal sight has a contact on it. A contact draws in ember by its
/// signal, a lit enemy in its kind's ink by the light.
fn enemy_cell(
    game: &Game,
    enemies: &[EnemyView],
    contacts: &[Contact],
    awareness: bool,
    pos: Pos,
) -> Option<Cell> {
    let enemy = enemies.iter().find(|e| e.pos == pos)?;
    let glyph = enemy_glyph(game, enemy, awareness);
    if let Some(contact) = contacts.iter().find(|c| c.id == enemy.id) {
        return Some(Cell::ascii(
            glyph,
            lit(palette::EMBER, contact.signal),
            palette::BACKGROUND,
        ));
    }
    let light = game.sim().light(pos);
    if light == 0 {
        return None;
    }
    let ink = ENEMY_INK[usize::from(enemy.kind) % ENEMY_INK.len()];
    Some(Cell::ascii(glyph, lit(ink, light), palette::BACKGROUND))
}

/// Draws `game` into a fresh `view.cols x view.rows` buffer. The last
/// [`PANEL_ROWS`] rows are the panel (a grid shorter than that shows the panel
/// from its first row); the rows above show the world from `view.camera`,
/// each tile a block of `view.tile_cells` cells.
pub fn compose_world_view(game: &Game, view: &View) -> CellBuffer {
    let mut buf = compose_rows(game, view, view.rows.saturating_sub(PANEL_ROWS));
    let panel_row = view.rows.saturating_sub(PANEL_ROWS);
    if view.cols == 0 || view.rows == 0 {
        return buf;
    }
    for (offset, text) in panel_lines_fit(game, usize::from(view.cols))
        .iter()
        .enumerate()
    {
        let Some(row) = u16::try_from(offset)
            .ok()
            .and_then(|o| panel_row.checked_add(o))
            .filter(|r| *r < view.rows)
        else {
            break;
        };
        for col in 0..view.cols {
            buf.put(
                col,
                row,
                Cell {
                    glyph: BLANK_GLYPH,
                    fg: palette::INK,
                    bg: PANEL_BG,
                },
            );
        }
        buf.put_str(0, row, text, palette::INK);
    }
    buf
}

/// Draws `game` into a fresh `view.cols x view.rows` buffer with every row the world, from
/// `view.camera` (the HUD is the UI layer's, so the world frame has no panel rows).
pub fn compose_world(game: &Game, view: &View) -> CellBuffer {
    compose_rows(game, view, view.rows)
}

/// The world rows `0..world_rows` of a `view.cols x view.rows` buffer; the rest stay blank.
fn compose_rows(game: &Game, view: &View, world_rows: u16) -> CellBuffer {
    let mut buf = CellBuffer::new(view.cols, view.rows);
    if view.cols == 0 || view.rows == 0 {
        return buf;
    }
    let panel_row = world_rows;
    let dims = game.level().dims;
    let block_w = i64::from(view.tile_cells.0.max(1));
    let block_h = i64::from(view.tile_cells.1.max(1));
    let (party, facing) = game.party();
    let frozen = game.outcome() == Outcome::Frozen;
    let awareness = game.profile().awareness;
    let enemies = game.enemies();
    let contacts = game.contacts();
    for row in 0..panel_row {
        for col in 0..view.cols {
            let world_x = i64::from(view.camera.x) + i64::from(col);
            let world_y = i64::from(view.camera.y) + i64::from(row);
            let (Ok(x), Ok(y)) = (
                u16::try_from(world_x.div_euclid(block_w)),
                u16::try_from(world_y.div_euclid(block_h)),
            ) else {
                continue;
            };
            let pos = Pos { x, y, z: party.z };
            if !dims.contains(pos) {
                continue;
            }
            // A figure stands in the middle of its tile's block of cells.
            let at_centre = world_x.rem_euclid(block_w) == block_w / 2
                && world_y.rem_euclid(block_h) == block_h / 2;
            let figure = if !at_centre {
                None
            } else if pos == party {
                Some(if frozen {
                    Cell::ascii(b'%', palette::ICE, palette::BACKGROUND)
                } else {
                    Cell::ascii(party_glyph(facing), palette::EMBER, palette::BACKGROUND)
                })
            } else {
                // A frozen party is a marker on the map, drawn where its tile is seen, lit or
                // remembered: an unseen tile shows nothing, so a marker never reveals the dark
                // (hidden information). It never hides the party or an enemy standing on its tile.
                enemy_cell(game, &enemies, contacts, awareness, pos).or_else(|| {
                    game.marker_at(pos)
                        .filter(|_| game.seen(pos))
                        .map(|_| Cell::ascii(b'%', palette::ICE, palette::BACKGROUND))
                })
            };
            buf.put(col, row, figure.unwrap_or_else(|| tile_cell(game, pos)));
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::{BLANK_GLYPH, Cell, luma, palette};
    use crate::view::{Camera, View};
    use rimedelve_game::{
        Command, Compass, GREY_BOX_LEVEL, Game, Outcome, PROVING_LEVEL, PartyKind, Pos, Rules,
        SCAFFOLD_LEVEL, SCROLL_TEST_LEVEL, STANDARD_RULES, parse_level, parse_script, replay,
    };

    const CORRIDOR: &str = "############\n#@........E#\n############\n";
    const ROOM: &str = "#####\n#..E#\n#.@.#\n#...#\n#####\n";

    fn game_after(script: &str) -> Game {
        let level = parse_level(SCAFFOLD_LEVEL).expect("scaffold parses");
        replay(level, &parse_script(script)).expect("replay").0
    }

    fn scroll_game(script: &str) -> Game {
        let level = parse_level(SCROLL_TEST_LEVEL).expect("scroll-test parses");
        replay(level, &parse_script(script)).expect("replay").0
    }

    fn tiny(text: &str) -> Game {
        Game::new(parse_level(text).expect("parses")).expect("game")
    }

    /// The `proving` level after `script`.
    fn proving_after(script: &str) -> Game {
        let level = parse_level(PROVING_LEVEL).expect("proving parses");
        replay(level, &parse_script(script)).expect("replay").0
    }

    /// The standard rules text with the first `from` replaced by `to`.
    fn rules_with(from: &str, to: &str) -> Rules {
        assert!(STANDARD_RULES.contains(from), "no `{from}` in the rules");
        Rules::parse(&STANDARD_RULES.replacen(from, to, 1)).expect("rules parse")
    }

    /// A game on `text` with the standard rules edited once.
    fn game_with(text: &str, from: &str, to: &str) -> Game {
        Game::with_rules(parse_level(text).expect("parses"), rules_with(from, to)).expect("game")
    }

    /// The `proving` party frozen by the Shade: `s` then 15 waits.
    fn frozen_proving() -> Game {
        proving_after(&format!("s{}", ".".repeat(15)))
    }

    /// The frame and its view, with one cell per tile.
    fn frame(game: &Game, cols: u16, rows: u16) -> (CellBuffer, View) {
        let view = view_for(game, cols, rows);
        (compose_world_view(game, &view), view)
    }

    /// The cell that shows tile `(x, y)`, with one cell per tile.
    fn at(buf: &CellBuffer, view: &View, x: u16, y: u16) -> Cell {
        let col = u16::try_from(i32::from(x) - view.camera.x).expect("on screen");
        let row = u16::try_from(i32::from(y) - view.camera.y).expect("on screen");
        buf.cells[usize::from(row) * usize::from(buf.cols) + usize::from(col)]
    }

    /// Panel row `n` (1 to 3) as text, without trailing spaces: the panel is
    /// the last `PANEL_ROWS` rows.
    fn panel_row(buf: &CellBuffer, n: u16) -> String {
        let row = usize::from(buf.rows - PANEL_ROWS + n - 1);
        buf.to_text()
            .lines()
            .nth(row)
            .expect("has rows")
            .trim_end()
            .to_string()
    }

    fn status_line(buf: &CellBuffer) -> String {
        panel_row(buf, 1)
    }

    /// The world rows of a frame (everything above the panel) as text.
    fn world_text(buf: &CellBuffer) -> String {
        buf.to_text()
            .lines()
            .take(usize::from(buf.rows - PANEL_ROWS))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The brightness a viewer sees in a cell: its ink if it shows a glyph, else its background.
    fn shown_luma(cell: &Cell) -> u8 {
        luma(if cell.glyph == BLANK_GLYPH {
            cell.bg
        } else {
            cell.fg
        })
    }

    #[test]
    fn unlit_floor_is_blank_in_normal_mode() {
        let game = game_after("");
        let (buf, view) = frame(&game, 80, 30);
        // Corridor floor, twelve steps from the party, never lit.
        let far = at(&buf, &view, 12, 6);
        assert_eq!(far, Cell::BLANK);
        // Floor in the exit room, also far away.
        assert_eq!(at(&buf, &view, 18, 2), Cell::BLANK);
        // A floor cell next to the party is lit.
        assert_ne!(at(&buf, &view, 4, 3).glyph, BLANK_GLYPH);
    }

    #[test]
    fn glyphs_are_fixed_per_material_whatever_the_light() {
        let game = game_after("");
        let (buf, view) = frame(&game, 80, 30);
        // Party at (3, 3): the floor one to four tiles east is lit at 5, 4, 3 and 2.
        for dx in 1..=4 {
            assert_eq!(at(&buf, &view, 3 + dx, 3).glyph, u16::from(b'.'), "dx {dx}");
        }
        // (8, 3) is the wall five tiles east.
        assert_eq!(at(&buf, &view, 8, 3).glyph, u16::from(b'#'));
        assert_eq!(at(&buf, &view, 3, 0).glyph, u16::from(b'#'), "top wall");
    }

    #[test]
    fn colour_carries_the_light() {
        let game = game_after("");
        let (buf, view) = frame(&game, 80, 30);
        let ink = |dx: u16| at(&buf, &view, 3 + dx, 3).fg;
        assert_eq!(ink(1), lit(palette::INK, 5));
        assert_eq!(ink(2), lit(palette::INK, 4));
        assert_eq!(ink(3), lit(palette::INK, 3));
        assert_eq!(ink(4), lit(palette::INK, 2));
        let lumas: Vec<u8> = (1..=4).map(|dx| luma(ink(dx))).collect();
        assert!(
            lumas.windows(2).all(|pair| pair[0] > pair[1]),
            "ink luma strictly decreases with distance: {lumas:?}"
        );
        let wall = at(&buf, &view, 8, 3);
        assert_eq!(
            (wall.glyph, wall.fg),
            (u16::from(b'#'), lit(palette::INK, 1))
        );
        assert_eq!(wall.bg, palette::BACKGROUND);
    }

    #[test]
    fn lit_scales_each_channel_by_the_light_table() {
        assert_eq!(lit([255, 255, 255], 0), [0, 0, 0]);
        assert_eq!(lit([255, 255, 255], 6), [255, 255, 255]);
        assert_eq!(lit([255, 255, 255], 1), [72, 72, 72]);
        assert_eq!(lit([100, 200, 0], 3), [54, 108, 0]);
        assert_eq!(
            lit(palette::INK, 200),
            lit(palette::INK, 6),
            "light above 6 reads as 6"
        );
    }

    #[test]
    fn remembered_structure_is_dim_and_ignores_ice() {
        let mut game = tiny(CORRIDOR);
        for _ in 0..8 {
            game.apply(Command::Move(Compass::E));
        }
        for _ in 0..40 {
            game.apply(Command::Wait);
        }
        assert!(game.torch() > 0, "the torch is not out");
        let pos = Pos { x: 2, y: 1, z: 0 };
        assert!(game.sim().ice(pos) > HEAVY_ICE, "the cell is heavily iced");
        assert_eq!(game.sim().light(pos), 0, "and unlit");
        assert!(game.seen(pos));
        let (buf, view) = frame(&game, 20, 8);
        let cell = at(&buf, &view, 2, 1);
        assert_eq!(
            (cell.glyph, cell.fg, cell.bg),
            (u16::from(b'.'), REMEMBERED, palette::BACKGROUND)
        );
        // The remembered wall draws in the remembered colour too.
        let wall = at(&buf, &view, 2, 0);
        assert_eq!((wall.glyph, wall.fg), (u16::from(b'#'), REMEMBERED));
    }

    #[test]
    fn heavy_ice_shows_as_tildes_in_ice_colour() {
        let mut game = tiny("#####\n#@.E#\n#####\n");
        for _ in 0..40 {
            game.apply(Command::Wait);
        }
        let pos = Pos { x: 2, y: 1, z: 0 };
        assert!(game.sim().ice(pos) > HEAVY_ICE);
        let light = game.sim().light(pos);
        assert!(light > 0);
        let (buf, view) = frame(&game, 20, 8);
        let cell = at(&buf, &view, 2, 1);
        assert_eq!(
            (cell.glyph, cell.fg),
            (u16::from(b'~'), lit(palette::ICE, light))
        );
    }

    #[test]
    fn lit_exit_is_hot_and_unlit_exit_is_blank() {
        let game = tiny("#####\n#@.E#\n#####\n");
        let light = game.sim().light(Pos { x: 3, y: 1, z: 0 });
        assert!(light > 0);
        let (buf, view) = frame(&game, 20, 8);
        let exit = at(&buf, &view, 3, 1);
        assert_eq!(
            (exit.glyph, exit.fg),
            (u16::from(b'E'), lit(palette::HOT, light))
        );

        let far = game_after("");
        let (buf, view) = frame(&far, 80, 30);
        assert_eq!(
            at(&buf, &view, 19, 3),
            Cell::BLANK,
            "dark exit stays hidden"
        );
    }

    #[test]
    fn party_glyph_follows_facing() {
        // Facing is the last move's direction. In a room, walk all eight ways
        // and back to the start; each move shows its glyph at the party's cell.
        let mut room = tiny(ROOM);
        for (dir, glyph) in [
            (Compass::E, b'>'),
            (Compass::S, b'v'),
            (Compass::W, b'<'),
            (Compass::N, b'^'),
            (Compass::NE, b'/'),
            (Compass::SW, b'/'),
            (Compass::SE, b'\\'),
            (Compass::NW, b'\\'),
        ] {
            room.apply(Command::Move(dir));
            let (pos, facing) = room.party();
            assert_eq!(facing, dir);
            let (buf, view) = frame(&room, 20, 8);
            let cell = at(&buf, &view, pos.x, pos.y);
            assert_eq!(
                (cell.glyph, cell.fg),
                (u16::from(glyph), palette::EMBER),
                "after moving {dir:?}"
            );
        }
        assert_eq!(room.party().0, Pos { x: 2, y: 2, z: 0 });

        // Always drawn: in thermal mode and with the torch out. The two are checked apart, because
        // thermal sight ends with the torch. The second game's short torch is out after 3 waits.
        let mut game = game_after("");
        game.apply(Command::ToggleThermal);
        game.apply(Command::Wait);
        assert!(game.thermal());
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(at(&buf, &view, 3, 3).glyph, u16::from(b'^'));
        let rules = Rules::parse(&STANDARD_RULES.replacen("start = 120", "start = 3", 1))
            .expect("rules parse");
        let mut game =
            Game::with_rules(parse_level(SCAFFOLD_LEVEL).expect("parses"), rules).expect("game");
        for _ in 0..3 {
            game.apply(Command::Wait);
        }
        assert_eq!(game.torch(), 0);
        assert_eq!(game.outcome(), Outcome::Ongoing);
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(at(&buf, &view, 3, 3).glyph, u16::from(b'^'));
        // Moving shows the party at its new cell.
        let mut walker = game_after("");
        walker.apply(Command::Move(Compass::N));
        let (buf, view) = frame(&walker, 80, 30);
        assert_eq!(at(&buf, &view, 3, 2).glyph, u16::from(b'^'));
        assert_ne!(at(&buf, &view, 3, 3).glyph, u16::from(b'^'));
    }

    #[test]
    fn status_line_reports_torch_tick_and_hash() {
        let mut game = game_after("");
        let (buf, _) = frame(&game, 80, 30);
        assert_eq!(
            status_line(&buf),
            format!("torch 120  tick 0  hash {:016x}", game.sim().hash())
        );
        game.apply(Command::Move(Compass::N));
        game.apply(Command::Wait);
        let (buf, _) = frame(&game, 80, 30);
        assert_eq!(
            status_line(&buf),
            format!("torch 118  tick 8  hash {:016x}", game.sim().hash())
        );
        game.apply(Command::ToggleThermal);
        let (buf, _) = frame(&game, 80, 30);
        assert_eq!(
            status_line(&buf),
            format!(
                "torch 118  tick 8  hash {:016x}  THERMAL",
                game.sim().hash()
            )
        );
        let last = buf.cells[buf.cells.len() - 1];
        assert_eq!(last.bg, PANEL_BG);
        assert!(
            buf.cells[buf.cells.len() - 3 * 80..]
                .iter()
                .all(|c| c.bg == PANEL_BG),
            "the whole panel is on the panel colour"
        );
        assert_ne!(
            buf.cells[buf.cells.len() - 4 * 80].bg,
            PANEL_BG,
            "the row above the panel is not"
        );
    }

    #[test]
    fn status_line_shows_volunteers_and_the_end_of_the_descent() {
        let volunteers = Game::with_party(
            parse_level(SCAFFOLD_LEVEL).expect("parses"),
            Rules::standard().expect("rules"),
            PartyKind::Volunteers,
        )
        .expect("game");
        let (buf, _) = frame(&volunteers, 80, 30);
        assert_eq!(
            status_line(&buf),
            format!(
                "torch 120  tick 0  hash {:016x}  VOLUNTEERS",
                volunteers.sim().hash()
            )
        );
        let mut out = tiny("#####\n#@E.#\n#####\n");
        out.apply(Command::Move(Compass::E));
        out.apply(Command::Climb);
        assert_eq!(out.outcome(), Outcome::Extracted);
        let (buf, _) = frame(&out, 80, 30);
        assert_eq!(
            status_line(&buf),
            format!(
                "torch 118  tick 8  hash {:016x}  EXTRACTED",
                out.sim().hash()
            )
        );
        let frozen = frozen_proving();
        let (buf, _) = frame(&frozen, 80, 30);
        assert!(
            status_line(&buf).ends_with("  FROZEN"),
            "{}",
            status_line(&buf)
        );
    }

    #[test]
    fn level_is_centred_and_tiny_grids_do_not_panic() {
        let game = game_after("");
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(view.camera, Camera { x: -28, y: -7 });
        assert_eq!(view.tile_cells, (1, 1));
        assert_eq!((view.cols, view.rows), (80, 30));
        assert_eq!(at(&buf, &view, 0, 0), Cell::BLANK, "unlit corner");
        // Grids smaller than the level crop it; zero-sized grids are empty.
        for (c, r) in [(0, 0), (1, 1), (5, 3), (10, 2), (200, 100)] {
            let (small, _) = frame(&game, c, r);
            assert_eq!((small.cols, small.rows), (c, r));
        }
    }

    #[test]
    fn torch_out_leaves_only_the_remembered_layer() {
        let mut script = "d".repeat(30);
        script.push_str(&".".repeat(90));
        script.push_str("ddd");
        let game = scroll_game(&script);
        assert_eq!(game.torch(), 0);
        assert_eq!(game.party().0, Pos { x: 37, y: 29, z: 0 });
        let (buf, view) = frame(&game, 80, 30);
        let dim = luma(REMEMBERED);
        let panel_row = usize::from(buf.rows - PANEL_ROWS);
        // The party's cell by its screen position: its tile minus the camera.
        let (party, _) = game.party();
        let party_col = usize::try_from(i32::from(party.x) - view.camera.x).expect("on screen");
        let party_row = usize::try_from(i32::from(party.y) - view.camera.y).expect("on screen");
        let party_index = party_row * usize::from(buf.cols) + party_col;
        let mut remembered = 0;
        for (i, cell) in buf.cells.iter().enumerate() {
            if i / usize::from(buf.cols) >= panel_row || i == party_index {
                continue;
            }
            assert!(
                shown_luma(cell) <= dim,
                "cell {i} is brighter than dim: {cell:?}"
            );
            if cell.fg == REMEMBERED && cell.glyph != BLANK_GLYPH {
                remembered += 1;
            }
        }
        assert!(remembered > 20, "the way back still shows: {remembered}");
        // The party is the one bright thing, and still drawn.
        let cell = buf.cells[party_index];
        assert_eq!((cell.glyph, cell.fg), (u16::from(b'>'), palette::EMBER));
    }

    #[test]
    fn remembered_is_darker_than_lit_floor_exit_and_ice_at_every_light_level() {
        let remembered = luma(REMEMBERED);
        for (name, base) in [
            ("floor and wall", palette::INK),
            ("exit", palette::HOT),
            ("ice", palette::ICE),
        ] {
            for level in 1..=6_u8 {
                let lit_luma = luma(lit(base, level));
                assert!(
                    lit_luma > remembered,
                    "{name} at light {level} has luma {lit_luma}, not above the remembered {remembered}"
                );
            }
            assert!(
                luma(lit(base, u8::MAX)) > remembered,
                "{name}: light above 6 reads as 6"
            );
        }
        // And the remembered layer still shows against the empty background.
        assert!(
            remembered > luma(palette::BACKGROUND),
            "remembered {remembered} is not above the background {}",
            luma(palette::BACKGROUND)
        );
    }

    #[test]
    fn remembered_cells_are_never_brighter_than_lit_cells_in_a_frame() {
        let mut corridor = tiny(CORRIDOR);
        for _ in 0..8 {
            corridor.apply(Command::Move(Compass::E));
        }
        for _ in 0..10 {
            corridor.apply(Command::Wait);
        }
        let scenes = [
            ("scaffold after wwdw", game_after("wwdw")),
            (
                "scroll-test after 40 moves east",
                scroll_game(&"d".repeat(40)),
            ),
            ("corridor after 8 moves and 10 waits", corridor),
        ];
        for (name, game) in scenes {
            let (buf, _) = frame(&game, 80, 30);
            let panel_row = usize::from(buf.rows - PANEL_ROWS);
            let mut remembered = Vec::new();
            let mut lit_cells = Vec::new();
            for (i, cell) in buf.cells.iter().enumerate() {
                if i / usize::from(buf.cols) >= panel_row || cell.glyph == BLANK_GLYPH {
                    continue;
                }
                if cell.fg == REMEMBERED {
                    remembered.push(luma(cell.fg));
                } else {
                    lit_cells.push(luma(cell.fg));
                }
            }
            let brightest_memory = remembered
                .iter()
                .copied()
                .max()
                .expect("some cells are remembered");
            let dimmest_lit = lit_cells.iter().copied().min().expect("some cells are lit");
            assert!(
                brightest_memory < dimmest_lit,
                "{name}: a remembered cell (luma {brightest_memory}) is not darker than the dimmest lit cell ({dimmest_lit})"
            );
        }
    }

    #[test]
    fn the_cell_behind_a_lit_wall_is_blank() {
        let game = game_after("");
        let (buf, view) = frame(&game, 80, 30);
        // (8, 3) is the wall five tiles east of the party: lit, so it draws.
        let wall = Pos { x: 8, y: 3, z: 0 };
        assert!(game.sim().light(wall) > 0);
        assert_eq!(at(&buf, &view, 8, 3).glyph, u16::from(b'#'));
        // Light does not pass a wall, so the cells behind it are unlit and never
        // seen, and they draw nothing: not a dim glyph, not a background tint.
        for x in 9..=15 {
            let pos = Pos { x, y: 3, z: 0 };
            assert_eq!(game.sim().light(pos), 0, "({x}, 3) is unlit");
            assert!(!game.seen(pos), "({x}, 3) was never lit");
            assert_eq!(at(&buf, &view, x, 3), Cell::BLANK, "({x}, 3) draws nothing");
        }
        // The same rule everywhere, with thermal sight off: a tile that is unlit
        // and unseen is blank, in the start frame and after a few moves.
        for script in ["", "wwdw", "wwdww.."] {
            let game = game_after(script);
            let (buf, view) = frame(&game, 80, 30);
            let dims = game.level().dims;
            let mut blank = 0;
            for y in 0..dims.h {
                for x in 0..dims.w {
                    let pos = Pos { x, y, z: 0 };
                    if game.sim().light(pos) == 0 && !game.seen(pos) {
                        assert_eq!(
                            at(&buf, &view, x, y),
                            Cell::BLANK,
                            "script {script:?}, tile ({x}, {y})"
                        );
                        blank += 1;
                    }
                }
            }
            assert!(blank > 100, "most of the level is dark and unseen: {blank}");
        }
    }

    #[test]
    fn static_scenery_keeps_its_cells_while_the_camera_pans() {
        let scenes = [
            game_after(""),
            game_after("wwdwt"),
            scroll_game(&"d".repeat(40)),
        ];
        for (n, game) in scenes.iter().enumerate() {
            let dims = game.level().dims;
            let (party, _) = game.party();
            for tile in [1_u16, 2] {
                let world = (
                    i32::from(dims.w) * i32::from(tile),
                    i32::from(dims.h) * i32::from(tile),
                );
                let focus = (
                    i32::from(party.x) * i32::from(tile) + i32::from(tile / 2),
                    i32::from(party.y) * i32::from(tile) + i32::from(tile / 2),
                );
                let base = Camera::follow(world, focus, (80, 27));
                let compose = |camera: Camera| {
                    compose_world_view(
                        game,
                        &View {
                            cols: 80,
                            rows: 30,
                            camera,
                            tile_cells: (tile, tile),
                        },
                    )
                };
                let a = compose(base);
                let mut compared = 0;
                for dy in -3_i32..=3 {
                    for dx in -3_i32..=3 {
                        let b = compose(Camera {
                            x: base.x + dx,
                            y: base.y + dy,
                        });
                        for row in 0..27_i32 {
                            for col in 0..80_i32 {
                                let (bc, br) = (col - dx, row - dy);
                                if !(0..80).contains(&bc) || !(0..27).contains(&br) {
                                    continue;
                                }
                                let ia = usize::try_from(row * 80 + col).expect("small");
                                let ib = usize::try_from(br * 80 + bc).expect("small");
                                assert_eq!(
                                    a.cells[ia], b.cells[ib],
                                    "scene {n}, tile {tile}, pan ({dx}, {dy}), screen ({col}, {row})"
                                );
                                compared += 1;
                            }
                        }
                    }
                }
                assert!(compared > 10_000, "compared {compared} cells");
            }
        }
    }

    #[test]
    fn a_tile_is_a_block_of_cells() {
        let game = game_after("");
        let dims = game.level().dims;
        let (party, _) = game.party();
        let tile = (2_u16, 2_u16);
        let camera = Camera::follow(
            (i32::from(dims.w) * 2, i32::from(dims.h) * 2),
            (i32::from(party.x) * 2 + 1, i32::from(party.y) * 2 + 1),
            (80, 27),
        );
        let view = View {
            cols: 80,
            rows: 30,
            camera,
            tile_cells: tile,
        };
        let buf = compose_world_view(&game, &view);
        let cell_at = |wx: i32, wy: i32| {
            let col = usize::try_from(wx - camera.x).expect("on screen");
            let row = usize::try_from(wy - camera.y).expect("on screen");
            buf.cells[row * 80 + col]
        };
        // The wall tile (3, 0) is three tiles north of the party and lit.
        let wall = [cell_at(6, 0), cell_at(7, 0), cell_at(6, 1), cell_at(7, 1)];
        assert!(wall.iter().all(|c| *c == wall[0]), "four identical cells");
        assert_eq!(wall[0].glyph, u16::from(b'#'));
        assert_ne!(wall[0].fg, palette::BACKGROUND);
        // The party tile (3, 3) is the block (6..8, 6..8); the party is at its (1, 1).
        assert_eq!(cell_at(7, 7).glyph, u16::from(b'^'));
        for (wx, wy) in [(6, 6), (7, 6), (6, 7)] {
            assert_eq!(cell_at(wx, wy).glyph, u16::from(b'.'), "({wx}, {wy})");
        }
    }

    #[test]
    fn scrolls_over_a_world_larger_than_the_view() {
        let game = scroll_game(&"d".repeat(100));
        assert_eq!(
            game.party().0,
            Pos {
                x: 104,
                y: 29,
                z: 0
            }
        );
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(view.camera, Camera { x: 40, y: 16 });
        let party = buf.cells[13 * 80 + 64];
        assert_eq!((party.glyph, party.fg), (u16::from(b'>'), palette::EMBER));
        let glyphs = buf
            .cells
            .iter()
            .filter(|c| c.glyph == u16::from(b'>'))
            .count();
        assert_eq!(glyphs, 1, "the party is on screen exactly once");
    }

    #[test]
    fn view_extremes_do_not_panic() {
        let game = scroll_game(&"d".repeat(10));
        for (cols, rows) in [
            (0, 0),
            (1, 0),
            (0, 1),
            (1, 1),
            (3, 2),
            (65535, 1),
            (7, PANEL_ROWS),
            (7, PANEL_ROWS + 1),
        ] {
            for camera in [
                Camera { x: 0, y: 0 },
                Camera {
                    x: i32::MIN,
                    y: i32::MIN,
                },
                Camera {
                    x: i32::MAX,
                    y: i32::MAX,
                },
                Camera {
                    x: i32::MIN,
                    y: i32::MAX,
                },
            ] {
                for tile_cells in [(1, 1), (2, 2), (0, 0), (u16::MAX, u16::MAX)] {
                    let view = View {
                        cols,
                        rows,
                        camera,
                        tile_cells,
                    };
                    let buf = compose_world_view(&game, &view);
                    assert_eq!((buf.cols, buf.rows), (cols, rows));
                    assert_eq!(buf.cells.len(), usize::from(cols) * usize::from(rows));
                }
            }
            let _ = view_for(&game, cols, rows);
        }
        let (empty, _) = frame(&game, 0, 5);
        assert!(empty.cells.is_empty());
        let (empty, _) = frame(&game, 5, 0);
        assert!(empty.cells.is_empty());
        let (one, _) = frame(&game, 1, 1);
        assert_eq!(one.cells.len(), 1);
        assert_eq!(one.cells[0].bg, PANEL_BG, "one panel cell");
        assert_eq!(one.cells[0].glyph, u16::from(b't'), "the panel text starts");
    }

    /// A one-row corridor level: `mid` between walls, walls above and below.
    fn lane(mid: &str) -> String {
        let wall = "#".repeat(mid.chars().count() + 2);
        format!("{wall}\n#{mid}#\n{wall}\n")
    }

    const LBEND: &str = "#######\n#p..@.#\n#####.#\n#####E#\n#######\n";
    /// The first 33 commands of `GREY_BOX_EXIT`: the party stands at the door of the Spitter's hall.
    const GREY_BOX_SPITTER_HALL: &str = "eeeeddcccdddee.ddeeeddccccc.zzddd";
    /// One of the two ways through the `grey-box` level, with the climb out at the end.
    const GREY_BOX_EXIT: &str =
        "eeeeddcccdddee.ddeeeddccccc.zzdddsccwwddwwdddeedccdddddddddddeeeddccccu";

    fn grey_after(script: &str) -> Game {
        let level = parse_level(GREY_BOX_LEVEL).expect("grey-box parses");
        replay(level, &parse_script(script)).expect("replay").0
    }

    /// The glyph character of a cell.
    fn ch(cell: &Cell) -> char {
        char::from(u8::try_from(cell.glyph).expect("ascii"))
    }

    #[test]
    fn enemies_are_dark_until_lit() {
        let game = proving_after("");
        let (buf, _) = frame(&game, 80, 30);
        let world = world_text(&buf);
        assert!(
            !world.chars().any(|c| "hpsHPS".contains(c)),
            "no enemy glyph in the dark:\n{world}"
        );
        // Three steps east: the Shade is four tiles off, lit, and has not noticed.
        let game = proving_after("ddd");
        let shade = game
            .enemies()
            .into_iter()
            .find(|e| e.kind == 2)
            .expect("shade");
        assert!(game.sim().light(shade.pos) > 0, "the shade is lit");
        assert!(!shade.hunting);
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(ch(&at(&buf, &view, shade.pos.x, shade.pos.y)), 's');
    }

    /// A husk beside a brazier, far from the party, and another husk in the dark.
    /// The torch goes out after one wait: only the brazier lights anything.
    #[test]
    fn an_enemy_in_brazier_light_is_drawn() {
        let mid = format!("@{}h{}*h{}E", ".".repeat(6), ".".repeat(6), ".".repeat(5));
        let mut game = game_with(&lane(&mid), "start = 120", "start = 1");
        game.apply(Command::Wait);
        assert_eq!(game.torch(), 0, "the torch is out");
        let lit = Pos { x: 16, y: 1, z: 0 };
        let dark = Pos { x: 8, y: 1, z: 0 };
        assert!(
            game.sim().light(lit) > 0,
            "the husk beside the brazier is lit"
        );
        assert_eq!(
            game.sim().light(dark),
            0,
            "the other one stands in the dark"
        );
        assert_eq!(
            game.party().0,
            Pos { x: 1, y: 1, z: 0 },
            "the party is far away"
        );
        assert!(
            game.enemies().iter().all(|e| !e.hunting),
            "neither husk has noticed the party"
        );
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(ch(&at(&buf, &view, lit.x, lit.y)), 'h', "seen from afar");
        assert_ne!(
            ch(&at(&buf, &view, dark.x, dark.y)),
            'h',
            "not drawn in the dark"
        );
    }

    /// For every cell of a level: drawn lit when `Sim::light > 0`, drawn dark (blank
    /// or remembered) when it is 0. The party's cell and the enemies are figures,
    /// not terrain, and are left out.
    fn assert_the_view_draws_what_the_sim_lights(name: &str, game: &Game) {
        let dims = game.level().dims;
        let (buf, view) = frame(game, dims.w.max(80), dims.h.max(27) + PANEL_ROWS);
        let (party, _) = game.party();
        let enemies: Vec<Pos> = game.enemies().iter().map(|e| e.pos).collect();
        let (mut lit, mut dark) = (0, 0);
        for y in 0..dims.h {
            for x in 0..dims.w {
                let pos = Pos { x, y, z: party.z };
                if pos == party || enemies.contains(&pos) {
                    continue;
                }
                let cell = at(&buf, &view, x, y);
                if game.sim().light(pos) > 0 {
                    assert!(
                        cell.glyph != BLANK_GLYPH && cell.fg != REMEMBERED,
                        "{name}: ({x}, {y}) is lit ({}) but drawn {cell:?}",
                        game.sim().light(pos)
                    );
                    lit += 1;
                } else {
                    assert!(
                        cell.glyph == BLANK_GLYPH || cell.fg == REMEMBERED,
                        "{name}: ({x}, {y}) is dark but drawn {cell:?}"
                    );
                    dark += 1;
                }
            }
        }
        assert!(lit > 0 && dark > 0, "{name}: {lit} lit, {dark} dark");
    }

    #[test]
    fn the_world_view_draws_exactly_what_the_sim_lights() {
        const YARD: &str = "#########\n#,,,#...#\n#,,,..@E#\n#,,,#...#\n#########\n";
        let lane_with_brazier = lane(&format!("@{}*{}E", ".".repeat(13), ".".repeat(8)));
        let mut torch_out = game_with(&lane_with_brazier, "start = 120", "start = 1");
        torch_out.apply(Command::Wait);
        let games = [
            ("yard", tiny(YARD)),
            ("brazier lane, torch burning", tiny(&lane_with_brazier)),
            ("brazier lane, torch out", torch_out),
            ("scaffold", game_after("")),
            ("scaffold, moved", game_after("wwdwt..d")),
            ("scroll-test", scroll_game("dddddddd")),
            ("proving", proving_after("")),
            ("proving, fight", proving_after("d...c")),
            ("grey-box", grey_after("")),
            (
                "grey-box, 33 commands in",
                grey_after(GREY_BOX_SPITTER_HALL),
            ),
        ];
        for (name, game) in &games {
            assert_the_view_draws_what_the_sim_lights(name, game);
        }
    }

    #[test]
    fn a_hunting_enemy_is_a_capital_only_with_a_scout() {
        let mut game = tiny(&lane("@.s....E"));
        game.apply(Command::Wait);
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(ch(&at(&buf, &view, 2, 1)), 'S', "hunting, Scout standing");
        for _ in 0..8 {
            game.apply(Command::Wait);
        }
        let warmth = game.members().map(|m| m.warmth);
        assert_eq!(warmth, [6, 0, 0], "Torchbearer and Scout are down");
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(ch(&at(&buf, &view, 2, 1)), 's', "no Scout, no awareness");
    }

    #[test]
    fn thermal_draws_contacts_and_no_structure() {
        let thermal = proving_after("t.");
        let plain = proving_after(".");
        let (buf, view) = frame(&thermal, 80, 30);
        let (base, base_view) = frame(&plain, 80, 30);
        assert_eq!(view, base_view);
        let world = world_text(&buf);
        assert_eq!(world.matches('h').count(), 1, "one husk shows:\n{world}");
        assert!(!world.chars().any(|c| "psHPS".contains(c)), "{world}");
        let (party, _) = thermal.party();
        assert_eq!(party, Pos { x: 3, y: 5, z: 0 });
        assert_eq!(
            ch(&at(&buf, &view, party.x + 6, party.y - 3)),
            'h',
            "6 columns right and 3 rows above the party"
        );
        // The level block is the same as without thermal sight, bar the contact.
        let dims = thermal.level().dims;
        for y in 0..dims.h {
            for x in 0..dims.w {
                if (x, y) == (9, 2) {
                    continue;
                }
                assert_eq!(
                    at(&buf, &view, x, y),
                    at(&base, &view, x, y),
                    "tile ({x}, {y})"
                );
            }
        }
        assert_eq!(panel_row(&buf, 1).matches("THERMAL").count(), 1);
    }

    #[test]
    fn a_spitter_in_the_dark_is_not_drawn_but_row_three_names_the_aim() {
        // The torch starts at 2, so it is out after two waits. Only `rimedelve_game`'s own tests
        // can set the torch, so the number goes in through the rules text.
        let mut game = game_with(&lane("@.....p..E"), "start = 120", "start = 2");
        game.apply(Command::Wait);
        game.apply(Command::Wait);
        assert_eq!(game.torch(), 0);
        assert!(!game.thermal());
        let (buf, _) = frame(&game, 80, 30);
        let world = world_text(&buf);
        assert!(!world.chars().any(|c| c == 'p' || c == 'P'), "{world}");
        assert_eq!(panel_row(&buf, 3), "the torch is out | spitter aims at you");
    }

    #[test]
    fn thermal_contacts_are_drawn_in_the_dark_and_cold_ones_are_not() {
        let mut warm = tiny(&lane("@.....h....E"));
        warm.apply(Command::ToggleThermal);
        warm.apply(Command::Wait);
        assert_eq!(warm.sim().light(Pos { x: 7, y: 1, z: 0 }), 0, "unlit");
        let (buf, view) = frame(&warm, 80, 30);
        let cell = at(&buf, &view, 7, 1);
        assert_eq!((ch(&cell), cell.fg), ('h', lit(palette::EMBER, 1)));

        let mut cold = tiny(&lane("@.....s....E"));
        cold.apply(Command::ToggleThermal);
        cold.apply(Command::Wait);
        assert!(cold.contacts().is_empty());
        let (buf, view) = frame(&cold, 80, 30);
        assert_eq!(at(&buf, &view, 7, 1), Cell::BLANK, "a shade shows nowhere");
    }

    #[test]
    fn contact_ink_follows_the_signal() {
        // `notice = 1` keeps each husk where it stands, so the husk 1 to 6 tiles
        // off gives signal 6 down to 1.
        let mut lumas = Vec::new();
        for distance in 1..=6_u16 {
            let mid = format!(
                "@{}h{}E",
                ".".repeat(usize::from(distance - 1)),
                ".".repeat(8)
            );
            let mut game = game_with(&lane(&mid), "notice = 5", "notice = 1");
            game.apply(Command::ToggleThermal);
            game.apply(Command::Wait);
            let signal = u8::try_from(7 - distance).expect("small");
            assert_eq!(game.contacts().len(), 1, "distance {distance}");
            assert_eq!(game.contacts()[0].signal, signal, "distance {distance}");
            let (buf, view) = frame(&game, 80, 30);
            let cell = at(&buf, &view, 1 + distance, 1);
            assert_eq!(
                (ch(&cell).to_ascii_lowercase(), cell.fg),
                ('h', lit(palette::EMBER, signal)),
                "distance {distance}"
            );
            lumas.push((signal, luma(cell.fg)));
        }
        lumas.sort_unstable();
        assert!(
            lumas.windows(2).all(|pair| pair[0].1 < pair[1].1),
            "luma rises with the signal: {lumas:?}"
        );
    }

    #[test]
    fn lit_enemies_use_their_kind_ink() {
        assert_eq!(ENEMY_INK, [palette::HOT, palette::EMBER, palette::ICE]);
        for (letter, kind) in [('h', 0_u8), ('p', 1), ('s', 2)] {
            let mut game = tiny(&lane(&format!("@..{letter}..E")));
            game.apply(Command::Wait);
            let enemy = game.enemies()[0];
            assert_eq!(enemy.kind, kind);
            let light = game.sim().light(enemy.pos);
            assert!(light > 0, "{letter} is lit");
            let (buf, view) = frame(&game, 80, 30);
            let cell = at(&buf, &view, enemy.pos.x, enemy.pos.y);
            assert_eq!(ch(&cell).to_ascii_lowercase(), letter);
            assert_eq!(
                cell.fg,
                lit(ENEMY_INK[usize::from(kind) % 3], light),
                "{letter}"
            );
            assert_eq!(cell.bg, palette::BACKGROUND);
        }
    }

    #[test]
    fn the_remembered_layer_never_shows_enemies() {
        // `notice = 1` leaves the husk asleep at (2, 1) while the party, two
        // tiles east of it, walks off.
        let mut game = game_with(&lane(".h.@.........E"), "notice = 5", "notice = 1");
        for _ in 0..9 {
            game.apply(Command::Move(Compass::E));
        }
        let tile = Pos { x: 2, y: 1, z: 0 };
        assert_eq!(game.enemies().len(), 1);
        assert_eq!(game.enemies()[0].pos, tile);
        assert_eq!(game.sim().light(tile), 0, "unlit now");
        assert!(game.seen(tile), "but remembered");
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(
            at(&buf, &view, 2, 1),
            Cell::ascii(b'.', REMEMBERED, palette::BACKGROUND),
            "the tile shows the floor, not the husk"
        );
    }

    #[test]
    fn a_frozen_party_is_a_percent_sign_in_ice() {
        let game = frozen_proving();
        assert_eq!(game.outcome(), Outcome::Frozen);
        let (buf, view) = frame(&game, 80, 30);
        let (party, _) = game.party();
        let cell = at(&buf, &view, party.x, party.y);
        assert_eq!((ch(&cell), cell.fg), ('%', palette::ICE));
        let world = world_text(&buf);
        assert!(world.contains('s'), "the shade stands over it:\n{world}");
        assert!(
            !world.contains('S'),
            "and no Scout stands to read its intent"
        );
    }

    /// A volunteer party on a ruin where villagers froze at (12, 1): the second descent.
    fn game_with_a_frozen_party() -> Game {
        use rimedelve_game::{Campaign, Content, DescentOptions};
        let rules = Rules::standard().expect("rules");
        let level = parse_level(&lane("@E..........F....")).expect("level parses");
        let content = Content {
            rules: &rules,
            ruin: &level,
        };
        let none = DescentOptions {
            enemy_spots: Some(Vec::new()),
            ..DescentOptions::default()
        };
        let mut campaign = Campaign::new(&content);
        let mut first = campaign
            .begin_descent(&content, PartyKind::Villagers, none.clone())
            .expect("descends");
        for cmd in parse_script(&"d".repeat(11)) {
            first.apply(cmd);
        }
        // The torch burns out and the cold takes the three.
        for _ in 0..200 {
            first.apply(Command::Wait);
        }
        assert_eq!(first.outcome(), Outcome::Frozen);
        campaign.finish_descent(&content, first).expect("finishes");
        campaign
            .begin_descent(&content, PartyKind::Volunteers, none)
            .expect("descends")
    }

    /// The same ruin with the frozen villagers put into the campaign by hand, so that no party has
    /// ever seen their tile.
    fn game_with_an_unseen_marker() -> Game {
        use rimedelve_game::{Campaign, Content, DescentOptions, FrozenParty, Haul};
        let rules = Rules::standard().expect("rules");
        let level = parse_level(&lane("@E..........F....")).expect("level parses");
        let content = Content {
            rules: &rules,
            ruin: &level,
        };
        let mut campaign = Campaign::new(&content);
        campaign.pool.home = 4;
        campaign.pool.frozen = 3;
        campaign.ruin.frozen.push(FrozenParty {
            id: 0,
            kind: PartyKind::Villagers,
            pos: Pos { x: 12, y: 1, z: 0 },
            haul: Haul::default(),
            since: 1,
            pending: None,
        });
        campaign.ruin.next_frozen = 1;
        campaign.ruin.descents = 1;
        let none = DescentOptions {
            enemy_spots: Some(Vec::new()),
            ..DescentOptions::default()
        };
        campaign
            .begin_descent(&content, PartyKind::Volunteers, none)
            .expect("descends")
    }

    #[test]
    fn an_unseen_marker_is_not_drawn_but_the_panel_may_count_it() {
        let game = game_with_an_unseen_marker();
        let marker = game.markers()[0].pos;
        assert!(!game.seen(marker), "nobody has seen that tile");
        let (buf, view) = frame(&game, 80, 30);
        let cell = at(&buf, &view, marker.x, marker.y);
        assert_eq!(ch(&cell), ' ', "the dark stays dark");
        assert!(!world_text(&buf).contains('%'));
        // The player knows how many froze, not where.
        let row = panel_row(&buf, 3);
        assert!(row.contains("frozen parties: 1"), "{row}");
        assert!(!row.contains("12"), "and no place: {row}");
    }

    #[test]
    fn a_marker_is_a_percent_sign_in_ice_where_its_tile_was_seen_even_in_the_dark() {
        let game = game_with_a_frozen_party();
        let marker = game.markers()[0].pos;
        assert_eq!((marker.x, marker.y), (12, 1));
        assert!(game.seen(marker), "the first descent walked there");
        assert_eq!(
            game.sim().light(marker),
            0,
            "far from the torch, and nothing else lights it"
        );
        let (buf, view) = frame(&game, 80, 30);
        let cell = at(&buf, &view, marker.x, marker.y);
        assert_eq!((ch(&cell), cell.fg), ('%', palette::ICE));
        // The tile beside it is remembered floor (the first descent walked there), not a
        // second marker.
        let beside = at(&buf, &view, 11, 1);
        assert_eq!((ch(&beside), beside.fg), ('.', REMEMBERED));
        assert!(panel_row(&buf, 3).contains("frozen parties: 1"));
    }

    #[test]
    fn a_marker_never_hides_the_party() {
        let mut game = game_with_a_frozen_party();
        for cmd in parse_script(&"d".repeat(11)) {
            game.apply(cmd);
        }
        assert_eq!(game.party().0, game.markers()[0].pos);
        let (buf, view) = frame(&game, 80, 30);
        let (party, _) = game.party();
        let cell = at(&buf, &view, party.x, party.y);
        assert_eq!(ch(&cell), '>', "the party stands on the marker's tile");
    }

    #[test]
    fn the_panel_names_the_frozen_party_and_its_price_before_the_thaw() {
        let mut game = game_with_a_frozen_party();
        for cmd in parse_script(&"d".repeat(11)) {
            game.apply(cmd);
        }
        let (buf, _) = frame(&game, 80, 30);
        assert!(
            panel_row(&buf, 3).contains("f thaws the frozen party (30)"),
            "{}",
            panel_row(&buf, 3)
        );
        game.apply(Command::Thaw);
        let (buf, _) = frame(&game, 80, 30);
        let row = panel_row(&buf, 3);
        assert!(row.contains("thaws: home when you climb out"), "{row}");
        assert!(
            !row.contains("frozen parties"),
            "a claimed party is not counted: {row}"
        );
    }

    #[test]
    fn panel_rows_follow_the_rules() {
        let scaffold = game_after("");
        let (buf, _) = frame(&scaffold, 80, 30);
        assert_eq!(
            panel_row(&buf, 2),
            "Guard 6/6  Scout 4/4  Torchbearer 4/4  home 4/7  steps 22"
        );
        assert_eq!(panel_row(&buf, 3), "");

        let (buf, _) = frame(&frozen_proving(), 80, 30);
        assert_eq!(
            panel_row(&buf, 2),
            "Guard down  Scout down  Torchbearer down  home 4/7  steps 35"
        );
        assert!(panel_row(&buf, 3).contains("the party freezes"));

        let fight = proving_after("d...c");
        let (buf, _) = frame(&fight, 80, 30);
        assert_eq!(
            panel_row(&buf, 3),
            "you hit husk -3 (1 left) | husk hits Guard -1"
        );

        let mut spit = tiny(&lane("@.....p..E"));
        for expected in [
            "spitter notices you",
            "spitter aims at you",
            "spitter spits at Guard -2",
        ] {
            spit.apply(Command::Wait);
            let (buf, _) = frame(&spit, 80, 30);
            assert_eq!(panel_row(&buf, 3), expected);
        }

        let mut bend = tiny(LBEND);
        for (key, expected) in [
            (
                Command::Move(Compass::E),
                "spitter notices you | spitter aims at you",
            ),
            (Command::Move(Compass::S), "spitter loses its aim"),
        ] {
            bend.apply(key);
            let (buf, _) = frame(&bend, 80, 30);
            assert_eq!(panel_row(&buf, 3), expected);
        }
    }

    #[test]
    fn panel_row_three_names_the_other_events() {
        let mut out = tiny("#####\n#@E.#\n#####\n");
        out.apply(Command::Move(Compass::E));
        out.apply(Command::Climb);
        let (buf, _) = frame(&out, 80, 30);
        assert_eq!(panel_row(&buf, 3), "climbed out");

        let mut dark = game_with(&lane("@.......E"), "start = 120", "start = 1");
        dark.apply(Command::Wait);
        let (buf, _) = frame(&dark, 80, 30);
        assert_eq!(panel_row(&buf, 3), "the torch is out");
        // A denied toggle and a blocked move change nothing, so the row keeps
        // the last action's message.
        dark.apply(Command::ToggleThermal);
        dark.apply(Command::Move(Compass::N));
        let (buf, _) = frame(&dark, 80, 30);
        assert_eq!(panel_row(&buf, 3), "the torch is out");
        dark.apply(Command::Wait);
        let (buf, _) = frame(&dark, 80, 30);
        assert_eq!(panel_row(&buf, 3), "cold bites Guard -1");

        // After the end every command is blocked and the row stays.
        let mut out = tiny("#####\n#@E.#\n#####\n");
        out.apply(Command::Move(Compass::E));
        out.apply(Command::Climb);
        out.apply(Command::Wait);
        out.apply(Command::ToggleThermal);
        let (buf, _) = frame(&out, 80, 30);
        assert_eq!(panel_row(&buf, 3), "climbed out");
        let (buf, _) = frame(&frozen_proving(), 80, 30);
        assert!(panel_row(&buf, 3).contains("the party freezes"));
    }

    #[test]
    fn a_denied_thermal_toggle_shows_its_reason_until_the_next_command() {
        // Torch out: the reason leads row 3 and the last action's message stays after it.
        let mut dark = game_with(&lane("@.......E"), "start = 120", "start = 1");
        dark.apply(Command::Wait);
        dark.apply(Command::ToggleThermal);
        let (buf, _) = frame(&dark, 80, 30);
        let denied = "no thermal sight: torch out | the torch is out";
        assert_eq!(panel_row(&buf, 3), denied);
        // Drawing is a pure function of the game: another frame says the same.
        let (buf, _) = frame(&dark, 80, 30);
        assert_eq!(
            panel_row(&buf, 3),
            denied,
            "a second frame, no command between"
        );
        // Another denial keeps it; the next command of any kind clears it.
        dark.apply(Command::ToggleThermal);
        let (buf, _) = frame(&dark, 80, 30);
        assert_eq!(panel_row(&buf, 3), denied);
        dark.apply(Command::Move(Compass::N));
        let (buf, _) = frame(&dark, 80, 30);
        assert_eq!(
            panel_row(&buf, 3),
            "the torch is out",
            "a blocked move clears it"
        );

        // No Scout: the torch burns, the Scout is down (the shade's blows).
        let mut game = tiny(&lane("@.s....E"));
        for _ in 0..9 {
            game.apply(Command::Wait);
        }
        assert_eq!(
            game.members().map(|m| m.warmth),
            [6, 0, 0],
            "no Scout stands"
        );
        assert!(game.torch() > 0);
        let before = panel_row(&frame(&game, 80, 30).0, 3);
        game.apply(Command::ToggleThermal);
        let row = panel_row(&frame(&game, 80, 30).0, 3);
        assert_eq!(row, format!("no thermal sight: no Scout | {before}"));
        game.apply(Command::Move(Compass::N));
        assert_eq!(panel_row(&frame(&game, 80, 30).0, 3), before);

        // On a narrow grid the reason still leads, cut to the width.
        let mut dark = game_with(&lane("@.......E"), "start = 120", "start = 1");
        dark.apply(Command::Wait);
        dark.apply(Command::ToggleThermal);
        let (buf, _) = frame(&dark, 20, 30);
        let row = panel_row(&buf, 3);
        assert!(row.chars().count() <= 20, "{row}");
        assert!(row.starts_with("no thermal sight"), "{row}");

        // A granted toggle says nothing of the sort, and the state flag shows it.
        let mut ok = tiny(&lane("@.......E"));
        ok.apply(Command::ToggleThermal);
        let (buf, _) = frame(&ok, 80, 30);
        assert_eq!(panel_row(&buf, 3), "");
        assert!(panel_row(&buf, 1).contains("THERMAL"));
    }

    #[test]
    fn a_narrow_panel_keeps_the_flags_home_and_the_aim() {
        for cols in [40_u16, 20] {
            let width = usize::from(cols);
            // Row 1 keeps FROZEN, and every row fits.
            let (buf, _) = frame(&frozen_proving(), cols, 30);
            assert!(
                panel_row(&buf, 1).contains("FROZEN"),
                "{cols}: {}",
                panel_row(&buf, 1)
            );
            assert!(
                panel_row(&buf, 2).contains("home 4/7"),
                "{cols}: {}",
                panel_row(&buf, 2)
            );
            // EXTRACTED survives, with the torch while it fits.
            let mut out = tiny("#####\n#@E.#\n#####\n");
            out.apply(Command::Move(Compass::E));
            out.apply(Command::Climb);
            let (buf, _) = frame(&out, cols, 30);
            let row = panel_row(&buf, 1);
            assert!(
                row.contains("EXTRACTED") && row.starts_with("torch 118"),
                "{cols}: {row}"
            );
            // THERMAL and VOLUNTEERS survive together.
            let mut both = Game::with_party(
                parse_level(SCAFFOLD_LEVEL).expect("parses"),
                Rules::standard().expect("rules"),
                PartyKind::Volunteers,
            )
            .expect("game");
            both.apply(Command::ToggleThermal);
            let (buf, _) = frame(&both, cols, 30);
            let row = panel_row(&buf, 1);
            assert!(
                row.contains("THERMAL") && row.contains("VOLUNTEERS"),
                "{cols}: {row}"
            );
            // The members shrink and `home n/m` stays, whoever is down.
            let (buf, _) = frame(&game_after(""), cols, 30);
            assert!(
                panel_row(&buf, 2).ends_with("home 4/7"),
                "{cols}: {}",
                panel_row(&buf, 2)
            );
            // The aim warning comes first when the messages do not fit.
            let mut bend = tiny(LBEND);
            bend.apply(Command::Move(Compass::E));
            let (buf, _) = frame(&bend, cols, 30);
            let row = panel_row(&buf, 3);
            assert!(row.starts_with("spitter aims at you"), "{cols}: {row}");
            // No row is wider than the grid.
            for n in 1..=3 {
                assert!(panel_row(&buf, n).chars().count() <= width);
            }
        }
        // At 80 columns the natural order stands.
        let mut bend = tiny(LBEND);
        bend.apply(Command::Move(Compass::E));
        let (buf, _) = frame(&bend, 80, 30);
        assert_eq!(
            panel_row(&buf, 3),
            "spitter notices you | spitter aims at you"
        );
    }

    #[test]
    fn panel_clips_to_the_view() {
        let game = game_after("wwdw");
        for rows in [0_u16, 1, 2, 3, 4] {
            // 80 columns: the rows are whole here; narrower grids are tested in
            // `a_narrow_panel_keeps_the_flags_home_and_the_aim`.
            let buf = compose_world_view(&game, &view_for(&game, 80, rows));
            assert_eq!((buf.cols, buf.rows), (80, rows));
            let text = buf.to_text();
            let lines: Vec<&str> = text.lines().collect();
            let first_panel = usize::from(rows.saturating_sub(PANEL_ROWS));
            let expect = ["torch ", "Guard ", ""];
            for (offset, want) in expect.iter().enumerate() {
                let index = first_panel + offset;
                if index < usize::from(rows) {
                    assert!(
                        lines[index].starts_with(want),
                        "rows {rows}, line {index}: {:?}",
                        lines[index]
                    );
                    assert!(buf.cells[index * 80].bg == PANEL_BG);
                }
            }
        }
        // A wide grid and a narrow one.
        let wide = compose_world_view(&game, &view_for(&game, 65535, 3));
        assert_eq!(wide.cells.len(), 65535 * 3);
        let narrow = compose_world_view(&game, &view_for(&game, 5, 3));
        assert_eq!(narrow.to_text().lines().next(), Some("torch"));
    }

    /// The frame as the text snapshots store it: every line without trailing spaces
    /// (so an editor or a platform cannot change a snapshot), then the sim hash line
    /// the headless dump ends with.
    fn frame_snapshot(game: &Game) -> String {
        let (buf, _) = frame(game, 80, 30);
        let mut out = String::new();
        for line in buf.to_text().lines() {
            out.push_str(line.trim_end_matches(' '));
            out.push('\n');
        }
        out.push_str(&format!("hash {:016x}\n", game.sim().hash()));
        out
    }

    #[test]
    fn frame_snapshot_script_empty() {
        insta::assert_snapshot!("script_empty", frame_snapshot(&game_after("")));
    }

    #[test]
    fn frame_snapshot_script_wwdw() {
        insta::assert_snapshot!("script_wwdw", frame_snapshot(&game_after("wwdw")));
    }

    #[test]
    fn frame_snapshot_script_wwdwt() {
        insta::assert_snapshot!("script_wwdwt", frame_snapshot(&game_after("wwdwt")));
    }

    #[test]
    fn luma_script_wwdw() {
        let (buf, _) = frame(&game_after("wwdw"), 80, 30);
        let mut out = String::new();
        for line in buf.to_luma_text().lines() {
            out.push_str(line);
            out.push('\n');
        }
        insta::assert_snapshot!("luma_script_wwdw", out);
    }

    /// The luma plane of the 80 x 30 frame, one hex digit a cell.
    fn luma_snapshot(game: &Game) -> String {
        let (buf, _) = frame(game, 80, 30);
        let mut out = String::new();
        for line in buf.to_luma_text().lines() {
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    #[test]
    fn frame_snapshot_proving_start() {
        insta::assert_snapshot!("proving_start", frame_snapshot(&proving_after("")));
    }

    #[test]
    fn frame_snapshot_proving_thermal_peek() {
        insta::assert_snapshot!("proving_thermal_peek", frame_snapshot(&proving_after("t")));
    }

    #[test]
    fn frame_snapshot_proving_thermal_on() {
        insta::assert_snapshot!("proving_thermal_on", frame_snapshot(&proving_after("t.")));
    }

    #[test]
    fn luma_proving_thermal_on() {
        insta::assert_snapshot!(
            "proving_thermal_on_luma",
            luma_snapshot(&proving_after("t."))
        );
    }

    #[test]
    fn frame_snapshot_proving_fight() {
        insta::assert_snapshot!("proving_fight", frame_snapshot(&proving_after("d...c")));
    }

    #[test]
    fn frame_snapshot_proving_dim() {
        insta::assert_snapshot!("proving_dim", frame_snapshot(&proving_after("s.....")));
    }

    #[test]
    fn frame_snapshot_proving_frozen() {
        insta::assert_snapshot!("proving_frozen", frame_snapshot(&frozen_proving()));
    }

    /// A ruin descent on the one-floor fixture `text` after `script`.
    fn ruin_after(text: &str, script: &str) -> Game {
        let mut game = Game::ruin_descent(
            parse_level(text).expect("fixture parses"),
            Rules::standard().expect("rules"),
            PartyKind::Villagers,
            &rimedelve_game::Opened::default(),
        )
        .expect("ruin descends");
        for command in parse_script(script) {
            game.apply(command);
        }
        game
    }

    #[test]
    fn the_world_view_draws_the_ruin_terrain() {
        use rimedelve_game::fixtures::{BLOCKROOM, DOORROOM};
        // A sealed door `+` with the thaw named on the panel, then melted `'`.
        let sealed = ruin_after(DOORROOM, "cddd");
        let (buf, _) = frame(&sealed, 80, 30);
        assert!(buf.to_text().contains('+'), "the sealed door is drawn");
        assert!(panel_text(&sealed).contains("f thaws the door (6)"));
        insta::assert_snapshot!("ruin_door_sealed", frame_snapshot(&sealed));
        let melted = ruin_after(DOORROOM, "cdddf");
        assert!(!frame(&melted, 80, 30).0.to_text().contains('+'));
        assert!(panel_text(&melted).contains("the door melts"));
        insta::assert_snapshot!("ruin_door_melted", frame_snapshot(&melted));
        // Liquid water `:` beside the brazier and ice `=` further on.
        let bridge = "################\n#@.E*~~~~~~~.R.#\n################\n";
        let water = ruin_after(bridge, "");
        let text = frame(&water, 80, 30).0.to_text();
        assert!(text.contains(':') || text.contains('='), "water is drawn");
        insta::assert_snapshot!("ruin_water", frame_snapshot(&water));
        // An ice block `I` in a corridor, named on the panel.
        let block = ruin_after(BLOCKROOM, "ddd");
        assert!(panel_text(&block).contains("f thaws the ice block (6)"));
        insta::assert_snapshot!("ruin_ice_block", frame_snapshot(&block));
    }

    /// Hidden information: the hall's water freezes out of the light; the map keeps the liquid
    /// glyph and the panel stays silent until the cell is lit again.
    #[test]
    fn a_change_out_of_the_light_is_neither_drawn_nor_announced() {
        use rimedelve_game::fixtures::HALL;
        // To the trigger (the boiler is cut, its light goes) and back west, out of
        // reach of the torch from the water at (9, 1).
        let mut game = ruin_after(HALL, "ddddaaaa");
        assert_eq!(game.party().0, Pos { x: 1, y: 1, z: 0 });
        let water = Pos { x: 9, y: 1, z: 0 };
        assert_eq!(game.sim().light(water), 0, "dark");
        assert!(game.seen(water), "but seen once, while the boiler burned");
        let mut froze = false;
        for _ in 0..40 {
            game.apply(Command::Wait);
            if game
                .last_events()
                .iter()
                .any(|e| matches!(e, rimedelve_game::Event::WaterFroze { x: 9, .. }))
            {
                froze = true;
                assert!(
                    !panel_text(&game).contains("water freezes"),
                    "not announced: {}",
                    panel_text(&game)
                );
                break;
            }
        }
        assert!(froze, "the water froze while the party waited");
        assert_eq!(
            game.terrain(water),
            Terrain::Water(WaterState::Ice),
            "the truth"
        );
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(
            at(&buf, &view, 9, 1).glyph,
            u16::from(b':'),
            "the map still shows liquid"
        );
        // Walking back into the light shows the ice.
        for command in parse_script("dddd") {
            game.apply(command);
        }
        assert!(game.sim().light(water) > 0);
        let (buf, view) = frame(&game, 80, 30);
        assert_eq!(at(&buf, &view, 9, 1).glyph, u16::from(b'='));
    }

    /// The panel rows of `game` joined, for a substring check.
    fn panel_text(game: &Game) -> String {
        crate::panel::panel_lines(game).join("\n")
    }

    /// The two-floor fixture after `script`; the party starts on floor 1.
    fn two_floors_after(script: &str) -> Game {
        let level = rimedelve_game::fixtures::ruin_of(&rimedelve_game::fixtures::TWOFLOOR)
            .expect("the two-floor fixture parses");
        replay(level, &parse_script(script)).expect("replay").0
    }

    #[test]
    fn the_world_view_draws_the_party_floor() {
        let first = two_floors_after("");
        let second = two_floors_after("sdd");
        assert_eq!(first.floor(), 0);
        assert_eq!(second.floor(), 1);
        let (a, _) = frame(&first, 80, 30);
        let (b, _) = frame(&second, 80, 30);
        assert_ne!(
            a.to_text(),
            b.to_text(),
            "another floor draws another frame"
        );
        insta::assert_snapshot!("two_floors_first", frame_snapshot(&first));
        insta::assert_snapshot!("two_floors_second", frame_snapshot(&second));
    }

    #[test]
    fn frame_snapshot_grey_box_start() {
        insta::assert_snapshot!("grey_box_start", frame_snapshot(&grey_after("")));
    }

    #[test]
    fn frame_snapshot_grey_box_extracted() {
        insta::assert_snapshot!(
            "grey_box_extracted",
            frame_snapshot(&grey_after(GREY_BOX_EXIT))
        );
    }

    #[test]
    fn frame_snapshot_grey_box_spitter_aims() {
        let script = format!("{GREY_BOX_SPITTER_HALL}ddddddd");
        insta::assert_snapshot!(
            "grey_box_spitter_aims",
            frame_snapshot(&grey_after(&script))
        );
    }

    #[test]
    fn frame_snapshot_has_no_trailing_spaces_and_ends_with_the_hash() {
        let game = game_after("wwdwt");
        let text = frame_snapshot(&game);
        assert!(text.lines().all(|line| !line.ends_with(' ')));
        assert_eq!(text.lines().count(), 30 + 1);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[27].starts_with("torch "),
            "panel row 1: {}",
            lines[27]
        );
        assert!(
            lines[28].starts_with("Guard "),
            "panel row 2: {}",
            lines[28]
        );
        assert_eq!(lines[29], "", "panel row 3 is empty before any action");
        assert_eq!(
            text.lines().last(),
            Some(format!("hash {:016x}", game.sim().hash()).as_str())
        );
    }
}
