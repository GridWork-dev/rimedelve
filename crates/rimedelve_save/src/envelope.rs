//! The envelope: the canonical text container, its strict reader and its writer.
//!
//! ```text
//! rimedelve-save 1
//! kind settings
//! meta game=0.0.0 saved-at=- play-ticks=0 write-counter=7
//! block <name> v<N> check=0x...
//!   <head lines>
//!   digests <section>=0x... ...
//!   section <name> v<N>
//!     <section lines>
//! end block
//! ```
//!
//! There is no whole-file checksum. Each block carries its own `check`, the FNV-1a of
//! `"<name> v<version>\n"` followed by the block's body: every line between its header and
//! `end block`, with its indentation and line break. So damage inside one block fails that block
//! and no other ([`Raw::damaged`]). The `meta` line is outside every check.
//!
//! Each section has a digest of its own: the FNV-1a of `"<name> v<version>\n"` and the section's
//! lines, without their indentation but with their line breaks. The block's `digests` line records
//! them; a block with no sections has no such line. They are checked on the bytes as read. A check
//! or digest is 64 bits, written as `0x` and sixteen small hex digits.

use crate::codec::{
    Line, fmt_hex64, fnv1a, fnv1a_parts, is_name, normalise, parse_hex64, parse_u16, parse_u64,
};
use crate::errors::{DamagedBlock, SaveError};
use std::collections::BTreeMap;

/// The container version this build writes and the newest it reads.
pub const CONTAINER_VERSION: u16 = 1;
/// The longest text `read` accepts, whatever it holds.
pub const MAX_FILE_BYTES: usize = 1 << 20;
/// The most a campaign block may hold.
pub const CAMPAIGN_BLOCK_MAX: usize = 128 * 1024;
/// The most a journal block may hold.
pub const JOURNAL_BLOCK_MAX: usize = 64 * 1024;
/// The most a settings block may hold.
pub const SETTINGS_BLOCK_MAX: usize = 32 * 1024;

/// The byte limit of a block's body, by name. Other names get the campaign limit.
pub fn block_limit(name: &str) -> usize {
    match name {
        "journal" => JOURNAL_BLOCK_MAX,
        "settings" => SETTINGS_BLOCK_MAX,
        _ => CAMPAIGN_BLOCK_MAX,
    }
}

/// What a document holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Campaign,
    Settings,
}

impl Kind {
    /// The word on the `kind` line.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Campaign => "campaign",
            Kind::Settings => "settings",
        }
    }

    fn parse(word: &str) -> Option<Kind> {
        match word {
            "campaign" => Some(Kind::Campaign),
            "settings" => Some(Kind::Settings),
            _ => None,
        }
    }
}

/// The `meta` line: what a list of files can show and what the stores compare. It is outside every
/// check and digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    /// The build that wrote the file (`-` when unknown).
    pub game: String,
    /// When it was written, as the client formats it (`-` when unknown). Display only: the
    /// game never reads it and nothing hashes it.
    pub saved_at: String,
    /// Play time in ticks; 0 in a settings document.
    pub play_ticks: u64,
    /// Bumped by the writer on every save; the stores use it to reject a stale write.
    pub write_counter: u64,
    /// Meta keys this build does not know, kept sorted and written back.
    pub extra: BTreeMap<String, String>,
}

impl Default for Meta {
    fn default() -> Meta {
        Meta {
            game: "-".to_string(),
            saved_at: "-".to_string(),
            play_ticks: 0,
            write_counter: 0,
            extra: BTreeMap::new(),
        }
    }
}

impl Meta {
    fn line(&self) -> Result<String, SaveError> {
        let mut line = Line::build("meta")
            .field("game", &self.game)
            .field("saved-at", &self.saved_at)
            .field("play-ticks", self.play_ticks)
            .field("write-counter", self.write_counter);
        for (k, v) in &self.extra {
            line = line.field(k, v);
        }
        let line = line.finish()?;
        // A value with `=` or a key that collides with a known one would not read back.
        Meta::parse(&line).map(|_| line.as_str().to_string())
    }

