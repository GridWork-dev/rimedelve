//! Shared helpers of the `rimedelve_ui` tests: the shipped English pack and table, and the
//! test-only CJK fixtures (never under `assets/`).
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use rimedelve_ui::UiAtlas;
use rimedelve_ui::font::FontPack;
use std::path::PathBuf;

/// The repository root.
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn read_root(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).expect("a file of the repository")
}

pub fn fixture(name: &str) -> String {
    std::fs::read_to_string(fixtures().join(name)).expect("a fixture file")
}

/// The shipped English pack, read from its file.
pub fn pack_en() -> FontPack {
    let bytes = std::fs::read(root().join("assets/fonts/fusion-pixel-12-latin.pack"))
        .expect("the shipped English pack");
    FontPack::parse(&bytes).expect("the shipped pack parses")
}

/// The test-only CJK pack.
pub fn pack_cjk() -> FontPack {
    let bytes = std::fs::read(fixtures().join("cjk-test.pack")).expect("the CJK fixture pack");
    FontPack::parse(&bytes).expect("the fixture pack parses")
}

pub fn atlas_en() -> UiAtlas {
    UiAtlas::from_pack(&pack_en())
}

pub fn atlas_cjk() -> UiAtlas {
    UiAtlas::from_pack(&pack_cjk())
}

/// A small seeded generator (an LCG), so the loops of the tests are the same on every run.
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}
