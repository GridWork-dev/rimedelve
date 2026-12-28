//! Wrapping by cells.
//!
//! Widths come from the atlas: a character is the cells its glyph takes (1 or 2), an unknown
//! character counts one. A wide pair is one character here, so a line never splits it. A wrap
//! rule is a data file (`wrap-<name>.txt`, named by the locale's `@wrap`):
//!
//! ```text
//! mode = words          # words: break at spaces; cells: break between any two characters
//! no-start = 、。）」    # may not begin a line (kinsoku)
//! no-end = （「          # may not end a line
//! ```
//!
//! Keeping closing marks off the start of a line and opening marks off its end is what Japanese
//! typesetting calls kinsoku. A word longer than the line is cut between whole characters. A
//! character wider than the line gets a line to itself. Explicit `\n` always breaks.

use crate::atlas::UiAtlas;
use std::fmt;

/// Where a line may break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapMode {
    /// At spaces (and inside a word that is longer than the line).
    Words,
    /// Between any two characters.
    Cells,
}

/// A parsed wrap rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapRule {
    pub mode: WrapMode,
    no_start: Vec<char>,
    no_end: Vec<char>,
}

/// Why a wrap rule file did not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapError {
    pub line: usize,
    pub what: String,
}

impl fmt::Display for WrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "wrap rule, line {}: {}", self.line, self.what)
    }
}

impl std::error::Error for WrapError {}

impl WrapRule {
    /// Break at spaces, no kinsoku: what English uses.
    pub fn words() -> WrapRule {
        WrapRule {
            mode: WrapMode::Words,
            no_start: Vec::new(),
            no_end: Vec::new(),
        }
    }

    /// Reads a rule file: `key = value` lines, `#` comments.
    pub fn parse(text: &str) -> Result<WrapRule, WrapError> {
        let mut rule = WrapRule::words();
        let mut mode_seen = false;
        for (i, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let err = |what: &str| WrapError {
                line: i + 1,
                what: what.to_string(),
            };
            let Some((key, value)) = line.split_once('=') else {
                return Err(err("expected `key = value`"));
            };
            let (key, value) = (key.trim(), value.trim());
            match key {
                "mode" => {
                    rule.mode = match value {
                        "words" => WrapMode::Words,
                        "cells" => WrapMode::Cells,
                        _ => return Err(err("mode is `words` or `cells`")),
                    };
                    mode_seen = true;
                }
                "no-start" => rule.no_start = sorted_chars(value),
                "no-end" => rule.no_end = sorted_chars(value),
                _ => return Err(err("unknown key")),
            }
        }
        if !mode_seen {
            return Err(WrapError {
                line: 0,
                what: "no `mode` line".to_string(),
            });
        }
        Ok(rule)
    }

    /// The characters that may not start a line.
    pub fn no_start(&self) -> &[char] {
        &self.no_start
    }

    /// The characters that may not end a line.
    pub fn no_end(&self) -> &[char] {
        &self.no_end
    }

    /// Whether a line may end after `prev` with `next` starting the following one.
    fn may_break(&self, prev: char, next: char) -> bool {
        self.no_start.binary_search(&next).is_err() && self.no_end.binary_search(&prev).is_err()
    }
}

fn sorted_chars(s: &str) -> Vec<char> {
    let mut v: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// One wrapped line and the cells it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub cells: usize,
}

fn char_cells(atlas: &UiAtlas, c: char) -> usize {
    usize::from(atlas.lookup(c).map_or(1, |g| g.cells))
}

/// Wraps `text` into lines of at most `width` cells (see the module comment). A width of 0
/// gives no lines.
pub fn wrap(atlas: &UiAtlas, text: &str, width: usize, rule: &WrapRule) -> Vec<Line> {
    if width == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        wrap_paragraph(atlas, paragraph, width, rule, &mut out);
    }
    out
}

/// The one separator test, used to pick a break, to trim the end of a line and to skip the start
/// of the next: a space, ASCII or the ideographic space (U+3000) that the pseudo-wide locale
/// makes of it.
pub fn is_separator(c: char) -> bool {
    c == ' ' || c == '\u{3000}'
}

fn wrap_paragraph(atlas: &UiAtlas, text: &str, width: usize, rule: &WrapRule, out: &mut Vec<Line>) {
    let chars: Vec<char> = text.chars().collect();
    let cells: Vec<usize> = chars.iter().map(|&c| char_cells(atlas, c)).collect();
    let n = chars.len();
    if n == 0 {
        out.push(Line {
            text: String::new(),
            cells: 0,
        });
        return;
    }
    let mut start = 0;
    while start < n {
        // The furthest end the line can reach: at least one character.
        let mut end = start;
        let mut used = 0;
        while end < n && used + cells[end] <= width {
            used += cells[end];
            end += 1;
        }
        if end == start {
            end = start + 1;
        }
        if end == n {
            push_line(&chars, &cells, start, n, out);
            return;
        }
        let at = choose_break(&chars, rule, start, end);
        push_line(&chars, &cells, start, at, out);
        start = at;
        if rule.mode == WrapMode::Words {
            while start < n && is_separator(chars[start]) {
                start += 1;
            }
        }
    }
}

/// Whether a line `start..b` may end at `b`, judged on the characters that survive: the last
/// character left after the trailing separators are trimmed, and (in words mode, which skips
/// the separators at the start of the next line) the first character after them. The line must
/// not be empty, and kinsoku must allow the pair.
fn boundary_ok(chars: &[char], rule: &WrapRule, start: usize, b: usize) -> bool {
    let mut last = b;
    while last > start && is_separator(chars[last - 1]) {
        last -= 1;
    }
    if last == start {
        return false;
    }
    let mut first = b;
    if rule.mode == WrapMode::Words {
        while first < chars.len() && is_separator(chars[first]) {
            first += 1;
        }
    }
    chars
        .get(first)
        .is_none_or(|&f| rule.may_break(chars[last - 1], f))
}

/// Where to cut a line that starts at `start` and can reach `end` (exclusive, `end < n`).
fn choose_break(chars: &[char], rule: &WrapRule, start: usize, end: usize) -> usize {
    if rule.mode == WrapMode::Words {
        // Prefer the last separator inside the window: cut before one or just after one.
        for b in (start + 1..=end).rev() {
            let at_separator = is_separator(chars[b]) || is_separator(chars[b - 1]);
            if at_separator && boundary_ok(chars, rule, start, b) {
                return b;
            }
        }
    }
    // Cells mode, or a word longer than the line: the last place the boundary allows.
    for b in (start + 1..=end).rev() {
        if boundary_ok(chars, rule, start, b) {
            return b;
        }
    }
    end
}

fn push_line(chars: &[char], cells: &[usize], start: usize, end: usize, out: &mut Vec<Line>) {
    let mut stop = end;
    while stop > start && is_separator(chars[stop - 1]) {
        stop -= 1;
    }
    out.push(Line {
        text: chars[start..stop].iter().collect(),
        cells: cells[start..stop].iter().sum(),
    });
}
