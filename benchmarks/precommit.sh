#!/usr/bin/env bash
# Run from any directory. No staging, commits, pushes or Git configuration.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ! -d benchmarks/node_modules/playwright-core || ! -d benchmarks/node_modules/ws ]]; then
  printf '%s\n' 'Install test dependencies with npm ci --prefix benchmarks --ignore-scripts' >&2
  exit 1
fi
unset STINT_CSS_CHROME STINT_PLAYWRIGHT STINT_RENDER_PYTHON STINT_RENDER_RUST STINT_IDB_DIR STINT
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
cargo build --locked -p stint-cli
node benchmarks/platform.mjs
node benchmarks/compat/run.mjs --strict --chrome --repeat 3 --baseline benchmarks/compat/baseline.json
node benchmarks/smoke.mjs
git diff --check
git diff --cached --check
printf '%s\n' 'Pre-commit checks passed.'
