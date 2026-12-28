//! The UI as a state machine: the modal stack, focus, hover and press, the message log, and the
//! inputs and actions in both directions.
//!
//! - Keys and pointer events go in as [`UiAction`]s; [`UiIntent`]s come out. Nothing here knows
//!   the game, so a panel cannot change it: opening a panel, moving focus and hovering change
//!   no game state, and only an intent can become a command.
//! - With a modal open, [`Ui::blocks_game`] and [`Ui::pauses_clock`] are true: the client turns no
//!   key into a game action, so the game takes no command.
//! - Hit-testing is by UI cell: `draw` records the rectangle of every row and button, and a
//!   pointer event is looked up in them, so the two cells of a wide glyph hit the same widget.

use crate::cell::UiBuffer;
use crate::gallery::Env;
use crate::grid::Hit;
use crate::input::{
    Button, Cursor, HudButton, Panel, Pointer, SettingsIntent, Step, UiAction, UiEvent, UiIntent,
};
use crate::keys;
use crate::layout::{Anchor, Rect, anchor, frame};
use crate::panels::ruin::RuinIntent;
use crate::text::{Args, display_cells};
use crate::views::{ConflictView, KeysView, SettingsView};
use crate::widgets::{
    Act, Item, ItemKind, Label, List, ListState, Look, Target, draw_key_hints, draw_list,
    draw_paragraph, first_enabled, key_hint_rows, paragraph_rows,
};
use std::collections::VecDeque;

/// How many message lines the scroll-back keeps.
pub const LOG_LINES: usize = 64;

#[derive(Debug, Clone)]
struct Modal {
    panel: Panel,
    title_key: &'static str,
    body_key: Option<&'static str>,
    /// The arguments of the body's placeholders (the key conflict prompt names a key and an
    /// action).
    body_args: Args,
    list: List,
    /// Set by `draw`: where the list is, so that scrolling knows its height.
    list_rect: Rect,
    /// Whether `draw` has laid this modal out (a modal never drawn has no list to be hidden).
    drawn: bool,
    /// The screen row of the row whose choice opened this modal (set for the quit and delete
    /// prompts). Where the grid is tall enough, this modal's first option is drawn on that row, so
    /// a second click on the same cell (a double click) lands on the first option, the safe one.
    /// `Ui::guard` covers a grid that is too short.
    anchor_row: Option<u16>,
}

impl Modal {
    fn new(
        panel: Panel,
        title_key: &'static str,
        body_key: Option<&'static str>,
        list: List,
    ) -> Modal {
        Modal {
            panel,
            title_key,
            body_key,
            body_args: Args::new(),
            list,
            list_rect: Rect::default(),
            drawn: false,
            anchor_row: None,
        }
    }
}

/// The UI state.
#[derive(Debug, Default)]
pub struct Ui {
    stack: Vec<Modal>,
    events: Vec<UiEvent>,
    hits: Vec<(Rect, Target)>,
    log: VecDeque<String>,
    hover: Option<Target>,
    pressed: Option<Target>,
    last_cell: Option<(u16, u16)>,
    cursor_hand: bool,
    /// What the settings panel and the key panel show, as the client last gave it.
    settings: SettingsView,
    keys: KeysView,
    /// The row of the key panel that waits for a key.
    capture: Option<u16>,
    /// The cell of the last click on a row that opened or closed a panel. A second click on that
    /// cell is dropped until the pointer moves, so a double click on "settings" or "keys" cannot
    /// press the row that appeared under it, and one on "back" cannot press the panel below.
    /// Confirmations need it too: the quit prompt is drawn with its safe row on the
    /// clicked cell, but a short grid pushes them away from it.
    guard: Option<(u16, u16)>,
    /// A row pushed a panel in the click being handled (the guard is taken from it).
    push_guard: bool,
    /// The panel that click pushed is a confirmation, whose first row is the safe answer.
    push_safe_first: bool,
    /// The guard was armed by a confirmation that opened: a press on its first row ("no") is let
    /// through, any other press on the guarded cell is dropped.
    guard_safe_first: bool,
}

impl Ui {
    pub fn new() -> Ui {
        Ui::default()
    }

    /// Whether a modal is open: the client then turns no key into a game action.
    pub fn blocks_game(&self) -> bool {
        !self.stack.is_empty()
    }

