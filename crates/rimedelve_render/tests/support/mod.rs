//! Helpers shared by the integration tests of `rimedelve_render`.

// A failed setup in a helper should stop the run with its reason.
#![allow(clippy::expect_used)]
// Each test file that includes this module uses some of it.
#![allow(dead_code)]

pub mod planes; // The cell planes of a frame and the turn counts
