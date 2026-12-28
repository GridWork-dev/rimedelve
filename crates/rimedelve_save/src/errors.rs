//! Typed errors of the format: every way a document can be refused has its own variant, so a
//! caller can say which one.

use std::fmt;

/// Why a text could not be read or written as a settings document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The text is empty.
    Empty,
    /// The bytes are not UTF-8.
    NotUtf8,
    /// The text is longer than the format allows (the whole file, or one block).
    TooLarge {
        what: String,
        bytes: usize,
        limit: usize,
    },
    /// The text ends inside the three header lines.
    Truncated { what: &'static str },
    /// The first line is not `rimedelve-save <version>`.
    BadMagic,
    /// The container version is newer than this build reads.
    NewerContainer { found: u16, supported: u16 },
    /// The `kind` line names a document kind this build does not know.
    BadKind(String),
    /// The `meta` line does not parse.
    BadMeta(String),
    /// A line outside every block that opens none, or an `end block` with no block to end.
    BadBlockHeader { line: usize },
    /// A block that has no `end block` line (a truncated file, or a damaged framing line).
    BlockUnterminated { name: String },
    /// A block whose bytes do not match its `check`.
    BlockCheck {
        name: String,
        expected: u64,
        found: u64,
    },
    /// A block whose structure is wrong although its `check` matched.
    Malformed {
        block: String,
        line: usize,
        reason: &'static str,
    },
    /// Two blocks with one name.
    DuplicateBlock { name: String },
    /// Two sections with one name in one block.
    DuplicateSection { block: String, section: String },
    /// A block with sections has no `digests` line or one that does not cover them, or a block with
    /// no sections has such a line.
    MissingDigests { block: String },
    /// A section whose bytes do not match the digest its block recorded.
    SectionDigest {
        block: String,
        section: String,
        expected: u64,
        found: u64,
    },
    /// A block version newer than this build reads.
    NewerBlock {
        name: String,
        found: u16,
        supported: u16,
    },
    /// A name, key or value that cannot be written as one token of the format.
    BadToken(String),
    /// A value in a section that does not decode.
    BadValue { section: String, reason: String },
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Empty => write!(f, "the save is empty"),
            SaveError::NotUtf8 => write!(f, "the save is not UTF-8 text"),
            SaveError::TooLarge { what, bytes, limit } => {
                write!(f, "{what} is {bytes} bytes, over the limit of {limit}")
            }
            SaveError::Truncated { what } => write!(f, "the save ends inside {what}"),
            SaveError::BadMagic => {
                write!(f, "this is not a Rimedelve save (no rimedelve-save line)")
            }
            SaveError::NewerContainer { found, supported } => write!(
                f,
                "the save is container version {found}, this build reads up to {supported}"
            ),
            SaveError::BadKind(kind) => write!(f, "unknown document kind {kind:?}"),
            SaveError::BadMeta(reason) => write!(f, "bad meta line: {reason}"),
            SaveError::BadBlockHeader { line } => write!(f, "bad block framing at line {line}"),
            SaveError::BlockUnterminated { name } => {
                write!(f, "block {name:?} has no end line (cut short or damaged)")
            }
            SaveError::BlockCheck {
                name,
                expected,
                found,
            } => write!(
                f,
                "block {name:?} is damaged: recorded check {expected:#018x} does not match its bytes ({found:#018x})"
            ),
            SaveError::Malformed {
                block,
                line,
                reason,
            } => {
                write!(
                    f,
                    "block {block:?} is malformed at its line {line}: {reason}"
                )
            }
            SaveError::DuplicateBlock { name } => write!(f, "block {name:?} appears twice"),
            SaveError::DuplicateSection { block, section } => {
                write!(f, "section {section:?} appears twice in block {block:?}")
            }
            SaveError::MissingDigests { block } => {
                write!(
                    f,
                    "block {block:?} has sections but no complete digests line"
                )
            }
            SaveError::SectionDigest {
                block,
                section,
                expected,
                found,
            } => write!(
                f,
                "section {section:?} of block {block:?} does not match its digest ({found:#018x}, recorded {expected:#018x})"
            ),
            SaveError::NewerBlock {
                name,
                found,
                supported,
            } => write!(
                f,
                "block {name:?} is version {found}, this build reads up to {supported}"
            ),
            SaveError::BadToken(token) => write!(f, "cannot write {token:?} as a token"),
            SaveError::BadValue { section, reason } => {
                write!(f, "bad value in section {section:?}: {reason}")
            }
        }
    }
}

impl std::error::Error for SaveError {}

/// A block the reader could not accept, with the name it carried (empty when even its
/// header line was unreadable) and the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedBlock {
    pub name: String,
    pub error: SaveError,
}
