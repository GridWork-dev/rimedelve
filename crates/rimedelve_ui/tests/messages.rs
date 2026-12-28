//! The messages in `en.txt` use the same words as the text rows of `rimedelve_render::panel_lines`.
//! Each kind of fight event is checked against its sentence, and a long seeded play-through of the
//! proving level gives the same message row from both at every step. The ruin's messages follow,
//! with the rule that a change in the dark is not announced.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_game::{
    Compass, Event, Game, HitSource, Outcome, PROVING_LEVEL, Role, ThermalDenial, parse_level,
    parse_script,
};
use rimedelve_render::panel_lines;
use rimedelve_ui::Strings;
use rimedelve_ui::messages::{denial_message, event_message, last_messages, role_key};

fn proving() -> Game {
    Game::new(parse_level(PROVING_LEVEL).expect("the proving level parses")).expect("a game")
}

fn row_from_table(game: &Game, strings: &Strings) -> String {
    last_messages(game)
        .iter()
        .map(|m| m.text(strings))
        .collect::<Vec<_>>()
        .join(" | ")
}

#[test]
fn the_fight_events_use_the_words_of_the_text_rows() {
    let strings = Strings::english();
    let game = proving();
    let rules = game.rules();
    let names: Vec<&str> = rules.enemies.iter().map(|k| k.name.as_str()).collect();
    assert!(names.len() >= 3, "the rules name the enemies: {names:?}");
    let (husk, spitter) = (0u8, 1u8);
    let (husk_name, spitter_name) = (names[0], names[1]);
    let say = |e: Event| event_message(rules, &e).map(|m| m.text(&strings));
    // Each expectation is the sentence that `rimedelve_render::panel` writes, spelled out.
    assert_eq!(
        say(Event::Attacked {
            id: 1,
            kind: husk,
            damage: 2,
            left: 3
        }),
        Some(format!("you hit {husk_name} -2 (3 left)"))
    );
    assert_eq!(
        say(Event::EnemyDied {
            id: 1,
            kind: husk,
            x: 0,
            y: 0,
            z: 0
        }),
        Some(format!("{husk_name} dies"))
    );
    assert_eq!(
        say(Event::EnemyNoticed {
            id: 1,
            kind: spitter
        }),
        Some(format!("{spitter_name} notices you"))
    );
    assert_eq!(
        say(Event::EnemyAimed {
            id: 1,
            kind: spitter
        }),
        Some(format!("{spitter_name} aims at you"))
    );
    assert_eq!(
        say(Event::AimBroken {
            id: 1,
            kind: spitter
        }),
        Some(format!("{spitter_name} loses its aim"))
    );
    for (role, name) in [
        (Role::Guard, "Guard"),
        (Role::Scout, "Scout"),
        (Role::Torchbearer, "Torchbearer"),
    ] {
        assert_eq!(
            say(Event::PartyHit {
                by: HitSource::Enemy { id: 1, kind: husk },
                member: role,
                damage: 3,
                left: 4
            }),
            Some(format!("{husk_name} hits {name} -3"))
        );
        assert_eq!(
            say(Event::PartyHit {
                by: HitSource::Shot {
                    id: 1,
                    kind: spitter
                },
                member: role,
                damage: 2,
                left: 4
            }),
            Some(format!("{spitter_name} spits at {name} -2"))
        );
        assert_eq!(
            say(Event::PartyHit {
                by: HitSource::Cold,
                member: role,
                damage: 1,
                left: 4
            }),
            Some(format!("cold bites {name} -1"))
        );
        assert_eq!(
            say(Event::MemberDown { member: role }),
            Some(format!("{name} is down"))
        );
        assert_eq!(
            strings.get(role_key(role), &rimedelve_ui::Args::new()),
            name,
            "{role:?}"
        );
    }
    assert_eq!(say(Event::TorchOut), Some("the torch is out".to_string()));
    assert_eq!(
        say(Event::DescentEnded {
            outcome: Outcome::Extracted,
            x: 3,
            y: 1,
            z: 0
        }),
        Some("climbed out".to_string())
    );
    assert_eq!(
        say(Event::DescentEnded {
            outcome: Outcome::Frozen,
            x: 3,
            y: 1,
            z: 0
        }),
        Some("the party freezes".to_string())
    );
    assert_eq!(
        say(Event::DescentEnded {
            outcome: Outcome::Ongoing,
            x: 0,
            y: 0,
            z: 0
        }),
        None
    );
    assert_eq!(
        denial_message(ThermalDenial::TorchOut).text(&strings),
        "no thermal sight: torch out"
    );
    assert_eq!(
        denial_message(ThermalDenial::NoScout).text(&strings),
        "no thermal sight: no Scout"
    );
    // These events have no message.
    assert_eq!(say(Event::Blocked), None);
    assert_eq!(say(Event::TorchBurned { spent: 1, left: 9 }), None);
    assert_eq!(say(Event::ThermalSet { on: true }), None);
    assert_eq!(
        say(Event::Moved {
            x: 1,
            y: 1,
            z: 0,
            facing: Compass::N
        }),
        None
    );
    // The Spitter's aim is an aim warning; the others are not.
    assert!(
        event_message(
            rules,
            &Event::EnemyAimed {
                id: 1,
                kind: spitter
            }
        )
        .expect("message")
        .aim
    );
    assert!(
        !event_message(
            rules,
            &Event::EnemyNoticed {
                id: 1,
                kind: spitter
            }
        )
        .expect("message")
        .aim
    );
    // An enemy kind the rules do not have still reads "enemy".
    assert_eq!(
        say(Event::EnemyDied {
            id: 1,
            kind: 200,
            x: 0,
            y: 0,
            z: 0
        }),
        Some("enemy dies".to_string())
    );
}

