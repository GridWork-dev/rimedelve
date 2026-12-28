//! The live window's UI: one `Ui`, its strings and atlas, and the pointer and key routing.
//!
//! The window gives a [`UiSession`] pixels and key presses; the session answers with intents, which
//! [`effects`] turns into what the client does. A pointer event is turned into a UI cell by
//! `pointer_cell` on the grid and world rectangle of the last frame drawn, with the world rectangle
//! emptied while a modal is open (a modal may cover the world). A click with no current layout
//! (after a resize, a scale change or a skipped frame) does nothing. With a modal open the keys go
//! to the UI and never to the key map ([`UiSession::route_input`]). The UI never touches the game:
//! only an intent becomes a command.

use crate::KeyAction;
use crate::keymap::{BindAction, KeyInput, Orientation};
use crate::settings_ctl::{Applied, Controls};
use crate::ui_host::{Frame, UiHost, frame_for_window_keyed};
use rimedelve_game::{Command, Event, Game};
use rimedelve_render::CellSize;
use rimedelve_save::settings::{Settings, SettingsSession};
use rimedelve_save::store::Store;
use rimedelve_ui::grid::{Hit, PxRect, UiGrid, largest_scale, pointer_cell};
use rimedelve_ui::input::{Button, Cursor, Panel, Pointer, SettingsIntent, UiAction, UiIntent};
use rimedelve_ui::messages::{Denials, messages_after};
use rimedelve_ui::panels::ruin::{RuinIntent, open_extraction, open_rescue};
use rimedelve_ui::ui::Ui;
use rimedelve_ui::views::{RuinViews, SettingsView};

mod pointer;
// Tests of the climb and rescue panels of a ruin descent.
#[cfg(test)]
mod ruin_tests;
pub use pointer::{
    CanvasBox, DomKind, DomPointer, PointerEvent, PointerOutcome, WHEEL_PAGE_LINES,
    button_from_dom, css_cursor, dom_pointer_events, wheel_lines_from_dom,
    wheel_lines_from_line_delta, wheel_lines_from_pixel_delta,
};

/// Physical pixels a trackpad scroll counts as one line of the wheel.
pub const WHEEL_LINE_PX: f32 = 20.0;

/// What the client does after the UI answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Apply this command to the game (as the key that means it would).
    Command(Command),
    /// Leave the game.
    Quit,
    /// A row of the settings or key panel: the host changes the settings through
    /// [`UiSession::apply_settings`], which needs its store.
    Settings(SettingsIntent),
}

/// What each intent means to the client. `Resume` needs nothing: the UI has closed the menu.
pub fn effects(intents: &[UiIntent]) -> Vec<Effect> {
    intents
        .iter()
        .filter_map(|intent| match intent {
            UiIntent::ToggleThermal => Some(Effect::Command(Command::ToggleThermal)),
            UiIntent::Quit => Some(Effect::Quit),
            UiIntent::Settings(s) => Some(Effect::Settings(*s)),
            UiIntent::Resume => None,
            // The ruin panels send the commands the keys `u` and `f` send (the script grammar's
            // `Climb` and `Thaw`). A skip is free and changes nothing; the two Open intents never
            // get here, `UiSession` answers them by opening the panel.
            UiIntent::Ruin(RuinIntent::Climb) => Some(Effect::Command(Command::Climb)),
            UiIntent::Ruin(RuinIntent::Thaw) => Some(Effect::Command(Command::Thaw)),
            UiIntent::Ruin(
                RuinIntent::Skip | RuinIntent::OpenExtraction | RuinIntent::OpenRescue,
            ) => None,
        })
        .collect()
}

/// A DOM-style key name (`ArrowUp`, `Enter`, `a`) as the UI's action, or `None` for a key the
/// UI does not use. `shift` turns Tab into Prev.
pub fn ui_action_for_key(name: &str, shift: bool) -> Option<UiAction> {
    Some(match name {
        "ArrowUp" => UiAction::Up,
        "ArrowDown" => UiAction::Down,
        "ArrowLeft" => UiAction::Left,
        "ArrowRight" => UiAction::Right,
        "Enter" | " " => UiAction::Confirm,
        "Escape" => UiAction::Back,
        "Tab" if shift => UiAction::Prev,
        "Tab" => UiAction::Next,
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !c.is_control() => UiAction::Char(c),
                _ => return None,
            }
        }
    })
}

/// A pointer position in whole physical pixels, floored (never rounded: a position 5.9 pixels in is
/// in the sixth pixel, and -0.5 is outside the window). A position that is not finite is far
/// outside.
pub fn physical_px(x: f64, y: f64) -> (i32, i32) {
    let floor = |v: f64| {
        if v.is_finite() {
            v.floor().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
        } else {
            i32::MIN
        }
    };
    (floor(x), floor(y))
}

/// The keys of a modal that act once per press, by what they print: a held one repeats nothing
/// (the menu's Escape, Space and Enter must not fire again and again, or cross the boundary of a
/// modal that their own first press opened or closed).
fn acts_once_per_press(name: &str) -> bool {
    matches!(name, "Escape" | " " | "Enter")
}

/// Whether a game action acts once per press: the menu, a wait and a toggle of thermal sight.
/// Held movement keys keep repeating.
fn action_acts_once(action: KeyAction) -> bool {
    matches!(
        action,
        KeyAction::OpenMenu | KeyAction::Command(Command::Wait | Command::ToggleThermal)
    )
}

/// Where a key goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyRoute {
    /// Nothing: a key the map does not use, a repeat of a one-shot key, or a repeat of a press that
    /// is being swallowed (one that opened the menu, closed a modal or went to the waiting key
    /// panel).
    Ignored,
    /// A modal is open: the UI took the key and answered with these intents.
    Ui(Vec<UiIntent>),
    /// No modal is open: the key map's action.
    Game(KeyAction),
    /// The key panel waits for a key: this press is for [`UiSession::capture_key`], which binds it
    /// (or ends the wait, for Escape).
    Capture(KeyInput),
}

/// The wheel's whole lines, with the fraction left over carried to the next event, so a trackpad
/// that sends a few pixels at a time still scrolls a line per [`WHEEL_LINE_PX`].
#[derive(Debug, Default, Clone, Copy)]
struct WheelAccum {
    rest: f32,
}

impl WheelAccum {
    /// Adds `lines` (positive down) and returns the whole lines now due.
    fn add(&mut self, lines: f32) -> i16 {
        if !lines.is_finite() {
            return 0;
        }
        self.rest += lines;
        let whole = self.rest.trunc();
        self.rest -= whole;
        whole.clamp(-100.0, 100.0) as i16
    }
}

/// The window's UI: the state, the locale's strings and atlas, and where the last frame put
/// the grid and the world.
pub struct UiSession {
    host: UiHost,
    ui: Ui,
    /// The grid and world rectangle of the frame on the screen now: `None` between a change of
    /// geometry (or a skipped frame) and the next drawn frame, so nothing is hit in a stale one.
    layout: Option<(UiGrid, PxRect)>,
    /// The layout of the last frame drawn, to see when it changes.
    last_layout: Option<(UiGrid, PxRect)>,
    pointer: Option<(i32, i32)>,
    last_hit: Option<Hit>,
    /// The key whose press opened the menu, closed a modal or went to the waiting key panel: its
    /// repeats are swallowed until it is released.
    consumed: Option<String>,
    wheel: WheelAccum,
    /// The hover or the cursor changed while a frame was drawn: draw once more.
    dirty: bool,
    /// The key map and the text size: what a key means, and how big the UI is.
    controls: Controls,
    /// The camera's orientation the movement keys are read at. The native window sets it before
    /// each key press; the page's camera does not turn, so there it stays north-up.
    orientation: Orientation,
    /// Whether the frame on the screen is the docked one, with the HUD and the modals. False for
    /// the GPU scene (`--scene`, `?scene=1`), which draws no docked UI. Escape then opens no menu,
    /// since nobody could see it: it closes the window, and the page ignores it.
    docked: bool,
    /// What the settings panel shows now: the document's values and the window's largest text.
    view: SettingsView,
    /// What the HUD's climb and rescue buttons open, built again with every frame and command.
    ruin: Option<RuinViews>,
}

impl Default for UiSession {
    fn default() -> UiSession {
        UiSession::new()
    }
}

impl UiSession {
    /// The English session: nothing open, no frame drawn yet.
    pub fn new() -> UiSession {
        let mut session = UiSession {
            host: UiHost::english(),
            ui: Ui::new(),
            layout: None,
            last_layout: None,
            pointer: None,
            last_hit: None,
            consumed: None,
            wheel: WheelAccum::default(),
            dirty: false,
            controls: Controls::default(),
            orientation: Orientation::NORTH_UP,
            docked: true,
            view: SettingsView::default(),
            ruin: None,
        };
        // The panels show the defaults until the host gives the player's settings.
        session.load_settings(&Settings::default());
        session
    }

    /// The strings and atlas the UI pass draws with.
    pub fn host(&self) -> &UiHost {
        &self.host
    }

    // ---- the key map and the settings ---------------------------------

