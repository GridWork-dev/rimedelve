//! The settings document: round trips, unknown things surviving, newer sections, the missing file,
//! backups and the write session.

// Helpers outside a `#[test]` function are not covered by clippy.toml's test allowance.
#![allow(clippy::expect_used)]

use rimedelve_save::codec::Line;
use rimedelve_save::envelope::{Document, Kind, Meta, Section, peek_revision, read, write};
use rimedelve_save::settings::{
    Settings, SettingsNote, SettingsSession, UiScale, from_text, meta_for,
};
use rimedelve_save::store::{Key, MemStore, Store, StoreError};

fn line(text: &str) -> Line {
    Line::new(text).expect("line")
}

fn settings_doc(counter: u64, sections: Vec<Section>) -> String {
    write(&Document {
        kind: Kind::Settings,
        meta: meta_for("test", counter),
        blocks: vec![rimedelve_save::Block::new("settings", 1, vec![], sections)],
    })
    .expect("writes")
}

fn sample() -> Settings {
    let mut s = Settings::default();
    s.set_binding("move-up", &["KeyW", "ArrowUp"])
        .expect("binds");
    s.set_binding("open-menu", &[]).expect("unbinds");
    s.set_binding("zoom-in", &["Equal"]).expect("binds");
    s.set_ui_scale(UiScale::Fixed(2)).expect("scale");
    s.set_locale("xx").expect("locale");
    s
}

fn scale(n: u8) -> impl FnOnce(&mut Settings) -> Result<(), rimedelve_save::SaveError> {
    move |settings| {
        settings.set_ui_scale(if n == 0 {
            UiScale::Auto
        } else {
            UiScale::Fixed(n)
        })
    }
}

#[test]
fn settings_round_trip_and_the_bytes_are_canonical() {
    let s = sample();
    let text = s.to_text(meta_for("0.9.0", 4)).expect("writes");
    let loaded = from_text(&text).expect("reads");
    assert_eq!(loaded.settings, s);
    assert!(loaded.notes.is_empty());
    assert_eq!(
        loaded
            .settings
            .to_text(meta_for("0.9.0", 4))
            .expect("writes"),
        text
    );
    assert!(
        text.contains("  section keys v1\n    bind move-up KeyW,ArrowUp\n    bind open-menu -\n")
    );
    assert!(text.contains("    scale 2\n    locale xx\n"));
    assert_eq!(peek_revision(&text), Some(4));
    // Defaults round trip too.
    let d = Settings::default();
    assert_eq!(
        from_text(&d.to_text(meta_for("x", 1)).expect("writes"))
            .expect("reads")
            .settings,
        d
    );
}

#[test]
fn unknown_actions_keys_and_sections_survive_a_save() {
    let text = settings_doc(
        1,
        vec![
            Section::new(
                "keys",
                1,
                vec![
                    line("bind future-action KeyZ,SomeNewKey"),
                    line("bind move-up KeyW"),
                ],
            ),
            Section::new(
                "audio",
                1,
                vec![
                    line("volume master 5"),
                    line("volume cinema 9"),
                    line("mute no"),
                ],
            ),
            Section::new("stats", 3, vec![line("played 42")]),
        ],
    );
    let loaded = from_text(&text).expect("reads");
    assert_eq!(
        loaded.settings.binding("future-action"),
        Some(&["KeyZ".to_string(), "SomeNewKey".to_string()][..])
    );
    let legacy_audio = loaded
        .settings
        .kept_sections()
        .find(|section| section.name == "audio");
    assert_eq!(
        legacy_audio
            .expect("the old audio section is kept")
            .lines
            .len(),
        3
    );
    assert!(loaded.notes.contains(&SettingsNote::UnknownSection {
        section: "stats".to_string()
    }));

    let again = loaded
        .settings
        .to_text(meta_for("test", 2))
        .expect("writes");
    let back = from_text(&again).expect("reads");
    assert_eq!(back.settings, loaded.settings);
    let raw = read(&again).expect("reads");
    let block = raw.block("settings").expect("block");
    let stats = block.section("stats").expect("the unknown section is kept");
    assert_eq!(
        (stats.version, stats.lines.clone()),
        (3, vec![line("played 42")])
    );
}

