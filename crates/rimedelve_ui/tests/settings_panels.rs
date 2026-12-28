//! The settings panel, the key panel and the key conflict prompt.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::UiAtlas;
use rimedelve_ui::cell::UiBuffer;
use rimedelve_ui::gallery::Env;
use rimedelve_ui::input::{
    Button, Cursor, Panel, Pointer, SettingsIntent, Step, UiAction, UiEvent, UiIntent,
};
use rimedelve_ui::keys;
use rimedelve_ui::text::Strings;
use rimedelve_ui::ui::Ui;
use rimedelve_ui::views::{ConflictView, KeyRowView, KeysView, SettingsView};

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

fn draw(ui: &mut Ui, fx: &Fixture) -> Vec<String> {
    draw_on(ui, fx, 80, 24)
}

/// The text of the row that contains `needle` (the frame's edges and the marker trimmed).
fn row_with(lines: &[String], needle: &str) -> String {
    lines
        .iter()
        .find(|l| l.contains(needle))
        .map(|l| {
            l.trim_matches(|c| c == '|' || c == ' ')
                .trim_start_matches(['>', '*', '#', ' '])
                .to_string()
        })
        .unwrap_or_else(|| panic!("{needle:?} is not on the screen:\n{}", lines.join("\n")))
}

fn focused_row(lines: &[String]) -> String {
    lines
        .iter()
        .find(|l| l.contains("> "))
        .map(|l| {
            l.trim_matches(|c| c == '|' || c == ' ')
                .trim_start_matches("> ")
                .to_string()
        })
        .unwrap_or_default()
}

fn cell_of(lines: &[String], needle: &str) -> (u16, u16) {
    for (row, line) in lines.iter().enumerate() {
        if let Some(byte) = line.find(needle) {
            return (line[..byte].chars().count() as u16, row as u16);
        }
    }
    panic!("{needle:?} is not on the screen:\n{}", lines.join("\n"));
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

fn settings() -> SettingsView {
    SettingsView {
        text_size: None,
        text_size_max: 2,
    }
}

fn key_rows() -> KeysView {
    KeysView {
        rows: vec![
            KeyRowView {
                action: keys::KEYS_ACTION_MOVE_UP,
                keys: "W, up".to_string(),
            },
            KeyRowView {
                action: keys::KEYS_ACTION_WAIT,
                keys: "space".to_string(),
            },
            KeyRowView {
                action: keys::KEYS_ACTION_OPEN_MENU,
                keys: "esc".to_string(),
            },
        ],
    }
}

fn open_settings(ui: &mut Ui) {
    ui.set_settings_view(settings());
    ui.set_keys_view(key_rows());
    ui.open(Panel::Menu);
    ui.handle(UiAction::Down);
    assert_eq!(ui.handle(UiAction::Confirm), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::Settings]);
}

#[test]
fn the_menu_has_a_settings_row_between_resume_and_quit() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    ui.open(Panel::Menu);
    let lines = draw(&mut ui, &fx);
    let (resume, settings, quit) = (
        cell_of(&lines, "resume").1,
        cell_of(&lines, "settings").1,
        cell_of(&lines, "quit").1,
    );
    assert!(resume < settings && settings < quit, "{lines:?}");
    // Quit is a row of the menu too, and it asks before it quits.
    ui.handle(UiAction::Char('q'));
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::QuitConfirm]);
}

#[test]
fn the_settings_panel_shows_the_view_and_follows_it() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    let lines = draw(&mut ui, &fx);
    for text in ["text size auto", "keys", "back"] {
        assert_eq!(row_with(&lines, text), text, "{lines:?}");
    }
    // A new view is drawn at once, and the focus stays where it was.
    ui.handle(UiAction::Down);
    let view = SettingsView {
        text_size: Some(2),
        text_size_max: 2,
    };
    ui.set_settings_view(view);
    let lines = draw(&mut ui, &fx);
    assert_eq!(focused_row(&lines), "keys");
    assert_eq!(row_with(&lines, "text size"), "text size 2");
}

