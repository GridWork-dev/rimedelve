//! The three panel rows as text, for a frame that has no UI layer over it.
//!
//! Row 1 is the torch, the tick and the sim hash with the state flags. Row 2 is the three members,
//! the workers at home and the steps home. Row 3 is, in this order: the reason for a denied
//! thermal toggle, climb or thaw (until the next command), the name of what `f` would thaw now,
//! what the last action did (one message per event) and how many villager parties lie frozen.
//!
//! [`panel_lines`] gives the full rows; [`panel_lines_fit`] gives the rows for a grid `cols` wide
//! and gives up the least important parts first, so what the player must not miss survives a
//! narrow grid: the state flags (`THERMAL`, `VOLUNTEERS`, `EXTRACTED`, `FROZEN`) on row 1,
//! `home n/m` on row 2 and the Spitter's aim on row 3.

use rimedelve_game::{
    Event, Game, HitSource, Item, Outcome, PartyKind, Pos, Role, ThawDenial, ThawTarget,
    ThermalDenial,
};

/// The three rows for the state `game` is in now, with nothing given up.
pub fn panel_lines(game: &Game) -> [String; 3] {
    panel_lines_fit(game, usize::MAX)
}

/// The three rows for a grid `cols` cells wide. A row that fits is the same
/// as in [`panel_lines`]; a row that does not drops its least important parts.
pub fn panel_lines_fit(game: &Game, cols: usize) -> [String; 3] {
    [
        status_row(game, cols),
        members_row(game, cols),
        message_row(game, cols),
    ]
}

/// The first candidate that fits in `cols` characters, else the last one (the
/// shortest, which the view then cuts).
fn first_fitting(candidates: Vec<String>, cols: usize) -> String {
    let fits = |s: &String| s.chars().count() <= cols;
    match candidates.iter().position(fits) {
        Some(i) => candidates.into_iter().nth(i).unwrap_or_default(),
        None => candidates.into_iter().last().unwrap_or_default(),
    }
}

fn flags(game: &Game) -> Vec<&'static str> {
    let mut flags = Vec::new();
    if game.thermal() {
        flags.push("THERMAL");
    }
    if game.party_kind() == PartyKind::Volunteers {
        flags.push("VOLUNTEERS");
    }
    match game.outcome() {
        Outcome::Ongoing => {}
        Outcome::Extracted => flags.push("EXTRACTED"),
        Outcome::Frozen => flags.push("FROZEN"),
    }
    flags
}

/// Row 1: `torch n  tick n  hash h` then the flags. On a narrow grid the hash
/// goes first, then the tick, then the torch, and the flags are the last to
/// go (they lose their double spaces before they lose a letter).
fn status_row(game: &Game, cols: usize) -> String {
    let flags = flags(game);
    let with_flags = |base: String| {
        if flags.is_empty() {
            base
        } else {
            format!("{base}  {}", flags.join("  "))
        }
    };
    let torch = game.torch();
    let tick = game.sim().tick();
    let mut candidates = vec![
        with_flags(format!(
            "torch {torch}  tick {tick}  hash {:016x}",
            game.sim().hash()
        )),
        with_flags(format!("torch {torch}  tick {tick}")),
        with_flags(format!("torch {torch}")),
    ];
    if !flags.is_empty() {
        candidates.push(flags.join("  "));
        candidates.push(flags.join(" "));
    }
    first_fitting(candidates, cols)
}