    fn parse(line: &Line) -> Result<Meta, SaveError> {
        let bad = |reason: &str| SaveError::BadMeta(reason.to_string());
        let mut meta = Meta::default();
        let (mut game, mut saved, mut ticks, mut counter) = (false, false, false, false);
        for word in line.args() {
            let (k, v) = word
                .split_once('=')
                .ok_or_else(|| bad("a word without ="))?;
            if k.is_empty() || v.is_empty() || v.contains('=') {
                return Err(bad("an empty or doubled field"));
            }
            match k {
                "game" if !game => {
                    game = true;
                    meta.game = v.to_string();
                }
                "saved-at" if !saved => {
                    saved = true;
                    meta.saved_at = v.to_string();
                }
                "play-ticks" if !ticks => {
                    ticks = true;
                    meta.play_ticks =
                        parse_u64(v).ok_or_else(|| bad("play-ticks is not a number"))?;
                }
                "write-counter" if !counter => {
                    counter = true;
                    meta.write_counter =
                        parse_u64(v).ok_or_else(|| bad("write-counter is not a number"))?;
                }
                "game" | "saved-at" | "play-ticks" | "write-counter" => {
                    return Err(bad("a field twice"));
                }
                _ => {
                    if meta.extra.insert(k.to_string(), v.to_string()).is_some() {
                        return Err(bad("a field twice"));
                    }
                }
            }
        }
        if game && saved && ticks && counter {
            Ok(meta)
        } else {
            Err(bad("a required field is missing"))
        }
    }
}

/// One section: a named, versioned list of lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub version: u16,
    pub lines: Vec<Line>,
    /// The section's canonical bytes exactly as read (`None` for one built in memory). Code that
    /// rewrites `lines` leaves this alone, so the digest can still be compared with what was read.
    pub original: Option<String>,
}

impl Section {
    /// A section built in memory.
    pub fn new(name: &str, version: u16, lines: Vec<Line>) -> Section {
        Section {
            name: name.to_string(),
            version,
            lines,
            original: None,
        }
    }

    /// The canonical bytes the digest covers: the header, then each line and a newline.
    pub fn canonical_bytes(&self) -> String {
        let mut out = format!("{} v{}\n", self.name, self.version);
        for line in &self.lines {
            out.push_str(line.as_str());
            out.push('\n');
        }
        out
    }

    /// The digest of the current lines.
    pub fn digest(&self) -> u64 {
        fnv1a(self.canonical_bytes().as_bytes())
    }

    /// The digest of the bytes as read, if this section was read.
    pub fn original_digest(&self) -> Option<u64> {
        self.original.as_ref().map(|text| fnv1a(text.as_bytes()))
    }
}

/// What the reader recorded about a block it accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// The `check` on the block header.
    pub check: u64,
    /// The `digests` line: section name and digest, in file order.
    pub digests: Vec<(String, u64)>,
}

/// One block: head lines, then sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub version: u16,
    /// Lines before the first section, in order. The key `digests` is reserved: the writer
    /// computes that line and refuses a head line of that name.
    pub head: Vec<Line>,
    pub sections: Vec<Section>,
    /// Set by the reader; the writer ignores it.
    pub recorded: Option<Recorded>,
}

impl Block {
    /// A block built in memory.
    pub fn new(name: &str, version: u16, head: Vec<Line>, sections: Vec<Section>) -> Block {
        Block {
            name: name.to_string(),
            version,
            head,
            sections,
            recorded: None,
        }
    }

    /// The first head line with `key`.
    pub fn head_line(&self, key: &str) -> Option<&Line> {
        self.head.iter().find(|l| l.key() == key)
    }