#[test]
fn a_value_row_moves_by_left_right_enter_and_a_click_and_nothing_else_does() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    draw(&mut ui, &fx);
    let change = |step| UiIntent::Settings(SettingsIntent::TextSize(step));
    assert_eq!(ui.handle(UiAction::Left), vec![change(Step::Down)]);
    assert_eq!(ui.handle(UiAction::Right), vec![change(Step::Up)]);
    assert_eq!(ui.handle(UiAction::Confirm), vec![change(Step::Cycle)]);

    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "text size");
    assert_eq!(click(&mut ui, col, row), vec![change(Step::Cycle)]);
    let (col, row) = cell_of(&lines, "keys");
    ui.handle(UiAction::Pointer(Pointer::Move { col, row }));
    assert!(ui.handle(UiAction::Left).is_empty());
    assert!(ui.handle(UiAction::Right).is_empty());
}

#[test]
fn every_row_of_the_settings_panel_has_a_key_route_and_a_click_route() {
    let fx = fixture_en();
    let labels = ["text size auto", "keys", "back"];
    for label in labels {
        let mut by_mouse = Ui::new();
        open_settings(&mut by_mouse);
        let lines = draw(&mut by_mouse, &fx);
        let (col, row) = cell_of(&lines, label);
        let clicked = click(&mut by_mouse, col, row);

        let mut by_key = Ui::new();
        open_settings(&mut by_key);
        for _ in 0..labels.len() {
            if focused_row(&draw(&mut by_key, &fx)) == label {
                break;
            }
            by_key.handle(UiAction::Down);
        }
        assert_eq!(focused_row(&draw(&mut by_key, &fx)), label);
        let keyed = by_key.handle(UiAction::Confirm);
        assert_eq!(clicked, keyed, "{label}: the same intents");
        assert_eq!(
            by_mouse.open_panels(),
            by_key.open_panels(),
            "{label}: the same panels"
        );
    }
}

#[test]
fn keys_opens_the_key_panel_and_back_returns_to_the_settings() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    assert_eq!(ui.handle(UiAction::Char('k')), vec![]);
    assert_eq!(
        ui.open_panels(),
        [Panel::Menu, Panel::Settings, Panel::Keys]
    );
    let lines = draw(&mut ui, &fx);
    assert_eq!(row_with(&lines, "move up"), "move up: W, up");
    assert_eq!(row_with(&lines, "wait"), "wait: space");
    assert_eq!(row_with(&lines, "reset"), "reset all keys");
    assert_eq!(ui.handle(UiAction::Char('b')), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::Settings]);
}

#[test]
fn a_row_of_the_key_panel_waits_for_a_key_and_the_same_row_stops_the_wait() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    ui.handle(UiAction::Char('k'));
    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "move up");
    // A click starts the wait on that row: it says so, and no intent is given.
    assert_eq!(click(&mut ui, col, row), vec![]);
    assert_eq!(ui.capturing(), Some(0));
    let lines = draw(&mut ui, &fx);
    assert_eq!(row_with(&lines, "move up"), "move up: press a key");
    // The same row again stops it, and the row says its keys again.
    assert_eq!(click(&mut ui, col, row), vec![]);
    assert_eq!(ui.capturing(), None);
    assert_eq!(row_with(&draw(&mut ui, &fx), "move up"), "move up: W, up");
    // Another row takes the wait over; Enter does what a click does.
    ui.handle(UiAction::Down);
    assert_eq!(ui.handle(UiAction::Confirm), vec![]);
    assert_eq!(ui.capturing(), Some(1));
    let lines = draw(&mut ui, &fx);
    assert_eq!(row_with(&lines, "wait"), "wait: press a key");
    // Back stops the wait and leaves the panel open; the next Back closes it.
    assert_eq!(ui.handle(UiAction::Back), vec![]);
    assert_eq!(ui.capturing(), None);
    assert_eq!(
        ui.open_panels(),
        [Panel::Menu, Panel::Settings, Panel::Keys]
    );
    ui.handle(UiAction::Back);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::Settings]);
}

