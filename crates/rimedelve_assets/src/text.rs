//! Helpers for the line-oriented text formats. Every mistake carries its 1-based line.

use crate::error::{AssetError, AssetErrorKind, at};

/// One meaningful line of a text file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Line<'a> {
    /// 1-based line number in the file.
    pub number: usize,
    /// The line without its comment and surrounding spaces; never empty.
    pub text: &'a str,
}

/// The most bytes a text asset may have (1 MiB). Every file that ships is a small fraction of that.
pub const MAX_INPUT_BYTES: usize = 1 << 20;
/// The most meaningful lines (records) a text asset may have.
pub const MAX_RECORDS: usize = 65_536;

/// The lines of `source` that hold something: comments (`#` to the end of the line) and
/// blank lines are dropped, line numbers are kept. A leading UTF-8 byte order mark is
/// ignored (editors on some systems add one). Fails before collecting anything when the input
/// is over [`MAX_INPUT_BYTES`], and as soon as the count passes [`MAX_RECORDS`].
pub(crate) fn lines(source: &str) -> Result<Vec<Line<'_>>, AssetError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(at(
            0,
            AssetErrorKind::TooLarge {
                what: "input bytes",
                limit: MAX_INPUT_BYTES,
            },
        ));
    }
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut out = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        let text = raw.split_once('#').map_or(raw, |(before, _)| before).trim();
        if text.is_empty() {
            continue;
        }
        if out.len() >= MAX_RECORDS {
            return Err(at(
                index + 1,
                AssetErrorKind::TooLarge {
                    what: "records",
                    limit: MAX_RECORDS,
                },
            ));
        }
        out.push(Line {
            number: index + 1,
            text,
        });
    }
    Ok(out)
}

/// A whole number from `min` to `max`.
pub(crate) fn int(
    line: usize,
    key: &str,
    text: &str,
    min: i64,
    max: i64,
) -> Result<i64, AssetError> {
    let bad = || {
        at(
            line,
            AssetErrorKind::BadNumber {
                key: key.to_string(),
                text: text.to_string(),
            },
        )
    };
    // `str::parse` accepts a leading `+`, a `-0` and leading zeros. The formats do not: one
    // number has one spelling.
    let digits = text.strip_prefix('-').unwrap_or(text);
    if text.starts_with('+') || text == "-0" || (digits.len() > 1 && digits.starts_with('0')) {
        return Err(bad());
    }
    let value: i64 = text.parse().map_err(|_| bad())?;
    if value < min || value > max {
        return Err(at(
            line,
            AssetErrorKind::OutOfRange {
                key: key.to_string(),
                min,
                max,
            },
        ));
    }
    Ok(value)
}

/// A name: 1 to 32 characters of `a-z`, `0-9`, `_` and `-`.
pub(crate) fn name(line: usize, text: &str) -> Result<&str, AssetError> {
    let ok = !text.is_empty()
        && text.len() <= 32
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if ok {
        Ok(text)
    } else {
        Err(at(line, AssetErrorKind::BadName(text.to_string())))
    }
}

