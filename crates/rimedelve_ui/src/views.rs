//! View-models: what a panel needs from the game, copied out as plain data.
//!
//! A panel never holds a `Game`. The client builds a view-model from the game with the
//! functions here, once per frame, and the panel draws it. That keeps the panels testable from
//! hand-built fixtures (the gallery) and keeps the UI from reaching into the game.

use crate::keys;
use crate::messages::{Message, messages_with};
use rimedelve_game::{Game, Outcome, PartyKind, Role, Rules, RunningCost, ThawTarget};

/// A state flag the HUD shows beside the torch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Thermal,
    Volunteers,
    Extracted,
    Frozen,
}

/// The text size shown by the settings panel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SettingsView {
    /// The fixed text size, or `None` for automatic.
    pub text_size: Option<u8>,
    /// The largest text size the window allows (0 when the window is below the minimum).
    pub text_size_max: u8,
}

/// One row of the key panel: the table key that names the action, and the keyboard keys bound to it
/// as text the client made (a printed letter, or a named key looked up in the string table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRowView {
    pub action: &'static str,
    pub keys: String,
}

/// What the key panel shows: one row per rebindable action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeysView {
    pub rows: Vec<KeyRowView>,
}

/// What the key conflict prompt says: the keyboard key that was pressed, as text, and the table key
/// that names the action it is already bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictView {
    pub key: String,
    pub action: &'static str,
    /// Whether swapping the two keys can work. When it cannot (the other action would be left
    /// with no key) the prompt says so and offers "keep" alone.
    pub can_swap: bool,
}

/// What the docked HUD shows.
#[derive(Debug, Clone)]
pub struct HudView {
    pub torch: i64,
    pub tick: i64,
    /// The sim hash, 16 lowercase hex digits.
    pub hash: String,
    pub flags: Vec<Flag>,
    /// Role, warmth and the most warmth it can have.
    pub members: [(Role, u8, u8); 3],
    pub home: i64,
    pub total: i64,
    /// The steps to the entrance, or `None` with no walk.
    pub steps: Option<i64>,
    /// The refusals of the last command, then the thaw line, then what the last action did, one
    /// message per event.
    pub messages: Vec<Message>,
    /// Whether thermal sight is on (the HUD's thermal button shows it).
    pub thermal: bool,
    /// The ruin descent's lines: what a thaw would open, the frozen-party count, the climb button.
    /// A level with no doors, ice blocks or frozen parties has only the climb button, on the
    /// entrance.
    pub ruin: RuinHud,
}

// ---- the ruin descent's view-models -----------------------------------------------------

/// What a thaw would open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThawKind {
    Door,
    IceBlock,
    Party,
}

impl ThawKind {
    /// The table key that names it ("door", "ice block", "frozen party").
    pub fn key(self) -> &'static str {
        match self {
            ThawKind::Door => keys::THAW_DOOR,
            ThawKind::IceBlock => keys::THAW_ICE_BLOCK,
            ThawKind::Party => keys::THAW_PARTY,
        }
    }
}

/// What the thaw key (`f` unless the player changed it) would thaw now, and its price in torch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThawLine {
    pub kind: ThawKind,
    pub price: i64,
}

/// The ruin descent's part of the HUD: the thaw line, the frozen-party count and the climb button.
/// A count, never a place: the player knows how many parties froze and not where an unseen one
/// lies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuinHud {
    /// What a thaw would open now, or `None` (also `None` once the descent has ended).
    pub thaw: Option<ThawLine>,
    /// The frozen villager parties no thaw has claimed, while the descent is on.
    pub frozen_parties: i64,
    /// Whether the party stands on the entrance with the descent on: the climb button shows.
    pub at_entrance: bool,
}

/// What a thaw of `target` would open, as a kind.
fn thaw_kind(target: ThawTarget) -> ThawKind {
    match target {
        ThawTarget::Door { .. } => ThawKind::Door,
        ThawTarget::IceBlock { .. } => ThawKind::IceBlock,
        ThawTarget::Party { .. } => ThawKind::Party,
    }
}

/// What a thaw would open now (`Game::thaw_target`, which only names what the party has seen) and
/// what it costs. `None` when there is nothing in sight or the descent is over.
pub fn thaw_line(game: &Game) -> Option<ThawLine> {
    if game.outcome() != Outcome::Ongoing {
        return None;
    }
    let target = game.thaw_target()?;
    Some(ThawLine {
        kind: thaw_kind(target),
        price: i64::from(game.thaw_price(target)),
    })
}

/// How many frozen villager parties the ruin holds that no thaw has claimed, while the descent is
/// on. `Game::markers` also says where each one lies; this gives only the count, which the player
/// already knows.
pub fn frozen_parties(game: &Game) -> i64 {
    if game.outcome() != Outcome::Ongoing {
        return 0;
    }
    let n = game
        .markers()
        .iter()
        .filter(|m| m.kind == PartyKind::Villagers && m.pending.is_none())
        .count();
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// The ruin descent's part of the HUD for the state `game` is in now; `steps` is
/// `Game::steps_home` (the HUD has it already, and the walk is a search worth doing once).
pub fn ruin_hud(game: &Game, steps: Option<i64>) -> RuinHud {
    RuinHud {
        thaw: thaw_line(game),
        frozen_parties: frozen_parties(game),
        at_entrance: game.outcome() == Outcome::Ongoing && steps == Some(0),
    }
}

/// What the Extraction panel shows: the steps home and the haul in hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractionView {
    /// The steps to the entrance, `Some(0)` on it, `None` with no walk.
    pub steps: Option<i64>,
    /// Fuel caches the party carries.
    pub fuel: i64,
    /// Relics the party carries.
    pub relics: i64,
}