    /// The section named `name`.
    pub fn section(&self, name: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.name == name)
    }

    /// The block's body as the writer writes it, without the header and `end block`: the head
    /// lines, the `digests` line and the sections, sorted by name.
    fn body(&self) -> Result<String, SaveError> {
        let mut body = String::new();
        for line in &self.head {
            if line.key() == "digests" {
                return Err(SaveError::BadToken("digests".to_string()));
            }
            body.push_str("  ");
            body.push_str(line.as_str());
            body.push('\n');
        }
        let mut sections: Vec<&Section> = self.sections.iter().collect();
        sections.sort_by(|a, b| a.name.cmp(&b.name));
        for pair in sections.windows(2) {
            if pair[0].name == pair[1].name {
                return Err(SaveError::DuplicateSection {
                    block: self.name.clone(),
                    section: pair[0].name.clone(),
                });
            }
        }
        for s in &sections {
            if !is_name(&s.name) {
                return Err(SaveError::BadToken(s.name.clone()));
            }
        }
        if !sections.is_empty() {
            let mut digests = Line::build("digests");
            for s in &sections {
                digests = digests.hex_field(&s.name, s.digest());
            }
            body.push_str("  ");
            body.push_str(digests.finish()?.as_str());
            body.push('\n');
        }
        for s in sections {
            body.push_str(&format!("  section {} v{}\n", s.name, s.version));
            for line in &s.lines {
                body.push_str("    ");
                body.push_str(line.as_str());
                body.push('\n');
            }
        }
        Ok(body)
    }
}

/// A document: what [`write`] takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub kind: Kind,
    pub meta: Meta,
    pub blocks: Vec<Block>,
}

impl Document {
    /// The block named `name`.
    pub fn block(&self, name: &str) -> Option<&Block> {
        self.blocks.iter().find(|b| b.name == name)
    }
}

/// The check of a block: FNV-1a of `"<name> v<version>\n"` and the body.
fn block_check(name: &str, version: u16, body: &str) -> u64 {
    fnv1a_parts(&[format!("{name} v{version}\n").as_bytes(), body.as_bytes()])
}

/// Writes `doc` as canonical text: LF line ends, blocks and sections sorted by name, the
/// `digests` line and every `check` computed here. The same document always gives the same
/// bytes.
///
/// It refuses what it cannot write faithfully: a bad name, a duplicate, a block or a document over
/// its limit, a reserved head line.
pub fn write(doc: &Document) -> Result<String, SaveError> {
    let mut blocks: Vec<&Block> = doc.blocks.iter().collect();
    blocks.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = format!(
        "rimedelve-save {CONTAINER_VERSION}\nkind {}\n{}\n",
        doc.kind.as_str(),
        doc.meta.line()?
    );
    for (i, b) in blocks.iter().enumerate() {
        if !is_name(&b.name) {
            return Err(SaveError::BadToken(b.name.clone()));
        }
        if i > 0 && blocks[i - 1].name == b.name {
            return Err(SaveError::DuplicateBlock {
                name: b.name.clone(),
            });
        }
        let body = b.body()?;
        let limit = block_limit(&b.name);
        if body.len() > limit {
            return Err(SaveError::TooLarge {
                what: format!("block {:?}", b.name),
                bytes: body.len(),
                limit,
            });
        }
        out.push_str(&format!(
            "block {} v{} check={}\n{body}end block\n",
            b.name,
            b.version,
            fmt_hex64(block_check(&b.name, b.version, &body))
        ));
    }
    if out.len() > MAX_FILE_BYTES {
        return Err(SaveError::TooLarge {
            what: "the document".to_string(),
            bytes: out.len(),
            limit: MAX_FILE_BYTES,
        });
    }
    Ok(out)
}

/// What [`read`] found: the header, the blocks that verified and the ones that did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raw {
    /// The container version as read.
    pub container: u16,
    /// The verified part, as a document.
    pub document: Document,
    /// Blocks that failed framing, the `check`, the structure or the section digests, in
    /// file order. The other blocks are still in `document`.
    pub damaged: Vec<DamagedBlock>,
}

impl Raw {
    /// The verified block named `name`.
    pub fn block(&self, name: &str) -> Option<&Block> {
        self.document.block(name)
    }

    /// The damage record of the block named `name`, if it was damaged.
    pub fn damage_of(&self, name: &str) -> Option<&DamagedBlock> {
        self.damaged.iter().find(|d| d.name == name)
    }
}

