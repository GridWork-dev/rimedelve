//! The [`Store`] trait every backend implements, the two-generation slot value the browser
//! and the in-memory store share, and [`MemStore`] with fault injection for tests.
//!
//! **Keys.** A store holds three kinds of logical key: `slot-1` to `slot-3` (a campaign),
//! `slot-N:dropped` (the latest dropped journal of slot N, one generation) and `settings`.
//! A backend maps them to files (`saves/slot-N.rdsave`, `saves/slot-N.rdsave.dropped`,
//! `settings.rdcfg`) or to `localStorage` keys (`rimedelve:save:slot-N`,
//! `rimedelve:save:slot-N:dropped`, `rimedelve:settings`).
//!
//! **Revisions.** A document's revision is the `write-counter` on its `meta` line, read by
//! [`crate::peek_revision`]. The caller bumps it when it writes; the store only compares. A
//! write names the revision its caller read (`expect_revision`), and it is rejected as
//! [`StoreError::Stale`] when the stored one differs, so two writers that both read
//! revision N cannot both win. `None` means "I expect no readable document here". Every
//! backend runs the same comparison inside whatever exclusion it has (a lock file, a Web
//! Lock, a single thread).
//!
//! The replacement's own revision must be present and strictly greater than the stored one
//! ([`StoreError::NotNewer`]), checked in the same step, so a revision never goes back.
//!
//! **Generations.** A write keeps the previous document as the backup, unless the one it
//! replaces is unusable ([`classify`]: a damaged block, the wrong kind, a missing required
//! block, a header cut short): that would push a good backup out with a bad file. A file
//! from a newer build is never discarded: it becomes the backup, and a newer backup is
//! never pushed out by an ordinary one.

use crate::envelope::{
    CAMPAIGN_BLOCK_MAX, JOURNAL_BLOCK_MAX, Kind, SETTINGS_BLOCK_MAX, peek_revision, read,
};
use crate::errors::SaveError;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

/// Campaign slots, on every platform.
pub const SLOT_COUNT: u8 = 3;

/// Room for the header, `digests` and block framing around the block limits.
const FRAMING_SLACK: usize = 4 * 1024;

