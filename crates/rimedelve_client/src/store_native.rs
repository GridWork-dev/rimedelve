//! The native store: one file per slot, written atomically with a backup.
//!
//! The game keeps only its settings here. The slots are for campaigns, which it does not save; a
//! slot's `dropped` file is the record of an unfinished descent that a load could not use.
//!
//! **Layout** (under the data directory, [`data_dir`]):
//!
//! | key | file |
//! |---|---|
//! | `slot-N` | `saves/slot-N.rdsave`, its previous generation `.bak`, a damaged one `.corrupt` |
//! | `slot-N:dropped` | `saves/slot-N.rdsave.dropped` (one generation) |
//! | `settings` | `settings.rdcfg`, with `.bak` and `.corrupt` |
//!
//! **A write**: write `<file>.tmp`, `sync_all` it, rename the current file to `.bak` (to
//! `.corrupt` when it is unusable, so a good backup is not pushed out by a bad file; a file from a
//! newer build is never discarded, see `rimedelve_save::store::classify`), rename the temporary
//! file over the slot, then sync the directory. The checks of
//! `rimedelve_save::store::check_replacement` (the revision the caller read, a strictly greater new
//! one) run first, under the slot's lock. On Windows there is no directory sync: the call says so
//! ([`StoreWarning::NoDirectorySync`]) and the rename replaces the file with the data already
//! synced; a power cut in that window can lose the newest write but never leaves a half file,
//! because the temporary file was complete before the rename. A directory sync that fails after the
//! rename has committed is a warning, never an error: the write is made.
//!
//! **First write.** A directory the store creates has its parent synced too, so the
//! directory entry itself survives a power cut.
//!
//! **The gap.** Between the two renames the slot file does not exist; the previous
//! generation is `.bak`. [`NativeStore::read`] falls back to it, and opening a store (under
//! the slot's lock; a slot another process holds is skipped) promotes a `.bak` that has no
//! slot file back to the slot and removes stray `.tmp` files, so a crash at any step leaves
//! the last good document or the new one, never a half file.
//!
//! **One writer.** A lock file next to each slot (`.lock`, an advisory file lock) is taken
//! at the first write and held until the store is dropped, which is process exit.
//!
//! **Bounded reads.** A file is read through `take(MAX_FILE_BYTES + 1)`; a longer one is
//! `TooLarge`, never loaded whole. Existence checks use metadata.
//!
//! The file system sits behind the [`Fs`] seam so the tests can record the order of calls
//! and crash at any one of them.

use rimedelve_save::envelope::{MAX_FILE_BYTES, peek_revision};
use rimedelve_save::store::{
    Class, Key, SLOT_COUNT, Store, StoreError, StoreWarning, WriteId, check_replacement, classify,
};
use std::any::Any;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// What a directory sync did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirSync {
    Done,
    /// The platform has no directory sync (Windows).
    Unsupported,
}

/// A file being written.
pub trait FsFile {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Flushes the file's data and metadata to the device (`File::sync_all`).
    fn sync_all(&mut self) -> io::Result<()>;
}

/// The file system calls the store makes: the seam the tests replace.
pub trait Fs {
    fn create_dir_all(&self, dir: &Path) -> io::Result<()>;
    /// Creates (or truncates) `path` for writing.
    fn create(&self, path: &Path) -> io::Result<Box<dyn FsFile>>;
    /// At most `max` bytes of the file (the caller asks for one more than it accepts, to
    /// tell "exactly full" from "too long"), or `None` when it does not exist.
    fn read_limited(&self, path: &Path, max: usize) -> io::Result<Option<Vec<u8>>>;
    /// Whether `path` exists (metadata only: nothing is read).
    fn exists(&self, path: &Path) -> io::Result<bool>;
    /// Renames `from` to `to`, replacing `to` if it exists.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Removes a file; a missing file is not an error.
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn sync_dir(&self, dir: &Path) -> io::Result<DirSync>;
    /// Takes an exclusive advisory lock on `path` (creating it) and returns what holds it,
    /// or `None` when another holder has it. Dropping the value releases the lock.
    fn try_lock(&self, path: &Path) -> io::Result<Option<Box<dyn Any>>>;
}

/// The real file system.
#[derive(Debug, Default, Clone, Copy)]
pub struct StdFs;

struct StdFile(std::fs::File);

impl FsFile for StdFile {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        io::Write::write_all(&mut self.0, bytes)
    }

    fn sync_all(&mut self) -> io::Result<()> {
        self.0.sync_all()
    }
}

impl Fs for StdFs {
    fn create_dir_all(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)
    }

    fn create(&self, path: &Path) -> io::Result<Box<dyn FsFile>> {
        Ok(Box::new(StdFile(std::fs::File::create(path)?)))
    }

    fn read_limited(&self, path: &Path, max: usize) -> io::Result<Option<Vec<u8>>> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut io::Read::take(file, max as u64), &mut bytes)?;
        Ok(Some(bytes))
    }

    fn exists(&self, path: &Path) -> io::Result<bool> {
        match std::fs::metadata(path) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    #[cfg(unix)]
    fn sync_dir(&self, dir: &Path) -> io::Result<DirSync> {
        std::fs::File::open(dir)?.sync_all()?;
        Ok(DirSync::Done)
    }

    #[cfg(not(unix))]
    fn sync_dir(&self, _dir: &Path) -> io::Result<DirSync> {
        Ok(DirSync::Unsupported)
    }

    fn try_lock(&self, path: &Path) -> io::Result<Option<Box<dyn Any>>> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Box::new(file))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }
}

/// The platforms with their own data directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    /// Linux and the Steam Deck.
    Linux,
}

impl Platform {
    /// The platform this build runs on.
    pub fn current() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

/// The environment values [`data_dir`] reads, passed in so the function is pure.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvVars {
    pub rimedelve_save_dir: Option<String>,
    pub xdg_data_home: Option<String>,
    pub home: Option<String>,
    pub appdata: Option<String>,
}

impl EnvVars {
    /// The four variables from the process environment.
    pub fn from_process() -> EnvVars {
        let get = |name: &str| std::env::var(name).ok();
        EnvVars {
            rimedelve_save_dir: get("RIMEDELVE_SAVE_DIR"),
            xdg_data_home: get("XDG_DATA_HOME"),
            home: get("HOME"),
            appdata: get("APPDATA"),
        }
    }
}

