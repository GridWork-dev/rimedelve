//! The ruin descent's player lines and panels: the thaw line and its denials, the frozen-party
//! count (a count, never a place), the Extraction panel, the Rescue prompt and their intents. Every
//! state must fit the double-width locale at 106 by 33 and keep its essentials at 80 by 24.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_game::fixtures::{BLOCKROOM, DOORROOM};
use rimedelve_game::{
    Campaign, Command, Content, DescentOptions, FrozenParty, Game, Haul, Outcome, PartyKind, Pos,
    Rules, RunningCost, parse_level, parse_script,
};
use rimedelve_ui::UiAtlas;
use rimedelve_ui::cell::UiBuffer;
use rimedelve_ui::gallery::{Entry, Env, PanelKind, hud_fixture, render};
use rimedelve_ui::gallery_ruin::{extraction_fixture, rescue_fixture};
use rimedelve_ui::input::{Button, Pointer, UiAction, UiEvent, UiIntent};
use rimedelve_ui::layout::Rect;
use rimedelve_ui::panels::hud::{HUD_ROWS, draw_hud};
use rimedelve_ui::panels::ruin::{RuinIntent, open_extraction, open_rescue};
use rimedelve_ui::pseudo::{PSEUDO_TAG, pseudo_wide};
use rimedelve_ui::text::{Strings, full_width};
use rimedelve_ui::ui::Ui;
use rimedelve_ui::views::{ThawKind, hud, rescue};

// ---- scenarios -----------------------------------------------------------------------------

/// A ruin descent on the one-floor fixture `text` after `script`.
fn ruin_after(text: &str, script: &str) -> Game {
    let mut game = Game::ruin_descent(
        parse_level(text).expect("the fixture parses"),
        Rules::standard().expect("the standard rules"),
        PartyKind::Villagers,
        &rimedelve_game::Opened::default(),
    )
    .expect("the ruin descends");
    for command in parse_script(script) {
        let _ = game.apply(command);
    }
    game
}

fn texts(game: &Game, strings: &Strings) -> Vec<String> {
    hud(game, game.rules())
        .messages
        .iter()
        .map(|m| m.text(strings))
        .collect()
}

/// The corridor of the rescue scenarios: the entrance, the party's start, a long dark run.
const CORRIDOR: &str = "##############\n#E@..........#\n##############\n";

/// The marker's cell, near the far end of the corridor: where the first party froze.
const FELL: Pos = Pos { x: 11, y: 1, z: 0 };

/// A campaign that holds one frozen villager party near the far end of the corridor, and the start
/// of a new descent by volunteers, who have never been there. The villagers froze in descent 1 and
/// two descents have finished since, so leaving them has cost three workers for two descents.
fn second_descent() -> (Game, RunningCost) {
    second_descent_with_marker_at(FELL)
}

/// [`second_descent`] with the frozen party at `marker` (a cell of the corridor).
fn second_descent_with_marker_at(marker: Pos) -> (Game, RunningCost) {
    let rules = Rules::standard().expect("the standard rules");
    let level = parse_level(CORRIDOR).expect("the corridor parses");
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    campaign.pool.home = campaign.pool.start - 3;
    campaign.pool.frozen = 3;
    campaign.ruin.frozen.push(FrozenParty {
        id: campaign.ruin.next_frozen,
        kind: PartyKind::Villagers,
        pos: marker,
        haul: Haul::default(),
        since: 1,
        pending: None,
    });
    campaign.ruin.next_frozen += 1;
    campaign.ruin.descents = 3;
    let cost = campaign.running_cost();
    assert_eq!((cost.workers_frozen, cost.descents), (3, 2));
    let second = campaign
        .begin_descent(&content, PartyKind::Volunteers, DescentOptions::default())
        .expect("the second descent begins");
    (second, cost)
}

// ---- the thaw line --------------------------------------------------------------------------

#[test]
fn the_thaw_line_names_what_f_would_thaw_and_its_price_then_says_the_door_melts() {
    let strings = Strings::english();
    let sealed = ruin_after(DOORROOM, "cddd");
    let view = hud(&sealed, sealed.rules());
    let line = view.ruin.thaw.expect("a sealed door is in reach");
    assert_eq!((line.kind, line.price), (ThawKind::Door, 6));
    assert!(
        texts(&sealed, &strings).contains(&"f thaws the door (6)".to_string()),
        "{:?}",
        texts(&sealed, &strings)
    );
    let melted = ruin_after(DOORROOM, "cdddf");
    assert!(
        texts(&melted, &strings).contains(&"the door melts".to_string()),
        "a lit control: {:?}",
        texts(&melted, &strings)
    );
    let block = ruin_after(BLOCKROOM, "ddd");
    assert!(texts(&block, &strings).contains(&"f thaws the ice block (6)".to_string()));
    assert_eq!(
        hud(&block, block.rules()).ruin.thaw.map(|t| t.kind),
        Some(ThawKind::IceBlock)
    );
}