    /// Takes the player's settings: the key map, the text size and what the panels show. The
    /// host calls it once its settings are read.
    pub fn load_settings(&mut self, settings: &Settings) {
        let max = self.view.text_size_max;
        self.controls = Controls::new(settings);
        self.controls.set_text_size_max(max);
        self.show_settings();
        self.ui
            .set_keys_view(self.controls.keys_view(&self.host.strings));
    }

    /// Tells the session whether the frame on the screen is the docked one (the host calls it after
    /// it has drawn).
    pub fn set_docked(&mut self, docked: bool) {
        self.docked = docked;
    }

    /// Escape with no modal open: opens the pause menu and says so, but only where the docked UI
    /// is on the screen. Where it is not (the GPU scene), nothing opens and the host decides: the
    /// window closes, the page does nothing.
    pub fn open_menu_if_docked(&mut self) -> bool {
        if self.docked {
            self.open(Panel::Menu);
        }
        self.docked
    }

    /// Sets the camera's orientation the movement keys are read at.
    pub fn set_orientation(&mut self, orientation: Orientation) {
        self.orientation = orientation;
    }

    /// The text size the player chose, for the frame: `None` is automatic.
    pub fn text_size(&self) -> Option<u8> {
        self.controls.text_size()
    }

    /// The key map, for a host that wants to read a key (and tests).
    pub fn controls(&self) -> &Controls {
        &self.controls
    }

    /// Gives the settings panel the document's values and the window's largest text size.
    fn show_settings(&mut self) {
        self.view = self.controls.settings_view();
        self.ui.set_settings_view(self.view.clone());
    }

    /// Shows what a change did: the panels draw the new values, the key panel its new keys, the
    /// conflict prompt opens, a wait for a key ends.
    fn show(&mut self, done: &Applied) {
        self.show_settings();
        if done.keys {
            self.ui
                .set_keys_view(self.controls.keys_view(&self.host.strings));
        }
        if done.capture_ended {
            self.ui.end_capture();
        }
        if let Some(conflict) = &done.conflict {
            self.ui.open_conflict(conflict);
        }
    }

    /// Applies a change the settings panel asked for (an [`Effect::Settings`]) to `session` and
    /// `store`, and says what the host must do about it ([`Applied`]).
    pub fn apply_settings(
        &mut self,
        intent: SettingsIntent,
        session: &mut SettingsSession,
        store: &mut dyn Store,
    ) -> Applied {
        let done = self.controls.apply(intent, session, store);
        self.show(&done);
        if done.text_size {
            // The grid is laid out again with the next frame.
            self.forget_layout();
        }
        done
    }

    /// Takes the press of the key the key panel waited for ([`KeyRoute::Capture`]).
    pub fn capture_key(
        &mut self,
        input: &KeyInput,
        session: &mut SettingsSession,
        store: &mut dyn Store,
    ) -> Applied {
        let Some(row) = self.ui.capturing() else {
            return Applied::default();
        };
        let done = self
            .controls
            .capture(row, input, session, store, &self.host.strings);
        self.show(&done);
        done
    }

    /// Draws the frame for the window now: the world, the HUD and any open modal, remembering
    /// where they are so the pointer is looked up in this layout. A frame whose layout differs
    /// from the last one cancels a pending press, and the hover and the cursor are worked out
    /// again in the new layout (and after a key opened or closed a modal): the pointer has not
    /// moved but what is under it has.
    pub fn frame(&mut self, game: &Game, window: (u32, u32), factor: u32, cell: CellSize) -> Frame {
        let text = self.controls.text_size();
        // The HUD's thaw hint names the key the player bound to Thaw. The key panel writes a letter
        // as a capital; the hint is a sentence ("f thaws the door"), so the label is lowercased.
        let thaw = self
            .controls
            .keymap()
            .labels_of(BindAction::Thaw, &self.host.strings)
            .to_lowercase();
        let frame = frame_for_window_keyed(
            &self.host,
            &mut self.ui,
            game,
            window,
            factor,
            cell,
            None,
            text,
            &thaw,
        );
        self.ruin = Some(frame.ruin);
        // The largest text this window allows is what the settings panel steps up to.
        let logical = (
            window.0 / frame.grid.factor.max(1),
            window.1 / frame.grid.factor.max(1),
        );
        let max = u8::try_from(largest_scale(logical)).unwrap_or(u8::MAX);
        if self.controls.set_text_size_max(max) {
            self.view.text_size_max = max;
            self.ui.set_settings_view(self.view.clone());
        }
        let layout = (frame.grid, frame.world_px);
        if self.last_layout != Some(layout) {
            self.cancel_pointer();
        }
        self.last_layout = Some(layout);
        self.layout = Some(layout);
        if let Some(px) = self.pointer
            && self.pointer_moved(px)
        {
            self.dirty = true;
        }
        frame
    }

    /// [`UiSession::frame`] with the hover folded in: when the frame found the hover or the cursor
    /// changed under the still pointer (a resize moved the layout, a key closed a modal), the frame
    /// is composed again in the layout it just found, so the one picture that is presented already
    /// shows it and no second frame is asked for. The frame the caller presents is the returned
    /// one; [`UiSession::take_dirty`] is false afterwards.
    pub fn frame_settled(
        &mut self,
        game: &Game,
        window: (u32, u32),
        factor: u32,
        cell: CellSize,
    ) -> Frame {
        let frame = self.frame(game, window, factor, cell);
        if self.take_dirty() {
            return self.frame(game, window, factor, cell);
        }
        frame
    }

    /// Whether the last frame found the hover or the cursor changed, and so wants another draw.
    /// Reading it clears it.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// The layout is not known: after a resize, a scale change or a frame the window skipped,
    /// until the next frame is drawn. A pointer event in between hits nothing. A pending press
    /// is cancelled.
    pub fn invalidate(&mut self) {
        self.layout = None;
        self.cancel_pointer();
    }

    /// The frame on the screen is not a docked one (skipped, or another draw path): hit nothing.
    pub fn forget_layout(&mut self) {
        self.layout = None;
    }

    /// Drops hover, the hand cursor and any pending press, and forgets the cell the pointer was
    /// over, so the next move is worked out afresh.
    fn cancel_pointer(&mut self) {
        self.ui.handle(UiAction::Pointer(Pointer::Leave));
        self.last_hit = None;
        self.drain();
    }

    /// Drops the UI's own events (the focus moved, a modal opened): nothing here reads them, and
    /// their queue must not grow.
    fn drain(&mut self) {
        self.ui.drain_events();
    }

    /// Whether a modal is open: the keys go to the UI and the game takes no command.
    pub fn blocks_game(&self) -> bool {
        self.ui.blocks_game()
    }

    /// Whether a clock that drives the game must stop (true exactly while a modal is open). A
    /// descent has no such clock: it moves one step per command.
    pub fn pauses_clock(&self) -> bool {
        self.ui.pauses_clock()
    }

    /// The panels open now, bottom first.
    pub fn open_panels(&self) -> Vec<Panel> {
        self.ui.open_panels()
    }

    /// The cursor to show: a hand over an enabled button or row, an arrow elsewhere.
    pub fn cursor(&self) -> Cursor {
        self.ui.cursor_hint()
    }

    /// The scroll-back, oldest first.
    pub fn log(&self) -> Vec<String> {
        self.ui.message_log().map(str::to_string).collect()
    }

    /// Adds what command `cmd` said to the scroll-back: its own `events` (what `Game::apply`
    /// returned) and its own denial. Never `Game::last_events`: that keeps the last action that
    /// had events, so a blocked move or a toggle would add the old lines again.
    pub fn note_command(&mut self, game: &Game, cmd: Command, events: &[Event]) {
        // The ruin views follow the game, so a click that comes before the next frame is checked
        // against the game as it is now.
        self.ruin = Some(RuinViews::for_game(game, None));
        let denied = Denials {
            thermal: matches!(cmd, Command::ToggleThermal)
                .then(|| game.thermal_denial())
                .flatten(),
            climb: matches!(cmd, Command::Climb) && game.climb_denied(),
            // A refused thaw says why in the scroll-back too.
            thaw: matches!(cmd, Command::Thaw)
                .then(|| game.thaw_denial())
                .flatten(),
        };
        let lines: Vec<String> = messages_after(game, events, denied)
            .iter()
            .map(|m| m.text(&self.host.strings))
            .collect();
        self.ui.push_messages(lines);
    }

    /// What is under the physical pixel `px` in the current layout, or `None` with no layout.
    pub fn hit_at(&self, px: (i32, i32)) -> Option<Hit> {
        let (grid, world) = self.layout?;
        Some(pointer_cell(px, &grid, self.ui.world_rect(world)))
    }

    /// The pointer moved to `px` (physical pixels). Returns whether the picture can have changed
    /// (the pointer is over another cell or another part of the window), so the window redraws.
    pub fn pointer_moved(&mut self, px: (i32, i32)) -> bool {
        self.pointer = Some(px);
        let Some(hit) = self.hit_at(px) else {
            return false;
        };
        self.ui
            .handle_hit(hit, |col, row| Pointer::Move { col, row });
        self.drain();
        let changed = self.last_hit != Some(hit);
        self.last_hit = Some(hit);
        changed
    }

