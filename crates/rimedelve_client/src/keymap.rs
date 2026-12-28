//! The key map: which key does what, and the way a player changes it.
//!
//! - **Physical keys.** A binding is a DOM `KeyboardEvent.code` (`KeyW`, `ArrowUp`, `Space`): the
//!   key in the QWERTY `w` position means "up" on every layout, and the settings document stores
//!   the same words (`rimedelve_save::settings`, `bind move-up KeyW,ArrowUp`). What a key prints is
//!   kept only to label it: the map learns the printed letter of each key it hears.
//! - **Screen-relative movement.** The eight movement actions are screen directions: "up" is away
//!   from the viewer. [`KeyMap::action_for`] turns the direction into a `Compass` through the
//!   camera's [`Orientation`] before it makes a `Command`, so the game's commands, the script
//!   letters and every replay are compass directions.
//! - **Defaults.** `TABLE` lists the keys of each action when nothing is rebound. Escape opens the
//!   pause menu; it does not quit, Quit is a row of that menu.
//! - **Never unbound.** A key that is in use is refused or swapped, so no action is left bare (with
//!   no key); Escape always opens the menu (it is reserved, and an extra menu key may be added
//!   beside it); an action that a settings document leaves bare gets its default keys back.
//!
//! The words a player reads (action names, key names) are string keys of `rimedelve_ui::keys`; the
//! literals here are action ids and key codes, which are data and not text to translate: that is
//! what the `// text-ok` marks say.

use crate::KeyAction;
use rimedelve_game::{Command, Compass};
use rimedelve_save::SaveError;
use rimedelve_save::settings::Settings;
use rimedelve_ui::keys;
use rimedelve_ui::text::{Args, Strings};
use std::collections::{BTreeMap, BTreeSet};

/// Quarter turns of the camera about the vertical axis, 0 to 3, clockwise seen from above: at 1
/// the viewer has gone round to the west of the map and "up" on the screen is east. The native
/// window takes it from the GPU scene's camera, which the `[` and `]` keys turn; the cell view and
/// the page have no turning camera and stay at 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Orientation(u8);

impl Orientation {
    /// No turn: north is up the screen.
    pub const NORTH_UP: Orientation = Orientation(0);

    /// `quarter_turns` quarter turns, taken modulo 4.
    pub fn new(quarter_turns: u8) -> Orientation {
        Orientation(quarter_turns % 4)
    }

    pub fn quarter_turns(self) -> u8 {
        self.0
    }

    /// The compass direction that points the way `screen` does on a screen turned this way
    /// (`screen` names a direction as the player sees it: `N` is up).
    pub fn compass(self, screen: Compass) -> Compass {
        let at = Compass::ALL
            .iter()
            .position(|c| *c == screen)
            .unwrap_or_default();
        let turned = (at + 2 * usize::from(self.0)) % 8;
        Compass::ALL.get(turned).copied().unwrap_or(screen)
    }
}

/// The DOM `code` of a key whose `key` value is a name (`ArrowUp`, `Escape`) or a space. Used only
/// to work out a code for an event that carries none (a numpad key with Num Lock off prints
/// `ArrowUp` but carries its own code, `Numpad8`, and is that key).
fn named_code(key: &str) -> Option<&'static str> {
    Some(match key {
        "ArrowUp" => "ArrowUp",
        "ArrowDown" => "ArrowDown",
        "ArrowLeft" => "ArrowLeft",
        "ArrowRight" => "ArrowRight",
        "Escape" => "Escape",
        "Enter" => "Enter",
        "Tab" => "Tab",
        "Backspace" => "Backspace",
        " " => "Space",
        _ => return None,
    })
}

/// The code a QWERTY keyboard gives the key that prints `key`: for an event that carries no code
/// (a synthetic one, or a key given by its name only). Unknown names stand for themselves.
fn code_from_key(key: &str) -> String {
    if let Some(named) = named_code(key) {
        return named.to_string();
    }
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphabetic() {
            return format!("Key{}", c.to_ascii_uppercase());
        }
        if c.is_ascii_digit() {
            return format!("Digit{c}");
        }
        match c {
            '+' | '=' => return "Equal".to_string(),
            '-' | '_' => return "Minus".to_string(),
            _ => {}
        }
    }
    key.to_string()
}

/// One key press, as both platforms give it: the physical key and what it prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInput {
    code: String,
    key: String,
    /// The code was worked out from `key` because the event carried none: such a press plays
    /// but is never bound (the key panel does not know which physical key it was).
    derived: bool,
}

impl KeyInput {
    /// A press of the key `code` (a DOM code such as `KeyW`) that prints `key` (`w`, `ArrowUp`,
    /// ` `). A missing or unidentified code is worked out from `key` as a QWERTY keyboard would
    /// give it, so an event that carries only a key name still plays.
    pub fn new(code: &str, key: &str) -> KeyInput {
        let derived = code.is_empty() || code == UNIDENTIFIED;
        let code = if derived {
            code_from_key(key)
        } else {
            code.to_string()
        };
        KeyInput {
            code,
            key: key.to_string(),
            derived,
        }
    }

    /// Whether the code was worked out from the printed key (the event had none).
    pub fn is_derived(&self) -> bool {
        self.derived
    }

    /// A press known by a key name only (`w`, `ArrowUp`), with no code.
    pub fn from_name(name: &str) -> KeyInput {
        KeyInput::new("", name)
    }

    /// The physical key, as a DOM code.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// What the key prints.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Whether this press is of the key a binding names: the same physical key, and nothing else.
    /// What the key prints is only for labels, so a numpad key with Num Lock off is the numpad key,
    /// whatever the layout calls it.
    fn is(&self, bound: &str) -> bool {
        self.code == bound
    }
}

/// What a rebindable key does. The movement actions are screen directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BindAction {
    MoveUp,
    MoveUpRight,
    MoveRight,
    MoveDownRight,
    MoveDown,
    MoveDownLeft,
    MoveLeft,
    MoveUpLeft,
    Wait,
    Thermal,
    Climb,
    Thaw,
    ZoomIn,
    ZoomOut,
    OpenMenu,
}

