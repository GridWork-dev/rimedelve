//! What the settings panel and the key panel change.
//!
//! The panels return [`SettingsIntent`]s and, for a key that was waited for, the client hands the
//! press to [`Controls::capture`]. This module turns them into changes of the settings document
//! (through `rimedelve_save`'s session, so a write is atomic and a newer file is never replaced),
//! of the key map and of what the window shows, and says what the host must do about it
//! ([`Applied`]): lay the grid out again, redraw the key panel, open
//! the conflict prompt. Pure and the same on every target; the host owns the store.
//!
//! A change that the settings session refuses (a read-only file from a newer build, a setter that
//! says no) changes nothing at all, not even in memory, and comes back as [`Applied::error`].

use crate::keymap::{BindAction, KeyInput, KeyMap, RebindError};
use rimedelve_save::SaveError;
use rimedelve_save::settings::{Settings, SettingsSession, UiScale};
use rimedelve_save::store::Store;
use rimedelve_ui::input::{SettingsIntent, Step};
use rimedelve_ui::text::Strings;
use rimedelve_ui::views::{ConflictView, KeyRowView, KeysView, SettingsView};

/// A key waited for was in use by another action.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    action: BindAction,
    code: String,
    with: BindAction,
}

/// What the host does after a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// The text size changed: the grid is laid out again with the next frame.
    pub text_size: bool,
    /// The key panel's rows changed.
    pub keys: bool,
    /// Open the conflict prompt: the key waited for is in use.
    pub conflict: Option<ConflictView>,
    /// The key waited for was taken, or Escape ended the wait: the wait is over.
    pub capture_ended: bool,
    /// Why a change was refused, or why its write could not start.
    pub error: Option<String>,
}

/// The key map and the text size the window uses, and the one key conflict that waits for an
/// answer.
#[derive(Debug, Clone)]
pub struct Controls {
    keymap: KeyMap,
    text_size: Option<u8>,
    /// The largest text size the window allows, from the last frame.
    text_size_max: u8,
    pending: Option<Pending>,
}

impl Default for Controls {
    fn default() -> Controls {
        Controls::new(&Settings::default())
    }
}

/// The text size after `step`: automatic, then 1 up to `max`. Down stops at automatic, Up at
/// `max`, and the press of the row (Cycle) goes round from `max` to automatic.
fn stepped_text_size(now: Option<u8>, max: u8, step: Step) -> Option<u8> {
    let up = || match now {
        None => (max >= 1).then_some(1),
        Some(n) if n < max => Some(n + 1),
        Some(n) => Some(n.min(max.max(1))),
    };
    match step {
        Step::Down => match now {
            None | Some(1) => None,
            Some(n) => Some(n - 1),
        },
        Step::Up => up(),
        Step::Cycle => match now {
            Some(n) if n >= max => None,
            _ => up(),
        },
    }
}

impl Controls {
    /// The map and the text size of these settings.
    pub fn new(settings: &Settings) -> Controls {
        Controls {
            keymap: KeyMap::from_settings(settings),
            text_size: match settings.ui_scale() {
                UiScale::Auto => None,
                UiScale::Fixed(n) => Some(n),
            },
            text_size_max: 0,
            pending: None,
        }
    }

    pub fn keymap(&self) -> &KeyMap {
        &self.keymap
    }

    pub fn keymap_mut(&mut self) -> &mut KeyMap {
        &mut self.keymap
    }

    /// The text size the player chose: `None` is automatic.
    pub fn text_size(&self) -> Option<u8> {
        self.text_size
    }

    /// Records the largest text size the window allows; says whether it changed.
    pub fn set_text_size_max(&mut self, max: u8) -> bool {
        std::mem::replace(&mut self.text_size_max, max) != max
    }

    /// What the settings panel shows.
    pub fn settings_view(&self) -> SettingsView {
        SettingsView {
            text_size: self.text_size,
            text_size_max: self.text_size_max,
        }
    }

    /// What the key panel shows: one row per action, with the keys it has, in words.
    pub fn keys_view(&self, strings: &Strings) -> KeysView {
        KeysView {
            rows: BindAction::ALL
                .iter()
                .map(|action| KeyRowView {
                    action: action.name_key(),
                    keys: self.keymap.labels_of(*action, strings),
                })
                .collect(),
        }
    }