#[test]
fn a_settings_section_from_a_newer_version_is_ignored_with_defaults_and_kept_on_save() {
    let text = settings_doc(
        1,
        vec![
            Section::new("keys", 1, vec![line("bind move-up KeyI")]),
            Section::new("ui", 2, vec![line("scale relative"), line("locale xx")]),
        ],
    );
    let loaded = from_text(&text).expect("reads");
    assert_eq!(
        loaded.settings.binding("move-up"),
        Some(&["KeyI".to_string()][..]),
        "the other sections load"
    );
    assert_eq!(loaded.settings.ui_scale(), UiScale::Auto);
    assert!(loaded.notes.contains(&SettingsNote::NewerSection {
        section: "ui".to_string(),
        found: 2
    }));

    // Saved again, the newer section is written back unchanged.
    let again = loaded
        .settings
        .to_text(meta_for("test", 2))
        .expect("writes");
    let raw = read(&again).expect("reads");
    let ui = raw
        .block("settings")
        .and_then(|b| b.section("ui"))
        .expect("ui kept");
    assert_eq!(ui.version, 2);
    assert_eq!(ui.lines, vec![line("scale relative"), line("locale xx")]);

    // A deliberate change to that area in this build replaces it.
    let mut changed = loaded.settings.clone();
    changed.set_ui_scale(UiScale::Fixed(1)).expect("scale");
    let replaced = read(&changed.to_text(meta_for("test", 3)).expect("writes")).expect("reads");
    let ui = replaced
        .block("settings")
        .and_then(|b| b.section("ui"))
        .expect("ui");
    assert_eq!(ui.version, 1);
    assert!(ui.lines.contains(&line("scale 1")));
}

#[test]
fn a_bad_section_costs_only_that_section() {
    let text = settings_doc(
        1,
        vec![
            Section::new(
                "keys",
                1,
                vec![line("bind move-up KeyW"), line("bind move-up KeyI")],
            ),
            Section::new("ui", 1, vec![line("scale 0"), line("locale xx")]),
        ],
    );
    let loaded = from_text(&text).expect("reads");
    assert_eq!(loaded.settings, Settings::default());
    let bad: Vec<&str> = loaded
        .notes
        .iter()
        .filter_map(|n| match n {
            SettingsNote::BadSection { section, .. } => Some(section.as_str()),
            _ => None,
        })
        .collect();
    // The writer sorts sections by name, and the reader keeps the order it read.
    assert_eq!(bad, vec!["keys", "ui"]);
}

#[test]
fn setters_refuse_what_the_format_cannot_hold() {
    let mut s = Settings::default();
    assert!(s.set_binding("two words", &["KeyW"]).is_err());
    assert!(s.set_binding("move", &["Key,W"]).is_err());
    assert!(s.set_binding("a=b", &["KeyW"]).is_err());
    assert!(s.set_ui_scale(UiScale::Fixed(0)).is_err());
    assert!(s.set_locale("").is_err());
    assert_eq!(s, Settings::default(), "a refused change changes nothing");
}

#[test]
fn a_missing_settings_file_gives_defaults_and_creates_nothing_until_a_change() {
    let mut store = MemStore::new();
    let mut session = SettingsSession::open(&store, "0.9.0");
    assert_eq!(session.settings(), &Settings::default());
    assert!(session.notes().is_empty());
    assert_eq!(store.kv().set_calls, 0);
    assert_eq!(store.keys(), Ok(vec![]), "opening created nothing");
    assert_eq!(session.poll(&mut store), None);

    session.change(&mut store, scale(1)).expect("changes");
    assert_eq!(session.poll(&mut store), Some(Ok(())));
    assert_eq!(store.kv().set_calls, 1);
    assert_eq!(store.keys(), Ok(vec!["settings".to_string()]));
    let stored = store.read("settings").expect("reads").expect("present");
    assert_eq!(peek_revision(&stored), Some(1));
    assert_eq!(
        from_text(&stored).expect("reads").settings.ui_scale(),
        UiScale::Fixed(1)
    );
    assert_eq!(session.revision(), Some(1));

    // A second session sees it and counts on from there.
    let mut again = SettingsSession::open(&store, "0.9.0");
    assert_eq!(again.settings().ui_scale(), UiScale::Fixed(1));
    again.change(&mut store, scale(0)).expect("changes");
    assert_eq!(again.poll(&mut store), Some(Ok(())));
    let stored = store.read("settings").expect("reads").expect("present");
    assert_eq!(peek_revision(&stored), Some(2));
}

