//! Widgets: labels, paragraphs, the selectable list (which is also the choice menu and the
//! prompt's options), the meter and the key hints. The list also records which cells answer the
//! pointer ([`Target`]).
//!
//! A list row has one of five looks. Four differ in the marker in the row's first cell as well as
//! in colour, so a text frame shows them too: idle ` `, focused `>`, hovered `*` (the pointer rests
//! on the row but a key moved the focus away) and pressed `#`. A disabled option has the idle
//! marker and is dim. The look of a row never changes its width.

use crate::cell::{UiBuffer, UiCell, ink};
use crate::gallery::Env;
use crate::input::{HudButton, Panel, UiIntent};
use crate::keys;
use crate::layout::{Candidate, Rect, fit, fit_to_cells, meter};
use crate::text::Args;
use crate::wrap::wrap;

/// What a row says: a key and its arguments, or text that is already a message (the log).
#[derive(Debug, Clone)]
pub enum Label {
    Key(&'static str, Args),
    Text(String),
}

impl Label {
    pub fn text(&self, env: &Env<'_>) -> String {
        match self {
            Label::Key(key, args) => env.strings.get(key, args),
            Label::Text(t) => t.clone(),
        }
    }
}

/// What choosing an enabled row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Hand an intent to the client.
    Intent(UiIntent),
    /// Open another modal on top.
    Push(Panel),
    /// Close the top modal.
    Close,
    /// Close the top modal and tell the client the game runs again.
    Resume,
    /// Close the top modal, then hand an intent to the client: for prompts where choosing a row
    /// ends the question (the key conflict prompt, the Extraction panel, the Rescue prompt).
    CloseWith(UiIntent),
    /// A value row: Enter and a click give `press`, Left gives `down` and Right gives `up`.
    Step {
        press: UiIntent,
        down: UiIntent,
        up: UiIntent,
    },
    /// Start waiting for a key for row `.0` of the key panel; the same row again stops waiting.
    Capture(u16),
}

/// A row's behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// Can be chosen.
    Enabled(Act),
    /// Can be focused but not chosen: choosing it gives the deny event and no intent.
    Disabled,
    /// Plain text: never focused, never chosen.
    Info,
}

/// One row of a list.
#[derive(Debug, Clone)]
pub struct Item {
    pub label: Label,
    pub kind: ItemKind,
    /// The typed character that chooses this row.
    pub hot: Option<char>,
}

impl Item {
    pub fn choice(label: Label, act: Act, hot: char) -> Item {
        Item {
            label,
            kind: ItemKind::Enabled(act),
            hot: Some(hot),
        }
    }

    pub fn info(label: Label) -> Item {
        Item {
            label,
            kind: ItemKind::Info,
            hot: None,
        }
    }

    pub fn selectable(&self) -> bool {
        !matches!(self.kind, ItemKind::Info)
    }
}

/// A scrolling list with a focus that stays on a selectable row.
#[derive(Debug, Clone)]
pub struct List {
    pub items: Vec<Item>,
    pub focus: usize,
    /// The first visible row.
    pub top: usize,
}

impl List {
    pub fn new(items: Vec<Item>) -> List {
        let focus = items.iter().position(Item::selectable).unwrap_or(0);
        List {
            items,
            focus,
            top: 0,
        }
    }

    /// Moves the focus to the next (`delta` > 0) or previous selectable row, wrapping round.
    /// Returns whether it moved.
    pub fn move_focus(&mut self, delta: isize) -> bool {
        let n = self.items.len();
        if n == 0 || delta == 0 {
            return false;
        }
        let step = if delta > 0 { 1 } else { n - 1 };
        let mut at = self.focus;
        for _ in 0..n {
            at = (at + step) % n;
            if self.items[at].selectable() {
                let moved = at != self.focus;
                self.focus = at;
                return moved;
            }
        }
        false
    }

    /// Focuses row `i` if it can be focused. Returns whether the focus changed.
    pub fn set_focus(&mut self, i: usize) -> bool {
        if self.items.get(i).is_some_and(Item::selectable) && i != self.focus {
            self.focus = i;
            return true;
        }
        false
    }

