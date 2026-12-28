//! The settings document: one block in the container of [`crate::envelope`].
//!
//! The block `settings` (version 1) has two sections, each with its own version. Inside the
//! block every line stands two spaces further in than here:
//!
//! ```text
//! section keys v1
//!   bind move-up KeyW,ArrowUp        # an action and its physical key codes
//!   bind climb -                     # an action with no key codes
//! section ui v1
//!   scale auto                       # or a whole number, 1 to 255
//!   locale en
//! ```
//!
//! The `#` notes only explain the lines here: the format has no comments. The keywords are written
//! in small letters. A line the reader cannot take (another keyword, a value out of range, the same
//! setting twice) makes its whole section fall back to defaults.
//!
//! Actions and key codes are plain words, with no `,` or `=` in them, and this crate checks
//! them against no list: unknown ones load and are kept on the next save. The client's key map
//! gives an action with no key codes its default keys back. A missing section means defaults. A
//! section from a newer version is ignored (defaults) and written back unchanged until the player
//! changes that area in this build. Nothing is ever written until something changes.

use crate::codec::{Line, is_token, parse_u16};
use crate::envelope::{Block, Document, Kind, Meta, Raw, Section, peek_revision, read, write};
use crate::errors::SaveError;
use crate::store::{Store, StoreError, WriteId};
use std::collections::BTreeMap;

/// The block's name.
pub const BLOCK: &str = "settings";
/// The block's version.
pub const BLOCK_VERSION: u16 = 1;
/// The newest version of each section this build reads.
pub const SECTION_VERSION: u16 = 1;
/// The default locale, English.
pub const DEFAULT_LOCALE: &str = "en";

const KNOWN: [&str; 2] = ["keys", "ui"];

/// The UI scale: the largest that fits, or a fixed whole number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiScale {
    Auto,
    Fixed(u8),
}

/// What the player set. Change it through the setters: they drop a kept newer section of
/// the same area, because a deliberate change in this build replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    keys: BTreeMap<String, Vec<String>>,
    scale: UiScale,
    locale: String,
    /// Sections this build keeps untouched and writes back: unknown names, and known names
    /// at a newer version.
    kept: BTreeMap<String, Section>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            keys: BTreeMap::new(),
            scale: UiScale::Auto,
            locale: DEFAULT_LOCALE.to_string(),
            kept: BTreeMap::new(),
        }
    }
}

fn valid_word(s: &str) -> bool {
    is_token(s) && !s.contains(',') && !s.contains('=')
}

impl Settings {
    /// The key codes bound to each action, sorted by action. An action missing here has its
    /// default binding, which the client's key map holds.
    pub fn bindings(&self) -> &BTreeMap<String, Vec<String>> {
        &self.keys
    }

    /// The key codes the document gives `action`: `None` when it does not name the action, an empty
    /// list for a `-`.
    pub fn binding(&self, action: &str) -> Option<&[String]> {
        self.keys.get(action).map(Vec::as_slice)
    }

    /// Binds `action` to `codes` (each a DOM `KeyboardEvent.code` such as `KeyW`); no codes are
    /// written as `-`.
    pub fn set_binding(&mut self, action: &str, codes: &[&str]) -> Result<(), SaveError> {
        if !valid_word(action) {
            return Err(SaveError::BadToken(action.to_string()));
        }
        if let Some(bad) = codes.iter().find(|c| !valid_word(c)) {
            return Err(SaveError::BadToken((*bad).to_string()));
        }
        self.keys.insert(
            action.to_string(),
            codes.iter().map(|c| (*c).to_string()).collect(),
        );
        self.kept.remove("keys");
        Ok(())
    }

    /// Forgets the binding of `action`, so it has its default again.
    pub fn clear_binding(&mut self, action: &str) {
        self.keys.remove(action);
        self.kept.remove("keys");
    }

    pub fn ui_scale(&self) -> UiScale {
        self.scale
    }

    /// Sets the UI scale. A fixed scale starts at 1: 0 is refused here and by the reader.
    pub fn set_ui_scale(&mut self, scale: UiScale) -> Result<(), SaveError> {
        if scale == UiScale::Fixed(0) {
            return Err(SaveError::BadValue {
                section: "ui".to_string(),
                reason: "a fixed scale starts at 1".to_string(),
            });
        }
        self.scale = scale;
        self.kept.remove("ui");
        Ok(())
    }

    pub fn locale(&self) -> &str {
        &self.locale
    }

