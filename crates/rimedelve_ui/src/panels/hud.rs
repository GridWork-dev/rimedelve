//! The docked HUD: four rows at the bottom of the UI grid.
//!
//! Row 1 is the torch, the tick and the sim hash with the state flags; row 2 the three members, the
//! workers at home and the steps home; row 3 the refusals, the thaw line and what the last action
//! did, one message per event; row 4 the buttons (menu, log, thermal, and the ruin's climb, thaw
//! and rescue where they apply). On a narrow grid a row gives up its least important parts first,
//! so what the player must not miss survives: the state flags on row 1, `home n/m` on row 2 and the
//! Spitter's aim on row 3.

use crate::cell::{UiBuffer, UiCell, ink};
use crate::gallery::Env;
use crate::input::HudButton;
use crate::keys;
use crate::layout::Rect;
use crate::messages::{role_key, role_short_key};
use crate::text::{Args, display_cells};
use crate::ui::Ui;
use crate::views::{Flag, HudView, ThawKind};
use crate::widgets::{Look, look_style};

/// The HUD's height in UI rows.
pub const HUD_ROWS: u16 = 4;

/// Between the parts of a row.
const GAP: &str = "  ";
/// Between the parts of a row on a very narrow grid.
const TIGHT: &str = " ";
/// Between the messages of row 3.
const BAR: &str = " | ";

/// A piece of text with its ink.
type Part = (String, [u8; 3]);

/// The cells a row of `parts` takes with `gap` between them.
fn row_cells(env: &Env<'_>, parts: &[Part], gap: &str) -> usize {
    let text: usize = parts.iter().map(|(t, _)| display_cells(env.atlas, t)).sum();
    text + parts.len().saturating_sub(1) * display_cells(env.atlas, gap)
}

/// Draws the first plan that fits `width`, else the last one (the shortest; the clip cuts it).
fn draw_plans(
    buf: &mut UiBuffer,
    env: &Env<'_>,
    at: (u16, u16),
    width: u16,
    plans: &[(Vec<Part>, &str)],
) {
    let chosen = plans
        .iter()
        .find(|(parts, gap)| row_cells(env, parts, gap) <= usize::from(width))
        .or_else(|| plans.last());
    let Some((parts, gap)) = chosen else { return };
    let mut x = at.0;
    for (i, (text, colour)) in parts.iter().enumerate() {
        if i > 0 {
            x = x.saturating_add(buf.put_text(env.atlas, x, at.1, gap, ink::INK, ink::PANEL));
        }
        x = x.saturating_add(buf.put_text(env.atlas, x, at.1, text, *colour, ink::PANEL));
    }
}

fn flag_part(env: &Env<'_>, flag: Flag) -> Part {
    let (key, colour) = match flag {
        Flag::Thermal => (keys::HUD_FLAG_THERMAL, ink::ICE),
        Flag::Volunteers => (keys::HUD_FLAG_VOLUNTEERS, ink::EMBER),
        Flag::Extracted => (keys::HUD_FLAG_EXTRACTED, ink::HOT),
        Flag::Frozen => (keys::HUD_FLAG_FROZEN, ink::EMBER),
    };
    (env.strings.get(key, &Args::new()), colour)
}