/// Reads bytes as UTF-8 and then as a document.
pub fn read_bytes(bytes: &[u8]) -> Result<Raw, SaveError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(SaveError::TooLarge {
            what: "the file".to_string(),
            bytes: bytes.len(),
            limit: MAX_FILE_BYTES,
        });
    }
    read(std::str::from_utf8(bytes).map_err(|_| SaveError::NotUtf8)?)
}

/// The first three lines, parsed. Everything the stores need to arbitrate on is here.
struct Header {
    container: u16,
    kind: Kind,
    meta: Meta,
    /// Byte length of the three lines.
    len: usize,
}

fn parse_header(text: &str) -> Result<Header, SaveError> {
    if text.is_empty() {
        return Err(SaveError::Empty);
    }
    let mut pieces = text.split_inclusive('\n');
    let mut len = 0;
    let mut next_line = |what: &'static str| -> Result<&str, SaveError> {
        let piece = pieces.next().ok_or(SaveError::Truncated { what })?;
        len += piece.len();
        piece
            .strip_suffix('\n')
            .ok_or(SaveError::Truncated { what })
    };
    let magic = next_line("the rimedelve-save line")?;
    let container = magic
        .strip_prefix("rimedelve-save ")
        .and_then(parse_u16)
        .filter(|&v| v >= 1)
        .ok_or(SaveError::BadMagic)?;
    if container > CONTAINER_VERSION {
        return Err(SaveError::NewerContainer {
            found: container,
            supported: CONTAINER_VERSION,
        });
    }
    let kind_line = next_line("the kind line")?;
    let kind = kind_line
        .strip_prefix("kind ")
        .ok_or_else(|| SaveError::BadKind(kind_line.to_string()))
        .and_then(|w| Kind::parse(w).ok_or_else(|| SaveError::BadKind(w.to_string())))?;
    let meta_line = next_line("the meta line")?;
    let line = Line::new(meta_line).map_err(|_| SaveError::BadMeta("not a line".to_string()))?;
    if line.key() != "meta" {
        return Err(SaveError::BadMeta("no meta line".to_string()));
    }
    let meta = Meta::parse(&line)?;
    Ok(Header {
        container,
        kind,
        meta,
        len,
    })
}

/// The `write-counter` of a document, read from its first three lines only. This is the
/// revision the stores arbitrate on; it needs no block to verify.
pub fn peek_revision(text: &str) -> Option<u64> {
    peek_header(text).map(|h| h.meta.write_counter)
}

/// The longest header `peek_*` looks at: three short lines. A longer one is not read.
pub const MAX_HEADER_BYTES: usize = 4096;