    pub fn set_locale(&mut self, locale: &str) -> Result<(), SaveError> {
        if !valid_word(locale) {
            return Err(SaveError::BadToken(locale.to_string()));
        }
        self.locale = locale.to_string();
        self.kept.remove("ui");
        Ok(())
    }

    /// The sections this build keeps and writes back as read.
    pub fn kept_sections(&self) -> impl Iterator<Item = &Section> {
        self.kept.values()
    }

    /// The document for these settings, with `meta` on its `meta` line.
    pub fn to_document(&self, meta: Meta) -> Result<Document, SaveError> {
        let mut sections: Vec<Section> = Vec::new();
        if !self.kept.contains_key("keys") {
            let mut lines = Vec::new();
            for (action, codes) in &self.keys {
                let list = if codes.is_empty() {
                    "-".to_string()
                } else {
                    codes.join(",")
                };
                lines.push(Line::build("bind").word(action).word(&list).finish()?);
            }
            sections.push(Section::new("keys", SECTION_VERSION, lines));
        }
        if !self.kept.contains_key("ui") {
            let scale = match self.scale {
                UiScale::Auto => "auto".to_string(),
                UiScale::Fixed(n) => n.to_string(),
            };
            let lines = vec![
                Line::build("scale").word(&scale).finish()?,
                Line::build("locale").word(&self.locale).finish()?,
            ];
            sections.push(Section::new("ui", SECTION_VERSION, lines));
        }
        for kept in self.kept.values() {
            sections.push(Section::new(&kept.name, kept.version, kept.lines.clone()));
        }
        Ok(Document {
            kind: Kind::Settings,
            meta,
            blocks: vec![Block::new(BLOCK, BLOCK_VERSION, Vec::new(), sections)],
        })
    }

    /// The canonical text of these settings.
    pub fn to_text(&self, meta: Meta) -> Result<String, SaveError> {
        write(&self.to_document(meta)?)
    }
}

/// Something a load did that the UI may want to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsNote {
    /// The file or document is from a newer build: defaults are used for what it holds.
    NewerFile(SaveError),
    /// The current document was damaged and the previous generation was used.
    FellBackToBackup(SaveError),
    /// Neither generation could be read: defaults are used.
    Damaged(SaveError),
    /// A section is a newer version than this build reads: defaults for it, and it is kept
    /// on the next save.
    NewerSection { section: String, found: u16 },
    /// A section did not decode: defaults for it.
    BadSection { section: String, reason: String },
    /// A section this build does not know: kept.
    UnknownSection { section: String },
    /// The store could not be read at all (storage denied): defaults, and writes will
    /// probably fail the same way.
    StoreUnavailable(StoreError),
}

/// Settings and what the load said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub notes: Vec<SettingsNote>,
}

fn bad_value(section: &str, reason: impl Into<String>) -> SaveError {
    SaveError::BadValue {
        section: section.to_string(),
        reason: reason.into(),
    }
}

fn parse_keys(section: &Section) -> Result<BTreeMap<String, Vec<String>>, SaveError> {
    let mut keys = BTreeMap::new();
    for line in &section.lines {
        let words: Vec<&str> = line.as_str().split(' ').collect();
        let [verb, action, codes] = words.as_slice() else {
            return Err(bad_value("keys", format!("bad line {:?}", line.as_str())));
        };
        if *verb != "bind" || !valid_word(action) {
            return Err(bad_value("keys", format!("bad line {:?}", line.as_str())));
        }
        let codes: Vec<String> = if *codes == "-" {
            Vec::new()
        } else {
            codes.split(',').map(str::to_string).collect()
        };
        if codes.iter().any(|c| !valid_word(c)) {
            return Err(bad_value(
                "keys",
                format!("bad key code in {:?}", line.as_str()),
            ));
        }
        if keys.insert((*action).to_string(), codes).is_some() {
            return Err(bad_value("keys", format!("{action} is bound twice")));
        }
    }
    Ok(keys)
}

