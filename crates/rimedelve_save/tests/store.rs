//! The Store trait over `MemStore`: generations, faults, size limits, revisions and the deferred
//! completion the browser store has.

// Helpers outside a `#[test]` function are not covered by clippy.toml's test allowance.
#![allow(clippy::expect_used)]

use RegisterEntry::{Live, Removed};
use rimedelve_save::codec::Line;
use rimedelve_save::envelope::{Block, Document, Kind, Meta, Section, peek_revision, write};
use rimedelve_save::store::{
    Class, GENERATION_MARKER, Key, KvStorage, MemKv, MemStore, RegisterEntry, RemovalPlan,
    SlotValues, Store, StoreError, classify, join_generations, remove_completed, split_generations,
    write_completed,
};

/// A sound campaign-kind document at `counter`, with `tag` in a section so two differ.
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

#[test]
fn keys_parse_and_map_to_both_backends_names() {
    assert_eq!(Key::parse("slot-1"), Ok(Key::Slot(1)));
    assert_eq!(Key::parse("slot-3:dropped"), Ok(Key::Dropped(3)));
    assert_eq!(Key::parse("settings"), Ok(Key::Settings));
    for bad in [
        "slot-0",
        "slot-4",
        "slot-01",
        "slot-",
        "slot-1:dropped:x",
        "Settings",
        "../x",
        "",
    ] {
        assert!(
            matches!(Key::parse(bad), Err(StoreError::BadKey(_))),
            "{bad}"
        );
    }
    assert_eq!(Key::Slot(2).web_name(), "rimedelve:save:slot-2");
    assert_eq!(Key::Dropped(2).web_name(), "rimedelve:save:slot-2:dropped");
    assert_eq!(Key::Settings.web_name(), "rimedelve:settings");
    for key in [Key::Slot(1), Key::Dropped(3), Key::Settings] {
        assert_eq!(Key::from_web_name(&key.web_name()), Some(key));
        assert_eq!(Key::parse(&key.name()), Ok(key));
    }
    assert_eq!(Key::from_web_name("rimedelve:save:slot-9"), None);
    assert_eq!(Key::from_web_name("something-else"), None);
}

#[test]
fn generations_join_and_split() {
    let a = doc(1, "a");
    let b = doc(2, "b");
    let joined = join_generations(&b, Some(&a));
    assert_eq!(split_generations(&joined).current, b);
    assert_eq!(
        split_generations(&joined).previous.as_deref(),
        Some(a.as_str())
    );
    assert_eq!(split_generations(&b).previous, None);
    assert!(joined.lines().any(|l| l == GENERATION_MARKER));
    // The marker cannot occur in a canonical document.
    assert!(!a.lines().any(|l| l == GENERATION_MARKER));
}

#[test]
fn a_write_keeps_the_previous_file_as_the_backup() {
    let mut store = MemStore::new();
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(1, "first"), None),
        Ok(1)
    );
    assert_eq!(store.read_backup("slot-1"), Ok(None));
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(2, "second"), Some(1)),
        Ok(2)
    );
    assert_eq!(store.read("slot-1"), Ok(Some(doc(2, "second"))));
    assert_eq!(store.read_backup("slot-1"), Ok(Some(doc(1, "first"))));
    // A third write pushes the first out: two generations, no more.
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(3, "third"), Some(2)),
        Ok(3)
    );
    assert_eq!(store.read_backup("slot-1"), Ok(Some(doc(2, "second"))));
    assert_eq!(store.keys(), Ok(vec!["slot-1".to_string()]));
    // A dropped journal is one generation.
    assert_eq!(
        write_completed(&mut store, "slot-1:dropped", &doc(1, "j1"), None),
        Ok(1)
    );
    assert_eq!(
        write_completed(&mut store, "slot-1:dropped", &doc(2, "j2"), Some(1)),
        Ok(2)
    );
    assert_eq!(store.read_backup("slot-1:dropped"), Ok(None));
    assert_eq!(
        store.keys(),
        Ok(vec!["slot-1".to_string(), "slot-1:dropped".to_string()])
    );
    remove_completed(&mut store, "slot-1").expect("removes");
    assert_eq!(store.read("slot-1"), Ok(None));
    assert_eq!(store.read_backup("slot-1"), Ok(None));
}

