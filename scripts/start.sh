#!/usr/bin/env bash
# Starts openSkydive. The first run sets everything up (a few minutes, once); later runs start at once.
# The app then asks for what it still needs: macOS permissions and a model key.
# On Linux it needs an X11 session; it warns on Wayland.
# Usage: scripts/start.sh [--demo | --gpt-live]    --demo plays a scripted agent: no key, nothing is clicked.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$HOME/.local/opt/node/bin:$HOME/.local/bin:$PATH"
cd "$ROOT"

need() {
  echo "openSkydive needs $1. $2" >&2
  exit 1
}
command -v uv >/dev/null || need "uv" "Install it with: curl -LsSf https://astral.sh/uv/install.sh | sh"
command -v cargo >/dev/null || need "Rust" "Install it from https://rustup.rs"
command -v npm >/dev/null || need "Node.js" "Install it from https://nodejs.org"
if [ "$(uname)" = "Darwin" ]; then
  xcrun --find swift >/dev/null 2>&1 || need "the Command Line Tools" "Install them with: xcode-select --install"
fi
if [ "$(uname)" = "Linux" ]; then
  pkg-config --exists webkit2gtk-4.1 dbus-1 2>/dev/null ||
    need "the Linux packages" "On Debian or Ubuntu: sudo apt install \$(cat scripts/linux-packages.txt)"
  # The agent takes screenshots and clicks only in an X11 session; on Wayland it can read apps but not act.
  if [ "${XDG_SESSION_TYPE:-}" = "wayland" ] || [ -n "${WAYLAND_DISPLAY:-}" ]; then
    echo "Warning: this is a Wayland session. The agent can't take screenshots, click or type here." >&2
    echo "Log out and pick an X11 session (\"GNOME on Xorg\" or \"Plasma (X11)\") at the login screen." >&2
  fi
fi

# setup-agent.sh writes this when it finishes; a newer setup changes the number.
SETUP_VERSION=12
READY="$ROOT/bridge/.venv/.openskydive-ready"
if [ "$(cat "$READY" 2>/dev/null)" != "$SETUP_VERSION" ]; then
  echo "Setting up the agent. This takes a few minutes, once."
  "$ROOT/scripts/setup-agent.sh"
  echo "$SETUP_VERSION" >"$READY"
fi
[ -d node_modules ] || npm install

if [ "${1:-}" = "--demo" ]; then export OPENSKYDIVE_FAKE=1; fi
if [ "${1:-}" = "--gpt-live" ]; then
  [ "$(uname)" = "Darwin" ] || need "macOS" "The GPT-Live preview uses the native Mac audio device."
  uv pip install --python "$ROOT/bridge/.venv/bin/python" -e "$ROOT/bridge[gpt-live]"
  if [ -z "${OPENSKYDIVE_VAD_MODEL:-}" ] && [ ! -f "$HOME/.cache/openskydive/voice/silero_vad.onnx" ]; then
    # Only the ONNX weights are needed. Keep the optional package out of the bridge's import path.
    export OPENSKYDIVE_VAD_MODEL="$ROOT/build/silero/silero_vad/data/silero_vad.onnx"
    if [ ! -f "$OPENSKYDIVE_VAD_MODEL" ]; then
      uv pip install --python "$ROOT/bridge/.venv/bin/python" --no-deps --target "$ROOT/build/silero" silero-vad==6.2.0
    fi
  fi
  export OPENSKYDIVE_GPT_LIVE=1
fi
exec npx tauri dev