/// The ids and default codes: one line per action in [`BindAction::ALL`] order, the id (the word
/// the settings document files it under) and then the default key codes.
const TABLE: &str = r"
move-up KeyW ArrowUp
move-up-right KeyE
move-right KeyD ArrowRight
move-down-right KeyC
move-down KeyS ArrowDown
move-down-left KeyZ
move-left KeyA ArrowLeft
move-up-left KeyQ
wait Space
thermal KeyT
climb KeyU
thaw KeyF
zoom-in Equal NumpadAdd
zoom-out Minus NumpadSubtract
open-menu Escape
";

/// The one key that always opens the menu (and is Back inside a panel).
const ESCAPE: &str = "Escape";

/// The DOM's own word for a key it cannot name.
const UNIDENTIFIED: &str = "Unidentified";

/// The DOM's prefix of a numpad key's code (`NumpadAdd`, `Numpad7`).
const NUMPAD: &str = "Numpad";

/// The DOM's prefix of a letter key's code (`KeyW`).
const KEY_PREFIX: &str = "Key";

/// The DOM's prefix of a digit key's code (`Digit4`).
const DIGIT_PREFIX: &str = "Digit";

/// The DOM's prefix of a function key's code (`F7`).
const FUNCTION_PREFIX: char = 'F';

const LETTER_PREFIXES: [&str; 2] = [KEY_PREFIX, DIGIT_PREFIX];

/// The most keys one action keeps.
const MAX_CODES: usize = 4;

impl BindAction {
    /// Every action, in the order of the table, the settings document and the key panel.
    pub const ALL: [BindAction; 15] = [
        BindAction::MoveUp,
        BindAction::MoveUpRight,
        BindAction::MoveRight,
        BindAction::MoveDownRight,
        BindAction::MoveDown,
        BindAction::MoveDownLeft,
        BindAction::MoveLeft,
        BindAction::MoveUpLeft,
        BindAction::Wait,
        BindAction::Thermal,
        BindAction::Climb,
        BindAction::Thaw,
        BindAction::ZoomIn,
        BindAction::ZoomOut,
        BindAction::OpenMenu,
    ];

    fn index(self) -> usize {
        BindAction::ALL
            .iter()
            .position(|a| *a == self)
            .unwrap_or_default()
    }

    /// The row of the key panel that rebinds this action (the panel lists [`BindAction::ALL`]).
    pub fn row(self) -> u16 {
        u16::try_from(self.index()).unwrap_or(u16::MAX)
    }

    /// The action of key panel row `row`, or `None` for the rows below the actions (reset, back).
    pub fn of_row(row: u16) -> Option<BindAction> {
        BindAction::ALL.get(usize::from(row)).copied()
    }

    /// The word the settings document files this action under (`move-up`).
    pub fn id(self) -> &'static str {
        TABLE
            .lines()
            .filter(|l| !l.trim().is_empty())
            .nth(self.index())
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or_default()
    }

    /// The action filed under `id`, if this build has one.
    pub fn from_id(id: &str) -> Option<BindAction> {
        BindAction::ALL.iter().copied().find(|a| a.id() == id)
    }

    /// The string-table key of the action's name.
    pub fn name_key(self) -> &'static str {
        match self {
            BindAction::MoveUp => keys::KEYS_ACTION_MOVE_UP,
            BindAction::MoveUpRight => keys::KEYS_ACTION_MOVE_UP_RIGHT,
            BindAction::MoveRight => keys::KEYS_ACTION_MOVE_RIGHT,
            BindAction::MoveDownRight => keys::KEYS_ACTION_MOVE_DOWN_RIGHT,
            BindAction::MoveDown => keys::KEYS_ACTION_MOVE_DOWN,
            BindAction::MoveDownLeft => keys::KEYS_ACTION_MOVE_DOWN_LEFT,
            BindAction::MoveLeft => keys::KEYS_ACTION_MOVE_LEFT,
            BindAction::MoveUpLeft => keys::KEYS_ACTION_MOVE_UP_LEFT,
            BindAction::Wait => keys::KEYS_ACTION_WAIT,
            BindAction::Thermal => keys::KEYS_ACTION_THERMAL,
            BindAction::Climb => keys::KEYS_ACTION_CLIMB,
            BindAction::Thaw => keys::KEYS_ACTION_THAW,
            BindAction::ZoomIn => keys::KEYS_ACTION_ZOOM_IN,
            BindAction::ZoomOut => keys::KEYS_ACTION_ZOOM_OUT,
            BindAction::OpenMenu => keys::KEYS_ACTION_OPEN_MENU,
        }
    }

    /// The default key codes.
    fn defaults(self) -> Vec<String> {
        TABLE
            .lines()
            .filter(|l| !l.trim().is_empty())
            .nth(self.index())
            .map(|l| l.split_whitespace().skip(1).map(str::to_string).collect())
            .unwrap_or_default()
    }

    /// The screen direction of a movement action (`N` is up).
    fn screen(self) -> Option<Compass> {
        Some(match self {
            BindAction::MoveUp => Compass::N,
            BindAction::MoveUpRight => Compass::NE,
            BindAction::MoveRight => Compass::E,
            BindAction::MoveDownRight => Compass::SE,
            BindAction::MoveDown => Compass::S,
            BindAction::MoveDownLeft => Compass::SW,
            BindAction::MoveLeft => Compass::W,
            BindAction::MoveUpLeft => Compass::NW,
            _ => return None,
        })
    }

    /// What the action does at `orientation`.
    fn key_action(self, orientation: Orientation) -> KeyAction {
        if let Some(screen) = self.screen() {
            return KeyAction::Command(Command::Move(orientation.compass(screen)));
        }
        match self {
            BindAction::Wait => KeyAction::Command(Command::Wait),
            BindAction::Thermal => KeyAction::Command(Command::ToggleThermal),
            BindAction::Climb => KeyAction::Command(Command::Climb),
            BindAction::Thaw => KeyAction::Command(Command::Thaw),
            BindAction::ZoomIn => KeyAction::Zoom(1),
            BindAction::ZoomOut => KeyAction::Zoom(-1),
            _ => KeyAction::OpenMenu,
        }
    }

    /// How many leading keys of the action cannot be changed: the menu's Escape.
    fn fixed(self) -> usize {
        usize::from(self == BindAction::OpenMenu)
    }
}

/// Why a key was not given to an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebindError {
    /// Another action has the key: ask the player to swap or keep ([`KeyMap::swap`]).
    Conflict { with: BindAction },
    /// The key is Escape: it always opens the menu.
    Reserved,
    /// A modifier, a lock key or a key with no name cannot be bound.
    NotBindable,
    /// A swap would leave the other action with no key.
    WouldUnbind,
}