#[test]
fn a_damaged_current_never_replaces_the_good_backup() {
    let mut store = MemStore::new();
    write_completed(&mut store, "slot-2", &doc(1, "good"), None).expect("first");
    write_completed(&mut store, "slot-2", &doc(2, "better"), Some(1)).expect("second");
    // The current generation is damaged on disk (a flipped byte inside its block).
    let key = Key::Slot(2).web_name();
    let stored = store.kv().entries.get(&key).cloned().expect("stored");
    let damaged = stored.replacen("tag better", "tag bettex", 1);
    assert_ne!(damaged, stored);
    store.kv_mut().entries.insert(key, damaged);
    // The next write must not push the damaged file in as the backup.
    write_completed(&mut store, "slot-2", &doc(3, "next"), Some(2)).expect("third");
    assert_eq!(store.read("slot-2"), Ok(Some(doc(3, "next"))));
    assert_eq!(
        store.read_backup("slot-2"),
        Ok(Some(doc(1, "good"))),
        "the good backup stays"
    );
}

#[test]
fn a_slot_is_one_key_and_one_set_replaces_both_generations() {
    let mut store = MemStore::new();
    write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
    write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)).expect("second");
    let kv = store.kv();
    assert_eq!(kv.set_calls, 2, "one set per write");
    assert!(
        kv.set_keys.iter().all(|k| k == "rimedelve:save:slot-1"),
        "no temporary key: {:?}",
        kv.set_keys
    );
    assert_eq!(kv.entries.len(), 1);
}

#[test]
fn a_failed_write_leaves_the_slot_readable() {
    let mut store = MemStore::new();
    write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
    // Fail the next set (the second call overall) with an I/O error.
    store
        .kv_mut()
        .fail_set
        .push((2, StoreError::Io("disk on fire".to_string())));
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)),
        Err(StoreError::Io("disk on fire".to_string()))
    );
    assert_eq!(store.read("slot-1"), Ok(Some(doc(1, "a"))));
    assert_eq!(store.read_backup("slot-1"), Ok(None));
    // And the next attempt, from the same revision, goes through.
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)),
        Ok(2)
    );
}

#[test]
fn a_quota_error_is_a_typed_error_and_the_slot_is_unchanged() {
    let mut store = MemStore::new();
    write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
    let used: usize = store
        .kv()
        .entries
        .iter()
        .map(|(k, v)| k.len() + v.len())
        .sum();
    store.kv_mut().quota_bytes = Some(used + 10); // no room for a second generation
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)),
        Err(StoreError::Quota)
    );
    assert_eq!(store.read("slot-1"), Ok(Some(doc(1, "a"))));
    // Once space exists the same write succeeds.
    store.kv_mut().quota_bytes = None;
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(2, "b"), Some(1)),
        Ok(2)
    );
}

#[test]
fn a_denied_storage_is_a_typed_error_everywhere() {
    let mut store = MemStore::new();
    store.kv_mut().denied = true;
    assert_eq!(store.read("slot-1"), Err(StoreError::Denied));
    assert_eq!(store.read_backup("slot-1"), Err(StoreError::Denied));
    assert_eq!(store.keys(), Err(StoreError::Denied));
    assert_eq!(
        write_completed(&mut store, "slot-1", &doc(1, "a"), None),
        Err(StoreError::Denied)
    );
    assert_eq!(
        remove_completed(&mut store, "slot-1"),
        Err(StoreError::Denied)
    );
}

