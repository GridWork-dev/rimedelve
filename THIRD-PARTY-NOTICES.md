# Third-party notices

The English UI uses a Latin subset of Fusion Pixel Font 2026.11.10 by TakWolf. Its pixel rows are checked in and the setup script reconstructs the game font pack byte for byte. The [Fusion Pixel licence](assets/fonts/LICENSE-OFL.txt) and [upstream notices](assets/fonts/LICENSES/) accompany the subset under SIL OFL 1.1. The test-only wide glyphs are synthetic.

The 3D renderer uses JetBrains Mono Regular 2.304. Setup downloads the original Regular file under the [JetBrains Mono licence](assets/fonts/world/OFL-JetBrainsMono.txt). Builds that use the font embed that file.

The font tooling in `rimedelve_assets` adapts `Raster::draw_line` from [font-rs](https://github.com/raphlinus/font-rs/blob/297f749066f874a8e4b63e3824d9b4a79a6f7b69/src/raster.rs). Copyright 2015 Google Inc. All rights reserved. The adapted function is covered by the [Apache License 2.0](LICENSES/Apache-2.0.txt). Changes are noted at the function. The remaining original crate code is MIT-licensed.

Cargo resolves external dependencies and their transitive dependencies from [Cargo.lock](Cargo.lock). They retain their own licences. The flat-cell renderer uses the public-domain [font8x8 bitmap tables](https://crates.io/crates/font8x8). Include the applicable third-party notices when distributing a compiled copy.

The [asset record](ASSETS.json) lists the art, fonts, authored game data and figures shipped in this tree.
