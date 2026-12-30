#!/usr/bin/env bash
# The one check: every test, on Linux. GitHub and the push guard run exactly this.
# It needs Rust, CMake and a C++ compiler. The first time takes several minutes, later ones about one.
set -euo pipefail
cd "$(dirname "$0")/.."
# The bundled Opus sources predate CMake 4.
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cargo test --locked --workspace
