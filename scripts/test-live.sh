#!/usr/bin/env bash
# Runs the live tests: the real agent and model, in dry run (it reads the screen, clicks nothing).
# Needs OPENROUTER_API_KEY and the macOS permissions; costs a few cents.
# VAYUN_MAX_TOKENS lowers each call's output limit for a small balance, e.g. 900.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/bridge" && VAYUN_LIVE=1 .venv/bin/python -m pytest -m live -v "$@"