    /// Whether a clock that drives the game must stop: true exactly while a modal is open. A
    /// descent has no such clock, it moves one step per command.
    pub fn pauses_clock(&self) -> bool {
        !self.stack.is_empty()
    }

    /// The panels open now, bottom first.
    pub fn open_panels(&self) -> Vec<Panel> {
        self.stack.iter().map(|m| m.panel).collect()
    }

    /// The UI events since the last call, oldest first. Each is returned once.
    pub fn drain_events(&mut self) -> Vec<UiEvent> {
        std::mem::take(&mut self.events)
    }

    /// The cursor to show: a hand over an enabled button or row, an arrow elsewhere.
    pub fn cursor_hint(&self) -> Cursor {
        if self.cursor_hand {
            Cursor::Hand
        } else {
            Cursor::Arrow
        }
    }

    /// Adds lines to the scroll-back, keeping the last [`LOG_LINES`].
    pub fn push_messages(&mut self, lines: impl IntoIterator<Item = String>) {
        for line in lines {
            if self.log.len() == LOG_LINES {
                self.log.pop_front();
            }
            self.log.push_back(line);
        }
    }

    /// The scroll-back, oldest first.
    pub fn message_log(&self) -> impl Iterator<Item = &str> {
        self.log.iter().map(String::as_str)
    }

    /// The look of a HUD button: pressed, hovered or idle.
    pub fn button_look(&self, button: HudButton) -> Look {
        let t = Some(Target::Hud(button));
        if self.pressed == t {
            Look::Pressed
        } else if self.hover == t && self.stack.is_empty() {
            Look::Hover
        } else {
            Look::Idle
        }
    }

    /// Starts a frame: forgets the rectangles of the last one. The HUD then registers its buttons
    /// with [`Ui::add_hud_button`] and `draw` registers the modals.
    pub fn begin_frame(&mut self) {
        self.hits.clear();
    }

    /// Registers the cells of a HUD button (they answer only while no modal is open).
    pub fn add_hud_button(&mut self, rect: Rect, button: HudButton) {
        self.hits.push((rect, Target::Hud(button)));
    }

    fn event(&mut self, e: UiEvent) {
        self.events.push(e);
    }

    /// Opens a modal on top. [`Panel::Prompt`] and [`Panel::KeyConflict`] have no built-in content
    /// and open nothing here: use [`Ui::open_prompt`] and [`Ui::open_conflict`].
    pub fn open(&mut self, panel: Panel) {
        if matches!(panel, Panel::Prompt | Panel::KeyConflict) {
            return;
        }
        let modal = self.build_modal(panel);
        self.stack.push(modal);
        self.stack_changed();
        self.event(UiEvent::Open);
    }

    /// The modal stack grew or shrank: the pointer's hover, hand cursor and press belong to the
    /// old layout, so they are dropped, and the next `Move` recomputes them even on the same cell.
    fn stack_changed(&mut self) {
        self.hover = None;
        self.pressed = None;
        self.last_cell = None;
        self.cursor_hand = false;
        // A rebind waits only while the key panel is the top modal.
        if self.stack.last().map(|m| m.panel) != Some(Panel::Keys) {
            self.capture = None;
        }
    }

    // ---- the settings panel and the key panel -------------------------------------

    /// What the settings panel shows now. An open settings panel is redrawn from it, keeping its
    /// focus.
    pub fn set_settings_view(&mut self, view: SettingsView) {
        self.settings = view;
        self.refresh_modals();
    }

    /// What the key panel shows now. An open key panel is redrawn from it, keeping its focus.
    pub fn set_keys_view(&mut self, view: KeysView) {
        self.keys = view;
        self.refresh_modals();
    }

    /// The row of the key panel that waits for a key, if one does. While one does, the client uses
    /// the next key press to rebind that row's action and does not send it to the panel
    /// ([`Ui::end_capture`] ends the wait).
    pub fn capturing(&self) -> Option<u16> {
        self.capture
    }

    /// Stops waiting for a key (a key was taken, or Escape was pressed). The row is drawn as it
    /// was.
    pub fn end_capture(&mut self) {
        if self.capture.take().is_some() {
            self.refresh_modals();
        }
    }

