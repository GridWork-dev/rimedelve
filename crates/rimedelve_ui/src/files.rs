//! The native locale loader. English is embedded and is the only language that ships; any other
//! locale is a set of files in a data directory.
//!
//! The directory holds `locales.txt`, a `<tag>.txt` per locale and the `plural-*.txt` and
//! `wrap-*.txt` files they name; the font packs are `<font>.pack` in a second directory. There
//! is no list of locales in source: a language is files plus one line of `locales.txt`. The
//! browser page reads none of these files and always shows the embedded English.

use crate::font::{FontError, FontPack, MAX_PACK_BYTES};
use crate::text::{Strings, Table, TextError, parse_locales};
use std::fmt;
use std::io::Read;
use std::path::Path;

/// A locale read from disk: its text and its font.
#[derive(Debug)]
pub struct Locale {
    pub strings: Strings,
    pub pack: FontPack,
}

/// Why a locale did not load.
#[derive(Debug)]
pub enum LoadError {
    /// A file could not be read.
    Io(String),
    /// `locales.txt` has a bad line (number, text).
    Locales(usize, String),
    /// The tag is not listed in `locales.txt`.
    NotListed(String),
    Text(TextError),
    Font(FontError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "{e}"),
            LoadError::Locales(n, l) => write!(f, "locales.txt line {n}: bad tag {l:?}"),
            LoadError::NotListed(t) => write!(f, "locale {t:?} is not listed in locales.txt"),
            LoadError::Text(e) => write!(f, "{e}"),
            LoadError::Font(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// The most a table, a rule file or `locales.txt` may be. A real table is a few KB.
pub const MAX_TEXT_BYTES: u64 = 1024 * 1024;

/// Reads a regular file of at most `max` bytes. A larger file, a directory or anything that is
/// not a regular file is an error, and no more than `max + 1` bytes are ever read.
fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, LoadError> {
    let io = |e: std::io::Error| LoadError::Io(format!("cannot read {}: {e}", path.display()));
    // Look before opening: opening a FIFO would block, and a link is not followed. The second
    // check, after the open, catches a file swapped in between.
    if !std::fs::symlink_metadata(path).map_err(io)?.is_file() {
        return Err(LoadError::Io(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    let file = std::fs::File::open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(LoadError::Io(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > max {
        return Err(LoadError::Io(format!(
            "{} is larger than {max} bytes",
            path.display()
        )));
    }
    Ok(bytes)
}

fn read(path: &Path) -> Result<String, LoadError> {
    String::from_utf8(read_bounded(path, MAX_TEXT_BYTES)?)
        .map_err(|_| LoadError::Io(format!("{} is not UTF-8 text", path.display())))
}

/// The locales `text_dir/locales.txt` lists.
pub fn list_locales(text_dir: &Path) -> Result<Vec<String>, LoadError> {
    parse_locales(&read(&text_dir.join("locales.txt"))?).map_err(|(n, l)| LoadError::Locales(n, l))
}

/// Loads locale `tag` from `text_dir` and `font_dir`. The tag must be listed in `locales.txt`.
/// Only the files the locale needs are read, each with a size limit: its table, the plural and
/// wrap rule files its header names (the header allows only `a-z 0-9 -`, so no name can leave
/// the folder) and its font pack, never the rest of the directory. English with no `en.txt` in
/// the directory is the embedded English and its embedded pack.
pub fn load_locale(text_dir: &Path, font_dir: &Path, tag: &str) -> Result<Locale, LoadError> {
    if !list_locales(text_dir)?.iter().any(|t| t == tag) {
        return Err(LoadError::NotListed(tag.to_string()));
    }
    let table_name = format!("{tag}.txt");
    let table_path = text_dir.join(&table_name);
    if tag == "en" && !table_path.exists() {
        return Ok(Locale {
            strings: Strings::english(),
            pack: crate::embedded::pack_en(),
        });
    }
    let table_text = read(&table_path)?;
    let header = Table::parse(&table_text).map_err(LoadError::Text)?;
    let mut owned: Vec<(String, String)> = vec![(table_name, table_text)];
    if !header.plural.is_empty() {
        let name = format!("plural-{}.txt", header.plural);
        let text = read(&text_dir.join(&name))?;
        owned.push((name, text));
    }
    if !header.wrap.is_empty() {
        let name = format!("wrap-{}.txt", header.wrap);
        let text = read(&text_dir.join(&name))?;
        owned.push((name, text));
    }
    let files: Vec<(&str, &str)> = owned
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    let strings = Strings::load(&files, tag).map_err(LoadError::Text)?;
    let font = strings.table().font.clone();
    let bytes = read_bounded(&font_dir.join(format!("{font}.pack")), MAX_PACK_BYTES)?;
    let pack = FontPack::parse(&bytes).map_err(LoadError::Font)?;
    Ok(Locale { strings, pack })
}