#[test]
fn closing_the_key_panel_ends_a_wait_and_a_new_view_ends_nothing() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    ui.handle(UiAction::Char('k'));
    ui.handle(UiAction::Confirm);
    assert_eq!(ui.capturing(), Some(0));
    // The client gives the view again when a key press taught it a key's label. The wait goes on.
    ui.set_keys_view(key_rows());
    assert_eq!(ui.capturing(), Some(0));
    assert_eq!(
        row_with(&draw(&mut ui, &fx), "move up"),
        "move up: press a key"
    );
    // A right click is Back in the top modal: it closes the panel and with it the wait.
    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "reset");
    ui.handle(UiAction::Pointer(Pointer::Move { col, row }));
    ui.handle(UiAction::Pointer(Pointer::Down {
        col,
        row,
        button: Button::Right,
    }));
    assert_eq!(ui.capturing(), None);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::Settings]);
}

#[test]
fn the_key_panel_is_fully_clickable() {
    // Click a row, click it again ("press a key"), click Reset, click Back. Reset gives the same
    // intent by its hot key.
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    ui.handle(UiAction::Char('k'));
    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "wait");
    click(&mut ui, col, row);
    assert_eq!(ui.capturing(), Some(1));
    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "press a key");
    click(&mut ui, col, row);
    assert_eq!(ui.capturing(), None);
    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "reset");
    assert_eq!(
        click(&mut ui, col, row),
        vec![UiIntent::Settings(SettingsIntent::ResetKeys)]
    );
    let by_key = {
        let mut other = Ui::new();
        open_settings(&mut other);
        other.handle(UiAction::Char('k'));
        other.handle(UiAction::Char('r'))
    };
    assert_eq!(by_key, vec![UiIntent::Settings(SettingsIntent::ResetKeys)]);
    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "back");
    assert_eq!(click(&mut ui, col, row), vec![]);
    assert_eq!(ui.open_panels(), [Panel::Menu, Panel::Settings]);
}

#[test]
fn the_conflict_prompt_opens_on_keep_and_swap_closes_it_with_its_intent() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    ui.handle(UiAction::Char('k'));
    ui.handle(UiAction::Confirm);
    ui.open_conflict(&ConflictView {
        key: "space".to_string(),
        action: keys::KEYS_ACTION_WAIT,
        can_swap: true,
    });
    // Opening it ends the wait: the prompt is on top of the key panel.
    assert_eq!(ui.capturing(), None);
    assert_eq!(
        ui.open_panels(),
        [
            Panel::Menu,
            Panel::Settings,
            Panel::Keys,
            Panel::KeyConflict
        ]
    );
    let lines = draw(&mut ui, &fx);
    let body = lines.join(" ");
    assert!(body.contains("space already does"), "{lines:?}");
    assert!(body.contains("wait."), "the action is named: {lines:?}");
    assert_eq!(focused_row(&lines), "keep", "focus starts on the safe row");
    // A click on keep gives its answer and closes the prompt.
    let (col, row) = cell_of(&lines, "keep");
    let kept = click(&mut ui, col, row);
    assert_eq!(
        kept,
        vec![UiIntent::Settings(SettingsIntent::Conflict { swap: false })]
    );
    assert_eq!(
        ui.open_panels(),
        [Panel::Menu, Panel::Settings, Panel::Keys],
        "the prompt closed"
    );
    // Swap, by its hot key.
    ui.open_conflict(&ConflictView {
        key: "q".to_string(),
        action: keys::KEYS_ACTION_MOVE_UP,
        can_swap: true,
    });
    assert_eq!(
        ui.handle(UiAction::Char('s')),
        vec![UiIntent::Settings(SettingsIntent::Conflict { swap: true })]
    );
    assert_eq!(
        ui.open_panels(),
        [Panel::Menu, Panel::Settings, Panel::Keys]
    );
    // Back closes the prompt with no answer at all.
    ui.open_conflict(&ConflictView {
        key: "q".to_string(),
        action: keys::KEYS_ACTION_MOVE_UP,
        can_swap: true,
    });
    assert_eq!(ui.handle(UiAction::Back), vec![]);
}