#[test]
fn the_thaw_line_names_the_key_the_client_passes() {
    let strings = Strings::english();
    let game = ruin_after(DOORROOM, "cddd");
    let view = rimedelve_ui::views::hud_with(&game, game.rules(), "x");
    let lines: Vec<String> = view.messages.iter().map(|m| m.text(&strings)).collect();
    assert!(
        lines.contains(&"x thaws the door (6)".to_string()),
        "{lines:?}"
    );
}

#[test]
fn a_denied_thaw_says_why_and_never_what_is_in_the_dark() {
    let strings = Strings::english();
    // The torch cannot pay: wait it down to under the door's 6.
    let mut game = ruin_after(DOORROOM, "cddd");
    while game.torch() >= 6 {
        let _ = game.apply(Command::Wait);
        assert_eq!(game.outcome(), Outcome::Ongoing);
    }
    let _ = game.apply(Command::Thaw);
    let lines = texts(&game, &strings);
    assert_eq!(lines[0], "not enough torch to thaw (6 needed)", "{lines:?}");
    // Nothing in reach: one answer, the same whatever the cell beside the party holds.
    let mut empty = ruin_after(DOORROOM, "");
    let _ = empty.apply(Command::Thaw);
    assert_eq!(texts(&empty, &strings), ["nothing to thaw in sight"]);
    // The denial is gone with the next command that does something.
    let _ = empty.apply(Command::Wait);
    assert!(texts(&empty, &strings).is_empty());
}

#[test]
fn nothing_is_said_of_a_thaw_once_the_descent_is_over() {
    let mut game = ruin_after(DOORROOM, "cddd");
    while game.outcome() == Outcome::Ongoing {
        let _ = game.apply(Command::Wait);
    }
    let view = hud(&game, game.rules());
    assert_eq!(view.ruin.thaw, None);
    assert_eq!(view.ruin.frozen_parties, 0);
    assert!(!view.ruin.at_entrance);
}

// ---- the frozen-party count: a count, not a place ---------------------------------

#[test]
fn an_unseen_frozen_party_is_counted_and_never_placed() {
    let (game, cost) = second_descent();
    assert_eq!(game.markers().len(), 1);
    assert_eq!(game.markers()[0].pos, FELL);
    assert!(!game.seen(FELL), "the marker lies in the dark, unseen");
    let view = hud(&game, game.rules());
    // The count is there ...
    assert_eq!(view.ruin.frozen_parties, 1);
    let strings = Strings::english();
    let atlas = atlas_en();
    let mut ui = Ui::new();
    let mut buf = UiBuffer::new(80, HUD_ROWS);
    ui.begin_frame();
    draw_hud(
        &mut ui,
        &mut buf,
        &Env {
            strings: &strings,
            atlas: &atlas,
        },
        Rect::new(0, 0, 80, HUD_ROWS),
        &view,
    );
    let text = buf.to_text(&atlas);
    assert!(text.contains("frozen parties: 1"), "{text}");
    // ... and no place: the thaw line is empty, the rescue and thaw buttons are off, and the
    // view-models carry no coordinate field at all.
    assert_eq!(view.ruin.thaw, None);
    assert!(
        !text.contains("[rescue]") && !text.contains("[thaw]"),
        "{text}"
    );
    let debug = format!("{:?}", view.ruin);
    for field in ["pos", "x:", "y:", "z:", "cell"] {
        assert!(!debug.contains(field), "{field} in {debug}");
    }
    assert!(
        rescue(&game, Some(cost)).is_none(),
        "no prompt for an unseen party"
    );
    let rescue_debug = format!("{:?}", {
        let mut near = game;
        for command in parse_script("dddddddd") {
            let _ = near.apply(command);
        }
        rescue(&near, Some(cost)).expect("the prompt, once the party is beside it")
    });
    for field in ["pos", "x:", "y:", "z:", "cell"] {
        assert!(!rescue_debug.contains(field), "{field} in {rescue_debug}");
    }
}