    /// Scrolls so the focused row is inside a window of `rows` rows.
    pub fn ensure_visible(&mut self, rows: usize) {
        let rows = rows.max(1);
        // A list with nothing to focus (the log) keeps the top it was given.
        if self.items.iter().any(Item::selectable) {
            if self.focus < self.top {
                self.top = self.focus;
            } else if self.focus >= self.top + rows {
                self.top = self.focus + 1 - rows;
            }
        }
        self.top = self.top.min(self.items.len().saturating_sub(rows));
    }

    /// Scrolls by `lines` (the wheel) and keeps the focus on a visible, selectable row.
    pub fn scroll(&mut self, lines: isize, rows: usize) {
        let rows = rows.max(1);
        let max_top = self.items.len().saturating_sub(rows);
        let top = isize::try_from(self.top.min(max_top))
            .unwrap_or(0)
            .saturating_add(lines);
        self.top = usize::try_from(top.max(0)).unwrap_or(0).min(max_top);
        // Pull the focus back into view, on the nearest selectable row.
        let last = (self.top + rows).min(self.items.len()).saturating_sub(1);
        let want = self.focus.clamp(self.top, last);
        if want != self.focus {
            let nearest = (self.top..=last)
                .filter(|&i| self.items[i].selectable())
                .min_by_key(|&i| i.abs_diff(want));
            if let Some(i) = nearest {
                self.focus = i;
            }
        }
    }

    /// The row a typed character chooses.
    pub fn hot(&self, c: char) -> Option<usize> {
        let c = c.to_ascii_lowercase();
        self.items.iter().position(|it| it.hot == Some(c))
    }
}

/// What a cell of the screen answers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Row `.1` of modal `.0` of the stack.
    Item(usize, usize),
    /// A button of the docked HUD.
    Hud(HudButton),
    /// The inside of modal `.0` that is not a row (clicks there do nothing).
    Modal(usize),
}

/// The look of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Idle,
    Focus,
    Hover,
    Pressed,
    Disabled,
}

/// The marker, ink and background of a row look.
pub fn look_style(look: Look) -> (char, [u8; 3], [u8; 3]) {
    match look {
        Look::Idle => (' ', ink::INK, ink::PANEL),
        Look::Focus => ('>', ink::BACKGROUND, ink::ICE),
        Look::Hover => ('*', ink::ICE, ink::DIM),
        Look::Pressed => ('#', ink::BACKGROUND, ink::EMBER),
        Look::Disabled => (' ', ink::DIM, ink::PANEL),
    }
}

/// How a list is drawn this frame: which row the pointer is over and which is pressed.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListState {
    pub hover: Option<usize>,
    pub pressed: Option<usize>,
    /// Draw the focused row as focused (false when the list is not the top modal).
    pub active: bool,
}

/// Draws `list` into `rect`, one row per item from `list.top`, and records each visible row's
/// rectangle in `hits` as [`Target::Item`] of modal `modal`. Returns the rows drawn.
pub fn draw_list(
    buf: &mut UiBuffer,
    env: &Env<'_>,
    rect: Rect,
    list: &mut List,
    modal: usize,
    state: ListState,
    hits: &mut Vec<(Rect, Target)>,
) -> u16 {
    if rect.is_empty() {
        return 0;
    }
    list.ensure_visible(usize::from(rect.h));
    let saved = buf.clip_rect();
    buf.clip(rect.intersect(saved));
    let mut drawn = 0u16;
    for (n, i) in (list.top..list.items.len())
        .take(usize::from(rect.h))
        .enumerate()
    {
        let Ok(dy) = u16::try_from(n) else { break };
        let y = rect.y.saturating_add(dy);
        let item = &list.items[i];
        let look = match item.kind {
            ItemKind::Info => Look::Idle,
            _ if state.pressed == Some(i) => Look::Pressed,
            _ if state.active && i == list.focus => Look::Focus,
            _ if state.hover == Some(i) => Look::Hover,
            ItemKind::Disabled => Look::Disabled,
            ItemKind::Enabled(_) => Look::Idle,
        };
        let (marker, fg, bg) = look_style(look);
        buf.fill(Rect::new(rect.x, y, rect.w, 1), UiCell::blank(fg, bg));
        let text = item.label.text(env);
        let room = usize::from(rect.w).saturating_sub(2);
        let shown = fit_to_cells(env.atlas, &text, room);
        if item.selectable() {
            buf.put_char(env.atlas, rect.x, y, marker, fg, bg);
            buf.put_text(env.atlas, rect.x.saturating_add(2), y, &shown, fg, bg);
            hits.push((Rect::new(rect.x, y, rect.w, 1), Target::Item(modal, i)));
        } else {
            buf.put_text(env.atlas, rect.x, y, &shown, fg, bg);
        }
        drawn += 1;
    }
    // A mark on the last column when rows are hidden above or below.
    if list.top > 0 {
        buf.put_char(
            env.atlas,
            rect.x + rect.w - 1,
            rect.y,
            '^',
            ink::DIM,
            ink::PANEL,
        );
    }
    if list.top + usize::from(rect.h) < list.items.len() {
        buf.put_char(
            env.atlas,
            rect.x + rect.w - 1,
            rect.y + rect.h - 1,
            'v',
            ink::DIM,
            ink::PANEL,
        );
    }
    buf.clip(saved);
    drawn
}

