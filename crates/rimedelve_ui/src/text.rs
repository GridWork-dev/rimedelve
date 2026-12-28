//! String tables as data.
//!
//! A table is a UTF-8 file, one entry per line:
//!
//! ```text
//! @locale en
//! @name English
//! @font fusion-pixel-12-latin
//! @plural one-other
//! @wrap words
//! hud.torch = torch {n}
//! msg.attacked = you hit {kind:key} -{damage} ({left} left)
//! count.workers[one] = {n} worker at home
//! count.workers[other] = {n} workers at home
//! ```
//!
//! - Keys are dotted lower-case ids (`a-z 0-9 . _ -`). `key.short` is an optional shorter
//!   variant a panel tries when the long text does not fit.
//! - `{name}` is replaced by the argument `name` (an integer or text); a missing argument shows
//!   as `{name}`. `{name:key}` takes the argument as the name of another key and uses that key's
//!   text, so names are translatable. Plural variants `key[category]` are chosen by the integer
//!   argument `n` with the locale's plural rule ([`crate::plural`]).
//! - Escapes: `\n` a newline, `\{` and `\}` braces, `\\` a backslash.
//! - `@plural NAME` and `@wrap NAME` name the data files `plural-NAME.txt` and `wrap-NAME.txt`.
//!   `@args fullwidth` maps every substituted argument to full-width forms (the test locale).
//!
//! Lookup falls back from the locale to English, then to the key itself; every lookup the
//! locale could not answer is counted ([`Strings::miss_count`]). English is embedded in the
//! binary ([`Strings::english`]) and is the only locale that ships; any other locale is a set of
//! files given at run time, so a language is added with files only. Nothing here panics on bad
//! input.

use crate::atlas::UiAtlas;
use crate::plural::{Category, Plural, PluralError};
use crate::wrap::{WrapError, WrapRule};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The shipped English table, plural rule and wrap rule, embedded so the game cannot start without
/// text.
const EN_TABLE: &str = include_str!("../../../assets/text/en.txt");
const EN_PLURAL: &str = include_str!("../../../assets/text/plural-one-other.txt");
const EN_WRAP: &str = include_str!("../../../assets/text/wrap-words.txt");
/// The shipped list of locales.
pub const SHIPPED_LOCALES: &str = include_str!("../../../assets/text/locales.txt");

/// One argument of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    Int(i64),
    Text(String),
    /// A name that lives in the table under `key`, with the plain text to use when the table
    /// has no such key (an enemy the rules file names but no locale does).
    Key {
        key: String,
        fallback: String,
    },
}

/// The named arguments of a message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args(BTreeMap<String, Arg>);

impl Args {
    pub fn new() -> Args {
        Args(BTreeMap::new())
    }

    /// Adds an integer argument.
    pub fn int(mut self, name: &str, value: i64) -> Args {
        self.0.insert(name.to_string(), Arg::Int(value));
        self
    }

    /// Adds a text argument (for `{name:key}`, the text is a key).
    pub fn text(mut self, name: &str, value: &str) -> Args {
        self.0
            .insert(name.to_string(), Arg::Text(value.to_string()));
        self
    }

    /// Adds a name argument for `{name:key}`: the text of `key`, or `fallback` when the table
    /// has no such key.
    pub fn key(mut self, name: &str, key: &str, fallback: &str) -> Args {
        self.0.insert(
            name.to_string(),
            Arg::Key {
                key: key.to_string(),
                fallback: fallback.to_string(),
            },
        );
        self
    }

    pub fn get(&self, name: &str) -> Option<&Arg> {
        self.0.get(name)
    }
}

/// How substituted arguments are changed after formatting. Data: `@args` in the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgMap {
    Identity,
    /// ASCII `!` to `~` to U+FF01 to U+FF5E, space to U+3000: the pseudo-wide locale.
    FullWidth,
}

impl ArgMap {
    fn apply(self, s: &str) -> String {
        match self {
            ArgMap::Identity => s.to_string(),
            ArgMap::FullWidth => s.chars().map(full_width).collect(),
        }
    }
}