    /// Opens the key conflict prompt over the key panel: `swap` and `keep` come back as
    /// [`SettingsIntent::Conflict`]. Focus starts on `keep`, the safe row.
    pub fn open_conflict(&mut self, view: &ConflictView) {
        let keep = Item::choice(
            Label::Key(keys::CONFLICT_KEEP, Args::new()),
            Act::CloseWith(UiIntent::Settings(SettingsIntent::Conflict { swap: false })),
            'k',
        );
        let swap = Item::choice(
            Label::Key(keys::CONFLICT_SWAP, Args::new()),
            Act::CloseWith(UiIntent::Settings(SettingsIntent::Conflict { swap: true })),
            's',
        );
        // A swap that would be refused is not offered: "keep" alone, and the body says why.
        let (body, items) = if view.can_swap {
            (keys::CONFLICT_BODY, vec![keep, swap])
        } else {
            (keys::CONFLICT_BODY_FIXED, vec![keep])
        };
        let mut modal = Modal::new(
            Panel::KeyConflict,
            keys::CONFLICT_TITLE,
            Some(body),
            List::new(items),
        );
        modal.body_args = Args::new().text(keys::ARG_KEY, &view.key).key(
            keys::ARG_ACTION,
            view.action,
            keys::FALLBACK_UNKNOWN,
        );
        self.stack.push(modal);
        self.stack_changed();
        self.event(UiEvent::Open);
    }

    /// The modal for `panel`, built from the views stored now.
    fn build_modal(&self, panel: Panel) -> Modal {
        build(panel, &self.log, &self.settings, &self.keys, self.capture)
    }

    /// Builds the rows of each open settings or key panel again from the
    /// stored views.
    fn refresh_modals(&mut self) {
        for index in 0..self.stack.len() {
            let panel = self.stack[index].panel;
            if !matches!(panel, Panel::Settings | Panel::Keys) {
                continue;
            }
            let fresh = self.build_modal(panel);
            let modal = &mut self.stack[index];
            // Focus stays on the same row when it is still there: the row with the same hot key,
            // or, for a row with none (the size or a key), the same place. Where the row set
            // changes, focus goes to the first row that can be chosen.
            let old = modal.list.items.get(modal.list.focus).and_then(|i| i.hot);
            let at = modal.list.focus;
            modal.list.items = fresh.list.items;
            let items = &modal.list.items;
            let same = match old {
                Some(hot) => items
                    .iter()
                    .position(|i| i.hot == Some(hot) && i.selectable()),
                None => items
                    .get(at)
                    .filter(|i| i.hot.is_none() && i.selectable())
                    .map(|_| at),
            };
            modal.list.focus = same.unwrap_or_else(|| first_enabled(items));
        }
    }

    /// The world rectangle to give `pointer_cell`: the real one with no modal open, an empty one
    /// while a modal is open, because a modal is opaque and may cover the world, so a pointer over
    /// it must reach the modal's rows and not the world.
    pub fn world_rect(&self, world: crate::grid::PxRect) -> crate::grid::PxRect {
        if self.blocks_game() {
            crate::grid::PxRect {
                x: world.x,
                y: world.y,
                w: 0,
                h: 0,
            }
        } else {
            world
        }
    }

    /// Opens a prompt the caller built: a title key, an optional body key and the rows. Focus
    /// starts on `focus` when that row can be focused.
    pub fn open_prompt(
        &mut self,
        title_key: &'static str,
        body_key: Option<&'static str>,
        items: Vec<Item>,
        focus: usize,
    ) {
        let mut list = List::new(items);
        list.set_focus(focus);
        self.stack
            .push(Modal::new(Panel::Prompt, title_key, body_key, list));
        self.stack_changed();
        self.event(UiEvent::Open);
    }

    /// Takes a pointer event given as what `pointer_cell` found: a UI cell goes to
    /// [`Ui::handle`] (built by `make`), the world or the outside gives nothing and clears the
    /// hover. A click over the world does nothing, so it gives no intent.
    pub fn handle_hit(
        &mut self,
        hit: Hit,
        make: impl FnOnce(u16, u16) -> Pointer,
    ) -> Vec<UiIntent> {
        match hit {
            Hit::Ui(col, row) => self.handle(UiAction::Pointer(make(col, row))),
            Hit::World | Hit::Outside => {
                // The pointer left the UI's cells: forget where it was, so coming back to the same
                // cell is a new `Move`.
                self.guard = None;
                self.stack_changed();
                Vec::new()
            }
        }
    }