fn status_row(buf: &mut UiBuffer, env: &Env<'_>, at: (u16, u16), width: u16, view: &HudView) {
    let say = |key: &str, args: Args| env.strings.get(key, &args);
    let torch_ink = if view.torch == 0 {
        ink::EMBER
    } else {
        ink::HOT
    };
    let torch: Part = (
        say(keys::HUD_TORCH, Args::new().int(keys::ARG_N, view.torch)),
        torch_ink,
    );
    let tick: Part = (
        say(keys::HUD_TICK, Args::new().int(keys::ARG_N, view.tick)),
        ink::DIM,
    );
    let hash: Part = (
        say(keys::HUD_HASH, Args::new().text(keys::ARG_HASH, &view.hash)),
        ink::DIM,
    );
    let flags: Vec<Part> = view.flags.iter().map(|f| flag_part(env, *f)).collect();
    // The frozen-party count, a count and never a place. It is drawn after the flags. A narrow row
    // gives up the hash first and this count next, before the tick, the torch and the flags.
    let frozen: Option<Part> = (view.ruin.frozen_parties > 0).then(|| {
        (
            say(
                keys::HUD_FROZEN,
                Args::new().int(keys::ARG_N, view.ruin.frozen_parties),
            ),
            ink::ICE,
        )
    });
    let with = |base: Vec<Part>| -> Vec<Part> {
        base.into_iter()
            .chain(flags.clone())
            .chain(frozen.clone())
            .collect()
    };
    let mut plans = vec![
        (with(vec![torch.clone(), tick.clone(), hash]), GAP),
        (with(vec![torch.clone(), tick.clone()]), GAP),
    ];
    if frozen.is_some() {
        // The count is dropped before the tick and the torch are: the row falls back to the torch,
        // the tick and the flags, then to the torch and the flags, and only then to the flags
        // alone.
        let bare =
            |base: Vec<Part>| -> Vec<Part> { base.into_iter().chain(flags.clone()).collect() };
        plans.push((bare(vec![torch.clone(), tick]), GAP));
        plans.push((bare(vec![torch]), GAP));
    } else {
        plans.push((with(vec![torch]), GAP));
    }
    if !flags.is_empty() {
        plans.push((flags.clone(), GAP));
        plans.push((flags, TIGHT));
    }
    draw_plans(buf, env, at, width, &plans);
}

fn members_row(buf: &mut UiBuffer, env: &Env<'_>, at: (u16, u16), width: u16, view: &HudView) {
    let member = |role_key: &str, warmth: u8, max: u8| -> Part {
        let args = Args::new()
            .key(keys::ARG_ROLE, role_key, keys::FALLBACK_UNKNOWN)
            .int(keys::ARG_WARMTH, i64::from(warmth))
            .int(keys::ARG_MAX, i64::from(max));
        let (key, colour) = if warmth == 0 {
            (keys::HUD_MEMBER_DOWN, ink::EMBER)
        } else {
            (keys::HUD_MEMBER, ink::INK)
        };
        (env.strings.get(key, &args), colour)
    };
    let compact = |role_key: &str, warmth: u8| -> Part {
        let args = Args::new()
            .key(keys::ARG_ROLE, role_key, keys::FALLBACK_UNKNOWN)
            .int(keys::ARG_WARMTH, i64::from(warmth));
        let colour = if warmth == 0 { ink::EMBER } else { ink::INK };
        (env.strings.get(keys::HUD_MEMBER_COMPACT, &args), colour)
    };
    let home: Part = (
        env.strings.get(
            keys::HUD_HOME,
            &Args::new()
                .int(keys::ARG_N, view.home)
                .int(keys::ARG_TOTAL, view.total),
        ),
        ink::INK,
    );
    let steps: Part = match view.steps {
        Some(n) => (
            env.strings
                .get(keys::HUD_STEPS, &Args::new().int(keys::ARG_N, n)),
            ink::DIM,
        ),
        None => (
            env.strings.get(keys::HUD_STEPS_NONE, &Args::new()),
            ink::DIM,
        ),
    };
    let long: Vec<Part> = view
        .members
        .iter()
        .map(|(role, w, m)| member(role_key(*role), *w, *m))
        .collect();
    let short: Vec<Part> = view
        .members
        .iter()
        .map(|(role, w, m)| member(role_short_key(*role), *w, *m))
        .collect();
    let tight: Vec<Part> = view
        .members
        .iter()
        .map(|(role, w, _)| compact(role_short_key(*role), *w))
        .collect();
    let plan = |members: &[Part], extra: &[Part]| -> Vec<Part> {
        members.iter().chain(extra).cloned().collect()
    };
    let plans = vec![
        (plan(&long, &[home.clone(), steps]), GAP),
        (plan(&long, std::slice::from_ref(&home)), GAP),
        (plan(&short, std::slice::from_ref(&home)), GAP),
        (plan(&tight, std::slice::from_ref(&home)), TIGHT),
        (vec![home], GAP),
    ];
    draw_plans(buf, env, at, width, &plans);
}