/// The data directory: `cli_override`, else `RIMEDELVE_SAVE_DIR`, else the platform's own place:
/// macOS `~/Library/Application Support/Rimedelve`, Windows `%APPDATA%\Rimedelve`, Linux and the
/// Steam Deck `$XDG_DATA_HOME/rimedelve` (when absolute) or `~/.local/share/rimedelve`. Empty
/// values count as unset. The platform's own roots (`HOME`, `APPDATA`, `XDG_DATA_HOME`) must be
/// absolute paths, or they count as unset: a relative one would put the files wherever the process
/// happens to run. An explicit override (`cli_override`, `RIMEDELVE_SAVE_DIR`) is taken as given.
/// `None` when nothing gives a place.
pub fn data_dir(platform: Platform, env: &EnvVars, cli_override: Option<&str>) -> Option<PathBuf> {
    let set = |v: &Option<String>| v.as_deref().filter(|s| !s.is_empty()).map(PathBuf::from);
    let root = |v: &Option<String>| set(v).filter(|p| p.is_absolute());
    if let Some(dir) = cli_override.filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = set(&env.rimedelve_save_dir) {
        return Some(dir);
    }
    match platform {
        Platform::MacOs => root(&env.home).map(|h| h.join("Library/Application Support/Rimedelve")),
        Platform::Windows => root(&env.appdata).map(|a| a.join("Rimedelve")),
        Platform::Linux => root(&env.xdg_data_home)
            .map(|d| d.join("rimedelve"))
            .or_else(|| root(&env.home).map(|h| h.join(".local/share/rimedelve"))),
    }
}

/// Whether a failed directory sync means "this platform or file system cannot": the same
/// outcome as [`DirSync::Unsupported`].
fn dir_sync_unsupported(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
    ) || matches!(error.raw_os_error(), Some(1 | 22 | 45 | 95))
}

fn map_io(error: &io::Error) -> StoreError {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => StoreError::Quota,
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => StoreError::Denied,
        _ => StoreError::Io(error.to_string()),
    }
}

