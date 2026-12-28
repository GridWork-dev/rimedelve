//! The client's side of a ruin descent's panels. The HUD's climb and rescue buttons open the
//! Extraction panel and the Rescue prompt, and their "climb out" and "thaw" rows send the commands
//! the script letters `u` and `f` stand for (`Climb` and `Thaw`); a skip is no command.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use super::*;
use rimedelve_game::fixtures::DOORROOM;
use rimedelve_game::{
    Campaign, Content, DescentOptions, FrozenParty, Haul, Opened, Outcome, PartyKind, Pos, Rules,
    parse_level, parse_script,
};
use rimedelve_ui::input::Panel;

const CELL: CellSize = CellSize { w: 8, h: 16 };
const WINDOW: (u32, u32) = (1280, 800);

fn ruin_after(script: &str) -> Game {
    let mut game = Game::ruin_descent(
        parse_level(DOORROOM).expect("the fixture parses"),
        Rules::standard().expect("the standard rules"),
        PartyKind::Villagers,
        &Opened::default(),
    )
    .expect("the ruin descends");
    for command in parse_script(script) {
        let _ = game.apply(command);
    }
    game
}

/// A descent whose party starts beside a frozen villager party (in the next cell to the east).
fn beside_a_frozen_party() -> Game {
    let rules = Rules::standard().expect("the standard rules");
    let level = parse_level("##########\n#E@......#\n##########\n").expect("the corridor parses");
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
        pos: Pos { x: 3, y: 1, z: 0 },
        haul: Haul::default(),
        since: 1,
        pending: None,
    });
    campaign.ruin.next_frozen += 1;
    campaign.ruin.descents = 2;
    campaign
        .begin_descent(&content, PartyKind::Volunteers, DescentOptions::default())
        .expect("the descent begins")
}

/// The pixel in the middle of the cell where `needle` first starts on the UI's text.
fn px_of(session: &UiSession, frame: &Frame, needle: &str) -> (i32, i32) {
    let text = frame.ui.to_text(&session.host.atlas);
    let (row, line) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains(needle))
        .expect("the text is on the screen");
    let col = line[..line.find(needle).expect("found")].chars().count();
    let (cw, ch) = frame.grid.cell_px();
    (
        i32::try_from(col as u32 * cw + cw / 2).expect("px"),
        i32::try_from(row as u32 * ch + ch / 2).expect("px"),
    )
}

fn click(session: &mut UiSession, px: (i32, i32)) -> Vec<UiIntent> {
    session.pointer_moved(px);
    let mut out = session.button(Button::Left, true);
    out.extend(session.button(Button::Left, false));
    out
}

fn key_intents(session: &mut UiSession, name: &str) -> Vec<UiIntent> {
    match session.route_key(name, false, false) {
        KeyRoute::Ui(intents) => intents,
        other => panic!("{name}: expected the UI's key, got {other:?}"),
    }
}

#[test]
fn the_ruin_intents_are_the_commands_the_script_grammar_names() {
    assert_eq!(
        effects(&[UiIntent::Ruin(RuinIntent::Climb)]),
        [Effect::Command(Command::Climb)]
    );
    assert_eq!(
        effects(&[UiIntent::Ruin(RuinIntent::Thaw)]),
        [Effect::Command(Command::Thaw)]
    );
    // The commands are the ones `u` and `f` mean in a script, so a click and a key do the same.
    assert_eq!(parse_script("u"), [Command::Climb]);
    assert_eq!(parse_script("f"), [Command::Thaw]);
    // A skip is free and changes nothing; the Open intents are answered by the session.
    assert!(
        effects(&[
            UiIntent::Ruin(RuinIntent::Skip),
            UiIntent::Ruin(RuinIntent::OpenExtraction),
            UiIntent::Ruin(RuinIntent::OpenRescue),
        ])
        .is_empty()
    );
}

