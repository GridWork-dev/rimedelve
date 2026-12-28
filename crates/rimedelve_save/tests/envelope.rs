//! The envelope and the codec: round trips, canonical bytes, per-block damage, versions, CRLF and
//! the no-panic loops.

// Helpers outside a `#[test]` function are not covered by clippy.toml's test allowance.
#![allow(clippy::expect_used)]

use rimedelve_save::codec::{Line, fmt_hex64, parse_hex64, parse_i64, parse_u16, parse_u64};
use rimedelve_save::envelope::{
    Block, Document, Kind, Meta, Raw, Section, read, read_bytes, write,
};
use rimedelve_save::errors::SaveError;

/// A tiny integer generator with a fixed seed, for the mutation loops.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap_or(1)).unwrap_or(0)
    }
}

fn line(text: &str) -> Line {
    Line::new(text).expect("a test line")
}

fn section(name: &str, version: u16, lines: &[&str]) -> Section {
    Section::new(name, version, lines.iter().map(|l| line(l)).collect())
}

fn campaign_block() -> Block {
    Block::new(
        "campaign",
        1,
        vec![
            line("pins rules=0x00000000000000aa level=0x00000000000000bb"),
            line("hash version=1 campaign=0x00000000000000cc"),
        ],
        vec![
            section(
                "campaign",
                1,
                &["mode standard", "pool start=7 home=7 out=0 frozen=0"],
            ),
            section(
                "ruin",
                1,
                &["descents 3", "melted 12,4,0 13,9,2", "caches ff01"],
            ),
            section(
                "settlement",
                1,
                &[
                    "fuel-milli 123400",
                    "order woodcutter,stoker",
                    "ring-radius 9",
                ],
            ),
        ],
    )
}

fn journal_block() -> Block {
    Block::new(
        "journal",
        1,
        vec![
            line("start-digest campaign=0x00000000000000dd"),
            line("options torch=100 floor-limit=- spots=-"),
            line("party villagers"),
            line("keys sssddddddd"),
            line("cmd Thaw"),
            line("keys dddw"),
            line("check 10 state=0x00000000000000ee"),
            line("end actions=42 state=0x00000000000000ff"),
        ],
        vec![],
    )
}

fn meta() -> Meta {
    Meta {
        game: "0.9.0".to_string(),
        saved_at: "2026-12-01T10:00:00Z".to_string(),
        play_ticks: 18432,
        write_counter: 7,
        extra: std::collections::BTreeMap::new(),
    }
}

fn fixture() -> Document {
    Document {
        kind: Kind::Campaign,
        meta: meta(),
        blocks: vec![campaign_block(), journal_block()],
    }
}

fn fixture_text() -> String {
    write(&fixture()).expect("the fixture writes")
}

/// The byte range of the block named `name`, header line through the `end block` newline.
fn region(text: &str, name: &str) -> std::ops::Range<usize> {
    let start = text.find(&format!("block {name} ")).expect("block header");
    let end = start + text[start..].find("end block\n").expect("end line") + "end block\n".len();
    start..end
}

#[test]
fn a_document_round_trips_to_identical_bytes() {
    let text = fixture_text();
    let raw = read(&text).expect("reads");
    assert!(raw.damaged.is_empty());
    assert_eq!(raw.container, 1);
    assert_eq!(raw.document.kind, Kind::Campaign);
    assert_eq!(raw.document.meta, meta());
    let again = write(&raw.document).expect("writes again");
    assert_eq!(again, text);
    // And once more from the second text.
    assert_eq!(
        write(&read(&again).expect("reads").document).expect("writes"),
        text
    );
}

