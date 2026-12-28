//! The fixture gallery: a text snapshot per entry, and the checks that every panel fits at double
//! width and that wide glyphs never break at an edge.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::atlas::UiAtlas;
use rimedelve_ui::cell::{UiBuffer, Width};
use rimedelve_ui::gallery::{Entry, Env, PanelKind, parse_gallery, render};
use rimedelve_ui::grid::ui_grid;
use rimedelve_ui::pseudo::{PSEUDO_TAG, pseudo_wide};
use rimedelve_ui::text::Strings;

/// A locale with the atlas that draws it.
struct World {
    strings: Strings,
    atlas: UiAtlas,
}

fn world(locale: &str) -> World {
    match locale {
        "en" => World {
            strings: Strings::english(),
            atlas: atlas_en(),
        },
        PSEUDO_TAG => {
            let table = pseudo_wide(&read_root("assets/text/en.txt")).expect("pseudo-wide builds");
            let strings = Strings::load(
                &[
                    ("pw.txt", table.as_str()),
                    ("plural-one-other.txt", "one: n = 1\nother:\n"),
                    ("wrap-words.txt", "mode = words\n"),
                ],
                PSEUDO_TAG,
            )
            .expect("the generated table loads");
            World {
                strings,
                atlas: atlas_cjk(),
            }
        }
        "xx" => {
            let table = fixture("xx.txt");
            let plural = fixture("plural-other-only.txt");
            let wrap = fixture("wrap-cjk.txt");
            let strings = Strings::load(
                &[
                    ("xx.txt", table.as_str()),
                    ("plural-other-only.txt", plural.as_str()),
                    ("wrap-cjk.txt", wrap.as_str()),
                ],
                "xx",
            )
            .expect("the fixture locale loads");
            World {
                strings,
                atlas: atlas_cjk(),
            }
        }
        other => panic!("the gallery has no locale {other}"),
    }
}

fn entries() -> Vec<Entry> {
    parse_gallery(&read_root("tests/ui/gallery.txt")).expect("the gallery file parses")
}

fn draw(entry: &Entry) -> (UiBuffer, World) {
    let w = world(&entry.locale);
    let buf = render(
        entry,
        &Env {
            strings: &w.strings,
            atlas: &w.atlas,
        },
    )
    .expect("the entry renders");
    (buf, w)
}

/// One snapshot per gallery entry: the entry line, the grid, the checksum, the text frame.
#[test]
fn every_gallery_entry_matches_its_text_snapshot() {
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path("../snapshots");
    settings.set_prepend_module_to_snapshot(false);
    for entry in entries() {
        let (buf, w) = draw(&entry);
        let grid = ui_grid(entry.window, 1, None);
        let header = format!(
            "{} | {:?} | {} | {} | {}x{}\nui {}x{} scale {} locale {}\nui_cells {:016x}\ntofu {} misses {}\n",
            entry.name,
            entry.panel,
            entry.fixture,
            entry.locale,
            entry.window.0,
            entry.window.1,
            grid.cols,
            grid.rows,
            grid.scale,
            w.strings.locale(),
            buf.checksum(),
            buf.tofu_count(),
            w.strings.miss_count(),
        );
        let frame = format!("{header}{}\n", buf.to_text(&w.atlas));
        settings.bind(|| {
            insta::assert_snapshot!(entry.name.clone(), frame);
        });
    }
}