#[test]
fn a_thaw_target_is_named_only_where_the_cell_is_seen() {
    let (mut game, cost) = second_descent();
    let mut named = 0;
    for step in 0..9 {
        let view = hud(&game, game.rules());
        let (here, _) = game.party();
        let beside = here.x.abs_diff(FELL.x) + here.y.abs_diff(FELL.y) <= 1;
        match view.ruin.thaw {
            Some(line) => {
                named += 1;
                assert_eq!(line.kind, ThawKind::Party);
                assert!(beside, "step {step}: named while not beside the marker");
                assert!(
                    game.seen(FELL),
                    "step {step}: named while the cell is unseen"
                );
                assert!(rescue(&game, Some(cost)).is_some());
            }
            None => {
                assert!(
                    !beside || !game.seen(FELL),
                    "step {step}: beside a seen marker and nothing named"
                );
                assert!(rescue(&game, Some(cost)).is_none(), "step {step}");
            }
        }
        // The count does not move with where the party is.
        assert_eq!(view.ruin.frozen_parties, 1, "step {step}");
        let _ = game.apply(Command::Move(rimedelve_game::Compass::E));
    }
    assert!(
        named >= 1,
        "the marker was named once the party stood beside it"
    );
}

/// Waits the torch out where the party stands (the cold costs a little each action; the party
/// lives), so everything it has not seen yet stays in the dark.
fn wait_the_torch_out(game: &mut Game) {
    for _ in 0..400 {
        if game.torch() == 0 {
            break;
        }
        let _ = game.apply(Command::Wait);
    }
    assert_eq!(game.torch(), 0, "the torch burned out");
    assert_eq!(game.outcome(), Outcome::Ongoing, "the party is still alive");
}

/// The HUD of `game` as text on an 80 wide grid.
fn hud_text(game: &Game) -> String {
    let strings = Strings::english();
    let atlas = atlas_en();
    let mut ui = Ui::new();
    let mut buf = UiBuffer::new(80, HUD_ROWS);
    ui.begin_frame();
    draw_hud(
        &mut ui,
        &mut buf,
        &Env {
            strings: &strings,
            atlas: &atlas,
        },
        Rect::new(0, 0, 80, HUD_ROWS),
        &hud(game, game.rules()),
    );
    buf.to_text(&atlas)
}

/// The torch is out, so the party walks in the dark and comes to stand beside a target it has
/// never seen. The target is in reach but unseen, so nothing is named, no button shows, the prompt
/// does not open, and a thaw says "nothing to thaw in sight", never what is in the dark. The lit
/// control, the same walk with the torch on, names the target.
#[test]
fn in_the_dark_beside_an_unseen_frozen_party_nothing_is_named_and_the_count_stays() {
    let strings = Strings::english();
    let (mut lit, cost) = second_descent();
    for command in parse_script("dddddddd") {
        let _ = lit.apply(command);
    }
    assert!(lit.seen(FELL));
    assert_eq!(
        hud(&lit, lit.rules()).ruin.thaw.map(|t| t.kind),
        Some(ThawKind::Party),
        "the lit control names the party"
    );

    let (mut game, cost2) = second_descent();
    assert_eq!(cost, cost2);
    wait_the_torch_out(&mut game);
    for command in parse_script("dddddddd") {
        let _ = game.apply(command);
    }
    assert_eq!(game.outcome(), Outcome::Ongoing);
    let (here, _) = game.party();
    assert_eq!((here.x, here.y), (FELL.x - 1, FELL.y), "beside the marker");
    assert!(
        !game.seen(FELL),
        "the marker is in reach and still unseen: the case under test"
    );
    let view = hud(&game, game.rules());
    assert_eq!(view.ruin.thaw, None);
    assert_eq!(
        view.ruin.frozen_parties, 1,
        "the count does not need a sight"
    );
    assert!(rescue(&game, Some(cost)).is_none());
    let text = hud_text(&game);
    assert!(text.contains("frozen parties: 1"), "{text}");
    assert!(
        !text.contains("[rescue]") && !text.contains("[thaw]") && !text.contains("thaws"),
        "{text}"
    );
    let _ = game.apply(Command::Thaw);
    let lines = texts(&game, &strings);
    // The denial comes first; the cold of the walk in the dark is the only other line.
    assert_eq!(lines[0], "nothing to thaw in sight", "{lines:?}");
    assert!(
        lines[1..].iter().all(|l| l.starts_with("cold bites")),
        "a denied thaw says nothing of what is there: {lines:?}"
    );
}

