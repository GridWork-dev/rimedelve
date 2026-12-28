//! `rimedelve_assets`: the asset formats of the 3D view and the CPU code that reads them. A bad
//! file never makes it panic: every mistake is an [`AssetError`], with the line number when the
//! file is text.
//!
//! What the renderer needs to draw the world with glyphs:
//!
//! - [`vocab`]: the glyphs that each material may use (`assets/data/glyphs.txt`).
//! - `font`: a small TrueType reader that turns glyph outlines into grey pixels.
//! - `world_font`: the glyph set of the world, how the font fits a cell, and the glyph atlas.
//! - [`shape`]: which part of its cell each glyph fills, and how a glyph is matched to a patch of
//!   the picture.
pub mod error;
pub mod font;
pub mod shape;
mod text;
pub mod vocab;
pub mod world_font;

pub use error::{AssetError, AssetErrorKind};
pub use shape::{AtlasView, Fit, Shape, ShapeTable, best_match};
pub use vocab::{GlyphSource, Material, Vocabulary};