    /// A mouse button went down (`pressed`) or up at the last pointer position. With no current
    /// layout nothing happens.
    pub fn button(&mut self, button: Button, pressed: bool) -> Vec<UiIntent> {
        let Some(px) = self.pointer else {
            return Vec::new();
        };
        let Some(hit) = self.hit_at(px) else {
            return Vec::new();
        };
        let intents = self.ui.handle_hit(hit, |col, row| {
            if pressed {
                Pointer::Down { col, row, button }
            } else {
                Pointer::Up { col, row, button }
            }
        });
        self.drain();
        self.open_ruin_panels(intents)
    }

    /// Answers the HUD's climb and rescue buttons: the panel is opened here and the intent goes no
    /// further. Every other intent passes through, but the ruin's own intents are checked against
    /// the game as it is now, not as the frame under the pointer drew it (the views are rebuilt
    /// after every command, [`UiSession::note_command`]): a button whose condition no longer holds
    /// (the party has left the entrance, or has nothing to thaw in reach) opens nothing and sends
    /// nothing.
    fn open_ruin_panels(&mut self, intents: Vec<UiIntent>) -> Vec<UiIntent> {
        let mut out = Vec::with_capacity(intents.len());
        let views = self.ruin;
        for intent in intents {
            match intent {
                UiIntent::Ruin(RuinIntent::OpenExtraction) => {
                    if let Some(views) = views.filter(|v| v.at_entrance) {
                        open_extraction(&mut self.ui, &views.extraction);
                    }
                }
                UiIntent::Ruin(RuinIntent::OpenRescue) => {
                    if let Some(rescue) = views.and_then(|v| v.rescue) {
                        open_rescue(&mut self.ui, &rescue);
                    }
                }
                UiIntent::Ruin(RuinIntent::Climb) => {
                    if views.is_some_and(|v| v.at_entrance) {
                        out.push(intent);
                    }
                }
                UiIntent::Ruin(RuinIntent::Thaw) => {
                    if views.is_some_and(|v| v.thaw.is_some()) {
                        out.push(intent);
                    }
                }
                other => out.push(other),
            }
        }
        self.drain();
        out
    }

    /// The wheel turned `lines` lines (positive down; may be a fraction): whole lines go to the
    /// list under the pointer, the rest waits for the next event. Returns whether a whole line was
    /// due.
    pub fn wheel(&mut self, lines: f32) -> bool {
        let dy = self.wheel.add(lines);
        if dy != 0 {
            self.ui.handle(UiAction::Pointer(Pointer::Wheel { dy }));
            self.drain();
        }
        dy != 0
    }

    /// The pointer left the window.
    pub fn leave(&mut self) {
        self.pointer = None;
        self.wheel = WheelAccum::default();
        self.cancel_pointer();
    }

    /// The window lost focus: the pointer, any pending press and the wheel's remainder are
    /// forgotten, and so is the key whose repeats were being swallowed.
    pub fn lose_focus(&mut self) {
        self.consumed = None;
        self.leave();
    }

    /// A key, as a DOM-style name, was released.
    pub fn key_released(&mut self, name: &str) {
        self.key_released_input(&KeyInput::from_name(name));
    }

    /// A key was released: if its repeats were being swallowed, that ends.
    pub fn key_released_input(&mut self, input: &KeyInput) {
        if self.consumed.as_deref() == Some(input.code()) {
            self.consumed = None;
        }
    }

    /// Where a key press goes, for a key known by its name alone:
    ///
    /// - the repeats of a press that opened the menu or closed a modal are swallowed until that key
    ///   is released, so a held Escape or Space does not close the menu and then act in the game;
    /// - a repeat of Escape, Space or Enter, or of a thermal toggle, does nothing;
    /// - with a modal open the key is the UI's (a key it does not use is swallowed too);
    /// - otherwise it is the key map's, and held movement keys keep repeating.
    pub fn route_key(&mut self, name: &str, repeat: bool, shift: bool) -> KeyRoute {
        self.route_key_as(name, name, repeat, shift)
    }

    /// [`UiSession::route_key`] for a platform that has two names for one key: `ui_name` is what
    /// the key prints (the DOM's `key`: the UI's hot keys are characters), `game_name` the name of
    /// the physical key (a QWERTY letter), which is what the key map goes by.
    pub fn route_key_as(
        &mut self,
        ui_name: &str,
        game_name: &str,
        repeat: bool,
        shift: bool,
    ) -> KeyRoute {
        let physical = KeyInput::from_name(game_name);
        self.route_input(&KeyInput::new(physical.code(), ui_name), repeat, shift)
    }

    /// Where a key press goes, for a press that carries its physical key and what it prints: this
    /// is the one place the routing is decided. The rules of [`UiSession::route_key`] hold, and:
    ///
    /// - while the key panel waits for a key the press is the panel's ([`KeyRoute::Capture`]),
    ///   whatever the key is, and its repeats do nothing;
    /// - the key map is the player's, read at the camera's orientation, and learns what each key
    ///   prints so the key panel can name it.
    pub fn route_input(&mut self, input: &KeyInput, repeat: bool, shift: bool) -> KeyRoute {
        let atlas = &self.host.atlas;
        if self
            .controls
            .keymap_mut()
            .observe(input, &|c| atlas.lookup(c).is_some())
        {
            self.ui
                .set_keys_view(self.controls.keys_view(&self.host.strings));
        }
        let hold = input.code();
        if self.consumed.as_deref() == Some(hold) {
            if repeat {
                return KeyRoute::Ignored;
            }
            // A fresh press of the same key: the old hold is over.
            self.consumed = None;
        }
        if self.ui.capturing().is_some() {
            if repeat {
                return KeyRoute::Ignored;
            }
            // The press is the panel's and its repeats are swallowed: a key held on must not answer
            // the conflict prompt it opened, nor act as a hot key of the panel (`r` resets every
            // key).
            self.consumed = Some(hold.to_string());
            return KeyRoute::Capture(input.clone());
        }
        if self.ui.blocks_game() {
            if repeat && acts_once_per_press(input.key()) {
                return KeyRoute::Ignored;
            }
            let depth = self.ui.open_panels().len();
            let intents = ui_action_for_key(input.key(), shift)
                .map(|action| self.ui.handle(action))
                .unwrap_or_default();
            self.drain();
            if self.ui.open_panels().len() < depth {
                // This press closed a modal, perhaps one over another (the quit prompt over the
                // menu). Its repeats are neither for the modal below nor for the game; a fresh
                // press of the key is.
                self.consumed = Some(hold.to_string());
            }
            return KeyRoute::Ui(self.open_ruin_panels(intents));
        }
        match self.controls.keymap().action_for(input, self.orientation) {
            Some(action) if repeat && action_acts_once(action) => KeyRoute::Ignored,
            Some(KeyAction::OpenMenu) => {
                // The press opens the menu: its repeats must not reach the menu's own rows.
                self.consumed = Some(hold.to_string());
                KeyRoute::Game(KeyAction::OpenMenu)
            }
            Some(action) => KeyRoute::Game(action),
            None => KeyRoute::Ignored,
        }
    }

    /// [`UiSession::route_key_as`], and whether the browser should leave the key alone (the page
    /// calls `preventDefault`): that is a different thing from the key producing an action.
    pub fn route_key_for_page(
        &mut self,
        ui_name: &str,
        game_name: &str,
        repeat: bool,
        shift: bool,
    ) -> (KeyRoute, bool) {
        let physical = KeyInput::from_name(game_name);
        self.route_input_for_page(&KeyInput::new(physical.code(), ui_name), repeat, shift)
    }

    /// [`UiSession::route_input`], and whether the browser should leave the key alone:
    ///
    /// - a key the game took (a move, a wait, a zoom, a thermal toggle) is the game's, and so is
    ///   the repeat of one that acts once per press (held Space must not scroll the page);
    /// - with a modal open the arrows, Enter, Space, Escape and Tab are the UI's, whether or not
    ///   they changed anything (and so are their repeats); a printable key is the UI's only when
    ///   it was a hot key of the modal, that is, when it gave an intent or changed the panels;
    /// - a key the key panel waits for is the panel's, whatever it is;
    /// - Escape with no modal open opens the menu and is left to the browser too (Escape ends
    ///   a full screen whatever the page does); a key nothing maps and the browser's own keys are
    ///   not the game's.
    pub fn route_input_for_page(
        &mut self,
        input: &KeyInput,
        repeat: bool,
        shift: bool,
    ) -> (KeyRoute, bool) {
        let blocking = self.ui.blocks_game();
        let waiting = self.ui.capturing().is_some();
        let panels = self.open_panels();
        let route = self.route_input(input, repeat, shift);
        let ui_action = ui_action_for_key(input.key(), shift);
        let not_a_char = |a: Option<UiAction>| a.is_some_and(|a| !matches!(a, UiAction::Char(_)));
        let prevent = match &route {
            KeyRoute::Ui(intents) => match ui_action {
                Some(UiAction::Char(_)) => !intents.is_empty() || self.open_panels() != panels,
                Some(_) => true,
                None => false,
            },
            KeyRoute::Capture(_) => true,
            KeyRoute::Game(KeyAction::OpenMenu) => false,
            KeyRoute::Game(_) => true,
            KeyRoute::Ignored if waiting => true,
            KeyRoute::Ignored if blocking => not_a_char(ui_action),
            KeyRoute::Ignored => self
                .controls
                .keymap()
                .action_for(input, self.orientation)
                .is_some_and(|action| action != KeyAction::OpenMenu),
        };
        (route, prevent)
    }