fn parse_ui(section: &Section) -> Result<(UiScale, String), SaveError> {
    let mut scale = None;
    let mut locale = None;
    for line in &section.lines {
        let words: Vec<&str> = line.as_str().split(' ').collect();
        match words.as_slice() {
            ["scale", "auto"] if scale.is_none() => scale = Some(UiScale::Auto),
            ["scale", n] if scale.is_none() => {
                let n = parse_u16(n)
                    .and_then(|n| u8::try_from(n).ok())
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| bad_value("ui", format!("bad scale in {:?}", line.as_str())))?;
                scale = Some(UiScale::Fixed(n));
            }
            ["locale", l] if locale.is_none() && valid_word(l) => locale = Some((*l).to_string()),
            _ => return Err(bad_value("ui", format!("bad line {:?}", line.as_str()))),
        }
    }
    Ok((
        scale.unwrap_or(UiScale::Auto),
        locale.unwrap_or_else(|| DEFAULT_LOCALE.to_string()),
    ))
}

/// Decodes settings from a read document. It is an error when the document is of another kind, has
/// a damaged block or has no settings block; a bad or newer section costs only that section.
pub fn from_raw(raw: &Raw) -> Result<LoadedSettings, SaveError> {
    if raw.document.kind != Kind::Settings {
        return Err(bad_value("settings", "this is not a settings document"));
    }
    if let Some(damage) = raw.damaged.first() {
        return Err(damage.error.clone());
    }
    let mut settings = Settings::default();
    let mut notes = Vec::new();
    // A settings document with no settings block is one cut short after its header (or
    // not settings at all): damaged, so a session falls back to the backup. A block with
    // no sections is fine: that is "all defaults".
    let Some(block) = raw.block(BLOCK) else {
        return Err(bad_value(BLOCK, "the document has no settings block"));
    };
    if block.version > BLOCK_VERSION {
        notes.push(SettingsNote::NewerFile(SaveError::NewerBlock {
            name: BLOCK.to_string(),
            found: block.version,
            supported: BLOCK_VERSION,
        }));
        return Ok(LoadedSettings { settings, notes });
    }
    for section in &block.sections {
        let known = KNOWN.contains(&section.name.as_str());
        if !known {
            notes.push(SettingsNote::UnknownSection {
                section: section.name.clone(),
            });
            settings.kept.insert(section.name.clone(), section.clone());
            continue;
        }
        if section.version > SECTION_VERSION {
            notes.push(SettingsNote::NewerSection {
                section: section.name.clone(),
                found: section.version,
            });
            settings.kept.insert(section.name.clone(), section.clone());
            continue;
        }
        let applied = match section.name.as_str() {
            "keys" => parse_keys(section).map(|k| settings.keys = k),
            _ => parse_ui(section).map(|(s, l)| {
                settings.scale = s;
                settings.locale = l;
            }),
        };
        if let Err(error) = applied {
            notes.push(SettingsNote::BadSection {
                section: section.name.clone(),
                reason: error.to_string(),
            });
        }
    }
    Ok(LoadedSettings { settings, notes })
}

/// Decodes settings from text.
pub fn from_text(text: &str) -> Result<LoadedSettings, SaveError> {
    from_raw(&read(text)?)
}

/// What a session knows after it opened the store.
#[derive(Debug)]
pub struct SettingsSession {
    settings: Settings,
    notes: Vec<SettingsNote>,
    game: String,
    /// The revision the store holds (what the next write must expect).
    revision: Option<u64>,
    /// The highest `write-counter` read or written so far: the next write's is one more.
    counter: u64,
    pending: Option<(WriteId, u64)>,
    dirty: bool,
    /// Set when the file is from a newer build (a newer container or settings block): the
    /// session reads defaults and writes nothing, so the newer bytes are never replaced.
    read_only: Option<SaveError>,
}

impl SettingsSession {
    /// Reads the settings from `store`: the current document, else the backup, else
    /// defaults. Writes nothing.
    pub fn open(store: &dyn Store, game: &str) -> SettingsSession {
        let mut session = SettingsSession {
            settings: Settings::default(),
            notes: Vec::new(),
            game: game.to_string(),
            revision: None,
            counter: 0,
            pending: None,
            dirty: false,
            read_only: None,
        };
        session.reload(store);
        session
    }

    /// Why this session cannot write (the file is from a newer build), if it cannot.
    pub fn read_only(&self) -> Option<&SaveError> {
        self.read_only.as_ref()
    }

