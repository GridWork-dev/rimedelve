//! The small pieces of the text format: the checksum, line and token rules, and canonical
//! integers.
//!
//! Canonical means one spelling per value: decimal with no sign (unless negative), no
//! leading zeros, no `+`; hex as `0x` and exactly sixteen lowercase digits. A reader that
//! accepted other spellings would let two texts mean one state, and a writer that chose
//! between them would give the same state two byte strings.

use crate::errors::SaveError;
use std::borrow::Cow;

/// FNV-1a 64 offset basis, the same constants `rimedelve_sim::hash` uses.
pub const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64 prime.
pub const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a 64 of `bytes`. A single changed byte always changes the result: each step is a
/// bijection of the running value, so two inputs of one length that differ in exactly one
/// byte never collide.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    fnv1a_parts(&[bytes])
}

/// FNV-1a 64 of the concatenation of `parts`.
pub fn fnv1a_parts(parts: &[&[u8]]) -> u64 {
    let mut h = FNV_OFFSET;
    for part in parts {
        for &b in *part {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV_PRIME);
        }
    }
    h
}

/// Normalises text before any check: a leading byte order mark is dropped and CRLF becomes
/// LF, so a save that passed through a Windows text tool still verifies. The writer always
/// writes LF.
pub fn normalise(text: &str) -> Cow<'_, str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Whether `s` can be one token: not empty, no whitespace, no control character.
pub fn is_token(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

/// Whether `s` is a legal block or section name: lowercase ASCII letters, digits, `-` and
/// `_`, starting with a letter, at most 32 characters.
pub fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && s.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// A decimal `u64` in canonical form, or `None`.
pub fn parse_u64(s: &str) -> Option<u64> {
    let v: u64 = s.parse().ok()?;
    (v.to_string() == s).then_some(v)
}

/// A decimal `u16` in canonical form, or `None`.
pub fn parse_u16(s: &str) -> Option<u16> {
    parse_u64(s).and_then(|v| u16::try_from(v).ok())
}

/// A decimal `i64` in canonical form, or `None`.
pub fn parse_i64(s: &str) -> Option<i64> {
    let v: i64 = s.parse().ok()?;
    (v.to_string() == s).then_some(v)
}

/// `0x` and sixteen lowercase hex digits, or `None`.
pub fn parse_hex64(s: &str) -> Option<u64> {
    let digits = s.strip_prefix("0x")?;
    if digits.len() != 16
        || !digits
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}

/// The canonical spelling of a 64-bit hash or check value.
pub fn fmt_hex64(v: u64) -> String {
    format!("{v:#018x}")
}

/// One line of a block head or a section: words separated by single spaces, no control
/// character, no leading or trailing space. The indentation is the writer's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line(String);

impl Line {
    /// Checks `text` and wraps it.
    pub fn new(text: &str) -> Result<Line, SaveError> {
        if text.is_empty() || !text.split(' ').all(is_token) {
            return Err(SaveError::BadToken(text.to_string()));
        }
        Ok(Line(text.to_string()))
    }

    /// Starts a line with its key word; add words with [`LineBuilder::word`] and
    /// `name=value` pairs with [`LineBuilder::field`].
    pub fn build(key: &str) -> LineBuilder {
        LineBuilder {
            text: key.to_string(),
        }
    }

    /// The whole line.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The first word.
    pub fn key(&self) -> &str {
        self.0.split(' ').next().unwrap_or("")
    }

    /// The words after the first.
    pub fn args(&self) -> impl Iterator<Item = &str> {
        self.0.split(' ').skip(1)
    }

    /// The value of the first `name=value` word named `name`.
    pub fn field(&self, name: &str) -> Option<&str> {
        self.args().find_map(|w| {
            let (k, v) = w.split_once('=')?;
            (k == name).then_some(v)
        })
    }

    /// A canonical decimal field.
    pub fn u64_field(&self, name: &str) -> Option<u64> {
        self.field(name).and_then(parse_u64)
    }

    /// A canonical hex field.
    pub fn hex_field(&self, name: &str) -> Option<u64> {
        self.field(name).and_then(parse_hex64)
    }
}

/// Builds a [`Line`]; the checks run once, in [`LineBuilder::finish`].
#[derive(Debug, Clone)]
pub struct LineBuilder {
    text: String,
}

impl LineBuilder {
    /// Appends one word.
    #[must_use]
    pub fn word(mut self, word: &str) -> LineBuilder {
        self.text.push(' ');
        self.text.push_str(word);
        self
    }

    /// Appends `name=value` for a displayable value.
    #[must_use]
    pub fn field(mut self, name: &str, value: impl std::fmt::Display) -> LineBuilder {
        self.text.push(' ');
        self.text.push_str(name);
        self.text.push('=');
        self.text.push_str(&value.to_string());
        self
    }

    /// Appends `name=0x...` for a hash or check value.
    #[must_use]
    pub fn hex_field(self, name: &str, value: u64) -> LineBuilder {
        self.field(name, fmt_hex64(value))
    }

    /// Checks the text and returns the line.
    pub fn finish(self) -> Result<Line, SaveError> {
        Line::new(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_matches_the_published_vectors() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(fnv1a_parts(&[b"foo", b"bar"]), fnv1a(b"foobar"));
    }

    #[test]
    fn integers_are_canonical_only() {
        assert_eq!(parse_u64("0"), Some(0));
        assert_eq!(parse_u64("007"), None);
        assert_eq!(parse_u64("+7"), None);
        assert_eq!(parse_u64("-0"), None);
        assert_eq!(parse_i64("-0"), None);
        assert_eq!(parse_i64("-7"), Some(-7));
        assert_eq!(parse_u16("65536"), None);
        assert_eq!(parse_hex64("0x00000000000000ff"), Some(255));
        assert_eq!(parse_hex64("0xFF"), None);
        assert_eq!(parse_hex64("0x00000000000000FF"), None);
        assert_eq!(parse_hex64("00000000000000ff"), None);
    }

    #[test]
    fn lines_refuse_what_the_format_cannot_hold() {
        assert!(Line::new("pool start=7 home=7").is_ok());
        assert!(Line::new("").is_err());
        assert!(Line::new(" lead").is_err());
        assert!(Line::new("trail ").is_err());
        assert!(Line::new("two  spaces").is_err());
        assert!(Line::new("tab\there").is_err());
        assert!(Line::new("new\nline").is_err());
        assert!(Line::new("carriage\rreturn").is_err());
        let line = Line::build("pool")
            .field("start", 7)
            .hex_field("h", 1)
            .finish();
        assert_eq!(
            line.as_ref().map(Line::as_str),
            Ok("pool start=7 h=0x0000000000000001")
        );
        assert_eq!(
            line.as_ref().ok().and_then(|l| l.u64_field("start")),
            Some(7)
        );
    }

    #[test]
    fn names_are_lowercase_words() {
        assert!(is_name("campaign"));
        assert!(is_name("start-digest"));
        assert!(!is_name("Campaign"));
        assert!(!is_name("1st"));
        assert!(!is_name(""));
        assert!(!is_name(&"a".repeat(33)));
    }

    #[test]
    fn crlf_and_a_byte_order_mark_are_normalised() {
        assert_eq!(normalise("a\r\nb\r\n"), "a\nb\n");
        assert_eq!(normalise("\u{feff}a\n"), "a\n");
        assert!(matches!(normalise("a\nb\n"), Cow::Borrowed(_)));
    }
}