#[test]
fn the_revision_must_strictly_advance_and_a_header_that_does_not_read_is_refused() {
    let mut store = MemStore::new();
    write_completed(&mut store, "slot-1", &doc(5, "a"), None).expect("first");
    for new in [5, 4, 0] {
        assert_eq!(
            write_completed(&mut store, "slot-1", &doc(new, "b"), Some(5)),
            Err(StoreError::NotNewer { new, current: 5 })
        );
    }
    assert!(matches!(
        write_completed(&mut store, "slot-1", "garbage\n", Some(5)),
        Err(StoreError::BadText(_))
    ));
    assert_eq!(store.read("slot-1"), Ok(Some(doc(5, "a"))));
    assert_eq!(
        store.kv().set_calls,
        1,
        "nothing was written by the refusals"
    );
}

#[test]
fn a_header_alone_the_wrong_kind_and_a_damaged_block_are_unusable() {
    let good = doc(1, "good");
    assert_eq!(classify(Key::Slot(1), &good), Class::Usable);
    let header_only: String = good.lines().take(3).map(|l| format!("{l}\n")).collect();
    assert_eq!(classify(Key::Slot(1), &header_only), Class::Unusable);
    let wrong_kind = good.replacen("kind campaign", "kind settings", 1);
    assert_eq!(classify(Key::Slot(1), &wrong_kind), Class::Unusable);
    let damaged = good.replacen("tag good", "tag goox", 1);
    assert_eq!(classify(Key::Slot(1), &damaged), Class::Unusable);
    // A settings document is usable as settings, not as a slot.
    assert_eq!(classify(Key::Settings, &good), Class::Unusable);
    // A newer container is neither: it is kept.
    let newer = good.replacen("rimedelve-save 1", "rimedelve-save 2", 1);
    assert_eq!(classify(Key::Slot(1), &newer), Class::Newer);
}

#[test]
fn an_unusable_generation_never_rotates_over_a_usable_one() {
    let mut store = MemStore::new();
    write_completed(&mut store, "slot-1", &doc(1, "good"), None).expect("first");
    let header_only: String = doc(2, "x")
        .lines()
        .take(3)
        .map(|l| format!("{l}\n"))
        .collect();
    write_completed(&mut store, "slot-1", &header_only, Some(1)).expect("header only");
    assert_eq!(store.read_backup("slot-1"), Ok(Some(doc(1, "good"))));
    // The header-only file is now current; replacing it keeps the usable backup.
    write_completed(&mut store, "slot-1", &doc(3, "next"), Some(2)).expect("next");
    assert_eq!(store.read_backup("slot-1"), Ok(Some(doc(1, "good"))));
}

#[test]
fn a_file_from_a_newer_build_is_never_discarded() {
    let mut store = MemStore::new();
    let newer = doc(9, "future").replacen("rimedelve-save 1", "rimedelve-save 2", 1);
    store
        .kv_mut()
        .entries
        .insert(Key::Slot(1).web_name(), newer.clone());
    // No revision this build can read: the writer expects none.
    write_completed(&mut store, "slot-1", &doc(1, "mine"), None).expect("writes");
    assert_eq!(store.read_backup("slot-1"), Ok(Some(newer.clone())));
    // And an ordinary write after that does not push the newer backup out.
    write_completed(&mut store, "slot-1", &doc(2, "again"), Some(1)).expect("writes");
    assert_eq!(store.read("slot-1"), Ok(Some(doc(2, "again"))));
    assert_eq!(store.read_backup("slot-1"), Ok(Some(newer)));
}