#[test]
fn the_climb_button_opens_the_extraction_panel_and_its_row_climbs_out() {
    let mut game = ruin_after("dd");
    let mut session = UiSession::new();
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let at = px_of(&session, &frame, "[climb]");
    // The click opens the panel and no intent reaches the caller.
    assert_eq!(click(&mut session, at), vec![]);
    assert!(session.blocks_game() && session.pauses_clock());
    assert_eq!(session.open_panels(), [Panel::Prompt]);
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let text = frame.ui.to_text(&session.host.atlas);
    assert!(text.contains("you are at the entrance"), "{text}");
    // The first row, stay, is the one focused: a stray Enter closes the panel and climbs nothing.
    let mut stray = UiSession::new();
    let frame = stray.frame(&game, WINDOW, 1, CELL);
    let at = px_of(&stray, &frame, "[climb]");
    click(&mut stray, at);
    stray.frame(&game, WINDOW, 1, CELL);
    assert_eq!(key_intents(&mut stray, "Enter"), vec![]);
    assert!(!stray.blocks_game());
    // Down and Enter choose "climb out": the intent is `Climb`, and the game ends extracted.
    assert_eq!(key_intents(&mut session, "ArrowDown"), vec![]);
    let intents = key_intents(&mut session, "Enter");
    assert_eq!(intents, vec![UiIntent::Ruin(RuinIntent::Climb)]);
    assert!(!session.blocks_game(), "the chosen row closed the panel");
    for effect in effects(&intents) {
        let Effect::Command(command) = effect else {
            panic!("a command expected");
        };
        let events = game.apply(command);
        session.note_command(&game, command, &events);
    }
    assert_eq!(game.outcome(), Outcome::Extracted);
}

#[test]
fn the_rescue_button_opens_the_prompt_skip_sends_nothing_and_f_thaws() {
    let mut game = beside_a_frozen_party();
    let mut session = UiSession::new();
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let text = frame.ui.to_text(&session.host.atlas);
    assert!(text.contains("f thaws the frozen party (30)"), "{text}");
    assert!(text.contains("frozen parties: 1"), "{text}");
    let at = px_of(&session, &frame, "[rescue]");
    assert_eq!(click(&mut session, at), vec![]);
    assert_eq!(session.open_panels(), [Panel::Prompt]);
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let text = frame.ui.to_text(&session.host.atlas);
    assert!(text.contains("a frozen party is within reach"), "{text}");
    assert!(text.contains("thawing costs 30 torch"), "{text}");
    // The session knows the game and no campaign, so there is no running-cost line.
    assert!(!text.contains("off the jobs"), "{text}");
    // Enter on the first row is a skip: an intent and no command. The panel closes and the game is
    // as it was.
    let intents = key_intents(&mut session, "Enter");
    assert_eq!(intents, vec![UiIntent::Ruin(RuinIntent::Skip)]);
    assert!(effects(&intents).is_empty());
    assert!(!session.blocks_game());
    assert_eq!(game.outcome(), Outcome::Ongoing);
    // Open it again; `f` is the thaw row's hot key and sends the thaw.
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let at = px_of(&session, &frame, "[rescue]");
    click(&mut session, at);
    session.frame(&game, WINDOW, 1, CELL);
    let intents = key_intents(&mut session, "f");
    assert_eq!(intents, vec![UiIntent::Ruin(RuinIntent::Thaw)]);
    for effect in effects(&intents) {
        let Effect::Command(command) = effect else {
            panic!("a command expected");
        };
        let events = game.apply(command);
        session.note_command(&game, command, &events);
    }
    let log = session.log();
    assert!(
        log.iter()
            .any(|l| l == "the frozen party thaws: home when you climb out"),
        "{log:?}"
    );
    // The frozen party is claimed now: the HUD no longer counts it or offers the button.
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let text = frame.ui.to_text(&session.host.atlas);
    assert!(!text.contains("frozen parties"), "{text}");
    assert!(!text.contains("[rescue]"), "{text}");
}