/// Why a store call failed. Every failure leaves the stored document as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The stored revision is not the one the caller read: another writer got there first.
    Stale {
        expected: Option<u64>,
        found: Option<u64>,
    },
    /// The device or browser has no room.
    Quota,
    /// Storage is not available to this page or process (private mode, a throwing getter,
    /// permissions).
    Denied,
    /// The text is over the size limit of its key; nothing was written.
    TooLarge { bytes: usize, limit: usize },
    /// The replacement's revision is not greater than the stored one.
    NotNewer { new: u64, current: u64 },
    /// A key that is not `slot-1` to `slot-3`, `slot-N:dropped` or `settings`.
    BadKey(String),
    /// Text the store cannot hold (it contains the generation marker line).
    BadText(&'static str),
    /// Another process owns the slot (native lock file).
    Locked,
    /// Any other device failure, with the system's words.
    Io(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Stale { expected, found } => write!(
                f,
                "another writer changed this save (expected revision {expected:?}, found {found:?})"
            ),
            StoreError::Quota => write!(f, "storage is full"),
            StoreError::Denied => write!(f, "storage is not available"),
            StoreError::TooLarge { bytes, limit } => {
                write!(f, "the save is {bytes} bytes, over the limit of {limit}")
            }
            StoreError::NotNewer { new, current } => write!(
                f,
                "the new revision {new} does not follow the stored revision {current}"
            ),
            StoreError::BadKey(key) => write!(f, "no such store key {key:?}"),
            StoreError::BadText(why) => write!(f, "the text cannot be stored: {why}"),
            StoreError::Locked => write!(f, "another process owns this slot"),
            StoreError::Io(why) => write!(f, "storage failed: {why}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// The id of a started write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WriteId(pub u64);

/// A guarantee a backend cannot give, said out loud so the UI can say it too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreWarning {
    /// `navigator.locks` is missing, so two tabs are only detected after the fact.
    NoWebLocks,
    /// Another document wrote this key since this one last did (best-effort detection).
    SecondWriterSeen { key: String },
    /// The platform has no directory sync: the rename replaces with the file synced first.
    NoDirectorySync,
    /// A directory sync failed after the rename it follows had already committed: the
    /// write is made, the directory entry may lag.
    DirectorySyncFailed(String),
    /// The browser has no usable IndexedDB, so the revision register is missing and a tab
    /// can read a stale `localStorage` right after another tab's write (best-effort).
    NoRevisionRegister,
}

/// A place saves live. `begin_write` returns at once; the result arrives through
/// `poll_write`, immediately on a native store and later in the browser, where the write
/// waits behind a Web Lock. "Saved" means the completion came back `Ok`.
pub trait Store {
    /// The current generation of `key`, or `None` when nothing is stored.
    fn read(&self, key: &str) -> Result<Option<String>, StoreError>;

    /// The previous generation of `key`, if there is one.
    fn read_backup(&self, key: &str) -> Result<Option<String>, StoreError>;

    /// Starts a write and returns at once. `expect_revision` is the `write-counter` the
    /// caller read (`None`: it read no document); a stale one is rejected.
    fn begin_write(&mut self, key: &str, text: &str, expect_revision: Option<u64>) -> WriteId;

    /// The completion of a write: `None` while it is queued (or the id is unknown), then
    /// `Some(Ok(revision))` once, or `Some(Err(..))` once.
    fn poll_write(&mut self, id: WriteId) -> Option<Result<u64, StoreError>>;

    /// Starts the removal of `key` with its backup (the backup first, so a crash leaves the
    /// document, never a backup with no document). It takes the same lock and the same
    /// revision check as a write: `expect_revision` is what the caller read, and a stale
    /// one is rejected. The completion is `Ok(revision removed, or 0)`, delivered by
    /// `poll_write` like a write's.
    fn begin_remove(&mut self, key: &str, expect_revision: Option<u64>) -> WriteId;

    /// The logical keys that hold something, sorted.
    fn keys(&self) -> Result<Vec<String>, StoreError>;

    /// Guarantees this store cannot give right now.
    fn warnings(&self) -> Vec<StoreWarning> {
        Vec::new()
    }

    /// Tells the store that the loader refused the current generation of `key`, which is at
    /// `revision` (the `write-counter` of its header, `None` when that does not read): the
    /// next write must not rotate it over the backup, whatever the envelope checks say about
    /// it (a campaign hash that does not match, a softlock: the file verifies and is not a
    /// save). The generation is archived where an unusable file goes (native: `.corrupt`; the
    /// browser keeps no copy) and the backup stays. In memory only, never a write; a write by
    /// someone else in between changes the revision and the mark no longer applies. A store
    /// that keeps no backup has nothing to do.
    fn mark_refused(&mut self, key: &str, revision: Option<u64>) {
        let _ = (key, revision);
    }
}

/// Starts a write and takes its completion at once: for a store that completes inside
/// `begin_write` (native, [`MemStore`] unless deferred). A write still queued is an error
/// here; a caller of an async store polls instead.
pub fn write_completed(
    store: &mut dyn Store,
    key: &str,
    text: &str,
    expect_revision: Option<u64>,
) -> Result<u64, StoreError> {
    let id = store.begin_write(key, text, expect_revision);
    store
        .poll_write(id)
        .unwrap_or_else(|| Err(StoreError::Io("the write is still queued".to_string())))
}

/// Removes `key` and takes the completion at once (a store that completes inside
/// `begin_remove`): reads the stored revision first so the check passes unless another
/// writer gets in between.
pub fn remove_completed(store: &mut dyn Store, key: &str) -> Result<(), StoreError> {
    let revision = store.read(key)?.as_deref().and_then(peek_revision);
    let id = store.begin_remove(key, revision);
    store
        .poll_write(id)
        .unwrap_or_else(|| Err(StoreError::Io("the removal is still queued".to_string())))
        .map(|_| ())
}

/// A parsed logical key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A campaign slot, 1 to [`SLOT_COUNT`].
    Slot(u8),
    /// The latest dropped journal of a slot.
    Dropped(u8),
    /// The settings document.
    Settings,
}

impl Key {
    /// Parses `slot-N`, `slot-N:dropped` or `settings`.
    pub fn parse(key: &str) -> Result<Key, StoreError> {
        let bad = || StoreError::BadKey(key.to_string());
        if key == "settings" {
            return Ok(Key::Settings);
        }
        let rest = key.strip_prefix("slot-").ok_or_else(bad)?;
        let (digits, dropped) = match rest.strip_suffix(":dropped") {
            Some(d) => (d, true),
            None => (rest, false),
        };
        let n: u8 = digits.parse().map_err(|_| bad())?;
        if n.to_string() != digits || n == 0 || n > SLOT_COUNT {
            return Err(bad());
        }
        Ok(if dropped {
            Key::Dropped(n)
        } else {
            Key::Slot(n)
        })
    }

    /// The logical name.
    pub fn name(self) -> String {
        match self {
            Key::Slot(n) => format!("slot-{n}"),
            Key::Dropped(n) => format!("slot-{n}:dropped"),
            Key::Settings => "settings".to_string(),
        }
    }

    /// The `localStorage` key.
    pub fn web_name(self) -> String {
        match self {
            Key::Slot(n) => format!("rimedelve:save:slot-{n}"),
            Key::Dropped(n) => format!("rimedelve:save:slot-{n}:dropped"),
            Key::Settings => "rimedelve:settings".to_string(),
        }
    }

    /// The key a `localStorage` name stands for, if it is one of ours.
    pub fn from_web_name(name: &str) -> Option<Key> {
        let logical = match name {
            "rimedelve:settings" => "settings".to_string(),
            _ => name.strip_prefix("rimedelve:save:")?.to_string(),
        };
        Key::parse(&logical).ok()
    }

    /// Whether a write keeps the replaced document as a backup. A dropped journal is one
    /// generation: only the latest is kept.
    pub fn keeps_previous(self) -> bool {
        !matches!(self, Key::Dropped(_))
    }

    /// The most bytes one generation of this key may hold.
    pub fn max_generation_bytes(self) -> usize {
        FRAMING_SLACK
            + match self {
                Key::Slot(_) => CAMPAIGN_BLOCK_MAX + JOURNAL_BLOCK_MAX,
                Key::Dropped(_) => JOURNAL_BLOCK_MAX,
                Key::Settings => SETTINGS_BLOCK_MAX,
            }
    }
}

/// The line that separates the two generations in one stored value. A canonical document
/// has no such line (its lines are keywords or indented), and a store refuses text that
/// does.
pub const GENERATION_MARKER: &str = "~~previous-generation~~";

/// What every backend checks before it writes anything: the text is within the key's size
/// limit, ends with a line break and holds no generation marker line.
pub fn check_text(key: Key, text: &str) -> Result<(), StoreError> {
    let limit = key.max_generation_bytes();
    if text.len() > limit {
        return Err(StoreError::TooLarge {
            bytes: text.len(),
            limit,
        });
    }
    if !text.ends_with('\n') {
        return Err(StoreError::BadText("it does not end with a line break"));
    }
    if text.lines().any(|l| l == GENERATION_MARKER) {
        return Err(StoreError::BadText(
            "it contains the generation marker line",
        ));
    }
    Ok(())
}

/// What a stored document is worth when a write decides what becomes the backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Reads with no damaged block, is the kind this key holds and has the block it needs.
    Usable,
    /// From a newer build (a newer container version): never discarded, never read partly.
    Newer,
    /// Anything else: a header cut short, a damaged block, the wrong kind, a missing
    /// required block. It must not push a usable generation out.
    Unusable,
}