/// The own-cell case: the party walks onto the marker's cell in the dark. The torch is out, so
/// nothing relights the cell it stands on, and it is still unseen: the marker under the party is
/// not a target either (the own-cell `seen` guard of `Game::thaw_target`). A door cannot be stood
/// on while it is sealed, so there is no door case.
#[test]
fn in_the_dark_on_an_unseen_frozen_party_nothing_is_named() {
    let strings = Strings::english();
    // A nearer marker than FELL: the cold of a long walk in the dark would freeze the party first.
    let marker = Pos { x: 8, y: 1, z: 0 };
    let (mut game, cost) = second_descent_with_marker_at(marker);
    wait_the_torch_out(&mut game);
    for command in parse_script("dddddd") {
        let _ = game.apply(command);
    }
    assert_eq!(game.outcome(), Outcome::Ongoing);
    assert_eq!(game.party().0, marker, "standing on the marker's cell");
    assert!(
        !game.seen(marker),
        "the cell under the party is unseen: the case under test"
    );
    let view = hud(&game, game.rules());
    assert_eq!(view.ruin.thaw, None);
    assert_eq!(view.ruin.frozen_parties, 1);
    assert!(rescue(&game, Some(cost)).is_none());
    let text = hud_text(&game);
    assert!(
        !text.contains("[rescue]") && !text.contains("[thaw]") && !text.contains("thaws"),
        "{text}"
    );
    let _ = game.apply(Command::Thaw);
    let lines = texts(&game, &strings);
    assert_eq!(lines[0], "nothing to thaw in sight", "{lines:?}");
    // Only the cold of the walk in the dark is left: its bites, and a member that went down.
    assert!(
        lines[1..]
            .iter()
            .all(|l| l.starts_with("cold bites") || l.ends_with(" is down")),
        "{lines:?}"
    );
}

/// The same for a sealed door: beside it, in the dark, with the cell never seen.
#[test]
fn in_the_dark_beside_an_unseen_door_nothing_is_named() {
    let strings = Strings::english();
    let door = Pos { x: 6, y: 2, z: 0 };
    let lit = ruin_after(DOORROOM, "cddd");
    assert!(lit.seen(door));
    assert_eq!(
        hud(&lit, lit.rules()).ruin.thaw.map(|t| t.kind),
        Some(ThawKind::Door),
        "the lit control names the door"
    );

    let mut game = ruin_after(DOORROOM, "");
    wait_the_torch_out(&mut game);
    for command in parse_script("cddd") {
        let _ = game.apply(command);
    }
    assert_eq!(game.party().0, Pos { x: 5, y: 2, z: 0 }, "beside the door");
    assert!(!game.seen(door), "the door is in reach and still unseen");
    assert_eq!(hud(&game, game.rules()).ruin.thaw, None);
    assert!(!hud_text(&game).contains("thaws"));
    let _ = game.apply(Command::Thaw);
    let lines = texts(&game, &strings);
    assert_eq!(lines[0], "nothing to thaw in sight", "{lines:?}");
    assert!(
        lines[1..].iter().all(|l| l.starts_with("cold bites")),
        "{lines:?}"
    );
}

#[test]
fn the_rescue_view_carries_the_price_the_torch_and_the_running_cost() {
    let (mut game, cost) = second_descent();
    for command in parse_script("dddddddd") {
        let _ = game.apply(command);
    }
    let view = rescue(&game, Some(cost)).expect("beside the frozen party");
    assert_eq!(view.price, 30, "a quarter of the 120 torch");
    assert_eq!(view.torch, i64::from(game.torch()));
    assert_eq!(view.frozen_parties, 1);
    let skip = view.cost.expect("three villagers off the jobs");
    assert_eq!(skip.workers, 3);
    assert_eq!(skip.descents, i64::from(cost.descents));
    // No campaign: no cost line. No frozen workers: none either.
    assert_eq!(rescue(&game, None).expect("prompt").cost, None);
    let none = RunningCost {
        workers_frozen: 0,
        descents: 0,
    };
    assert_eq!(rescue(&game, Some(none)).expect("prompt").cost, None);
    // The thawed party comes home when the rescuers climb out, so it no longer counts as frozen.
    let _ = game.apply(Command::Thaw);
    let after = hud(&game, game.rules());
    assert_eq!(after.ruin.frozen_parties, 0);
    let strings = Strings::english();
    let lines: Vec<String> = after.messages.iter().map(|m| m.text(&strings)).collect();
    assert!(
        lines.contains(&"the frozen party thaws: home when you climb out".to_string()),
        "{lines:?}"
    );
}