#[test]
fn the_writer_is_canonical() {
    let a = fixture();
    let mut b = fixture();
    b.blocks.reverse();
    for block in &mut b.blocks {
        block.sections.reverse();
    }
    assert_eq!(
        write(&a),
        write(&b),
        "block and section order is the writer's, not the caller's"
    );
    // Twice in one process gives the same bytes (no map order, no clock, no address).
    assert_eq!(write(&a), write(&a));
    // The text itself is fixed: this is the format, spelled out.
    let text = fixture_text();
    assert!(text.starts_with(
        "rimedelve-save 1\nkind campaign\nmeta game=0.9.0 saved-at=2026-12-01T10:00:00Z play-ticks=18432 write-counter=7\nblock campaign v1 check=0x"
    ));
    assert!(text.contains("\n  section campaign v1\n    mode standard\n"));
    assert!(text.ends_with("end block\n"));
    assert!(!text.contains('\r'));
}

fn flip(text: &str, at: usize, bit: u8) -> String {
    let mut bytes = text.as_bytes().to_vec();
    bytes[at] ^= 1 << bit;
    String::from_utf8(bytes).expect("an ASCII flip stays ASCII")
}

#[test]
fn a_changed_byte_fails_only_its_own_block() {
    let text = fixture_text();
    let original = read(&text).expect("reads");
    let campaign = region(&text, "campaign");
    let journal = region(&text, "journal");
    let meta_end = campaign.start;
    let kind_end = text.find("meta ").expect("meta line");
    let (mut header_failures, mut campaign_hits, mut journal_hits, mut meta_cases) = (0, 0, 0, 0);

    for at in 0..text.len() {
        for bit in 0..7 {
            let mutated = flip(&text, at, bit);
            let result = read(&mutated);
            if at < kind_end {
                // The rimedelve-save and kind lines: the header fails, with a typed error.
                assert!(
                    result.is_err(),
                    "byte {at} bit {bit}: a header flip must fail the header"
                );
                header_failures += 1;
            } else if at < meta_end {
                // The meta line is outside every check: it either no longer parses or it
                // parses and every block is untouched.
                match result {
                    Err(_) => {}
                    Ok(raw) => {
                        assert!(raw.damaged.is_empty(), "byte {at} bit {bit}");
                        assert_eq!(raw.document.blocks, original.document.blocks);
                    }
                }
                meta_cases += 1;
            } else if campaign.contains(&at) {
                let raw = result.expect("a block flip never fails the header");
                if at == campaign.end - 1 {
                    // The line break after `end block` is outside every check. Damaged, it
                    // glues the journal's header onto the end line: the campaign still
                    // verifies (its body is intact) and only the glued header is lost.
                    assert_eq!(
                        raw.block("campaign"),
                        original.block("campaign"),
                        "byte {at} bit {bit}: the campaign survives a damaged line break"
                    );
                    assert!(raw.block("journal").is_none() && !raw.damaged.is_empty());
                    continue;
                }
                assert!(
                    raw.block("campaign").is_none(),
                    "byte {at} bit {bit}: a flipped campaign verified"
                );
                assert_eq!(
                    raw.block("journal"),
                    original.block("journal"),
                    "byte {at} bit {bit}: the journal must survive a campaign flip"
                );
                assert!(!raw.damaged.is_empty());
                campaign_hits += 1;
            } else {
                assert!(journal.contains(&at));
                let raw = result.expect("a block flip never fails the header");
                if at == journal.end - 1 {
                    // The last line break, damaged: the end line still ends the block, whose
                    // body is intact, so everything still verifies.
                    assert!(raw.damaged.is_empty(), "byte {at} bit {bit}");
                    assert_eq!(raw.document.blocks, original.document.blocks);
                    continue;
                }
                assert!(
                    raw.block("journal").is_none(),
                    "byte {at} bit {bit}: a flipped journal verified"
                );
                assert_eq!(
                    raw.block("campaign"),
                    original.block("campaign"),
                    "byte {at} bit {bit}: the campaign must survive a journal flip"
                );
                assert!(!raw.damaged.is_empty());
                journal_hits += 1;
            }
        }
    }
    assert!(header_failures > 0 && campaign_hits > 0 && journal_hits > 0 && meta_cases > 0);
}