/// The kind and the required block of a key's document.
fn expectation(key: Key) -> (Kind, &'static str) {
    match key {
        Key::Slot(_) => (Kind::Campaign, "campaign"),
        Key::Dropped(_) => (Kind::Campaign, "journal"),
        Key::Settings => (Kind::Settings, "settings"),
    }
}

/// Classifies stored `text` for `key`. A journal-only damage still makes a slot unusable
/// here: partial recovery is the loader's job (rule 3); the store only decides what may be
/// pushed out.
pub fn classify(key: Key, text: &str) -> Class {
    match read(text) {
        Err(SaveError::NewerContainer { .. }) => Class::Newer,
        Err(_) => Class::Unusable,
        Ok(raw) => {
            let (kind, required) = expectation(key);
            if raw.damaged.is_empty() && raw.document.kind == kind && raw.block(required).is_some()
            {
                Class::Usable
            } else {
                Class::Unusable
            }
        }
    }
}

/// The checks every backend makes, inside its exclusion, before it changes anything: the
/// text fits ([`check_text`]), its header reads and carries a revision, the revision the
/// caller read is the stored one (`Stale`), and the new revision is strictly greater
/// (`NotNewer`). Returns the new revision. `current` is the stored text, if any.
pub fn check_replacement(
    key: Key,
    text: &str,
    current: Option<&str>,
    expect_revision: Option<u64>,
) -> Result<u64, StoreError> {
    check_replacement_known(key, text, current, None, expect_revision)
}