#[test]
fn a_seeded_play_through_gives_the_same_message_row_at_every_step() {
    let strings = Strings::english();
    let letters: Vec<char> = "wasdqezc..t".chars().collect();
    let mut rng = Lcg(0x0ff1ce);
    let mut seen_events = std::collections::BTreeSet::new();
    let mut compared = 0;
    for _ in 0..60 {
        let mut game = proving();
        let script: String = (0..90)
            .map(|_| letters[rng.below(letters.len() as u64) as usize])
            .collect();
        for cmd in parse_script(&script) {
            let _ = game.apply(cmd);
            let old = panel_lines(&game)[2].clone();
            let new = row_from_table(&game, &strings);
            assert_eq!(new, old, "after {cmd:?} in script {script}");
            for e in game.last_events() {
                let name = format!("{e:?}");
                let kind = name.split([' ', '{', '(']).next().unwrap_or("").to_string();
                seen_events.insert(kind);
            }
            compared += 1;
            if game.outcome() != Outcome::Ongoing {
                break;
            }
        }
    }
    assert!(compared > 1000, "{compared} steps compared");
    // The plays must reach many kinds of event, or the comparison would prove little.
    let kinds = seen_events.len();
    assert!(kinds >= 8, "the plays produced {kinds} kinds of event");
}

// ---- the ruin's world messages, and the light ----------------------------------------------
//
// The door, water, ice and thaw lines live in `ruin_event_message`, which asks the game whether
// the cell is lit now. `event_message` has no game to ask, so it returns `None` for these events: a
// function that cannot see the light must never announce them. These tests check both functions in
// the dark, and the same events in a lit cell as the control.

/// The hall after the party walked to the trigger and back, so that the light of its torch no
/// longer reaches the water at (9, 1).
fn hall_in_the_dark() -> Game {
    use rimedelve_game::fixtures::HALL;
    use rimedelve_game::{Opened, PartyKind, Rules};
    let mut game = Game::ruin_descent(
        parse_level(HALL).expect("the hall parses"),
        Rules::standard().expect("the standard rules"),
        PartyKind::Villagers,
        &Opened::default(),
    )
    .expect("the hall descends");
    for cmd in parse_script("ddddaaaa") {
        let _ = game.apply(cmd);
    }
    game
}

/// Every event about a door, water, an ice block or a frozen party, in the cell `(x, y, z)`.
fn placed_events(x: u16, y: u16, z: u16) -> Vec<Event> {
    use rimedelve_game::ThawTarget;
    vec![
        Event::DoorSealed { x, y, z },
        Event::DoorMelted { x, y, z },
        Event::WaterFroze { x, y, z },
        Event::WaterThawed { x, y, z },
        Event::Thawed {
            target: ThawTarget::Door { x, y, z },
        },
        Event::Thawed {
            target: ThawTarget::IceBlock { x, y, z },
        },
        Event::Thawed {
            target: ThawTarget::Party { x, y, z },
        },
    ]
}

#[test]
fn ruin_changes_out_of_the_light_are_silent_and_in_the_light_are_said() {
    use rimedelve_ui::messages::{Denials, messages_after, ruin_event_message};
    let strings = Strings::english();
    let game = hall_in_the_dark();
    let say = |events: &[Event]| -> Vec<String> {
        messages_after(&game, events, Denials::default())
            .iter()
            .map(|m| m.text(&strings))
            .collect()
    };
    let water = rimedelve_game::Pos { x: 9, y: 1, z: 0 };
    assert_eq!(game.sim().light(water), 0, "the water is in the dark");
    // Out of the light every change is silent, except the player's own thaw.
    for event in placed_events(water.x, water.y, water.z) {
        // A `Thawed` in a command's events is the player's own thaw, on a cell they had seen when
        // they chose it, so it is said whatever the light is after it (a thaw paid with the last
        // torch relights nothing). `ruin_event_message` does not know the command and keeps the
        // light filter for it.
        let own = matches!(event, Event::Thawed { .. });
        if own {
            let want: &[&str] = match event {
                Event::Thawed {
                    target: rimedelve_game::ThawTarget::IceBlock { .. },
                } => &["the ice block melts"],
                Event::Thawed {
                    target: rimedelve_game::ThawTarget::Party { .. },
                } => &["the frozen party thaws: home when you climb out"],
                _ => &[],
            };
            assert_eq!(say(&[event]), want, "{event:?}");
        } else {
            assert!(
                say(&[event]).is_empty(),
                "announced out of the light: {event:?}"
            );
        }
        assert!(ruin_event_message(&game, &event).is_none(), "{event:?}");
        assert!(
            event_message(game.rules(), &event).is_none(),
            "the function that cannot see the light must stay silent: {event:?}"
        );
    }
    // The lit control: the party's own cell is lit, and each event now says its line (a thawed
    // door says nothing of its own: the door's melting is the `DoorMelted` that goes with it).
    let (here, _) = game.party();
    assert!(game.sim().light(here) > 0, "the party's cell is lit");
    let lit: Vec<Vec<String>> = placed_events(here.x, here.y, here.z)
        .iter()
        .map(|e| say(std::slice::from_ref(e)))
        .collect();
    let expect: [&[&str]; 7] = [
        &["a door seals"],
        &["the door melts"],
        &["water freezes"],
        &["ice melts"],
        &[],
        &["the ice block melts"],
        &["the frozen party thaws: home when you climb out"],
    ];
    for (got, want) in lit.iter().zip(expect) {
        assert_eq!(got.as_slice(), want);
    }
    // An event with no cell is told wherever the party stands.
    let boiler = say(&[Event::BoilerCut]);
    assert_eq!(boiler, ["the boiler is cut"]);
    // The Spitter's aim is the opposite case: named even though its source is dark, and no light
    // filter stands in front of it.
    let aim = say(&[Event::EnemyAimed { id: 1, kind: 1 }]);
    assert_eq!(aim.len(), 1);
    assert!(aim[0].ends_with("aims at you"), "{aim:?}");
}