/// The version line `NAME VERSION`, which must be the first meaningful line. Returns the
/// lines after it.
pub(crate) fn version<'a, 'b>(
    all: &'b [Line<'a>],
    format_word: &str,
    supported: u32,
) -> Result<&'b [Line<'a>], AssetError> {
    let Some((first, rest)) = all.split_first() else {
        return Err(at(0, AssetErrorKind::MissingVersion));
    };
    let mut words = first.text.split_whitespace();
    if words.next() != Some(format_word) {
        return Err(at(first.number, AssetErrorKind::MissingVersion));
    }
    let (Some(number), None) = (words.next(), words.next()) else {
        return Err(at(first.number, AssetErrorKind::MissingVersion));
    };
    let v = int(first.number, "version", number, 0, i64::from(u32::MAX))?;
    let v = u32::try_from(v).unwrap_or(u32::MAX);
    if v != supported {
        return Err(at(first.number, AssetErrorKind::UnsupportedVersion(v)));
    }
    Ok(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_blanks_keep_their_line_numbers() {
        let got = lines("# top\n\n  a b  # tail\n   \nc\n").expect("small");
        assert_eq!(
            got,
            vec![
                Line {
                    number: 3,
                    text: "a b"
                },
                Line {
                    number: 5,
                    text: "c"
                }
            ]
        );
    }

    #[test]
    fn numbers_are_checked() {
        assert_eq!(int(1, "k", "-3", -5, 5), Ok(-3));
        assert!(int(1, "k", "+3", -5, 5).is_err());
        // One number, one spelling: no `-0`, no leading zeros, but `0` itself is fine.
        assert_eq!(int(1, "k", "0", -5, 5), Ok(0));
        for bad in ["-0", "00", "03", "-03", "-00"] {
            assert!(int(1, "k", bad, -5, 5).is_err(), "{bad}");
        }
        assert!(int(1, "k", "3.5", -5, 5).is_err());
        assert!(int(1, "k", "", -5, 5).is_err());
        assert!(int(1, "k", "99999999999999999999", -5, 5).is_err());
        let e = int(7, "k", "6", -5, 5).expect_err("range");
        assert_eq!(e.line, 7);
        assert!(matches!(e.kind, AssetErrorKind::OutOfRange { .. }));
    }

    #[test]
    fn names_are_checked() {
        assert!(name(1, "stone-2_x").is_ok());
        for bad in ["", "Stone", "a b", "caf\u{e9}", &"x".repeat(33)] {
            assert!(name(1, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn version_line_is_required_and_exact() {
        let ok = lines("glyphs 0\n[material a]\n").expect("small");
        assert_eq!(version(&ok, "glyphs", 0).expect("v0").len(), 1);
        for bad in [
            "",
            "# only a comment\n",
            "glyphs\n",
            "glyphs 0 1\n",
            "dress 0\n",
        ] {
            let l = lines(bad).expect("small");
            assert_eq!(
                version(&l, "glyphs", 0).expect_err(bad).kind,
                AssetErrorKind::MissingVersion,
                "{bad:?}"
            );
        }
        let l = lines("glyphs 1\n").expect("small");
        assert_eq!(
            version(&l, "glyphs", 0).expect_err("v1").kind,
            AssetErrorKind::UnsupportedVersion(1)
        );
    }

    #[test]
    fn a_byte_order_mark_is_ignored() {
        let l = lines("\u{feff}glyphs 0\n[material a]\n").expect("small");
        assert_eq!(l[0].text, "glyphs 0");
        assert_eq!(version(&l, "glyphs", 0).expect("v0").len(), 1);
        // Only a leading one: a mark later in the file is ordinary text.
        let l = lines("a\n\u{feff}b\n").expect("small");
        assert_eq!(l[1].text, "\u{feff}b");
    }

    #[test]
    fn input_over_the_byte_cap_fails_before_anything_is_collected() {
        let big = "a\n".repeat(MAX_INPUT_BYTES / 2 + 1);
        assert!(big.len() > MAX_INPUT_BYTES);
        let e = lines(&big).expect_err("over the cap");
        assert_eq!(
            (e.line, e.kind),
            (
                0,
                AssetErrorKind::TooLarge {
                    what: "input bytes",
                    limit: MAX_INPUT_BYTES
                }
            )
        );
        // Exactly at the cap is accepted (as one long line).
        let at_cap = "a".repeat(MAX_INPUT_BYTES);
        assert_eq!(lines(&at_cap).expect("at the cap").len(), 1);
    }

    #[test]
    fn too_many_records_fail_at_the_first_one_over() {
        let many = "a\n".repeat(MAX_RECORDS + 1);
        assert!(
            many.len() <= MAX_INPUT_BYTES,
            "the record cap is the one that trips"
        );
        let e = lines(&many).expect_err("too many records");
        assert_eq!(e.line, MAX_RECORDS + 1);
        assert!(matches!(
            e.kind,
            AssetErrorKind::TooLarge {
                what: "records",
                ..
            }
        ));
        let exact = "a\n".repeat(MAX_RECORDS);
        assert_eq!(lines(&exact).expect("exactly the cap").len(), MAX_RECORDS);
        // Comments and blank lines do not count.
        let padded = "# c\n\n".repeat(MAX_RECORDS) + "a\n";
        assert_eq!(lines(&padded).expect("padding is free").len(), 1);
    }
}
