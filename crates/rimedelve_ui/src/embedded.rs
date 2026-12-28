//! The English font pack, embedded so the game cannot start without text. The pack of any other
//! locale is a file read at run time.

use crate::font::FontPack;

/// The shipped English pack's bytes. `tools/prepare-assets.py` makes the file from the pixel rows
/// in `assets/fonts/fusion-pixel-12-latin.pixels`.
pub const PACK_EN_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-12-latin.pack");

/// The shipped English pack. A test checks that the embedded bytes parse. If they ever did not, the
/// result would be an empty pack (every character draws as tofu), not a panic.
pub fn pack_en() -> FontPack {
    FontPack::parse(PACK_EN_BYTES)
        .unwrap_or_else(|_| crate::font::FontPackBuilder::new(10, 2, 8, 6).build())
}
