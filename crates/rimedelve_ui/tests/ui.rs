//! Widgets, focus, the modal stack, intents, and the pointer rules.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_game::{Game, PROVING_LEVEL, parse_level};
use rimedelve_ui::UiAtlas;
use rimedelve_ui::cell::UiBuffer;
use rimedelve_ui::gallery::Env;
use rimedelve_ui::grid::{Hit, PxRect, pointer_cell, ui_grid};
use rimedelve_ui::input::{Button, Cursor, HudButton, Panel, Pointer, UiAction, UiEvent, UiIntent};
use rimedelve_ui::layout::Rect;
use rimedelve_ui::text::{Args, Strings};
use rimedelve_ui::ui::{LOG_LINES, Ui};
use rimedelve_ui::widgets::{Act, Item, ItemKind, Label, List};

struct Fixture {
    strings: Strings,
    atlas: UiAtlas,
}

fn fixture_en() -> Fixture {
    Fixture {
        strings: Strings::english(),
        atlas: atlas_en(),
    }
}

/// Draws the UI on an 80 by 24 buffer, with three HUD buttons on row 22, and returns the buffer and
/// its text lines.
fn draw(ui: &mut Ui, fx: &Fixture) -> (UiBuffer, Vec<String>) {
    let mut buf = UiBuffer::new(80, 24);
    ui.begin_frame();
    ui.add_hud_button(Rect::new(60, 22, 6, 1), HudButton::Menu);
    ui.add_hud_button(Rect::new(67, 22, 5, 1), HudButton::Log);
    ui.add_hud_button(Rect::new(73, 22, 7, 1), HudButton::Thermal);
    ui.draw(
        &Env {
            strings: &fx.strings,
            atlas: &fx.atlas,
        },
        &mut buf,
    );
    let lines = buf.to_text(&fx.atlas).lines().map(String::from).collect();
    (buf, lines)
}

/// The (column, row) of `needle` on the screen: the label of a list row when there is one (a
/// row is a marker, a space and the label inside the frame), else its first occurrence.
fn find(lines: &[String], needle: &str) -> (u16, u16) {
    for (row, line) in lines.iter().enumerate() {
        let inner = line.trim_matches(|c| c == '|' || c == ' ');
        let label = inner.trim_start_matches(['>', '*', '#', ' ']);
        if label == needle {
            let byte = line.rfind(needle).unwrap_or(0);
            return (line[..byte].chars().count() as u16, row as u16);
        }
    }
    for (row, line) in lines.iter().enumerate() {
        if let Some(byte) = line.find(needle) {
            let col = line[..byte].chars().count();
            return (col as u16, row as u16);
        }
    }
    panic!("{needle:?} is not on the screen:\n{}", lines.join("\n"));
}

fn at(col: u16, row: u16) -> UiAction {
    UiAction::Pointer(Pointer::Move { col, row })
}

fn click(ui: &mut Ui, col: u16, row: u16) -> Vec<UiIntent> {
    let mut intents = ui.handle(UiAction::Pointer(Pointer::Down {
        col,
        row,
        button: Button::Left,
    }));
    intents.extend(ui.handle(UiAction::Pointer(Pointer::Up {
        col,
        row,
        button: Button::Left,
    })));
    intents
}

fn focused_row(lines: &[String]) -> String {
    lines
        .iter()
        .find(|l| l.contains("> "))
        .map(|l| l.trim_matches(|c| c == '|' || c == ' ').to_string())
        .unwrap_or_default()
}

#[test]
fn focus_moves_by_up_down_and_wraps() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let (_, lines) = draw(&mut ui, &fx);
    assert_eq!(focused_row(&lines), "> resume");
    // Down visits every row in turn.
    ui.handle(UiAction::Down);
    assert_eq!(focused_row(&draw(&mut ui, &fx).1), "> settings");
    ui.handle(UiAction::Down);
    assert_eq!(focused_row(&draw(&mut ui, &fx).1), "> quit");
    ui.handle(UiAction::Down);
    assert_eq!(
        focused_row(&draw(&mut ui, &fx).1),
        "> resume",
        "down wraps to the top"
    );
    ui.handle(UiAction::Up);
    assert_eq!(
        focused_row(&draw(&mut ui, &fx).1),
        "> quit",
        "up wraps to the bottom"
    );
    ui.handle(UiAction::Prev);
    assert_eq!(
        focused_row(&draw(&mut ui, &fx).1),
        "> settings",
        "prev is up"
    );
    ui.handle(UiAction::Next);
    assert_eq!(focused_row(&draw(&mut ui, &fx).1), "> quit", "next is down");
    // Left and right do nothing in a list.
    ui.handle(UiAction::Left);
    ui.handle(UiAction::Right);
    assert_eq!(focused_row(&draw(&mut ui, &fx).1), "> quit");
}