#[test]
fn the_gallery_covers_every_panel_in_every_locale() {
    let all = entries();
    for locale in ["en", "pw", "xx"] {
        for panel in [
            PanelKind::Log,
            PanelKind::Party,
            PanelKind::Sampler,
            PanelKind::Hud,
            PanelKind::Extraction,
            PanelKind::Rescue,
        ] {
            assert!(
                all.iter().any(|e| e.locale == locale && e.panel == panel),
                "no {panel:?} entry in {locale}"
            );
        }
    }
    assert!(
        all.iter().any(|e| e.window == (1280, 800)) && all.iter().any(|e| e.window == (960, 576))
    );
    let names: std::collections::BTreeSet<&str> = all.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names.len(), all.len(), "names are unique");
    // Bad lines are typed errors with their line number.
    for bad in [
        "a | log | quiet | en",
        "a | nope | quiet | en | 1280x800",
        "a | log | quiet | en | wide",
        "a | log | q | en | 1x1\na | log | q | en | 1x1",
    ] {
        assert!(parse_gallery(bad).is_err(), "{bad:?}");
    }
    assert_eq!(parse_gallery("# only a comment\n").expect("empty"), vec![]);
    let err = parse_gallery("\n\nbroken line").expect_err("bad");
    assert_eq!(err.line, 3);
}

#[test]
fn no_gallery_entry_draws_tofu_or_falls_back() {
    for entry in entries() {
        let (buf, w) = draw(&entry);
        assert_eq!(buf.tofu_count(), 0, "{}: tofu", entry.name);
        assert_eq!(
            w.strings.miss_count(),
            0,
            "{}: misses {:?}",
            entry.name,
            w.strings.missed_keys()
        );
    }
}

/// The structural rules of wide cells: a lead is followed by its tail with the next slot, a tail
/// is preceded by its lead, a lead is never in the last column, and a head spacer is blank.
fn assert_pairs_whole(buf: &UiBuffer, what: &str) {
    let cols = usize::from(buf.cols());
    for (i, cell) in buf.cells().iter().enumerate() {
        let col = i % cols;
        match cell.width {
            Width::Lead => {
                assert!(
                    col + 1 < cols,
                    "{what}: a wide glyph straddles the right edge at {i}"
                );
                let tail = buf.cells()[i + 1];
                assert_eq!(tail.width, Width::Tail, "{what}: lead at {i} has no tail");
                assert_eq!(
                    tail.slot,
                    cell.slot + 1,
                    "{what}: the tail's slot follows the lead's at {i}"
                );
            }
            Width::Tail => {
                assert!(col > 0, "{what}: a tail starts a row at {i}");
                assert_eq!(
                    buf.cells()[i - 1].width,
                    Width::Lead,
                    "{what}: tail at {i} has no lead"
                );
            }
            Width::Head => assert_eq!(cell.slot, 0, "{what}: a head spacer is blank"),
            Width::Narrow => {}
        }
    }
}

#[test]
fn a_wide_string_never_straddles_the_right_edge() {
    // Every entry in a wide locale, on every grid width from 80 to 133 columns.
    for entry in entries().into_iter().filter(|e| e.locale != "en") {
        let w = world(&entry.locale);
        for width_px in (480..=800).step_by(6) {
            let mut e = entry.clone();
            e.window = (width_px * 2, 800);
            let buf = render(
                &e,
                &Env {
                    strings: &w.strings,
                    atlas: &w.atlas,
                },
            )
            .expect("renders");
            assert_pairs_whole(&buf, &format!("{} at {}px", e.name, e.window.0));
        }
    }
    // The buffer keeps its pairs whole through an overwrite of one half.
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(4, 1);
    buf.put_text(
        &atlas,
        0,
        0,
        "雪雪",
        rimedelve_ui::cell::ink::INK,
        rimedelve_ui::cell::ink::BACKGROUND,
    );
    assert_pairs_whole(&buf, "two wide glyphs");
    buf.put(
        1,
        0,
        rimedelve_ui::cell::UiCell::blank(
            rimedelve_ui::cell::ink::INK,
            rimedelve_ui::cell::ink::BACKGROUND,
        ),
    );
    assert_pairs_whole(&buf, "after an overwrite");
}

