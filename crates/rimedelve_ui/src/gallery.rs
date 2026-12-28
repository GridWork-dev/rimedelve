//! The fixture gallery: named panels drawn from hand-built view-models, per locale and window
//! size, so a panel can be drawn and checked without a running game.
//!
//! `tests/ui/gallery.txt` lists one entry per line, `name | panel | fixture | locale | window`:
//!
//! ```text
//! party-start-en | party | start | en | 1280x800
//! ```
//!
//! The window is in logical pixels; its grid follows from the UI scale rule. The panels `log`,
//! `party` and `sampler` (the log above the party panel) exist only here. The others are the game's
//! own. Every word comes from the string table.

use crate::atlas::UiAtlas;
use crate::cell::{UiBuffer, UiCell, ink};
use crate::grid::ui_grid;
use crate::input::Panel;
use crate::keys;
use crate::layout::{Candidate, Rect, fit, frame, meter, rows};
use crate::messages::{Message, role_key};
use crate::panels::hud::{HUD_ROWS, draw_hud};
use crate::panels::ruin::{open_extraction, open_rescue};
use crate::text::{Args, Strings};
use crate::ui::Ui;
use crate::views::{Flag, HudView, RuinHud};
use crate::wrap::wrap;
use rimedelve_game::Role;
use std::fmt;

/// The separator of `WIDTHxHEIGHT` in a gallery line.
const WINDOW_SEP: char = 'x';

/// Which panel an entry draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    Log,
    Party,
    Sampler,
    /// The docked HUD at the bottom of the grid.
    Hud,
    /// The Extraction panel over the grid.
    Extraction,
    /// The Rescue prompt over the grid.
    Rescue,
    /// The pause menu.
    Menu,
}

/// One line of `gallery.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub panel: PanelKind,
    pub fixture: String,
    pub locale: String,
    pub window: (u32, u32),
}

/// Why a gallery line or entry is bad.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryError {
    pub line: usize,
    pub what: String,
}

impl fmt::Display for GalleryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "gallery, line {}: {}", self.line, self.what)
    }
}

impl std::error::Error for GalleryError {}

/// Reads a gallery file: `name | panel | fixture | locale | window` per line, `#` comments.
pub fn parse_gallery(text: &str) -> Result<Vec<Entry>, GalleryError> {
    let mut out: Vec<Entry> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let err = |what: &str| GalleryError {
            line: i + 1,
            what: what.to_string(),
        };
        let parts: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, panel, fixture, locale, window] = parts.as_slice() else {
            return Err(err(
                "expected five fields: name | panel | fixture | locale | window",
            ));
        };
        let panel = match *panel {
            "log" => PanelKind::Log,
            "party" => PanelKind::Party,
            "sampler" => PanelKind::Sampler,
            "hud" => PanelKind::Hud,
            "extraction" => PanelKind::Extraction,
            "rescue" => PanelKind::Rescue,
            "menu" => PanelKind::Menu,
            _ => return Err(err("unknown panel")),
        };
        let Some((w, h)) = window.split_once(WINDOW_SEP) else {
            return Err(err("window is WIDTHxHEIGHT"));
        };
        let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) else {
            return Err(err("window is WIDTHxHEIGHT"));
        };
        if name.is_empty() || out.iter().any(|e| e.name == *name) {
            return Err(err("empty or repeated name"));
        }
        out.push(Entry {
            name: (*name).to_string(),
            panel,
            fixture: (*fixture).to_string(),
            locale: (*locale).to_string(),
            window: (w, h),
        });
    }
    Ok(out)
}

/// What an entry is drawn with.
pub struct Env<'a> {
    pub strings: &'a Strings,
    pub atlas: &'a UiAtlas,
}

/// The party panel's view-model.
#[derive(Debug, Clone)]
pub struct PartyView {
    pub torch: i64,
    /// Role, warmth and the most warmth it can have.
    pub members: [(Role, u8, u8); 3],
    pub home: i64,
    pub total: i64,
}