// ---- fits: pseudo-wide at 106 by 33, the essentials at 80 by 24 ----------------------------

fn pseudo_world() -> (Strings, UiAtlas) {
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
    (strings, atlas_cjk())
}

fn entry(panel: PanelKind, fixture: &str, locale: &str, window: (u32, u32)) -> Entry {
    Entry {
        name: format!("{panel:?}-{fixture}-{locale}"),
        panel,
        fixture: fixture.to_string(),
        locale: locale.to_string(),
        window,
    }
}

/// The text frame of an entry. A wide glyph prints once in it, so a full-width text can be searched
/// for as it is.
fn frame_text(entry: &Entry, strings: &Strings, atlas: &UiAtlas) -> String {
    let buf = render(entry, &Env { strings, atlas }).expect("the entry renders");
    assert_eq!(buf.tofu_count(), 0, "{}: tofu", entry.name);
    buf.to_text(atlas)
}

/// The labels of the rows a player can choose. `climb out` is also the Extraction panel's title, so
/// these are found as a row of the list (a marker, then the whole label inside the frame), never as
/// a substring of the frame.
const ACTION_ROWS: [&str; 4] = ["stay", "climb out", "skip", "thaw (30)"];

/// Whether a row of `text` is a list row whose whole label is `label`: the frame's sides, the
/// focus marker (`>`, `*`, `#` or a space) and the padding are not part of it.
fn has_row(text: &str, label: &str) -> bool {
    text.lines().any(|line| {
        let inner = line.trim().trim_matches('|').trim();
        inner.trim_start_matches(['>', '*', '#', ' ']).trim_end() == label
    })
}

/// The essential facts of each panel state, in English.
fn essentials(panel: PanelKind, fixture: &str) -> Vec<&'static str> {
    match (panel, fixture) {
        (PanelKind::Extraction, "at-entrance") => vec![
            "you are at the entrance",
            "fuel caches in hand 2",
            "relics in hand 1",
            "stay",
            "climb out",
        ],
        (PanelKind::Extraction, "empty") => {
            vec![
                "you are at the entrance",
                "nothing in hand",
                "stay",
                "climb out",
            ]
        }
        (PanelKind::Extraction, "away") => vec![
            "steps home 14",
            "fuel caches in hand 1",
            "climb at the entrance only",
            "stay",
            "climb out",
        ],
        (PanelKind::Extraction, "no-way") => {
            vec![
                "no way home from here",
                "relics in hand 1",
                "stay",
                "climb out",
            ]
        }
        (PanelKind::Rescue, "affordable") => vec![
            "a frozen party is within reach",
            "thawing costs 30 torch, you have 90",
            "skipping costs nothing now",
            "3 workers stay off the jobs",
            "frozen for 2 descents",
            "skip",
            "thaw (30)",
        ],
        (PanelKind::Rescue, "short") => vec![
            "thawing costs 30 torch, you have 17",
            "not enough torch to thaw (30 needed)",
            "6 workers stay off the jobs",
            "frozen for 1 descent",
            "skip",
            "thaw (30)",
        ],
        (PanelKind::Rescue, "first") => vec!["3 workers stay off the jobs", "skip", "thaw (30)"],
        (PanelKind::Rescue, "no-campaign") => vec![
            "thawing costs 30 torch, you have 60",
            "skipping costs nothing now",
            "skip",
            "thaw (30)",
        ],
        other => panic!("no essentials for {other:?}"),
    }
}

const PANELS: [(PanelKind, &[&str]); 2] = [
    (
        PanelKind::Extraction,
        &["at-entrance", "empty", "away", "no-way"],
    ),
    (
        PanelKind::Rescue,
        &["affordable", "short", "first", "no-campaign"],
    ),
];

#[test]
fn every_ruin_panel_keeps_its_essentials_at_80_by_24_in_english() {
    let strings = Strings::english();
    let atlas = atlas_en();
    for (panel, fixtures) in PANELS {
        for fixture in fixtures {
            let e = entry(panel, fixture, "en", (960, 576));
            let text = frame_text(&e, &strings, &atlas);
            for fact in essentials(panel, fixture) {
                let found = if ACTION_ROWS.contains(&fact) {
                    has_row(&text, fact)
                } else {
                    text.contains(fact)
                };
                assert!(found, "{}: {fact:?} in\n{text}", e.name);
            }
        }
    }
}