impl ExtractionView {
    /// Whether the party can climb out now: only on the entrance (`Command::Climb` elsewhere is
    /// denied and free).
    pub fn can_climb(&self) -> bool {
        self.steps == Some(0)
    }
}

/// The Extraction panel's view-model for the state `game` is in now (`Game::steps_home`,
/// `Game::haul`).
pub fn extraction(game: &Game) -> ExtractionView {
    let haul = game.haul();
    ExtractionView {
        steps: game.steps_home().map(i64::from),
        fuel: i64::from(haul.fuel_caches),
        relics: i64::from(haul.relics),
    }
}

/// What a skipped rescue has cost so far: the workers off the jobs and the descents they have been
/// frozen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkipCost {
    pub workers: i64,
    pub descents: i64,
}

/// What the Rescue prompt shows: a frozen party is in reach, what a thaw costs against the torch
/// in hand, and what leaving it frozen has cost so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RescueView {
    /// The thaw price in torch (a quarter of a full torch).
    pub price: i64,
    /// The torch in hand.
    pub torch: i64,
    /// The frozen parties still in the ruin (a count, not a place).
    pub frozen_parties: i64,
    /// The running cost of skipping, or `None` when the client has no campaign to read it from.
    pub cost: Option<SkipCost>,
}

impl RescueView {
    /// Whether the torch holds the whole price (a thaw is denied, free, otherwise).
    pub fn can_afford(&self) -> bool {
        self.torch >= self.price
    }
}

/// The Rescue prompt's view-model: `Some` only while a thaw would open a frozen party (the target
/// is seen). `cost` is the campaign's `running_cost`; with `None` the prompt leaves the line out.
pub fn rescue(game: &Game, cost: Option<RunningCost>) -> Option<RescueView> {
    rescue_of(game, thaw_line(game), cost)
}

/// [`rescue`] when the thaw line is already known.
fn rescue_of(game: &Game, line: Option<ThawLine>, cost: Option<RunningCost>) -> Option<RescueView> {
    let line = line?;
    if line.kind != ThawKind::Party {
        return None;
    }
    Some(RescueView {
        price: line.price,
        torch: i64::from(game.torch()),
        frozen_parties: frozen_parties(game),
        cost: cost.filter(|c| c.workers_frozen > 0).map(|c| SkipCost {
            workers: i64::from(c.workers_frozen),
            descents: i64::from(c.descents),
        }),
    })
}

/// What the client keeps to open the two ruin panels when the HUD's button is clicked: the
/// Extraction panel's view, and the Rescue prompt's while a frozen party is in reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuinViews {
    pub extraction: ExtractionView,
    pub rescue: Option<RescueView>,
    /// What a thaw would open now: the HUD's thaw button and the prompt's thaw row act only while
    /// this is `Some` (a click that arrives after the party moved on does nothing).
    pub thaw: Option<ThawLine>,
    /// Whether the party stands on the entrance with the descent on: the climb button, and the
    /// panel's climb row, act only then.
    pub at_entrance: bool,
}

impl RuinViews {
    /// The views for the state `game` is in now, built from the game alone (the client calls this
    /// after every command, so a click is checked against the game as it is, not as the last
    /// frame drew it).
    pub fn for_game(game: &Game, cost: Option<RunningCost>) -> RuinViews {
        let thaw = thaw_line(game);
        let extraction = extraction(game);
        RuinViews {
            extraction,
            rescue: rescue_of(game, thaw, cost),
            thaw,
            at_entrance: game.outcome() == Outcome::Ongoing && extraction.can_climb(),
        }
    }

    /// The views for the state `game` is in, from the HUD view of the same state (which already
    /// holds the steps home: the walk is a search worth doing once). `cost` is the campaign's
    /// running cost; the client's descents pass `None`, and the prompt then leaves the line out.
    pub fn of(game: &Game, hud: &HudView, cost: Option<RunningCost>) -> RuinViews {
        let haul = game.haul();
        let extraction = ExtractionView {
            steps: hud.steps,
            fuel: i64::from(haul.fuel_caches),
            relics: i64::from(haul.relics),
        };
        RuinViews {
            extraction,
            rescue: rescue_of(game, hud.ruin.thaw, cost),
            thaw: hud.ruin.thaw,
            at_entrance: hud.ruin.at_entrance,
        }
    }
}

pub fn hud(game: &Game, rules: &Rules) -> HudView {
    hud_with(game, rules, keys::FALLBACK_THAW_KEY)
}

/// [`hud`] with the label of the key the player has bound to Thaw (the thaw line names it).
pub fn hud_with(game: &Game, rules: &Rules, thaw_key: &str) -> HudView {
    let mut flags = Vec::new();
    if game.thermal() {
        flags.push(Flag::Thermal);
    }
    if game.party_kind() == PartyKind::Volunteers {
        flags.push(Flag::Volunteers);
    }
    match game.outcome() {
        Outcome::Ongoing => {}
        Outcome::Extracted => flags.push(Flag::Extracted),
        Outcome::Frozen => flags.push(Flag::Frozen),
    }
    let members = game.members();
    let mut out = [(Role::Guard, 0, 0); 3];
    for ((slot, role), member) in out.iter_mut().zip(Role::ALL).zip(members) {
        *slot = (role, member.warmth, member.max);
    }
    let steps = game.steps_home().map(i64::from);
    HudView {
        torch: i64::from(game.torch()),
        tick: i64::try_from(game.sim().tick()).unwrap_or(i64::MAX),
        hash: format!("{:016x}", game.sim().hash()),
        flags,
        members: out,
        home: i64::from(game.workers_home()),
        total: i64::from(rules.villagers.start),
        steps,
        messages: messages_with(game, rules, thaw_key),
        thermal: game.thermal(),
        ruin: ruin_hud(game, steps),
    }
}
