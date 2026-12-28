//! Developer tools for Rimedelve. The binary is `rimedelve_tools`; `main.rs` lists its commands.
//!
//! - [`replay`]: replay files. It plays a recorded descent or campaign again, writes the trace of
//!   the run, and names the first action after which a run differs from the recording.
//! - [`cli`]: the `replay` and `record` commands.
//! - [`validate`]: `validate-ruin`, which looks for places where ice could lock a party in, and
//!   `assign-ids`, which writes the ids file of a ruin.

pub mod bounded;
pub mod cli;
pub mod fsutil;
pub mod replay;
pub mod validate;

use std::path::PathBuf;

/// The repository root: two levels above this crate. Replay files name levels
/// and rules by a path from here. `--root` overrides it.
pub fn default_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