#[test]
fn every_ruin_panel_fits_pseudo_wide_at_106_by_33_and_keeps_its_essentials_at_80_by_24() {
    let (strings, atlas) = pseudo_world();
    let wide = |s: &str| -> String { s.chars().map(full_width).collect() };
    for window in [(1280, 800), (960, 576)] {
        for (panel, fixtures) in PANELS {
            for fixture in fixtures {
                let e = entry(panel, fixture, "pw", window);
                let text = frame_text(&e, &strings, &atlas);
                for fact in essentials(panel, fixture) {
                    let found = if ACTION_ROWS.contains(&fact) {
                        has_row(&text, &wide(fact))
                    } else {
                        text.contains(&wide(fact))
                    };
                    assert!(found, "{} at {window:?}: {fact:?} in\n{text}", e.name);
                }
            }
        }
    }
    assert_eq!(strings.miss_count(), 0, "{:?}", strings.missed_keys());
}

#[test]
fn the_ruin_hud_states_fit_pseudo_wide_and_keep_the_thaw_line_and_the_aim_when_narrow() {
    let (strings, atlas) = pseudo_world();
    let wide = |s: &str| -> String { s.chars().map(full_width).collect() };
    // At 106 columns the busiest row holds the aim and the whole thaw line, doubled.
    let e = entry(PanelKind::Hud, "ruin-busy", "pw", (1280, 800));
    let text = frame_text(&e, &strings, &atlas);
    assert!(
        text.contains(&wide("f thaws the frozen party (30)")),
        "{text}"
    );
    assert!(text.contains(&wide("aims at you")), "{text}");
    assert!(text.contains(&wide("torch 30")), "{text}");
    // At 80 columns the aim comes first and keeps its place, and a thaw line with no aim before it
    // fits whole. The status row keeps the torch and the flags and drops the frozen-party count.
    let e = entry(PanelKind::Hud, "ruin-busy", "pw", (960, 576));
    let text = frame_text(&e, &strings, &atlas);
    assert!(text.contains(&wide("aims at you")), "{text}");
    assert!(text.contains(&wide("torch 30")), "{text}");
    assert!(text.contains(&wide("THERMAL")), "{text}");
    for fixture in ["thaw-party", "thaw-denied", "thaw-door"] {
        let e = entry(PanelKind::Hud, fixture, "pw", (960, 576));
        let text = frame_text(&e, &strings, &atlas);
        let fact = if fixture == "thaw-denied" {
            "not enough torch to thaw (30 needed)"
        } else if fixture == "thaw-door" {
            "f thaws the door (6)"
        } else {
            "f thaws the frozen party (30)"
        };
        assert!(text.contains(&wide(fact)), "{fixture}: {text}");
    }
    // In English the whole of it fits at 80, and narrower the aim and the thaw line stay.
    let strings = Strings::english();
    let atlas = atlas_en();
    let view = hud_fixture("ruin-busy").expect("fixture");
    for cols in [106u16, 80, 60] {
        let mut ui = Ui::new();
        let mut buf = UiBuffer::new(cols, HUD_ROWS);
        ui.begin_frame();
        draw_hud(
            &mut ui,
            &mut buf,
            &Env {
                strings: &strings,
                atlas: &atlas,
            },
            Rect::new(0, 0, cols, HUD_ROWS),
            &view,
        );
        let text = buf.to_text(&atlas);
        let rows: Vec<&str> = text.lines().collect();
        assert!(rows[2].contains("aims at you"), "{cols}: {:?}", rows[2]);
        assert!(
            rows[2].contains("f thaws the frozen party (30)"),
            "{cols}: {:?}",
            rows[2]
        );
        assert!(rows[0].contains("THERMAL"), "{cols}: {:?}", rows[0]);
        assert!(rows[0].contains("torch 30"), "{cols}: {:?}", rows[0]);
        if cols >= 80 {
            assert!(
                rows[0].contains("frozen parties: 3"),
                "{cols}: {:?}",
                rows[0]
            );
        }
    }
}