#[test]
fn confirm_returns_the_intent_of_the_focused_option() {
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    // The first row, resume, closes the menu and says the game runs.
    assert_eq!(ui.handle(UiAction::Confirm), vec![UiIntent::Resume]);
    assert!(!ui.blocks_game());
    // The second opens the settings panel and gives no intent.
    ui.open(Panel::Menu);
    ui.handle(UiAction::Down);
    assert_eq!(ui.handle(UiAction::Confirm), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::Settings]);
    ui.handle(UiAction::Back);
    // The third opens the quit prompt, whose focus starts on "no".
    ui.handle(UiAction::Down);
    assert_eq!(ui.handle(UiAction::Confirm), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::QuitConfirm]);
    assert_eq!(ui.handle(UiAction::Confirm), vec![], "no closes the prompt");
    assert_eq!(ui.open_panels(), [Panel::Menu]);
    // Yes quits: through the hot key and through focus.
    ui.handle(UiAction::Confirm); // menu focus was on quit: opens the prompt again
    assert_eq!(ui.handle(UiAction::Char('y')), vec![UiIntent::Quit]);
    // And through focus: the prompt opens on "no", up is "yes".
    let mut ui = Ui::new();
    ui.open(Panel::QuitConfirm);
    ui.handle(UiAction::Up);
    assert_eq!(
        ui.handle(UiAction::Confirm),
        vec![UiIntent::Quit],
        "up to yes, then confirm"
    );
    // A hot key is case-blind, and an unknown one does nothing.
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    assert_eq!(ui.handle(UiAction::Char('x')), vec![]);
    assert_eq!(ui.handle(UiAction::Char('R')), vec![UiIntent::Resume]);
}

#[test]
fn back_closes_the_top_modal_only() {
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    ui.open(Panel::QuitConfirm);
    assert_eq!(ui.handle(UiAction::Back), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu]);
    ui.handle(UiAction::Back);
    assert!(ui.open_panels().is_empty());
    assert_eq!(
        ui.handle(UiAction::Back),
        vec![],
        "back with nothing open does nothing"
    );
}

#[test]
fn with_a_modal_open_no_key_becomes_a_command() {
    // The UI answers with intents only, and `blocks_game` tells the client to send every key here
    // instead of to the key map.
    let all = [
        UiAction::Up,
        UiAction::Down,
        UiAction::Left,
        UiAction::Right,
        UiAction::Confirm,
        UiAction::Back,
        UiAction::Next,
        UiAction::Prev,
        UiAction::Char('w'),
        UiAction::Char('t'),
        UiAction::Char(' '),
    ];
    for action in all {
        let mut ui = Ui::new();
        ui.open(Panel::Log);
        assert!(ui.blocks_game(), "{action:?}");
        let intents = ui.handle(action);
        // The log has no options: nothing but closing is possible.
        assert!(intents.is_empty(), "{action:?}: {intents:?}");
    }
    // With no modal open the UI ignores keys (they belong to the key map).
    let mut ui = Ui::new();
    for action in all {
        assert!(!ui.blocks_game());
        assert_eq!(ui.handle(action), vec![]);
        assert!(ui.open_panels().is_empty(), "{action:?} opened something");
    }
}

#[test]
fn the_ui_never_receives_the_game_so_opening_a_panel_cannot_change_it() {
    // True by construction: `Ui` has no `Game` in any signature, so the hash asserts below hold
    // whatever it does. The real checks are the type system and the intent assertions of the
    // pointer test; this one pins that the panels and keys leave a game beside them alone.
    let level = parse_level(PROVING_LEVEL).expect("level");
    let mut game = Game::new(level).expect("game");
    let before = (game.state_hash(), game.sim().hash());
    let mut ui = Ui::new();
    for panel in [Panel::Menu, Panel::Log, Panel::QuitConfirm] {
        ui.handle(UiAction::Open(panel));
        ui.handle(UiAction::Down);
        ui.handle(UiAction::Up);
        ui.handle(UiAction::Char('n'));
        assert_eq!((game.state_hash(), game.sim().hash()), before, "{panel:?}");
    }
    // A move after the panels is the same as without them.
    let mut plain = Game::new(parse_level(PROVING_LEVEL).expect("level")).expect("game");
    for cmd in rimedelve_game::parse_script("wwd") {
        game.apply(cmd);
        plain.apply(cmd);
    }
    assert_eq!(game.state_hash(), plain.state_hash());
}

#[test]
fn pauses_clock_is_true_exactly_while_a_modal_is_open() {
    let mut ui = Ui::new();
    assert!(!ui.pauses_clock() && !ui.blocks_game());
    ui.open(Panel::Menu);
    assert!(ui.pauses_clock() && ui.blocks_game());
    ui.open(Panel::QuitConfirm);
    assert!(ui.pauses_clock());
    ui.handle(UiAction::Back);
    assert!(ui.pauses_clock(), "one modal is still open");
    ui.handle(UiAction::Back);
    assert!(!ui.pauses_clock() && !ui.blocks_game());
}

fn two_item_prompt(ui: &mut Ui) {
    ui.open_prompt(
        rimedelve_ui::keys::MENU_TITLE,
        None,
        vec![
            Item {
                label: Label::Text("go".into()),
                kind: ItemKind::Enabled(Act::Intent(UiIntent::ToggleThermal)),
                hot: Some('g'),
            },
            Item {
                label: Label::Text("costs too much".into()),
                kind: ItemKind::Disabled,
                hot: Some('c'),
            },
        ],
        0,
    );
}

#[test]
fn a_disabled_option_cannot_be_chosen_and_emits_deny() {
    let mut ui = Ui::new();
    two_item_prompt(&mut ui);
    ui.drain_events();
    ui.handle(UiAction::Down);
    assert_eq!(ui.handle(UiAction::Confirm), vec![], "no intent");
    assert_eq!(ui.drain_events(), [UiEvent::Cursor, UiEvent::Deny]);
    assert_eq!(ui.handle(UiAction::Char('c')), vec![]);
    assert_eq!(ui.drain_events(), [UiEvent::Deny], "its hot key denies too");
    assert!(ui.blocks_game(), "a denied choice leaves the prompt open");
    // The enabled one still works.
    assert_eq!(
        ui.handle(UiAction::Char('g')),
        vec![UiIntent::ToggleThermal]
    );
}

