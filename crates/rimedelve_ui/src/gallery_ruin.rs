//! The gallery's fixtures for the ruin descent: the HUD with a thaw line, a frozen-party count or
//! messages about the world, the Extraction panel and the Rescue prompt. Hand-built view-models, so
//! each state can be drawn and checked without a running game. `gallery.rs` calls [`hud_fixture`]
//! for the HUD names it does not know, and the other two for their own panels.

use crate::gallery::hud_fixture as base_hud;
use crate::keys;
use crate::messages::Message;
use crate::text::Args;
use crate::views::{
    ExtractionView, Flag, HudView, RescueView, RuinHud, SkipCost, ThawKind, ThawLine,
};

/// The thaw line as the HUD's messages say it: `{key} thaws the {what} ({price})`.
fn hint(kind: ThawKind, price: i64) -> Message {
    Message::new(
        keys::MSG_THAW_HINT,
        Args::new()
            .text(keys::ARG_KEY, keys::FALLBACK_THAW_KEY)
            .key(keys::ARG_WHAT, kind.key(), keys::FALLBACK_UNKNOWN)
            .int(keys::ARG_PRICE, price),
    )
}

fn plain(key: &'static str) -> Message {
    Message::new(key, Args::new())
}

/// The ruin descent's part of a HUD fixture: what a thaw would open, how many parties are frozen
/// and whether the party stands on the entrance.
fn ruin(thaw: Option<(ThawKind, i64)>, frozen_parties: i64, at_entrance: bool) -> RuinHud {
    RuinHud {
        thaw: thaw.map(|(kind, price)| ThawLine { kind, price }),
        frozen_parties,
        at_entrance,
    }
}

/// The ruin states of the HUD: `thaw-door`, `thaw-ice-block`, `thaw-party`, `thaw-denied`,
/// `thaw-nothing`, `at-entrance`, `ruin-world` (the door melts and water freezes, in the light),
/// `ruin-busy` (everything at once, for the narrow grid and the double-width locale).
pub fn hud_fixture(name: &str) -> Option<HudView> {
    let start = base_hud("start")?;
    let with = |messages: Vec<Message>, ruin: RuinHud| HudView {
        messages,
        ruin,
        ..start.clone()
    };
    let door = with(
        vec![hint(ThawKind::Door, 6)],
        ruin(Some((ThawKind::Door, 6)), 0, false),
    );
    let block = with(
        vec![hint(ThawKind::IceBlock, 6)],
        ruin(Some((ThawKind::IceBlock, 6)), 0, false),
    );
    let party = with(
        vec![hint(ThawKind::Party, 30)],
        ruin(Some((ThawKind::Party, 30)), 1, false),
    );
    // A thaw the torch cannot pay: the reason, with the price of the target in reach.
    let denied = HudView {
        torch: 17,
        ..with(
            vec![
                Message::new(
                    keys::MSG_THAW_DENIED_TORCH,
                    Args::new().int(keys::ARG_PRICE, 30),
                ),
                hint(ThawKind::Party, 30),
            ],
            ruin(Some((ThawKind::Party, 30)), 2, false),
        )
    };
    // Nothing in sight, or too dark to tell: one answer for both.
    let nothing = with(
        vec![plain(keys::MSG_THAW_DENIED_NOTHING)],
        RuinHud::default(),
    );
    let entrance = HudView {
        steps: Some(0),
        ..with(Vec::new(), ruin(None, 0, true))
    };
    let world = with(
        vec![plain(keys::MSG_DOOR_MELTED), plain(keys::MSG_WATER_FROZE)],
        RuinHud::default(),
    );
    let aim = Message {
        aim: true,
        ..Message::new(
            keys::MSG_ENEMY_AIMED,
            Args::new().key(keys::ARG_KIND, keys::ENEMY_UNKNOWN, keys::FALLBACK_ENEMY),
        )
    };
    let busy = HudView {
        flags: vec![Flag::Thermal, Flag::Volunteers],
        thermal: true,
        steps: Some(0),
        ..with(
            vec![
                hint(ThawKind::Party, 30),
                plain(keys::MSG_DOOR_MELTED),
                plain(keys::MSG_WATER_FROZE),
                aim,
            ],
            ruin(Some((ThawKind::Party, 30)), 3, true),
        )
    };
    Some(match name {
        "thaw-door" => door,
        "thaw-ice-block" => block,
        "thaw-party" => party,
        "thaw-denied" => denied,
        "thaw-nothing" => nothing,
        "at-entrance" => entrance,
        "ruin-world" => world,
        "ruin-busy" => busy,
        _ => return None,
    })
}

/// The Extraction panel's states: `at-entrance` (a haul in hand), `empty` (nothing in hand),
/// `away` (steps to go, the climb row disabled), `no-way`.
pub fn extraction_fixture(name: &str) -> Option<ExtractionView> {
    let view = |steps, fuel, relics| ExtractionView {
        steps,
        fuel,
        relics,
    };
    Some(match name {
        "at-entrance" => view(Some(0), 2, 1),
        "empty" => view(Some(0), 0, 0),
        "away" => view(Some(14), 1, 0),
        "no-way" => view(None, 0, 1),
        _ => return None,
    })
}

/// The Rescue prompt's states: `affordable` (the torch pays, workers frozen for descents),
/// `short` (it does not, the thaw row is disabled), `first` (frozen this descent, no descent
/// finished yet), `no-campaign` (the client has no running cost to show).
pub fn rescue_fixture(name: &str) -> Option<RescueView> {
    let view = |torch, frozen_parties, cost| RescueView {
        price: 30,
        torch,
        frozen_parties,
        cost,
    };
    let cost = |workers, descents| Some(SkipCost { workers, descents });
    Some(match name {
        "affordable" => view(90, 1, cost(3, 2)),
        "short" => view(17, 2, cost(6, 1)),
        "first" => view(120, 1, cost(3, 0)),
        "no-campaign" => view(60, 1, None),
        _ => return None,
    })
}
