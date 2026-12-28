//! The pseudo-wide locale: a made-up language twice as wide as English. The tests draw the game's
//! panels in it, to check that a language with longer words would fit.
//!
//! [`pseudo_wide`] turns the English table text into a locale table in which every printable
//! ASCII character of the template (letters, digits, punctuation, and the space, which becomes
//! the ideographic space) is its full-width form, two cells wide; placeholders are kept. The
//! table's header says `@args fullwidth`, so every substituted argument is mapped the same way
//! at format time, and every rendered string is exactly twice as wide as the English render with
//! the same arguments. The locale is generated, never shipped: its font pack is a test fixture.

use crate::text::{Table, TextError, full_width};

/// The tag of the generated locale.
pub const PSEUDO_TAG: &str = "pw";

/// The pseudo-wide table made from the English table `en_text`, ready for [`crate::Strings::load`]
/// as the file `pw.txt` (with the English plural and wrap rules).
pub fn pseudo_wide(en_text: &str) -> Result<String, TextError> {
    let en = Table::parse(en_text)?;
    let mut out = String::new();
    out.push_str("@locale ");
    out.push_str(PSEUDO_TAG);
    out.push_str("\n@name Pseudo wide\n@font ");
    out.push_str(&en.font);
    out.push_str("\n@plural ");
    out.push_str(&en.plural);
    out.push_str("\n@wrap ");
    out.push_str(&en.wrap);
    out.push_str("\n@args fullwidth\n");
    for key in en.keys() {
        if let Some(t) = en.template(key) {
            out.push_str(key);
            out.push_str(" = ");
            out.push_str(&t.serialize(full_width));
            out.push('\n');
        }
    }
    Ok(out)
}