#[test]
fn the_list_scrolls_to_keep_focus_visible() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    let items: Vec<Item> = (0..40)
        .map(|i| Item {
            label: Label::Text(format!("row {i}")),
            kind: ItemKind::Enabled(Act::Close),
            hot: None,
        })
        .collect();
    ui.open_prompt(rimedelve_ui::keys::MENU_TITLE, None, items, 0);
    let (_, lines) = draw(&mut ui, &fx);
    assert!(lines.iter().any(|l| l.contains("> row 0")));
    assert!(!lines.iter().any(|l| l.contains("row 39")));
    for _ in 0..39 {
        ui.handle(UiAction::Down);
        let (_, lines) = draw(&mut ui, &fx);
        assert_eq!(
            lines.iter().filter(|l| l.contains("> row ")).count(),
            1,
            "focus is on screen"
        );
    }
    let (_, lines) = draw(&mut ui, &fx);
    assert!(lines.iter().any(|l| l.contains("> row 39")), "{lines:#?}");
    assert!(
        lines.iter().any(|l| l.contains('^')),
        "a mark says rows are hidden above"
    );
    ui.handle(UiAction::Down);
    let (_, lines) = draw(&mut ui, &fx);
    assert!(
        lines.iter().any(|l| l.contains("> row 0")),
        "down wraps to the first row"
    );
    // The list widget on its own: the wheel stops at both ends and keeps the focus in view.
    let mut list = List::new(
        (0..10)
            .map(|i| Item::info(Label::Text(format!("{i}"))))
            .collect(),
    );
    list.scroll(100, 4);
    assert_eq!(list.top, 6, "the wheel stops at the end");
    list.scroll(-100, 4);
    assert_eq!(list.top, 0);
    let mut list = List::new(
        (0..10)
            .map(|i| Item::choice(Label::Text(format!("{i}")), Act::Close, 'x'))
            .collect(),
    );
    list.scroll(5, 4);
    assert!(
        (list.top..list.top + 4).contains(&list.focus),
        "the wheel keeps the focus in view"
    );
}

#[test]
fn ui_events_are_drained_once() {
    let mut ui = Ui::new();
    assert!(ui.drain_events().is_empty());
    ui.handle(UiAction::Open(Panel::Menu));
    ui.handle(UiAction::Down);
    ui.handle(UiAction::Confirm);
    ui.handle(UiAction::Back);
    ui.handle(UiAction::Back);
    assert_eq!(
        ui.drain_events(),
        [
            UiEvent::Open,
            UiEvent::Cursor,
            UiEvent::Confirm,
            UiEvent::Open,
            UiEvent::Close,
            UiEvent::Close,
        ]
    );
    assert!(ui.drain_events().is_empty(), "each event is returned once");
}

// ---- pointer ------------------------------------------------------------

#[test]
fn a_click_activates_the_button_under_the_pointer_like_confirm() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let (_, lines) = draw(&mut ui, &fx);
    let (col, row) = find(&lines, "quit");
    ui.drain_events();
    assert_eq!(click(&mut ui, col, row), vec![]);
    assert_eq!(
        ui.open_panels(),
        [Panel::Menu, Panel::QuitConfirm],
        "quit asks first, like confirm"
    );
    // A click with no pointer move first does not move the focus by hover: confirm and open.
    assert_eq!(ui.drain_events(), [UiEvent::Confirm, UiEvent::Open]);
    let (_, lines) = draw(&mut ui, &fx);
    let (col, row) = find(&lines, "yes");
    assert_eq!(click(&mut ui, col, row), vec![UiIntent::Quit]);
    // Pressing on one row and releasing on another is not a click.
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let (_, lines) = draw(&mut ui, &fx);
    let (rc, rr) = find(&lines, "resume");
    let (qc, qr) = find(&lines, "quit");
    ui.handle(UiAction::Pointer(Pointer::Down {
        col: rc,
        row: rr,
        button: Button::Left,
    }));
    assert_eq!(
        ui.handle(UiAction::Pointer(Pointer::Up {
            col: qc,
            row: qr,
            button: Button::Left
        })),
        vec![]
    );
    assert_eq!(ui.open_panels(), [Panel::Menu]);
    // The HUD buttons answer with no modal open.
    let mut ui = Ui::new();
    draw(&mut ui, &fx);
    assert_eq!(click(&mut ui, 75, 22), vec![UiIntent::ToggleThermal]);
    assert!(!ui.blocks_game());
    click(&mut ui, 62, 22);
    assert_eq!(
        ui.open_panels(),
        [Panel::Menu],
        "the menu button opens the menu"
    );
    ui.handle(UiAction::Back);
    draw(&mut ui, &fx);
    click(&mut ui, 68, 22);
    assert_eq!(
        ui.open_panels(),
        [Panel::Log],
        "the log button opens the log"
    );
}