/// The party fixtures: `start`, `mid-fight`, `torch-out`, `three-down`.
pub fn party_fixture(name: &str) -> Option<PartyView> {
    let members = |a: u8, b: u8, c: u8| {
        [
            (Role::Guard, a, 12),
            (Role::Scout, b, 9),
            (Role::Torchbearer, c, 9),
        ]
    };
    let party = |torch: i64, members: [(Role, u8, u8); 3], home: i64| PartyView {
        torch,
        members,
        home,
        total: 7,
    };
    Some(match name {
        "start" => party(30, members(12, 9, 9), 7),
        "mid-fight" => party(17, members(5, 9, 2), 7),
        "torch-out" => party(0, members(8, 6, 4), 6),
        "three-down" => party(3, members(0, 0, 0), 1),
        _ => return None,
    })
}

/// A name argument for an enemy of the English table (`enemy.<name>`), with the name as the
/// fallback text.
fn enemy(name: &str) -> Args {
    Args::new().key(
        keys::ARG_KIND,
        &format!("{}{name}", keys::ENEMY_PREFIX),
        name,
    )
}

fn fight_log() -> Vec<Message> {
    let member = |role| Args::new().key(keys::ARG_MEMBER, role_key(role), keys::FALLBACK_UNKNOWN);
    vec![
        Message::new(
            keys::MSG_ATTACKED,
            enemy("husk")
                .int(keys::ARG_DAMAGE, 2)
                .int(keys::ARG_LEFT, 3),
        ),
        Message::new(keys::MSG_ENEMY_NOTICED, enemy("spitter")),
        Message::new(
            keys::MSG_PARTY_HIT_ENEMY,
            enemy("husk")
                .key(
                    keys::ARG_MEMBER,
                    role_key(Role::Guard),
                    keys::FALLBACK_UNKNOWN,
                )
                .int(keys::ARG_DAMAGE, 3),
        ),
        Message::new(keys::MSG_MEMBER_DOWN, member(Role::Scout)),
        Message::new(keys::MSG_TORCH_OUT, Args::new()),
    ]
}

fn long_name_log() -> Vec<Message> {
    vec![
        Message::new(
            keys::MSG_ATTACKED,
            Args::new()
                .key(
                    keys::ARG_KIND,
                    "enemy.frost-wrapped-husk-of-the-deepest-hollow",
                    "Frost-wrapped Husk of the Deepest Hollow",
                )
                .int(keys::ARG_DAMAGE, 2)
                .int(keys::ARG_LEFT, 11),
        ),
        Message::new(keys::MSG_CLIMBED_OUT, Args::new()),
    ]
}

/// The message log fixtures: `quiet`, `fight`, `long-name`.
pub fn log_fixture(name: &str) -> Option<Vec<Message>> {
    Some(match name {
        "quiet" => Vec::new(),
        "fight" => fight_log(),
        "long-name" => long_name_log(),
        _ => return None,
    })
}

/// Draws the message log into `area`: a framed panel, each message wrapped to its width, the
/// newest lines at the bottom when they do not all fit. Everything after the frame is clipped to
/// the inside of the frame, so no write can reach the border.
pub fn draw_log(buf: &mut UiBuffer, env: &Env<'_>, area: Rect, messages: &[Message]) {
    let inner = frame(buf, env.atlas, env.strings, area, Some(keys::PANEL_LOG));
    let saved = buf.clip_rect();
    buf.clip(inner.intersect(saved));
    let width = usize::from(inner.w);
    let mut lines: Vec<String> = Vec::new();
    for m in messages {
        let text = m.text(env.strings);
        for l in wrap(env.atlas, &text, width, env.strings.wrap_rule()) {
            lines.push(l.text);
        }
    }
    let room = usize::from(inner.h);
    let skip = lines.len().saturating_sub(room);
    for (i, line) in lines.iter().skip(skip).enumerate() {
        let Ok(dy) = u16::try_from(i) else { break };
        buf.put_text(
            env.atlas,
            inner.x,
            inner.y.saturating_add(dy),
            line,
            ink::INK,
            ink::PANEL,
        );
    }
    buf.clip(saved);
}

