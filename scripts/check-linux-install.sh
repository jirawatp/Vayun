#!/usr/bin/env bash
# Installs a built Vayun .deb with apt, as a user does, checks what the installed app runs, and removes it.
# Usage: scripts/check-linux-install.sh path/to/Vayun.deb
# Needs sudo (asks for your password twice: install, remove) and an X display (DISPLAY; xvfb-run in CI).
# It installs and then removes the package: if Vayun was already installed, it is removed afterwards.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
deb="$(realpath "$1")"
pkg="$(dpkg-deb -f "$deb" Package)"
step() { printf '\n== %s\n' "$*"; }

step "Install $pkg $(dpkg-deb -f "$deb" Version) ($(dpkg-deb -f "$deb" Architecture)) with apt"
dpkg-deb -f "$deb" Depends
sudo apt-get install -y "$deb"
dpkg -s "$pkg" | grep -E '^(Status|Version):'

bridge="$(dpkg -L "$pkg" | grep -E '^/usr/lib/[^/]+/bridge$' | head -n 1)"
app="$(dpkg -L "$pkg" | grep -E '^/usr/bin/[^/]+$' | head -n 1)"
helper="$bridge/screen-stream-linux/vayun-screen-stream"
echo "app: $app"
echo "bridge: $bridge"

step "The screen stream helper is installed as a program"
test -x "$helper" || { echo "missing or not executable: $helper" >&2; exit 1; }
ls -l "$helper"
ldd "$helper" | grep -E 'not found' && { echo "the helper misses a library" >&2; exit 1; }

step "The installed runtime is complete, and its bridge runs the installed helper"
PYTHONPATH="$bridge" VAYUN_CHECK_SCREEN_STREAM=1 "$bridge/runtime/bin/python3" -B -s "$ROOT/scripts/check_runtime.py"

step "The agent's desktop driver loads on the system python3 ($(/usr/bin/python3 -V 2>&1))"
driver="$(echo "$bridge"/runtime/lib/python3.*/site-packages/computer_use/_resources/os_adapter/linux/.build/runtime)"
/usr/bin/python3 -I "$ROOT/scripts/linux_driver_pythons.py" check "$driver"

step "The installed bridge streams a window and gets its first frame"
"$bridge/runtime/bin/python3" -B -s -E "$ROOT/scripts/check_linux_install.py" "$bridge"

step "The installed app's setup check reaches the bridge ($app --doctor; no model key here)"
report="$("$app" --doctor 2>&1)" || true
echo "$report"
grep -q "Agent runtime: ready" <<<"$report" || { echo "the app's setup check did not find the runtime ready" >&2; exit 1; }

step "The installed app starts and keeps running for 15 s"
log="$(mktemp)"
"$app" >"$log" 2>&1 &
started=$!
sleep 15
if kill -0 "$started" 2>/dev/null; then
  echo "still running after 15 s (pid $started)"
  pgrep -a -P "$started" || true
  kill "$started"
  wait "$started" 2>/dev/null || true
  tail -n 20 "$log"
else
  wait "$started" && code=0 || code=$?
  tail -n 40 "$log"
  echo "the app exited within 15 s (exit $code)" >&2
  exit 1
fi

step "Remove $pkg with apt"
sudo apt-get remove -y "$pkg"
for path in "$helper" "$app" "$bridge/openskydive_bridge"; do
  [ ! -e "$path" ] || { echo "still there after removal: $path" >&2; exit 1; }
done
dpkg -s "$pkg" 2>/dev/null | grep -E '^Status:' || echo "Status: not installed"
echo
echo "Installed, checked and removed: $deb"