fn peek_header(text: &str) -> Option<Header> {
    // Only a bounded prefix is normalised and parsed, so peeking costs the same for a
    // 1 MiB file as for a header.
    let mut end = text.len().min(MAX_HEADER_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = normalise(&text[..end]);
    parse_header(&prefix).ok()
}

/// The kind of a document, read from its first lines only.
pub fn peek_kind(text: &str) -> Option<Kind> {
    peek_header(text).map(|h| h.kind)
}

/// Whether `text` reads with no damaged block. Before a store keeps a file as the backup it asks
/// for more: see [`crate::store::classify`].
pub fn is_sound(text: &str) -> bool {
    read(text).is_ok_and(|raw| raw.damaged.is_empty())
}

struct Open {
    /// Header fields when the header line parsed; `None` for a junk region.
    header: Option<(String, u16, u64)>,
    /// 1-based number of the line that opened the region.
    line_no: usize,
    /// Byte offsets of the body in the normalised text.
    body_start: usize,
    body_end: usize,
}

/// Reads a document. Errors only for a bad header (the first three lines) or an empty or
/// oversized text; a damaged block is reported in [`Raw::damaged`] and the other blocks still
/// load.
pub fn read(text: &str) -> Result<Raw, SaveError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(SaveError::TooLarge {
            what: "the file".to_string(),
            bytes: text.len(),
            limit: MAX_FILE_BYTES,
        });
    }
    let text = normalise(text);
    let header = parse_header(&text)?;
    let mut raw = Raw {
        container: header.container,
        document: Document {
            kind: header.kind,
            meta: header.meta,
            blocks: Vec::new(),
        },
        damaged: Vec::new(),
    };

    let mut open: Option<Open> = None;
    let mut offset = header.len;
    // Line numbers count from 1; the header took the first three.
    for (line_no, piece) in (4..).zip(text[header.len..].split_inclusive('\n')) {
        let start = offset;
        offset += piece.len();
        let line = piece.strip_suffix('\n').unwrap_or(piece);
        if line.starts_with(' ') {
            match open.as_mut() {
                Some(o) => o.body_end = offset,
                None => {
                    open = Some(Open {
                        header: None,
                        line_no,
                        body_start: start,
                        body_end: offset,
                    });
                }
            }
        } else if line.starts_with("end block") {
            // Any line that starts with `end block` ends the block, and the rest of the
            // line is dropped. The line break after it is not covered by any check, so a
            // damaged one glues the next header onto this line: the block it ends still
            // verifies (its body is intact) and only the glued header is lost. A last
            // block whose final line break is missing is accepted for the same reason.
            match open.take() {
                Some(mut o) => {
                    o.body_end = start;
                    finish(&mut raw, &text, o, true);
                }
                None => raw.damaged.push(DamagedBlock {
                    name: String::new(),
                    error: SaveError::BadBlockHeader { line: line_no },
                }),
            }
        } else if let Some(h) = parse_block_header(line).filter(|_| piece.ends_with('\n')) {
            if let Some(o) = open.take() {
                finish(&mut raw, &text, o, false);
            }
            open = Some(Open {
                header: Some(h),
                line_no,
                body_start: offset,
                body_end: offset,
            });
        } else if line.is_empty() && open.is_none() {
            // A blank line between blocks is outside every check and means nothing.
        } else {
            match open.as_mut() {
                // Junk inside a block is body text; the check or the structure will refuse it.
                Some(o) => o.body_end = offset,
                None => {
                    open = Some(Open {
                        header: None,
                        line_no,
                        body_start: start,
                        body_end: offset,
                    });
                }
            }
        }
    }
    if let Some(o) = open.take() {
        finish(&mut raw, &text, o, false);
    }
    Ok(raw)
}

fn parse_block_header(line: &str) -> Option<(String, u16, u64)> {
    let mut words = line.split(' ');
    if words.next()? != "block" {
        return None;
    }
    let name = words.next()?;
    let version = words.next()?.strip_prefix('v').and_then(parse_u16)?;
    let check = words.next()?.strip_prefix("check=").and_then(parse_hex64)?;
    if words.next().is_some() || !is_name(name) {
        return None;
    }
    Some((name.to_string(), version, check))
}

/// Closes a region: a verified block goes to the document, anything else to `damaged`.
fn finish(raw: &mut Raw, text: &str, open: Open, terminated: bool) {
    let Some((name, version, check)) = open.header else {
        raw.damaged.push(DamagedBlock {
            name: String::new(),
            error: SaveError::BadBlockHeader { line: open.line_no },
        });
        return;
    };
    let damage = |error| DamagedBlock {
        name: name.clone(),
        error,
    };
    if !terminated {
        raw.damaged
            .push(damage(SaveError::BlockUnterminated { name: name.clone() }));
        return;
    }
    let body = &text[open.body_start..open.body_end];
    let limit = block_limit(&name);
    if body.len() > limit {
        raw.damaged.push(damage(SaveError::TooLarge {
            what: format!("block {name:?}"),
            bytes: body.len(),
            limit,
        }));
        return;
    }
    let found = block_check(&name, version, body);
    if found != check {
        raw.damaged.push(damage(SaveError::BlockCheck {
            name: name.clone(),
            expected: check,
            found,
        }));
        return;
    }
    if raw.document.blocks.iter().any(|b| b.name == name) {
        raw.damaged
            .push(damage(SaveError::DuplicateBlock { name: name.clone() }));
        return;
    }
    match parse_body(&name, version, check, body) {
        Ok(block) => raw.document.blocks.push(block),
        Err(error) => raw.damaged.push(damage(error)),
    }
}