#[test]
fn a_removal_is_queued_behind_the_lock_like_a_write_and_checks_the_revision() {
    let mut store = MemStore::deferred();
    let first = store.begin_write("slot-2", &doc(1, "a"), None);
    assert!(store.complete_next());
    assert_eq!(store.poll_write(first), Some(Ok(1)));
    let stale = store.begin_remove("slot-2", Some(7));
    let good = store.begin_remove("slot-2", Some(1));
    assert_eq!(store.poll_write(stale), None, "queued, not done");
    assert_eq!(store.queued(), 2);
    assert!(store.complete_next() && store.complete_next());
    assert_eq!(
        store.poll_write(stale),
        Some(Err(StoreError::Stale {
            expected: Some(7),
            found: Some(1)
        }))
    );
    assert_eq!(store.poll_write(good), Some(Ok(1)));
    assert_eq!(store.read("slot-2"), Ok(None));
    assert_eq!(store.keys(), Ok(vec![]));
}

#[test]
fn a_slot_over_the_size_limit_is_refused_before_writing() {
    let mut store = MemStore::new();
    let limit = Key::Slot(1).max_generation_bytes();
    let big = format!("rimedelve-save 1\n{}\n", "x".repeat(limit));
    assert!(matches!(
        write_completed(&mut store, "slot-1", &big, None),
        Err(StoreError::TooLarge { limit: l, .. }) if l == limit
    ));
    assert_eq!(
        store.kv().set_calls,
        0,
        "nothing was written, not even attempted"
    );
    // Settings have a smaller limit than a slot.
    assert!(Key::Settings.max_generation_bytes() < limit);
    let medium = format!(
        "rimedelve-save 1\n{}\n",
        "x".repeat(Key::Settings.max_generation_bytes())
    );
    assert!(matches!(
        write_completed(&mut store, "settings", &medium, None),
        Err(StoreError::TooLarge { .. })
    ));
}

#[test]
fn text_the_store_cannot_hold_is_refused() {
    let mut store = MemStore::new();
    let with_marker = format!("{}{GENERATION_MARKER}\nmore\n", doc(1, "a"));
    assert!(matches!(
        write_completed(&mut store, "slot-1", &with_marker, None),
        Err(StoreError::BadText(_))
    ));
    assert!(matches!(
        write_completed(&mut store, "slot-1", "no newline at the end", None),
        Err(StoreError::BadText(_))
    ));
    assert!(matches!(
        write_completed(&mut store, "slot-9", &doc(1, "a"), None),
        Err(StoreError::BadKey(_))
    ));
    assert_eq!(store.kv().set_calls, 0);
}

#[test]
fn two_writers_from_the_same_revision_the_stale_write_is_rejected_and_the_winner_survives() {
    // Two tabs read revision 1, then both write. Their writes queue behind one lock, so the
    // store sees them one after the other.
    let mut store = MemStore::deferred();
    let base = store.begin_write("slot-1", &doc(1, "base"), None);
    assert!(store.complete_next());
    assert_eq!(store.poll_write(base), Some(Ok(1)));

    let tab_a = store.begin_write("slot-1", &doc(2, "from-a"), Some(1));
    let tab_b = store.begin_write("slot-1", &doc(2, "from-b"), Some(1));
    assert_eq!(store.poll_write(tab_a), None, "queued writes are not done");
    assert_eq!(store.queued(), 2);
    assert!(store.complete_next());
    assert!(store.complete_next());
    assert!(!store.complete_next());
    assert_eq!(store.poll_write(tab_a), Some(Ok(2)));
    assert_eq!(
        store.poll_write(tab_b),
        Some(Err(StoreError::Stale {
            expected: Some(1),
            found: Some(2)
        })),
        "the loser is told it lost"
    );
    assert_eq!(
        store.read("slot-1"),
        Ok(Some(doc(2, "from-a"))),
        "the winner's bytes read back unchanged"
    );
    assert_eq!(
        store.poll_write(tab_a),
        None,
        "a completion is delivered once"
    );
}