/// The full-width form of an ASCII character (printable ASCII only; others unchanged).
pub fn full_width(c: char) -> char {
    match c {
        ' ' => '\u{3000}',
        '!'..='~' => char::from_u32(u32::from(c) + 0xFEE0).unwrap_or(c),
        other => other,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Lit(String),
    Arg { name: String, key: bool },
}

/// A parsed message: literal text and placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template(Vec<Piece>);

impl Template {
    pub fn pieces(&self) -> &[Piece] {
        &self.0
    }

    /// The placeholder names, with `:key` placeholders marked by a trailing `:key`.
    pub fn placeholders(&self) -> BTreeSet<String> {
        self.0
            .iter()
            .filter_map(|p| match p {
                Piece::Arg { name, key: false } => Some(name.clone()),
                Piece::Arg { name, key: true } => Some(format!("{name}:key")),
                Piece::Lit(_) => None,
            })
            .collect()
    }

    /// Every literal character of the template.
    pub fn literal_chars(&self) -> BTreeSet<char> {
        self.0
            .iter()
            .filter_map(|p| match p {
                Piece::Lit(s) => Some(s.chars()),
                Piece::Arg { .. } => None,
            })
            .flatten()
            .collect()
    }

    /// The template as table text, with each literal character mapped through `map`.
    pub fn serialize(&self, map: impl Fn(char) -> char) -> String {
        let mut out = String::new();
        for p in &self.0 {
            match p {
                Piece::Lit(s) => {
                    for c in s.chars() {
                        match map(c) {
                            '\n' => out.push_str("\\n"),
                            '{' => out.push_str("\\{"),
                            '}' => out.push_str("\\}"),
                            '\\' => out.push_str("\\\\"),
                            other => out.push(other),
                        }
                    }
                }
                Piece::Arg { name, key } => {
                    out.push('{');
                    out.push_str(name);
                    if *key {
                        out.push_str(":key");
                    }
                    out.push('}');
                }
            }
        }
        out
    }
}

/// Why a table (or its rule files) did not load. `line` counts from 1; 0 is the file as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextError {
    pub line: usize,
    pub kind: TextErrorKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextErrorKind {
    /// No `@locale` header.
    NoLocale,
    /// A header line that is not understood.
    BadHeader(String),
    /// A line that is neither a header, a comment nor `key = text`.
    NotAnEntry,
    /// A key that is empty or has characters outside `a-z 0-9 . _ -`, or a bad `[category]`.
    BadKey(String),
    /// A key (with its variant) defined twice.
    DuplicateKey(String),
    /// A `{` with no `}`.
    UnclosedPlaceholder,
    /// A placeholder that is empty or has characters outside `a-z 0-9 _`, or a suffix other than
    /// `:key`.
    BadPlaceholder(String),
    /// A backslash followed by something that is not an escape.
    BadEscape(char),
    /// A file the header names is not among the files given.
    MissingFile(String),
    Plural(PluralError),
    Wrap(WrapError),
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "string table, line {}: ", self.line)?;
        match &self.kind {
            TextErrorKind::NoLocale => write!(f, "no @locale header"),
            TextErrorKind::BadHeader(h) => write!(f, "bad header {h:?}"),
            TextErrorKind::NotAnEntry => write!(f, "expected `key = text`"),
            TextErrorKind::BadKey(k) => write!(f, "bad key {k:?}"),
            TextErrorKind::DuplicateKey(k) => write!(f, "key {k:?} defined twice"),
            TextErrorKind::UnclosedPlaceholder => write!(f, "`{{` without `}}`"),
            TextErrorKind::BadPlaceholder(p) => write!(f, "bad placeholder {p:?}"),
            TextErrorKind::BadEscape(c) => write!(f, "unknown escape \\{c}"),
            TextErrorKind::MissingFile(n) => write!(f, "file {n} is not there"),
            TextErrorKind::Plural(e) => write!(f, "{e}"),
            TextErrorKind::Wrap(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TextError {}

/// A parsed table file: header and entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub locale: String,
    pub name: String,
    pub font: String,
    pub plural: String,
    pub wrap: String,
    pub args: ArgMap,
    entries: BTreeMap<String, Template>,
}

/// The base key and plural variant of an entry key such as `count.workers[one]`.
pub fn split_variant(key: &str) -> (&str, Option<&str>) {
    match key.strip_suffix(']').and_then(|k| k.split_once('[')) {
        Some((base, variant)) => (base, Some(variant)),
        None => (key, None),
    }
}

fn valid_key(k: &str) -> bool {
    !k.is_empty()
        && !k.starts_with('.')
        && !k.ends_with('.')
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// A name that may become part of a file name: `a-z 0-9 -`, not empty.
fn valid_file_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn parse_template(text: &str) -> Result<Template, TextErrorKind> {
    let mut pieces = Vec::new();
    let mut lit = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => lit.push('\n'),
                Some('{') => lit.push('{'),
                Some('}') => lit.push('}'),
                Some('\\') => lit.push('\\'),
                Some(other) => return Err(TextErrorKind::BadEscape(other)),
                None => return Err(TextErrorKind::BadEscape(' ')),
            },
            '{' => {
                let mut inner = String::new();
                let mut closed = false;
                for d in chars.by_ref() {
                    if d == '}' {
                        closed = true;
                        break;
                    }
                    inner.push(d);
                }
                if !closed {
                    return Err(TextErrorKind::UnclosedPlaceholder);
                }
                let (name, key) = match inner.split_once(':') {
                    Some((n, "key")) => (n, true),
                    Some(_) => return Err(TextErrorKind::BadPlaceholder(inner)),
                    None => (inner.as_str(), false),
                };
                if name.is_empty()
                    || !name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                {
                    return Err(TextErrorKind::BadPlaceholder(inner));
                }
                if !lit.is_empty() {
                    pieces.push(Piece::Lit(std::mem::take(&mut lit)));
                }
                pieces.push(Piece::Arg {
                    name: name.to_string(),
                    key,
                });
            }
            other => lit.push(other),
        }
    }
    if !lit.is_empty() {
        pieces.push(Piece::Lit(lit));
    }
    Ok(Template(pieces))
}

