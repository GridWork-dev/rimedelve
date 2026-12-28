//! What the UI is told and what it says back.
//!
//! The UI never touches the game. The client feeds it [`UiAction`]s (keys it did not turn into
//! commands, and pointer events already turned into UI cells by [`crate::grid::pointer_cell`]) and
//! acts on the [`UiIntent`]s that come back.

/// A mouse (or touch) button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// A pointer event, in UI cells (never pixels: the client maps pixels with `pointer_cell`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    Move {
        col: u16,
        row: u16,
    },
    Down {
        col: u16,
        row: u16,
        button: Button,
    },
    Up {
        col: u16,
        row: u16,
        button: Button,
    },
    /// The wheel, in lines, positive down. It acts on the list under the last known pointer cell.
    Wheel {
        dy: i16,
    },
    /// The pointer left the window or the window lost focus: hover and any press are dropped.
    Leave,
}

/// The cursor the client shows (native `set_cursor`, the page's CSS `cursor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    Arrow,
    Hand,
}

/// A modal panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    /// The pause menu: resume, settings and quit.
    Menu,
    /// The scroll-back of the last 64 messages.
    Log,
    /// "Quit the game?", yes or no.
    QuitConfirm,
    /// A prompt a game panel builds itself (the Extraction panel, the Rescue prompt): opened with
    /// `Ui::open_prompt`, never by `UiAction::Open`.
    Prompt,
    /// The settings: text size and the way to the key panel.
    Settings,
    /// The key panel: one row per action, a click or Enter starts a rebind.
    Keys,
    /// "That key is in use": swap the two keys or keep them. Opened by the client with
    /// [`crate::Ui::open_conflict`], never by `UiAction::Open`.
    KeyConflict,
}

/// How a row of the settings panel moves a value: one step down, one step up, or the press of
/// the row (a click, Enter), which goes up by one and wraps round at the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Down,
    Up,
    Cycle,
}

/// What the settings panel and the key panel ask of the client. The client changes the settings
/// document and the key map; this crate knows neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsIntent {
    /// Move the text size: automatic, then 1 up to the largest the window allows.
    TextSize(Step),
    /// Put every key back to its default.
    ResetKeys,
    /// The answer of the conflict prompt: swap the two keys, or keep them as they were.
    Conflict { swap: bool },
}

/// What a key or the pointer asks of the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Next,
    Prev,
    /// A typed character: the hot key of a choice.
    Char(char),
    Open(Panel),
    Pointer(Pointer),
}

/// What the client does after a panel decided something. A panel returns these and nothing
/// else: only an intent can become a command, never a raw key or click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiIntent {
    /// The pause menu's "resume" row was chosen. Closing a modal with Back or a right click gives
    /// no intent: [`crate::Ui::blocks_game`] is false once the stack is empty, so the client needs
    /// no intent to know the game runs again.
    Resume,
    /// Quit the game (already confirmed).
    Quit,
    /// Switch thermal sight (the HUD's button): the client sends `Command::ToggleThermal`.
    ToggleThermal,
    /// The ruin descent's panels and context buttons.
    Ruin(crate::panels::ruin::RuinIntent),
    /// A row of the settings or key panel.
    Settings(SettingsIntent),
}

/// A UI transition. Tests inspect these events through [`crate::Ui::drain_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiEvent {
    /// Focus moved.
    Cursor,
    /// An option was chosen.
    Confirm,
    /// A disabled option was chosen.
    Deny,
    /// A modal opened.
    Open,
    /// A modal closed.
    Close,
}

/// A button of the docked HUD, clickable with no modal open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudButton {
    Menu,
    Log,
    Thermal,
    /// Shown only on the entrance: opens the Extraction panel.
    Climb,
    /// Shown only while a door or an ice block is in reach: thaws it, as the thaw key does.
    Thaw,
    /// Shown only while a frozen party is in reach: opens the Rescue prompt.
    Rescue,
}