/// Draws the party panel into `area`: the torch, the three members with a warmth meter, the
/// home count and the workers at home, each fitted to the width of the inside of the frame
/// (the short form first, then a cut ending in an ellipsis). The meter is drawn only when the
/// width holds it besides some text. Everything after the frame is clipped to the inside of
/// the frame, so no write can reach the border.
pub fn draw_party(buf: &mut UiBuffer, env: &Env<'_>, area: Rect, view: &PartyView) {
    let inner = frame(buf, env.atlas, env.strings, area, Some(keys::PANEL_PARTY));
    let saved = buf.clip_rect();
    buf.clip(inner.intersect(saved));
    let width = usize::from(inner.w);
    let fit_key = |key: &str, args: &Args, cells: usize| {
        fit(env.strings, env.atlas, &[Candidate { key, args }], cells)
    };
    let mut row = inner.y;

    let torch = fit_key(
        keys::HUD_TORCH,
        &Args::new().int(keys::ARG_N, view.torch),
        width,
    );
    let colour = if view.torch == 0 {
        ink::EMBER
    } else {
        ink::HOT
    };
    buf.put_text(env.atlas, inner.x, row, &torch, colour, ink::PANEL);
    row = row.saturating_add(1);

    let bar = 8u16;
    // The bar needs its own cells and one blank before it; with less than that and a cell of
    // text the member line gets the whole width and no bar.
    let with_bar = width > usize::from(bar) + 1;
    for (role, warmth, max) in view.members {
        let args = Args::new()
            .key(keys::ARG_ROLE, role_key(role), keys::FALLBACK_UNKNOWN)
            .int(keys::ARG_WARMTH, i64::from(warmth))
            .int(keys::ARG_MAX, i64::from(max));
        let key = if warmth == 0 {
            keys::HUD_MEMBER_DOWN
        } else {
            keys::HUD_MEMBER
        };
        let budget = if with_bar {
            width - usize::from(bar) - 1
        } else {
            width
        };
        let text = fit_key(key, &args, budget);
        let used = buf.put_text(env.atlas, inner.x, row, &text, ink::INK, ink::PANEL);
        if with_bar {
            let colour = if warmth == 0 { ink::EMBER } else { ink::ICE };
            buf.put_text(
                env.atlas,
                inner.x.saturating_add(used).saturating_add(1),
                row,
                &meter(u32::from(warmth), u32::from(max), bar),
                colour,
                ink::PANEL,
            );
        }
        row = row.saturating_add(1);
    }

    let home = fit_key(
        keys::HUD_HOME,
        &Args::new()
            .int(keys::ARG_N, view.home)
            .int(keys::ARG_TOTAL, view.total),
        width,
    );
    buf.put_text(env.atlas, inner.x, row, &home, ink::INK, ink::PANEL);
    row = row.saturating_add(1);

    let workers = fit_key(
        keys::COUNT_WORKERS,
        &Args::new().int(keys::ARG_N, view.home),
        width,
    );
    buf.put_text(env.atlas, inner.x, row, &workers, ink::DIM, ink::PANEL);
    buf.clip(saved);
}

/// The party panel's height in rows.
pub const PARTY_ROWS: u16 = 8;

/// The HUD fixtures: `start`, `fight`, `torch-out`, `frozen`, `denied`, and those of
/// [`crate::gallery_ruin::hud_fixture`].
pub fn hud_fixture(name: &str) -> Option<HudView> {
    let base = |torch: i64, tick: i64, members: [(Role, u8, u8); 3], home: i64| HudView {
        torch,
        tick,
        hash: "0123456789abcdef".to_string(),
        flags: Vec::new(),
        members,
        home,
        total: 7,
        steps: Some(5),
        messages: Vec::new(),
        thermal: false,
        ruin: RuinHud::default(),
    };
    let members = |a: u8, b: u8, c: u8| {
        [
            (Role::Guard, a, 12),
            (Role::Scout, b, 9),
            (Role::Torchbearer, c, 9),
        ]
    };
    let fight = HudView {
        flags: vec![Flag::Thermal],
        messages: fight_log(),
        thermal: true,
        ..base(17, 42, members(5, 9, 2), 7)
    };
    let torch_out = HudView {
        steps: None,
        messages: vec![Message::new(keys::MSG_TORCH_OUT, Args::new())],
        ..base(0, 90, members(8, 6, 4), 6)
    };
    let frozen = HudView {
        flags: vec![Flag::Volunteers, Flag::Frozen],
        steps: None,
        messages: vec![Message::new(keys::MSG_PARTY_FREEZES, Args::new())],
        ..base(3, 130, members(0, 0, 0), 1)
    };
    let denied = HudView {
        messages: vec![
            Message::new(keys::MSG_THERMAL_DENIED_SCOUT, Args::new()),
            Message::new(keys::MSG_CLIMB_DENIED, Args::new()),
        ],
        ..base(12, 7, members(12, 9, 9), 7)
    };
    Some(match name {
        "start" => base(30, 0, members(12, 9, 9), 7),
        "fight" => fight,
        "torch-out" => torch_out,
        "frozen" => frozen,
        "denied" => denied,
        // The ruin descent's states live in `gallery_ruin`.
        _ => return crate::gallery_ruin::hud_fixture(name),
    })
}

