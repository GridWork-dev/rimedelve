//! What one game event says, as a table key and its arguments.
//!
//! The UI never calls `Role::name()`: a role is named by its key. An enemy is named by
//! `enemy.<name from the rules file, lower case>`, and when no locale has that key the rules
//! file's own name is shown.

use crate::keys;
use crate::text::{Args, Strings};
use crate::views::thaw_line;
use rimedelve_game::{
    Event, Game, HitSource, Item, Outcome, Pos, Role, Rules, ThawDenial, ThawTarget, ThermalDenial,
};

/// A message: the key, its arguments, and whether it is an aim warning (the Spitter's aim is kept
/// when a row is cut).
#[derive(Debug, Clone)]
pub struct Message {
    pub key: &'static str,
    pub args: Args,
    pub aim: bool,
}

impl Message {
    pub fn new(key: &'static str, args: Args) -> Message {
        Message {
            key,
            args,
            aim: false,
        }
    }

    /// The message's text.
    pub fn text(&self, strings: &Strings) -> String {
        strings.get(self.key, &self.args)
    }

    /// Whether this is the thaw line (what a thaw would open, or why it was denied): the HUD keeps
    /// it when a narrow row must cut something.
    pub fn is_prompt(&self) -> bool {
        matches!(
            self.key,
            keys::MSG_THAW_HINT | keys::MSG_THAW_DENIED_TORCH | keys::MSG_THAW_DENIED_NOTHING
        )
    }
}

/// The table key that names `role`.
pub fn role_key(role: Role) -> &'static str {
    match role {
        Role::Guard => keys::ROLE_GUARD,
        Role::Scout => keys::ROLE_SCOUT,
        Role::Torchbearer => keys::ROLE_TORCHBEARER,
    }
}

/// The table key of `role`'s one-letter form (the HUD on a narrow grid).
pub fn role_short_key(role: Role) -> &'static str {
    match role {
        Role::Guard => keys::ROLE_GUARD_SHORT,
        Role::Scout => keys::ROLE_SCOUT_SHORT,
        Role::Torchbearer => keys::ROLE_TORCHBEARER_SHORT,
    }
}

fn enemy_args(rules: &Rules, kind: u8) -> Args {
    match rules.enemies.get(usize::from(kind)) {
        Some(k) => Args::new().key(
            keys::ARG_KIND,
            &format!("{}{}", keys::ENEMY_PREFIX, k.name.to_lowercase()),
            &k.name,
        ),
        None => Args::new().key(keys::ARG_KIND, keys::ENEMY_UNKNOWN, keys::FALLBACK_ENEMY),
    }
}

fn member_arg(args: Args, member: Role) -> Args {
    args.key(keys::ARG_MEMBER, role_key(member), keys::FALLBACK_UNKNOWN)
}

/// What `why` says (a denied thermal toggle shows it first, until the next command).
pub fn denial_message(why: ThermalDenial) -> Message {
    match why {
        ThermalDenial::TorchOut => Message::new(keys::MSG_THERMAL_DENIED_TORCH, Args::new()),
        ThermalDenial::NoScout => Message::new(keys::MSG_THERMAL_DENIED_SCOUT, Args::new()),
    }
}

/// What `event` says, or `None` when it says nothing.
pub fn event_message(rules: &Rules, event: &Event) -> Option<Message> {
    let mut aim = false;
    let (key, args) = match *event {
        Event::Attacked {
            kind, damage, left, ..
        } => (
            keys::MSG_ATTACKED,
            enemy_args(rules, kind)
                .int(keys::ARG_DAMAGE, i64::from(damage))
                .int(keys::ARG_LEFT, i64::from(left)),
        ),
        Event::EnemyDied { kind, .. } => (keys::MSG_ENEMY_DIED, enemy_args(rules, kind)),
        Event::EnemyNoticed { kind, .. } => (keys::MSG_ENEMY_NOTICED, enemy_args(rules, kind)),
        Event::EnemyAimed { kind, .. } => {
            aim = true;
            (keys::MSG_ENEMY_AIMED, enemy_args(rules, kind))
        }
        Event::AimBroken { kind, .. } => (keys::MSG_AIM_BROKEN, enemy_args(rules, kind)),
        Event::PartyHit {
            by, member, damage, ..
        } => match by {
            HitSource::Enemy { kind, .. } => (
                keys::MSG_PARTY_HIT_ENEMY,
                member_arg(enemy_args(rules, kind), member)
                    .int(keys::ARG_DAMAGE, i64::from(damage)),
            ),
            HitSource::Shot { kind, .. } => (
                keys::MSG_PARTY_HIT_SHOT,
                member_arg(enemy_args(rules, kind), member)
                    .int(keys::ARG_DAMAGE, i64::from(damage)),
            ),
            HitSource::Cold => (
                keys::MSG_PARTY_HIT_COLD,
                member_arg(Args::new(), member).int(keys::ARG_DAMAGE, i64::from(damage)),
            ),
        },
        Event::MemberDown { member } => (keys::MSG_MEMBER_DOWN, member_arg(Args::new(), member)),
        Event::TorchOut => (keys::MSG_TORCH_OUT, Args::new()),
        Event::DescentEnded { outcome, .. } => match outcome {
            Outcome::Extracted => (keys::MSG_CLIMBED_OUT, Args::new()),
            Outcome::Frozen => (keys::MSG_PARTY_FREEZES, Args::new()),
            Outcome::Ongoing => return None,
        },
        _ => return None,
    };
    Some(Message { key, args, aim })
}

