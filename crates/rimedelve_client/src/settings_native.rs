//! The window's settings: the settings document of the player's data directory, read when the
//! window opens and written when a panel changes something.
//!
//! The store is the native one (`store_native`): one file, written atomically with a backup, and
//! never replaced when it comes from a newer build (the session is then read-only and every change
//! is refused). When the data directory cannot be found or opened the window still runs, on
//! settings kept in memory for the session, and says so once on stderr. A run that is not for a
//! player (`--frames`) never touches the disk: [`in_memory`].
//!
//! [`in_memory`]: NativeSettings::in_memory

use crate::store_native::{EnvVars, NativeStore, Platform, data_dir};
use rimedelve_save::settings::{Settings, SettingsSession};
use rimedelve_save::store::{MemStore, Store};

/// The player's settings and where they are kept.
pub struct NativeSettings {
    store: Box<dyn Store>,
    session: SettingsSession,
}

impl NativeSettings {
    /// The settings of the player's data directory (`RIMEDELVE_SAVE_DIR`, else the platform's own
    /// place). The window opens on defaults, and the player's changes live for the session, when
    /// there is no place to keep them.
    pub fn open() -> NativeSettings {
        let dir = data_dir(Platform::current(), &EnvVars::from_process(), None);
        let store: Box<dyn Store> = match dir.map(NativeStore::open) {
            Some(Ok(store)) => Box::new(store),
            Some(Err(e)) => {
                eprintln!("settings: cannot open the data directory ({e}); keeping them in memory");
                Box::new(MemStore::new())
            }
            None => {
                eprintln!("settings: no data directory found; keeping them in memory");
                Box::new(MemStore::new())
            }
        };
        NativeSettings::over(store)
    }

    /// Settings kept in memory only, for a run that must not touch the disk.
    pub fn in_memory() -> NativeSettings {
        NativeSettings::over(Box::new(MemStore::new()))
    }

    fn over(store: Box<dyn Store>) -> NativeSettings {
        let session = SettingsSession::open(store.as_ref(), env!("CARGO_PKG_VERSION"));
        NativeSettings { store, session }
    }

    /// What the player set.
    pub fn settings(&self) -> &Settings {
        self.session.settings()
    }

    /// The session and the store, for a change ([`crate::ui_input::UiSession::apply_settings`]).
    pub fn parts(&mut self) -> (&mut SettingsSession, &mut dyn Store) {
        (&mut self.session, self.store.as_mut())
    }

    /// Takes the completion of the last write (a native store completes inside the call): `None`
    /// when it was stored or none was waiting, the reason when it failed.
    pub fn poll(&mut self) -> Option<String> {
        match self.session.poll(self.store.as_mut()) {
            Some(Err(e)) => Some(e.to_string()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_save::settings::UiScale;
    use rimedelve_ui::input::{SettingsIntent, Step};

    #[test]
    fn an_in_memory_session_takes_a_change_and_completes_it() {
        let mut settings = NativeSettings::in_memory();
        assert_eq!(settings.settings(), &Settings::default());
        let (session, store) = settings.parts();
        let mut controls = crate::settings_ctl::Controls::new(session.settings());
        controls.set_text_size_max(3);
        let done = controls.apply(SettingsIntent::TextSize(Step::Up), session, store);
        assert!(done.error.is_none());
        assert_eq!(settings.poll(), None, "stored");
        assert_eq!(settings.settings().ui_scale(), UiScale::Fixed(1));
    }

    #[test]
    fn a_directory_with_saved_settings_is_read_and_written_back() {
        let dir =
            std::env::temp_dir().join(format!("rimedelve-settings-ctl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        let store = NativeStore::open(&dir).expect("opens");
        let mut native = NativeSettings::over(Box::new(store));
        {
            let (session, store) = native.parts();
            let mut controls = crate::settings_ctl::Controls::new(session.settings());
            controls.set_text_size_max(3);
            controls.apply(SettingsIntent::TextSize(Step::Up), session, store);
        }
        assert_eq!(native.poll(), None);
        drop(native);
        let again = NativeSettings::over(Box::new(NativeStore::open(&dir).expect("opens")));
        assert_eq!(
            again.settings().ui_scale(),
            UiScale::Fixed(1),
            "the change came back from the file"
        );
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A settings file that cannot be used is kept as `settings.rdcfg.corrupt` when the first write
    /// of the session replaces it, so the player's file is never lost to a change made over
    /// defaults. Through the client's own path: open, change, look at the disk.
    #[test]
    fn a_damaged_settings_file_is_kept_as_corrupt_before_the_first_change_writes_over_it() {
        let dir =
            std::env::temp_dir().join(format!("rimedelve-settings-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        let damaged: &[u8] = b"this was never a settings document\n\x00\xff garbage";
        let main = dir.join("settings.rdcfg");
        std::fs::write(&main, damaged).expect("writes the damaged file");
        let mut native = NativeSettings::over(Box::new(NativeStore::open(&dir).expect("opens")));
        assert_eq!(
            native.settings(),
            &Settings::default(),
            "defaults to open on"
        );
        {
            let (session, store) = native.parts();
            let mut controls = crate::settings_ctl::Controls::new(session.settings());
            controls.set_text_size_max(3);
            let done = controls.apply(SettingsIntent::TextSize(Step::Up), session, store);
            assert!(done.error.is_none(), "the change is stored");
        }
        assert_eq!(native.poll(), None);
        assert_eq!(
            std::fs::read(dir.join("settings.rdcfg.corrupt"))
                .ok()
                .as_deref(),
            Some(damaged),
            "the damaged bytes are kept as they were"
        );
        assert_ne!(
            std::fs::read(&main).ok().as_deref(),
            Some(damaged),
            "and the file now holds the change"
        );
        drop(native);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