/// What a coherent register (the browser store's IndexedDB register) holds for a key.
///
/// A tab's `localStorage` view is updated by the browser asynchronously, so a writer that
/// gets the lock right after another tab's write can still read the revision from before
/// it; the register is the second witness that closes that race.
///
/// A removal must never leave the register claiming a revision for a slot that has no text:
/// that would turn away every later writer for good. So a removal writes a **tombstone**
/// first (`Removed(N)`), then removes the text, and the tombstone is never deleted, only
/// replaced by the next write's `Live`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterEntry {
    /// The latest revision written.
    Live(u64),
    /// The slot was removed while at this revision.
    Removed(u64),
}

/// What a removal found, before it changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovalPlan {
    /// The revision being removed (0 when the slot had none that reads).
    pub revision: u64,
    /// Whether there is anything to remove or to tombstone. Without it the removal is a
    /// no-op that touches neither the text nor the register.
    pub present: bool,
}

/// Reconciles the stored generations with the register: the stored generations to use (a
/// removed slot whose text is still there, because the removal stopped between its two
/// steps, or because a lagging view shows the old text, counts as empty) and the revision
/// the register vouches for (only a `Live` entry vouches for one). A tombstone reads as "no
/// revision" to a writer that expects none and as stale to one that expects the removed
/// revision (the stored revision is then `None`, which is not what that writer read). Text
/// newer than the tombstone is a later write and stands.
pub fn settle(
    stored: Option<Generations>,
    known: Option<RegisterEntry>,
) -> (Option<Generations>, Option<u64>) {
    match known {
        Some(RegisterEntry::Live(n)) => (stored, Some(n)),
        Some(RegisterEntry::Removed(n)) => {
            let newer = stored
                .as_ref()
                .and_then(|g| peek_revision(&g.current))
                .is_some_and(|r| r > n);
            (if newer { stored } else { None }, None)
        }
        None => (stored, None),
    }
}

/// [`check_replacement`] with a second witness of the stored revision: `known` is what a
/// coherent register vouches for (see [`RegisterEntry`], [`settle`]). The stored revision is
/// the greater of the text's and the register's.
pub fn check_replacement_known(
    key: Key,
    text: &str,
    current: Option<&str>,
    known: Option<u64>,
    expect_revision: Option<u64>,
) -> Result<u64, StoreError> {
    check_text(key, text)?;
    let new = peek_revision(text).ok_or(StoreError::BadText("its header does not read"))?;
    let found = match (current.and_then(peek_revision), known) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    if found != expect_revision {
        return Err(StoreError::Stale {
            expected: expect_revision,
            found,
        });
    }
    if let Some(current) = found
        && new <= current
    {
        return Err(StoreError::NotNewer { new, current });
    }
    Ok(new)
}

/// What the document being replaced becomes, given the existing backup: the whole rule of
/// which generation survives a write, shared by the browser and the in-memory store (the
/// native store applies the same rule to files).
pub fn rotation(key: Key, current: &str, previous: Option<&str>) -> Option<String> {
    let keep_previous = previous.map(str::to_string);
    match classify(key, current) {
        Class::Usable => {
            // A newer backup is never pushed out by an ordinary file.
            if previous.is_some_and(|p| classify(key, p) == Class::Newer) {
                keep_previous
            } else {
                Some(current.to_string())
            }
        }
        // A file from a newer build is never discarded.
        Class::Newer => Some(current.to_string()),
        // A bad file does not become the backup: the old backup stays.
        Class::Unusable => keep_previous,
    }
}

/// The two generations held in one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generations {
    pub current: String,
    pub previous: Option<String>,
}