#[test]
fn hover_moves_focus_and_a_key_press_moves_it_back_until_the_pointer_moves_again() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let (_, lines) = draw(&mut ui, &fx);
    let (qc, qr) = find(&lines, "quit");
    ui.handle(at(qc, qr));
    assert_eq!(
        focused_row(&draw(&mut ui, &fx).1),
        "> quit",
        "hover takes the focus"
    );
    ui.handle(UiAction::Up);
    assert_eq!(
        focused_row(&draw(&mut ui, &fx).1),
        "> settings",
        "a key press moves it by keys (the row above quit)"
    );
    ui.handle(at(qc, qr));
    assert_eq!(
        focused_row(&draw(&mut ui, &fx).1),
        "> settings",
        "the pointer did not move: hover does not take it back"
    );
    ui.handle(at(qc + 1, qr));
    assert_eq!(
        focused_row(&draw(&mut ui, &fx).1),
        "> quit",
        "the pointer moved: it does"
    );
}

#[test]
fn a_click_on_a_disabled_option_emits_deny_and_no_intent() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    two_item_prompt(&mut ui);
    let (_, lines) = draw(&mut ui, &fx);
    let (col, row) = find(&lines, "costs");
    ui.drain_events();
    assert_eq!(click(&mut ui, col, row), vec![]);
    let events = ui.drain_events();
    assert!(
        events.contains(&UiEvent::Deny) && !events.contains(&UiEvent::Confirm),
        "{events:?}"
    );
    assert!(ui.blocks_game());
}

#[test]
fn the_wheel_scrolls_the_list_under_the_pointer_and_keeps_focus_visible() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    let items: Vec<Item> = (0..40)
        .map(|i| Item::choice(Label::Text(format!("row {i}")), Act::Close, 'x'))
        .collect();
    ui.open_prompt(rimedelve_ui::keys::MENU_TITLE, None, items, 0);
    let (_, lines) = draw(&mut ui, &fx);
    let (col, row) = find(&lines, "row 3");
    // The pointer is outside the list: the wheel does nothing.
    ui.handle(at(0, 0));
    ui.handle(UiAction::Pointer(Pointer::Wheel { dy: 5 }));
    assert!(draw(&mut ui, &fx).1.iter().any(|l| l.contains("row 0")));
    // Over the list it scrolls, and the focus stays on a visible row.
    ui.handle(at(col, row));
    ui.handle(UiAction::Pointer(Pointer::Wheel { dy: 5 }));
    let (_, lines) = draw(&mut ui, &fx);
    assert!(!lines.iter().any(|l| l.contains("row 0")), "scrolled down");
    assert_eq!(
        lines.iter().filter(|l| l.contains("> row ")).count(),
        1,
        "focus is visible"
    );
    ui.handle(UiAction::Pointer(Pointer::Wheel { dy: -100 }));
    assert!(draw(&mut ui, &fx).1.iter().any(|l| l.contains("row 0")));
}

#[test]
fn a_right_click_is_back_and_closes_only_the_top_modal() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    ui.open(Panel::QuitConfirm);
    draw(&mut ui, &fx);
    ui.handle(UiAction::Pointer(Pointer::Down {
        col: 40,
        row: 12,
        button: Button::Right,
    }));
    assert_eq!(ui.open_panels(), [Panel::Menu]);
    // A right click outside the top modal does nothing, as a left click does; inside it is Back.
    ui.handle(UiAction::Pointer(Pointer::Down {
        col: 0,
        row: 0,
        button: Button::Right,
    }));
    assert_eq!(ui.open_panels(), [Panel::Menu], "outside: nothing");
    ui.handle(UiAction::Pointer(Pointer::Down {
        col: 40,
        row: 12,
        button: Button::Right,
    }));
    assert!(ui.open_panels().is_empty());
    // A right click with nothing open does nothing; a middle click does nothing at all.
    assert_eq!(
        ui.handle(UiAction::Pointer(Pointer::Down {
            col: 1,
            row: 1,
            button: Button::Right
        })),
        vec![]
    );
    ui.open(Panel::Menu);
    ui.handle(UiAction::Pointer(Pointer::Down {
        col: 40,
        row: 12,
        button: Button::Middle,
    }));
    assert_eq!(ui.open_panels(), [Panel::Menu]);
}

#[test]
fn a_click_outside_the_top_modal_does_nothing() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    draw(&mut ui, &fx);
    // Far from the modal, and on a HUD button, which is under the modal.
    for (col, row) in [(0, 0), (79, 0), (2, 20), (75, 22), (62, 22)] {
        assert_eq!(click(&mut ui, col, row), vec![], "({col}, {row})");
        assert_eq!(
            ui.open_panels(),
            [Panel::Menu],
            "({col}, {row}) dismissed nothing"
        );
    }
    // And a click on the modal's own frame or title is not a click on a row. The title is on the
    // frame's top row, wherever the menu is drawn.
    let title = fx.strings.get("menu.title", &Args::default());
    let (title_col, title_row) = find(&draw(&mut ui, &fx).1, &title);
    assert_eq!(click(&mut ui, title_col, title_row), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu]);
}