#[test]
fn a_flipped_byte_and_a_truncated_journal_keep_the_campaign() {
    let text = fixture_text();
    let original = read(&text).expect("reads");
    let journal = region(&text, "journal");

    // A byte flip at every journal position, every bit.
    for at in journal.clone() {
        for bit in 0..7 {
            let raw = read(&flip(&text, at, bit)).expect("reads");
            assert_eq!(
                raw.block("campaign"),
                original.block("campaign"),
                "byte {at} bit {bit}"
            );
            if at == journal.end - 1 {
                // The final line break is outside the check: the journal still verifies.
                assert_eq!(raw.block("journal"), original.block("journal"));
                assert!(raw.damaged.is_empty());
                continue;
            }
            assert!(raw.block("journal").is_none());
            assert_eq!(
                raw.damaged.len(),
                1,
                "byte {at} bit {bit}: one damaged block"
            );
        }
    }

    // Every truncation length inside the journal block.
    for cut in journal.start..journal.end {
        let raw = read(&text[..cut]).expect("a truncated journal still has a good header");
        assert_eq!(
            raw.block("campaign"),
            original.block("campaign"),
            "cut at {cut}"
        );
        if cut == journal.end - 1 {
            // Only the final line break is missing: the end line is there and the body is
            // whole, so the journal verifies.
            assert_eq!(
                raw.block("journal"),
                original.block("journal"),
                "cut at {cut}"
            );
        } else if cut > journal.start {
            // Some of the journal is there but not all of it: it must not verify.
            assert!(raw.block("journal").is_none(), "cut at {cut}");
            assert_eq!(raw.damaged.len(), 1, "cut at {cut}");
        }
    }
    // With the whole text the journal verifies too.
    assert!(read(&text).expect("reads").block("journal").is_some());
}

#[test]
fn a_newer_container_version_is_refused_with_both_numbers() {
    let text = fixture_text();
    let newer = text.replacen("rimedelve-save 1\n", "rimedelve-save 2\n", 1);
    assert_eq!(
        read(&newer),
        Err(SaveError::NewerContainer {
            found: 2,
            supported: 1
        })
    );
    assert_eq!(
        read(&text.replacen("rimedelve-save 1\n", "rimedelve-save 0\n", 1)),
        Err(SaveError::BadMagic)
    );
}

#[test]
fn an_unknown_section_is_kept_by_the_reader() {
    let mut doc = fixture();
    doc.blocks[0]
        .sections
        .push(section("mystery", 4, &["anything goes"]));
    let raw = read(&write(&doc).expect("writes")).expect("the reader keeps what it does not know");
    assert!(raw.damaged.is_empty());
    let kept = raw
        .block("campaign")
        .and_then(|b| b.section("mystery"))
        .expect("kept");
    assert_eq!(kept.version, 4);
    assert_eq!(kept.lines, vec![line("anything goes")]);
}

#[test]
fn truncated_empty_and_mutated_input_is_an_error_never_a_panic() {
    let text = fixture_text();
    assert_eq!(read(""), Err(SaveError::Empty));
    assert!(matches!(
        read_bytes(&[0xff, 0xfe, 0x00]),
        Err(SaveError::NotUtf8)
    ));
    assert!(read("not a save at all\n").is_err());
    assert!(matches!(
        read(&"x".repeat(2 << 20)),
        Err(SaveError::TooLarge { .. })
    ));

    // Every truncation length.
    for cut in 0..=text.len() {
        if text.is_char_boundary(cut) {
            let _ = read(&text[..cut]);
        }
    }

    // 10,000 seeded mutations: a few random byte changes, insertions and deletions.
    let mut rng = Xorshift(0x9e37_79b9_7f4a_7c15);
    let mut verified_after_mutation = 0usize;
    for _ in 0..10_000 {
        let mut bytes = text.as_bytes().to_vec();
        for _ in 0..=rng.below(4) {
            let at = rng.below(bytes.len());
            match rng.below(3) {
                0 => bytes[at] = u8::try_from(rng.below(256)).unwrap_or(0),
                1 => bytes.insert(at, b"\n\r \t=x0"[rng.below(7)]),
                _ => {
                    bytes.remove(at);
                }
            }
            if bytes.is_empty() {
                bytes.push(b'x');
            }
        }
        if let Ok(raw) = read_bytes(&bytes) {
            // Whatever verified is a faithful block: writing it back gives the same check.
            for block in &raw.document.blocks {
                let recorded = block
                    .recorded
                    .as_ref()
                    .expect("a read block records its check")
                    .check;
                let single = Document {
                    kind: raw.document.kind,
                    meta: raw.document.meta.clone(),
                    blocks: vec![block.clone()],
                };
                let rewritten = write(&single).expect("a verified block writes");
                assert!(
                    rewritten.contains(&format!("check={}\n", fmt_hex64(recorded))),
                    "a verified block must rewrite to its own check"
                );
            }
            verified_after_mutation += raw.document.blocks.len();
        }
    }
    assert!(
        verified_after_mutation > 0,
        "some mutations leave a block intact (a meta or blank-line change)"
    );
}