/// Joins a current and a previous generation into one value: `current`, the marker line,
/// `previous`. Without a previous it is the current text alone.
pub fn join_generations(current: &str, previous: Option<&str>) -> String {
    match previous {
        Some(prev) => format!("{current}{GENERATION_MARKER}\n{prev}"),
        None => current.to_string(),
    }
}

/// Splits a stored value at the first marker line.
pub fn split_generations(value: &str) -> Generations {
    let mut offset = 0;
    for piece in value.split_inclusive('\n') {
        if piece == format!("{GENERATION_MARKER}\n") {
            return Generations {
                current: value[..offset].to_string(),
                previous: Some(value[offset + piece.len()..].to_string()),
            };
        }
        offset += piece.len();
    }
    Generations {
        current: value.to_string(),
        previous: None,
    }
}

/// A flat key-value storage: `localStorage` in the page, a map in tests.
pub trait KvStorage {
    fn get(&self, key: &str) -> Result<Option<String>, StoreError>;
    /// Replaces the value whole: either the new value is stored or an error is returned and
    /// the old one is untouched.
    fn set(&mut self, key: &str, value: &str) -> Result<(), StoreError>;
    fn remove(&mut self, key: &str) -> Result<(), StoreError>;
    fn names(&self) -> Result<Vec<String>, StoreError>;
}

/// The slot logic over a [`KvStorage`]: one key per slot holding both generations, replaced
/// by one `set`, no temporary key. The browser store and [`MemStore`] are this plus their
/// own way of completing a write.
#[derive(Debug)]
pub struct SlotValues<K: KvStorage> {
    pub kv: K,
    /// Generations the loader refused: `(key, revision)`, see [`Store::mark_refused`].
    refused: Vec<(Key, Option<u64>)>,
}

impl<K: KvStorage> SlotValues<K> {
    pub fn new(kv: K) -> SlotValues<K> {
        SlotValues {
            kv,
            refused: Vec::new(),
        }
    }

    /// Records that the loader refused the current generation of `key` at `revision`
    /// ([`Store::mark_refused`]). A bad key is ignored.
    pub fn mark_refused(&mut self, key: &str, revision: Option<u64>) {
        if let Ok(key) = Key::parse(key) {
            self.refused.retain(|(k, _)| *k != key);
            self.refused.push((key, revision));
        }
    }

    fn generations(&self, key: Key) -> Result<Option<Generations>, StoreError> {
        Ok(self.kv.get(&key.web_name())?.map(|v| split_generations(&v)))
    }

