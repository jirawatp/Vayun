#!/usr/bin/env bash
# Runs every test suite: overlay (TypeScript), core (Rust), bridge (Python), build scripts (Python).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$HOME/.local/opt/node/bin:$HOME/.local/bin:$PATH"
# generate_context! fails to compile when tauri.conf.json's frontendDist is missing; the tests never load it.
mkdir -p "$ROOT/dist"
# One command a line: set -e ignores a failure before the last && of a list.
cd "$ROOT"
npx tsc --noEmit
npx vitest run
cd "$ROOT/src-tauri"
cargo test --lib --test mcp_mode --test update --test doctor --quiet
cargo clippy --quiet -- -D warnings
# What the native Windows app decides and says without a window or a device.
cd "$ROOT/native"
cargo test --locked --quiet --manifest-path voice-session/Cargo.toml
cargo test --locked --quiet --manifest-path realtime/Cargo.toml
cargo test --locked --quiet --manifest-path speech/Cargo.toml
cargo test --locked --quiet --manifest-path vision/Cargo.toml
cd "$ROOT/bridge"
.venv/bin/python -m pytest -q
# The bridge's Python: the system's may be too old for the bridge code these tests import.
cd "$ROOT"
bridge/.venv/bin/python -m unittest discover -s scripts/tests