/// What a `Climb` away from the entrance says (shown until the next command).
pub fn climb_denied_message() -> Message {
    Message::new(keys::MSG_CLIMB_DENIED, Args::new())
}

// ---- the ruin descent's lines -----------------------------------------------------------

/// Which refusal the command that just ran got, if any. A refused command is free and changes
/// nothing, so the HUD shows the reason until the next command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Denials {
    pub thermal: Option<ThermalDenial>,
    pub climb: bool,
    pub thaw: Option<ThawDenial>,
}

impl Denials {
    /// The denials the game still shows (`Game::thermal_denial`, `climb_denied`, `thaw_denial`).
    pub fn of(game: &Game) -> Denials {
        Denials {
            thermal: game.thermal_denial(),
            climb: game.climb_denied(),
            thaw: game.thaw_denial(),
        }
    }
}

/// What a denied `Thaw` says. The price is the target's when one is in sight, else a door's. The
/// words are the same whether the cell beside the party holds nothing or is too dark to tell: a
/// denied thaw never confirms what is in the dark.
pub fn thaw_denied_message(game: &Game, why: ThawDenial) -> Message {
    match why {
        ThawDenial::Torch => {
            let price = thaw_line(game).map_or_else(
                || game.rules().thaw_price(game.rules().thaw.block_percent),
                |line| u16::try_from(line.price).unwrap_or(u16::MAX),
            );
            Message::new(
                keys::MSG_THAW_DENIED_TORCH,
                Args::new().int(keys::ARG_PRICE, i64::from(price)),
            )
        }
        ThawDenial::NothingThere => Message::new(keys::MSG_THAW_DENIED_NOTHING, Args::new()),
    }
}

/// What a thaw would open now and its price, named before the key is pressed (the same target the
/// command would melt). `thaw_key` is the label of the key bound to Thaw.
pub fn thaw_hint_message(game: &Game, thaw_key: &str) -> Option<Message> {
    let line = thaw_line(game)?;
    Some(Message::new(
        keys::MSG_THAW_HINT,
        Args::new()
            .text(keys::ARG_KEY, thaw_key)
            .key(keys::ARG_WHAT, line.kind.key(), keys::FALLBACK_UNKNOWN)
            .int(keys::ARG_PRICE, line.price),
    ))
}

/// The refusals of a command as messages, in this order: a denied thermal toggle, a denied climb, a
/// denied thaw.
fn denial_messages(game: &Game, denied: Denials) -> Vec<Message> {
    denied
        .thermal
        .map(denial_message)
        .into_iter()
        .chain(denied.climb.then(climb_denied_message))
        .chain(denied.thaw.map(|why| thaw_denied_message(game, why)))
        .collect()
}

/// The cell an event happened in, for the events the player may only learn by seeing the cell.
fn event_place(event: &Event) -> Option<Pos> {
    match *event {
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
    }
}

fn item_args(item: Item) -> Args {
    let key = match item {
        Item::FuelCache => keys::ITEM_FUEL_CACHE,
        Item::Relic => keys::ITEM_RELIC,
    };
    Args::new().key(keys::ARG_ITEM, key, keys::FALLBACK_UNKNOWN)
}

/// What a ruin event says, or `None` when it says nothing or may not be told.
///
/// The player learns of a change in the ruin only by seeing the cell now: a door that seals, water
/// that freezes or ice that melts out of the light is not announced, nor named by its coordinates
/// (hidden information). `game` answers "is that cell lit now", the same question the world view
/// asks of what it draws.
pub fn ruin_event_message(game: &Game, event: &Event) -> Option<Message> {
    ruin_event_message_in(game, event, &[])
}