#[test]
fn a_swap_that_cannot_work_is_not_offered_and_the_prompt_says_why() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    ui.handle(UiAction::Char('k'));
    ui.open_conflict(&ConflictView {
        key: "T".to_string(),
        action: keys::KEYS_ACTION_THERMAL,
        can_swap: false,
    });
    let lines = draw(&mut ui, &fx);
    let text = lines.join(" ");
    assert!(text.contains("left with no key"), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("keep")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("swap")), "{lines:?}");
    // The hot key for swap does nothing, and keep still answers.
    assert_eq!(ui.handle(UiAction::Char('s')), vec![]);
    assert_eq!(ui.open_panels().last(), Some(&Panel::KeyConflict));
    assert_eq!(
        ui.handle(UiAction::Confirm),
        vec![UiIntent::Settings(SettingsIntent::Conflict { swap: false })]
    );
}

/// What a double click does: draw, click, draw (the frame between the clicks), click again at the
/// same cell. The second click comes after a `Move` to the cell the pointer is on already, which
/// must not count as the pointer moving.
fn second_click_of(
    ui: &mut Ui,
    fx: &Fixture,
    rows: u16,
    needle: &str,
) -> (Vec<UiIntent>, Vec<UiIntent>) {
    let (col, row) = visible_row(ui, fx, rows, needle);
    ui.handle(UiAction::Pointer(Pointer::Move { col, row }));
    let first = click(ui, col, row);
    draw_on(ui, fx, 80, rows);
    ui.handle(UiAction::Pointer(Pointer::Move { col, row }));
    let second = click(ui, col, row);
    (first, second)
}

/// The cell of the row `needle`, drawn; on a short grid the panel scrolls, so the focus is moved
/// down (a key, not the pointer) until the row is on screen.
fn visible_row(ui: &mut Ui, fx: &Fixture, rows: u16, needle: &str) -> (u16, u16) {
    for _ in 0..24 {
        let lines = draw_on(ui, fx, 80, rows);
        if lines.iter().any(|line| {
            line.trim_matches(|c| c == '|' || c == ' ')
                .trim_start_matches(['>', '*', '#', ' '])
                == needle
        }) {
            return exact_row(&lines, needle);
        }
        ui.handle(UiAction::Down);
    }
    let lines = draw_on(ui, fx, 80, rows);
    exact_row(&lines, needle)
}

/// The cell of the list row whose whole label is `needle`.
fn exact_row(lines: &[String], needle: &str) -> (u16, u16) {
    for (row, line) in lines.iter().enumerate() {
        let inner = line.trim_matches(|c| c == '|' || c == ' ');
        let label = inner.trim_start_matches(['>', '*', '#', ' ']);
        if label == needle {
            let byte = line.rfind(needle).unwrap_or(0);
            return (line[..byte].chars().count() as u16, row as u16);
        }
    }
    panic!("{needle:?} is not a row:\n{}", lines.join("\n"));
}