/// The bindable keys that are not letters, digits, function keys or numpad keys: the DOM `code`
/// names the page and winit both give, one word each. A modifier, a lock, a media key or a key
/// with no name is not here, so it cannot be bound or loaded from a document.
const OTHER_KEYS: &str = r"
ArrowUp ArrowDown ArrowLeft ArrowRight Space Enter Tab Backspace Delete Insert Home End
PageUp PageDown Escape Minus Equal BracketLeft BracketRight Backslash Semicolon Quote
Backquote Comma Period Slash IntlBackslash
";

/// The numpad keys after the `Numpad` prefix that are not digits.
const NUMPAD_KEYS: &str = "Add Subtract Multiply Divide Decimal Enter Equal Comma";

/// Whether `code` is a real key this build can bind: an allow-list of DOM key codes, not a
/// deny-list of the ones known to be bad (a modifier, `Super`, `Meta`, a lock or an unnamed key
/// is not on it). Escape is on it only so that refusing it can say why ([`RebindError::Reserved`]).
pub fn is_bindable(code: &str) -> bool {
    if code.is_empty() || code.len() > 32 {
        return false;
    }
    if OTHER_KEYS.split_whitespace().any(|k| k == code) {
        return true;
    }
    if let Some(rest) = code.strip_prefix(KEY_PREFIX) {
        let mut c = rest.chars();
        return matches!((c.next(), c.next()), (Some(l), None) if l.is_ascii_uppercase());
    }
    if let Some(rest) = code.strip_prefix(DIGIT_PREFIX) {
        let mut c = rest.chars();
        return matches!((c.next(), c.next()), (Some(d), None) if d.is_ascii_digit());
    }
    if let Some(rest) = code.strip_prefix(NUMPAD) {
        let mut c = rest.chars();
        let one_digit = matches!((c.next(), c.next()), (Some(d), None) if d.is_ascii_digit());
        return one_digit || NUMPAD_KEYS.split_whitespace().any(|k| k == rest);
    }
    if let Some(rest) = code.strip_prefix(FUNCTION_PREFIX) {
        return rest
            .parse::<u8>()
            .is_ok_and(|n| (1..=24).contains(&n) && n.to_string() == rest);
    }
    false
}

/// The key map: the keys of each action and the printed letters learned for their labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyMap {
    codes: Vec<Vec<String>>,
    /// The character each physical key printed when it was pressed: the layout's own letter,
    /// for the label.
    labels: BTreeMap<String, String>,
    /// The document this map was read from had something the clean-up changed (a key that is
    /// not a key, a repeat, an action left bare): the next change writes every action, so the
    /// document and the map agree again.
    cleaned: bool,
}

impl Default for KeyMap {
    fn default() -> KeyMap {
        KeyMap {
            codes: BindAction::ALL.iter().map(|a| a.defaults()).collect(),
            labels: BTreeMap::new(),
            cleaned: false,
        }
    }
}

impl KeyMap {
    /// The keys of `action`, in order.
    pub fn codes(&self, action: BindAction) -> &[String] {
        self.codes.get(action.index()).map_or(&[], Vec::as_slice)
    }

    /// Whether `action` has exactly its default keys.
    pub fn is_default(&self, action: BindAction) -> bool {
        self.codes(action) == action.defaults().as_slice()
    }

    /// The action a press is bound to: its physical key is in an action's list.
    pub fn bound(&self, input: &KeyInput) -> Option<BindAction> {
        if input.code.is_empty() {
            return None;
        }
        BindAction::ALL
            .iter()
            .copied()
            .find(|a| self.codes(*a).iter().any(|c| input.is(c)))
    }

    /// Whether the next change must write every action (a clean-up changed what the document
    /// held, and has not been written back yet).
    pub fn needs_full_write(&self) -> bool {
        self.cleaned
    }

    /// The document now agrees with this map: it was written whole.
    pub fn mark_written(&mut self) {
        self.cleaned = false;
    }

    /// Takes the learned labels of `other` (a map made again from the document keeps what the
    /// keyboard has taught).
    pub fn adopt_labels(&mut self, other: &KeyMap) {
        self.labels.clone_from(&other.labels);
    }

    /// Whether swapping `code` into `action` would work: the other action keeps a key.
    pub fn can_swap(&self, action: BindAction, code: &str) -> bool {
        self.clone().swap(action, code).is_ok()
    }

    /// What a press does at `orientation`, or `None` for a key nothing is bound to.
    pub fn action_for(&self, input: &KeyInput, orientation: Orientation) -> Option<KeyAction> {
        self.bound(input).map(|a| a.key_action(orientation))
    }

    /// The map the settings document describes. An action with no entry has its default keys.
    /// An entry is cleaned: a code that is not on the allow-list of real keys (`BogusKey`, a
    /// modifier, `Super`) is dropped, so is a key another action already has, and Escape is the
    /// menu's alone. An action left with no key gets its own defaults back (those that are free),
    /// and only if even those are taken is the whole map the defaults. A load that changed
    /// anything says so ([`KeyMap::needs_full_write`]), so the next change writes the map whole.
    pub fn from_settings(settings: &Settings) -> KeyMap {
        let mut map = KeyMap::default();
        let mut taken: BTreeSet<String> = BTreeSet::new();
        taken.insert(ESCAPE.to_string());
        let mut cleaned = false;
        for action in BindAction::ALL {
            let stored = settings.binding(action.id());
            let mut list: Vec<String> = match stored {
                Some(stored) => stored.to_vec(),
                None => action.defaults(),
            };
            list.retain(|c| is_bindable(c) && c != ESCAPE);
            let mut kept: Vec<String> = Vec::new();
            for code in list {
                if taken.insert(code.clone()) {
                    kept.push(code);
                }
            }
            kept.truncate(MAX_CODES);
            if action == BindAction::OpenMenu {
                kept.insert(0, ESCAPE.to_string());
            }
            if kept.is_empty() {
                // Bare: its own defaults, where they are free.
                for code in action.defaults() {
                    if taken.insert(code.clone()) {
                        kept.push(code);
                    }
                }
            }
            if kept.is_empty() {
                return KeyMap {
                    cleaned: true,
                    ..KeyMap::default()
                };
            }
            if stored.is_some_and(|s| s != kept.as_slice()) {
                cleaned = true;
            }
            if let Some(slot) = map.codes.get_mut(action.index()) {
                *slot = kept;
            }
        }
        map.cleaned = cleaned;
        map
    }