/// Draws a gallery entry and returns its buffer.
pub fn render(entry: &Entry, env: &Env<'_>) -> Result<UiBuffer, GalleryError> {
    let err = |what: String| GalleryError { line: 0, what };
    let grid = ui_grid(entry.window, 1, None);
    let mut buf = UiBuffer::new(grid.cols, grid.rows);
    buf.fill(buf.bounds(), UiCell::blank(ink::INK, ink::BACKGROUND));
    let bounds = buf.bounds();
    match entry.panel {
        PanelKind::Log => {
            let messages = log_fixture(&entry.fixture)
                .ok_or_else(|| err(format!("{}: no log fixture {}", entry.name, entry.fixture)))?;
            draw_log(&mut buf, env, bounds, &messages);
        }
        PanelKind::Party => {
            let view = party_fixture(&entry.fixture).ok_or_else(|| {
                err(format!(
                    "{}: no party fixture {}",
                    entry.name, entry.fixture
                ))
            })?;
            let bands = rows(bounds, &[None, Some(PARTY_ROWS)]);
            draw_party(&mut buf, env, bands[1], &view);
        }
        PanelKind::Sampler => {
            let messages = log_fixture(&entry.fixture)
                .ok_or_else(|| err(format!("{}: no log fixture {}", entry.name, entry.fixture)))?;
            let view = party_fixture("mid-fight")
                .ok_or_else(|| err(format!("{}: no party fixture", entry.name)))?;
            let bands = rows(bounds, &[None, Some(PARTY_ROWS)]);
            draw_log(&mut buf, env, bands[0], &messages);
            draw_party(&mut buf, env, bands[1], &view);
        }
        PanelKind::Hud => {
            let view = hud_fixture(&entry.fixture)
                .ok_or_else(|| err(format!("{}: no hud fixture {}", entry.name, entry.fixture)))?;
            let bands = rows(bounds, &[None, Some(HUD_ROWS)]);
            let mut ui = Ui::new();
            ui.begin_frame();
            draw_hud(&mut ui, &mut buf, env, bands[1], &view);
        }
        // The ruin descent's two panels, opened on a fresh `Ui` and drawn over the grid.
        PanelKind::Extraction => {
            let view =
                crate::gallery_ruin::extraction_fixture(&entry.fixture).ok_or_else(|| {
                    err(format!(
                        "{}: no extraction fixture {}",
                        entry.name, entry.fixture
                    ))
                })?;
            let mut ui = Ui::new();
            open_extraction(&mut ui, &view);
            ui.begin_frame();
            ui.draw(env, &mut buf);
        }
        PanelKind::Rescue => {
            let view = crate::gallery_ruin::rescue_fixture(&entry.fixture).ok_or_else(|| {
                err(format!(
                    "{}: no rescue fixture {}",
                    entry.name, entry.fixture
                ))
            })?;
            let mut ui = Ui::new();
            open_rescue(&mut ui, &view);
            ui.begin_frame();
            ui.draw(env, &mut buf);
        }
        PanelKind::Menu => {
            let mut ui = Ui::new();
            ui.open(Panel::Menu);
            ui.begin_frame();
            ui.draw(env, &mut buf);
        }
    }
    Ok(buf)
}