    fn close_top(&mut self) {
        if self.stack.pop().is_some() {
            self.event(UiEvent::Close);
        }
        self.stack_changed();
    }

    // ---- input ---------------------------------------------------------------------------

    /// Takes one action and returns the intents it produced.
    pub fn handle(&mut self, action: UiAction) -> Vec<UiIntent> {
        let mut intents = Vec::new();
        match action {
            UiAction::Pointer(p) => self.pointer(p, &mut intents),
            UiAction::Open(panel) => {
                if self.stack.last().map(|m| m.panel) != Some(panel) {
                    self.open(panel);
                }
            }
            _ if self.stack.is_empty() => {}
            UiAction::Up | UiAction::Prev if self.top_is_log() => self.scroll_top(-1),
            UiAction::Down | UiAction::Next if self.top_is_log() => self.scroll_top(1),
            UiAction::Up | UiAction::Prev => self.move_focus(-1),
            UiAction::Down | UiAction::Next => self.move_focus(1),
            UiAction::Left | UiAction::Right => {
                // Only the settings panel's text-size row answers.
                let right = action == UiAction::Right;
                if let Some(top) = self.stack.len().checked_sub(1) {
                    let item = self.stack[top].list.focus;
                    if self.is_drawn(top, item)
                        && let Some(ItemKind::Enabled(Act::Step { down, up, .. })) =
                            self.stack[top].list.items.get(item).map(|i| i.kind)
                    {
                        self.event(UiEvent::Confirm);
                        intents.push(if right { up } else { down });
                    }
                }
            }
            // While a row waits for a key, Back stops the wait and leaves the panel open.
            UiAction::Back if self.capture.is_some() => self.end_capture(),
            UiAction::Back => self.close_top(),
            UiAction::Confirm if self.top_is_log() => self.close_top(),
            UiAction::Confirm => {
                if let Some(top) = self.stack.len().checked_sub(1) {
                    let focus = self.stack[top].list.focus;
                    self.activate(top, focus, &mut intents);
                }
            }
            UiAction::Char(c) => {
                if let Some(top) = self.stack.len().checked_sub(1)
                    && let Some(i) = self.stack[top].list.hot(c)
                {
                    // A hot key for a row that is not on the screen does nothing, not even move
                    // the focus onto it.
                    if self.is_drawn(top, i) {
                        self.stack[top].list.set_focus(i);
                        self.activate(top, i, &mut intents);
                    }
                }
            }
        }
        intents
    }

    /// Whether row `item` of modal `modal` was on the screen at the last draw: inside
    /// `top..top + drawn rows`. A modal not drawn yet has no layout to be hidden by.
    fn is_drawn(&self, modal: usize, item: usize) -> bool {
        let m = &self.stack[modal];
        !m.drawn || (item >= m.list.top && item - m.list.top < usize::from(m.list_rect.h))
    }

    fn top_is_log(&self) -> bool {
        self.stack.last().is_some_and(|m| m.panel == Panel::Log)
    }

    fn move_focus(&mut self, delta: isize) {
        let moved = self
            .stack
            .last_mut()
            .is_some_and(|m| m.list.move_focus(delta));
        if moved {
            self.event(UiEvent::Cursor);
        }
    }

    fn scroll_top(&mut self, lines: isize) {
        if let Some(m) = self.stack.last_mut() {
            let rows = usize::from(m.list_rect.h).max(1);
            m.list.scroll(lines, rows);
        }
    }