#[test]
fn every_ruin_fixture_is_in_the_gallery_file() {
    let gallery = read_root("tests/ui/gallery.txt");
    let mut names: Vec<&str> = vec![
        "thaw-door",
        "thaw-ice-block",
        "thaw-party",
        "thaw-denied",
        "thaw-nothing",
        "at-entrance",
        "ruin-world",
        "ruin-busy",
    ];
    for (_, fixtures) in PANELS {
        names.extend(fixtures.iter());
    }
    for name in names {
        assert!(
            gallery
                .lines()
                .any(|l| l.split('|').nth(2).is_some_and(|f| f.trim() == name)),
            "the gallery has no entry for the state {name}"
        );
    }
    for fixture in ["at-entrance", "empty", "away", "no-way"] {
        assert!(extraction_fixture(fixture).is_some());
    }
    for fixture in ["affordable", "short", "first", "no-campaign"] {
        assert!(rescue_fixture(fixture).is_some());
    }
    assert!(extraction_fixture("nope").is_none() && rescue_fixture("nope").is_none());
}

// ---- intents --------------------------------------------------------------------------------

fn open_with_extraction(name: &str) -> (Ui, UiBuffer, Strings, UiAtlas) {
    let strings = Strings::english();
    let atlas = atlas_en();
    let mut ui = Ui::new();
    open_extraction(&mut ui, &extraction_fixture(name).expect("fixture"));
    let mut buf = UiBuffer::new(80, 24);
    ui.begin_frame();
    ui.draw(
        &Env {
            strings: &strings,
            atlas: &atlas,
        },
        &mut buf,
    );
    (ui, buf, strings, atlas)
}

fn open_with_rescue(name: &str) -> Ui {
    let strings = Strings::english();
    let atlas = atlas_en();
    let mut ui = Ui::new();
    open_rescue(&mut ui, &rescue_fixture(name).expect("fixture"));
    let mut buf = UiBuffer::new(80, 24);
    ui.begin_frame();
    ui.draw(
        &Env {
            strings: &strings,
            atlas: &atlas,
        },
        &mut buf,
    );
    ui
}

#[test]
fn the_extraction_panel_opens_on_stay_and_climbs_only_on_a_chosen_row() {
    // Opening it changes nothing in the game and stops the clock.
    let (mut ui, ..) = open_with_extraction("at-entrance");
    assert!(ui.blocks_game() && ui.pauses_clock());
    // A stray Confirm stays.
    assert_eq!(ui.handle(UiAction::Confirm), vec![]);
    assert!(!ui.blocks_game());
    // Down then Confirm climbs, and the panel is closed behind it.
    let (mut ui, ..) = open_with_extraction("at-entrance");
    ui.handle(UiAction::Down);
    assert_eq!(
        ui.handle(UiAction::Confirm),
        vec![UiIntent::Ruin(RuinIntent::Climb)]
    );
    assert!(!ui.blocks_game());
    // The hot key is the game's own key for the command.
    let (mut ui, ..) = open_with_extraction("at-entrance");
    assert_eq!(
        ui.handle(UiAction::Char('u')),
        vec![UiIntent::Ruin(RuinIntent::Climb)]
    );
    // Back closes with no intent.
    let (mut ui, ..) = open_with_extraction("at-entrance");
    assert_eq!(ui.handle(UiAction::Back), vec![]);
    assert!(!ui.blocks_game());
}

#[test]
fn climbing_away_from_the_entrance_is_a_disabled_row_that_gives_deny_and_no_intent() {
    for state in ["away", "no-way"] {
        let (mut ui, ..) = open_with_extraction(state);
        ui.drain_events();
        ui.handle(UiAction::Down);
        assert_eq!(ui.handle(UiAction::Confirm), vec![], "{state}");
        assert!(
            ui.blocks_game(),
            "{state}: a denied row leaves the panel open"
        );
        assert!(ui.drain_events().contains(&UiEvent::Deny), "{state}");
        assert_eq!(ui.handle(UiAction::Char('u')), vec![], "{state}");
    }
}

#[test]
fn the_rescue_prompt_opens_on_skip_and_thaws_only_on_a_chosen_row() {
    let mut ui = open_with_rescue("affordable");
    assert!(ui.blocks_game() && ui.pauses_clock());
    // A stray Confirm skips, which is free: the intent changes nothing in the game.
    assert_eq!(
        ui.handle(UiAction::Confirm),
        vec![UiIntent::Ruin(RuinIntent::Skip)]
    );
    assert!(!ui.blocks_game());
    let mut ui = open_with_rescue("affordable");
    ui.handle(UiAction::Down);
    assert_eq!(
        ui.handle(UiAction::Confirm),
        vec![UiIntent::Ruin(RuinIntent::Thaw)]
    );
    let mut ui = open_with_rescue("affordable");
    assert_eq!(
        ui.handle(UiAction::Char('f')),
        vec![UiIntent::Ruin(RuinIntent::Thaw)]
    );
}