#[test]
fn a_first_write_expects_no_document_and_a_stale_none_is_rejected() {
    let mut store = MemStore::new();
    write_completed(&mut store, "settings", &doc(1, "x"), None).expect("first");
    assert_eq!(
        write_completed(&mut store, "settings", &doc(1, "y"), None),
        Err(StoreError::Stale {
            expected: None,
            found: Some(1)
        })
    );
    assert_eq!(peek_revision(&doc(5, "z")), Some(5));
}

#[test]
fn a_read_that_returns_damaged_text_is_the_loaders_to_judge() {
    let mut store = MemStore::new();
    write_completed(&mut store, "slot-1", &doc(1, "a"), None).expect("first");
    store.kv_mut().damage_reads = Some(|v| v.replacen("tag a", "tag z", 1));
    let read = store.read("slot-1").expect("reads").expect("present");
    assert!(
        !rimedelve_save::is_sound(&read),
        "the damage is visible to the format's checks"
    );
}

#[test]
fn a_stale_read_of_the_stored_text_cannot_let_a_stale_write_win_when_a_register_knows() {
    // A tab's localStorage view can lag another tab's write by a moment. The stored text here
    // still says revision 1 (the lagging view); the register, which does not lag, says that the
    // slot is at 2.
    let mut values = SlotValues::new(MemKv::default());
    assert_eq!(values.write("slot-1", &doc(1, "base"), None), Ok(1));
    assert_eq!(
        values.write_known("slot-1", &doc(2, "late"), Some(Live(2)), Some(1)),
        Err(StoreError::Stale {
            expected: Some(1),
            found: Some(2)
        }),
        "the register's revision wins over the lagging text"
    );
    assert_eq!(
        values.read("slot-1"),
        Ok(Some(doc(1, "base"))),
        "nothing was written"
    );
    // A register that agrees changes nothing, and one that knows nothing is ignored.
    assert_eq!(
        values.write_known("slot-1", &doc(2, "ok"), Some(Live(1)), Some(1)),
        Ok(2)
    );
    assert_eq!(
        values.write_known("slot-1", &doc(3, "ok"), None, Some(2)),
        Ok(3)
    );
    // The same for a removal.
    assert_eq!(
        values.remove_known("slot-1", Some(Live(9)), Some(3)),
        Err(StoreError::Stale {
            expected: Some(3),
            found: Some(9)
        })
    );
    assert_eq!(values.remove_known("slot-1", Some(Live(3)), Some(3)), Ok(3));
    // A register still vouching for revision 3 over an empty slot: the writer that expects
    // "nothing" is stale. (This is the state a removal must never leave behind.)
    assert_eq!(
        values.write_known("slot-1", &doc(1, "again"), Some(Live(3)), None),
        Err(StoreError::Stale {
            expected: None,
            found: Some(3)
        })
    );
}

/// A slot whose document at revision 4 is being removed. A removal first marks the slot as removed
/// in the register (the tombstone, [`Removed`]) and then deletes the text; `text_left` says that it
/// stopped before the second step. Each test passes the register's entry itself.
fn slot_after(text_left: bool) -> SlotValues<MemKv> {
    let mut values = SlotValues::new(MemKv::default());
    assert_eq!(values.write("slot-1", &doc(4, "doomed"), None), Ok(4));
    if !text_left {
        values.finish_remove("slot-1").expect("removes");
    }
    values
}

#[test]
fn a_tombstone_over_a_removed_slot_lets_a_writer_expecting_nothing_through_and_turns_back_one_expecting_the_old_revision()
 {
    // The normal order: tombstone, then the text goes.
    let mut values = slot_after(false);
    assert_eq!(
        values.write_known("slot-1", &doc(5, "late"), Some(Removed(4)), Some(4)),
        Err(StoreError::Stale {
            expected: Some(4),
            found: None
        }),
        "stale to a writer that still expects the removed revision"
    );
    assert_eq!(
        values.write_known("slot-1", &doc(1, "fresh"), Some(Removed(4)), None),
        Ok(1),
        "no revision to a writer that expects none: the slot is not locked out"
    );
    assert_eq!(values.read_backup("slot-1"), Ok(None), "no ghost backup");
}