#[test]
fn changes_made_while_a_write_is_queued_coalesce_into_one_next_write() {
    let mut store = MemStore::deferred();
    let mut session = SettingsSession::open(&store, "0.9.0");
    for v in [1u8, 2, 3, 4, 5] {
        session.change(&mut store, scale(v)).expect("changes");
    }
    assert_eq!(
        store.queued(),
        1,
        "one write in flight, the rest wait for it"
    );
    assert!(session.is_pending() && session.is_dirty());
    assert!(store.complete_next());
    assert_eq!(session.poll(&mut store), Some(Ok(())));
    assert_eq!(store.queued(), 1, "the newest state goes out next");
    assert!(store.complete_next());
    assert_eq!(session.poll(&mut store), Some(Ok(())));
    assert!(!session.is_pending() && !session.is_dirty());
    let stored =
        from_text(&store.read("settings").expect("reads").expect("present")).expect("reads");
    assert_eq!(stored.settings.ui_scale(), UiScale::Fixed(5));
    assert_eq!(store.kv().set_calls, 2, "five changes, two writes");
}

#[test]
fn a_failed_write_keeps_the_change_for_a_retry_and_a_stale_one_reloads() {
    let mut store = MemStore::new();
    store.kv_mut().fail_set.push((1, StoreError::Quota));
    let mut session = SettingsSession::open(&store, "0.9.0");
    session.change(&mut store, scale(1)).expect("changes");
    assert_eq!(session.poll(&mut store), Some(Err(StoreError::Quota)));
    assert!(session.is_dirty(), "the change is waiting for a retry");
    assert_eq!(
        session.settings().ui_scale(),
        UiScale::Fixed(1),
        "in memory it holds"
    );
    session.retry(&mut store).expect("retries");
    assert_eq!(session.poll(&mut store), Some(Ok(())));
    assert!(!session.is_dirty());

    // Another writer changed the settings after this session opened.
    let mut other = SettingsSession::open(&store, "0.9.0");
    other.change(&mut store, scale(0)).expect("changes");
    assert_eq!(other.poll(&mut store), Some(Ok(())));
    session
        .change(&mut store, |s| s.set_locale("yy"))
        .expect("changes");
    assert!(matches!(
        session.poll(&mut store),
        Some(Err(StoreError::Stale { .. }))
    ));
    session.reload(&store);
    assert_eq!(
        session.settings().locale(),
        "en",
        "the other writer's settings won"
    );
    assert_eq!(session.settings().ui_scale(), UiScale::Auto);
}

#[test]
fn a_damaged_current_document_falls_back_to_the_backup() {
    let mut store = MemStore::new();
    let mut session = SettingsSession::open(&store, "0.9.0");
    session.change(&mut store, scale(2)).expect("changes");
    session.poll(&mut store);
    session.change(&mut store, scale(9)).expect("changes");
    session.poll(&mut store);

    let key = Key::Settings.web_name();
    let stored = store.kv().entries.get(&key).cloned().expect("stored");
    store
        .kv_mut()
        .entries
        .insert(key.clone(), stored.replacen("scale 9", "scale 8", 1));

    let reopened = SettingsSession::open(&store, "0.9.0");
    assert_eq!(
        reopened.settings().ui_scale(),
        UiScale::Fixed(2),
        "the previous generation"
    );
    assert!(matches!(
        reopened.notes().last(),
        Some(SettingsNote::FellBackToBackup(_))
    ));

    // Writing over a damaged current counts on from the highest counter seen.
    let mut reopened = reopened;
    reopened.change(&mut store, scale(1)).expect("changes");
    assert_eq!(reopened.poll(&mut store), Some(Ok(())));
    let stored = store.read("settings").expect("reads").expect("present");
    assert_eq!(peek_revision(&stored), Some(3));
    assert!(
        from_text(
            &store
                .read_backup("settings")
                .expect("reads")
                .expect("backup")
        )
        .is_ok(),
        "the good backup is still there"
    );
}

#[test]
fn damage_with_no_backup_or_a_denied_store_gives_defaults_and_says_so() {
    let mut store = MemStore::new();
    // Planted as stored text (a store refuses to write a header that does not read).
    store.kv_mut().entries.insert(
        Key::Settings.web_name(),
        "rimedelve-save 1\nkind settings\ngarbage\n".to_string(),
    );
    let session = SettingsSession::open(&store, "0.9.0");
    assert_eq!(session.settings(), &Settings::default());
    assert!(matches!(
        session.notes().last(),
        Some(SettingsNote::Damaged(_))
    ));

    let mut denied = MemStore::new();
    denied.kv_mut().denied = true;
    let session = SettingsSession::open(&denied, "0.9.0");
    assert_eq!(session.settings(), &Settings::default());
    assert_eq!(
        session.notes(),
        &[SettingsNote::StoreUnavailable(StoreError::Denied)]
    );
}