    /// Opens a panel (the menu or the log) by a key or a command.
    pub fn open(&mut self, panel: Panel) {
        self.ui.handle(UiAction::Open(panel));
        self.drain();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_game::{PROVING_LEVEL, parse_level};

    const CELL: CellSize = CellSize { w: 8, h: 16 };
    const WINDOW: (u32, u32) = (1280, 800);

    fn game() -> Game {
        Game::new(parse_level(PROVING_LEVEL).expect("the proving level parses")).expect("a game")
    }

    /// The pixel in the middle of the cell where `needle` first starts on the UI's text.
    fn px_of(session: &UiSession, frame: &Frame, needle: &str) -> (i32, i32) {
        let text = frame.ui.to_text(&session.host.atlas);
        let (row, line) = text
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(needle))
            .expect("the text is on the screen");
        let col = line[..line.find(needle).expect("found")].chars().count();
        let (cw, ch) = frame.grid.cell_px();
        (
            i32::try_from(col as u32 * cw + cw / 2).expect("px"),
            i32::try_from(row as u32 * ch + ch / 2).expect("px"),
        )
    }

    /// As [`px_of`], for a list row whose whole label is `label` (a marker, a space and the label
    /// inside the frame), so "no" is the row and not the "no" inside a word of the body.
    fn px_of_row(session: &UiSession, frame: &Frame, label: &str) -> (i32, i32) {
        let text = frame.ui.to_text(&session.host.atlas);
        let (row, line) = text
            .lines()
            .enumerate()
            .find(|(_, l)| {
                let inner = l.trim_matches(|c| c == '|' || c == ' ');
                inner.trim_start_matches(['>', '*', '#', ' ']) == label
            })
            .expect("the row is on the screen");
        let col = line.rfind(label).map_or(0, |b| line[..b].chars().count());
        let (cw, ch) = frame.grid.cell_px();
        (
            i32::try_from(col as u32 * cw + cw / 2).expect("px"),
            i32::try_from(row as u32 * ch + ch / 2).expect("px"),
        )
    }

    fn click(session: &mut UiSession, px: (i32, i32)) -> Vec<UiIntent> {
        session.pointer_moved(px);
        let mut out = session.button(Button::Left, true);
        out.extend(session.button(Button::Left, false));
        out
    }

    /// A session with the frame drawn and the menu opened by its HUD button.
    fn with_menu() -> (UiSession, Game) {
        let game = game();
        let mut session = UiSession::new();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let at = px_of(&session, &frame, "[menu]");
        click(&mut session, at);
        session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(session.open_panels(), [Panel::Menu]);
        (session, game)
    }

    fn run(session: &mut UiSession, game: &mut Game, cmd: Command) {
        let events = game.apply(cmd);
        session.note_command(game, cmd, &events);
    }

    #[test]
    fn keys_map_to_ui_actions() {
        assert_eq!(ui_action_for_key("ArrowUp", false), Some(UiAction::Up));
        assert_eq!(ui_action_for_key("Enter", false), Some(UiAction::Confirm));
        assert_eq!(ui_action_for_key(" ", false), Some(UiAction::Confirm));
        assert_eq!(ui_action_for_key("Escape", false), Some(UiAction::Back));
        assert_eq!(ui_action_for_key("Tab", false), Some(UiAction::Next));
        assert_eq!(ui_action_for_key("Tab", true), Some(UiAction::Prev));
        assert_eq!(ui_action_for_key("y", false), Some(UiAction::Char('y')));
        assert_eq!(ui_action_for_key("F5", false), None);
        assert_eq!(ui_action_for_key("", false), None);
        assert_eq!(ui_action_for_key("\u{7}", false), None);
    }

    #[test]
    fn intents_become_commands_or_a_quit_and_resume_needs_nothing() {
        assert_eq!(
            effects(&[UiIntent::ToggleThermal, UiIntent::Resume, UiIntent::Quit]),
            [Effect::Command(Command::ToggleThermal), Effect::Quit]
        );
        assert!(effects(&[]).is_empty());
    }

    #[test]
    fn a_click_on_the_hud_buttons_runs_their_intents() {
        let game = game();
        let mut session = UiSession::new();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        // The thermal button gives its intent and opens nothing.
        let thermal = px_of(&session, &frame, "thermal");
        assert_eq!(click(&mut session, thermal), vec![UiIntent::ToggleThermal]);
        assert!(!session.blocks_game());
        // The menu button opens the pause menu, which blocks the game and pauses the clock.
        let menu = px_of(&session, &frame, "[menu]");
        assert_eq!(click(&mut session, menu), vec![]);
        assert_eq!(session.open_panels(), [Panel::Menu]);
        assert!(session.blocks_game() && session.pauses_clock());
    }

    #[test]
    fn the_cursor_is_a_hand_over_a_button_only() {
        let game = game();
        let mut session = UiSession::new();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(session.cursor(), Cursor::Arrow);
        assert!(session.pointer_moved(px_of(&session, &frame, "[log]")));
        assert_eq!(session.cursor(), Cursor::Hand);
        // Over the world: an arrow, and a move within the same part draws no new frame.
        assert!(session.pointer_moved((200, 200)));
        assert_eq!(session.cursor(), Cursor::Arrow);
        assert!(!session.pointer_moved((201, 200)), "still the world");
        session.leave();
        assert_eq!(session.cursor(), Cursor::Arrow);
    }

    #[test]
    fn a_modal_over_the_world_answers_the_pointer_and_closes_by_its_keys() {
        let (mut session, game) = with_menu();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        // The menu is drawn in the middle of the world: its "resume" row is reachable.
        let resume = px_of(&session, &frame, "resume");
        assert_eq!(click(&mut session, resume), vec![UiIntent::Resume]);
        assert!(!session.blocks_game());
        // With no modal open a key belongs to the key map.
        assert!(matches!(
            session.route_key("w", false, false),
            KeyRoute::Game(_)
        ));
        let (mut session, game) = with_menu();
        session.frame(&game, WINDOW, 1, CELL);
        // With a modal open a key the UI does not use is swallowed, and Escape closes it.
        assert_eq!(session.route_key("F5", false, false), KeyRoute::Ui(vec![]));
        assert_eq!(session.route_key("w", false, false), KeyRoute::Ui(vec![]));
        assert_eq!(
            session.route_key("Escape", false, false),
            KeyRoute::Ui(vec![])
        );
        assert!(!session.blocks_game());
    }

    #[test]
    fn a_double_click_on_quit_answers_no_and_y_quits_only_from_the_reopened_prompt() {
        let (mut session, game) = with_menu();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let quit = px_of_row(&session, &frame, "quit");
        assert_eq!(click(&mut session, quit), vec![]);
        assert_eq!(session.open_panels(), [Panel::Menu, Panel::QuitConfirm]);
        // The confirmation is on the screen: its first row ("no") is under the second click.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let no = px_of_row(&session, &frame, "no");
        assert_eq!(no, quit, "the second click lands on no, not yes");
        let second = click(&mut session, quit);
        assert!(effects(&second).is_empty(), "a double click does not quit");
        assert_eq!(
            session.open_panels(),
            [Panel::Menu],
            "no closed the confirmation and left the menu"
        );
        // Reopen the confirmation explicitly: then the hot key quits.
        session.open(Panel::QuitConfirm);
        assert_eq!(session.open_panels(), [Panel::Menu, Panel::QuitConfirm]);
        session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(
            session.route_key("y", false, false),
            KeyRoute::Ui(vec![UiIntent::Quit])
        );
    }

    #[test]
    fn pointer_events_before_any_frame_do_nothing() {
        let mut session = UiSession::new();
        assert!(!session.pointer_moved((10, 10)));
        assert!(session.button(Button::Left, true).is_empty());
        assert!(!session.wheel(0.0));
        session.leave();
    }

    #[test]
    fn a_held_escape_closes_the_menu_and_never_quits() {
        let (mut session, _game) = with_menu();
        // The first press closes the menu; the repeats of that hold do not reach the key map,
        // where Escape would open the menu again.
        assert_eq!(
            session.route_key("Escape", false, false),
            KeyRoute::Ui(vec![])
        );
        assert!(!session.blocks_game());
        for _ in 0..5 {
            assert_eq!(session.route_key("Escape", true, false), KeyRoute::Ignored);
        }
        // Released, a new press is the key map's again.
        session.key_released("Escape");
        assert_eq!(
            session.route_key("Escape", false, false),
            KeyRoute::Game(KeyAction::OpenMenu)
        );
    }

