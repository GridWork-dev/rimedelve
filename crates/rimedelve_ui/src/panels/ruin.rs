//! The ruin descent's two panels: the Extraction panel and the Rescue prompt.
//!
//! Both are prompts built from this module's rows and opened with [`Ui::open_prompt`], so they
//! share the modal stack, focus, the pointer rules and the clock pause of every other modal. The
//! rows "climb out", "thaw" and "skip" close the panel and hand an intent to the client
//! ([`Act::CloseWith`]); the client turns [`RuinIntent::Climb`] into `Command::Climb` and
//! [`RuinIntent::Thaw`] into `Command::Thaw`, the commands the keys `u` and `f` send by default,
//! and [`RuinIntent::Skip`] into nothing: a skip is free and changes nothing in the game.
//!
//! What they show comes from the view-models of [`crate::views`], copied out of the game
//! (`steps_home`, `haul`, `thaw_target`, `thaw_price`, `markers`) and, for what a skip has cost,
//! out of the campaign (`running_cost`). The Rescue prompt says a frozen party is in reach and how
//! many the ruin holds, never where one lies.
//!
//! The first row a panel focuses is the harmless one (stay, skip), so a stray Confirm never spends
//! torch or ends the descent. "Climb out" and "thaw" have the default key of the same command as
//! their hot key (`u`, `f`).

use crate::input::UiIntent;
use crate::keys;
use crate::text::Args;
use crate::ui::Ui;
use crate::views::{ExtractionView, RescueView};
use crate::widgets::{Act, Item, ItemKind, Label};

/// What a button of the ruin descent asks of the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuinIntent {
    /// The HUD's climb button: the client opens the Extraction panel from the game's state.
    OpenExtraction,
    /// The HUD's rescue button: the client opens the Rescue prompt from the game's state.
    OpenRescue,
    /// "climb out": the client sends `Command::Climb`.
    Climb,
    /// "thaw" (the HUD's thaw button, the Rescue prompt's thaw row): the client sends
    /// `Command::Thaw`.
    Thaw,
    /// "skip": the party leaves the frozen party where it is. No command; the panel closes.
    Skip,
}

/// The hot key of the climb row: the default key for `Command::Climb`.
const HOT_CLIMB: char = 'u';
/// The hot key of the thaw row: the default key for `Command::Thaw`.
const HOT_THAW: char = 'f';
/// The hot key of the skip row. Not one of the default movement keys (`w a s d q e z c`).
const HOT_SKIP: char = 'k';

fn row(key: &'static str, args: Args) -> Item {
    Item::info(Label::Key(key, args))
}

fn blank() -> Item {
    Item::info(Label::Text(String::new()))
}

fn n(value: i64) -> Args {
    Args::new().int(keys::ARG_N, value)
}

/// A row that closes the panel and hands `intent` to the client.
fn done(key: &'static str, args: Args, intent: RuinIntent, hot: char) -> Item {
    Item::choice(
        Label::Key(key, args),
        Act::CloseWith(UiIntent::Ruin(intent)),
        hot,
    )
}

/// A row that can be focused and not chosen: choosing it gives the deny event and no intent.
fn disabled(key: &'static str, args: Args) -> Item {
    Item {
        label: Label::Key(key, args),
        kind: ItemKind::Disabled,
        hot: None,
    }
}

/// The rows of the Extraction panel: the steps home, the haul in hand, then "stay" and "climb
/// out". Climbing is possible only on the entrance; away from it the row is disabled and the panel
/// says why, in the words of the denied climb.
pub fn extraction_items(view: &ExtractionView) -> Vec<Item> {
    let mut items = vec![match view.steps {
        None => row(keys::EXTRACTION_NO_WAY, Args::new()),
        Some(0) => row(keys::EXTRACTION_AT_ENTRANCE, Args::new()),
        Some(steps) => row(keys::EXTRACTION_STEPS, n(steps)),
    }];
    if view.fuel == 0 && view.relics == 0 {
        items.push(row(keys::EXTRACTION_EMPTY, Args::new()));
    } else {
        items.push(row(keys::EXTRACTION_FUEL, n(view.fuel)));
        items.push(row(keys::EXTRACTION_RELICS, n(view.relics)));
    }
    if !view.can_climb() {
        items.push(row(keys::MSG_CLIMB_DENIED, Args::new()));
    }
    items.push(blank());
    items.push(Item {
        label: Label::Key(keys::EXTRACTION_STAY, Args::new()),
        kind: ItemKind::Enabled(Act::Close),
        hot: None,
    });
    items.push(if view.can_climb() {
        done(
            keys::EXTRACTION_CLIMB,
            Args::new(),
            RuinIntent::Climb,
            HOT_CLIMB,
        )
    } else {
        disabled(keys::EXTRACTION_CLIMB, Args::new())
    });
    items
}

/// Opens the Extraction panel on `ui`. The focus starts on "stay".
pub fn open_extraction(ui: &mut Ui, view: &ExtractionView) {
    let items = extraction_items(view);
    let focus = focus_of_close(&items);
    ui.open_prompt(keys::EXTRACTION_TITLE, None, items, focus);
}

/// The rows of the Rescue prompt: a frozen party is in reach, what the thaw costs against the
/// torch in hand, that skipping is free and what it has cost so far (when the view knows it), the
/// count of frozen parties, then "skip" and "thaw". A thaw the torch cannot pay is a disabled row
/// with the reason, as the game would deny it.
pub fn rescue_items(view: &RescueView) -> Vec<Item> {
    let mut items = vec![
        row(keys::RESCUE_FOUND, Args::new()),
        row(
            keys::RESCUE_PRICE,
            Args::new()
                .int(keys::ARG_PRICE, view.price)
                .int(keys::ARG_TORCH, view.torch),
        ),
    ];
    if !view.can_afford() {
        items.push(row(
            keys::MSG_THAW_DENIED_TORCH,
            Args::new().int(keys::ARG_PRICE, view.price),
        ));
    }
    items.push(row(keys::RESCUE_SKIP_FREE, Args::new()));
    if let Some(cost) = view.cost {
        items.push(row(keys::RESCUE_COST_WORKERS, n(cost.workers)));
        if cost.descents > 0 {
            items.push(row(keys::RESCUE_COST_DESCENTS, n(cost.descents)));
        }
    }
    if view.frozen_parties > 0 {
        items.push(row(keys::HUD_FROZEN, n(view.frozen_parties)));
    }
    items.push(blank());
    items.push(done(
        keys::RESCUE_SKIP,
        Args::new(),
        RuinIntent::Skip,
        HOT_SKIP,
    ));
    let price = Args::new().int(keys::ARG_PRICE, view.price);
    items.push(if view.can_afford() {
        done(keys::RESCUE_THAW, price, RuinIntent::Thaw, HOT_THAW)
    } else {
        disabled(keys::RESCUE_THAW, price)
    });
    items
}

/// Opens the Rescue prompt on `ui`. The focus starts on "skip", the free row.
pub fn open_rescue(ui: &mut Ui, view: &RescueView) {
    let items = rescue_items(view);
    let focus = items
        .iter()
        .position(|i| {
            matches!(
                i.kind,
                ItemKind::Enabled(Act::CloseWith(UiIntent::Ruin(RuinIntent::Skip)))
            )
        })
        .unwrap_or(0);
    ui.open_prompt(keys::RESCUE_TITLE, None, items, focus);
}

fn focus_of_close(items: &[Item]) -> usize {
    items
        .iter()
        .position(|i| matches!(i.kind, ItemKind::Enabled(Act::Close)))
        .unwrap_or(0)
}
