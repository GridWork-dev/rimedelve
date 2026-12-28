//! The text format of stored files, the store trait and the settings document.
//!
//! - [`envelope`]: the canonical text container with a check per block and a digest per section,
//!   a strict reader that survives a damaged block, and a canonical writer;
//! - [`codec`]: canonical integers, lines and the FNV-1a checksum;
//! - [`store`]: the [`store::Store`] trait every backend implements, the stored value that holds
//!   the current and the previous document, and an in-memory store with fault injection for tests;
//! - [`settings`]: the settings document (keys, interface scale, locale), the only one the
//!   game stores for a player.
//!
//! Backends that touch a disk or a browser live in `rimedelve_client`.

pub mod codec;
pub mod envelope;
pub mod errors;
pub mod settings;
pub mod store;

pub use envelope::{
    Block, Document, Kind, Meta, Raw, Section, is_sound, peek_revision, read, read_bytes, write,
};
pub use errors::{DamagedBlock, SaveError};
pub use store::{Store, StoreError, WriteId};