#[test]
fn a_damaged_document_is_copied_to_corrupt_before_the_first_write_over_it() {
    // Damaged data is never lost silently: a current document that does not read is copied whole to
    // a `:corrupt` value before a write replaces it.
    let damaged = "rimedelve-save 1\nkind settings\ngarbage\n";
    let mut store = MemStore::new();
    store
        .kv_mut()
        .entries
        .insert(Key::Settings.web_name(), damaged.to_string());
    let mut session = SettingsSession::open(&store, "0.9.0");
    assert!(matches!(
        session.notes().last(),
        Some(SettingsNote::Damaged(_))
    ));
    let corrupt = format!("{}:corrupt", Key::Settings.web_name());
    assert!(
        !store.kv().entries.contains_key(&corrupt),
        "opening writes nothing"
    );
    session.change(&mut store, scale(1)).expect("changes");
    assert_eq!(session.poll(&mut store), Some(Ok(())));
    assert_eq!(
        store.kv().entries.get(&corrupt).map(String::as_str),
        Some(damaged),
        "the damaged bytes are kept as they were"
    );
    // The new document reads, and the copy is not a key of the store (it is not listed).
    let reopened = SettingsSession::open(&store, "0.9.0");
    assert_eq!(reopened.settings().ui_scale(), UiScale::Fixed(1));
    assert_eq!(store.keys().expect("keys"), vec!["settings".to_string()]);
    // A later write over a good document leaves the copy alone.
    let mut reopened = reopened;
    reopened.change(&mut store, scale(0)).expect("changes");
    assert_eq!(reopened.poll(&mut store), Some(Ok(())));
    assert_eq!(
        store.kv().entries.get(&corrupt).map(String::as_str),
        Some(damaged)
    );

    // If the copy cannot be made the write does not happen, and the damaged bytes stay.
    let mut full = MemStore::new();
    full.kv_mut()
        .entries
        .insert(Key::Settings.web_name(), damaged.to_string());
    let mut session = SettingsSession::open(&full, "0.9.0");
    full.kv_mut().quota_bytes = Some(damaged.len() + Key::Settings.web_name().len() + 8);
    session.change(&mut full, scale(1)).expect("accepted");
    assert!(matches!(session.poll(&mut full), Some(Err(_))));
    assert_eq!(
        full.kv()
            .entries
            .get(&Key::Settings.web_name())
            .map(String::as_str),
        Some(damaged)
    );
}

#[test]
fn a_newer_file_makes_the_session_read_only_and_its_bytes_survive_any_number_of_changes() {
    // A newer container, and a newer settings block in a container this build reads.
    let newer_container =
        settings_doc(1, vec![]).replacen("rimedelve-save 1", "rimedelve-save 2", 1);
    let newer_block = write(&Document {
        kind: Kind::Settings,
        meta: meta_for("future", 4),
        blocks: vec![rimedelve_save::Block::new(
            "settings",
            2,
            vec![],
            vec![Section::new("ui", 1, vec![line("scale 2")])],
        )],
    })
    .expect("writes");
    for newer in [newer_container, newer_block] {
        let mut store = MemStore::new();
        store
            .kv_mut()
            .entries
            .insert(Key::Settings.web_name(), newer.clone());
        let mut session = SettingsSession::open(&store, "0.9.0");
        assert_eq!(session.settings(), &Settings::default());
        assert!(matches!(
            session.notes().last(),
            Some(SettingsNote::NewerFile(_))
        ));
        assert!(session.read_only().is_some());
        // Two changes: each is a typed error, nothing is written, nothing is dirty.
        for _ in 0..2 {
            assert!(session.change(&mut store, scale(1)).is_err());
        }
        assert!(session.retry(&mut store).is_err());
        assert!(!session.is_dirty() && !session.is_pending());
        assert_eq!(store.kv().set_calls, 0);
        assert_eq!(
            store.kv().entries.get(&Key::Settings.web_name()),
            Some(&newer),
            "the newer bytes are untouched"
        );
        assert_eq!(session.settings(), &Settings::default());
    }
}

