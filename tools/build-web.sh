#!/bin/sh
# Keep the build machine's paths out of browser diagnostics.
set -eu
cd "$(dirname "$0")/.."
project_dir=$(pwd -P)
cargo_dir=${CARGO_HOME:-$HOME/.cargo}
export RIMEDELVE_BUILD_STAMP=dev
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$project_dir=/src --remap-path-prefix=$cargo_dir=/cargo"
exec trunk build --release --locked "$@"