fn messages_row(buf: &mut UiBuffer, env: &Env<'_>, at: (u16, u16), width: u16, view: &HudView) {
    // A message's ink and its rank when the row must cut: 0 the Spitter's aim, 1 the thaw line
    // (what a thaw would open, or why it was denied), 2 the rest.
    let part = |m: &crate::messages::Message| -> (Part, u8) {
        let colour = if m.aim {
            ink::EMBER
        } else if m.is_prompt() {
            ink::ICE
        } else {
            ink::INK
        };
        let rank = if m.aim {
            0
        } else if m.is_prompt() {
            1
        } else {
            2
        };
        ((m.text(env.strings), colour), rank)
    };
    let natural: Vec<(Part, u8)> = view.messages.iter().map(part).collect();
    // When they do not fit, the aim warning comes first, then the thaw line, so a cut keeps them.
    let by_rank: Vec<Part> = (0..3)
        .flat_map(|r| natural.iter().filter(move |(_, rank)| *rank == r))
        .map(|(p, _)| p.clone())
        .collect();
    let natural: Vec<Part> = natural.into_iter().map(|(p, _)| p).collect();
    let plans = vec![(natural, BAR), (by_rank, BAR)];
    draw_plans(buf, env, at, width, &plans);
}

fn buttons_row(
    ui: &mut Ui,
    buf: &mut UiBuffer,
    env: &Env<'_>,
    at: (u16, u16),
    width: u16,
    view: &HudView,
) {
    let area = Rect::new(at.0, at.1, width, 1);
    let mut x = at.0;
    let mut list = vec![
        (HudButton::Menu, keys::HUD_BUTTON_MENU),
        (HudButton::Log, keys::HUD_BUTTON_LOG),
        (HudButton::Thermal, keys::HUD_BUTTON_THERMAL),
    ];
    // The context buttons of the ruin descent, after the three that are always there, so the three
    // never move: climb on the entrance, thaw beside a door or an ice block, rescue beside a
    // frozen party.
    if view.ruin.at_entrance {
        list.push((HudButton::Climb, keys::HUD_BUTTON_CLIMB));
    }
    match view.ruin.thaw.map(|t| t.kind) {
        Some(ThawKind::Door | ThawKind::IceBlock) => {
            list.push((HudButton::Thaw, keys::HUD_BUTTON_THAW));
        }
        Some(ThawKind::Party) => list.push((HudButton::Rescue, keys::HUD_BUTTON_RESCUE)),
        None => {}
    }
    for (button, key) in list {
        let label = env.strings.get(key, &Args::new());
        let cells = u16::try_from(display_cells(env.atlas, &label)).unwrap_or(u16::MAX);
        let look = ui.button_look(button);
        let (marker, mut colour, bg) = look_style(look);
        if look == Look::Idle && button == HudButton::Thermal && view.thermal {
            colour = ink::ICE;
        }
        // An idle button is `[label]`; a hovered or pressed one has its marker in place of both
        // brackets.
        let (open, close) = match look {
            Look::Idle | Look::Disabled => ('[', ']'),
            _ => (marker, marker),
        };
        let rect = Rect::new(x, at.1, cells.saturating_add(2), 1);
        buf.put_char(env.atlas, x, at.1, open, colour, bg);
        let used = buf.put_text(env.atlas, x.saturating_add(1), at.1, &label, colour, bg);
        buf.put_char(
            env.atlas,
            x.saturating_add(1).saturating_add(used),
            at.1,
            close,
            colour,
            bg,
        );
        ui.add_hud_button(rect.intersect(area), button);
        x = x.saturating_add(rect.w).saturating_add(1);
    }
}

/// Draws the HUD into `rect` (which should be [`HUD_ROWS`] high at the bottom of the grid) and
/// registers its buttons with `ui` (call [`Ui::begin_frame`] first). Everything is clipped to
/// `rect`.
pub fn draw_hud(ui: &mut Ui, buf: &mut UiBuffer, env: &Env<'_>, rect: Rect, view: &HudView) {
    let saved = buf.clip_rect();
    buf.clip(rect.intersect(saved));
    buf.fill(rect, UiCell::blank(ink::INK, ink::PANEL));
    let width = rect.w;
    let row = |n: u16| rect.y.saturating_add(n);
    status_row(buf, env, (rect.x, row(0)), width, view);
    members_row(buf, env, (rect.x, row(1)), width, view);
    messages_row(buf, env, (rect.x, row(2)), width, view);
    buttons_row(ui, buf, env, (rect.x, row(3)), width, view);
    buf.clip(saved);
}