    fn activate(&mut self, modal: usize, item: usize, intents: &mut Vec<UiIntent>) {
        if modal + 1 != self.stack.len() {
            return;
        }
        // An option the last draw did not show cannot be chosen: not on a grid too short for any
        // row, and not a row at or past the drawn count (a hot key can name one).
        if !self.is_drawn(modal, item) {
            return;
        }
        let Some(kind) = self.stack[modal].list.items.get(item).map(|i| i.kind) else {
            return;
        };
        match kind {
            ItemKind::Info => {}
            ItemKind::Disabled => self.event(UiEvent::Deny),
            ItemKind::Enabled(act) => {
                self.event(UiEvent::Confirm);
                match act {
                    Act::Intent(i) => intents.push(i),
                    Act::Push(p) => {
                        // The row on the screen that was chosen: the modal this opens puts its
                        // first option on it (see `Modal::anchor_row`).
                        let row = {
                            let m = &self.stack[modal];
                            let offset =
                                u16::try_from(item.saturating_sub(m.list.top)).unwrap_or(u16::MAX);
                            m.list_rect.y.saturating_add(offset)
                        };
                        let drawn = self.stack[modal].drawn;
                        self.open(p);
                        // The quit prompt arms the same-cell guard even when the grid is too
                        // short to anchor it: the
                        // prompt is clamped at the bottom and its "yes" can land on the cell that
                        // opened it. The guard lets a press on the prompt's first row, "no",
                        // through (`guard_safe_first`), so a double click still answers the safe
                        // way.
                        let anchored = p == Panel::QuitConfirm;
                        self.push_guard = true;
                        self.push_safe_first = anchored;
                        if drawn
                            && anchored
                            && let Some(top) = self.stack.last_mut()
                        {
                            top.anchor_row = Some(row);
                        }
                    }
                    Act::Close => self.close_top(),
                    Act::Resume => {
                        self.close_top();
                        intents.push(UiIntent::Resume);
                    }
                    Act::CloseWith(i) => {
                        self.close_top();
                        intents.push(i);
                    }
                    Act::Step { press, .. } => intents.push(press),
                    Act::Capture(row) => {
                        // The same row again stops the wait; another row moves it.
                        self.capture = (self.capture != Some(row)).then_some(row);
                        self.refresh_modals();
                    }
                }
            }
        }
    }

    /// The target under a UI cell. With a modal open only the top modal's rows and body answer;
    /// with none open only the HUD buttons do.
    fn target_at(&self, col: u16, row: u16) -> Option<Target> {
        let top = self.stack.len().checked_sub(1);
        self.hits
            .iter()
            .rev()
            .find(|(rect, target)| {
                rect.contains(col, row)
                    && match (target, top) {
                        (Target::Item(m, _) | Target::Modal(m), Some(t)) => *m == t,
                        (Target::Hud(_), None) => true,
                        _ => false,
                    }
            })
            .map(|(_, t)| *t)
    }

    fn target_is_button(&self, target: Option<Target>) -> bool {
        match target {
            Some(Target::Hud(_)) => true,
            Some(Target::Item(m, i)) => self
                .stack
                .get(m)
                .and_then(|modal| modal.list.items.get(i))
                .is_some_and(|it| matches!(it.kind, ItemKind::Enabled(_))),
            _ => false,
        }
    }

