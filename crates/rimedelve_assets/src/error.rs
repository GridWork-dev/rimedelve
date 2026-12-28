//! The error type of the crate. Nothing in `rimedelve_assets` panics on bad input: a text
//! file mistake names its line, a binary file mistake names what was wrong and where.

use std::fmt;

/// What went wrong while reading or building an asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetError {
    /// The 1-based line of a text file, or 0 when the mistake is not on one line (a whole
    /// file, a binary file, a bitmap).
    pub line: usize,
    /// What was wrong.
    pub kind: AssetErrorKind,
}

/// The mistakes, one variant each, so a test can match on the cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetErrorKind {
    /// A `[section]` header that is not `[material NAME]`, or a record keyword that does
    /// not exist.
    UnknownSection(String),
    /// A key that no section has.
    UnknownKey(String),
    /// A key given twice in one section.
    DuplicateKey(String),
    /// A material, light or other named thing given twice.
    DuplicateName(String),
    /// A key line before any section header.
    KeyBeforeSection,
    /// A line that is neither a header, a comment nor `key = value`.
    BadLine(String),
    /// A required key is missing from a section; the string is the key.
    MissingKey(String),
    /// A value that is not a whole number, or not in the allowed range.
    BadNumber {
        /// The key or field.
        key: String,
        /// The text as written.
        text: String,
    },
    /// A value outside its allowed range.
    OutOfRange {
        /// The key or field.
        key: String,
        /// The smallest allowed value.
        min: i64,
        /// The largest allowed value.
        max: i64,
    },
    /// A value that is not one of a fixed set of words.
    BadWord {
        /// The key or field.
        key: String,
        /// The text as written.
        text: String,
    },
    /// A name that is empty or has a character outside `a-z 0-9 _ -`.
    BadName(String),
    /// A glyph list with no glyph, or with more than the allowed number.
    BadGlyphList(String),
    /// A glyph id the atlas does not hold.
    GlyphOutsideAtlas {
        /// The id.
        glyph: u32,
        /// How many glyphs the atlas holds.
        glyphs: u32,
    },
    /// Something over a size limit: input bytes, records, materials or glyphs in an atlas.
    TooLarge {
        /// What was counted.
        what: &'static str,
        /// The limit.
        limit: usize,
    },
    /// A vocabulary file that defines no material.
    NoMaterials,
    /// A text file that does not begin with its version line.
    MissingVersion,
    /// A version this crate does not read.
    UnsupportedVersion(u32),
    /// A bitmap or atlas whose size does not fit its pixels, or is zero or too big.
    BadBitmap(String),
    /// A font file the reader does not accept (corrupt, not a TrueType outline font, or a
    /// glyph it cannot draw).
    BadFont(String),
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: ", self.line)?;
        }
        use AssetErrorKind as K;
        match &self.kind {
            K::UnknownSection(s) => write!(f, "unknown section or record `{s}`"),
            K::UnknownKey(k) => write!(f, "unknown key `{k}`"),
            K::DuplicateKey(k) => write!(f, "key `{k}` given twice"),
            K::DuplicateName(n) => write!(f, "`{n}` given twice"),
            K::KeyBeforeSection => write!(f, "a key before any [section] header"),
            K::BadLine(l) => write!(f, "cannot read `{l}`"),
            K::MissingKey(k) => write!(f, "missing key `{k}`"),
            K::BadNumber { key, text } => write!(f, "`{key}`: `{text}` is not a whole number"),
            K::OutOfRange { key, min, max } => {
                write!(f, "`{key}` must be from {min} to {max}")
            }
            K::BadWord { key, text } => write!(f, "`{key}`: `{text}` is not an allowed word"),
            K::BadName(n) => write!(f, "`{n}` is not a name (a-z, 0-9, `_`, `-`)"),
            K::BadGlyphList(why) => write!(f, "glyph list: {why}"),
            K::GlyphOutsideAtlas { glyph, glyphs } => {
                write!(f, "glyph {glyph} is outside the atlas of {glyphs} glyphs")
            }
            K::TooLarge { what, limit } => write!(f, "over the limit of {limit} {what}"),
            K::NoMaterials => write!(f, "the file defines no material"),
            K::MissingVersion => write!(f, "the first line must name the format version"),
            K::UnsupportedVersion(v) => write!(f, "format version {v} is not supported"),
            K::BadBitmap(why) => write!(f, "bad bitmap: {why}"),
            K::BadFont(why) => write!(f, "bad font: {why}"),
        }
    }
}

impl std::error::Error for AssetError {}

/// An error on a text file line (1-based).
pub(crate) fn at(line: usize, kind: AssetErrorKind) -> AssetError {
    AssetError { line, kind }
}

/// An error that belongs to no one line.
pub(crate) fn whole(kind: AssetErrorKind) -> AssetError {
    AssetError { line: 0, kind }
}