/// The path of the file behind `key`, relative to the data directory.
fn relative_path(key: Key) -> PathBuf {
    match key {
        Key::Slot(n) => PathBuf::from(format!("saves/slot-{n}.rdsave")),
        Key::Dropped(n) => PathBuf::from(format!("saves/slot-{n}.rdsave.dropped")),
        Key::Settings => PathBuf::from("settings.rdcfg"),
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn all_keys() -> Vec<Key> {
    let mut keys = vec![Key::Settings];
    for n in 1..=SLOT_COUNT {
        keys.push(Key::Slot(n));
        keys.push(Key::Dropped(n));
    }
    keys
}

/// The native [`Store`].
pub struct NativeStore<F: Fs = StdFs> {
    fs: F,
    dir: PathBuf,
    next: u64,
    done: BTreeMap<WriteId, Result<u64, StoreError>>,
    locks: BTreeMap<String, Box<dyn Any>>,
    warnings: Vec<StoreWarning>,
    /// Generations the loader refused, `(key, revision)`: `Store::mark_refused`.
    refused: Vec<(Key, Option<u64>)>,
}

impl NativeStore<StdFs> {
    /// Opens the store in `dir` on the real file system, recovering after a crash.
    pub fn open(dir: impl Into<PathBuf>) -> Result<NativeStore<StdFs>, StoreError> {
        NativeStore::with_fs(StdFs, dir)
    }
}

impl<F: Fs> NativeStore<F> {
    /// Opens the store in `dir` over `fs`: removes stray temporary files and promotes a
    /// backup that has no slot file.
    pub fn with_fs(fs: F, dir: impl Into<PathBuf>) -> Result<NativeStore<F>, StoreError> {
        let mut store = NativeStore {
            fs,
            dir: dir.into(),
            next: 1,
            done: BTreeMap::new(),
            locks: BTreeMap::new(),
            warnings: Vec::new(),
            refused: Vec::new(),
        };
        store.recover()?;
        Ok(store)
    }

    fn path(&self, key: Key) -> PathBuf {
        self.dir.join(relative_path(key))
    }

    /// Cleans up after a crash, slot by slot, under the slot's lock: a slot another process
    /// holds is skipped (it may be mid-write). A slot with no file at all is left alone,
    /// so opening a store creates nothing.
    fn recover(&mut self) -> Result<(), StoreError> {
        for key in all_keys() {
            let main = self.path(key);
            let (tmp, bak) = (with_suffix(&main, ".tmp"), with_suffix(&main, ".bak"));
            let mut present = false;
            for path in [&main, &bak, &tmp] {
                present |= self.fs.exists(path).map_err(|e| map_io(&e))?;
            }
            if !present {
                continue;
            }
            let Some(_guard) = self
                .fs
                .try_lock(&with_suffix(&main, ".lock"))
                .map_err(|e| map_io(&e))?
            else {
                continue;
            };
            self.fs.remove_file(&tmp).map_err(|e| map_io(&e))?;
            let has_main = self.fs.exists(&main).map_err(|e| map_io(&e))?;
            if !has_main && self.fs.exists(&bak).map_err(|e| map_io(&e))? {
                self.fs.rename(&bak, &main).map_err(|e| map_io(&e))?;
            }
        }
        Ok(())
    }

    fn read_text(&self, path: &Path) -> Result<Option<String>, StoreError> {
        let bytes = self
            .fs
            .read_limited(path, MAX_FILE_BYTES + 1)
            .map_err(|e| map_io(&e))?;
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        if bytes.len() > MAX_FILE_BYTES {
            return Err(StoreError::TooLarge {
                bytes: bytes.len(),
                limit: MAX_FILE_BYTES,
            });
        }
        // Lossy on purpose: damaged bytes become damaged text, which the format's checks
        // refuse, instead of a second kind of error.
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// Records the outcome of a directory sync that follows a rename (or a removal) that has
    /// already happened: it can only ever be a warning.
    fn note_dir_sync(&mut self, result: io::Result<DirSync>) {
        let warning = match result {
            Ok(DirSync::Done) => return,
            Ok(DirSync::Unsupported) => StoreWarning::NoDirectorySync,
            Err(e) if dir_sync_unsupported(&e) => StoreWarning::NoDirectorySync,
            Err(e) => StoreWarning::DirectorySyncFailed(e.to_string()),
        };
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    /// Makes sure `dir` exists. A directory this call creates has its parent synced, so the
    /// directory entry itself survives a power cut (the first write into a fresh data dir).
    fn ensure_dir(&mut self, dir: &Path) -> Result<(), StoreError> {
        let mut missing: Vec<PathBuf> = Vec::new();
        let mut at = dir.to_path_buf();
        while !at.as_os_str().is_empty() && !self.fs.exists(&at).map_err(|e| map_io(&e))? {
            missing.push(at.clone());
            match at.parent() {
                Some(parent) => at = parent.to_path_buf(),
                None => break,
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        self.fs.create_dir_all(dir).map_err(|e| map_io(&e))?;
        for created in &missing {
            if let Some(parent) = created.parent().filter(|p| !p.as_os_str().is_empty()) {
                let result = self.fs.sync_dir(parent);
                self.note_dir_sync(result);
            }
        }
        Ok(())
    }

    /// The current text, falling back to `.bak` in the window between the two renames.
    fn read_current(&self, key: Key) -> Result<Option<String>, StoreError> {
        let main = self.path(key);
        match self.read_text(&main)? {
            Some(text) => Ok(Some(text)),
            None => self.read_text(&with_suffix(&main, ".bak")),
        }
    }

    fn lock(&mut self, key: Key) -> Result<(), StoreError> {
        let name = key.name();
        if self.locks.contains_key(&name) {
            return Ok(());
        }
        let main = self.path(key);
        let dir = main.parent().unwrap_or(&self.dir).to_path_buf();
        self.ensure_dir(&dir)?;
        match self
            .fs
            .try_lock(&with_suffix(&main, ".lock"))
            .map_err(|e| map_io(&e))?
        {
            Some(guard) => {
                self.locks.insert(name, guard);
                Ok(())
            }
            None => Err(StoreError::Locked),
        }
    }

    fn write_now(&mut self, key: &str, text: &str, expect: Option<u64>) -> Result<u64, StoreError> {
        let key = Key::parse(key)?;
        rimedelve_save::store::check_text(key, text)?;
        self.lock(key)?;
        let main = self.path(key);
        let dir = main.parent().unwrap_or(&self.dir).to_path_buf();
        let current = self.read_current(key)?;
        // The revision the caller read, a strictly greater new one: under the lock.
        let new = check_replacement(key, text, current.as_deref(), expect)?;

        let tmp = with_suffix(&main, ".tmp");
        let wrote = (|| -> io::Result<()> {
            let mut file = self.fs.create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })();
        if let Err(error) = wrote {
            let _ = self.fs.remove_file(&tmp);
            return Err(map_io(&error));
        }

        if key.keeps_previous() && self.fs.exists(&main).map_err(|e| map_io(&e))? {
            // Which generation survives: see `rimedelve_save::store::rotation`, which the
            // browser store applies to text; this is the same rule for files.
            let bak = with_suffix(&main, ".bak");
            let current_text = current.as_deref().unwrap_or("");
            // A generation the loader refused is archived like an unusable file, whatever its
            // envelope checks say: it must not become the backup.
            let refused = self.refused.contains(&(key, peek_revision(current_text)));
            let class = if refused {
                Class::Unusable
            } else {
                classify(key, current_text)
            };
            let away = match class {
                Class::Usable => {
                    // A newer backup is never pushed out by an ordinary file.
                    let bak_newer = match self.read_text(&bak) {
                        Ok(Some(text)) => classify(key, &text) == Class::Newer,
                        _ => false,
                    };
                    (!bak_newer).then_some(bak)
                }
                // A file from a newer build is never discarded.
                Class::Newer => Some(bak),
                // A bad file goes aside for a bug report; the good backup stays.
                Class::Unusable => Some(with_suffix(&main, ".corrupt")),
            };
            if let Some(away) = away
                && let Err(error) = self.fs.rename(&main, &away)
            {
                let _ = self.fs.remove_file(&tmp);
                return Err(map_io(&error));
            }
        }
        if let Err(error) = self.fs.rename(&tmp, &main) {
            // The slot is whole in `.bak` and `read` falls back to it.
            let _ = self.fs.remove_file(&tmp);
            return Err(map_io(&error));
        }
        self.refused.retain(|(k, _)| *k != key);
        // The rename has committed the write: from here nothing is an error. A directory
        // sync that cannot be done, or fails, is a warning.
        let synced = self.fs.sync_dir(&dir);
        self.note_dir_sync(synced);
        Ok(new)
    }

    fn remove_now(&mut self, key: &str, expect: Option<u64>) -> Result<u64, StoreError> {
        let key = Key::parse(key)?;
        self.lock(key)?;
        let main = self.path(key);
        let current = self.read_current(key)?;
        let found = current.as_deref().and_then(peek_revision);
        if found != expect {
            return Err(StoreError::Stale {
                expected: expect,
                found,
            });
        }
        // The backup first: a crash in between leaves the document, never a backup that a
        // restart would promote back into a slot the player deleted.
        for suffix in [".bak", "", ".tmp"] {
            self.fs
                .remove_file(&with_suffix(&main, suffix))
                .map_err(|e| map_io(&e))?;
        }
        let dir = main.parent().unwrap_or(&self.dir).to_path_buf();
        let synced = self.fs.sync_dir(&dir);
        self.note_dir_sync(synced);
        Ok(found.unwrap_or(0))
    }
}

impl<F: Fs> Store for NativeStore<F> {
    fn read(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.read_current(Key::parse(key)?)
    }

    fn read_backup(&self, key: &str) -> Result<Option<String>, StoreError> {
        let main = self.path(Key::parse(key)?);
        self.read_text(&with_suffix(&main, ".bak"))
    }

    fn begin_write(&mut self, key: &str, text: &str, expect_revision: Option<u64>) -> WriteId {
        let id = WriteId(self.next);
        self.next += 1;
        // Native: the write completes before this returns.
        let result = self.write_now(key, text, expect_revision);
        self.done.insert(id, result);
        id
    }

    fn poll_write(&mut self, id: WriteId) -> Option<Result<u64, StoreError>> {
        self.done.remove(&id)
    }

    fn begin_remove(&mut self, key: &str, expect_revision: Option<u64>) -> WriteId {
        let id = WriteId(self.next);
        self.next += 1;
        let result = self.remove_now(key, expect_revision);
        self.done.insert(id, result);
        id
    }

    fn keys(&self) -> Result<Vec<String>, StoreError> {
        let mut keys = Vec::new();
        for key in all_keys() {
            if self.read_current(key)?.is_some() {
                keys.push(key.name());
            }
        }
        keys.sort();
        Ok(keys)
    }

    fn warnings(&self) -> Vec<StoreWarning> {
        self.warnings.clone()
    }

    fn mark_refused(&mut self, key: &str, revision: Option<u64>) {
        if let Ok(key) = Key::parse(key) {
            self.refused.retain(|(k, _)| *k != key);
            self.refused.push((key, revision));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_save::codec::Line;
    use rimedelve_save::envelope::{Block, Document, Kind, Meta, Section, write};
    use rimedelve_save::store::{remove_completed, write_completed};
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    fn doc(counter: u64, tag: &str) -> String {
        let section = Section::new(
            "campaign",
            1,
            vec![Line::new(&format!("tag {tag}")).expect("line")],
        );
        write(&Document {
            kind: Kind::Campaign,
            meta: Meta {
                write_counter: counter,
                ..Meta::default()
            },
            blocks: vec![Block::new("campaign", 1, vec![], vec![section])],
        })
        .expect("writes")
    }

    /// An in-memory file system that logs every call except reads, existence checks and locks. It
    /// can be told to crash at the Nth logged call (the process dies: that call may do half its
    /// work and every later one fails until `restart`), or to run out of space.
    #[derive(Default)]
    struct State {
        files: BTreeMap<PathBuf, Vec<u8>>,
        log: Vec<String>,
        ops: usize,
        crash_at: Option<usize>,
        crashed: bool,
        no_dir_sync: bool,
        full_at: Option<usize>,
        locks: BTreeSet<PathBuf>,
        dirs: BTreeSet<PathBuf>,
        /// Directory syncs fail with an I/O error (not "unsupported").
        fail_dir_sync: bool,
    }

    #[derive(Clone, Default)]
    struct FakeFs(Rc<RefCell<State>>);

    impl FakeFs {
        fn log(&self) -> Vec<String> {
            self.0.borrow().log.clone()
        }

        fn clear_log(&self) {
            let mut s = self.0.borrow_mut();
            s.log.clear();
            s.ops = 0;
        }

        fn ops(&self) -> usize {
            self.0.borrow().ops
        }

        fn crash_at(&self, n: usize) {
            let mut s = self.0.borrow_mut();
            s.ops = 0;
            s.crash_at = Some(n);
        }

        /// The process dies and a new one starts: the crash is over, locks are released.
        fn restart(&self) {
            let mut s = self.0.borrow_mut();
            s.crashed = false;
            s.crash_at = None;
            s.locks.clear();
            s.ops = 0;
        }

        fn names(&self) -> Vec<String> {
            self.0
                .borrow()
                .files
                .keys()
                .map(|p| p.display().to_string())
                .collect()
        }

        fn file(&self, path: &str) -> Option<String> {
            self.0
                .borrow()
                .files
                .get(Path::new(path))
                .map(|b| String::from_utf8_lossy(b).into_owned())
        }

        /// Counts a mutating call. `Err` when it is the crash or the disk is full.
        fn tick(&self, what: String) -> io::Result<bool> {
            let mut s = self.0.borrow_mut();
            if s.crashed {
                return Err(io::Error::other("the process is dead"));
            }
            s.ops += 1;
            s.log.push(what);
            if s.full_at == Some(s.ops) {
                return Err(io::Error::from(io::ErrorKind::StorageFull));
            }
            if s.crash_at == Some(s.ops) {
                s.crashed = true;
                return Ok(true);
            }
            Ok(false)
        }
    }

    struct FakeFile(FakeFs, PathBuf);

    impl FsFile for FakeFile {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            let crash = self.0.tick(format!("write {}", self.1.display()))?;
            let mut s = self.0.0.borrow_mut();
            let file = s.files.entry(self.1.clone()).or_default();
            if crash {
                file.extend_from_slice(&bytes[..bytes.len() / 2]);
                return Err(io::Error::other("crash during write"));
            }
            file.extend_from_slice(bytes);
            Ok(())
        }

        fn sync_all(&mut self) -> io::Result<()> {
            if self.0.tick(format!("sync_all {}", self.1.display()))? {
                return Err(io::Error::other("crash during sync"));
            }
            Ok(())
        }
    }

    impl Fs for FakeFs {
        fn create_dir_all(&self, dir: &Path) -> io::Result<()> {
            self.tick(format!("mkdir {}", dir.display()))?;
            let mut s = self.0.borrow_mut();
            let mut at = Some(dir);
            while let Some(d) = at {
                s.dirs.insert(d.to_path_buf());
                at = d.parent();
            }
            Ok(())
        }

        fn exists(&self, path: &Path) -> io::Result<bool> {
            let s = self.0.borrow();
            if s.crashed {
                return Err(io::Error::other("the process is dead"));
            }
            Ok(path == Path::new("/") || s.files.contains_key(path) || s.dirs.contains(path))
        }

        fn create(&self, path: &Path) -> io::Result<Box<dyn FsFile>> {
            if self.tick(format!("create {}", path.display()))? {
                self.0
                    .borrow_mut()
                    .files
                    .insert(path.to_path_buf(), Vec::new());
                return Err(io::Error::other("crash during create"));
            }
            self.0
                .borrow_mut()
                .files
                .insert(path.to_path_buf(), Vec::new());
            Ok(Box::new(FakeFile(self.clone(), path.to_path_buf())))
        }

        fn read_limited(&self, path: &Path, max: usize) -> io::Result<Option<Vec<u8>>> {
            if self.0.borrow().crashed {
                return Err(io::Error::other("the process is dead"));
            }
            Ok(self
                .0
                .borrow()
                .files
                .get(path)
                .map(|b| b[..b.len().min(max)].to_vec()))
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            let crash = self.tick(format!("rename {} {}", from.display(), to.display()))?;
            // A rename is atomic: a crash is before it or after it. Here it is before.
            if crash {
                return Err(io::Error::other("crash before rename"));
            }
            let mut s = self.0.borrow_mut();
            let bytes = s
                .files
                .remove(from)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            s.files.insert(to.to_path_buf(), bytes);
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            if self.tick(format!("remove {}", path.display()))? {
                return Err(io::Error::other("crash during remove"));
            }
            self.0.borrow_mut().files.remove(path);
            Ok(())
        }

        fn sync_dir(&self, dir: &Path) -> io::Result<DirSync> {
            if self.tick(format!("sync_dir {}", dir.display()))? {
                return Err(io::Error::other("crash during dir sync"));
            }
            if self.0.borrow().fail_dir_sync {
                return Err(io::Error::other("EIO on the directory"));
            }
            Ok(if self.0.borrow().no_dir_sync {
                DirSync::Unsupported
            } else {
                DirSync::Done
            })
        }

        fn try_lock(&self, path: &Path) -> io::Result<Option<Box<dyn Any>>> {
            let taken = self.0.borrow_mut().locks.insert(path.to_path_buf());
            Ok(taken.then(|| Box::new(FakeLock(self.clone(), path.to_path_buf())) as Box<dyn Any>))
        }
    }

    /// A held lock: dropping it releases the lock, as closing the file does.
    struct FakeLock(FakeFs, PathBuf);

    impl Drop for FakeLock {
        fn drop(&mut self) {
            self.0.0.borrow_mut().locks.remove(&self.1);
        }
    }

    const MAIN: &str = "/data/saves/slot-1.rdsave";

    fn open(fs: &FakeFs) -> NativeStore<FakeFs> {
        NativeStore::with_fs(fs.clone(), "/data").expect("opens")
    }

    #[test]
    fn the_native_write_syncs_the_file_and_then_the_directory() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        fs.clear_log();
        write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first write");
        assert_eq!(
            fs.log(),
            vec![
                // A first write into a fresh data directory: the store creates it, and
                // syncs the parent of every directory it created.
                "mkdir /data/saves".to_string(),
                "sync_dir /data".to_string(),
                "sync_dir /".to_string(),
                format!("create {MAIN}.tmp"),
                format!("write {MAIN}.tmp"),
                format!("sync_all {MAIN}.tmp"),
                format!("rename {MAIN}.tmp {MAIN}"),
                "sync_dir /data/saves".to_string(),
            ],
            "write, sync_all, rename, directory sync"
        );
        fs.clear_log();
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)).expect("second write");
        assert_eq!(
            fs.log(),
            vec![
                format!("create {MAIN}.tmp"),
                format!("write {MAIN}.tmp"),
                format!("sync_all {MAIN}.tmp"),
                format!("rename {MAIN} {MAIN}.bak"),
                format!("rename {MAIN}.tmp {MAIN}"),
                "sync_dir /data/saves".to_string(),
            ],
            "the previous file becomes .bak after the new one is synced"
        );
        assert!(store.warnings().is_empty());
    }

    #[test]
    fn a_platform_with_no_directory_sync_says_so_and_still_writes() {
        let fs = FakeFs::default();
        fs.0.borrow_mut().no_dir_sync = true;
        let mut store = open(&fs);
        write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("writes");
        assert_eq!(
            fs.log().last().map(String::as_str),
            Some("sync_dir /data/saves"),
            "it still tries"
        );
        assert_eq!(store.warnings(), vec![StoreWarning::NoDirectorySync]);
        assert_eq!(store.read("slot-1"), Ok(Some(doc(1, "a"))));
        // The warning is reported once however many writes follow.
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)).expect("writes");
        assert_eq!(store.warnings(), vec![StoreWarning::NoDirectorySync]);
    }

    #[test]
    fn the_native_store_replaces_atomically() {
        // Crash at every step of a replacing write, then start again: the slot reads back
        // as the old document or the new one whole, and no temporary file is left.
        let probe = FakeFs::default();
        {
            let mut store = open(&probe);
            write_completed(&mut store, "slot-1", &doc(1, "old"), None).expect("first");
            probe.clear_log();
            write_completed(&mut store, "slot-1", &doc(2, "new"), Some(1)).expect("second");
        }
        let steps = probe.ops();
        assert_eq!(steps, 6);

        for crash in 1..=steps {
            let fs = FakeFs::default();
            {
                let mut store = open(&fs);
                write_completed(&mut store, "slot-1", &doc(1, "old"), None).expect("first");
            }
            fs.crash_at(crash);
            {
                let mut store = open_after_clear(&fs);
                let result = write_completed(&mut store, "slot-1", &doc(2, "new"), Some(1));
                if crash < steps {
                    assert!(result.is_err(), "crash {crash} is before the commit");
                } else {
                    // The directory sync is after the commit: the write is made, so it is
                    // not an error, only a warning.
                    assert_eq!(result, Ok(2), "crash {crash} is after the commit");
                    assert!(
                        matches!(
                            store.warnings().as_slice(),
                            [StoreWarning::DirectorySyncFailed(_)]
                        ),
                        "{:?}",
                        store.warnings()
                    );
                }
            }
            fs.restart();
            let store = open(&fs);
            let text = store
                .read("slot-1")
                .expect("reads")
                .expect("the slot is never lost");
            assert!(
                text == doc(1, "old") || text == doc(2, "new"),
                "crash at step {crash}: a half file would show here: {text:?}"
            );
            assert!(rimedelve_save::is_sound(&text), "crash at step {crash}");
            assert!(
                !fs.names().iter().any(|n| n.ends_with(".tmp")),
                "crash at step {crash}: the temporary file is cleaned on the next start: {:?}",
                fs.names()
            );
            // Before the rename of the new file the old one must be the answer; after it,
            // the new one. Steps 1 to 5 are before it (the sixth, the directory sync, is after).
            if crash <= 5 {
                assert_eq!(
                    text,
                    doc(1, "old"),
                    "crash at step {crash} is before the commit"
                );
            } else {
                assert_eq!(
                    text,
                    doc(2, "new"),
                    "crash at step {crash} is after the commit"
                );
            }
        }
    }

    /// Opens a store and resets the op counter, so a crash step counts from the write.
    fn open_after_clear(fs: &FakeFs) -> NativeStore<FakeFs> {
        let saved_crash = fs.0.borrow().crash_at;
        fs.0.borrow_mut().crash_at = None;
        let store = open(fs);
        fs.clear_log();
        fs.0.borrow_mut().crash_at = saved_crash;
        store
    }

    #[test]
    fn a_crash_between_the_renames_reads_the_backup_and_open_promotes_it() {
        let fs = FakeFs::default();
        {
            let mut store = open(&fs);
            write_completed(&mut store, "slot-1", &doc(1, "old"), None).expect("first");
        }
        // The state a crash between the two renames leaves: no slot file, the old one as .bak,
        // and the finished temporary file.
        {
            let mut s = fs.0.borrow_mut();
            let old = s.files.remove(Path::new(MAIN)).expect("slot");
            s.files.insert(PathBuf::from(format!("{MAIN}.bak")), old);
            s.files.insert(
                PathBuf::from(format!("{MAIN}.tmp")),
                doc(2, "new").into_bytes(),
            );
        }
        // Even a store that was already open reads the last good document.
        let live = NativeStore {
            fs: fs.clone(),
            dir: PathBuf::from("/data"),
            next: 1,
            done: BTreeMap::new(),
            locks: BTreeMap::new(),
            warnings: Vec::new(),
            refused: Vec::new(),
        };
        assert_eq!(live.read("slot-1"), Ok(Some(doc(1, "old"))));
        // Opening puts it back and removes the stray temporary file.
        let store = open(&fs);
        assert_eq!(fs.file(MAIN), Some(doc(1, "old")));
        assert_eq!(fs.file(&format!("{MAIN}.tmp")), None);
        assert_eq!(store.read("slot-1"), Ok(Some(doc(1, "old"))));
    }

    #[test]
    fn a_write_keeps_the_previous_file_as_bak() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
        assert_eq!(store.read_backup("slot-1"), Ok(None));
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)).expect("second");
        assert_eq!(fs.file(MAIN), Some(doc(2, "b")));
        assert_eq!(fs.file(&format!("{MAIN}.bak")), Some(doc(1, "a")));
        assert_eq!(store.read_backup("slot-1"), Ok(Some(doc(1, "a"))));
        assert_eq!(store.keys(), Ok(vec!["slot-1".to_string()]));
        // A dropped journal is one generation, written to its own file.
        write_completed(&mut store, "slot-1:dropped", &doc(1, "j1"), None).expect("dropped");
        write_completed(&mut store, "slot-1:dropped", &doc(2, "j2"), Some(1))
            .expect("dropped again");
        assert_eq!(fs.file(&format!("{MAIN}.dropped")), Some(doc(2, "j2")));
        assert_eq!(fs.file(&format!("{MAIN}.dropped.bak")), None);
        // Settings sit beside the saves directory.
        write_completed(&mut store, "settings", &doc(1, "s"), None).expect("settings");
        assert_eq!(fs.file("/data/settings.rdcfg"), Some(doc(1, "s")));
    }

    #[test]
    fn a_damaged_slot_goes_to_corrupt_and_never_pushes_out_the_good_backup() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-1", &doc(1, "good"), None).expect("first");
        write_completed(&mut store, "slot-1", &doc(2, "better"), Some(1)).expect("second");
        let damaged = doc(2, "better").replacen("tag better", "tag bettex", 1);
        fs.0.borrow_mut()
            .files
            .insert(PathBuf::from(MAIN), damaged.clone().into_bytes());
        write_completed(&mut store, "slot-1", &doc(3, "next"), Some(2)).expect("third");
        assert_eq!(fs.file(MAIN), Some(doc(3, "next")));
        assert_eq!(
            fs.file(&format!("{MAIN}.corrupt")),
            Some(damaged),
            "the damaged file is kept"
        );
        assert_eq!(
            fs.file(&format!("{MAIN}.bak")),
            Some(doc(1, "good")),
            "the good backup stays"
        );
    }

    #[test]
    fn a_failed_write_leaves_the_slot_readable_and_a_full_disk_is_a_quota_error() {
        for full_at in 1..=3 {
            let fs = FakeFs::default();
            let mut store = open(&fs);
            write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
            fs.clear_log();
            fs.0.borrow_mut().full_at = Some(full_at);
            assert_eq!(
                write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)),
                Err(StoreError::Quota),
                "full at step {full_at}"
            );
            fs.0.borrow_mut().full_at = None;
            assert_eq!(
                store.read("slot-1"),
                Ok(Some(doc(1, "a"))),
                "full at step {full_at}"
            );
            assert_eq!(
                fs.file(&format!("{MAIN}.tmp")),
                None,
                "the partial temporary file is removed"
            );
            // And it works once there is room.
            assert_eq!(
                write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)),
                Ok(2)
            );
        }
    }

    #[test]
    fn a_stale_write_is_rejected_and_the_winner_survives() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-2", &doc(1, "base"), None).expect("first");
        write_completed(&mut store, "slot-2", &doc(2, "winner"), Some(1)).expect("winner");
        assert_eq!(
            write_completed(&mut store, "slot-2", &doc(2, "loser"), Some(1)),
            Err(StoreError::Stale {
                expected: Some(1),
                found: Some(2)
            })
        );
        assert_eq!(store.read("slot-2"), Ok(Some(doc(2, "winner"))));
    }

    #[test]
    fn a_slot_another_process_owns_is_refused() {
        let fs = FakeFs::default();
        let mut first = open(&fs);
        write_completed(&mut first, "slot-1", &doc(1, "mine"), None).expect("takes the lock");
        // A second process on the same files, while the first still holds the slot's lock.
        let mut second = open(&fs);
        assert_eq!(
            write_completed(&mut second, "slot-1", &doc(2, "theirs"), Some(1)),
            Err(StoreError::Locked)
        );
        assert_eq!(
            second.read("slot-1"),
            Ok(Some(doc(1, "mine"))),
            "reads are open to anyone"
        );
        // Another slot is free.
        assert_eq!(
            write_completed(&mut second, "slot-2", &doc(1, "theirs"), None),
            Ok(1)
        );
        // The lock goes with the process.
        drop(first);
        assert_eq!(
            write_completed(&mut second, "slot-1", &doc(2, "theirs"), Some(1)),
            Ok(2)
        );
    }

    #[test]
    fn bad_keys_and_bad_text_write_nothing() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        assert!(matches!(
            write_completed(&mut store, "slot-7", &doc(1, "a"), None),
            Err(StoreError::BadKey(_))
        ));
        assert!(matches!(
            write_completed(&mut store, "../escape", &doc(1, "a"), None),
            Err(StoreError::BadKey(_))
        ));
        assert!(matches!(store.read("slot-0"), Err(StoreError::BadKey(_))));
        let big = format!(
            "rimedelve-save 1\n{}\n",
            "x".repeat(Key::Settings.max_generation_bytes())
        );
        assert!(matches!(
            write_completed(&mut store, "settings", &big, None),
            Err(StoreError::TooLarge { .. })
        ));
        assert!(
            fs.names().is_empty(),
            "nothing was created: {:?}",
            fs.names()
        );
    }

    #[test]
    fn remove_deletes_the_slot_and_its_backup() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-3", &doc(1, "a"), None).expect("first");
        write_completed(&mut store, "slot-3", &doc(2, "b"), Some(1)).expect("second");
        fs.clear_log();
        remove_completed(&mut store, "slot-3").expect("removes");
        assert_eq!(store.read("slot-3"), Ok(None));
        assert_eq!(store.read_backup("slot-3"), Ok(None));
        assert_eq!(store.keys(), Ok(vec![]));
        let log = fs.log();
        let at = |what: &str| log.iter().position(|l| l == what).expect("logged");
        let slot3 = "/data/saves/slot-3.rdsave";
        assert!(
            at(&format!("remove {slot3}.bak")) < at(&format!("remove {slot3}")),
            "the backup goes first, so a crash between them leaves the document: {log:?}"
        );
    }

    #[test]
    fn a_stale_remove_is_rejected_and_removes_nothing() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-3", &doc(1, "a"), None).expect("first");
        write_completed(&mut store, "slot-3", &doc(2, "b"), Some(1)).expect("second");
        let id = store.begin_remove("slot-3", Some(1));
        assert_eq!(
            store.poll_write(id),
            Some(Err(StoreError::Stale {
                expected: Some(1),
                found: Some(2)
            }))
        );
        assert_eq!(store.read("slot-3"), Ok(Some(doc(2, "b"))));
        assert_eq!(store.read_backup("slot-3"), Ok(Some(doc(1, "a"))));
    }

    #[test]
    fn the_revision_must_strictly_advance() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-1", &doc(5, "a"), None).expect("first");
        for new in [5, 4, 0] {
            assert_eq!(
                write_completed(&mut store, "slot-1", &doc(new, "b"), Some(5)),
                Err(StoreError::NotNewer { new, current: 5 })
            );
        }
        // A header that does not read has no revision to compare: refused, nothing written.
        assert!(matches!(
            write_completed(&mut store, "slot-1", "no header here\n", Some(5)),
            Err(StoreError::BadText(_))
        ));
        assert_eq!(store.read("slot-1"), Ok(Some(doc(5, "a"))));
        assert_eq!(store.read_backup("slot-1"), Ok(None));
        assert_eq!(
            write_completed(&mut store, "slot-1", &doc(6, "b"), Some(5)),
            Ok(6)
        );
    }

    #[test]
    fn a_directory_sync_that_fails_after_the_rename_is_a_warning_not_an_error() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
        fs.0.borrow_mut().fail_dir_sync = true;
        assert_eq!(
            write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)),
            Ok(2),
            "the write is made"
        );
        assert_eq!(store.read("slot-1"), Ok(Some(doc(2, "b"))));
        assert!(matches!(
            store.warnings().as_slice(),
            [StoreWarning::DirectorySyncFailed(_)]
        ));
        // The same for a removal.
        remove_completed(&mut store, "slot-1").expect("removes");
        assert_eq!(store.read("slot-1"), Ok(None));
    }

    #[test]
    fn a_file_from_a_newer_build_is_never_discarded() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        // A file from a newer build (its first line has a newer format version): no revision this
        // build can read, so the writer expects none, and the file must survive as the backup.
        let newer = doc(9, "future").replacen("rimedelve-save 1", "rimedelve-save 2", 1);
        fs.0.borrow_mut()
            .files
            .insert(PathBuf::from(MAIN), newer.clone().into_bytes());
        write_completed(&mut store, "slot-1", &doc(1, "mine"), None).expect("writes");
        assert_eq!(fs.file(&format!("{MAIN}.bak")), Some(newer.clone()));
        // And an ordinary write after that does not push the newer backup out.
        write_completed(&mut store, "slot-1", &doc(2, "again"), Some(1)).expect("writes");
        assert_eq!(fs.file(MAIN), Some(doc(2, "again")));
        assert_eq!(
            fs.file(&format!("{MAIN}.bak")),
            Some(newer),
            "the newer backup stays"
        );
    }

    #[test]
    fn an_unusable_generation_never_rotates_over_a_usable_one() {
        let fs = FakeFs::default();
        let mut store = open(&fs);
        write_completed(&mut store, "slot-1", &doc(1, "good"), None).expect("first");
        // A header with no block (cut short after the meta line) is a document, but not a usable
        // one.
        let header_only = doc(2, "x").lines().take(3).collect::<Vec<_>>().join("\n") + "\n";
        write_completed(&mut store, "slot-1", &header_only, Some(1)).expect("header only");
        assert_eq!(fs.file(&format!("{MAIN}.bak")), Some(doc(1, "good")));
        write_completed(&mut store, "slot-1", &doc(3, "next"), Some(2)).expect("next");
        assert_eq!(
            fs.file(&format!("{MAIN}.bak")),
            Some(doc(1, "good")),
            "the usable backup stays"
        );
        assert_eq!(fs.file(&format!("{MAIN}.corrupt")), Some(header_only));
        // The wrong kind is unusable too: a settings document in a slot.
        let wrong_kind = doc(4, "s").replacen("kind campaign", "kind settings", 1);
        write_completed(&mut store, "slot-1", &wrong_kind, Some(3)).expect("wrong kind");
        write_completed(&mut store, "slot-1", &doc(5, "after"), Some(4)).expect("after");
        assert_eq!(fs.file(&format!("{MAIN}.bak")), Some(doc(3, "next")));
        assert_eq!(fs.file(&format!("{MAIN}.corrupt")), Some(wrong_kind));
    }

    #[test]
    fn recovery_runs_under_the_slot_lock_and_skips_a_slot_another_process_holds() {
        let fs = FakeFs::default();
        {
            let mut s = fs.0.borrow_mut();
            s.files.insert(
                PathBuf::from(format!("{MAIN}.bak")),
                doc(1, "old").into_bytes(),
            );
            s.files.insert(
                PathBuf::from(format!("{MAIN}.tmp")),
                doc(2, "new").into_bytes(),
            );
            // Another process is mid-write on this slot and holds its lock.
            s.locks.insert(PathBuf::from(format!("{MAIN}.lock")));
        }
        let _store = open(&fs);
        assert_eq!(
            fs.file(MAIN),
            None,
            "not promoted under someone else's write"
        );
        assert!(
            fs.file(&format!("{MAIN}.tmp")).is_some(),
            "their temporary file is theirs"
        );
        // Once the lock is free, opening recovers.
        fs.0.borrow_mut().locks.clear();
        let store = open(&fs);
        assert_eq!(fs.file(MAIN), Some(doc(1, "old")));
        assert_eq!(fs.file(&format!("{MAIN}.tmp")), None);
        assert_eq!(store.read("slot-1"), Ok(Some(doc(1, "old"))));
    }

    #[test]
    fn a_file_over_the_size_limit_is_too_large_and_never_read_whole() {
        let fs = FakeFs::default();
        let store = open(&fs);
        fs.0.borrow_mut()
            .files
            .insert(PathBuf::from(MAIN), vec![b'x'; MAX_FILE_BYTES + 100]);
        assert_eq!(
            store.read("slot-1"),
            Err(StoreError::TooLarge {
                bytes: MAX_FILE_BYTES + 1,
                limit: MAX_FILE_BYTES
            }),
            "only one byte past the limit is ever read"
        );
        // Exactly at the limit is readable (damaged text, but text).
        fs.0.borrow_mut()
            .files
            .insert(PathBuf::from(MAIN), vec![b'x'; MAX_FILE_BYTES]);
        assert!(store.read("slot-1").is_ok());
    }

    fn env(pairs: &[(&str, &str)]) -> EnvVars {
        let get = |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_string())
        };
        EnvVars {
            rimedelve_save_dir: get("RIMEDELVE_SAVE_DIR"),
            xdg_data_home: get("XDG_DATA_HOME"),
            home: get("HOME"),
            appdata: get("APPDATA"),
        }
    }

    #[test]
    fn the_data_dir_follows_the_platform_and_the_override() {
        let home = env(&[
            ("HOME", "/test-user"),
            ("APPDATA", "/test-user/AppData/Roaming"),
        ]);
        assert_eq!(
            data_dir(Platform::MacOs, &home, None),
            Some(PathBuf::from("/test-user").join("Library/Application Support/Rimedelve"))
        );
        assert_eq!(
            data_dir(Platform::Windows, &home, None),
            Some(PathBuf::from("/test-user/AppData/Roaming").join("Rimedelve"))
        );
        // A relative HOME or APPDATA is no place to keep saves: unset.
        let relative_roots = env(&[("HOME", "home"), ("APPDATA", "AppData")]);
        for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            assert_eq!(
                data_dir(platform, &relative_roots, None),
                None,
                "{platform:?}"
            );
        }
        // An explicit override is taken as given, relative or not.
        assert_eq!(
            data_dir(Platform::Linux, &relative_roots, Some("saves")),
            Some(PathBuf::from("saves"))
        );
        assert_eq!(
            data_dir(Platform::Linux, &home, None),
            Some(PathBuf::from("/test-user").join(".local/share/rimedelve"))
        );
        let xdg = env(&[
            ("HOME", "/test-user"),
            ("XDG_DATA_HOME", "/test-user/.data"),
        ]);
        assert_eq!(
            data_dir(Platform::Linux, &xdg, None),
            Some(PathBuf::from("/test-user/.data/rimedelve"))
        );
        let relative = env(&[("HOME", "/test-user"), ("XDG_DATA_HOME", "relative/dir")]);
        assert_eq!(
            data_dir(Platform::Linux, &relative, None),
            Some(PathBuf::from("/test-user/.local/share/rimedelve")),
            "a relative XDG_DATA_HOME is ignored, as the XDG specification says"
        );
        // The environment override beats the platform; the command line beats both.
        let over = env(&[("HOME", "/test-user"), ("RIMEDELVE_SAVE_DIR", "/tmp/saves")]);
        assert_eq!(
            data_dir(Platform::MacOs, &over, None),
            Some(PathBuf::from("/tmp/saves"))
        );
        assert_eq!(
            data_dir(Platform::MacOs, &over, Some("/elsewhere")),
            Some(PathBuf::from("/elsewhere"))
        );
        // Empty values are unset, and nothing at all is `None`.
        let empty = env(&[("HOME", ""), ("RIMEDELVE_SAVE_DIR", "")]);
        assert_eq!(data_dir(Platform::MacOs, &empty, Some("")), None);
        assert_eq!(data_dir(Platform::Windows, &EnvVars::default(), None), None);
    }

    /// A directory under the system temporary directory, removed by exact path on drop.
    struct TmpDir(PathBuf);

    impl TmpDir {
        fn new(tag: &str) -> TmpDir {
            let dir = std::env::temp_dir()
                .join(format!("rimedelve-save-test-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("creates the temporary directory");
            TmpDir(dir)
        }
    }

    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_real_file_system_writes_reads_backs_up_and_locks() {
        let tmp = TmpDir::new("real");
        let mut store = NativeStore::open(&tmp.0).expect("opens");
        assert_eq!(store.read("slot-1"), Ok(None));
        write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)).expect("second");
        let slot = tmp.0.join("saves/slot-1.rdsave");
        assert_eq!(std::fs::read_to_string(&slot).expect("file"), doc(2, "b"));
        assert_eq!(
            std::fs::read_to_string(tmp.0.join("saves/slot-1.rdsave.bak")).expect("bak"),
            doc(1, "a")
        );
        assert!(!tmp.0.join("saves/slot-1.rdsave.tmp").exists());
        assert_eq!(store.keys(), Ok(vec!["slot-1".to_string()]));
        // Damaged bytes (not UTF-8) read as damaged text, not as an I/O error.
        std::fs::write(&slot, [b'f', 0xff, 0xfe]).expect("damages");
        let text = store.read("slot-1").expect("reads").expect("present");
        assert!(!rimedelve_save::is_sound(&text));
        // A second store in the same directory cannot write a slot the first one owns.
        let mut other = NativeStore::open(&tmp.0).expect("opens");
        assert_eq!(
            write_completed(&mut other, "slot-1", &doc(2, "x"), None),
            Err(StoreError::Locked)
        );
        // Settings go beside the saves directory and are another lock.
        assert_eq!(
            write_completed(&mut other, "settings", &doc(1, "s"), None),
            Ok(1)
        );
        assert!(tmp.0.join("settings.rdcfg").exists());
        // On the platforms with a directory sync, the write did not warn.
        assert_eq!(store.warnings().is_empty(), cfg!(unix));
        // A fresh start (after the first store is gone) takes the slot over.
        drop(store);
        let mut third = NativeStore::open(&tmp.0).expect("opens");
        let seen = third.read("slot-1").expect("reads").expect("present");
        assert_eq!(
            rimedelve_save::peek_revision(&seen),
            None,
            "a damaged header has no revision"
        );
        write_completed(&mut third, "slot-1", &doc(5, "again"), None)
            .expect("takes over a damaged slot");
        assert_eq!(
            std::fs::read(tmp.0.join("saves/slot-1.rdsave.corrupt"))
                .expect("the damaged file is kept"),
            vec![b'f', 0xff, 0xfe],
            "byte for byte"
        );
        assert_eq!(
            std::fs::read_to_string(&slot).expect("file"),
            doc(5, "again")
        );
    }
}