/// Row 2: the members, `home n/m` (workers at home) and, on a grid that has room, `steps N` (the
/// steps to the entrance, `steps -` when no walk leads there). On a narrow grid the steps go first,
/// then the member names shrink to an initial, then to an initial and the warmth, then the members
/// go too; `home n/m` stays.
fn members_row(game: &Game, cols: usize) -> String {
    let members = game.members();
    let home = format!(
        "home {}/{}",
        game.workers_home(),
        game.rules().villagers.start
    );
    let steps = game
        .steps_home()
        .map_or_else(|| "steps -".to_string(), |n| format!("steps {n}"));
    let row = |each: &dyn Fn(Role, u8, u8) -> String, sep: &str, with_steps: bool| {
        let mut parts: Vec<String> = Role::ALL
            .iter()
            .zip(members)
            .map(|(role, m)| each(*role, m.warmth, m.max))
            .collect();
        parts.push(home.clone());
        if with_steps {
            parts.push(steps.clone());
        }
        parts.join(sep)
    };
    let full = |role: Role, warmth: u8, max: u8| {
        if warmth == 0 {
            format!("{} down", role.name())
        } else {
            format!("{} {warmth}/{max}", role.name())
        }
    };
    let initial = |role: Role| role.name().chars().next().unwrap_or('?');
    let candidates = vec![
        row(&full, "  ", true),
        row(&full, "  ", false),
        row(
            &|role, warmth, max| {
                if warmth == 0 {
                    format!("{} down", initial(role))
                } else {
                    format!("{} {warmth}/{max}", initial(role))
                }
            },
            "  ",
            false,
        ),
        row(
            &|role, warmth, _| format!("{}{warmth}", initial(role)),
            " ",
            false,
        ),
        home.clone(),
    ];
    first_fitting(candidates, cols)
}

/// The name of enemy kind `kind`, as the rules file spells it.
fn kind_name(game: &Game, kind: u8) -> &str {
    game.rules()
        .enemies
        .get(usize::from(kind))
        .map_or("enemy", |k| k.name.as_str())
}

/// Row 3: the messages in the order the module text gives. When they do not fit, the Spitter's aim
/// warning comes first, so a cut keeps it.
fn message_row(game: &Game, cols: usize) -> String {
    // A denied thermal toggle shows its reason first, until the next command; it is
    // not one of the last events, so what the last action did stays after it.
    let denial = game
        .thermal_denial()
        .map(|why| (denial_message(why).to_string(), false));
    // A `Climb` away from the entrance is shown the same way.
    let climb = game
        .climb_denied()
        .then(|| ("climb at the entrance only".to_string(), false));
    // A denied `Thaw` shows why, and while there is something to thaw the row names it before the
    // key is pressed (the same target the command would melt). A `Thaw` denied for want of torch
    // leaves its target where it was, so the price shown is the target's. With no target the
    // denial shows no price, and the door price only fills the variable.
    let target = game.thaw_target();
    let price = target.map_or_else(
        || game.rules().thaw_price(game.rules().thaw.block_percent),
        |t| game.thaw_price(t),
    );
    let thaw_denied = game.thaw_denial().map(|why| {
        let text = match why {
            ThawDenial::Torch => format!("not enough torch to thaw ({price} needed)"),
            // The same words whether the cell beside the party holds nothing or is
            // too dark to tell: a denied thaw never confirms what is in the dark.
            ThawDenial::NothingThere => "nothing to thaw in sight".to_string(),
        };
        (text, false)
    });
    let thaw_hint = target.map(|target| {
        let what = match target {
            ThawTarget::Door { .. } => "door",
            ThawTarget::IceBlock { .. } => "ice block",
            ThawTarget::Party { .. } => "frozen party",
        };
        (format!("f thaws the {what} ({price})"), false)
    });
    // The player knows how many frozen parties the ruin holds, so the panel may say how many,
    // never where an unseen one is.
    let frozen = game
        .markers()
        .iter()
        .filter(|m| m.kind == PartyKind::Villagers && m.pending.is_none())
        .count();
    let marked = (frozen > 0 && game.outcome() == Outcome::Ongoing)
        .then(|| (format!("frozen parties: {frozen}"), false));
    let messages: Vec<(String, bool)> = denial
        .into_iter()
        .chain(climb)
        .chain(thaw_denied)
        .chain(thaw_hint)
        .chain(
            game.last_events()
                .iter()
                .filter_map(|event| message(game, event)),
        )
        .chain(marked)
        .collect();
    let join = |list: &[&String]| {
        list.iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let natural: Vec<&String> = messages.iter().map(|(text, _)| text).collect();
    let row = join(&natural);
    if row.chars().count() <= cols {
        return row;
    }
    let aims = messages
        .iter()
        .filter(|(_, aim)| *aim)
        .map(|(text, _)| text);
    let rest = messages
        .iter()
        .filter(|(_, aim)| !*aim)
        .map(|(text, _)| text);
    join(&aims.chain(rest).collect::<Vec<_>>())
}

/// What an item is called in a message.
fn item_name(item: Item) -> &'static str {
    match item {
        Item::FuelCache => "fuel cache",
        Item::Relic => "relic",
    }
}

