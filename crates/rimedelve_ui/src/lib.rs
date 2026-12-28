//! The game's own UI, as data: panels in a baked bitmap font on a grid of their own.
//!
//! `rimedelve_ui` has no GPU code and depends only on `rimedelve_game`. It turns text and
//! view-models into a [`UiBuffer`], a grid of UI cells (a 16-bit atlas slot, a width flag, ink and
//! background), and gives the atlas and a CPU rasteriser. The renderer draws the buffer last, over
//! the world, at an integer scale; only a clear cell lets the world show through. Everything that
//! decides layout is integer, so native and browser agree.
//!
//! - [`font`]: the font pack, 6 by 12 one-bit tiles baked from Fusion Pixel 12px.
//! - [`cell`], [`atlas`]: UI cells, the append-only atlas and the rasteriser.
//! - [`text`], [`plural`], [`pseudo`], [`keys`], [`messages`]: string tables as data, plural
//!   rules as data, the pseudo-wide test locale, the key constants, and what a game event says.
//! - [`wrap`], [`layout`]: wrapping by cells, rectangles, frames, the meter and the fit rule.
//! - [`grid`]: the UI scale rule and pointer-to-cell hit-testing.
//! - [`ui`], [`widgets`], [`input`]: the modal stack, focus, the widgets and the pointer rules.
//! - [`views`], [`panels`]: the view-models, the docked HUD and the game panels.
//! - [`gallery`]: named fixture panels, the unit of text snapshots.

pub mod atlas;
pub mod cell;
pub mod embedded;
#[cfg(not(target_arch = "wasm32"))]
pub mod files;
pub mod font;
pub mod gallery;
// The gallery's fixtures for the ruin descent.
pub mod gallery_ruin;
pub mod grid;
pub mod input;
pub mod keys;
pub mod layout;
pub mod messages;
pub mod panels;
pub mod plural;
pub mod pseudo;
pub mod text;
pub mod ui;
pub mod views;
pub mod widgets;
pub mod wrap;

pub use atlas::{UiAtlas, rasterise};
pub use cell::{UiBuffer, UiCell, Width};
pub use font::{FontError, FontPack};
pub use grid::{Hit, PxRect, UiGrid, pointer_cell, ui_grid};
pub use input::{
    Button, Cursor, HudButton, Panel, Pointer, SettingsIntent, Step, UiAction, UiEvent, UiIntent,
};
pub use layout::Rect;
pub use text::{Args, Strings};
pub use ui::Ui;