    /// Writes the keys of `actions` into `settings`: an action with its default keys is cleared
    /// (so a later build's default reaches the player), any other is filed.
    pub fn store(&self, settings: &mut Settings, actions: &[BindAction]) -> Result<(), SaveError> {
        for action in actions {
            if self.is_default(*action) {
                settings.clear_binding(action.id());
            } else {
                let codes: Vec<&str> = self.codes(*action).iter().map(String::as_str).collect();
                settings.set_binding(action.id(), &codes)?;
            }
        }
        Ok(())
    }

    /// The action other than `except` that has `code`, if any.
    fn owner_of(&self, code: &str, except: BindAction) -> Option<BindAction> {
        BindAction::ALL
            .iter()
            .copied()
            .find(|a| *a != except && self.codes(*a).iter().any(|c| c == code))
    }

    fn check(&self, action: BindAction, code: &str) -> Result<(), RebindError> {
        if !is_bindable(code) {
            return Err(RebindError::NotBindable);
        }
        if code == ESCAPE {
            return Err(RebindError::Reserved);
        }
        match self.owner_of(code, action) {
            Some(with) => Err(RebindError::Conflict { with }),
            None => Ok(()),
        }
    }

    /// Gives `action` the key `code`, in the place of the key the panel changes: the first,
    /// or the one after Escape for the menu. The other keys of the action stay (so the arrow
    /// beside a letter stays). A key another action has is a conflict, and nothing changes.
    pub fn rebind(&mut self, action: BindAction, code: &str) -> Result<(), RebindError> {
        self.check(action, code)?;
        self.put(action, code);
        Ok(())
    }

    /// Puts `code` in the slot of `action` that a rebind changes.
    fn put(&mut self, action: BindAction, code: &str) {
        let slot = action.fixed();
        if let Some(list) = self.codes.get_mut(action.index()) {
            list.retain(|c| c != code);
            if list.len() <= slot {
                list.push(code.to_string());
            } else if let Some(at) = list.get_mut(slot) {
                *at = code.to_string();
            }
        }
    }

    /// The answer "swap" to a conflict: `action` takes `code`, and the action that had it takes
    /// the key `action` gives up. Both keep at least one key; if the other would be left with
    /// none, nothing changes.
    pub fn swap(&mut self, action: BindAction, code: &str) -> Result<(), RebindError> {
        if !is_bindable(code) {
            return Err(RebindError::NotBindable);
        }
        if code == ESCAPE {
            return Err(RebindError::Reserved);
        }
        let Some(other) = self.owner_of(code, action) else {
            return self.rebind(action, code);
        };
        let given_up = self.codes(action).get(action.fixed()).cloned();
        let mut other_list: Vec<String> = Vec::new();
        for c in self.codes(other) {
            let next = if c == code {
                match &given_up {
                    Some(old) => old.clone(),
                    None => continue,
                }
            } else {
                c.clone()
            };
            if !other_list.contains(&next) {
                other_list.push(next);
            }
        }
        if other_list.is_empty() {
            return Err(RebindError::WouldUnbind);
        }
        if let Some(slot) = self.codes.get_mut(other.index()) {
            *slot = other_list;
        }
        self.put(action, code);
        Ok(())
    }

    /// Every action back to its default keys. The learned labels stay.
    pub fn reset(&mut self) {
        let labels = std::mem::take(&mut self.labels);
        *self = KeyMap::default();
        self.labels = labels;
    }