#[test]
fn a_double_click_on_settings_or_keys_does_not_press_the_row_that_appears_under_it() {
    // The second click of a double click lands on whatever the opened panel has there. A click
    // that pushes a panel drops the next click on that cell until the pointer moves, on every grid
    // height.
    let fx = fixture_en();
    for rows in 8..=41u16 {
        // Menu -> settings.
        let mut ui = Ui::new();
        ui.set_settings_view(settings());
        ui.set_keys_view(key_rows());
        ui.open(Panel::Menu);
        let (first, second) = second_click_of(&mut ui, &fx, rows, "settings");
        assert_eq!(first, vec![], "{rows} rows");
        assert_eq!(
            second,
            vec![],
            "{rows} rows: no write from the second click"
        );
        assert_eq!(
            ui.open_panels(),
            [Panel::Menu, Panel::Settings],
            "{rows} rows: nothing opened or closed by the second click"
        );
        assert_eq!(ui.capturing(), None);
        // Once the pointer has moved, clicks count again: one on "keys" opens the key panel.
        let (col, row) = visible_row(&mut ui, &fx, rows, "keys");
        ui.handle(UiAction::Pointer(Pointer::Move { col: 0, row: 0 }));
        ui.handle(UiAction::Pointer(Pointer::Move { col, row }));
        assert_eq!(click(&mut ui, col, row), vec![], "{rows} rows");
        assert_eq!(
            ui.open_panels(),
            [Panel::Menu, Panel::Settings, Panel::Keys],
            "{rows} rows"
        );
        // The same on the way into the key panel: a double click on "keys" waits for no key.
        let mut ui = Ui::new();
        ui.set_settings_view(settings());
        ui.set_keys_view(key_rows());
        ui.open(Panel::Menu);
        ui.handle(UiAction::Down);
        ui.handle(UiAction::Confirm);
        let (first, second) = second_click_of(&mut ui, &fx, rows, "keys");
        assert_eq!(first, vec![], "{rows} rows");
        assert_eq!(second, vec![], "{rows} rows");
        assert_eq!(ui.capturing(), None, "{rows} rows: no wait for a key");
        assert_eq!(
            ui.open_panels(),
            [Panel::Menu, Panel::Settings, Panel::Keys],
            "{rows} rows"
        );
    }
}

#[test]
fn the_cursor_is_a_hand_over_a_value_row_and_the_events_are_the_usual_ones() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    let lines = draw(&mut ui, &fx);
    let (col, row) = cell_of(&lines, "text size");
    ui.handle(UiAction::Down);
    ui.drain_events();
    ui.handle(UiAction::Pointer(Pointer::Move { col, row }));
    assert_eq!(ui.cursor_hint(), Cursor::Hand);
    assert!(ui.drain_events().contains(&UiEvent::Cursor));
    ui.handle(UiAction::Right);
    assert!(ui.drain_events().contains(&UiEvent::Confirm));
}

#[test]
fn the_panels_keep_every_row_on_80_by_24_and_the_settings_stay_inside_the_grid() {
    let fx = fixture_en();
    let mut ui = Ui::new();
    open_settings(&mut ui);
    let lines = draw(&mut ui, &fx);
    assert_eq!(lines.len(), 24);
    for needle in ["text size", "keys", "back"] {
        assert!(lines.iter().any(|l| l.contains(needle)), "{needle}");
    }
    // The key panel with all fifteen actions: the focus stays on the screen as it moves down.
    let all: Vec<KeyRowView> = [
        keys::KEYS_ACTION_MOVE_UP,
        keys::KEYS_ACTION_MOVE_UP_RIGHT,
        keys::KEYS_ACTION_MOVE_RIGHT,
        keys::KEYS_ACTION_MOVE_DOWN_RIGHT,
        keys::KEYS_ACTION_MOVE_DOWN,
        keys::KEYS_ACTION_MOVE_DOWN_LEFT,
        keys::KEYS_ACTION_MOVE_LEFT,
        keys::KEYS_ACTION_MOVE_UP_LEFT,
        keys::KEYS_ACTION_WAIT,
        keys::KEYS_ACTION_THERMAL,
        keys::KEYS_ACTION_CLIMB,
        keys::KEYS_ACTION_THAW,
        keys::KEYS_ACTION_ZOOM_IN,
        keys::KEYS_ACTION_ZOOM_OUT,
        keys::KEYS_ACTION_OPEN_MENU,
    ]
    .iter()
    .map(|a| KeyRowView {
        action: a,
        keys: "W, up".to_string(),
    })
    .collect();
    ui.set_keys_view(KeysView { rows: all });
    ui.handle(UiAction::Char('k'));
    for _ in 0..16 {
        let lines = draw(&mut ui, &fx);
        assert!(
            !focused_row(&lines).is_empty(),
            "the focus is on the screen"
        );
        ui.handle(UiAction::Down);
    }
}
