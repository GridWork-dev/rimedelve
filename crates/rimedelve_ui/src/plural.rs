//! Plural rules as data.
//!
//! A locale's header names a rule file (`@plural one-other` reads `plural-one-other.txt`). The
//! file holds one line per category, in a restricted CLDR-like grammar over whole numbers:
//!
//! ```text
//! # Czech-like: three classes
//! one: n = 1
//! few: n = 2..4
//! other:
//! ```
//!
//! ```text
//! cond  := and ('or' and)*
//! and   := rel ('and' rel)*
//! rel   := 'n' ['%' NUMBER] ('=' | '!=') range (',' range)*
//! range := NUMBER | NUMBER '..' NUMBER
//! ```
//!
//! Categories are `zero one two few many other`; `other` is required and has no condition. The
//! first category whose condition holds wins, in file order; `other` wins when none does. A
//! language with other plural classes needs files, not code. Fractions, gender and case are out
//! of scope on purpose.

use std::fmt;

/// A plural category (the CLDR names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl Category {
    /// The name used in `key[category]` and in rule files.
    pub fn name(self) -> &'static str {
        match self {
            Category::Zero => "zero",
            Category::One => "one",
            Category::Two => "two",
            Category::Few => "few",
            Category::Many => "many",
            Category::Other => "other",
        }
    }

    /// The category named `s`, if there is one.
    pub fn from_name(s: &str) -> Option<Category> {
        Some(match s {
            "zero" => Category::Zero,
            "one" => Category::One,
            "two" => Category::Two,
            "few" => Category::Few,
            "many" => Category::Many,
            "other" => Category::Other,
            _ => return None,
        })
    }
}

/// Why a rule file did not parse. `line` counts from 1; 0 means the file as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluralError {
    pub line: usize,
    pub kind: PluralErrorKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluralErrorKind {
    /// The text before the colon is not a category.
    UnknownCategory(String),
    /// A category is declared twice.
    DuplicateCategory(Category),
    /// The line has no colon.
    NoColon,
    /// A condition that does not fit the grammar; the text says where.
    BadCondition(String),
    /// `other` is missing, or has a condition.
    OtherRule,
    /// A number too large for the rule engine.
    Number,
}

impl fmt::Display for PluralError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "plural rules, line {}: ", self.line)?;
        match &self.kind {
            PluralErrorKind::UnknownCategory(s) => write!(f, "unknown category {s:?}"),
            PluralErrorKind::DuplicateCategory(c) => write!(f, "category {} twice", c.name()),
            PluralErrorKind::NoColon => write!(f, "expected `category: condition`"),
            PluralErrorKind::BadCondition(s) => write!(f, "bad condition: {s}"),
            PluralErrorKind::OtherRule => {
                write!(f, "`other:` is required and takes no condition")
            }
            PluralErrorKind::Number => write!(f, "number too large"),
        }
    }
}

impl std::error::Error for PluralError {}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Relation {
    modulo: Option<u64>,
    negate: bool,
    ranges: Vec<(u64, u64)>,
}

impl Relation {
    fn holds(&self, n: u64) -> bool {
        let v = self.modulo.map_or(n, |m| n % m);
        let inside = self.ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&v));
        inside != self.negate
    }
}

/// `or` of `and`s of relations.
type Condition = Vec<Vec<Relation>>;

/// A parsed rule file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plural {
    rules: Vec<(Category, Condition)>,
}

impl Plural {
    /// The rule English uses: `one: n = 1`, everything else `other`.
    pub fn one_other() -> Plural {
        Plural {
            rules: vec![(
                Category::One,
                vec![vec![Relation {
                    modulo: None,
                    negate: false,
                    ranges: vec![(1, 1)],
                }]],
            )],
        }
    }

    /// Reads a rule file. Comments start with `#`; blank lines are ignored.
    pub fn parse(text: &str) -> Result<Plural, PluralError> {
        let mut rules: Vec<(Category, Condition)> = Vec::new();
        let mut seen_other = false;
        for (i, raw) in text.lines().enumerate() {
            let line_no = i + 1;
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let err = |kind| PluralError {
                line: line_no,
                kind,
            };
            let Some((name, cond)) = line.split_once(':') else {
                return Err(err(PluralErrorKind::NoColon));
            };
            let name = name.trim();
            let Some(category) = Category::from_name(name) else {
                return Err(err(PluralErrorKind::UnknownCategory(name.to_string())));
            };
            if rules.iter().any(|(c, _)| *c == category)
                || (category == Category::Other && seen_other)
            {
                return Err(err(PluralErrorKind::DuplicateCategory(category)));
            }
            if category == Category::Other {
                if !cond.trim().is_empty() {
                    return Err(err(PluralErrorKind::OtherRule));
                }
                seen_other = true;
                continue;
            }
            let condition = parse_condition(cond).map_err(err)?;
            rules.push((category, condition));
        }
        if !seen_other {
            return Err(PluralError {
                line: 0,
                kind: PluralErrorKind::OtherRule,
            });
        }
        Ok(Plural { rules })
    }