/// The pointer works on the last frame's layout, and a command can come between that frame and the
/// click. The party really walks off, the click lands on the button of the old frame, and nothing
/// opens and nothing is sent.
#[test]
fn a_click_after_the_party_walked_off_opens_nothing_and_sends_nothing() {
    // The climb button: on the entrance, then one step west of it.
    let mut game = ruin_after("dd");
    let mut session = UiSession::new();
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let at = px_of(&session, &frame, "[climb]");
    let command = Command::Move(rimedelve_game::Compass::W);
    let events = game.apply(command);
    session.note_command(&game, command, &events);
    assert_ne!(game.steps_home(), Some(0), "the party left the entrance");
    assert_eq!(click(&mut session, at), vec![]);
    assert!(!session.blocks_game(), "no panel for the old position");
    // The thaw button: beside the door, then back one step.
    let mut game = ruin_after("cddd");
    let mut session = UiSession::new();
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let at = px_of(&session, &frame, "[thaw]");
    let command = Command::Move(rimedelve_game::Compass::W);
    let events = game.apply(command);
    session.note_command(&game, command, &events);
    assert!(game.thaw_target().is_none(), "no door in reach any more");
    assert_eq!(
        click(&mut session, at),
        vec![],
        "no thaw is sent for the old position"
    );
    // The rescue button: beside the frozen party, then one step away.
    let mut game = beside_a_frozen_party();
    let mut session = UiSession::new();
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let at = px_of(&session, &frame, "[rescue]");
    let command = Command::Move(rimedelve_game::Compass::W);
    let events = game.apply(command);
    session.note_command(&game, command, &events);
    assert!(game.thaw_target().is_none(), "the party is out of reach");
    assert_eq!(click(&mut session, at), vec![]);
    assert!(!session.blocks_game(), "no prompt for the old position");
    // Control: with no step in between, the same click on the same frame does its work.
    let game = ruin_after("cddd");
    let mut session = UiSession::new();
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let at = px_of(&session, &frame, "[thaw]");
    assert_eq!(
        click(&mut session, at),
        vec![UiIntent::Ruin(RuinIntent::Thaw)]
    );
}

#[test]
fn a_thaw_and_its_denial_are_in_the_scroll_back() {
    let mut game = ruin_after("cddd");
    let mut session = UiSession::new();
    let events = game.apply(Command::Thaw);
    session.note_command(&game, Command::Thaw, &events);
    assert!(session.log().contains(&"the door melts".to_string()));
    // A thaw with nothing in reach says why, and the denial is not repeated by a later command.
    let events = game.apply(Command::Thaw);
    session.note_command(&game, Command::Thaw, &events);
    assert_eq!(
        session.log().last().map(String::as_str),
        Some("nothing to thaw in sight")
    );
    let events = game.apply(Command::Wait);
    session.note_command(&game, Command::Wait, &events);
    let count = session
        .log()
        .iter()
        .filter(|l| l.as_str() == "nothing to thaw in sight")
        .count();
    assert_eq!(count, 1);
}

/// The HUD's thaw hint names the key the player bound to Thaw, not a fixed `f`.
#[test]
fn rebinding_thaw_changes_the_hint() {
    let game = beside_a_frozen_party();
    let mut session = UiSession::new();
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let text = frame.ui.to_text(&session.host.atlas);
    assert!(text.contains("f thaws the frozen party (30)"), "{text}");
    let mut settings = rimedelve_save::settings::Settings::default();
    settings.set_binding("thaw", &["KeyG"]).expect("a binding");
    session.load_settings(&settings);
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let text = frame.ui.to_text(&session.host.atlas);
    assert!(text.contains("g thaws the frozen party (30)"), "{text}");
    assert!(!text.contains("f thaws"), "{text}");
    // Back to the default: the hint is `f` again.
    session.load_settings(&rimedelve_save::settings::Settings::default());
    let frame = session.frame(&game, WINDOW, 1, CELL);
    let text = frame.ui.to_text(&session.host.atlas);
    assert!(text.contains("f thaws the frozen party (30)"), "{text}");
}