    fn pointer(&mut self, p: Pointer, intents: &mut Vec<UiIntent>) {
        match p {
            Pointer::Move { col, row } => {
                // The pointer moved off the cell a click opened a panel on: clicks count again.
                if self.guard.is_some_and(|g| g != (col, row)) {
                    self.guard = None;
                }
                if self.last_cell == Some((col, row)) {
                    return;
                }
                self.last_cell = Some((col, row));
                let target = self.target_at(col, row);
                self.hover = target;
                self.cursor_hand = self.target_is_button(target);
                if let Some(Target::Item(m, i)) = target
                    && m + 1 == self.stack.len()
                    && self.stack[m].list.set_focus(i)
                {
                    self.event(UiEvent::Cursor);
                }
            }
            Pointer::Down {
                col,
                row,
                button: Button::Left,
            } => {
                // The second click of a double click on a row that opened a panel, or on the row
                // that closed one, is dropped (and so cannot press the row of the panel under a
                // prompt that just closed). After a confirmation opened it lets a press on the
                // prompt's first row, "no", through: that answers the safe way.
                let target = self.target_at(col, row);
                let safe = self.guard_safe_first
                    && matches!(target, Some(Target::Item(m, 0)) if m + 1 == self.stack.len());
                self.pressed = if self.guard == Some((col, row)) && !safe {
                    None
                } else {
                    target
                };
            }
            Pointer::Down {
                col,
                row,
                button: Button::Right,
            } => {
                // Back, but only for a right click inside the top modal: one outside it does
                // nothing, as a left click does (no accidental dismissal).
                if matches!(
                    self.target_at(col, row),
                    Some(Target::Item(..) | Target::Modal(_))
                ) {
                    self.close_top();
                }
            }
            Pointer::Up {
                col,
                row,
                button: Button::Left,
            } => {
                let pressed = self.pressed.take();
                self.push_guard = false;
                self.push_safe_first = false;
                if let Some(p) = pressed
                    && self.target_at(col, row) == Some(p)
                {
                    let before = self.stack.len();
                    self.click(p, intents);
                    // A click that opened a panel or closed one arms the guard on its cell.
                    if self.push_guard || self.stack.len() < before {
                        self.guard = Some((col, row));
                        self.guard_safe_first = self.push_guard && self.push_safe_first;
                        self.push_guard = false;
                        self.push_safe_first = false;
                    }
                }
            }
            Pointer::Down { .. } | Pointer::Up { .. } => {}
            Pointer::Wheel { dy } => {
                // Only a pointer known to be inside the list scrolls it.
                let over_list = self.stack.last().is_some_and(|m| {
                    self.last_cell
                        .is_some_and(|(c, r)| m.list_rect.contains(c, r))
                });
                if over_list {
                    self.scroll_top(isize::from(dy));
                }
            }
            Pointer::Leave => {
                self.guard = None;
                self.hover = None;
                self.pressed = None;
                self.last_cell = None;
                self.cursor_hand = false;
            }
        }
    }

    fn click(&mut self, target: Target, intents: &mut Vec<UiIntent>) {
        match target {
            Target::Item(m, i) => {
                if m + 1 == self.stack.len() {
                    self.stack[m].list.set_focus(i);
                    self.activate(m, i, intents);
                }
            }
            Target::Hud(button) if self.stack.is_empty() => {
                self.event(UiEvent::Confirm);
                match button {
                    HudButton::Menu => self.open(Panel::Menu),
                    HudButton::Log => self.open(Panel::Log),
                    HudButton::Thermal => intents.push(UiIntent::ToggleThermal),
                    // The ruin descent's context buttons answer with intents; the client opens the
                    // panel or sends the command.
                    HudButton::Climb => intents.push(UiIntent::Ruin(RuinIntent::OpenExtraction)),
                    HudButton::Thaw => intents.push(UiIntent::Ruin(RuinIntent::Thaw)),
                    HudButton::Rescue => intents.push(UiIntent::Ruin(RuinIntent::OpenRescue)),
                }
            }
            Target::Hud(_) | Target::Modal(_) => {}
        }
    }

    // ---- drawing -------------------------------------------------------------------------

    /// Draws every open modal, bottom to top, opaque, and records their cells for the pointer.
    /// Call [`Ui::begin_frame`] first (and register the HUD's buttons after it).
    pub fn draw(&mut self, env: &Env<'_>, buf: &mut UiBuffer) {
        let top = self.stack.len().saturating_sub(1);
        let bounds = buf.bounds();
        let (hover, pressed) = (self.hover, self.pressed);
        for index in 0..self.stack.len() {
            let modal = &mut self.stack[index];
            let area = modal_area(env, modal, bounds);
            let inner = frame(buf, env.atlas, env.strings, area, Some(modal.title_key));
            self.hits.push((area, Target::Modal(index)));
            // Rows are given out in this order, so a short grid keeps what matters: one visible
            // option first, then the body, a blank line under it, the rest of the options, and
            // the key hint last.
            let n_items = u16::try_from(modal.list.items.len()).unwrap_or(u16::MAX);
            let mut left = inner.h;
            let first_option = n_items.min(1).min(left);
            left -= first_option;
            let mut y = inner.y;
            if let Some(body) = modal.body_key {
                let text = env.strings.get(body, &modal.body_args);
                let rows = paragraph_rows(env, &text, inner.w).min(left);
                draw_paragraph(buf, env, Rect::new(inner.x, y, inner.w, rows), &text);
                left -= rows;
                y = y.saturating_add(rows);
                if rows > 0 && left > 0 {
                    y = y.saturating_add(1);
                    left -= 1;
                }
            }
            let more_options = n_items.saturating_sub(first_option).min(left);
            left -= more_options;
            let list_h = first_option + more_options;
            // The hint is drawn whole or not at all: one that wraps takes its rows from the bottom,
            // and a grid without room for all of them shows none.
            let hint_rows = key_hint_rows(env, inner.w);
            let hint_row = inner
                .y
                .saturating_add(inner.h)
                .saturating_sub(hint_rows.max(1));
            let list_rect = Rect::new(inner.x, y, inner.w, list_h);
            modal.list_rect = list_rect;
            modal.drawn = true;
            let item_of = |t: Option<Target>| match t {
                Some(Target::Item(m, i)) if m == index => Some(i),
                _ => None,
            };
            let state = ListState {
                hover: item_of(hover),
                pressed: item_of(pressed),
                active: index == top,
            };
            draw_list(
                buf,
                env,
                list_rect,
                &mut modal.list,
                index,
                state,
                &mut self.hits,
            );
            if left > 0 && left >= hint_rows {
                draw_key_hints(buf, env, (inner.x, hint_row), inner.w);
            }
        }
    }
}