    #[test]
    fn a_held_space_on_resume_resumes_once_and_runs_no_wait() {
        let (mut session, _game) = with_menu();
        // Space confirms the focused row, "resume"; its repeats must not become Waits.
        assert_eq!(
            session.route_key(" ", false, false),
            KeyRoute::Ui(vec![UiIntent::Resume])
        );
        assert!(!session.blocks_game());
        for _ in 0..5 {
            assert_eq!(session.route_key(" ", true, false), KeyRoute::Ignored);
        }
        session.key_released(" ");
        assert_eq!(
            session.route_key(" ", false, false),
            KeyRoute::Game(KeyAction::Command(Command::Wait))
        );
    }

    #[test]
    fn repeats_of_one_shot_keys_and_toggles_do_nothing_but_movement_repeats() {
        let mut session = UiSession::new();
        for key in ["Escape", " ", "t", "T"] {
            assert!(matches!(
                session.route_key(key, false, false),
                KeyRoute::Game(_)
            ));
            assert_eq!(
                session.route_key(key, true, false),
                KeyRoute::Ignored,
                "{key}"
            );
        }
        for key in ["w", "ArrowLeft", "d"] {
            assert!(
                matches!(session.route_key(key, true, false), KeyRoute::Game(_)),
                "a held {key} keeps repeating"
            );
        }
        // A key nothing uses is ignored either way.
        assert_eq!(session.route_key("F9", false, false), KeyRoute::Ignored);
    }

    #[test]
    fn a_click_with_no_current_layout_does_nothing() {
        let game = game();
        let mut session = UiSession::new();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let thermal = px_of(&session, &frame, "thermal");
        session.pointer_moved(thermal);
        // A resize or a skipped frame leaves no layout until the next frame is drawn.
        session.forget_layout();
        assert!(session.button(Button::Left, true).is_empty());
        assert!(session.button(Button::Left, false).is_empty());
        assert_eq!(session.hit_at(thermal), None);
        session.invalidate();
        assert!(session.button(Button::Left, true).is_empty());
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let thermal = px_of(&session, &frame, "thermal");
        assert_eq!(click(&mut session, thermal), vec![UiIntent::ToggleThermal]);
    }

    #[test]
    fn a_pending_press_is_cancelled_when_the_geometry_changes_or_focus_is_lost() {
        let game = game();
        let mut session = UiSession::new();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let thermal = px_of(&session, &frame, "thermal");
        // Press on thermal, then the window resizes: the release is not a click.
        session.pointer_moved(thermal);
        session.button(Button::Left, true);
        session.invalidate();
        session.frame(&game, (1200, 760), 1, CELL);
        assert!(session.button(Button::Left, false).is_empty(), "resize");
        // Press, then focus is lost and regained: the release is not a click either.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let thermal = px_of(&session, &frame, "thermal");
        session.pointer_moved(thermal);
        session.button(Button::Left, true);
        session.lose_focus();
        session.pointer_moved(thermal);
        assert!(session.button(Button::Left, false).is_empty(), "focus");
    }

    #[test]
    fn hover_and_the_cursor_are_worked_out_again_after_the_layout_or_a_modal_changes() {
        let game = game();
        let mut session = UiSession::new();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let menu = px_of(&session, &frame, "[menu]");
        session.pointer_moved(menu);
        assert_eq!(session.cursor(), Cursor::Hand);
        // The window shrinks: the pointer has not moved, but the button is somewhere else.
        session.invalidate();
        assert_eq!(session.cursor(), Cursor::Arrow, "dropped at once");
        session.frame(&game, (1000, 640), 1, CELL);
        let frame = session.frame(&game, (1000, 640), 1, CELL);
        let still_over_menu =
            session.hit_at(menu) == session.hit_at(px_of(&session, &frame, "[menu]"));
        assert_eq!(
            session.cursor() == Cursor::Hand,
            still_over_menu,
            "the cursor follows what is under the pointer in the new layout"
        );
        // A key closes a modal under a still pointer: the next frame works the hover out.
        let (mut session, game) = with_menu();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let resume = px_of(&session, &frame, "resume");
        session.pointer_moved(resume);
        session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(session.cursor(), Cursor::Hand, "over the resume row");
        session.route_key("Escape", false, false);
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let _ = frame;
        assert_eq!(session.cursor(), Cursor::Arrow, "the modal is gone");
        assert!(session.take_dirty() || session.cursor() == Cursor::Arrow);
    }