#[test]
fn a_refused_setter_marks_nothing_dirty_and_writes_nothing() {
    let mut store = MemStore::new();
    let mut session = SettingsSession::open(&store, "0.9.0");
    assert!(session.change(&mut store, |s| s.set_locale("")).is_err());
    assert!(
        session
            .change(&mut store, |s| s.set_ui_scale(UiScale::Fixed(0)))
            .is_err()
    );
    assert!(!session.is_dirty() && !session.is_pending());
    assert_eq!(store.kv().set_calls, 0);
    assert_eq!(session.settings(), &Settings::default());
}

#[test]
fn the_write_counter_is_checked_and_a_backup_counts_only_when_it_validates() {
    // A stored document at the top of the counter: the next write cannot advance.
    let mut store = MemStore::new();
    let top = settings_doc(u64::MAX, vec![]);
    store
        .kv_mut()
        .entries
        .insert(Key::Settings.web_name(), top.clone());
    let mut session = SettingsSession::open(&store, "0.9.0");
    assert!(session.change(&mut store, scale(1)).is_err());
    assert_eq!(store.kv().set_calls, 0);

    // A damaged current whose backup is damaged too: the backup's high counter is not adopted.
    let mut store = MemStore::new();
    let damaged_backup = settings_doc(900, vec![Section::new("ui", 1, vec![line("scale auto")])])
        .replacen("scale auto", "scale fail", 1);
    let current = settings_doc(5, vec![]).replacen("settings v1", "settings v2", 1);
    store.kv_mut().entries.insert(
        Key::Settings.web_name(),
        format!(
            "{current}{}\n{damaged_backup}",
            rimedelve_save::store::GENERATION_MARKER
        ),
    );
    let mut session = SettingsSession::open(&store, "0.9.0");
    session.change(&mut store, scale(1)).expect("changes");
    assert_eq!(session.poll(&mut store), Some(Ok(())));
    let stored = store.read("settings").expect("reads").expect("present");
    assert_eq!(
        peek_revision(&stored),
        Some(6),
        "from the current's own counter"
    );
}

#[test]
fn an_unusable_settings_generation_never_rotates_over_a_usable_one() {
    let mut store = MemStore::new();
    let mut session = SettingsSession::open(&store, "0.9.0");
    session.change(&mut store, scale(2)).expect("a");
    session.poll(&mut store);
    session.change(&mut store, scale(4)).expect("b");
    session.poll(&mut store);
    // Cut the current document short after its meta line, as a crash could.
    let key = Key::Settings.web_name();
    let stored = store.kv().entries.get(&key).cloned().expect("stored");
    let (current, rest) = stored
        .split_once("~~previous-generation~~\n")
        .expect("two generations");
    let header: String = current.lines().take(3).map(|l| format!("{l}\n")).collect();
    store.kv_mut().entries.insert(
        key.clone(),
        format!("{header}~~previous-generation~~\n{rest}"),
    );
    let mut reopened = SettingsSession::open(&store, "0.9.0");
    assert_eq!(
        reopened.settings().ui_scale(),
        UiScale::Fixed(2),
        "the backup"
    );
    reopened.change(&mut store, scale(1)).expect("c");
    assert_eq!(reopened.poll(&mut store), Some(Ok(())));
    let backup = store
        .read_backup("settings")
        .expect("reads")
        .expect("backup");
    assert_eq!(
        from_text(&backup).expect("reads").settings.ui_scale(),
        UiScale::Fixed(2),
        "the usable backup stays; the cut-short header did not replace it"
    );
}

#[test]
fn a_campaign_document_is_not_settings() {
    let text = write(&Document {
        kind: Kind::Campaign,
        meta: Meta::default(),
        blocks: vec![],
    })
    .expect("writes");
    assert!(from_text(&text).is_err());
}

#[test]
fn the_original_settings_document_still_loads() {
    let text = include_str!("../../../tests/saves/v1-settings.save");
    let loaded = from_text(text).expect("reads the original settings file");
    assert_eq!(peek_revision(text), Some(1));
    assert_eq!(loaded.settings.locale(), "en");
    assert_eq!(loaded.settings.ui_scale(), UiScale::Auto);
    assert_eq!(
        loaded.settings.binding("move-north"),
        Some(&["KeyW".to_string(), "ArrowUp".to_string()][..])
    );
}
