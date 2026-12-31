#!/usr/bin/env bash
# The one check: every test, on Linux. GitHub and the push guard run exactly this.
# It needs Rust, CMake and a C++ compiler. The first time takes several minutes, later ones about one.
set -euo pipefail
cd "$(dirname "$0")/.."

# Documentation cannot break anything here. On GitHub, build.yml asks the same script.
if [[ -z "${CI:-}" && "$(bash scripts/changed.sh)" == docs ]]; then
  echo "Only documentation changed since origin/main: nothing to test."
  exit 0
fi

# Mistakes in the workflows and these scripts, found in seconds. Each tool is used if it is installed.
if command -v shellcheck >/dev/null; then shellcheck scripts/*.sh .githooks/pre-push; fi
if command -v actionlint >/dev/null; then actionlint; fi

# The bundled Opus sources predate CMake 4.
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cargo test --locked --workspace