    #[test]
    fn the_scroll_back_is_built_from_each_commands_own_events() {
        let mut game = game();
        let mut session = UiSession::new();
        // Play until something is said: a hit, a notice, a hurt member.
        let walk = [
            Command::Move(rimedelve_game::Compass::S),
            Command::Move(rimedelve_game::Compass::S),
            Command::Move(rimedelve_game::Compass::E),
            Command::Move(rimedelve_game::Compass::SE),
            Command::Move(rimedelve_game::Compass::E),
            Command::Wait,
        ];
        let mut said = false;
        'play: for round in 0..60 {
            for cmd in walk {
                run(&mut session, &mut game, cmd);
                if !session.log().is_empty() {
                    said = true;
                    break 'play;
                }
            }
            let _ = round;
        }
        assert!(said, "the walk made the game say something");
        let before = session.log();
        // A thermal toggle says nothing new and does not add the old line again.
        run(&mut session, &mut game, Command::ToggleThermal);
        assert_eq!(session.log(), before, "a toggle leaves the log as it was");
        // Waiting on adds only what each wait itself says: a wait with no events adds nothing.
        let events: Vec<Event> = Vec::new();
        session.note_command(&game, Command::Wait, &events);
        assert_eq!(
            session.log(),
            before,
            "a command with no events says nothing"
        );
        // A blocked move says nothing and does not re-add the last action's lines.
        session.note_command(
            &game,
            Command::Move(rimedelve_game::Compass::N),
            &[Event::Blocked],
        );
        assert_eq!(session.log(), before, "a blocked move says nothing");
    }

    #[test]
    fn a_key_after_the_descent_ended_adds_nothing() {
        let mut game = game();
        let mut session = UiSession::new();
        for cmd in rimedelve_game::parse_script(&format!("s{}", ".".repeat(15))) {
            run(&mut session, &mut game, cmd);
        }
        assert_ne!(
            game.outcome(),
            rimedelve_game::Outcome::Ongoing,
            "the party froze"
        );
        let len = session.log().len();
        for cmd in [
            Command::Wait,
            Command::Move(rimedelve_game::Compass::W),
            Command::ToggleThermal,
        ] {
            run(&mut session, &mut game, cmd);
            assert_eq!(session.log().len(), len, "{cmd:?} after the end");
        }
    }

    #[test]
    fn a_hit_followed_by_a_thermal_toggle_shows_the_hit_once() {
        let mut game = game();
        let mut session = UiSession::new();
        let letters = "sssddwwaassdd.";
        let mut cmds = rimedelve_game::parse_script(letters);
        cmds.extend(rimedelve_game::parse_script(letters));
        let mut hit_at = None;
        for (i, cmd) in cmds.iter().enumerate() {
            let events = game.apply(*cmd);
            session.note_command(&game, *cmd, &events);
            if events.iter().any(|e| matches!(e, Event::Attacked { .. })) {
                hit_at = Some(i);
                break;
            }
        }
        assert!(hit_at.is_some(), "the walk reaches a fight and hits");
        let after_hit = session.log();
        let hits = after_hit.iter().filter(|l| l.contains("you hit")).count();
        assert_eq!(hits, 1, "the hit is in the log once: {after_hit:?}");
        run(&mut session, &mut game, Command::ToggleThermal);
        let after_toggle = session.log();
        assert_eq!(
            after_toggle
                .iter()
                .filter(|l| l.contains("you hit"))
                .count(),
            hits,
            "the hit line is not added again"
        );
    }

    #[test]
    fn pointer_positions_are_floored_on_both_sides_of_a_cell_and_the_window_edge() {
        assert_eq!(physical_px(5.99, 5.0), (5, 5));
        assert_eq!(physical_px(6.0, 6.01), (6, 6));
        assert_eq!(physical_px(-0.5, -0.01), (-1, -1), "outside the window");
        assert_eq!(physical_px(1279.9, 799.9), (1279, 799), "the last pixel");
        assert_eq!(physical_px(1280.0, 800.0), (1280, 800), "past the window");
        assert_eq!(physical_px(f64::NAN, 3.0).0, i32::MIN);
        assert_eq!(physical_px(1e300, -1e300), (i32::MAX, i32::MIN));
        // At the window's edge: the last pixel is the world, the next one is outside.
        let game = game();
        let mut session = UiSession::new();
        session.frame(&game, WINDOW, 1, CELL);
        let (x, y) = physical_px(1279.9, 100.0);
        assert_eq!(session.hit_at((x, y)), Some(Hit::World));
        let (x, y) = physical_px(1280.0, 100.0);
        assert_eq!(session.hit_at((x, y)), Some(Hit::Outside));
        let (x, y) = physical_px(-0.5, 100.0);
        assert_eq!(session.hit_at((x, y)), Some(Hit::Outside));
    }

    #[test]
    fn the_wheel_keeps_its_fraction_between_events() {
        let mut session = UiSession::new();
        // A trackpad sends 5 pixels at a time: 4 of them are one line at 20 pixels a line.
        let per_event = 5.0 / WHEEL_LINE_PX;
        let moved: Vec<bool> = (0..8).map(|_| session.wheel(per_event)).collect();
        assert_eq!(
            moved,
            [false, false, false, true, false, false, false, true]
        );
        // Lines and fractions in either direction add up.
        let mut accum = WheelAccum::default();
        assert_eq!(accum.add(0.6), 0);
        assert_eq!(accum.add(0.6), 1);
        assert_eq!(accum.add(-1.0), 0);
        assert_eq!(accum.add(f32::NAN), 0);
        assert_eq!(accum.add(1000.0), 100, "clamped");
    }

    #[test]
    fn a_resting_pointer_needs_no_second_frame_when_the_layout_moves_under_it() {
        let game = game();
        let resting = || {
            let mut session = UiSession::new();
            let frame = session.frame(&game, WINDOW, 1, CELL);
            let at = px_of(&session, &frame, "[menu]");
            session.pointer_moved(at);
            session.frame(&game, WINDOW, 1, CELL);
            session
        };
        // In a window of another size the layout moves under the pointer. `frame` finds the new
        // hover only once the picture is composed, so it asks for a second frame to show it.
        let mut plain = resting();
        plain.take_dirty();
        plain.frame(&game, (1288, 800), 1, CELL);
        assert!(
            plain.take_dirty(),
            "the hover is worked out after the frame"
        );
        // The settled frame composes again before anything is presented: nothing is left to draw.
        let mut settled = resting();
        settled.take_dirty();
        settled.frame_settled(&game, (1288, 800), 1, CELL);
        assert!(!settled.take_dirty(), "one frame is the whole answer");
        assert_eq!(settled.cursor(), Cursor::Hand, "the hover is in that frame");
        // Nor is anything left when nothing changed under the pointer.
        settled.frame_settled(&game, (1288, 800), 1, CELL);
        assert!(!settled.take_dirty());
    }

    #[test]
    fn a_held_one_shot_game_key_is_still_the_games_to_the_browser() {
        let mut session = UiSession::new();
        // Space waits once; its repeat does nothing in the game, but the page must not scroll.
        let (route, prevent) = session.route_key_for_page(" ", " ", false, false);
        assert_eq!(route, KeyRoute::Game(KeyAction::Command(Command::Wait)));
        assert!(prevent);
        let (route, prevent) = session.route_key_for_page(" ", " ", true, false);
        assert_eq!(route, KeyRoute::Ignored);
        assert!(prevent, "a repeat of Space is not the browser's");
        let (route, prevent) = session.route_key_for_page("t", "t", true, false);
        assert_eq!((route, prevent), (KeyRoute::Ignored, true));
        // A held move keeps repeating and is the game's.
        let (route, prevent) = session.route_key_for_page("w", "w", true, false);
        assert!(matches!(route, KeyRoute::Game(_)) && prevent);
        // Escape with no modal opens the menu and is left to the browser too (it ends a full
        // screen whatever the page does); a key nothing maps is the browser's, held or not.
        for repeat in [false, true] {
            let (_, prevent) = session.route_key_for_page("Escape", "Escape", repeat, false);
            assert!(!prevent);
            let (route, prevent) = session.route_key_for_page("x", "x", repeat, false);
            assert_eq!((route, prevent), (KeyRoute::Ignored, false));
            let (_, prevent) = session.route_key_for_page("F5", "F5", repeat, false);
            assert!(!prevent);
        }
    }

    #[test]
    fn with_a_modal_open_the_ui_keys_are_the_uis_and_a_printable_key_it_does_not_use_is_not() {
        let (mut session, _game) = with_menu();
        // A printable key that is no row's hot key: swallowed by the game, left to the browser.
        let (route, prevent) = session.route_key_for_page("x", "x", false, false);
        assert_eq!(route, KeyRoute::Ui(Vec::new()));
        assert!(!prevent);
        // The arrows, Tab and Space belong to the modal, held or not.
        for (name, repeat) in [("ArrowDown", false), ("Tab", false), ("ArrowDown", true)] {
            let (route, prevent) = session.route_key_for_page(name, name, repeat, false);
            assert!(
                matches!(route, KeyRoute::Ui(_)) && prevent,
                "{name} {repeat}"
            );
        }
        let (route, prevent) = session.route_key_for_page(" ", " ", true, false);
        assert_eq!((route, prevent), (KeyRoute::Ignored, true), "a held Space");
        // A hot key that did something (resume closes the menu) is the UI's.
        let (route, prevent) = session.route_key_for_page("r", "r", false, false);
        assert!(matches!(route, KeyRoute::Ui(_)) && prevent);
        assert!(session.open_panels().is_empty());
    }

    #[test]
    fn the_repeats_of_the_press_that_closed_a_modal_do_nothing_but_the_page_does_not_scroll() {
        let (mut session, _game) = with_menu();
        // Space confirms "resume" and closes the menu; its repeats do nothing in the game, and
        // the page must still not scroll for them.
        let (route, prevent) = session.route_key_for_page(" ", " ", false, false);
        assert!(matches!(route, KeyRoute::Ui(_)) && prevent);
        assert!(session.open_panels().is_empty());
        let (route, prevent) = session.route_key_for_page(" ", " ", true, false);
        assert_eq!((route, prevent), (KeyRoute::Ignored, true));
        session.key_released(" ");
        let (route, _) = session.route_key_for_page(" ", " ", false, false);
        assert_eq!(route, KeyRoute::Game(KeyAction::Command(Command::Wait)));
    }

    #[test]
    fn the_ui_route_uses_what_the_key_prints_and_the_game_route_the_physical_name() {
        // An AZERTY keyboard: the physical `KeyA` prints `q`. The game's `a` (west) is the
        // physical name, the menu's `q` (quit) is what is printed.
        let mut session = UiSession::new();
        let (route, _) = session.route_key_for_page("q", "a", false, false);
        assert_eq!(
            route,
            KeyRoute::Game(KeyAction::Command(Command::Move(
                rimedelve_game::Compass::W
            )))
        );
        let (mut session, _game) = with_menu();
        let (route, prevent) = session.route_key_for_page("q", "a", false, false);
        assert!(matches!(route, KeyRoute::Ui(_)) && prevent);
        assert_eq!(
            session.open_panels().len(),
            2,
            "the quit prompt opened over the menu"
        );
    }

    #[test]
    fn at_a_display_factor_of_two_the_hud_is_clickable_and_the_world_stops_above_it() {
        use crate::ui_host::world_cells_at;
        let game = game();
        let mut session = UiSession::new();
        // 2560 by 1600 physical pixels on a factor-2 display: the cells are 16 by 32 pixels.
        let window = (2560, 1600);
        let cell = CellSize { w: 16, h: 32 };
        let frame = session.frame(&game, window, 2, cell);
        let (cols, rows) = world_cells_at(window, 2, cell);
        assert_eq!((frame.world.cols, frame.world.rows), (cols, rows));
        assert!(
            u32::from(rows) * cell.h <= frame.world_px.h,
            "above the HUD"
        );
        let thermal = px_of(&session, &frame, "thermal");
        assert_eq!(click(&mut session, thermal), vec![UiIntent::ToggleThermal]);
    }

    // ---- the key map, the key panel and the settings ------------------

    use rimedelve_save::settings::{SettingsSession, UiScale};
    use rimedelve_save::store::MemStore;
    use rimedelve_ui::input::Step;

    fn rig() -> (SettingsSession, MemStore) {
        let store = MemStore::new();
        let session = SettingsSession::open(&store, "test");
        (session, store)
    }

    fn input(code: &str, key: &str) -> KeyInput {
        KeyInput::new(code, key)
    }

    /// A session with the key panel open, reached by clicking: the menu button, the settings row,
    /// the keys row.
    fn with_keys() -> (UiSession, Game) {
        let (mut session, game) = with_menu();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let at = px_of_row(&session, &frame, "settings");
        click(&mut session, at);
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let at = px_of_row(&session, &frame, "keys");
        // Leave the cell that opened Settings before clicking the Keys row that can cover it.
        session.pointer_moved((0, 0));
        click(&mut session, at);
        session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(
            session.open_panels(),
            [Panel::Menu, Panel::Settings, Panel::Keys]
        );
        session.pointer_moved((0, 0));
        (session, game)
    }

    /// Does what the host does with a route that carries a settings intent.
    fn run_settings(
        session: &mut UiSession,
        intents: &[UiIntent],
        saved: &mut (SettingsSession, MemStore),
    ) {
        for effect in effects(intents) {
            if let Effect::Settings(intent) = effect {
                session.apply_settings(intent, &mut saved.0, &mut saved.1);
            }
        }
    }

    #[test]
    fn escape_opens_the_menu_and_back_closes_the_top_modal_and_never_quits() {
        let mut session = UiSession::new();
        let game = game();
        session.frame(&game, WINDOW, 1, CELL);
        // With no modal open Escape is the key map's, and means the menu: no quit anywhere.
        let route = session.route_key("Escape", false, false);
        assert_eq!(route, KeyRoute::Game(KeyAction::OpenMenu));
        assert!(!matches!(route, KeyRoute::Ui(_)));
        session.open(Panel::Menu);
        session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(session.open_panels(), [Panel::Menu]);
        // Inside a modal Escape is Back, one modal at a time, and gives no intent.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let at = px_of_row(&session, &frame, "settings");
        click(&mut session, at);
        assert_eq!(session.open_panels(), [Panel::Menu, Panel::Settings]);
        assert_eq!(
            session.route_key("Escape", false, false),
            KeyRoute::Ui(vec![])
        );
        assert_eq!(session.open_panels(), [Panel::Menu]);
        session.key_released("Escape");
        assert_eq!(
            session.route_key("Escape", false, false),
            KeyRoute::Ui(vec![])
        );
        assert!(!session.blocks_game());
        // No first press quits, with the menu shut or open: shut, the key map answers (it has no
        // quit action, so the route is a game action or nothing); open, the UI answers, and the
        // menu's own `q` only asks.
        for key in ["Escape", "q", "Q", "Enter", " ", "y", "Y"] {
            let mut shut = UiSession::new();
            let route = shut.route_key(key, false, false);
            assert!(
                matches!(route, KeyRoute::Game(_) | KeyRoute::Ignored),
                "{key}: {route:?}"
            );
            let mut open = UiSession::new();
            open.open(Panel::Menu);
            let route = open.route_key(key, false, false);
            let KeyRoute::Ui(intents) = route else {
                panic!("{key}: the menu answers: {route:?}");
            };
            assert!(
                !intents.contains(&UiIntent::Quit),
                "{key}: a first press quit"
            );
        }
    }

    #[test]
    fn quit_is_in_the_pause_menu_and_its_intent_is_confirmed_first() {
        let (mut session, game) = with_menu();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        // Quit is a row of the menu...
        let quit = px_of_row(&session, &frame, "quit");
        // ...and choosing it asks, giving no quit yet.
        let first = click(&mut session, quit);
        assert!(effects(&first).is_empty());
        assert_eq!(session.open_panels(), [Panel::Menu, Panel::QuitConfirm]);
        // Only "yes" quits.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let yes = px_of_row(&session, &frame, "yes");
        assert_eq!(effects(&click(&mut session, yes)), [Effect::Quit]);
    }

    #[test]
    fn the_rebinding_screen_is_fully_clickable() {
        // Click a row, click "press a key", click Reset, click Back; each by keys too.
        let (mut session, game) = with_keys();
        let mut saved = rig();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let wait = px_of(&session, &frame, "wait: ");
        click(&mut session, wait);
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let press = px_of(&session, &frame, "press a key");
        // The key panel waits for a key now: a press is its own.
        assert!(matches!(
            session.route_input(&input("KeyB", "b"), true, false),
            KeyRoute::Ignored
        ));
        // Clicking "press a key" gives up waiting: a key is the panel's again (`x` is no row's
        // hot key, so the panel stays).
        click(&mut session, press);
        assert!(matches!(
            session.route_input(&input("KeyX", "x"), false, false),
            KeyRoute::Ui(_)
        ));
        // Click the row again, and give it a key: it is bound and written.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let wait = px_of(&session, &frame, "wait: ");
        click(&mut session, wait);
        let route = session.route_input(&input("KeyB", "b"), false, false);
        let KeyRoute::Capture(captured) = route else {
            panic!("the key panel waits: {route:?}");
        };
        let done = session.capture_key(&captured, &mut saved.0, &mut saved.1);
        assert!(done.keys && done.capture_ended && done.conflict.is_none());
        assert_eq!(
            session
                .controls()
                .keymap()
                .codes(crate::keymap::BindAction::Wait),
            ["KeyB"]
        );
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let text = frame.ui.to_text(&session.host.atlas);
        assert!(text.contains("wait: B"), "{text}");
        // Click Reset: the key goes back, and the document has nothing left of it.
        let reset = px_of_row(&session, &frame, "reset all keys");
        let intents = click(&mut session, reset);
        assert_eq!(
            intents,
            vec![UiIntent::Settings(
                rimedelve_ui::input::SettingsIntent::ResetKeys
            )]
        );
        run_settings(&mut session, &intents, &mut saved);
        assert!(
            session
                .controls()
                .keymap()
                .is_default(crate::keymap::BindAction::Wait)
        );
        assert!(saved.0.settings().bindings().is_empty());
        // Click Back.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let back = px_of_row(&session, &frame, "back");
        click(&mut session, back);
        assert_eq!(session.open_panels(), [Panel::Menu, Panel::Settings]);
        // Every one of those has a key route: the menu's `s`, settings' `k`, then `r`, Enter
        // on a row and `b`, with no pointer anywhere.
        let mut by_key = UiSession::new();
        by_key.frame(&game, WINDOW, 1, CELL);
        by_key.open(Panel::Menu);
        for hot in [("KeyS", "s"), ("KeyK", "k")] {
            by_key.frame(&game, WINDOW, 1, CELL);
            by_key.route_input(&input(hot.0, hot.1), false, false);
        }
        by_key.frame(&game, WINDOW, 1, CELL);
        assert_eq!(
            by_key.open_panels(),
            [Panel::Menu, Panel::Settings, Panel::Keys]
        );
        // Enter on the first row waits for a key; Escape, given to `capture_key`, ends the wait.
        assert!(matches!(
            by_key.route_input(&input("Enter", "Enter"), false, false),
            KeyRoute::Ui(_)
        ));
        let route = by_key.route_input(&input("Escape", "Escape"), false, false);
        let KeyRoute::Capture(escape) = route else {
            panic!("the first row waits for a key: {route:?}")
        };
        by_key.capture_key(&escape, &mut saved.0, &mut saved.1);
        // `r` is reset, and `b` is back.
        assert_eq!(
            by_key.route_input(&input("KeyR", "r"), false, false),
            KeyRoute::Ui(vec![UiIntent::Settings(
                rimedelve_ui::input::SettingsIntent::ResetKeys
            )])
        );
        assert_eq!(
            by_key.route_input(&input("KeyB", "b"), false, false),
            KeyRoute::Ui(vec![])
        );
        assert_eq!(by_key.open_panels(), [Panel::Menu, Panel::Settings]);
    }

    #[test]
    fn escape_ends_the_wait_and_a_modifier_does_not() {
        let (mut session, game) = with_keys();
        let mut saved = rig();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let up = px_of(&session, &frame, "move up: ");
        click(&mut session, up);
        assert!(
            session
                .controls()
                .keymap()
                .is_default(crate::keymap::BindAction::MoveUp)
        );
        // A modifier is ignored and the wait goes on.
        let route = session.route_input(&input("ShiftLeft", "Shift"), false, false);
        let KeyRoute::Capture(shift) = route else {
            panic!("{route:?}")
        };
        let done = session.capture_key(&shift, &mut saved.0, &mut saved.1);
        assert!(!done.capture_ended);
        assert!(matches!(
            session.route_input(&input("KeyB", "b"), false, false),
            KeyRoute::Capture(_)
        ));
        // Escape ends it, binds nothing, and the panel stays open.
        let route = session.route_input(&input("Escape", "Escape"), false, false);
        let KeyRoute::Capture(escape) = route else {
            panic!("{route:?}")
        };
        let done = session.capture_key(&escape, &mut saved.0, &mut saved.1);
        assert!(done.capture_ended && !done.keys);
        assert_eq!(
            session.open_panels(),
            [Panel::Menu, Panel::Settings, Panel::Keys]
        );
        assert!(saved.0.settings().bindings().is_empty());
    }

    #[test]
    fn a_key_in_use_asks_swap_or_keep_through_the_prompt() {
        let (mut session, game) = with_keys();
        let mut saved = rig();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let wait = px_of(&session, &frame, "wait: ");
        click(&mut session, wait);
        let route = session.route_input(&input("KeyT", "t"), false, false);
        let KeyRoute::Capture(t) = route else {
            panic!("{route:?}")
        };
        let done = session.capture_key(&t, &mut saved.0, &mut saved.1);
        assert!(done.conflict.is_some() && !done.keys);
        assert_eq!(session.open_panels().last(), Some(&Panel::KeyConflict));
        // Nothing has changed yet, and the document is untouched.
        assert!(
            session
                .controls()
                .keymap()
                .is_default(crate::keymap::BindAction::Wait)
        );
        // The prompt names the key and the action that has it.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let text = frame.ui.to_text(&session.host.atlas).replace('\n', " ");
        assert!(text.contains("T already does thermal"), "{text}");
        // The whole sentence, wherever the modal's width breaks the line.
        let unframed = text.replace('|', " ");
        let sentence = unframed.split_whitespace().collect::<Vec<_>>();
        assert!(
            sentence
                .join(" ")
                .contains("T already does thermal sight. Swap the two keys?"),
            "{text}"
        );
        // `s` is swap: the two keys change places.
        let route = session.route_input(&input("KeyS", "s"), false, false);
        let KeyRoute::Ui(intents) = route else {
            panic!("{route:?}")
        };
        run_settings(&mut session, &intents, &mut saved);
        let keymap = session.controls().keymap();
        assert_eq!(keymap.codes(crate::keymap::BindAction::Wait), ["KeyT"]);
        assert_eq!(keymap.codes(crate::keymap::BindAction::Thermal), ["Space"]);
        assert_eq!(
            session.open_panels(),
            [Panel::Menu, Panel::Settings, Panel::Keys],
            "the prompt closed"
        );
        // And the game follows: the key map is the player's. Leave the panels first.
        while session.blocks_game() {
            session.route_key("Escape", false, false);
            session.key_released("Escape");
        }
        assert_eq!(
            session.route_input(&input("KeyT", "t"), false, false),
            KeyRoute::Game(KeyAction::Command(Command::Wait))
        );
        assert_eq!(
            session.route_input(&input("Space", " "), false, false),
            KeyRoute::Game(KeyAction::Command(Command::ToggleThermal))
        );
    }

    #[test]
    fn a_rebind_moves_the_command_and_leaves_the_script_letter() {
        let mut session = UiSession::new();
        let mut doc = Settings::default();
        doc.set_binding("move-up", &["KeyI", "ArrowUp"])
            .expect("binds");
        session.load_settings(&doc);
        assert_eq!(
            session.route_input(&input("KeyI", "i"), false, false),
            KeyRoute::Game(KeyAction::Command(Command::Move(
                rimedelve_game::Compass::N
            )))
        );
        assert_eq!(
            session.route_input(&input("KeyW", "w"), false, false),
            KeyRoute::Ignored
        );
        assert_eq!(
            rimedelve_game::parse_script("w"),
            vec![Command::Move(rimedelve_game::Compass::N)]
        );
    }

    #[test]
    fn the_movement_keys_follow_the_orientation_the_renderer_gives() {
        let mut session = UiSession::new();
        session.set_orientation(Orientation::new(1));
        assert_eq!(
            session.route_key("w", false, false),
            KeyRoute::Game(KeyAction::Command(Command::Move(
                rimedelve_game::Compass::E
            )))
        );
        session.set_orientation(Orientation::new(2));
        assert_eq!(
            session.route_key("a", false, false),
            KeyRoute::Game(KeyAction::Command(Command::Move(
                rimedelve_game::Compass::E
            )))
        );
        // Wait is not a direction, so the orientation does not change it.
        assert_eq!(
            session.route_key(" ", false, false),
            KeyRoute::Game(KeyAction::Command(Command::Wait))
        );
    }

    #[test]
    fn the_hot_keys_of_a_modal_are_what_the_key_prints_whatever_the_map_says() {
        // The menu's `q` is quit by its printed letter, even if the player bound `KeyQ` to Wait.
        let mut session = UiSession::new();
        let mut doc = Settings::default();
        doc.set_binding("move-up-left", &["KeyG"]).expect("binds");
        doc.set_binding("wait", &["KeyQ"]).expect("binds");
        session.load_settings(&doc);
        assert_eq!(
            session
                .controls()
                .keymap()
                .codes(crate::keymap::BindAction::Wait),
            ["KeyQ"]
        );
        session.open(Panel::Menu);
        let route = session.route_input(&input("KeyQ", "q"), false, false);
        assert!(matches!(route, KeyRoute::Ui(_)));
        assert_eq!(
            session.open_panels(),
            [Panel::Menu, Panel::QuitConfirm],
            "q chose quit"
        );
    }

    #[test]
    fn the_text_size_row_changes_the_grid_and_a_size_the_window_cannot_hold_is_refused() {
        let (mut session, game) = with_menu();
        let mut saved = rig();
        // 1280 by 800: the largest text is 2, which is what automatic gives.
        let frame = session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(frame.grid.scale, 2);
        session.apply_settings(
            rimedelve_ui::input::SettingsIntent::TextSize(Step::Up),
            &mut saved.0,
            &mut saved.1,
        );
        assert_eq!(session.text_size(), Some(1));
        let frame = session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(frame.grid.scale, 1, "the text got smaller");
        assert!(!frame.grid.setting_refused);
        assert_eq!(saved.0.settings().ui_scale(), UiScale::Fixed(1));
        // A document from a bigger window asks for 5: refused, and the grid is the automatic one.
        let mut doc = Settings::default();
        doc.set_ui_scale(UiScale::Fixed(5)).expect("sets");
        session.load_settings(&doc);
        let frame = session.frame(&game, WINDOW, 1, CELL);
        assert_eq!(frame.grid.scale, 2);
        assert!(frame.grid.setting_refused);
    }

    #[test]
    fn the_settings_of_a_document_reach_the_session_and_the_panels() {
        let mut doc = Settings::default();
        doc.set_ui_scale(UiScale::Fixed(1)).expect("sets");
        let mut session = UiSession::new();
        session.load_settings(&doc);
        let game = game();
        session.open(Panel::Menu);
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let at = px_of_row(&session, &frame, "settings");
        click(&mut session, at);
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let text = frame.ui.to_text(&session.host.atlas);
        assert!(text.contains("text size 1"), "{text}");
    }

    #[test]
    fn escape_opens_the_menu_only_where_the_docked_ui_is_drawn() {
        // The GPU scene (`--scene`, `?scene=1`) draws no HUD, so Escape opens no menu there: the
        // window closes, the page does nothing.
        let mut session = UiSession::new();
        // A new session takes the frame as docked.
        assert_eq!(
            session.route_key("Escape", false, false),
            KeyRoute::Game(KeyAction::OpenMenu)
        );
        assert!(session.open_menu_if_docked());
        assert_eq!(session.open_panels(), [Panel::Menu]);
        let mut scene = UiSession::new();
        scene.set_docked(false);
        assert_eq!(
            scene.route_key("Escape", false, false),
            KeyRoute::Game(KeyAction::OpenMenu),
            "the key map gives the same action"
        );
        assert!(!scene.open_menu_if_docked(), "no menu opens");
        assert!(scene.open_panels().is_empty() && !scene.blocks_game());
        // Back on a docked frame it opens again.
        scene.set_docked(true);
        assert!(scene.open_menu_if_docked());
        assert_eq!(scene.open_panels(), [Panel::Menu]);
    }

    #[test]
    fn a_key_held_past_the_capture_answers_nothing() {
        // The press that gave the key panel its key goes on repeating. Its repeats must not answer
        // the conflict prompt it opened, nor press "reset all keys" when the key is `r`.
        let (mut session, game) = with_keys();
        let mut saved = rig();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let wait = px_of(&session, &frame, "wait: ");
        click(&mut session, wait);
        // Thermal's key is taken: the prompt opens, focus on keep.
        let route = session.route_input(&input("KeyT", "t"), false, false);
        let KeyRoute::Capture(t) = route else {
            panic!("{route:?}")
        };
        let done = session.capture_key(&t, &mut saved.0, &mut saved.1);
        assert!(done.conflict.is_some());
        assert_eq!(session.open_panels().last(), Some(&Panel::KeyConflict));
        // The key is still down: every repeat is nothing, and the prompt stays.
        for _ in 0..5 {
            assert_eq!(
                session.route_input(&input("KeyT", "t"), true, false),
                KeyRoute::Ignored
            );
        }
        assert_eq!(session.open_panels().last(), Some(&Panel::KeyConflict));
        assert!(saved.0.settings().bindings().is_empty());
        // Once the key is released, Escape closes the prompt.
        session.key_released_input(&input("KeyT", "t"));
        // The `r` case: a free key whose printed letter is a hot key of the panel behind.
        session.route_input(&input("Escape", "Escape"), false, false);
        session.key_released_input(&input("Escape", "Escape"));
        assert_eq!(
            session.open_panels(),
            [Panel::Menu, Panel::Settings, Panel::Keys]
        );
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let up = px_of(&session, &frame, "move up: ");
        click(&mut session, up);
        let route = session.route_input(&input("KeyR", "r"), false, false);
        let KeyRoute::Capture(r) = route else {
            panic!("{route:?}")
        };
        let done = session.capture_key(&r, &mut saved.0, &mut saved.1);
        assert!(done.keys && done.conflict.is_none());
        for _ in 0..5 {
            assert_eq!(
                session.route_input(&input("KeyR", "r"), true, false),
                KeyRoute::Ignored,
                "a held `r` does not reset every key"
            );
        }
        assert_eq!(
            session
                .controls()
                .keymap()
                .codes(crate::keymap::BindAction::MoveUp),
            ["KeyR", "ArrowUp"]
        );
    }

    #[test]
    fn a_held_menu_key_does_not_reach_the_menu_it_opened() {
        // The rebound menu key is not an Escape by name, so only the hold keeps its repeats away
        // from the rows of the menu it opened.
        let mut session = UiSession::new();
        let mut doc = Settings::default();
        doc.set_binding("open-menu", &["Escape", "KeyM"])
            .expect("binds");
        session.load_settings(&doc);
        assert_eq!(
            session.route_input(&input("KeyM", "m"), false, false),
            KeyRoute::Game(KeyAction::OpenMenu)
        );
        assert!(session.open_menu_if_docked());
        for _ in 0..3 {
            assert_eq!(
                session.route_input(&input("KeyM", "m"), true, false),
                KeyRoute::Ignored
            );
        }
        assert_eq!(session.open_panels(), [Panel::Menu]);
        session.key_released_input(&input("KeyM", "m"));
    }
}