#[test]
fn a_click_on_a_wide_glyph_hits_the_same_widget_from_either_of_its_two_cells() {
    let fx = Fixture {
        strings: Strings::english(),
        atlas: atlas_cjk(),
    };
    let item =
        |text: &str| Item::choice(Label::Text(text.into()), Act::Intent(UiIntent::Quit), 'x');
    for offset in [0u16, 1] {
        let mut ui = Ui::new();
        ui.open_prompt(
            rimedelve_ui::keys::MENU_TITLE,
            None,
            vec![item("雪雪雪雪")],
            0,
        );
        let (_, lines) = draw(&mut ui, &fx);
        let (col, row) = find(&lines, "雪");
        // The lead is at `col`, its tail at `col + 1`: both cells belong to the row.
        assert_eq!(
            click(&mut ui, col + offset, row),
            vec![UiIntent::Quit],
            "cell {offset} of the first glyph"
        );
    }
}

#[test]
fn a_click_over_the_world_does_nothing_and_gives_no_command() {
    let fx = fixture_en();
    let grid = ui_grid((1280, 800), 1, None);
    let world = PxRect {
        x: 0,
        y: 0,
        w: 1280,
        h: 608,
    };
    let mut ui = Ui::new();
    draw(&mut ui, &fx);
    let hit = pointer_cell((300, 200), &grid, world);
    assert_eq!(hit, Hit::World);
    let down = |c, r| Pointer::Down {
        col: c,
        row: r,
        button: Button::Left,
    };
    let up = |c, r| Pointer::Up {
        col: c,
        row: r,
        button: Button::Left,
    };
    assert_eq!(ui.handle_hit(hit, down), vec![]);
    assert_eq!(ui.handle_hit(hit, up), vec![]);
    assert!(!ui.blocks_game() && ui.drain_events().is_empty());
    // With a modal open the world is outside it: nothing either.
    ui.open(Panel::Menu);
    ui.drain_events();
    assert_eq!(ui.handle_hit(hit, down), vec![]);
    assert_eq!(ui.handle_hit(hit, up), vec![]);
    assert_eq!(ui.handle_hit(Hit::Outside, down), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu]);
    assert!(ui.drain_events().is_empty());
    // A UI cell goes through.
    let (_, lines) = draw(&mut ui, &fx);
    let (col, row) = find(&lines, "resume");
    assert_eq!(ui.handle_hit(Hit::Ui(col, row), down), vec![]);
    assert_eq!(ui.handle_hit(Hit::Ui(col, row), up), vec![UiIntent::Resume]);
}

#[test]
fn pointer_input_never_becomes_a_command_except_through_an_intent() {
    let fx = fixture_en();
    let level = parse_level(PROVING_LEVEL).expect("level");
    let game = Game::new(level).expect("game");
    let before = (game.state_hash(), game.sim().hash());
    let mut ui = Ui::new();
    let mut rng = Lcg(0xc11c);
    let mut intents_seen = 0;
    let mut last_down = (0u16, 0u16);
    let mut last_button = Button::Left;
    for _ in 0..6000 {
        let (_, lines) = draw(&mut ui, &fx);
        // Part of the cells are anywhere, part are on the HUD's buttons and part are on a row
        // of the open modal (its labels are looked up on the screen), so clicks land on buttons.
        let on_row = |label: &str| -> Option<(u16, u16)> {
            lines.iter().enumerate().find_map(|(row, line)| {
                let inner = line.trim_matches(|c| c == '|' || c == ' ');
                let text = inner.trim_start_matches(['>', '*', '#', ' ']);
                (text == label).then(|| {
                    (
                        line.rfind(label).map_or(0, |b| line[..b].chars().count()) as u16,
                        row as u16,
                    )
                })
            })
        };
        let labels = ["resume", "quit", "yes", "no"];
        let (col, row) = match rng.below(5) {
            0 => (60 + rng.below(20) as u16, 22),
            1 | 2 => on_row(labels[rng.below(4) as usize])
                .unwrap_or((rng.below(80) as u16, rng.below(24) as u16)),
            _ => (rng.below(80) as u16, rng.below(24) as u16),
        };
        let button = if rng.below(10) < 7 {
            Button::Left
        } else {
            [Button::Right, Button::Middle][rng.below(2) as usize]
        };
        let actions = match rng.below(9) {
            0 | 1 => vec![Pointer::Move { col, row }],
            2 => {
                last_down = (col, row);
                last_button = button;
                vec![Pointer::Down { col, row, button }]
            }
            3 | 4 => vec![Pointer::Up {
                // A release usually lands where the press was, with its button: that is a click.
                col: if rng.below(4) == 0 { col } else { last_down.0 },
                row: if rng.below(4) == 0 { row } else { last_down.1 },
                button: if rng.below(4) == 0 {
                    button
                } else {
                    last_button
                },
            }],
            5 => vec![Pointer::Wheel {
                dy: rng.below(9) as i16 - 4,
            }],
            6 => vec![Pointer::Leave],
            // A whole click: press and release on one cell with the same button.
            _ => vec![
                Pointer::Down { col, row, button },
                Pointer::Up { col, row, button },
            ],
        };
        for action in actions {
            let had_modal = ui.blocks_game();
            ui.drain_events();
            let intents = ui.handle(UiAction::Pointer(action));
            let events = ui.drain_events();
            for intent in &intents {
                intents_seen += 1;
                // Every intent comes with the confirm event of a chosen button, never from nothing.
                assert!(
                    events.contains(&UiEvent::Confirm),
                    "{intent:?} without a confirm: {events:?}"
                );
                // And only the kinds a pointer can reach: the HUD's thermal button, resume, quit,
                // and the settings panel's rows, which are not commands either.
                assert!(matches!(
                    intent,
                    UiIntent::ToggleThermal
                        | UiIntent::Resume
                        | UiIntent::Quit
                        | UiIntent::Settings(_)
                ));
            }
            if !had_modal {
                assert!(
                    intents.iter().all(|i| *i == UiIntent::ToggleThermal),
                    "{intents:?}"
                );
            }
        }
        // Keep the modal stack from growing without bound.
        if rng.below(50) == 0 {
            ui.handle(UiAction::Open(Panel::Menu));
        }
    }
    assert!(
        intents_seen > 10,
        "the random walk found some buttons ({intents_seen})"
    );
    // True by construction (`Ui` never receives the Game); the intent assertions above are the
    // real check that a pointer reaches a command only through an intent.
    assert_eq!(
        (game.state_hash(), game.sim().hash()),
        before,
        "the game beside the UI was not touched"
    );
}