#[test]
fn integers_at_the_type_limits_round_trip() {
    let mut doc = fixture();
    doc.meta.play_ticks = u64::MAX;
    doc.meta.write_counter = u64::MAX;
    doc.blocks[0].sections.push(section(
        "limits",
        1,
        &[&format!(
            "ints u16={} u64={} i16={} i64={} zero=0",
            u16::MAX,
            u64::MAX,
            i16::MIN,
            i64::MIN
        )],
    ));
    let text = write(&doc).expect("writes");
    let raw = read(&text).expect("reads");
    assert_eq!(raw.document.meta.play_ticks, u64::MAX);
    assert_eq!(raw.document.meta.write_counter, u64::MAX);
    let ints = &raw
        .block("campaign")
        .and_then(|b| b.section("limits"))
        .expect("limits")
        .lines[0];
    assert_eq!(ints.field("u16").and_then(parse_u16), Some(u16::MAX));
    assert_eq!(ints.field("u64").and_then(parse_u64), Some(u64::MAX));
    assert_eq!(
        ints.field("i16").and_then(parse_i64),
        Some(i64::from(i16::MIN))
    );
    assert_eq!(ints.field("i64").and_then(parse_i64), Some(i64::MIN));
    assert_eq!(ints.u64_field("zero"), Some(0));
    assert_eq!(parse_hex64(&fmt_hex64(u64::MAX)), Some(u64::MAX));
    assert_eq!(write(&raw.document).expect("writes again"), text);
}

#[test]
fn crlf_is_accepted_and_written_as_lf() {
    let text = fixture_text();
    let crlf = text.replace('\n', "\r\n");
    assert_ne!(crlf, text);
    let raw = read(&crlf).expect("a CRLF save verifies, the reader normalises before the checks");
    assert!(raw.damaged.is_empty());
    assert_eq!(raw.document.blocks.len(), 2);
    assert_eq!(
        write(&raw.document).expect("writes"),
        text,
        "and it is written as LF"
    );
    // A byte order mark from a Windows editor is dropped too.
    assert!(
        read(&format!("\u{feff}{text}"))
            .expect("reads")
            .damaged
            .is_empty()
    );
    // A lone carriage return is not a line end: it is damage the check sees.
    let lone = text.replacen("mode standard\n", "mode standard\r", 1);
    assert!(read(&lone).expect("reads").block("campaign").is_none());
}

/// A block's name, its recorded check and its recorded section digests.
type Recorded = (String, u64, Vec<(String, u64)>);

fn checks_and_digests(raw: &Raw) -> Vec<Recorded> {
    raw.document
        .blocks
        .iter()
        .map(|b| {
            let r = b.recorded.as_ref().expect("recorded");
            (b.name.clone(), r.check, r.digests.clone())
        })
        .collect()
}

