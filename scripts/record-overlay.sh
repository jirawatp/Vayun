#!/usr/bin/env bash
# Records the bar while the demo agent runs a task and a follow-up, then measures the frames.
# Development only. It uses its own settings folder, so your settings are not touched.
#   scripts/record-overlay.sh [out-dir] [seconds]
# VAYUN_RECORD_VIEW=panel records the panel instead of the pill.
# Quit any running Vayun first. The app that runs this needs Screen Recording permission.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$HOME/.local/opt/node/bin:$HOME/.local/bin:/opt/homebrew/bin:$PATH"
OUT="$(mkdir -p "${1:-$ROOT/logs/recording}" && cd "${1:-$ROOT/logs/recording}" && pwd)"
LENGTH="${2:-16}"
REGION="${VAYUN_RECORD_REGION:-780,0,1000,420}"
HOME_DIR="$OUT/home"

if lsof -nP -iTCP:1420 -sTCP:LISTEN >/dev/null 2>&1; then
  echo "Something is already serving port 1420 (a running Vayun?). Quit it first." >&2
  exit 1
fi
rm -rf "$OUT" && mkdir -p "$HOME_DIR" "$OUT/frames"
VIEW="${VAYUN_RECORD_VIEW:-pill}"
cat > "$HOME_DIR/settings.json" <<JSON
{"appearance": "pill", "showMascot": false, "defaultView": "$VIEW", "micOn": false, "mcpEnabled": true, "keepHistory": false, "shortcuts": {}}
JSON

# VAYUN_RECORD_REAL=1 uses the real agent (and your model key) instead of the demo.
[ "${VAYUN_RECORD_REAL:-0}" = "1" ] || export VAYUN_FAKE=1
export VAYUN_HOME="$HOME_DIR" VAYUN_MCP_FILE="$HOME_DIR/mcp.json" VAYUN_TRACE_LAYOUT=1 VAYUN_RECORDING=1
set -m
(cd "$ROOT" && exec npx tauri dev) >"$OUT/app.log" 2>&1 &
APP=$!
trap 'kill -- -"$APP" 2>/dev/null || true' EXIT

for _ in $(seq 1 240); do [ -s "$HOME_DIR/mcp.json" ] && break; sleep 0.5; done
[ -s "$HOME_DIR/mcp.json" ] || { echo "The app did not start; see $OUT/app.log" >&2; exit 1; }
sleep 3

screencapture -x -v -V "$LENGTH" -R "$REGION" "$OUT/overlay.mov" &
RECORDER=$!
sleep 1.5
DRIVER="${VAYUN_RECORD_DRIVER:-$ROOT/scripts/drive_demo.py}"
"$ROOT/bridge/.venv/bin/python" "$DRIVER" "$HOME_DIR/mcp.json" \
  "Export the Q3 report as a PDF" "Now email it to the team" | tee "$OUT/driver.log"
wait "$RECORDER"

ffmpeg -v error -i "$OUT/overlay.mov" -vf fps=30 "$OUT/frames/f%04d.png"
ffmpeg -v error -i "$OUT/overlay.mov" -vf "fps=3,scale=500:-1,tile=3x8" -frames:v 1 "$OUT/sheet.png"
grep -c "layout: place_bar" "$OUT/app.log" | sed 's/^/place_bar calls: /' | tee "$OUT/stats.txt"
uv run -q --with pillow --with numpy python "$ROOT/scripts/overlay_frames.py" "$OUT/frames" | tee -a "$OUT/stats.txt"
echo "Recording: $OUT/overlay.mov  Contact sheet: $OUT/sheet.png"
