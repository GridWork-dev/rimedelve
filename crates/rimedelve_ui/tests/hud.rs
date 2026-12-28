//! The docked HUD says the same as the three text rows of `rimedelve_render::panel_lines`, keeps
//! what matters on a narrow grid, fits the pseudo-wide locale at 106 by 33, and registers its
//! buttons.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_game::{Game, Outcome, PROVING_LEVEL, parse_level, parse_script};
use rimedelve_render::panel_lines;
use rimedelve_ui::UiAtlas;
use rimedelve_ui::cell::UiBuffer;
use rimedelve_ui::gallery::Env;
use rimedelve_ui::input::{Pointer, UiAction, UiIntent};
use rimedelve_ui::layout::Rect;
use rimedelve_ui::panels::hud::{HUD_ROWS, draw_hud};
use rimedelve_ui::pseudo::{PSEUDO_TAG, pseudo_wide};
use rimedelve_ui::text::Strings;
use rimedelve_ui::ui::Ui;
use rimedelve_ui::views::hud;

fn proving() -> Game {
    Game::new(parse_level(PROVING_LEVEL).expect("the proving level parses")).expect("a game")
}

/// The HUD of `game` on a `cols` wide buffer: its rows as text, trailing spaces cut.
fn hud_rows(game: &Game, strings: &Strings, atlas: &UiAtlas, cols: u16) -> Vec<String> {
    let mut ui = Ui::new();
    let mut buf = UiBuffer::new(cols, HUD_ROWS);
    ui.begin_frame();
    let area = buf.bounds();
    draw_hud(
        &mut ui,
        &mut buf,
        &Env { strings, atlas },
        area,
        &hud(game, game.rules()),
    );
    buf.to_text(atlas)
        .lines()
        .map(|l| l.trim_end().to_string())
        .collect()
}

#[test]
fn the_hud_says_the_same_as_the_three_text_rows() {
    let strings = Strings::english();
    let atlas = atlas_en();
    let letters: Vec<char> = "wasdqezc..tu".chars().collect();
    let mut rng = Lcg(0xfeed);
    let mut compared = 0;
    for _ in 0..40 {
        let mut game = proving();
        let script: String = (0..90)
            .map(|_| letters[rng.below(letters.len() as u64) as usize])
            .collect();
        for cmd in parse_script(&script) {
            let _ = game.apply(cmd);
            let old = panel_lines(&game);
            let new = hud_rows(&game, &strings, &atlas, 400);
            for row in 0..3 {
                assert_eq!(
                    new[row], old[row],
                    "row {row} after {cmd:?} in script {script}"
                );
            }
            compared += 1;
            if game.outcome() != Outcome::Ongoing {
                break;
            }
        }
    }
    assert!(compared > 800, "{compared} states compared");
}

#[test]
fn the_hud_row_keeps_flags_on_a_narrow_grid() {
    let strings = Strings::english();
    let atlas = atlas_en();
    // Frozen: the party waits in the proving level until the Shade has taken every member down.
    let mut game = proving();
    for cmd in parse_script(&format!("s{}", ".".repeat(15))) {
        let _ = game.apply(cmd);
    }
    assert_eq!(game.outcome(), Outcome::Frozen);
    let _ = game.apply(parse_script("t")[0]);
    for cols in [80u16, 60, 40, 30, 24, 16, 12] {
        let rows = hud_rows(&game, &strings, &atlas, cols);
        assert!(
            rows[0].contains("FROZEN"),
            "{cols} cols: the flag survives in {:?}",
            rows[0]
        );
        assert!(
            rows[1].contains("home") || rows[1].contains('/'),
            "{cols} cols: the home count survives in {:?}",
            rows[1]
        );
        for row in &rows {
            assert!(
                row.chars().count() <= usize::from(cols),
                "{cols} cols: {row:?}"
            );
        }
    }
    // At 80 columns the full form of the member row still fits, the steps home included.
    let rows = hud_rows(&game, &strings, &atlas, 80);
    assert!(
        rows[1].contains("home") && rows[1].contains("steps"),
        "{rows:?}"
    );
}

#[test]
fn the_hud_fits_pseudo_wide_at_106_by_33() {
    let table = pseudo_wide(&read_root("assets/text/en.txt")).expect("pseudo-wide builds");
    let strings = Strings::load(
        &[
            ("pw.txt", table.as_str()),
            ("plural-one-other.txt", "one: n = 1\nother:\n"),
            ("wrap-words.txt", "mode = words\n"),
        ],
        PSEUDO_TAG,
    )
    .expect("the generated table loads");
    let atlas = atlas_cjk();
    let mut game = proving();
    for cmd in parse_script("s.t") {
        let _ = game.apply(cmd);
    }
    let rows = hud_rows(&game, &strings, &atlas, 106);
    // Every row fits the 106 cells and the home count is whole, not cut.
    let home = strings.get(
        rimedelve_ui::keys::HUD_HOME,
        &rimedelve_ui::Args::new()
            .int(rimedelve_ui::keys::ARG_N, i64::from(game.workers_home()))
            .int(
                rimedelve_ui::keys::ARG_TOTAL,
                i64::from(game.rules().villagers.start),
            ),
    );
    assert!(rows[1].contains(&home), "{rows:?}");
    let all = rimedelve_ui::text::display_cells;
    for row in &rows {
        assert!(all(&atlas, row) <= 106, "{row:?}");
    }
    // The state flags of row 1 are whole too.
    if game.thermal() {
        let flag = strings.get(
            rimedelve_ui::keys::HUD_FLAG_THERMAL,
            &rimedelve_ui::Args::new(),
        );
        assert!(rows[0].contains(&flag), "{rows:?}");
    }
    assert_eq!(strings.miss_count(), 0, "{:?}", strings.missed_keys());
}

#[test]
fn the_hud_buttons_answer_the_pointer_and_give_the_thermal_intent() {
    let strings = Strings::english();
    let atlas = atlas_en();
    let game = proving();
    let view = hud(&game, game.rules());
    let mut ui = Ui::new();
    let mut buf = UiBuffer::new(80, 24);
    let area = Rect::new(0, 24 - HUD_ROWS, 80, HUD_ROWS);
    let env = Env {
        strings: &strings,
        atlas: &atlas,
    };
    ui.begin_frame();
    draw_hud(&mut ui, &mut buf, &env, area, &view);
    let lines: Vec<String> = buf.to_text(&atlas).lines().map(String::from).collect();
    let row = 23u16;
    let line = &lines[usize::from(row)];
    let col_of = |needle: &str| u16::try_from(line.find(needle).expect("a button")).unwrap();
    // The thermal button gives its intent, and the menu button opens the pause menu.
    let thermal_col = col_of("thermal");
    let click = |ui: &mut Ui, col: u16| {
        let mut out = ui.handle(UiAction::Pointer(Pointer::Down {
            col,
            row,
            button: rimedelve_ui::Button::Left,
        }));
        out.extend(ui.handle(UiAction::Pointer(Pointer::Up {
            col,
            row,
            button: rimedelve_ui::Button::Left,
        })));
        out
    };
    assert_eq!(click(&mut ui, thermal_col), vec![UiIntent::ToggleThermal]);
    assert!(!ui.blocks_game());
    let menu_col = col_of("menu");
    assert_eq!(click(&mut ui, menu_col), vec![]);
    assert_eq!(ui.open_panels(), [rimedelve_ui::Panel::Menu]);
}