#[test]
fn a_thaw_the_torch_cannot_pay_is_a_disabled_row() {
    let mut ui = open_with_rescue("short");
    ui.drain_events();
    ui.handle(UiAction::Down);
    assert_eq!(ui.handle(UiAction::Confirm), vec![]);
    assert!(ui.drain_events().contains(&UiEvent::Deny));
    assert_eq!(ui.handle(UiAction::Char('f')), vec![]);
    assert!(ui.blocks_game());
}

#[test]
fn the_hud_context_buttons_answer_the_pointer_with_intents() {
    let strings = Strings::english();
    let atlas = atlas_en();
    let env = Env {
        strings: &strings,
        atlas: &atlas,
    };
    let click = |ui: &mut Ui, col: u16, row: u16| {
        let mut out = ui.handle(UiAction::Pointer(Pointer::Down {
            col,
            row,
            button: Button::Left,
        }));
        out.extend(ui.handle(UiAction::Pointer(Pointer::Up {
            col,
            row,
            button: Button::Left,
        })));
        out
    };
    for (fixture, label, intent) in [
        ("at-entrance", "climb", RuinIntent::OpenExtraction),
        ("thaw-party", "rescue", RuinIntent::OpenRescue),
        ("thaw-door", "thaw", RuinIntent::Thaw),
        ("thaw-ice-block", "thaw", RuinIntent::Thaw),
    ] {
        let view = hud_fixture(fixture).expect("fixture");
        let mut ui = Ui::new();
        let mut buf = UiBuffer::new(80, 24);
        ui.begin_frame();
        draw_hud(
            &mut ui,
            &mut buf,
            &env,
            Rect::new(0, 20, 80, HUD_ROWS),
            &view,
        );
        let text = buf.to_text(&atlas);
        let line = text.lines().nth(23).expect("the button row");
        assert!(line.contains(&format!("[{label}]")), "{fixture}: {line:?}");
        // The three that are always there keep their place.
        assert!(
            line.starts_with("[menu] [log] [thermal]"),
            "{fixture}: {line:?}"
        );
        let col = u16::try_from(line.find(&format!("[{label}]")).unwrap() + 1).unwrap();
        assert_eq!(
            click(&mut ui, col, 23),
            vec![UiIntent::Ruin(intent)],
            "{fixture}"
        );
        assert!(!ui.blocks_game(), "{fixture}: the client opens the panel");
    }
    // Where nothing applies there is no button.
    for fixture in ["start", "fight", "thaw-nothing", "ruin-world"] {
        let view = hud_fixture(fixture).expect("fixture");
        let mut ui = Ui::new();
        let mut buf = UiBuffer::new(80, 24);
        ui.begin_frame();
        draw_hud(
            &mut ui,
            &mut buf,
            &env,
            Rect::new(0, 20, 80, HUD_ROWS),
            &view,
        );
        let text = buf.to_text(&atlas);
        let line = text.lines().nth(23).expect("the button row");
        for label in ["[climb]", "[thaw]", "[rescue]"] {
            assert!(!line.contains(label), "{fixture}: {line:?}");
        }
    }
}

#[test]
fn the_buttons_follow_the_game() {
    // DOORROOM puts the exit two cells east of the start. On it the climb button shows; one step
    // short of it, and once the descent is over, it does not.
    let start = ruin_after(DOORROOM, "");
    assert!(!hud(&start, start.rules()).ruin.at_entrance);
    let near = ruin_after(DOORROOM, "d");
    assert!(!hud(&near, near.rules()).ruin.at_entrance);
    let mut exit = ruin_after(DOORROOM, "dd");
    assert_eq!(exit.steps_home(), Some(0));
    assert!(hud(&exit, exit.rules()).ruin.at_entrance);
    let _ = exit.apply(Command::Climb);
    assert_eq!(exit.outcome(), Outcome::Extracted);
    assert!(
        !hud(&exit, exit.rules()).ruin.at_entrance,
        "the descent is over"
    );
}