    /// Learns what a key prints, for its label, and says whether a label changed. Only a
    /// printable character of a key is kept (`z` on the physical `KeyW` of an AZERTY keyboard),
    /// and only when `drawable` says the UI font has every character of it: a Cyrillic or Greek
    /// letter the English pack lacks would draw as a blank box, so the readable Latin label of
    /// the key stays. A press whose code was worked out from its key teaches nothing, and the
    /// numpad keeps its own `num` labels.
    pub fn observe(&mut self, input: &KeyInput, drawable: &dyn Fn(char) -> bool) -> bool {
        /// The most labels kept: a keyboard has about a hundred keys.
        const MAX_LABELS: usize = 160;
        let mut chars = input.key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return false;
        };
        if c.is_control()
            || c == ' '
            || input.code.is_empty()
            || input.derived
            || input.code.starts_with(NUMPAD)
        {
            return false;
        }
        let shown: String = c.to_uppercase().collect();
        if !shown.chars().all(drawable) {
            return false;
        }
        if self.labels.len() >= MAX_LABELS && !self.labels.contains_key(&input.code) {
            return false;
        }
        self.labels.insert(input.code.clone(), shown.clone()) != Some(shown)
    }

    /// The label of the physical key `code`: a named key by its string-table name, the numpad by
    /// `num` and its key, a letter, digit or sign by what it printed (else by what a QWERTY
    /// keyboard prints there), and any other key by its own code.
    pub fn label(&self, code: &str, strings: &Strings) -> String {
        let named = match code {
            "Space" => Some(keys::KEYCAP_SPACE),
            "ArrowUp" => Some(keys::KEYCAP_UP),
            "ArrowDown" => Some(keys::KEYCAP_DOWN),
            "ArrowLeft" => Some(keys::KEYCAP_LEFT),
            "ArrowRight" => Some(keys::KEYCAP_RIGHT),
            "Escape" => Some(keys::KEYCAP_ESC),
            "Enter" => Some(keys::KEYCAP_ENTER),
            "Tab" => Some(keys::KEYCAP_TAB),
            "Backspace" => Some(keys::KEYCAP_BACKSPACE),
            "Delete" => Some(keys::KEYCAP_DELETE),
            "Insert" => Some(keys::KEYCAP_INSERT),
            "Home" => Some(keys::KEYCAP_HOME),
            "End" => Some(keys::KEYCAP_END),
            "PageUp" => Some(keys::KEYCAP_PAGE_UP),
            "PageDown" => Some(keys::KEYCAP_PAGE_DOWN),
            _ => None,
        };
        if let Some(key) = named {
            return strings.get(key, &Args::new());
        }
        if let Some(printed) = self.labels.get(code) {
            return printed.clone();
        }
        if let Some(rest) = code.strip_prefix(NUMPAD) {
            let shown = match rest {
                "Add" => "+".to_string(),
                "Subtract" => "-".to_string(),
                "Multiply" => "*".to_string(),
                "Divide" => "/".to_string(),
                "Decimal" => ".".to_string(),
                "Equal" => "=".to_string(),
                "Comma" => ",".to_string(),
                "Enter" => strings.get(keys::KEYCAP_ENTER, &Args::new()),
                other => other.to_string(),
            };
            return strings.get(
                keys::KEYCAP_NUMPAD,
                &Args::new().text(keys::ARG_KEY, &shown),
            );
        }
        for prefix in LETTER_PREFIXES {
            if let Some(rest) = code.strip_prefix(prefix)
                && rest.chars().count() == 1
            {
                return rest.to_string();
            }
        }
        match code {
            "Equal" => "=".to_string(),
            "Minus" => "-".to_string(),
            "Comma" => ",".to_string(),
            "Period" => ".".to_string(),
            "Slash" => "/".to_string(),
            "Semicolon" => ";".to_string(),
            "Quote" => "'".to_string(),
            "Backquote" => "`".to_string(),
            "BracketLeft" => "[".to_string(),
            "BracketRight" => "]".to_string(),
            "Backslash" | "IntlBackslash" => "\\".to_string(),
            other => other.to_string(),
        }
    }

    /// The labels of all the keys of `action`, joined for a row of the key panel.
    pub fn labels_of(&self, action: BindAction, strings: &Strings) -> String {
        self.codes(action)
            .iter()
            .map(|c| self.label(c, strings))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_save::settings::from_text;

    fn input(code: &str, key: &str) -> KeyInput {
        KeyInput::new(code, key)
    }

    fn at0(map: &KeyMap, i: &KeyInput) -> Option<KeyAction> {
        map.action_for(i, Orientation::NORTH_UP)
    }

    fn mv(c: Compass) -> Option<KeyAction> {
        Some(KeyAction::Command(Command::Move(c)))
    }

    #[test]
    fn matching_is_by_the_physical_code_only_and_a_numpad_key_is_its_own_key() {
        // Numpad8 with Num Lock off reports `ArrowUp` as what it prints and is still the numpad
        // key, so it does not move, and it can be bound and then acts as itself, while the arrow
        // keys keep working.
        let mut map = KeyMap::default();
        assert_eq!(at0(&map, &input("Numpad8", "ArrowUp")), None);
        assert_eq!(at0(&map, &input("Numpad8", "8")), None);
        assert_eq!(map.rebind(BindAction::Wait, "Numpad8"), Ok(()));
        assert_eq!(map.codes(BindAction::Wait), ["Numpad8"]);
        let wait = Some(KeyAction::Command(Command::Wait));
        assert_eq!(at0(&map, &input("Numpad8", "ArrowUp")), wait);
        assert_eq!(at0(&map, &input("Numpad8", "8")), wait);
        // The real arrow key is not the numpad key: it still moves, Wait has a working key.
        assert_eq!(at0(&map, &input("ArrowUp", "ArrowUp")), mv(Compass::N));
        // The conflict check uses the same rule: ArrowUp is Move up's, Numpad8 is Wait's.
        assert_eq!(
            map.rebind(BindAction::Thermal, "Numpad8"),
            Err(RebindError::Conflict {
                with: BindAction::Wait
            })
        );
        // A press with no code works out one from what it prints and plays, but it is not a key
        // the panel can bind.
        assert!(input("", "w").is_derived());
        assert!(!input("KeyW", "w").is_derived());
        assert_eq!(at0(&map, &input("", "ArrowUp")), mv(Compass::N));
    }

    #[test]
    fn the_movement_keys_follow_the_camera_orientation() {
        // Up the screen is north at 0 quarter turns, east at 1 (the viewer has gone round to the
        // west), south at 2 and west at 3.
        let map = KeyMap::default();
        // key, then the answer at orientations 0, 1, 2 and 3.
        let table = [
            ("KeyW", [Compass::N, Compass::E, Compass::S, Compass::W]),
            ("KeyE", [Compass::NE, Compass::SE, Compass::SW, Compass::NW]),
            ("KeyD", [Compass::E, Compass::S, Compass::W, Compass::N]),
            ("KeyC", [Compass::SE, Compass::SW, Compass::NW, Compass::NE]),
            ("KeyS", [Compass::S, Compass::W, Compass::N, Compass::E]),
            ("KeyZ", [Compass::SW, Compass::NW, Compass::NE, Compass::SE]),
            ("KeyA", [Compass::W, Compass::N, Compass::E, Compass::S]),
            ("KeyQ", [Compass::NW, Compass::NE, Compass::SE, Compass::SW]),
        ];
        for (code, expected) in table {
            for (turns, want) in expected.into_iter().enumerate() {
                let o = Orientation::new(u8::try_from(turns).expect("0 to 3"));
                assert_eq!(
                    map.action_for(&input(code, ""), o),
                    mv(want),
                    "{code} at {turns} quarter turns"
                );
            }
        }
        // A turn changes nothing else: wait, thermal sight, zoom and the menu are the same.
        for turns in 0..4 {
            let o = Orientation::new(turns);
            assert_eq!(
                map.action_for(&input("Space", " "), o),
                Some(KeyAction::Command(Command::Wait))
            );
            assert_eq!(
                map.action_for(&input("Escape", ""), o),
                Some(KeyAction::OpenMenu)
            );
            assert_eq!(
                map.action_for(&input("Equal", "="), o),
                Some(KeyAction::Zoom(1))
            );
        }
        // Quarter turns are counted modulo four.
        assert_eq!(Orientation::new(4), Orientation::NORTH_UP);
        assert_eq!(Orientation::new(7).quarter_turns(), 3);
        // The script letters are compass directions, whatever the camera does.
        assert_eq!(
            rimedelve_game::parse_script("w"),
            vec![Command::Move(Compass::N)]
        );
    }

    #[test]
    fn physical_codes_make_wasd_work_on_an_azerty_layout() {
        // AZERTY: the key in the QWERTY `w` position prints `z`, the one in `a` prints `q`.
        let mut map = KeyMap::default();
        let strings = Strings::english();
        assert_eq!(at0(&map, &input("KeyW", "z")), mv(Compass::N));
        assert_eq!(at0(&map, &input("KeyA", "q")), mv(Compass::W));
        // The printed `z` does not move south-west: only the physical position counts.
        assert_ne!(at0(&map, &input("KeyW", "z")), mv(Compass::SW));
        // Dvorak, where the `w` position prints a comma.
        assert_eq!(at0(&map, &input("KeyW", ",")), mv(Compass::N));
        // The label is the layout's own letter once the key has been heard, the QWERTY one before.
        assert_eq!(map.label("KeyW", &strings), "W");
        let latin = |c: char| c.is_ascii();
        map.observe(&input("KeyW", "z"), &latin);
        assert_eq!(map.label("KeyW", &strings), "Z");
        assert_eq!(map.labels_of(BindAction::MoveUp, &strings), "Z, up");
        // A named key is never relabelled by what it prints.
        map.observe(&input("Space", " "), &latin);
        assert_eq!(map.label("Space", &strings), "space");
        // A letter the UI font has no glyph for (Cyrillic on an ЙЦУКЕН layout) would draw as a
        // blank box: the readable Latin label of the key stays.
        assert!(!map.observe(&input("KeyQ", "й"), &latin));
        assert_eq!(map.label("KeyQ", &strings), "Q");
        // A press with no code, and a numpad key, teach nothing.
        assert!(!map.observe(&input("", "x"), &latin));
        assert!(!map.observe(&input("Numpad7", "7"), &latin));
        assert_eq!(map.label("Numpad7", &strings), "num 7");
    }

    #[test]
    fn a_rebind_changes_the_command_not_the_script_letter() {
        let mut map = KeyMap::default();
        assert_eq!(map.rebind(BindAction::MoveUp, "KeyI"), Ok(()));
        assert_eq!(at0(&map, &input("KeyI", "i")), mv(Compass::N));
        // The old letter is free now and means nothing; the arrow beside it stays.
        assert_eq!(at0(&map, &input("KeyW", "w")), None);
        assert_eq!(at0(&map, &input("ArrowUp", "ArrowUp")), mv(Compass::N));
        // A script does not read the key map: its `w` is still north.
        assert_eq!(
            rimedelve_game::parse_script("w"),
            vec![Command::Move(Compass::N)]
        );
        // Rebinding to a key the action already has puts it in the place of the first key.
        assert_eq!(map.rebind(BindAction::MoveUp, "ArrowUp"), Ok(()));
        assert_eq!(map.codes(BindAction::MoveUp), ["ArrowUp"]);
        // Reset puts everything back.
        map.reset();
        assert_eq!(map, KeyMap::default());
    }

    #[test]
    fn a_conflict_asks_swap_or_refuse_and_never_leaves_an_action_unbound() {
        let mut map = KeyMap::default();
        let before = map.clone();
        // Refuse: the key is Thermal's, and nothing changes.
        assert_eq!(
            map.rebind(BindAction::Wait, "KeyT"),
            Err(RebindError::Conflict {
                with: BindAction::Thermal
            })
        );
        assert_eq!(map, before);
        // Swap: Wait takes KeyT and Thermal takes Space.
        assert_eq!(map.swap(BindAction::Wait, "KeyT"), Ok(()));
        assert_eq!(map.codes(BindAction::Wait), ["KeyT"]);
        assert_eq!(map.codes(BindAction::Thermal), ["Space"]);
        // A swap with an action that keeps another key puts the given-up key in its place.
        let mut map = KeyMap::default();
        assert_eq!(map.swap(BindAction::Wait, "KeyW"), Ok(()));
        assert_eq!(map.codes(BindAction::Wait), ["KeyW"]);
        assert_eq!(map.codes(BindAction::MoveUp), ["Space", "ArrowUp"]);
        // Whatever is done, every action keeps a key and no key has two actions.
        let mut map = KeyMap::default();
        let attempts: Vec<(BindAction, &str)> = vec![
            (BindAction::Wait, "KeyT"),
            (BindAction::MoveUp, "KeyS"),
            (BindAction::OpenMenu, "KeyF"),
            (BindAction::Thaw, "Space"),
            (BindAction::ZoomIn, "Minus"),
            (BindAction::Climb, "ArrowLeft"),
            (BindAction::MoveLeft, "KeyU"),
        ];
        for (action, code) in attempts {
            let _ = map.rebind(action, code);
            let _ = map.swap(action, code);
        }
        let mut seen = BTreeSet::new();
        for action in BindAction::ALL {
            assert!(!map.codes(action).is_empty(), "{action:?} is bound");
            for code in map.codes(action) {
                assert!(seen.insert(code.clone()), "{code} has one action");
            }
        }
    }

    #[test]
    fn a_swap_that_would_leave_the_other_action_bare_changes_nothing() {
        // Escape is the menu's own key: no other action can take it.
        let mut map = KeyMap::default();
        assert_eq!(
            map.rebind(BindAction::Wait, "Escape"),
            Err(RebindError::Reserved)
        );
        assert_eq!(
            map.swap(BindAction::Wait, "Escape"),
            Err(RebindError::Reserved)
        );
        // The menu has no second key to give in exchange, so thermal sight, whose only key this
        // is, would be left with none.
        assert_eq!(map.codes(BindAction::OpenMenu), ["Escape"]);
        assert_eq!(
            map.swap(BindAction::OpenMenu, "KeyT"),
            Err(RebindError::WouldUnbind)
        );
        assert_eq!(map, KeyMap::default());
    }

    #[test]
    fn escape_or_the_menu_key_cannot_be_unbound() {
        // Escape is reserved: no action takes it, and the menu always has it.
        let mut map = KeyMap::default();
        for action in BindAction::ALL {
            if action != BindAction::OpenMenu {
                assert_eq!(map.rebind(action, "Escape"), Err(RebindError::Reserved));
            }
        }
        // The menu may have a second key beside Escape, and Escape stays first.
        assert_eq!(map.rebind(BindAction::OpenMenu, "F10"), Ok(()));
        assert_eq!(map.codes(BindAction::OpenMenu), ["Escape", "F10"]);
        assert_eq!(at0(&map, &input("F10", "F10")), Some(KeyAction::OpenMenu));
        assert_eq!(
            at0(&map, &input("Escape", "Escape")),
            Some(KeyAction::OpenMenu)
        );
        // A settings document that unbinds the menu, or hands Escape to another action, still has
        // Escape on the menu and Escape nowhere else.
        let settings = document(&[("open-menu", &[]), ("wait", &["Escape"])]);
        let map = KeyMap::from_settings(&settings);
        assert_eq!(map.codes(BindAction::OpenMenu), ["Escape"]);
        assert_eq!(map.bound(&input("Escape", "")), Some(BindAction::OpenMenu));
        // The wait action lost its only key to the clean-up, and has its own default back.
        assert_eq!(map.codes(BindAction::Wait), ["Space"]);
        assert!(map.needs_full_write(), "the clean-up is to be written back");
    }

    #[test]
    fn modifiers_and_lock_keys_cannot_be_bound() {
        let mut map = KeyMap::default();
        // The DOM's names for the modifiers and locks, winit's own for the same keys (`Super` is
        // the Command or Windows key, `Meta` and `Hyper` are winit's), `Unidentified`, a code that
        // is made up, and text that is no code at all: none is on the allow-list of real keys.
        for code in [
            "ShiftLeft",
            "ControlRight",
            "AltLeft",
            "MetaLeft",
            "MetaRight",
            "SuperLeft",
            "SuperRight",
            "Meta",
            "Hyper",
            "Fn",
            "FnLock",
            "CapsLock",
            "NumLock",
            "Unidentified",
            "BogusKey",
            "F0",
            "F25",
            "F07",
            "KeyWW",
            "Keyw",
            "Digit10",
            "NumpadFoo",
            "",
            "Key W",
        ] {
            assert_eq!(
                map.rebind(BindAction::Wait, code),
                Err(RebindError::NotBindable),
                "{code:?}"
            );
        }
        // And real ones are: letters, digits, function keys, the numpad, the named keys.
        for code in [
            "KeyA",
            "Digit0",
            "F1",
            "F24",
            "Numpad0",
            "NumpadEnter",
            "NumpadDecimal",
            "PageDown",
            "Backquote",
            "ArrowLeft",
            "Space",
        ] {
            assert!(is_bindable(code), "{code}");
        }
    }

    #[test]
    fn a_saved_code_that_is_not_a_real_key_is_dropped_like_any_other_bad_line() {
        // `bind wait BogusKey` leaves Wait with its own default, not with a dead action and not a
        // reset of everything else the player set.
        let map = KeyMap::from_settings(&document(&[
            ("wait", &["BogusKey"]),
            ("move-up", &["KeyI", "ArrowUp"]),
            ("thermal", &["SuperLeft", "KeyG"]),
        ]));
        assert_eq!(map.codes(BindAction::Wait), ["Space"]);
        assert_eq!(map.codes(BindAction::MoveUp), ["KeyI", "ArrowUp"]);
        assert_eq!(map.codes(BindAction::Thermal), ["KeyG"]);
        assert!(map.needs_full_write());
        // A document with nothing to clean is not rewritten whole.
        let clean = KeyMap::from_settings(&document(&[("move-up", &["KeyI", "ArrowUp"])]));
        assert!(!clean.needs_full_write());
        assert!(!KeyMap::default().needs_full_write());
    }

    /// A settings document with these bindings, written to its text and read back from it.
    fn document(binds: &[(&str, &[&str])]) -> Settings {
        let mut settings = Settings::default();
        for (action, codes) in binds {
            settings.set_binding(action, codes).expect("a binding");
        }
        let text = settings
            .to_text(rimedelve_save::settings::meta_for("test", 1))
            .expect("the document is written");
        from_text(&text).expect("the document loads").settings
    }

    #[test]
    fn keys_round_trip_through_the_settings_document() {
        use rimedelve_save::settings::SettingsSession;
        use rimedelve_save::store::MemStore;
        let mut store = MemStore::default();
        let mut session = SettingsSession::open(&store, "test");
        let mut map = KeyMap::default();
        assert_eq!(map.rebind(BindAction::MoveUp, "KeyI"), Ok(()));
        assert_eq!(map.swap(BindAction::Wait, "KeyT"), Ok(()));
        let touched = [BindAction::MoveUp, BindAction::Wait, BindAction::Thermal];
        session
            .change(&mut store, |s| map.store(s, &touched))
            .expect("the change is made");
        assert!(session.poll(&mut store).is_some_and(|r| r.is_ok()));
        // A new session over the same store reads the same keys.
        let reopened = SettingsSession::open(&store, "test");
        let loaded = KeyMap::from_settings(reopened.settings());
        assert_eq!(loaded.codes(BindAction::MoveUp), ["KeyI", "ArrowUp"]);
        assert_eq!(loaded.codes(BindAction::Wait), ["KeyT"]);
        assert_eq!(loaded.codes(BindAction::Thermal), ["Space"]);
        assert_eq!(loaded.codes(BindAction::MoveDown), ["KeyS", "ArrowDown"]);
        // An action put back to its default is cleared from the document.
        let mut back = loaded.clone();
        back.reset();
        let mut settings = reopened.settings().clone();
        back.store(&mut settings, &BindAction::ALL).expect("stored");
        assert!(settings.bindings().is_empty());
    }

    #[test]
    fn a_settings_document_with_an_unknown_action_loads_and_keeps_the_rest() {
        let mut settings = document(&[
            ("move-up", &["KeyI", "ArrowUp"]),
            ("some-future-action", &["KeyZ", "SomeNewKey"]),
            ("zoom-in", &["Equal"]),
        ]);
        let map = KeyMap::from_settings(&settings);
        assert_eq!(map.codes(BindAction::MoveUp), ["KeyI", "ArrowUp"]);
        assert_eq!(map.codes(BindAction::ZoomIn), ["Equal"]);
        // The rest of the map is the defaults.
        assert_eq!(map.codes(BindAction::MoveLeft), ["KeyA", "ArrowLeft"]);
        // Storing a change keeps the future action's entry.
        let mut changed = map.clone();
        assert_eq!(changed.rebind(BindAction::Wait, "KeyB"), Ok(()));
        changed
            .store(&mut settings, &[BindAction::Wait])
            .expect("stored");
        assert_eq!(
            settings.binding("some-future-action"),
            Some(["KeyZ".to_string(), "SomeNewKey".to_string()].as_slice())
        );
        assert_eq!(
            settings.binding("wait"),
            Some(["KeyB".to_string()].as_slice())
        );
    }

    #[test]
    fn a_document_that_gives_one_key_to_two_actions_or_leaves_one_bare_is_cleaned_up() {
        // KeyW is move-up's and, in the document, also wait's: the first action keeps it.
        let map = KeyMap::from_settings(&document(&[("wait", &["KeyW", "KeyB"])]));
        assert_eq!(map.codes(BindAction::MoveUp), ["KeyW", "ArrowUp"]);
        assert_eq!(map.codes(BindAction::Wait), ["KeyB"]);
        // An action whose only keys are taken is bare: its own default keys come back, where they
        // are free (Wait has Space, Thermal has KeyT); the rest of the player's map stays.
        let bare = document(&[
            ("wait", &["KeyW"]),
            ("thermal", &["KeyW"]),
            ("climb", &["KeyJ"]),
        ]);
        let map = KeyMap::from_settings(&bare);
        assert_eq!(map.codes(BindAction::Wait), ["Space"]);
        assert_eq!(map.codes(BindAction::Thermal), ["KeyT"]);
        assert_eq!(map.codes(BindAction::Climb), ["KeyJ"]);
        // Only when even the defaults are taken is the whole map the defaults.
        let taken = document(&[("wait", &["KeyW"]), ("move-up", &["Space"])]);
        let map = KeyMap::from_settings(&taken);
        assert_eq!(map.codes(BindAction::MoveUp), ["Space"]);
        assert_eq!(
            map.codes(BindAction::Wait),
            ["KeyW"],
            "wait took the free key"
        );
        let stuck = document(&[("move-up", &["Space", "KeyW"]), ("wait", &["KeyW"])]);
        let map = KeyMap::from_settings(&stuck);
        assert!(BindAction::ALL.iter().all(|a| map.is_default(*a)));
        assert!(map.needs_full_write());
        // A key that cannot be bound is dropped.
        let map = KeyMap::from_settings(&document(&[("wait", &["ShiftLeft", "KeyB"])]));
        assert_eq!(map.codes(BindAction::Wait), ["KeyB"]);
    }

    #[test]
    fn the_zoom_keys_are_physical_keys_too_what_they_print_does_not_zoom() {
        // The printed character is only for labels. AZERTY has `-` on the `Digit6` key, which is
        // not a zoom key; the `Minus` position and the numpad are.
        let mut map = KeyMap::default();
        assert_eq!(at0(&map, &input("Digit6", "-")), None);
        assert_eq!(at0(&map, &input("Minus", ")")), Some(KeyAction::Zoom(-1)));
        assert_eq!(
            at0(&map, &input("NumpadSubtract", "-")),
            Some(KeyAction::Zoom(-1))
        );
        // The zoom keys are rebound like any other, and a printed `+` does not zoom.
        assert_eq!(map.rebind(BindAction::ZoomOut, "KeyJ"), Ok(()));
        assert_eq!(at0(&map, &input("KeyJ", "j")), Some(KeyAction::Zoom(-1)));
        assert_eq!(at0(&map, &input("Digit0", "+")), None);
        assert_eq!(at0(&map, &input("Equal", "+")), Some(KeyAction::Zoom(1)));
    }

    #[test]
    fn ids_names_and_defaults_are_consistent() {
        let mut ids = BTreeSet::new();
        for action in BindAction::ALL {
            assert!(ids.insert(action.id()), "{} is unique", action.id());
            assert_eq!(BindAction::from_id(action.id()), Some(action));
            assert!(!action.defaults().is_empty(), "{action:?} has a default");
            assert!(
                Strings::english().has(action.name_key()),
                "{action:?} has a name"
            );
        }
        assert_eq!(BindAction::from_id("no-such-action"), None);
        // No key is a default of two actions.
        let mut seen = BTreeSet::new();
        for action in BindAction::ALL {
            for code in action.defaults() {
                assert!(seen.insert(code.clone()), "{code} is a default twice");
            }
        }
    }

    #[test]
    fn labels_say_what_a_key_is_in_words() {
        let map = KeyMap::default();
        let strings = Strings::english();
        assert_eq!(map.label("ArrowUp", &strings), "up");
        assert_eq!(map.label("Escape", &strings), "esc");
        assert_eq!(map.label("NumpadAdd", &strings), "num +");
        assert_eq!(map.label("Numpad7", &strings), "num 7");
        assert_eq!(map.label("Digit4", &strings), "4");
        assert_eq!(map.label("Equal", &strings), "=");
        assert_eq!(map.label("F7", &strings), "F7");
        assert_eq!(map.labels_of(BindAction::ZoomIn, &strings), "=, num +");
        // Every named key is a string-table word, not the raw DOM code.
        for (code, word) in [
            ("PageDown", "page down"),
            ("PageUp", "page up"),
            ("Delete", "delete"),
            ("Insert", "insert"),
            ("Home", "home"),
            ("End", "end"),
            ("Backspace", "backspace"),
            ("Tab", "tab"),
            ("Enter", "enter"),
            ("NumpadEnter", "num enter"),
        ] {
            assert_eq!(map.label(code, &strings), word, "{code}");
        }
        for (code, face) in [("BracketLeft", "["), ("Slash", "/"), ("Backquote", "`")] {
            assert_eq!(map.label(code, &strings), face, "{code}");
        }
        // The test locale answers the same keys in its own words.
        let xx = Strings::load(
            &[
                (
                    "xx.txt",
                    include_str!("../../rimedelve_ui/tests/fixtures/xx.txt"),
                ),
                (
                    "plural-other-only.txt",
                    include_str!("../../rimedelve_ui/tests/fixtures/plural-other-only.txt"),
                ),
                (
                    "wrap-cjk.txt",
                    include_str!("../../rimedelve_ui/tests/fixtures/wrap-cjk.txt"),
                ),
            ],
            "xx",
        )
        .expect("the test locale loads");
        assert_eq!(map.label("PageDown", &xx), "xx page down");
    }

    #[test]
    fn a_press_with_no_code_and_no_key_is_bound_to_nothing() {
        let map = KeyMap::default();
        assert_eq!(map.bound(&input("", "")), None);
        assert_eq!(map.bound(&input("Unidentified", "")), None);
        assert_eq!(
            map.bound(&input("Unidentified", "w")),
            Some(BindAction::MoveUp)
        );
    }
}