    /// Applies a change the settings panel asked for.
    pub fn apply(
        &mut self,
        intent: SettingsIntent,
        session: &mut SettingsSession,
        store: &mut dyn Store,
    ) -> Applied {
        let mut done = Applied::default();
        match intent {
            SettingsIntent::TextSize(step) => {
                let next = stepped_text_size(self.text_size, self.text_size_max, step);
                let scale = next.map_or(UiScale::Auto, UiScale::Fixed);
                match session.change(store, |s| s.set_ui_scale(scale)) {
                    Ok(()) => {
                        self.text_size = next;
                        done.text_size = true;
                    }
                    Err(e) => self.refused(&e, session, &mut done),
                }
            }
            SettingsIntent::ResetKeys => {
                let mut fresh = self.keymap.clone();
                fresh.reset();
                self.commit_keys(session, store, fresh, &BindAction::ALL, &mut done);
            }
            SettingsIntent::Conflict { swap } => {
                let Some(pending) = self.pending.take() else {
                    return done;
                };
                if !swap {
                    return done;
                }
                let mut next = self.keymap.clone();
                if let Err(e) = next.swap(pending.action, &pending.code) {
                    done.error = Some(format!("{e:?}"));
                    return done;
                }
                let touched = [pending.action, pending.with];
                self.commit_keys(session, store, next, &touched, &mut done);
            }
        }
        done
    }

    /// Writes a changed key map: the `touched` actions, or every action when the load of the
    /// document cleaned something that has not been written back yet. Only after the session took
    /// the change does the map become the one in use.
    fn commit_keys(
        &mut self,
        session: &mut SettingsSession,
        store: &mut dyn Store,
        mut next: KeyMap,
        touched: &[BindAction],
        done: &mut Applied,
    ) {
        let everything = BindAction::ALL;
        let list: &[BindAction] = if next.needs_full_write() {
            &everything
        } else {
            touched
        };
        match session.change(store, |s| next.store(s, list)) {
            Ok(()) => {
                next.mark_written();
                self.keymap = next;
                done.keys = true;
            }
            Err(e) => self.refused(&e, session, done),
        }
    }

    /// A change the session refused or could not start: the session's settings are the truth (a
    /// write that cannot start still leaves the change in memory, a read-only file leaves nothing
    /// changed), so the key map and the text size are made from them again,
    /// and the panels redraw from them.
    fn refused(&mut self, error: &SaveError, session: &SettingsSession, done: &mut Applied) {
        let mut keymap = KeyMap::from_settings(session.settings());
        keymap.adopt_labels(&self.keymap);
        self.keymap = keymap;
        self.text_size = match session.settings().ui_scale() {
            UiScale::Auto => None,
            UiScale::Fixed(n) => Some(n),
        };
        done.keys = true;
        done.text_size = true;
        done.error = Some(error.to_string());
    }

    /// The press of a key the key panel waited for, for the action of row `row`. Escape ends the
    /// wait; a key that cannot be bound (a modifier) is ignored and the wait goes on; a free key
    /// is bound at once; a key that another action has opens the conflict prompt.
    pub fn capture(
        &mut self,
        row: u16,
        input: &KeyInput,
        session: &mut SettingsSession,
        store: &mut dyn Store,
        strings: &Strings,
    ) -> Applied {
        let mut done = Applied::default();
        let Some(action) = BindAction::of_row(row) else {
            done.capture_ended = true;
            return done;
        };
        let code = input.code();
        if code == "Escape" {
            done.capture_ended = true;
            return done;
        }
        // A press with no physical code (its code was worked out from what it prints) plays but
        // cannot be bound: keep waiting for a real key.
        if input.is_derived() {
            return done;
        }
        let mut next = self.keymap.clone();
        match next.rebind(action, code) {
            Ok(()) => {
                done.capture_ended = true;
                self.commit_keys(session, store, next, &[action], &mut done);
            }
            Err(RebindError::Conflict { with }) => {
                self.pending = Some(Pending {
                    action,
                    code: code.to_string(),
                    with,
                });
                done.capture_ended = true;
                done.conflict = Some(ConflictView {
                    key: self.keymap.label(code, strings),
                    action: with.name_key(),
                    // Offered only if it can work: the other action must keep a key.
                    can_swap: self.keymap.can_swap(action, code),
                });
            }
            // A modifier or a lock key: keep waiting for a real one.
            Err(RebindError::NotBindable) => {}
            Err(RebindError::Reserved | RebindError::WouldUnbind) => done.capture_ended = true,
        }
        done
    }