#[test]
fn the_cursor_hint_is_a_hand_only_over_an_enabled_button() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    two_item_prompt(&mut ui);
    let (_, lines) = draw(&mut ui, &fx);
    let (gc, gr) = find(&lines, "go");
    let (dc, dr) = find(&lines, "costs");
    assert_eq!(ui.cursor_hint(), Cursor::Arrow);
    ui.handle(at(gc, gr));
    assert_eq!(ui.cursor_hint(), Cursor::Hand, "over an enabled row");
    ui.handle(at(dc, dr));
    assert_eq!(
        ui.cursor_hint(),
        Cursor::Arrow,
        "a disabled row is not a button"
    );
    ui.handle(at(0, 0));
    assert_eq!(ui.cursor_hint(), Cursor::Arrow, "over nothing");
    ui.handle(at(gc, gr));
    ui.handle(UiAction::Pointer(Pointer::Leave));
    assert_eq!(ui.cursor_hint(), Cursor::Arrow, "the pointer left");
    // The HUD buttons are hands with no modal open and arrows under one.
    let mut ui = Ui::new();
    draw(&mut ui, &fx);
    ui.handle(at(62, 22));
    assert_eq!(ui.cursor_hint(), Cursor::Hand);
    ui.open(Panel::Log);
    draw(&mut ui, &fx);
    ui.handle(at(63, 22));
    assert_eq!(
        ui.cursor_hint(),
        Cursor::Arrow,
        "a HUD button under a modal is not a button"
    );
}

/// The UI drawn on a fresh `cols` by `rows` buffer (no HUD buttons), as text lines.
fn draw_on(ui: &mut Ui, fx: &Fixture, cols: u16, rows: u16) -> Vec<String> {
    let mut buf = UiBuffer::new(cols, rows);
    ui.begin_frame();
    ui.draw(
        &Env {
            strings: &fx.strings,
            atlas: &fx.atlas,
        },
        &mut buf,
    );
    buf.to_text(&fx.atlas).lines().map(String::from).collect()
}

#[test]
fn a_double_click_on_quit_never_quits_on_any_grid_height() {
    let fx = fixture_en();
    for rows in 8..=41u16 {
        // The geometry, confirmed by drawing both modals: the prompt's first row ("no") is on the
        // menu's quit cell, and "yes" is not. A centred prompt would not land there on every
        // height, so a prompt opened from the quit row is drawn on that row (`Modal::anchor_row`).
        let mut menu = Ui::new();
        menu.open(Panel::Menu);
        let (quit_col, quit_row) = find(&draw_on(&mut menu, &fx, 80, rows), "quit");
        let mut confirm = Ui::new();
        confirm.open(Panel::Menu);
        draw_on(&mut confirm, &fx, 80, rows);
        assert_eq!(click(&mut confirm, quit_col, quit_row), vec![]);
        let lines = draw_on(&mut confirm, &fx, 80, rows);
        let (_, no_row) = find(&lines, "no");
        let (_, yes_row) = find(&lines, "yes");
        assert_eq!(
            no_row, quit_row,
            "{rows} rows: the first row is the quit cell"
        );
        assert_ne!(
            yes_row, quit_row,
            "{rows} rows: yes is not on the quit cell"
        );

        // The double click: draw, click, draw (the frame between the clicks), click again.
        let mut ui = Ui::new();
        ui.open(Panel::Menu);
        draw_on(&mut ui, &fx, 80, rows);
        assert_eq!(click(&mut ui, quit_col, quit_row), vec![]);
        assert_eq!(ui.open_panels(), [Panel::Menu, Panel::QuitConfirm]);
        draw_on(&mut ui, &fx, 80, rows);
        let second = click(&mut ui, quit_col, quit_row);
        assert!(!second.contains(&UiIntent::Quit), "{rows} rows: {second:?}");
        assert_eq!(ui.open_panels(), [Panel::Menu], "{rows} rows: no closed it");
    }
}

#[test]
fn a_press_that_began_before_a_modal_opened_activates_nothing_in_it() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    ui.open(Panel::QuitConfirm);
    let (col, row) = find(&draw_on(&mut ui, &fx, 80, 24), "yes");
    // Press on "yes" of the confirm, then a key closes it and another opens an identical one.
    // The press's target (modal 1, row 1) is exactly the target under the cell after the
    // reopen, so only dropping the press when the stack changes keeps the release from
    // answering yes.
    ui.handle(UiAction::Pointer(Pointer::Down {
        col,
        row,
        button: Button::Left,
    }));
    ui.handle(UiAction::Back);
    ui.handle(UiAction::Open(Panel::QuitConfirm));
    let (col2, row2) = find(&draw_on(&mut ui, &fx, 80, 24), "yes");
    assert_eq!(
        (col2, row2),
        (col, row),
        "the reopened modal has the same layout"
    );
    let out = ui.handle(UiAction::Pointer(Pointer::Up {
        col,
        row,
        button: Button::Left,
    }));
    assert_eq!(out, vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::QuitConfirm]);
}