    /// Reads the store again, dropping unsaved changes and any pending write's bookkeeping.
    /// Used after a stale write: someone else changed the settings.
    pub fn reload(&mut self, store: &dyn Store) {
        self.settings = Settings::default();
        self.notes.clear();
        self.revision = None;
        self.counter = 0;
        self.pending = None;
        self.dirty = false;
        self.read_only = None;
        let current = match store.read("settings") {
            Ok(current) => current,
            Err(error) => {
                self.notes.push(SettingsNote::StoreUnavailable(error));
                return;
            }
        };
        let Some(text) = current else {
            return;
        };
        self.revision = peek_revision(&text);
        self.counter = self.revision.unwrap_or(0);
        match from_text(&text) {
            Ok(loaded) => {
                self.read_only = loaded.notes.iter().find_map(|n| match n {
                    SettingsNote::NewerFile(error) => Some(error.clone()),
                    _ => None,
                });
                self.settings = loaded.settings;
                self.notes = loaded.notes;
            }
            // A newer build's file is not damaged and the backup is older than it: defaults,
            // and no write, so the newer bytes stay where they are.
            Err(first @ SaveError::NewerContainer { .. }) => {
                self.read_only = Some(first.clone());
                self.notes.push(SettingsNote::NewerFile(first));
            }
            Err(first) => {
                let backup = store.read_backup("settings").ok().flatten();
                if let Some(backup) = backup {
                    // The backup's counter counts only once the backup itself validates.
                    if let Ok(loaded) = from_text(&backup) {
                        self.counter = self.counter.max(peek_revision(&backup).unwrap_or(0));
                        self.settings = loaded.settings;
                        self.notes = loaded.notes;
                        self.notes.push(SettingsNote::FellBackToBackup(first));
                        return;
                    }
                }
                self.notes.push(SettingsNote::Damaged(first));
            }
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn notes(&self) -> &[SettingsNote] {
        &self.notes
    }

    /// The revision the store held at the last open or completed write.
    pub fn revision(&self) -> Option<u64> {
        self.revision
    }

    /// Whether a write is in flight.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether a change is waiting for a write (one is in flight, or the last failed).
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Applies `change` and starts a write; if one is already in flight the new state is
    /// written when it completes (one write for all of them, however far a slider is dragged).
    /// The in-memory settings change whether or not the write succeeds. A setter that
    /// refuses (`Err`) changes nothing, marks nothing dirty and writes nothing; a read-only
    /// session (a newer file) refuses every change.
    pub fn change(
        &mut self,
        store: &mut dyn Store,
        change: impl FnOnce(&mut Settings) -> Result<(), SaveError>,
    ) -> Result<(), SaveError> {
        if let Some(error) = &self.read_only {
            return Err(error.clone());
        }
        change(&mut self.settings)?;
        self.dirty = true;
        self.start(store)
    }

    fn start(&mut self, store: &mut dyn Store) -> Result<(), SaveError> {
        if let Some(error) = &self.read_only {
            return Err(error.clone());
        }
        if self.pending.is_some() || !self.dirty {
            return Ok(());
        }
        let counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| SaveError::BadValue {
                section: "meta".to_string(),
                reason: "the write counter is at its limit".to_string(),
            })?;
        let meta = Meta {
            game: self.game.clone(),
            write_counter: counter,
            ..Meta::default()
        };
        let text = self.settings.to_text(meta)?;
        let id = store.begin_write("settings", &text, self.revision);
        self.dirty = false;
        self.pending = Some((id, counter));
        Ok(())
    }

    /// Polls the write in flight. `Some(Ok(()))` once it is stored (and, if changes came in
    /// meanwhile, the next write has started), `Some(Err(..))` once if it failed (the
    /// change stays dirty; [`SettingsSession::retry`] tries again, [`SettingsSession::reload`]
    /// after a `Stale`), `None` while it is queued or nothing is in flight.
    pub fn poll(&mut self, store: &mut dyn Store) -> Option<Result<(), StoreError>> {
        let (id, counter) = self.pending?;
        let result = store.poll_write(id)?;
        self.pending = None;
        match result {
            Ok(_) => {
                self.revision = Some(counter);
                self.counter = counter;
                // A change that came in during the write goes out now.
                if self.dirty {
                    let _ = self.start(store);
                }
                Some(Ok(()))
            }
            Err(error) => {
                self.dirty = true;
                Some(Err(error))
            }
        }
    }

    /// Starts the write of a failed or waiting change again.
    pub fn retry(&mut self, store: &mut dyn Store) -> Result<(), SaveError> {
        self.start(store)
    }
}

/// The default `Meta` of a settings write by `game`.
pub fn meta_for(game: &str, write_counter: u64) -> Meta {
    Meta {
        game: game.to_string(),
        write_counter,
        ..Meta::default()
    }
}