    /// The category of `n`.
    pub fn category(&self, n: u64) -> Category {
        for (category, cond) in &self.rules {
            if cond.iter().any(|and| and.iter().all(|r| r.holds(n))) {
                return *category;
            }
        }
        Category::Other
    }

    /// The categories this rule can give, in the order of [`Category`], `other` included.
    pub fn categories(&self) -> Vec<Category> {
        let mut all: Vec<Category> = self.rules.iter().map(|(c, _)| *c).collect();
        all.push(Category::Other);
        all.sort();
        all
    }
}

fn parse_condition(text: &str) -> Result<Condition, PluralErrorKind> {
    let bad = |what: &str| PluralErrorKind::BadCondition(what.to_string());
    let tokens = tokenize(text)?;
    if tokens.is_empty() {
        return Err(bad("empty condition"));
    }
    let mut cond: Condition = vec![Vec::new()];
    let mut at = 0;
    loop {
        let (relation, next) = parse_relation(&tokens, at)?;
        if let Some(last) = cond.last_mut() {
            last.push(relation);
        }
        at = next;
        match tokens.get(at) {
            None => break,
            Some(Token::And) => at += 1,
            Some(Token::Or) => {
                cond.push(Vec::new());
                at += 1;
            }
            Some(_) => return Err(bad("expected `and`, `or` or the end")),
        }
    }
    Ok(cond)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    N,
    Percent,
    Eq,
    Ne,
    Comma,
    Dots,
    And,
    Or,
    Num(u64),
}

fn tokenize(text: &str) -> Result<Vec<Token>, PluralErrorKind> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' => i += 1,
            '%' => {
                out.push(Token::Percent);
                i += 1;
            }
            '=' => {
                out.push(Token::Eq);
                i += 1;
            }
            ',' => {
                out.push(Token::Comma);
                i += 1;
            }
            '!' if chars.get(i + 1) == Some(&'=') => {
                out.push(Token::Ne);
                i += 2;
            }
            '.' if chars.get(i + 1) == Some(&'.') => {
                out.push(Token::Dots);
                i += 2;
            }
            '0'..='9' => {
                let mut v: u64 = 0;
                while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
                    v = v
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(u64::from(d)))
                        .ok_or(PluralErrorKind::Number)?;
                    i += 1;
                }
                out.push(Token::Num(v));
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                while chars.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                out.push(match word.as_str() {
                    "n" => Token::N,
                    "and" => Token::And,
                    "or" => Token::Or,
                    other => {
                        return Err(PluralErrorKind::BadCondition(format!(
                            "unknown word {other:?}"
                        )));
                    }
                });
            }
            other => {
                return Err(PluralErrorKind::BadCondition(format!(
                    "unexpected character {other:?}"
                )));
            }
        }
    }
    Ok(out)
}

fn parse_relation(tokens: &[Token], mut at: usize) -> Result<(Relation, usize), PluralErrorKind> {
    let bad = |what: &str| PluralErrorKind::BadCondition(what.to_string());
    if tokens.get(at) != Some(&Token::N) {
        return Err(bad("a relation starts with `n`"));
    }
    at += 1;
    let mut modulo = None;
    if tokens.get(at) == Some(&Token::Percent) {
        at += 1;
        match tokens.get(at) {
            Some(Token::Num(m)) if *m > 0 => modulo = Some(*m),
            Some(Token::Num(_)) => return Err(bad("modulo by zero")),
            _ => return Err(bad("expected a number after `%`")),
        }
        at += 1;
    }
    let negate = match tokens.get(at) {
        Some(Token::Eq) => false,
        Some(Token::Ne) => true,
        _ => return Err(bad("expected `=` or `!=`")),
    };
    at += 1;
    let mut ranges = Vec::new();
    loop {
        let Some(Token::Num(lo)) = tokens.get(at) else {
            return Err(bad("expected a number or a range"));
        };
        at += 1;
        let hi = if tokens.get(at) == Some(&Token::Dots) {
            at += 1;
            let Some(Token::Num(hi)) = tokens.get(at) else {
                return Err(bad("expected a number after `..`"));
            };
            at += 1;
            *hi
        } else {
            *lo
        };
        if hi < *lo {
            return Err(bad("a range runs upward"));
        }
        ranges.push((*lo, hi));
        if tokens.get(at) == Some(&Token::Comma) {
            at += 1;
        } else {
            break;
        }
    }
    Ok((
        Relation {
            modulo,
            negate,
            ranges,
        },
        at,
    ))
}
