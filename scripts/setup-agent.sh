#!/usr/bin/env bash
# Installs the bridge and the openJiuwen computer-use agent it drives.
# scripts/start.sh runs it when needed; run it by hand only to use another computer-use checkout.
# Usage: scripts/setup-agent.sh [computer-use checkout dir]
# The default checkout is kept at the commit in scripts/computer-use.ref, the one the installers ship.
# A checkout named here is used as it is.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CU_DIR="${1:-$HOME/.vayun/computer-use}"
case "$CU_DIR" in /*) ;; *) CU_DIR="$PWD/$CU_DIR" ;; esac  # the same folder after cd bridge below
cu_value() { sed -n "s/^$1=//p" "$ROOT/scripts/computer-use.ref"; }
CU_REPO="$(cu_value repo)"
CU_REF="$(python3 "$ROOT/scripts/computer_use_patches.py" ref)"
# Applies scripts/computer-use-patches and tells the user's own changes from the patches' (see the script).
patches() { python3 "$ROOT/scripts/computer_use_patches.py" "$@"; }

command -v uv >/dev/null || { echo "uv is needed: https://docs.astral.sh/uv/"; exit 1; }

# The Linux driver runs on the system Python, which must load AT-SPI through PyGObject.
if [ "$(uname)" = "Linux" ]; then
  DESKTOP_PYTHON="${COMPUTER_USE_PYTHON:-/usr/bin/python3}"
  "$DESKTOP_PYTHON" -c "import gi; gi.require_version('Atspi', '2.0'); from gi.repository import Atspi" 2>/dev/null || {
    echo "The agent needs AT-SPI for $DESKTOP_PYTHON. On Debian or Ubuntu:"
    echo "  sudo apt install \$(cat scripts/linux-packages.txt)"
    exit 1
  }
fi

# Setup marks the commit it checked out, so commits made on top of it are known as the user's own.
SETUP_MARK="refs/vayun/setup/head"  # --glob below adds /* to refs/vayun/setup
fetch_ref() {
  git -C "$CU_DIR" fetch -q --depth 1 "$CU_REPO" "$CU_REF" &&
    git -C "$CU_DIR" checkout -q FETCH_HEAD &&
    git -C "$CU_DIR" update-ref "$SETUP_MARK" HEAD
}
# Commits reachable from HEAD but from no remote branch and from no commit setup checked out.
# A checkout an earlier setup made has no mark, but its FETCH_HEAD is the commit it fetched.
own_commits() {
  fetched="$(git -C "$CU_DIR" rev-parse -q --verify FETCH_HEAD)"
  [ -n "$(git -C "$CU_DIR" rev-list -n 1 HEAD --not --remotes --glob=refs/vayun/setup $fetched)" ]
}
# Changes other than the patches an earlier setup applied.
# 2: it cannot be told, which is no answer: setup stops rather than move or keep the checkout on a guess.
own_changes() {
  local found=0
  patches own-changes "$CU_DIR" || found=$?
  [ "$found" -le 1 ] || { echo "Setup stops: $CU_DIR is neither moved nor patched." >&2; exit 1; }
  return "$found"
}
# A git worktree's .git is a file, so -e and not -d.
if [ ! -e "$CU_DIR/.git" ]; then
  if [ -d "$CU_DIR" ] && [ -n "$(ls -A "$CU_DIR")" ]; then
    echo "$CU_DIR is not a git checkout and is not empty, so computer-use is not fetched into it." >&2
    echo "Name an empty folder or a computer-use checkout." >&2
    exit 1
  fi
  [ -d "$CU_DIR" ] && made_dir=0 || made_dir=1
  mkdir -p "$CU_DIR"
  git init -q "$CU_DIR"
  if ! fetch_ref; then
    if git -C "$CU_DIR" rev-parse -q --verify HEAD >/dev/null; then
      # Checked out, then failed (a hook, say): the next setup goes on from here.
      echo "Checking out computer-use ${CU_REF:0:7} into $CU_DIR failed. Run setup again, or remove it to start over." >&2
    else
      # Nothing checked out: remove the empty repository, which would stop every later setup.
      rm -rf "$CU_DIR/.git" || echo "Could not remove $CU_DIR/.git; remove it by hand." >&2
      if [ "$made_dir" = 1 ]; then rmdir "$CU_DIR" 2>/dev/null || true; fi
      echo "Fetching computer-use ${CU_REF:0:7} from $CU_REPO failed." >&2
    fi
    exit 1
  fi
elif ! git -C "$CU_DIR" rev-parse -q --verify HEAD >/dev/null; then
  # A checkout with no commit yet, as an earlier fetch that failed could leave: nothing in it to keep.
  fetch_ref || { echo "Fetching computer-use ${CU_REF:0:7} from $CU_REPO failed." >&2; exit 1; }
elif [ "$(git -C "$CU_DIR" rev-parse HEAD)" != "$CU_REF" ]; then
  if [ $# -gt 0 ]; then
    echo "Note: $CU_DIR is not at computer-use ${CU_REF:0:7}, the commit Vayun is tested with; using it as it is."
  elif own_changes || own_commits; then
    what="changes"
    own_changes || what="commits"
    echo "$CU_DIR has $what of its own, so it is not moved to computer-use ${CU_REF:0:7}." >&2
    echo "Keep them by passing it: scripts/setup-agent.sh $CU_DIR; or remove it to start over." >&2
    exit 1
  else
    echo "Moving $CU_DIR to computer-use ${CU_REF:0:7}, the commit Vayun is tested with."
    patches restore "$CU_DIR"  # only the patches' edits; patched again below
    fetch_ref
  fi
fi
[ "$(git -C "$CU_DIR" rev-parse HEAD)" = "$CU_REF" ] && git -C "$CU_DIR" update-ref "$SETUP_MARK" HEAD

cd "$ROOT/bridge"
[ -d .venv ] || uv venv --python 3.12
patches apply "$CU_DIR"
uv pip install --python .venv -e ".[dev,mcp,live]" -e "$CU_DIR[agent]" opentelemetry-exporter-otlp-proto-common

# Builds the native helper (Swift on macOS, C# on Windows, AT-SPI on Linux) that sees and uses apps.
(cd "$CU_DIR" && "$ROOT/bridge/.venv/bin/computer-use-build")

echo "The agent is set up. Vayun asks for permissions and a key when it starts."