/// The cells the player's own thaw acted on in `events`: each `Thawed` is the command's own
/// event, and `Game::thaw_target` names only a cell the party has seen, so its cell was seen
/// when it was chosen.
fn own_thaw_cells(events: &[Event]) -> Vec<Pos> {
    events
        .iter()
        .filter(|e| matches!(e, Event::Thawed { .. }))
        .filter_map(event_place)
        .collect()
}

/// [`ruin_event_message`], knowing which cells the player's own thaw just acted on (`own`, from
/// [`own_thaw_cells`]). A thaw paid with the last torch relights nothing, so the cell it just
/// opened can be dark when the line is built; the player did that, on a cell they had seen, and
/// the line reveals nothing. Only that thaw's own `Thawed` and the `DoorMelted` at its cell are
/// exempt from the light filter; every other placed event keeps it.
fn ruin_event_message_in(game: &Game, event: &Event, own: &[Pos]) -> Option<Message> {
    let own_thaw = matches!(event, Event::Thawed { .. } | Event::DoorMelted { .. })
        && event_place(event).is_some_and(|pos| own.contains(&pos));
    if !own_thaw && event_place(event).is_some_and(|pos| game.sim().light(pos) == 0) {
        return None;
    }
    let (key, args) = match *event {
        Event::StairsTaken { to_z, .. } => (
            keys::MSG_STAIRS,
            Args::new().int(keys::ARG_FLOOR, i64::from(to_z / 2 + 1)),
        ),
        Event::DoorSealed { .. } => (keys::MSG_DOOR_SEALED, Args::new()),
        Event::DoorMelted { .. } => (keys::MSG_DOOR_MELTED, Args::new()),
        Event::WaterFroze { .. } => (keys::MSG_WATER_FROZE, Args::new()),
        Event::WaterThawed { .. } => (keys::MSG_WATER_THAWED, Args::new()),
        Event::Thawed {
            target: ThawTarget::IceBlock { .. },
        } => (keys::MSG_ICE_BLOCK_MELTED, Args::new()),
        Event::Thawed {
            target: ThawTarget::Party { .. },
        } => (keys::MSG_PARTY_THAWED, Args::new()),
        Event::BoilerCut => (keys::MSG_BOILER_CUT, Args::new()),
        Event::PickedUp { item } => (keys::MSG_PICKED_UP, item_args(item)),
        Event::HaulFull { item } => (keys::MSG_HAUL_FULL, item_args(item)),
        Event::Recovered { members } => (
            keys::MSG_RECOVERED,
            Args::new().int(keys::ARG_N, i64::from(members)),
        ),
        _ => return None,
    };
    Some(Message::new(key, args))
}

/// What `event` says in the HUD or the scroll-back: the fight's lines, then the ruin's.
fn any_event_message(game: &Game, rules: &Rules, event: &Event, own: &[Pos]) -> Option<Message> {
    event_message(rules, event).or_else(|| ruin_event_message_in(game, event, own))
}

/// The messages of one command with the game in the state it left: its refusals first, then one per
/// event, in order, the ruin's among them (never one out of the light, except the player's own
/// thaw). The caller passes exactly that command's events and refusals, so a command that did
/// nothing says nothing. The scroll-back is built from this, never from `Game::last_events`, which
/// keeps the last action that had events.
pub fn messages_after(game: &Game, events: &[Event], denied: Denials) -> Vec<Message> {
    let own = own_thaw_cells(events);
    denial_messages(game, denied)
        .into_iter()
        .chain(
            events
                .iter()
                .filter_map(|e| any_event_message(game, game.rules(), e, &own)),
        )
        .collect()
}

/// The HUD's messages: the refusals the game still shows, the thaw line (what a thaw would open and
/// its price, named before the key is pressed), then one line per event of the last action, in
/// order. `thaw_key` labels the key bound to Thaw.
pub fn messages_with(game: &Game, rules: &Rules, thaw_key: &str) -> Vec<Message> {
    let own = own_thaw_cells(game.last_events());
    denial_messages(game, Denials::of(game))
        .into_iter()
        .chain(thaw_hint_message(game, thaw_key))
        .chain(
            game.last_events()
                .iter()
                .filter_map(|e| any_event_message(game, rules, e, &own)),
        )
        .collect()
}

/// The messages of the game's last action as the HUD shows them (the thaw line names `f`).
/// `rules` names the enemies.
pub fn messages_for(game: &Game, rules: &Rules) -> Vec<Message> {
    messages_with(game, rules, keys::FALLBACK_THAW_KEY)
}

/// [`messages_for`] with the game's own rules.
pub fn last_messages(game: &Game) -> Vec<Message> {
    messages_for(game, game.rules())
}