impl Table {
    /// Reads a table file.
    pub fn parse(text: &str) -> Result<Table, TextError> {
        let mut table = Table {
            locale: String::new(),
            name: String::new(),
            font: String::new(),
            plural: String::new(),
            wrap: String::new(),
            args: ArgMap::Identity,
            entries: BTreeMap::new(),
        };
        for (i, raw) in text.lines().enumerate() {
            let line_no = i + 1;
            let err = |kind| TextError {
                line: line_no,
                kind,
            };
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(header) = line.strip_prefix('@') {
                let (name, value) = header
                    .split_once(char::is_whitespace)
                    .unwrap_or((header, ""));
                let value = value.trim().to_string();
                // A locale tag, a font, a plural rule and a wrap rule become file names: only
                // `a-z 0-9 -` is allowed, so a header can never name a path.
                if matches!(name, "locale" | "font" | "plural" | "wrap") && !valid_file_name(&value)
                {
                    return Err(err(TextErrorKind::BadHeader(line.to_string())));
                }
                match name {
                    "locale" => table.locale = value,
                    "name" => table.name = value,
                    "font" => table.font = value,
                    "plural" => table.plural = value,
                    "wrap" => table.wrap = value,
                    "args" => {
                        table.args = match value.as_str() {
                            "identity" => ArgMap::Identity,
                            "fullwidth" => ArgMap::FullWidth,
                            _ => return Err(err(TextErrorKind::BadHeader(line.to_string()))),
                        }
                    }
                    _ => return Err(err(TextErrorKind::BadHeader(line.to_string()))),
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(err(TextErrorKind::NotAnEntry));
            };
            let key = key.trim();
            let (base, variant) = split_variant(key);
            if !valid_key(base) || variant.is_some_and(|v| Category::from_name(v).is_none()) {
                return Err(err(TextErrorKind::BadKey(key.to_string())));
            }
            let template = parse_template(value.trim()).map_err(err)?;
            if table.entries.insert(key.to_string(), template).is_some() {
                return Err(err(TextErrorKind::DuplicateKey(key.to_string())));
            }
        }
        if table.locale.is_empty() {
            return Err(TextError {
                line: 0,
                kind: TextErrorKind::NoLocale,
            });
        }
        Ok(table)
    }

    /// Every entry key, variants included (`count.workers[one]`), sorted.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// The template of an entry key exactly as written (variant included).
    pub fn template(&self, key: &str) -> Option<&Template> {
        self.entries.get(key)
    }

    /// Whether the table has `key` as a plain entry or any variant of it.
    pub fn has_base(&self, key: &str) -> bool {
        self.entries.keys().any(|k| split_variant(k).0 == key)
    }
}

/// A table with its plural and wrap rules resolved.
#[derive(Debug, Clone)]
struct Loaded {
    table: Table,
    plural: Plural,
    wrap: WrapRule,
}

fn find<'a>(files: &[(&'a str, &'a str)], name: &str) -> Option<&'a str> {
    files.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

impl Loaded {
    fn from_files(files: &[(&str, &str)], tag: &str) -> Result<Loaded, TextError> {
        let file = format!("{tag}.txt");
        let text = find(files, &file).ok_or(TextError {
            line: 0,
            kind: TextErrorKind::MissingFile(file),
        })?;
        let table = Table::parse(text)?;
        let plural = if table.plural.is_empty() {
            Plural::one_other()
        } else {
            let name = format!("plural-{}.txt", table.plural);
            let text = find(files, &name).ok_or(TextError {
                line: 0,
                kind: TextErrorKind::MissingFile(name),
            })?;
            Plural::parse(text).map_err(|e| TextError {
                line: e.line,
                kind: TextErrorKind::Plural(e),
            })?
        };
        let wrap = if table.wrap.is_empty() {
            WrapRule::words()
        } else {
            let name = format!("wrap-{}.txt", table.wrap);
            let text = find(files, &name).ok_or(TextError {
                line: 0,
                kind: TextErrorKind::MissingFile(name),
            })?;
            WrapRule::parse(text).map_err(|e| TextError {
                line: e.line,
                kind: TextErrorKind::Wrap(e),
            })?
        };
        Ok(Loaded {
            table,
            plural,
            wrap,
        })
    }

    fn english() -> Option<Loaded> {
        let files = [
            ("en.txt", EN_TABLE),
            ("plural-one-other.txt", EN_PLURAL),
            ("wrap-words.txt", EN_WRAP),
        ];
        Loaded::from_files(&files, "en").ok()
    }

    /// The template for `key` and the integer `n`, trying the plural variant first.
    fn template(&self, key: &str, args: &Args) -> Option<&Template> {
        if let Some(Arg::Int(n)) = args.get("n") {
            let category = self.plural.category(n.unsigned_abs());
            for c in [category, Category::Other] {
                if let Some(t) = self.table.template(&format!("{key}[{}]", c.name())) {
                    return Some(t);
                }
            }
        }
        self.table.template(key)
    }
}

/// The text of the game in one locale, with English behind it.
#[derive(Debug)]
pub struct Strings {
    active: Loaded,
    fallback: Option<Loaded>,
    misses: RefCell<BTreeMap<String, u32>>,
}

impl Strings {
    /// The embedded English table. This cannot fail at run time. A test checks that the embedded
    /// files parse; if they ever did not, the result would be an empty English table, and every
    /// lookup would show its key.
    pub fn english() -> Strings {
        let active = Loaded::english().unwrap_or_else(|| Loaded {
            table: Table {
                locale: "en".to_string(),
                name: String::new(),
                font: String::new(),
                plural: String::new(),
                wrap: String::new(),
                args: ArgMap::Identity,
                entries: BTreeMap::new(),
            },
            plural: Plural::one_other(),
            wrap: WrapRule::words(),
        });
        Strings {
            active,
            fallback: None,
            misses: RefCell::new(BTreeMap::new()),
        }
    }

    /// Loads locale `tag` from `files` (pairs of file name and text: `<tag>.txt`, the
    /// `plural-*.txt` and `wrap-*.txt` it names), with the embedded English as the fallback. The
    /// tag `en` with no `en.txt` among the files is the embedded English itself.
    pub fn load(files: &[(&str, &str)], tag: &str) -> Result<Strings, TextError> {
        if tag == "en" && find(files, "en.txt").is_none() {
            return Ok(Strings::english());
        }
        let active = Loaded::from_files(files, tag)?;
        Ok(Strings {
            active,
            fallback: Loaded::english(),
            misses: RefCell::new(BTreeMap::new()),
        })
    }

    /// As [`Strings::load`], but a failure keeps English and returns the error to show.
    pub fn load_or_english(files: &[(&str, &str)], tag: &str) -> (Strings, Option<TextError>) {
        match Strings::load(files, tag) {
            Ok(s) => (s, None),
            Err(e) => (Strings::english(), Some(e)),
        }
    }

    /// The locale tag of the table in use.
    pub fn locale(&self) -> &str {
        &self.active.table.locale
    }

    /// The table in use.
    pub fn table(&self) -> &Table {
        &self.active.table
    }

    /// The wrap rule of the locale in use.
    pub fn wrap_rule(&self) -> &WrapRule {
        &self.active.wrap
    }

    /// The plural rule of the locale in use.
    pub fn plural_rule(&self) -> &Plural {
        &self.active.plural
    }

    /// Whether `key` has text in the locale or in English.
    pub fn has(&self, key: &str) -> bool {
        self.active.table.has_base(key)
            || self
                .fallback
                .as_ref()
                .is_some_and(|f| f.table.has_base(key))
    }

    /// The text of `key` with `args`: the locale's, else English's, else the key itself.
    pub fn get(&self, key: &str, args: &Args) -> String {
        if let Some(t) = self.active.template(key, args) {
            return self.render(t, self.active.table.args, args);
        }
        self.miss(key);
        if let Some(f) = &self.fallback
            && let Some(t) = f.template(key, args)
        {
            return self.render(t, f.table.args, args);
        }
        key.to_string()
    }

    fn miss(&self, key: &str) {
        let mut m = self.misses.borrow_mut();
        let n = m.entry(key.to_string()).or_insert(0);
        *n = n.saturating_add(1);
    }

    fn render(&self, template: &Template, map: ArgMap, args: &Args) -> String {
        let mut out = String::new();
        for piece in template.pieces() {
            match piece {
                Piece::Lit(s) => out.push_str(s),
                Piece::Arg { name, key: false } => match args.get(name) {
                    Some(Arg::Int(v)) => out.push_str(&map.apply(&v.to_string())),
                    Some(Arg::Text(t)) => out.push_str(&map.apply(t)),
                    Some(Arg::Key { key, fallback }) => out.push_str(&if self.has(key) {
                        self.get(key, &Args::new())
                    } else {
                        map.apply(fallback)
                    }),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                },
                Piece::Arg { name, key: true } => match args.get(name) {
                    Some(Arg::Text(k)) => out.push_str(&self.get(k, &Args::new())),
                    Some(Arg::Key { key, fallback }) => out.push_str(&if self.has(key) {
                        self.get(key, &Args::new())
                    } else {
                        map.apply(fallback)
                    }),
                    Some(Arg::Int(v)) => out.push_str(&map.apply(&v.to_string())),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push_str(":key}");
                    }
                },
            }
        }
        out
    }

    /// How many lookups the locale could not answer (English, or the key, did).
    pub fn miss_count(&self) -> u32 {
        self.misses
            .borrow()
            .values()
            .fold(0u32, |a, &n| a.saturating_add(n))
    }

    /// The keys the locale could not answer, sorted, each once.
    pub fn missed_keys(&self) -> Vec<String> {
        self.misses.borrow().keys().cloned().collect()
    }
}

/// The cells `text` takes on one row: each character is the cells its glyph takes, an unknown
/// character one.
pub fn display_cells(atlas: &UiAtlas, text: &str) -> usize {
    text.chars()
        .map(|c| usize::from(atlas.lookup(c).map_or(1, |g| g.cells)))
        .sum()
}

/// The locales a `locales.txt` lists: one tag per line (`a-z 0-9 -`, starting with a letter),
/// `#` comments and blank lines ignored. A bad line is an error with its number.
pub fn parse_locales(text: &str) -> Result<Vec<String>, (usize, String)> {
    let mut tags = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let ok = line.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && line
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !ok || tags.iter().any(|t| t == line) {
            return Err((i + 1, line.to_string()));
        }
        tags.push(line.to_string());
    }
    Ok(tags)
}