#[test]
fn a_removal_that_stopped_between_its_two_steps_leaves_a_slot_that_reads_as_removed() {
    // Crash between the steps: the tombstone is there, the text is still there.
    let mut values = slot_after(true);
    assert_eq!(values.read("slot-1"), Ok(Some(doc(4, "doomed"))));
    // A writer expecting the old revision is stale: the slot was removed.
    assert_eq!(
        values.write_known("slot-1", &doc(5, "x"), Some(Removed(4)), Some(4)),
        Err(StoreError::Stale {
            expected: Some(4),
            found: None
        })
    );
    // One expecting nothing writes, and the half-removed text is not rotated into a backup.
    assert_eq!(
        values.write_known("slot-1", &doc(1, "fresh"), Some(Removed(4)), None),
        Ok(1)
    );
    assert_eq!(values.read("slot-1"), Ok(Some(doc(1, "fresh"))));
    assert_eq!(
        values.read_backup("slot-1"),
        Ok(None),
        "the removed document does not come back as the backup"
    );
}

#[test]
fn text_newer_than_the_tombstone_is_a_later_write_and_stands() {
    let mut values = slot_after(true); // text at 4
    assert_eq!(
        values.write_known("slot-1", &doc(5, "next"), Some(Removed(2)), Some(4)),
        Ok(5),
        "a tombstone for revision 2 does not hide revision 4"
    );
    assert_eq!(values.read_backup("slot-1"), Ok(Some(doc(4, "doomed"))));
}

#[test]
fn a_removal_plan_names_the_revision_and_says_when_there_is_nothing_to_do() {
    let values = slot_after(true);
    assert_eq!(
        values.plan_remove("slot-1", Some(Live(4)), Some(4)),
        Ok(RemovalPlan {
            revision: 4,
            present: true
        })
    );
    assert_eq!(
        values.plan_remove("slot-1", None, Some(3)),
        Err(StoreError::Stale {
            expected: Some(3),
            found: Some(4)
        })
    );
    // An empty slot under a tombstone: nothing to remove, nothing to tombstone.
    let empty = slot_after(false);
    assert_eq!(
        empty.plan_remove("slot-1", Some(Removed(4)), None),
        Ok(RemovalPlan {
            revision: 0,
            present: false
        })
    );
    // A register entry that still vouches for a revision over empty text is a leftover the
    // removal must tombstone, so it counts as present.
    assert_eq!(
        empty.plan_remove("slot-1", Some(Live(4)), Some(4)),
        Ok(RemovalPlan {
            revision: 4,
            present: true
        })
    );
    // A damaged slot (a header that does not read) can still be removed by a caller that expects no
    // revision.
    let mut damaged = SlotValues::new(MemKv::default());
    damaged
        .kv
        .set("rimedelve:save:slot-2", "not a save\n")
        .expect("sets");
    assert_eq!(damaged.remove_known("slot-2", None, None), Ok(0));
    assert_eq!(damaged.read("slot-2"), Ok(None));
}

#[test]
fn the_slot_logic_is_the_same_over_any_kv_storage() {
    // SlotValues over a MemKv directly: what the browser store uses over localStorage.
    let mut values = SlotValues::new(MemKv::default());
    assert_eq!(values.write("slot-3", &doc(1, "a"), None), Ok(1));
    assert_eq!(values.write("slot-3", &doc(2, "b"), Some(1)), Ok(2));
    assert_eq!(values.read_backup("slot-3"), Ok(Some(doc(1, "a"))));
    assert_eq!(values.keys(), Ok(vec!["slot-3".to_string()]));
    values.kv.set("unrelated", "x").expect("sets");
    assert_eq!(
        values.keys(),
        Ok(vec!["slot-3".to_string()]),
        "foreign keys are not ours"
    );
}