    pub fn read(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self.generations(Key::parse(key)?)?.map(|g| g.current))
    }

    pub fn read_backup(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self.generations(Key::parse(key)?)?.and_then(|g| g.previous))
    }

    /// The revision check and the write, as one step. The caller provides the exclusion
    /// (a Web Lock, or a single thread) and does the whole call inside it.
    pub fn write(
        &mut self,
        key: &str,
        text: &str,
        expect_revision: Option<u64>,
    ) -> Result<u64, StoreError> {
        self.write_known(key, text, None, expect_revision)
    }

    /// [`SlotValues::write`] with what a coherent register holds for the key (see
    /// [`RegisterEntry`] and [`settle`]).
    pub fn write_known(
        &mut self,
        key: &str,
        text: &str,
        known: Option<RegisterEntry>,
        expect_revision: Option<u64>,
    ) -> Result<u64, StoreError> {
        let key = Key::parse(key)?;
        let (stored, live) = settle(self.generations(key)?, known);
        let new = check_replacement_known(
            key,
            text,
            stored.as_ref().map(|g| g.current.as_str()),
            live,
            expect_revision,
        )?;
        // A generation the loader refused is not rotated over the backup, however it verifies.
        let refused = stored.as_ref().is_some_and(|g| {
            let revision = peek_revision(&g.current);
            self.refused.contains(&(key, revision))
        });
        // A damaged settings document is never lost silently. Before a write replaces one this
        // store could not read, its bytes are copied to a `:corrupt` value (the native store keeps
        // the same bytes as `settings.rdcfg.corrupt`). If the copy cannot be made the write does
        // not happen.
        if key == Key::Settings
            && let Some(g) = &stored
            && classify(key, &g.current) == Class::Unusable
        {
            self.kv
                .set(&format!("{}:corrupt", key.web_name()), &g.current)?;
        }
        let previous = match (&stored, key.keeps_previous()) {
            (Some(g), true) if refused => g.previous.clone(),
            (Some(g), true) => rotation(key, &g.current, g.previous.as_deref()),
            _ => None,
        };
        self.kv.set(
            &key.web_name(),
            &join_generations(text, previous.as_deref()),
        )?;
        self.refused.retain(|(k, _)| *k != key);
        Ok(new)
    }

    /// Removes `key` with its backup, after the same revision check as a write. The caller
    /// provides the exclusion. Returns the revision that was removed (0 if none).
    pub fn remove(&mut self, key: &str, expect_revision: Option<u64>) -> Result<u64, StoreError> {
        self.remove_known(key, None, expect_revision)
    }

    /// [`SlotValues::remove`] with what a coherent register holds for the key. A store with a
    /// register must write the tombstone between the two steps, so it calls
    /// [`SlotValues::plan_remove`], commits `Removed`, then [`SlotValues::finish_remove`];
    /// this is the two in a row, for a store with none.
    pub fn remove_known(
        &mut self,
        key: &str,
        known: Option<RegisterEntry>,
        expect_revision: Option<u64>,
    ) -> Result<u64, StoreError> {
        let plan = self.plan_remove(key, known, expect_revision)?;
        if plan.present {
            self.finish_remove(key)?;
        }
        Ok(plan.revision)
    }

    /// The check half of a removal: the revision the caller read must be the stored one.
    pub fn plan_remove(
        &self,
        key: &str,
        known: Option<RegisterEntry>,
        expect_revision: Option<u64>,
    ) -> Result<RemovalPlan, StoreError> {
        let key = Key::parse(key)?;
        let (stored, live) = settle(self.generations(key)?, known);
        let text = stored.as_ref().and_then(|g| peek_revision(&g.current));
        let found = match (text, live) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if found != expect_revision {
            return Err(StoreError::Stale {
                expected: expect_revision,
                found,
            });
        }
        Ok(RemovalPlan {
            revision: found.unwrap_or(0),
            // Text to remove, or a register entry that vouches for a revision and so
            // needs its tombstone.
            present: stored.is_some() || live.is_some(),
        })
    }

    /// The last step of a removal: the text and its backup go.
    pub fn finish_remove(&mut self, key: &str) -> Result<(), StoreError> {
        self.kv.remove(&Key::parse(key)?.web_name())
    }

    pub fn keys(&self) -> Result<Vec<String>, StoreError> {
        let mut keys: Vec<String> = self
            .kv
            .names()?
            .iter()
            .filter_map(|n| Key::from_web_name(n))
            .map(Key::name)
            .collect();
        keys.sort();
        Ok(keys)
    }
}

/// An in-memory [`KvStorage`] with fault injection: a quota, a denied storage, a failing
/// Nth write, damaged reads.
#[derive(Debug, Default, Clone)]
pub struct MemKv {
    pub entries: BTreeMap<String, String>,
    /// The most bytes (keys plus values) the storage holds; a `set` over it is `Quota`.
    pub quota_bytes: Option<usize>,
    /// Every call fails with `Denied`, as a `localStorage` getter that throws does.
    pub denied: bool,
    /// Fail the Nth `set` call (counting from 1, every call whether or not it failed).
    pub fail_set: Vec<(usize, StoreError)>,
    /// How many `set` calls were made.
    pub set_calls: usize,
    /// Every key `set` was called with, in order (a temporary key would show here).
    pub set_keys: Vec<String>,
    /// Rewrites every value a read returns, to model a read that returns damaged text.
    pub damage_reads: Option<fn(&str) -> String>,
}

impl KvStorage for MemKv {
    fn get(&self, key: &str) -> Result<Option<String>, StoreError> {
        if self.denied {
            return Err(StoreError::Denied);
        }
        Ok(self.entries.get(key).map(|v| match self.damage_reads {
            Some(damage) => damage(v),
            None => v.clone(),
        }))
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), StoreError> {
        self.set_calls += 1;
        self.set_keys.push(key.to_string());
        if self.denied {
            return Err(StoreError::Denied);
        }
        if let Some((_, error)) = self.fail_set.iter().find(|(n, _)| *n == self.set_calls) {
            return Err(error.clone());
        }
        if let Some(quota) = self.quota_bytes {
            let others: usize = self
                .entries
                .iter()
                .filter(|(k, _)| k.as_str() != key)
                .map(|(k, v)| k.len() + v.len())
                .sum();
            if others + key.len() + value.len() > quota {
                return Err(StoreError::Quota);
            }
        }
        self.entries.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), StoreError> {
        if self.denied {
            return Err(StoreError::Denied);
        }
        self.entries.remove(key);
        Ok(())
    }