#[test]
fn the_cjk_test_locale_renders_wide_cells_in_every_panel() {
    for entry in entries().into_iter().filter(|e| e.locale == "xx") {
        let (buf, _) = draw(&entry);
        let leads = buf
            .cells()
            .iter()
            .filter(|c| c.width == Width::Lead)
            .count();
        let tails = buf
            .cells()
            .iter()
            .filter(|c| c.width == Width::Tail)
            .count();
        assert!(leads > 10, "{}: only {leads} wide glyphs", entry.name);
        assert_eq!(leads, tails, "{}: every lead has a tail", entry.name);
        assert_pairs_whole(&buf, &entry.name);
    }
}

/// Whether the text frame of an entry contains every fact: the essentials of the panel.
fn has_facts(entry: &Entry, facts: &[&str]) -> bool {
    let (buf, w) = draw(entry);
    let text = buf.to_text(&w.atlas);
    facts.iter().all(|f| text.contains(f))
}

#[test]
fn every_panel_fits_pseudo_wide_at_106_by_33_and_its_essentials_at_80_by_24() {
    use rimedelve_ui::text::full_width;
    let wide = |s: &str| -> String { s.chars().map(full_width).collect() };
    for window in [(1280, 800), (960, 576)] {
        let grid = ui_grid(window, 1, None);
        assert!(grid.cols >= 80 && grid.rows >= 24, "{window:?}");
        let entry = |panel, fixture: &str| Entry {
            name: format!("{panel:?}-{fixture}-pw"),
            panel,
            fixture: fixture.to_string(),
            locale: "pw".to_string(),
            window,
        };
        // The party panel keeps the torch, every member's warmth, the home count and the workers.
        let party = entry(PanelKind::Party, "mid-fight");
        assert!(
            has_facts(
                &party,
                &[
                    &wide("torch 17"),
                    &wide("Guard 5/12"),
                    &wide("Scout 9/9"),
                    &wide("Torchbearer 2/9"),
                    &wide("home 7/7"),
                    &wide("7 workers at home"),
                ]
            ),
            "party panel at {window:?}"
        );
        // Members who are down say so, and the torch count still shows.
        let down = entry(PanelKind::Party, "three-down");
        assert!(
            has_facts(
                &down,
                &[
                    &wide("Guard down"),
                    &wide("Scout down"),
                    &wide("torch 3"),
                    &wide("home 1/7"),
                    &wide("1 worker at home")
                ]
            ),
            "{window:?}"
        );
        // The log keeps every message of the fight, wrapped, none cut.
        let log = entry(PanelKind::Log, "fight");
        assert!(
            has_facts(
                &log,
                &[
                    &wide("you hit husk -2 (3 left)"),
                    &wide("the torch is out"),
                    &wide("Scout is down")
                ]
            ),
            "log at {window:?}"
        );
        // No wide glyph of the log is cut in half.
        let (buf, _) = draw(&log);
        assert_pairs_whole(&buf, "log");
    }
}

#[test]
fn the_panels_fall_back_to_the_short_variants_and_then_cut_with_an_ellipsis() {
    // A narrow window gives the party panel less width: with the pseudo-wide home line ("home 7/7"
    // doubled to 16 cells) in a window of exactly 80 columns everything still fits, and a tiny
    // grid falls back to the short form `7/7` and then the ellipsis.
    let w = world("pw");
    let tiny = Entry {
        name: "tiny".into(),
        panel: PanelKind::Party,
        fixture: "start".into(),
        locale: "pw".into(),
        window: (6 * 14, 12 * 8),
    };
    let buf = render(
        &tiny,
        &Env {
            strings: &w.strings,
            atlas: &w.atlas,
        },
    )
    .expect("renders");
    assert_pairs_whole(&buf, "tiny");
    assert_eq!(buf.cols(), 14);
    let text = buf.to_text(&w.atlas);
    // Both happen at 14 cells, each in its own line: the torch line is cut with an ellipsis and
    // the home line takes the short form (the exact lines are in `hardening.rs`).
    assert!(text.contains('…'), "a cut shows: {text}");
    assert!(text.contains("７／７"), "the short form shows: {text}");
}