/// The rectangle of a modal: centred unless it has an `anchor_row`, as wide as its widest row, its
/// title or the key hint wants (at least 24 cells; the body wraps to that width) and as tall as its
/// text and rows want, never past the buffer.
fn modal_area(env: &Env<'_>, modal: &Modal, bounds: Rect) -> Rect {
    let widest = modal
        .list
        .items
        .iter()
        .map(|it| display_cells(env.atlas, &it.label.text(env)))
        .max()
        .unwrap_or(0);
    let title = display_cells(env.atlas, &env.strings.get(modal.title_key, &Args::new()));
    // The key hint is counted too: a modal is wide enough to show it whole where the grid is.
    let hint = display_cells(env.atlas, &env.strings.get(keys::HINT_LIST, &Args::new()));
    let want_w = (widest + 4).max(title + 6).max(hint + 2).max(24);
    let w = u16::try_from(want_w).unwrap_or(u16::MAX).min(bounds.w);
    let inner_w = w.saturating_sub(2).max(1);
    // Heights are summed in `u32` and cut to the buffer, so a huge body or list cannot wrap.
    let body_rows = modal.body_key.map_or(0u32, |k| {
        let text = env.strings.get(k, &modal.body_args);
        u32::from(paragraph_rows(env, &text, inner_w)) + 1
    });
    let rows = u32::try_from(modal.list.items.len())
        .unwrap_or(u32::MAX)
        .max(1);
    // Frame (2) + body + the rows + the hint (one line, or the lines it wraps to on a narrow grid).
    let want_h = 2u32
        .saturating_add(body_rows)
        .saturating_add(rows)
        .saturating_add(u32::from(key_hint_rows(env, inner_w).max(1)));
    let h = u16::try_from(want_h.min(u32::from(bounds.h))).unwrap_or(bounds.h);
    let centred = anchor(bounds, w, h, Anchor::Center);
    // A modal opened from a row puts its first option on that row, when the grid is tall enough
    // to hold it there: the frame's top row and the body come above the option, so the top is
    // that many rows higher. Never past the buffer.
    let Some(row) = modal.anchor_row else {
        return centred;
    };
    let above = u16::try_from(body_rows.saturating_add(1)).unwrap_or(u16::MAX);
    let room = bounds.h.saturating_sub(h);
    let top = row
        .saturating_sub(above)
        .clamp(bounds.y, bounds.y.saturating_add(room));
    Rect::new(centred.x, top, centred.w, centred.h)
}

/// Left and Right step the text size. Enter or a click cycles it.
fn settings_items(view: &SettingsView) -> Vec<Item> {
    let text_label = match view.text_size {
        None => Label::Key(keys::SETTINGS_TEXTSIZE_AUTO, Args::new()),
        Some(n) => Label::Key(
            keys::SETTINGS_TEXTSIZE_FIXED,
            Args::new().int(keys::ARG_N, i64::from(n)),
        ),
    };
    let text = |step| UiIntent::Settings(SettingsIntent::TextSize(step));
    vec![
        Item {
            label: text_label,
            kind: ItemKind::Enabled(Act::Step {
                press: text(Step::Cycle),
                down: text(Step::Down),
                up: text(Step::Up),
            }),
            hot: None,
        },
        Item::choice(
            Label::Key(keys::SETTINGS_KEYS, Args::new()),
            Act::Push(Panel::Keys),
            'k',
        ),
        Item::choice(
            Label::Key(keys::SETTINGS_BACK, Args::new()),
            Act::Close,
            'b',
        ),
    ]
}