    fn names(&self) -> Result<Vec<String>, StoreError> {
        if self.denied {
            return Err(StoreError::Denied);
        }
        Ok(self.entries.keys().cloned().collect())
    }
}

/// A queued job: the id, the key, the text to write (`None` removes) and the revision the
/// caller read.
type Queued = (WriteId, String, Option<String>, Option<u64>);

/// An in-memory [`Store`]. By default a write completes inside `begin_write`; a
/// [`MemStore::deferred`] store queues it until [`MemStore::complete_next`], the way the
/// browser store queues behind a Web Lock, so autosave logic can be tested against both.
#[derive(Debug)]
pub struct MemStore {
    values: SlotValues<MemKv>,
    next: u64,
    done: BTreeMap<WriteId, Result<u64, StoreError>>,
    queued: VecDeque<Queued>,
    deferred: bool,
    warnings: Vec<StoreWarning>,
}

impl Default for MemStore {
    fn default() -> MemStore {
        MemStore::new()
    }
}

impl MemStore {
    /// A store whose writes complete at once.
    pub fn new() -> MemStore {
        MemStore {
            values: SlotValues::new(MemKv::default()),
            next: 1,
            done: BTreeMap::new(),
            queued: VecDeque::new(),
            deferred: false,
            warnings: Vec::new(),
        }
    }

    /// A store whose writes wait in a queue until [`MemStore::complete_next`].
    pub fn deferred() -> MemStore {
        MemStore {
            deferred: true,
            ..MemStore::new()
        }
    }

    /// The storage underneath, for fault injection and spying.
    pub fn kv_mut(&mut self) -> &mut MemKv {
        &mut self.values.kv
    }

    /// The storage underneath.
    pub fn kv(&self) -> &MemKv {
        &self.values.kv
    }

    /// Adds a warning the store reports, as a test double for a backend that lacks a
    /// guarantee.
    pub fn warn(&mut self, warning: StoreWarning) {
        self.warnings.push(warning);
    }

    fn enqueue(&mut self, key: &str, text: Option<String>, expect: Option<u64>) -> WriteId {
        let id = WriteId(self.next);
        self.next += 1;
        self.queued.push_back((id, key.to_string(), text, expect));
        if !self.deferred {
            self.complete_next();
        }
        id
    }

    /// How many writes are waiting.
    pub fn queued(&self) -> usize {
        self.queued.len()
    }

    /// Completes the oldest queued write. Returns whether there was one.
    pub fn complete_next(&mut self) -> bool {
        match self.queued.pop_front() {
            Some((id, key, text, expect)) => {
                let result = match text {
                    Some(text) => self.values.write(&key, &text, expect),
                    None => self.values.remove(&key, expect),
                };
                self.done.insert(id, result);
                true
            }
            None => false,
        }
    }
}

impl Store for MemStore {
    fn read(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.values.read(key)
    }

    fn read_backup(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.values.read_backup(key)
    }

    fn begin_write(&mut self, key: &str, text: &str, expect_revision: Option<u64>) -> WriteId {
        self.enqueue(key, Some(text.to_string()), expect_revision)
    }

    fn poll_write(&mut self, id: WriteId) -> Option<Result<u64, StoreError>> {
        self.done.remove(&id)
    }

    fn begin_remove(&mut self, key: &str, expect_revision: Option<u64>) -> WriteId {
        self.enqueue(key, None, expect_revision)
    }

    fn keys(&self) -> Result<Vec<String>, StoreError> {
        self.values.keys()
    }

    fn warnings(&self) -> Vec<StoreWarning> {
        self.warnings.clone()
    }

    fn mark_refused(&mut self, key: &str, revision: Option<u64>) {
        self.values.mark_refused(key, revision);
    }
}