#[test]
fn the_water_that_freezes_out_of_the_light_is_not_in_the_hud_row() {
    let strings = Strings::english();
    let mut game = hall_in_the_dark();
    let water = rimedelve_game::Pos { x: 9, y: 1, z: 0 };
    assert!(
        game.seen(water),
        "it was seen once, while the boiler burned"
    );
    let mut froze = false;
    for _ in 0..40 {
        let _ = game.apply(rimedelve_game::Command::Wait);
        if game
            .last_events()
            .iter()
            .any(|e| matches!(e, Event::WaterFroze { x: 9, .. }))
        {
            froze = true;
            let row = row_from_table(&game, &strings);
            assert!(
                !row.to_lowercase().contains("water"),
                "the freezing was announced out of the light: {row:?}"
            );
            break;
        }
    }
    assert!(froze, "the water froze while the party waited");
}

/// The player's own thaw is announced even when it was paid with the last torch and the cell it
/// opened is dark afterwards. The target was seen when it was chosen, so the line reveals nothing.
/// Every other change of the ruin in the dark stays silent.
#[test]
fn a_thaw_paid_with_the_last_torch_is_announced_and_the_filter_stands_for_the_rest() {
    use rimedelve_game::fixtures::DOORROOM;
    use rimedelve_game::{Command, Opened, PartyKind, Pos, Rules};
    use rimedelve_ui::messages::{Denials, messages_after};
    let strings = Strings::english();
    let mut game = Game::ruin_descent(
        parse_level(DOORROOM).expect("the fixture parses"),
        Rules::standard().expect("the standard rules"),
        PartyKind::Villagers,
        &Opened::default(),
    )
    .expect("the ruin descends");
    for cmd in parse_script("cddd") {
        let _ = game.apply(cmd);
    }
    while game.torch() > 6 {
        let _ = game.apply(Command::Wait);
    }
    assert_eq!(game.torch(), 6, "exactly the door's price");
    let door = Pos { x: 6, y: 2, z: 0 };
    let events = game.apply(Command::Thaw);
    assert_eq!(game.torch(), 0, "the thaw took the last torch");
    assert!(
        events.iter().any(|e| matches!(e, Event::DoorMelted { .. })),
        "{events:?}"
    );
    assert_eq!(
        game.sim().light(door),
        0,
        "the cell is dark now: the case under test"
    );
    let hud: Vec<String> = rimedelve_ui::messages::last_messages(&game)
        .iter()
        .map(|m| m.text(&strings))
        .collect();
    assert!(hud.contains(&"the door melts".to_string()), "{hud:?}");
    let log: Vec<String> = messages_after(&game, &events, Denials::default())
        .iter()
        .map(|m| m.text(&strings))
        .collect();
    assert!(log.contains(&"the door melts".to_string()), "{log:?}");

    // Every other change in the dark stays silent, even beside the player's own thaw: the water and
    // a second door say nothing, and the ice block the player thawed is announced.
    let dark = hall_in_the_dark();
    let water = Pos { x: 9, y: 1, z: 0 };
    assert_eq!(dark.sim().light(water), 0);
    let events = [
        Event::Thawed {
            target: rimedelve_game::ThawTarget::IceBlock {
                x: water.x,
                y: water.y,
                z: water.z,
            },
        },
        Event::WaterThawed {
            x: water.x,
            y: water.y,
            z: water.z,
        },
        Event::DoorMelted { x: 8, y: 1, z: 0 },
    ];
    let said: Vec<String> = messages_after(&dark, &events, Denials::default())
        .iter()
        .map(|m| m.text(&strings))
        .collect();
    assert_eq!(said, ["the ice block melts"]);
}