/// What row 3 says about a denied thermal toggle.
fn denial_message(why: ThermalDenial) -> &'static str {
    match why {
        ThermalDenial::TorchOut => "no thermal sight: torch out",
        ThermalDenial::NoScout => "no thermal sight: no Scout",
    }
}

/// What one event says in row 3, and whether it is an aim warning, or `None`
/// when it says nothing.
fn message(game: &Game, event: &Event) -> Option<(String, bool)> {
    // The player learns of a change in the ruin only by seeing the cell now: a door that seals,
    // water that freezes or ice that melts out of the light is not announced, nor named by its
    // coordinates (hidden information).
    let place = match *event {
        Event::DoorSealed { x, y, z }
        | Event::DoorMelted { x, y, z }
        | Event::WaterFroze { x, y, z }
        | Event::WaterThawed { x, y, z }
        | Event::Thawed {
            target:
                ThawTarget::Door { x, y, z }
                | ThawTarget::IceBlock { x, y, z }
                | ThawTarget::Party { x, y, z },
        } => Some(Pos { x, y, z }),
        _ => None,
    };
    if place.is_some_and(|pos| game.sim().light(pos) == 0) {
        return None;
    }
    let aim = matches!(event, Event::EnemyAimed { .. });
    let text = match *event {
        Event::Attacked {
            kind, damage, left, ..
        } => format!("you hit {} -{damage} ({left} left)", kind_name(game, kind)),
        Event::EnemyDied { kind, .. } => format!("{} dies", kind_name(game, kind)),
        Event::EnemyNoticed { kind, .. } => format!("{} notices you", kind_name(game, kind)),
        Event::EnemyAimed { kind, .. } => format!("{} aims at you", kind_name(game, kind)),
        Event::AimBroken { kind, .. } => format!("{} loses its aim", kind_name(game, kind)),
        Event::PartyHit {
            by, member, damage, ..
        } => match by {
            HitSource::Enemy { kind, .. } => {
                format!("{} hits {} -{damage}", kind_name(game, kind), member.name())
            }
            HitSource::Shot { kind, .. } => format!(
                "{} spits at {} -{damage}",
                kind_name(game, kind),
                member.name()
            ),
            HitSource::Cold => format!("cold bites {} -{damage}", member.name()),
        },
        Event::MemberDown { member } => format!("{} is down", member.name()),
        Event::TorchOut => "the torch is out".to_string(),
        Event::StairsTaken { to_z, .. } => format!("stairs to floor {}", to_z / 2 + 1),
        Event::DoorSealed { .. } => "a door seals".to_string(),
        Event::DoorMelted { .. } => "the door melts".to_string(),
        Event::WaterFroze { .. } => "water freezes".to_string(),
        Event::WaterThawed { .. } => "ice melts".to_string(),
        Event::Thawed {
            target: ThawTarget::IceBlock { .. },
        } => "the ice block melts".to_string(),
        Event::Thawed {
            target: ThawTarget::Party { .. },
        } => "the frozen party thaws: home when you climb out".to_string(),
        Event::BoilerCut => "the boiler is cut".to_string(),
        Event::PickedUp { item } => format!("you take a {}", item_name(item)),
        Event::HaulFull { item } => format!("you cannot carry another {}", item_name(item)),
        Event::Recovered { members } => format!("{members} thawed workers come home"),
        Event::DescentEnded { outcome, .. } => match outcome {
            Outcome::Extracted => "climbed out".to_string(),
            Outcome::Frozen => "the party freezes".to_string(),
            Outcome::Ongoing => return None,
        },
        _ => return None,
    };
    Some((text, aim))
}