#[test]
fn a_hot_key_for_a_row_that_is_not_drawn_does_nothing() {
    let fx = fixture_en();
    for rows in 3..=5u16 {
        let mut ui = Ui::new();
        ui.open(Panel::QuitConfirm);
        let lines = draw_on(&mut ui, &fx, 80, rows);
        assert!(
            !lines.iter().any(|l| l.contains("yes")),
            "{rows} rows: yes is hidden\n{}",
            lines.join("\n")
        );
        assert_eq!(ui.handle(UiAction::Char('y')), vec![], "{rows} rows");
        assert_eq!(ui.open_panels(), [Panel::QuitConfirm], "{rows} rows");
    }
    // With room for it, the same key chooses it.
    let mut ui = Ui::new();
    ui.open(Panel::QuitConfirm);
    draw_on(&mut ui, &fx, 80, 8);
    assert_eq!(ui.handle(UiAction::Char('y')), vec![UiIntent::Quit]);
}

#[test]
fn the_pointer_state_does_not_outlive_the_layout_it_was_computed_on() {
    let fx = fixture_en();
    // Once the pointer has been over the world, the cell it was on before counts as a new one.
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let (col, row) = find(&draw_on(&mut ui, &fx, 80, 24), "resume");
    ui.handle(at(col, row));
    assert_eq!(ui.cursor_hint(), Cursor::Hand);
    ui.handle_hit(Hit::World, |col, row| Pointer::Move { col, row });
    assert_eq!(ui.cursor_hint(), Cursor::Arrow);
    ui.handle(at(col, row));
    assert_eq!(
        ui.cursor_hint(),
        Cursor::Hand,
        "the same cell is recomputed"
    );
    // Closing a modal drops the hover and the hand.
    ui.handle(UiAction::Back);
    assert_eq!(ui.cursor_hint(), Cursor::Arrow, "closed");
    // Opening one does too, and the next move on the same cell finds the new modal's row.
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let (col, row) = find(&draw_on(&mut ui, &fx, 80, 24), "quit");
    ui.handle(at(col, row));
    assert_eq!(ui.cursor_hint(), Cursor::Hand);
    ui.open(Panel::QuitConfirm);
    assert_eq!(ui.cursor_hint(), Cursor::Arrow, "opened");
    draw_on(&mut ui, &fx, 80, 24);
    ui.handle(at(col, row));
    assert_eq!(
        ui.cursor_hint(),
        Cursor::Hand,
        "the new row under the pointer"
    );
    // The wheel scrolls a list only when the pointer is known to be inside it.
    let mut ui = Ui::new();
    let items: Vec<Item> = (0..40)
        .map(|i| Item::choice(Label::Text(format!("row {i}")), Act::Close, 'x'))
        .collect();
    ui.open_prompt(rimedelve_ui::keys::MENU_TITLE, None, items, 0);
    let lines = draw_on(&mut ui, &fx, 80, 24);
    ui.handle(UiAction::Pointer(Pointer::Wheel { dy: 5 }));
    assert!(
        draw_on(&mut ui, &fx, 80, 24)
            .iter()
            .any(|l| l.contains("row 0")),
        "no pointer seen yet: the wheel does nothing"
    );
    let (col, row) = find(&lines, "row 3");
    ui.handle(at(col, row));
    ui.handle(UiAction::Pointer(Pointer::Leave));
    ui.handle(UiAction::Pointer(Pointer::Wheel { dy: 5 }));
    assert!(
        draw_on(&mut ui, &fx, 80, 24)
            .iter()
            .any(|l| l.contains("row 0")),
        "the pointer left: the wheel does nothing"
    );
}

#[test]
fn a_modal_over_the_world_can_be_hit_through_the_world_rectangle() {
    let fx = fixture_en();
    let grid = ui_grid((1280, 800), 1, None);
    let (cw, ch) = grid.cell_px();
    let world = PxRect {
        x: 0,
        y: 0,
        w: 1280,
        h: 696,
    };
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let lines = draw_on(&mut ui, &fx, grid.cols, grid.rows);
    let (col, row) = find(&lines, "resume");
    let px = (
        i32::try_from(u32::from(col) * cw + 1).expect("px"),
        i32::try_from(u32::from(row) * ch + 1).expect("px"),
    );
    // The menu is centred on the grid, over the world: the plain rectangle hides it.
    assert_eq!(pointer_cell(px, &grid, world), Hit::World);
    let hit = pointer_cell(px, &grid, ui.world_rect(world));
    assert_eq!(hit, Hit::Ui(col, row));
    ui.handle_hit(hit, |col, row| Pointer::Down {
        col,
        row,
        button: Button::Left,
    });
    let out = ui.handle_hit(hit, |col, row| Pointer::Up {
        col,
        row,
        button: Button::Left,
    });
    assert_eq!(out, vec![UiIntent::Resume]);
    // With no modal open the world is the world again.
    assert_eq!(ui.world_rect(world), world);
    assert_eq!(pointer_cell(px, &grid, ui.world_rect(world)), Hit::World);
}