/// A label: `key` with `args`, fitted to `width` cells, at `at` (column, row). Returns the
/// cells used.
pub fn draw_label(
    buf: &mut UiBuffer,
    env: &Env<'_>,
    at: (u16, u16),
    width: u16,
    key: &str,
    args: &Args,
    colour: [u8; 3],
) -> u16 {
    let text = fit(
        env.strings,
        env.atlas,
        &[Candidate { key, args }],
        usize::from(width),
    );
    buf.put_text(env.atlas, at.0, at.1, &text, colour, ink::PANEL)
}

/// A paragraph: `text` wrapped to the rectangle's width, as many lines as fit. Returns the rows
/// used.
pub fn draw_paragraph(buf: &mut UiBuffer, env: &Env<'_>, rect: Rect, text: &str) -> u16 {
    let mut used = 0u16;
    for line in wrap(
        env.atlas,
        text,
        usize::from(rect.w),
        env.strings.wrap_rule(),
    ) {
        if used >= rect.h {
            break;
        }
        buf.put_text(
            env.atlas,
            rect.x,
            rect.y.saturating_add(used),
            &line.text,
            ink::INK,
            ink::PANEL,
        );
        used += 1;
    }
    used
}

/// The rows a paragraph of `text` takes at `width` cells.
pub fn paragraph_rows(env: &Env<'_>, text: &str, width: u16) -> u16 {
    let n = wrap(env.atlas, text, usize::from(width), env.strings.wrap_rule()).len();
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// A meter: `#` for what is there and `.` for what is missing, `cells` wide.
pub fn draw_meter(
    buf: &mut UiBuffer,
    env: &Env<'_>,
    at: (u16, u16),
    cells: u16,
    value: u32,
    max: u32,
    colour: [u8; 3],
) {
    buf.put_text(
        env.atlas,
        at.0,
        at.1,
        &meter(value, max, cells),
        colour,
        ink::PANEL,
    );
}

/// The rows the key hints of the list modals take at `width` cells: one where the grid is wide
/// enough, more where it wraps (never cut).
pub fn key_hint_rows(env: &Env<'_>, width: u16) -> u16 {
    let text = env.strings.get(keys::HINT_LIST, &Args::new());
    paragraph_rows(env, &text, width)
}

/// The key hints of the list modals, dim, from `at` down: one line, or the lines it wraps to at
/// `width` cells (a hint is never cut).
pub fn draw_key_hints(buf: &mut UiBuffer, env: &Env<'_>, at: (u16, u16), width: u16) {
    let text = env.strings.get(keys::HINT_LIST, &Args::new());
    let lines = wrap(
        env.atlas,
        &text,
        usize::from(width),
        env.strings.wrap_rule(),
    );
    for (i, line) in lines.iter().enumerate() {
        let y = at.1.saturating_add(u16::try_from(i).unwrap_or(u16::MAX));
        buf.put_text(env.atlas, at.0, y, &line.text, ink::DIM, ink::PANEL);
    }
}

/// The row to focus first: the first one that can be chosen (0 when none can).
pub(crate) fn first_enabled(items: &[Item]) -> usize {
    items
        .iter()
        .position(|i| matches!(i.kind, ItemKind::Enabled(_)))
        .unwrap_or(0)
}