#[test]
fn the_meta_line_is_not_part_of_any_check_or_digest() {
    let a = fixture();
    let mut b = fixture();
    b.meta.saved_at = "2030-01-01T00:00:00Z".to_string();
    b.meta.write_counter = 99;
    b.meta.play_ticks = 5;
    b.meta.game = "9.9.9".to_string();
    b.meta.extra.insert("note".to_string(), "hello".to_string());
    let (ta, tb) = (write(&a).expect("writes"), write(&b).expect("writes"));
    assert_ne!(ta, tb);
    let (ra, rb) = (read(&ta).expect("reads"), read(&tb).expect("reads"));
    assert_eq!(checks_and_digests(&ra), checks_and_digests(&rb));
    assert_eq!(
        rb.document.meta.extra.get("note").map(String::as_str),
        Some("hello")
    );
    // The meta is the only difference between the texts.
    let strip = |t: &str| {
        t.lines()
            .filter(|l| !l.starts_with("meta "))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&ta), strip(&tb));
}

#[test]
fn the_writer_refuses_what_it_cannot_write_faithfully() {
    let mut doc = fixture();
    doc.blocks.push(journal_block());
    assert_eq!(
        write(&doc),
        Err(SaveError::DuplicateBlock {
            name: "journal".to_string()
        })
    );

    let mut doc = fixture();
    doc.blocks[0]
        .head
        .push(line("digests ruin=0x0000000000000000"));
    assert!(matches!(write(&doc), Err(SaveError::BadToken(_))));

    let mut doc = fixture();
    doc.blocks[0].sections.push(section("ruin", 1, &["again"]));
    assert!(matches!(
        write(&doc),
        Err(SaveError::DuplicateSection { .. })
    ));

    let mut doc = fixture();
    doc.blocks[0].name = "Bad Name".to_string();
    assert!(matches!(write(&doc), Err(SaveError::BadToken(_))));

    let mut doc = fixture();
    let big = "x".repeat(200);
    for i in 0..400 {
        doc.blocks[1].head.push(line(&format!("pad {i} {big}")));
    }
    assert!(
        matches!(write(&doc), Err(SaveError::TooLarge { .. })),
        "a journal over 64 KB"
    );

    // Line text the format cannot hold is refused when the line is built.
    assert!(Line::new("two\nlines").is_err());
}

#[test]
fn a_section_that_digests_wrong_or_a_missing_digests_line_damages_its_block() {
    // A section line changed and nothing recomputed: the block check fails before any digest.
    let text = fixture_text();
    let ruin_line = text.find("    descents 3\n").expect("ruin line");
    let tampered_body = text.replacen("descents 3", "descents 4", 1);
    let raw = read(&tampered_body).expect("reads");
    assert!(
        raw.block("campaign").is_none(),
        "the block check fails first"
    );
    assert!(matches!(
        raw.damage_of("campaign").map(|d| &d.error),
        Some(SaveError::BlockCheck { .. })
    ));
    assert!(ruin_line > 0);

    // Hand-build a block whose check is right and whose digests line is missing.
    let body = "  section a v1\n    x 1\n";
    let check = rimedelve_save::codec::fnv1a_parts(&[b"campaign v1\n", body.as_bytes()]);
    let text = format!(
        "rimedelve-save 1\nkind campaign\nmeta game=- saved-at=- play-ticks=0 write-counter=0\nblock campaign v1 check={}\n{body}end block\n",
        fmt_hex64(check)
    );
    let raw = read(&text).expect("reads");
    assert_eq!(
        raw.damage_of("campaign").map(|d| d.error.clone()),
        Some(SaveError::MissingDigests {
            block: "campaign".to_string()
        })
    );

    // And one whose digests line is wrong although the block check is right.
    let body = "  digests a=0x0000000000000001\n  section a v1\n    x 1\n";
    let check = rimedelve_save::codec::fnv1a_parts(&[b"campaign v1\n", body.as_bytes()]);
    let text = format!(
        "rimedelve-save 1\nkind campaign\nmeta game=- saved-at=- play-ticks=0 write-counter=0\nblock campaign v1 check={}\n{body}end block\n",
        fmt_hex64(check)
    );
    let raw = read(&text).expect("reads");
    assert!(matches!(
        raw.damage_of("campaign").map(|d| &d.error),
        Some(SaveError::SectionDigest { .. })
    ));
}