/// Parses a block body whose `check` matched into head lines and sections, and checks each
/// section against the digests the block recorded.
fn parse_body(name: &str, version: u16, check: u64, body: &str) -> Result<Block, SaveError> {
    let malformed = |line: usize, reason: &'static str| SaveError::Malformed {
        block: name.to_string(),
        line,
        reason,
    };
    let mut head: Vec<Line> = Vec::new();
    let mut sections: Vec<Section> = Vec::new();
    let mut originals: Vec<String> = Vec::new();
    let mut digests: Option<Vec<(String, u64)>> = None;

    for (i, line) in body.lines().enumerate() {
        let n = i + 1;
        if let Some(rest) = line.strip_prefix("    ") {
            let (Some(section), Some(original)) = (sections.last_mut(), originals.last_mut())
            else {
                return Err(malformed(n, "a section line before any section"));
            };
            let l = Line::new(rest).map_err(|_| malformed(n, "a line with a bad character"))?;
            original.push_str(l.as_str());
            original.push('\n');
            section.lines.push(l);
        } else if let Some(rest) = line.strip_prefix("  ") {
            if let Some(header) = rest.strip_prefix("section ") {
                let mut words = header.split(' ');
                let (Some(sname), Some(v), None) = (words.next(), words.next(), words.next())
                else {
                    return Err(malformed(n, "a bad section header"));
                };
                let sversion = v
                    .strip_prefix('v')
                    .and_then(parse_u16)
                    .ok_or_else(|| malformed(n, "a bad section version"))?;
                if !is_name(sname) {
                    return Err(malformed(n, "a bad section name"));
                }
                if sections.iter().any(|s| s.name == sname) {
                    return Err(SaveError::DuplicateSection {
                        block: name.to_string(),
                        section: sname.to_string(),
                    });
                }
                sections.push(Section::new(sname, sversion, Vec::new()));
                originals.push(format!("{sname} v{sversion}\n"));
            } else {
                if !sections.is_empty() {
                    return Err(malformed(n, "a head line after a section"));
                }
                let l = Line::new(rest).map_err(|_| malformed(n, "a line with a bad character"))?;
                if l.key() == "digests" {
                    if digests.is_some() {
                        return Err(malformed(n, "two digests lines"));
                    }
                    let mut list = Vec::new();
                    for word in l.args() {
                        let (k, v) = word
                            .split_once('=')
                            .ok_or_else(|| malformed(n, "a digest without ="))?;
                        let v = parse_hex64(v).ok_or_else(|| malformed(n, "a bad digest"))?;
                        list.push((k.to_string(), v));
                    }
                    digests = Some(list);
                } else {
                    head.push(l);
                }
            }
        } else {
            return Err(malformed(n, "a line that is not indented"));
        }
    }
    for (s, original) in sections.iter_mut().zip(originals) {
        s.original = Some(original);
    }
    if sections.is_empty() {
        if digests.is_some() {
            return Err(SaveError::MissingDigests {
                block: name.to_string(),
            });
        }
    } else {
        let list = digests.as_ref().ok_or_else(|| SaveError::MissingDigests {
            block: name.to_string(),
        })?;
        if list.len() != sections.len() {
            return Err(SaveError::MissingDigests {
                block: name.to_string(),
            });
        }
        for s in &sections {
            let recorded = list
                .iter()
                .find(|(k, _)| *k == s.name)
                .map(|(_, v)| *v)
                .ok_or_else(|| SaveError::MissingDigests {
                    block: name.to_string(),
                })?;
            let found = s.original_digest().unwrap_or(0);
            if found != recorded {
                return Err(SaveError::SectionDigest {
                    block: name.to_string(),
                    section: s.name.clone(),
                    expected: recorded,
                    found,
                });
            }
        }
    }
    Ok(Block {
        name: name.to_string(),
        version,
        head,
        sections,
        recorded: Some(Recorded {
            check,
            digests: digests.unwrap_or_default(),
        }),
    })
}