#[test]
fn a_short_grid_keeps_an_option_and_never_activates_one_it_did_not_draw() {
    // A long body in the test locale on grids from 1 to 12 rows.
    let table = format!("{}prompt.long = {}\n", fixture("xx.txt"), "雪".repeat(300));
    let (plural, wrap) = (fixture("plural-other-only.txt"), fixture("wrap-cjk.txt"));
    let fx = Fixture {
        strings: Strings::load(
            &[
                ("xx.txt", table.as_str()),
                ("plural-other-only.txt", plural.as_str()),
                ("wrap-cjk.txt", wrap.as_str()),
            ],
            "xx",
        )
        .expect("the locale loads"),
        atlas: atlas_cjk(),
    };
    let yes = fx
        .strings
        .get(rimedelve_ui::keys::PROMPT_YES, &rimedelve_ui::Args::new());
    for rows in 1..=12u16 {
        let mut ui = Ui::new();
        let items = vec![
            Item::choice(
                Label::Key(rimedelve_ui::keys::PROMPT_YES, rimedelve_ui::Args::new()),
                Act::Intent(UiIntent::Quit),
                'y',
            ),
            Item::choice(
                Label::Key(rimedelve_ui::keys::PROMPT_NO, rimedelve_ui::Args::new()),
                Act::Close,
                'n',
            ),
        ];
        ui.open_prompt(
            rimedelve_ui::keys::PROMPT_QUIT_TITLE,
            Some("prompt.long"),
            items,
            0,
        );
        let lines = draw_on(&mut ui, &fx, 40, rows);
        let shown = lines.iter().any(|l| l.contains(&yes));
        if rows >= 3 {
            assert!(
                shown,
                "{rows} rows: an option is visible\n{}",
                lines.join("\n")
            );
        }
        let by_key = ui.handle(UiAction::Confirm);
        let by_hot_key = ui.handle(UiAction::Char('y'));
        for intents in [by_key, by_hot_key] {
            assert!(
                intents.is_empty() || shown,
                "{rows} rows: chose an option that was not drawn"
            );
        }
    }
}

#[test]
fn every_pointer_action_has_a_key_route() {
    let fx = fixture_en();
    // A row gives, by focus and Confirm, what its click gives. Each panel stands with the rows to
    // check and the length of its list, which is the most focus moves a search by keys needs.
    for (panel, rows, list_len) in [
        (Panel::Menu, ["resume", "quit"], 4),
        (Panel::QuitConfirm, ["yes", "no"], 2),
    ] {
        for needle in rows {
            let mut by_mouse = Ui::new();
            by_mouse.open(panel);
            let (_, lines) = draw(&mut by_mouse, &fx);
            let (col, row) = find(&lines, needle);
            let clicked = click(&mut by_mouse, col, row);

            let mut by_key = Ui::new();
            by_key.open(panel);
            // Move the focus by keys to the row (at most once round the list), then confirm.
            for _ in 0..list_len {
                if focused_row(&draw(&mut by_key, &fx).1).contains(needle) {
                    break;
                }
                by_key.handle(UiAction::Down);
            }
            assert!(
                focused_row(&draw(&mut by_key, &fx).1).contains(needle),
                "{panel:?}: focus reached {needle}"
            );
            let keyed = by_key.handle(UiAction::Confirm);
            assert_eq!(clicked, keyed, "{panel:?} row {needle}: the same intents");
            assert_eq!(
                by_mouse.open_panels(),
                by_key.open_panels(),
                "{panel:?} row {needle}: the same panels"
            );
        }
    }
    // The HUD's menu and log buttons have a key route here: `Open`. The key for the thermal button
    // is in the client's key map.
    let mut ui = Ui::new();
    ui.handle(UiAction::Open(Panel::Menu));
    assert_eq!(ui.open_panels(), [Panel::Menu]);
    ui.handle(UiAction::Back);
    ui.handle(UiAction::Open(Panel::Log));
    assert_eq!(ui.open_panels(), [Panel::Log]);
}

#[test]
fn the_message_log_keeps_the_last_lines_and_the_log_modal_shows_them() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.push_messages((0..100).map(|i| format!("message {i}")));
    let kept: Vec<&str> = ui.message_log().collect();
    assert_eq!(kept.len(), LOG_LINES);
    assert_eq!(kept[0], "message 36");
    assert_eq!(kept[LOG_LINES - 1], "message 99");
    ui.open(Panel::Log);
    let (_, lines) = draw(&mut ui, &fx);
    assert!(
        lines.iter().any(|l| l.contains("message 99")),
        "it opens on the newest lines"
    );
    assert!(!lines.iter().any(|l| l.contains("message 36")));
    // Up scrolls to the older lines, and the wheel does too.
    for _ in 0..60 {
        ui.handle(UiAction::Up);
    }
    let (_, lines) = draw(&mut ui, &fx);
    assert!(lines.iter().any(|l| l.contains("message 36")));
    assert_eq!(ui.handle(UiAction::Confirm), vec![]);
    assert!(!ui.blocks_game(), "confirm closes the log");
    // An empty log says so.
    let mut empty = Ui::new();
    empty.open(Panel::Log);
    assert!(
        draw(&mut empty, &fx)
            .1
            .iter()
            .any(|l| l.contains("nothing has happened yet"))
    );
}
