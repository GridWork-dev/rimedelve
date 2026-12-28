//! String tables, locales, plural rules, the pseudo-wide locale and loading a locale from files.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::*;
use rimedelve_ui::UiAtlas;
use rimedelve_ui::cell::{UiBuffer, ink};
use rimedelve_ui::plural::{Category, Plural, PluralErrorKind};
use rimedelve_ui::pseudo::{PSEUDO_TAG, pseudo_wide};
use rimedelve_ui::text::{
    Arg, Args, Strings, Table, TextErrorKind, display_cells, full_width, split_variant,
};
use std::collections::BTreeSet;

/// A table and its rule files as the loader takes them.
fn files<'a>(list: &'a [(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    list.to_vec()
}

const MINI: &str = "@locale mi\n@name Mini\n@plural one-other\n@wrap words\n\
greet = hello {name}\n\
count.items[one] = {n} item\n\
count.items[other] = {n} items\n\
shout = say \\{loud\\} \\\\ now\\nnext line\n\
tall = {kind:key} stands\n\
thing.axe = axe\n\
long = a long form\n\
long.short = short form\n";

fn mini_files() -> Vec<(&'static str, &'static str)> {
    files(&[
        ("mi.txt", MINI),
        ("plural-one-other.txt", "one: n = 1\nother:\n"),
        ("wrap-words.txt", "mode = words\n"),
    ])
}

#[test]
fn placeholders_fill_by_name_and_a_missing_argument_shows_the_name() {
    let s = Strings::load(&mini_files(), "mi").expect("loads");
    assert_eq!(
        s.get("greet", &Args::new().text("name", "Ann")),
        "hello Ann"
    );
    assert_eq!(s.get("greet", &Args::new().int("name", 42)), "hello 42");
    // A missing argument shows its name, never panics.
    assert_eq!(s.get("greet", &Args::new()), "hello {name}");
    assert_eq!(s.get("tall", &Args::new()), "{kind:key} stands");
    // An argument that is not used is ignored.
    assert_eq!(
        s.get("greet", &Args::new().text("name", "Bo").int("extra", 1)),
        "hello Bo"
    );
}

#[test]
fn key_arguments_look_up_other_keys() {
    let s = Strings::load(&mini_files(), "mi").expect("loads");
    let by_key = Args::new().text("kind", "thing.axe");
    assert_eq!(s.get("tall", &by_key), "axe stands");
    // The English table: `{kind:key}` to `enemy.husk`, and the rules file's own name when no
    // locale has the key.
    let en = Strings::english();
    let husk = Args::new()
        .key("kind", "enemy.husk", "husk")
        .int("damage", 2)
        .int("left", 3);
    assert_eq!(en.get("msg.attacked", &husk), "you hit husk -2 (3 left)");
    let strange = Args::new()
        .key("kind", "enemy.frost-wolf", "Frost Wolf")
        .int("damage", 2)
        .int("left", 3);
    assert_eq!(
        en.get("msg.attacked", &strange),
        "you hit Frost Wolf -2 (3 left)"
    );
    // A key argument that names no key shows the key itself, and the miss is counted.
    let s2 = Strings::load(&mini_files(), "mi").expect("loads");
    assert_eq!(
        s2.get("tall", &Args::new().text("kind", "thing.nothing")),
        "thing.nothing stands"
    );
    assert_eq!(s2.missed_keys(), vec!["thing.nothing".to_string()]);
}

#[test]
fn plural_variants_follow_the_rule() {
    let s = Strings::load(&mini_files(), "mi").expect("loads");
    let n = |v: i64| s.get("count.items", &Args::new().int("n", v));
    assert_eq!(n(0), "0 items");
    assert_eq!(n(1), "1 item");
    assert_eq!(n(2), "2 items");
    assert_eq!(n(-1), "-1 item", "the sign does not change the class");
    // English: the shipped table.
    let en = Strings::english();
    assert_eq!(
        en.get("count.workers", &Args::new().int("n", 1)),
        "1 worker at home"
    );
    assert_eq!(
        en.get("count.workers", &Args::new().int("n", 6)),
        "6 workers at home"
    );

    // A language with more plural classes than English needs only data, no code.
    let czech =
        "# a Czech-like rule\none: n = 1\nfew: n = 2..4\nmany: n % 10 = 5..9 or n = 0\nother:\n";
    let table = "@locale cz\n@plural cz3\ncount.items[one] = {n} vec\ncount.items[few] = {n} veci\n\
                 count.items[many] = {n} veci!\ncount.items[other] = {n} veci?\n";
    let cz = Strings::load(
        &files(&[("cz.txt", table), ("plural-cz3.txt", czech)]),
        "cz",
    )
    .expect("loads");
    let n = |v: i64| cz.get("count.items", &Args::new().int("n", v));
    assert_eq!(n(1), "1 vec");
    assert_eq!(n(3), "3 veci");
    assert_eq!(n(7), "7 veci!");
    assert_eq!(n(0), "0 veci!");
    assert_eq!(n(10), "10 veci?"); // 10 % 10 = 0: not 5..9, not n = 0
    let rule = Plural::parse(czech).expect("parses");
    assert_eq!(
        rule.categories(),
        vec![
            Category::One,
            Category::Few,
            Category::Many,
            Category::Other
        ]
    );
    // A Russian-style rule.
    let ru = Plural::parse(
        "one: n % 10 = 1 and n % 100 != 11\nfew: n % 10 = 2..4 and n % 100 != 12..14\nmany: n % 10 = 0 or n % 10 = 5..9 or n % 100 = 11..14\nother:\n",
    )
    .expect("parses");
    let class = |v| ru.category(v).name();
    assert_eq!(
        [
            class(1),
            class(2),
            class(5),
            class(11),
            class(12),
            class(21),
            class(22),
            class(25),
            class(111)
        ],
        [
            "one", "few", "many", "many", "many", "one", "few", "many", "many"
        ]
    );
}

#[test]
fn plural_rule_grammar_rejects_garbage() {
    let bad = |text: &str| Plural::parse(text).expect_err(text).kind;
    assert!(
        matches!(bad("one: n = 1\n"), PluralErrorKind::OtherRule),
        "other is required"
    );
    assert!(matches!(
        bad("one: n = 1\nother: n = 2\n"),
        PluralErrorKind::OtherRule
    ));
    assert!(matches!(
        bad("lots: n = 1\nother:\n"),
        PluralErrorKind::UnknownCategory(_)
    ));
    assert!(matches!(
        bad("one n = 1\nother:\n"),
        PluralErrorKind::NoColon
    ));
    assert!(matches!(
        bad("one: n = 1\none: n = 2\nother:\n"),
        PluralErrorKind::DuplicateCategory(Category::One)
    ));
    for garbage in [
        "one: n\nother:\n",
        "one: n =\nother:\n",
        "one: m = 1\nother:\n",
        "one: n = 1 and\nother:\n",
        "one: n = 3..1\nother:\n",
        "one: n % 0 = 1\nother:\n",
        "one: n % = 1\nother:\n",
        "one: n = 1 xor n = 2\nother:\n",
        "one: n = 1 2\nother:\n",
        "one: n = 1.5\nother:\n",
        "one: n = 99999999999999999999999\nother:\n",
        "one: \nother:\n",
        "one: (n = 1)\nother:\n",
    ] {
        assert!(
            Plural::parse(garbage).is_err(),
            "{garbage:?} must be an error"
        );
    }
    let err = Plural::parse("one: n = 1\ntwo: n ~ 2\nother:\n").expect_err("bad character");
    assert_eq!(err.line, 2, "the error names its line");
    assert!(err.to_string().contains("line 2"));
    // A table whose plural rules are garbage does not load, and the error says so.
    let table = "@locale zz\n@plural bad\nk = v\n";
    let e = Strings::load(
        &files(&[
            ("zz.txt", table),
            ("plural-bad.txt", "one: n = ?\nother:\n"),
        ]),
        "zz",
    )
    .expect_err("garbage rule");
    assert!(matches!(e.kind, TextErrorKind::Plural(_)));
    // Seeded junk never panics.
    let mut rng = Lcg(7);
    let alphabet: Vec<char> = "one few:n%=!.,0123456789 andor\n#xyz".chars().collect();
    for _ in 0..2000 {
        let len = rng.below(40) as usize;
        let junk: String = (0..len)
            .map(|_| alphabet[rng.below(alphabet.len() as u64) as usize])
            .collect();
        let _ = Plural::parse(&junk);
    }
}

#[test]
fn the_fallback_chain_is_locale_then_en_then_key() {
    // A locale with one key of its own and the rest missing falls back to English.
    let table = "@locale zz\n@name Test\nhud.torch = FACKEL {n}\n";
    let s = Strings::load(&files(&[("zz.txt", table)]), "zz").expect("loads");
    assert_eq!(s.get("hud.torch", &Args::new().int("n", 5)), "FACKEL 5");
    assert_eq!(s.miss_count(), 0, "the locale answered");
    assert_eq!(
        s.get("panel.log", &Args::new()),
        "messages",
        "English answers"
    );
    assert_eq!(s.miss_count(), 1);
    assert_eq!(
        s.get("no.such.key", &Args::new()),
        "no.such.key",
        "the key itself is last"
    );
    assert_eq!(s.miss_count(), 2);
    assert_eq!(s.get("no.such.key", &Args::new()), "no.such.key");
    assert_eq!(s.miss_count(), 3, "every miss is counted");
    assert_eq!(
        s.missed_keys(),
        vec!["no.such.key".to_string(), "panel.log".to_string()]
    );
    // English alone has the key as its last resort too.
    let en = Strings::english();
    assert_eq!(en.get("no.such.key", &Args::new()), "no.such.key");
    assert_eq!(en.miss_count(), 1);
    // `has` looks in the locale and in English.
    assert!(s.has("hud.torch") && s.has("panel.log") && !s.has("no.such.key"));
    // A failed load keeps English and returns the error to show.
    let (kept, error) = Strings::load_or_english(&files(&[("zz.txt", "k = v\n")]), "zz");
    assert_eq!(kept.locale(), "en");
    assert!(matches!(
        error.expect("an error").kind,
        TextErrorKind::NoLocale
    ));
    let (kept, error) = Strings::load_or_english(&[], "fr");
    assert_eq!(kept.locale(), "en");
    assert!(matches!(
        error.expect("an error").kind,
        TextErrorKind::MissingFile(_)
    ));
}

#[test]
fn short_variants_are_found() {
    let en = Strings::english();
    assert_eq!(
        en.get("hud.home", &Args::new().int("n", 3).int("total", 7)),
        "home 3/7"
    );
    assert_eq!(
        en.get("hud.home.short", &Args::new().int("n", 3).int("total", 7)),
        "3/7"
    );
    assert!(en.has("msg.attacked.short"));
    let s = Strings::load(&mini_files(), "mi").expect("loads");
    assert_eq!(s.get("long", &Args::new()), "a long form");
    assert_eq!(s.get("long.short", &Args::new()), "short form");
}

#[test]
fn escapes_work() {
    let s = Strings::load(&mini_files(), "mi").expect("loads");
    assert_eq!(s.get("shout", &Args::new()), "say {loud} \\ now\nnext line");
    // A bad escape and an unclosed brace are typed errors.
    let bad = |line: &str| {
        Table::parse(&format!("@locale zz\n{line}\n"))
            .expect_err(line)
            .kind
    };
    assert!(matches!(bad("k = a\\qb"), TextErrorKind::BadEscape('q')));
    assert!(matches!(
        bad("k = open {n"),
        TextErrorKind::UnclosedPlaceholder
    ));
    assert!(matches!(bad("k = {}"), TextErrorKind::BadPlaceholder(_)));
    assert!(matches!(
        bad("k = {n:other}"),
        TextErrorKind::BadPlaceholder(_)
    ));
    assert!(matches!(bad("K = v"), TextErrorKind::BadKey(_)));
    assert!(matches!(
        bad("k[few] = a\nk[few] = b"),
        TextErrorKind::DuplicateKey(_)
    ));
    assert!(matches!(bad("k[nope] = a"), TextErrorKind::BadKey(_)));
    assert!(matches!(bad("just words"), TextErrorKind::NotAnEntry));
    assert!(matches!(bad("@mystery x"), TextErrorKind::BadHeader(_)));
    assert!(matches!(
        Table::parse("k = v\n").expect_err("no locale").kind,
        TextErrorKind::NoLocale
    ));
    // Seeded junk never panics.
    let mut rng = Lcg(11);
    let alphabet: Vec<char> = "@locale k=v{}[]:\\n \n#.abc0".chars().collect();
    for _ in 0..3000 {
        let len = rng.below(60) as usize;
        let junk: String = (0..len)
            .map(|_| alphabet[rng.below(alphabet.len() as u64) as usize])
            .collect();
        let _ = Table::parse(&junk);
        let _ = Strings::load(&[("a.txt", &junk)], "a");
    }
}

/// Argument sets for one entry of a table: every placeholder gets long and short values.
fn arg_sets(placeholders: &BTreeSet<String>) -> Vec<Args> {
    let mut sets = vec![Args::new(), Args::new()];
    for (round, set) in sets.iter_mut().enumerate() {
        for p in placeholders {
            let (name, is_key) = match p.strip_suffix(":key") {
                Some(n) => (n, true),
                None => (p.as_str(), false),
            };
            let taken = std::mem::take(set);
            *set = match (is_key, round) {
                (true, 0) => taken.key(name, "role.guard", "?"),
                (true, _) => taken.key(
                    name,
                    "enemy.frost-wrapped-husk",
                    "Frost Wrapped Husk of the Deep",
                ),
                (false, 0) => taken.int(name, if name == "n" { 1 } else { 7 }),
                (false, _) => taken.int(name, if name == "n" { 1_000_000 } else { 123_456_789 }),
            };
        }
    }
    sets
}

#[test]
fn the_pseudo_locale_doubles_every_rendered_string_width() {
    let en_text = read_root("assets/text/en.txt");
    let pw_text = pseudo_wide(&en_text).expect("pseudo-wide builds");
    let (en_atlas, pw_atlas) = (atlas_en(), atlas_cjk());

    // The map is total over printable ASCII, and the fixture pack holds every glyph it needs.
    let cjk = pack_cjk();
    for code in 0x20u32..=0x7e {
        let c = char::from_u32(code).expect("ascii");
        let w = full_width(c);
        assert_ne!(w, c, "U+{code:04X} is mapped");
        let g = cjk
            .glyph(w)
            .unwrap_or_else(|| panic!("the fixture pack lacks {w:?}"));
        assert_eq!(cjk.cells(g), 2, "{w:?} is two cells");
    }
    assert_eq!(
        full_width(' '),
        '\u{3000}',
        "the space becomes the ideographic space"
    );
    assert_eq!(full_width('é'), 'é', "only printable ASCII is mapped");

    let english = Strings::english();
    let pseudo = Strings::load(
        &[
            ("pw.txt", pw_text.as_str()),
            ("plural-one-other.txt", "one: n = 1\nother:\n"),
            ("wrap-words.txt", "mode = words\n"),
        ],
        PSEUDO_TAG,
    )
    .expect("the generated table loads");
    let en_table = Table::parse(&en_text).expect("en parses");
    assert_eq!(pseudo.locale(), PSEUDO_TAG);

    // Render every key with long and short arguments and measure the cells of the buffer.
    let mut checked = 0;
    for key in en_table.keys() {
        let (base, variant) = split_variant(key);
        let Some(template) = en_table.template(key) else {
            continue;
        };
        for mut args in arg_sets(&template.placeholders()) {
            if let Some(v) = variant {
                // Pick the plural class by giving `n` a value of that class (one: 1, other: 5).
                args = match (v, args.get("n")) {
                    ("one", _) => replace_n(args, 1),
                    (_, _) => replace_n(args, 5),
                };
            }
            let want = english.get(base, &args);
            let got = pseudo.get(base, &args);
            let render = |atlas: &UiAtlas, text: &str| -> Vec<u16> {
                text.split('\n')
                    .map(|line| {
                        let mut buf = UiBuffer::new(900, 1);
                        let used = buf.put_text(atlas, 0, 0, line, ink::INK, ink::BACKGROUND);
                        assert_eq!(buf.tofu_count(), 0, "{base}: {line:?} has no tofu");
                        assert_eq!(usize::from(used), display_cells(atlas, line), "{base}");
                        used
                    })
                    .collect()
            };
            let en_cells = render(&en_atlas, &want);
            let pw_cells = render(&pw_atlas, &got);
            assert_eq!(en_cells.len(), pw_cells.len(), "{base}: same line count");
            for (e, p) in en_cells.iter().zip(&pw_cells) {
                assert_eq!(*p, 2 * *e, "{base} with {args:?}: {want:?} vs {got:?}");
            }
            checked += 1;
        }
    }
    assert!(
        checked >= 2 * en_table.keys().count(),
        "every key was rendered with two argument sets"
    );
    assert_eq!(pseudo.miss_count(), 0, "the pseudo table has every key");
}

fn replace_n(args: Args, n: i64) -> Args {
    // `Args` has no remove; rebuild with `n` replaced.
    let mut out = Args::new();
    for name in [
        "kind", "member", "role", "damage", "left", "warmth", "max", "total", "slot",
    ] {
        match args.get(name) {
            Some(Arg::Int(v)) => out = out.int(name, *v),
            Some(Arg::Text(t)) => out = out.text(name, t),
            Some(Arg::Key { key, fallback }) => out = out.key(name, key, fallback),
            None => {}
        }
    }
    out.int("n", n)
}

#[test]
fn a_locale_is_added_with_files_only() {
    // The fixture locale `xx`, its plural and wrap files and its font pack are data: it loads and
    // draws, and nothing outside the tests knows of it.
    let table = fixture("xx.txt");
    let plural = fixture("plural-other-only.txt");
    let wrap = fixture("wrap-cjk.txt");
    let listed = rimedelve_ui::text::parse_locales("# the list\nen\nxx\n").expect("a list");
    assert_eq!(listed, vec!["en", "xx"]);
    let s = Strings::load(
        &[
            ("xx.txt", table.as_str()),
            ("plural-other-only.txt", plural.as_str()),
            ("wrap-cjk.txt", wrap.as_str()),
        ],
        "xx",
    )
    .expect("the fixture locale loads");
    assert_eq!(s.locale(), "xx");
    assert_eq!(s.get("hud.torch", &Args::new().int("n", 9)), "火把 9");
    assert_eq!(
        s.get("count.workers", &Args::new().int("n", 1)),
        "家中有 1 名工人",
        "Chinese has one plural class"
    );
    assert_eq!(s.wrap_rule().mode, rimedelve_ui::wrap::WrapMode::Cells);
    // Every key of English is there, so no lookup fell back.
    let en = Table::parse(&read_root("assets/text/en.txt")).expect("en");
    let args = Args::new()
        .int("n", 2)
        .int("total", 7)
        .int("damage", 2)
        .int("left", 1)
        .int("warmth", 3)
        .int("max", 9)
        .key("kind", "enemy.husk", "husk")
        .key("member", "role.guard", "?")
        .key("role", "role.scout", "?");
    for key in en.keys() {
        let base = split_variant(key).0;
        let _ = s.get(base, &args);
    }
    assert_eq!(
        s.miss_count(),
        0,
        "xx answers every key: {:?}",
        s.missed_keys()
    );
    // And it draws with its own pack.
    let atlas = atlas_cjk();
    let mut buf = UiBuffer::new(40, 1);
    let text = s.get("msg.attacked", &args);
    buf.put_text(&atlas, 0, 0, &text, ink::INK, ink::BACKGROUND);
    assert_eq!(buf.tofu_count(), 0, "{text}");
}

#[test]
fn the_shipped_list_is_english_only() {
    let list =
        rimedelve_ui::text::parse_locales(rimedelve_ui::text::SHIPPED_LOCALES).expect("list");
    assert_eq!(list, vec!["en"], "English is the only bundled locale");
    assert_eq!(parse_file("assets/text/locales.txt"), vec!["en"]);
    // No test locale is under assets/.
    for entry in std::fs::read_dir(root().join("assets/text")).expect("assets/text") {
        let name = entry
            .expect("entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(
            !name.starts_with("xx") && !name.starts_with("pw") && !name.contains("test"),
            "{name} looks like a test locale under assets/"
        );
    }
    for entry in std::fs::read_dir(root().join("assets/fonts")).expect("assets/fonts") {
        let name = entry
            .expect("entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(
            !name.contains("cjk"),
            "{name}: the CJK test pack is never under assets/"
        );
    }
}

fn parse_file(path: &str) -> Vec<String> {
    rimedelve_ui::text::parse_locales(&read_root(path)).expect("a locale list")
}

#[test]
fn the_embedded_english_is_valid() {
    // The files `Strings::english` embeds parse; the empty-table fallback is never used.
    let en = Strings::english();
    assert_eq!(en.locale(), "en");
    assert!(en.has("hud.torch"));
    assert_eq!(en.table().font, "fusion-pixel-12-latin");
    assert_eq!(
        rimedelve_ui::embedded::PACK_EN_BYTES,
        &std::fs::read(root().join("assets/fonts/fusion-pixel-12-latin.pack")).expect("pack")[..]
    );
    assert!(rimedelve_ui::embedded::pack_en().glyph('A').is_some());
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use rimedelve_ui::files::{LoadError, list_locales, load_locale};
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rimedelve_ui_text_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn a_locale_added_to_the_data_directory_is_listed_and_loads_natively() {
        let base = temp("data");
        let (text_dir, font_dir) = (base.join("text"), base.join("fonts"));
        std::fs::create_dir_all(&text_dir).expect("text dir");
        std::fs::create_dir_all(&font_dir).expect("font dir");
        // The data directory as it ships: English only.
        for name in [
            "en.txt",
            "plural-one-other.txt",
            "wrap-words.txt",
            "locales.txt",
        ] {
            std::fs::copy(root().join("assets/text").join(name), text_dir.join(name))
                .expect("copy");
        }
        std::fs::copy(
            root().join("assets/fonts/fusion-pixel-12-latin.pack"),
            font_dir.join("fusion-pixel-12-latin.pack"),
        )
        .expect("copy pack");
        assert_eq!(list_locales(&text_dir).expect("list"), vec!["en"]);
        assert!(matches!(
            load_locale(&text_dir, &font_dir, "xx"),
            Err(LoadError::NotListed(_))
        ));
        // Add the fixture locale: its files, its pack, and one line in locales.txt.
        for name in ["xx.txt", "plural-other-only.txt", "wrap-cjk.txt"] {
            std::fs::copy(fixtures().join(name), text_dir.join(name)).expect("copy fixture");
        }
        std::fs::copy(
            fixtures().join("cjk-test.pack"),
            font_dir.join("cjk-test.pack"),
        )
        .expect("copy pack");
        let mut list = std::fs::read_to_string(text_dir.join("locales.txt")).expect("list");
        list.push_str("xx\n");
        std::fs::write(text_dir.join("locales.txt"), list).expect("write list");
        assert_eq!(list_locales(&text_dir).expect("list"), vec!["en", "xx"]);
        let loaded = load_locale(&text_dir, &font_dir, "xx").expect("the new locale loads");
        assert_eq!(loaded.strings.locale(), "xx");
        assert!(loaded.pack.glyph('雪').is_some());
        // English still loads from the directory too.
        let en = load_locale(&text_dir, &font_dir, "en").expect("english loads");
        assert_eq!(
            en.strings.get("hud.torch", &Args::new().int("n", 1)),
            "torch 1"
        );
        // A listed locale whose pack is missing is an error, not a panic.
        std::fs::remove_file(font_dir.join("cjk-test.pack")).expect("remove");
        assert!(matches!(
            load_locale(&text_dir, &font_dir, "xx"),
            Err(LoadError::Io(_))
        ));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_broken_locale_file_is_an_error_and_english_is_kept() {
        let base = temp("broken");
        std::fs::write(base.join("locales.txt"), "en\nbad\n").expect("list");
        std::fs::write(
            base.join("bad.txt"),
            "@locale bad\nthis line has no equals sign\n",
        )
        .expect("table");
        let err = load_locale(&base, &base, "bad").expect_err("a broken table");
        assert!(matches!(err, LoadError::Text(_)), "{err}");
        std::fs::write(base.join("locales.txt"), "en\nBAD TAG\n").expect("list");
        assert!(matches!(list_locales(&base), Err(LoadError::Locales(2, _))));
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn english_text_keys_match_the_ui_constants() {
    let mut keys = BTreeSet::new();
    let mut prefixes = BTreeSet::new();
    for line in include_str!("../src/keys.rs").lines() {
        let Some((name, value)) = line
            .strip_prefix("pub const ")
            .and_then(|line| line.split_once(": &str = "))
        else {
            continue;
        };
        if name.starts_with("ARG_") || name.starts_with("FALLBACK_") {
            continue;
        }
        let key = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix("\";"))
            .expect("key constants use a single string literal");
        if name.ends_with("_PREFIX") {
            assert!(key.ends_with('.'), "{name} must end in a dot");
            prefixes.insert(key);
        } else {
            keys.insert(key);
        }
    }

    let strings = Strings::english();
    let english: BTreeSet<_> = strings
        .table()
        .keys()
        .map(|entry| split_variant(entry).0)
        .collect();
    for key in &keys {
        assert!(english.contains(key), "missing English text for {key}");
    }
    for prefix in &prefixes {
        assert!(
            english.iter().any(|key| key.starts_with(*prefix)),
            "unused prefix {prefix}"
        );
    }
    for key in english {
        let base = key.strip_suffix(".short").unwrap_or(key);
        assert!(
            keys.contains(key)
                || keys.contains(base)
                || prefixes.iter().any(|prefix| key.starts_with(*prefix)),
            "no UI key for {key}"
        );
    }
}