    /// Whether a conflict waits for the answer of the prompt.
    pub fn conflict_pending(&self) -> bool {
        self.pending.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_save::store::MemStore;

    fn open() -> (SettingsSession, MemStore, Controls) {
        let store = MemStore::default();
        let session = SettingsSession::open(&store, "test");
        let controls = Controls::new(session.settings());
        (session, store, controls)
    }

    #[test]
    fn a_change_is_written_and_reads_back() {
        let (mut session, mut store, mut controls) = open();
        controls.set_text_size_max(3);
        let done = controls.apply(SettingsIntent::TextSize(Step::Up), &mut session, &mut store);
        assert!(done.text_size);
        assert!(session.poll(&mut store).is_some_and(|r| r.is_ok()));
        let reopened = SettingsSession::open(&store, "test");
        assert_eq!(reopened.settings().ui_scale(), UiScale::Fixed(1));
    }

    #[test]
    fn the_text_size_goes_auto_then_1_up_to_the_largest_the_window_allows() {
        let (mut session, mut store, mut controls) = open();
        assert!(controls.set_text_size_max(3));
        assert!(!controls.set_text_size_max(3));
        let size = |c: &Controls| c.text_size();
        assert_eq!(size(&controls), None);
        let mut seen = Vec::new();
        for _ in 0..5 {
            let done = controls.apply(
                SettingsIntent::TextSize(Step::Cycle),
                &mut session,
                &mut store,
            );
            assert!(done.text_size);
            seen.push(size(&controls));
        }
        // 1, 2, 3, then round to automatic, then 1 again.
        assert_eq!(seen, [Some(1), Some(2), Some(3), None, Some(1)]);
        // Up stops at the largest, Down stops at automatic.
        for _ in 0..5 {
            controls.apply(SettingsIntent::TextSize(Step::Up), &mut session, &mut store);
        }
        assert_eq!(size(&controls), Some(3));
        for _ in 0..5 {
            controls.apply(
                SettingsIntent::TextSize(Step::Down),
                &mut session,
                &mut store,
            );
        }
        assert_eq!(size(&controls), None);
        // It is the document's too: a fixed size is stored, automatic is automatic.
        controls.apply(SettingsIntent::TextSize(Step::Up), &mut session, &mut store);
        assert_eq!(session.settings().ui_scale(), UiScale::Fixed(1));
        assert_eq!(
            Controls::new(session.settings()).text_size(),
            Some(1),
            "a restart reads it"
        );
        // A window that allows no size (below the minimum) has only automatic.
        let (mut session, mut store, mut small) = open();
        small.set_text_size_max(0);
        small.apply(SettingsIntent::TextSize(Step::Up), &mut session, &mut store);
        assert_eq!(small.text_size(), None);
    }

    #[test]
    fn a_captured_key_rebinds_and_is_stored_and_escape_ends_the_wait() {
        let (mut session, mut store, mut controls) = open();
        let strings = Strings::english();
        let up = BindAction::MoveUp.row();
        // A modifier is not a key: the wait goes on.
        let done = controls.capture(
            up,
            &KeyInput::new("ShiftLeft", "Shift"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(!done.capture_ended && !done.keys);
        // Escape ends it and changes nothing.
        let done = controls.capture(
            up,
            &KeyInput::new("Escape", "Escape"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(done.capture_ended && !done.keys);
        assert!(controls.keymap().is_default(BindAction::MoveUp));
        // A free key is bound at once and written.
        let done = controls.capture(
            up,
            &KeyInput::new("KeyI", "i"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(done.capture_ended && done.keys && done.conflict.is_none());
        assert_eq!(
            controls.keymap().codes(BindAction::MoveUp),
            ["KeyI", "ArrowUp"]
        );
        assert_eq!(
            session.settings().binding("move-up"),
            Some(["KeyI".to_string(), "ArrowUp".to_string()].as_slice())
        );
        // The view says so.
        let view = controls.keys_view(&strings);
        assert_eq!(view.rows.len(), BindAction::ALL.len());
        assert_eq!(view.rows[0].keys, "I, up");
    }

    #[test]
    fn a_taken_key_opens_the_conflict_prompt_and_the_answer_swaps_or_keeps() {
        let (mut session, mut store, mut controls) = open();
        let strings = Strings::english();
        let wait = BindAction::Wait.row();
        // Wait asks for Thermal's key.
        let done = controls.capture(
            wait,
            &KeyInput::new("KeyT", "t"),
            &mut session,
            &mut store,
            &strings,
        );
        let view = done.conflict.expect("the prompt opens");
        assert_eq!(view.key, "T");
        assert_eq!(view.action, BindAction::Thermal.name_key());
        assert!(done.capture_ended && !done.keys);
        assert!(controls.conflict_pending());
        assert!(
            controls.keymap().is_default(BindAction::Wait),
            "nothing changed yet"
        );
        // Keep: nothing changes, and the answer is used up.
        let done = controls.apply(
            SettingsIntent::Conflict { swap: false },
            &mut session,
            &mut store,
        );
        assert_eq!(done, Applied::default());
        assert!(!controls.conflict_pending());
        assert!(session.settings().bindings().is_empty());
        // Swap: ask again, and answer yes.
        controls.capture(
            wait,
            &KeyInput::new("KeyT", "t"),
            &mut session,
            &mut store,
            &strings,
        );
        let done = controls.apply(
            SettingsIntent::Conflict { swap: true },
            &mut session,
            &mut store,
        );
        assert!(done.keys);
        assert_eq!(controls.keymap().codes(BindAction::Wait), ["KeyT"]);
        assert_eq!(controls.keymap().codes(BindAction::Thermal), ["Space"]);
        assert_eq!(
            session.settings().binding("thermal"),
            Some(["Space".to_string()].as_slice())
        );
        // An answer with no question does nothing.
        let done = controls.apply(
            SettingsIntent::Conflict { swap: true },
            &mut session,
            &mut store,
        );
        assert_eq!(done, Applied::default());
    }

    #[test]
    fn reset_puts_every_key_back_and_clears_the_document() {
        let (mut session, mut store, mut controls) = open();
        let strings = Strings::english();
        let up = BindAction::MoveUp.row();
        controls.capture(
            up,
            &KeyInput::new("KeyI", "i"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(!session.settings().bindings().is_empty());
        let done = controls.apply(SettingsIntent::ResetKeys, &mut session, &mut store);
        assert!(done.keys);
        assert_eq!(
            controls.keymap().codes(BindAction::MoveUp),
            ["KeyW", "ArrowUp"]
        );
        assert!(session.settings().bindings().is_empty());
    }

    #[test]
    fn a_newer_file_refuses_every_change_and_changes_nothing_in_memory() {
        let mut store = MemStore::default();
        // A settings file in a newer format: the session reads defaults and writes nothing.
        let newer = Settings::default()
            .to_text(rimedelve_save::settings::meta_for("future", 4))
            .expect("writes")
            .replacen("rimedelve-save 1", "rimedelve-save 2", 1);
        store.kv_mut().entries.insert(
            rimedelve_save::store::Key::Settings.web_name(),
            newer.clone(),
        );
        let mut session = SettingsSession::open(&store, "test");
        assert!(session.read_only().is_some());
        let mut controls = Controls::new(session.settings());
        let strings = Strings::english();
        controls.set_text_size_max(3);
        let done = controls.apply(SettingsIntent::TextSize(Step::Up), &mut session, &mut store);
        assert!(done.error.is_some());
        assert_eq!(controls.text_size(), None);
        let up = BindAction::MoveUp.row();
        let done = controls.capture(
            up,
            &KeyInput::new("KeyI", "i"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(done.error.is_some());
        assert!(controls.keymap().is_default(BindAction::MoveUp));
        // The newer bytes are where they were.
        assert_eq!(store.read("settings").expect("reads"), Some(newer));
    }

    /// A store whose settings document has this write counter, so the next write has none to use.
    fn store_at_counter(counter: u64) -> MemStore {
        let mut store = MemStore::default();
        let text = Settings::default()
            .to_text(rimedelve_save::settings::meta_for("test", counter))
            .expect("writes");
        store
            .kv_mut()
            .entries
            .insert(rimedelve_save::store::Key::Settings.web_name(), text);
        store
    }

    #[test]
    fn a_change_the_session_cannot_start_leaves_the_controls_as_the_session_has_them() {
        // With the write counter at its limit the setter runs and the write cannot start, so the
        // session holds the change in memory even though it cannot write it.
        let mut store = store_at_counter(u64::MAX);
        let mut session = SettingsSession::open(&store, "test");
        let mut controls = Controls::new(session.settings());
        controls.set_text_size_max(3);
        let done = controls.apply(SettingsIntent::TextSize(Step::Up), &mut session, &mut store);
        assert!(done.error.is_some() && done.text_size);
        let expect = match session.settings().ui_scale() {
            UiScale::Auto => None,
            UiScale::Fixed(n) => Some(n),
        };
        assert_eq!(controls.text_size(), expect);
        // And a key that could not be written is the session's key.
        let strings = Strings::english();
        let done = controls.capture(
            BindAction::MoveUp.row(),
            &KeyInput::new("KeyI", "i"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(done.error.is_some() && done.keys && done.capture_ended);
        assert_eq!(
            controls.keymap().codes(BindAction::MoveUp),
            KeyMap::from_settings(session.settings()).codes(BindAction::MoveUp)
        );
    }

    #[test]
    fn a_load_that_cleaned_the_document_writes_every_action_with_the_next_change() {
        // A bad line, then one rebind, then a reload keeps the rebind and drops the bad line (the
        // clean-up is written back, not left to be redone every start).
        let mut store = MemStore::default();
        let mut stored = Settings::default();
        stored
            .set_binding("wait", &["BogusKey"])
            .expect("a line a build can write");
        stored
            .set_binding("thermal", &["SuperLeft", "KeyG"])
            .expect("a line");
        stored
            .set_binding("some-future-action", &["KeyZ"])
            .expect("a line");
        let text = stored
            .to_text(rimedelve_save::settings::meta_for("test", 1))
            .expect("writes");
        store
            .kv_mut()
            .entries
            .insert(rimedelve_save::store::Key::Settings.web_name(), text);
        let mut session = SettingsSession::open(&store, "test");
        let mut controls = Controls::new(session.settings());
        assert!(controls.keymap().needs_full_write());
        assert_eq!(controls.keymap().codes(BindAction::Wait), ["Space"]);
        // One rebind of an unrelated action...
        let strings = Strings::english();
        let done = controls.capture(
            BindAction::MoveDown.row(),
            &KeyInput::new("KeyJ", "j"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(done.keys && done.error.is_none());
        assert!(session.poll(&mut store).is_some_and(|r| r.is_ok()));
        assert!(!controls.keymap().needs_full_write(), "written whole once");
        // ...rewrote the cleaned actions too: the bad lines are gone, the future action stays.
        let reopened = SettingsSession::open(&store, "test");
        assert_eq!(reopened.settings().binding("wait"), None);
        assert_eq!(
            reopened.settings().binding("thermal"),
            Some(["KeyG".to_string()].as_slice())
        );
        assert_eq!(
            reopened.settings().binding("some-future-action"),
            Some(["KeyZ".to_string()].as_slice())
        );
        let again = KeyMap::from_settings(reopened.settings());
        assert!(!again.needs_full_write(), "nothing is left to clean");
        assert_eq!(again.codes(BindAction::MoveDown), ["KeyJ", "ArrowDown"]);
        assert_eq!(again.codes(BindAction::Wait), ["Space"]);
        assert_eq!(again.codes(BindAction::Thermal), ["KeyG"]);
    }

    #[test]
    fn a_press_with_no_physical_code_is_not_bound_and_the_wait_goes_on() {
        let (mut session, mut store, mut controls) = open();
        let strings = Strings::english();
        let done = controls.capture(
            BindAction::MoveUp.row(),
            &KeyInput::from_name("j"),
            &mut session,
            &mut store,
            &strings,
        );
        assert!(!done.capture_ended && !done.keys && done.error.is_none());
        assert!(controls.keymap().is_default(BindAction::MoveUp));
        // A modifier of either platform's name is not bound either.
        for code in [
            "SuperLeft",
            "MetaLeft",
            "Meta",
            "Hyper",
            "FnLock",
            "Unidentified",
        ] {
            let done = controls.capture(
                BindAction::MoveUp.row(),
                &KeyInput::new(code, ""),
                &mut session,
                &mut store,
                &strings,
            );
            assert!(!done.capture_ended && !done.keys, "{code}");
        }
    }

    #[test]
    fn the_prompt_offers_a_swap_only_when_it_can_work() {
        let (mut session, mut store, mut controls) = open();
        let strings = Strings::english();
        // Wait asks for Thermal's key: Thermal can take Space instead.
        let done = controls.capture(
            BindAction::Wait.row(),
            &KeyInput::new("KeyT", "t"),
            &mut session,
            &mut store,
            &strings,
        );
        assert_eq!(done.conflict.map(|c| c.can_swap), Some(true));
        // The menu asks for Thermal's key: it has no key to give back, Thermal would be bare.
        let done = controls.capture(
            BindAction::OpenMenu.row(),
            &KeyInput::new("KeyT", "t"),
            &mut session,
            &mut store,
            &strings,
        );
        let view = done.conflict.expect("a conflict");
        assert!(!view.can_swap, "the swap would be refused");
        assert_eq!(view.action, BindAction::Thermal.name_key());
        // Answering swap anyway (it cannot be offered, but a hand-made intent might come) changes
        // nothing and says why.
        let done = controls.apply(
            SettingsIntent::Conflict { swap: true },
            &mut session,
            &mut store,
        );
        assert!(done.error.is_some() && !done.keys);
        assert!(controls.keymap().is_default(BindAction::Thermal));
    }
}