/// The rows of the key panel: one per action (the row waiting for a key says so), then the reset
/// and the way back.
fn keys_items(view: &KeysView, capture: Option<u16>) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for (i, row) in view.rows.iter().enumerate() {
        let at = u16::try_from(i).unwrap_or(u16::MAX);
        let label = if capture == Some(at) {
            Label::Key(
                keys::KEYS_ROW_CAPTURE,
                Args::new().key(keys::ARG_ACTION, row.action, keys::FALLBACK_UNKNOWN),
            )
        } else {
            Label::Key(
                keys::KEYS_ROW,
                Args::new()
                    .key(keys::ARG_ACTION, row.action, keys::FALLBACK_UNKNOWN)
                    .text(keys::ARG_KEYS, &row.keys),
            )
        };
        items.push(Item {
            label,
            kind: ItemKind::Enabled(Act::Capture(at)),
            hot: None,
        });
    }
    items.push(Item::choice(
        Label::Key(keys::KEYS_RESET, Args::new()),
        Act::Intent(UiIntent::Settings(SettingsIntent::ResetKeys)),
        'r',
    ));
    items.push(Item::choice(
        Label::Key(keys::KEYS_BACK, Args::new()),
        Act::Close,
        'b',
    ));
    items
}

fn build(
    panel: Panel,
    log: &VecDeque<String>,
    settings: &SettingsView,
    keys_view: &KeysView,
    capture: Option<u16>,
) -> Modal {
    match panel {
        // `open` never builds these two; the arm only completes the match.
        Panel::Prompt | Panel::KeyConflict => {
            Modal::new(panel, keys::PANEL_LOG, None, List::new(Vec::new()))
        }
        Panel::Settings => Modal::new(
            panel,
            keys::SETTINGS_TITLE,
            None,
            List::new(settings_items(settings)),
        ),
        Panel::Keys => Modal::new(
            panel,
            keys::KEYS_TITLE,
            None,
            List::new(keys_items(keys_view, capture)),
        ),
        Panel::Menu => Modal::new(
            panel,
            keys::MENU_TITLE,
            None,
            List::new(vec![
                Item::choice(Label::Key(keys::MENU_RESUME, Args::new()), Act::Resume, 'r'),
                Item::choice(
                    Label::Key(keys::MENU_SETTINGS, Args::new()),
                    Act::Push(Panel::Settings),
                    's',
                ),
                Item::choice(
                    Label::Key(keys::MENU_QUIT, Args::new()),
                    Act::Push(Panel::QuitConfirm),
                    'q',
                ),
            ]),
        ),
        Panel::QuitConfirm => {
            // "No" is the first row, and so the one focus starts on. Opened from the menu's "quit"
            // row, this modal puts its first row on the same row of the screen where it can
            // (`Modal::anchor_row`), so a second click there (a double click) answers the safe way
            // and never quits.
            let list = List::new(vec![
                Item::choice(Label::Key(keys::PROMPT_NO, Args::new()), Act::Close, 'n'),
                Item::choice(
                    Label::Key(keys::PROMPT_YES, Args::new()),
                    Act::Intent(UiIntent::Quit),
                    'y',
                ),
            ]);
            Modal::new(
                panel,
                keys::PROMPT_QUIT_TITLE,
                Some(keys::PROMPT_QUIT_BODY),
                list,
            )
        }
        Panel::Log => {
            let mut items: Vec<Item> = log
                .iter()
                .map(|l| Item::info(Label::Text(l.clone())))
                .collect();
            if items.is_empty() {
                items.push(Item::info(Label::Key(keys::LOG_EMPTY, Args::new())));
            }
            // The newest lines are at the bottom: open scrolled to the end.
            let mut list = List::new(items);
            list.top = usize::MAX;
            Modal::new(panel, keys::PANEL_LOG, None, list)
        }
    }
}
