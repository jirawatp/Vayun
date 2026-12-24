"""Whether the computer-use driver in use has openSkydive's patches (scripts/computer-use-patches) that the
bridge relies on, read from the installed driver's own files, not from the setup's version number.

Without patch 0003 a reset kills the driver's worker only, and what a call's code left running (a thread, another
program) goes on acting with nobody checking; the bridge would rely on it and be wrong, so it says so and runs
nothing instead (review 12-18). Without patch 0009 the driver can save typed text and window observations to its
session journal. The bridge requires both patches before connecting. ``scripts/setup-agent.sh`` applies them.
"""

import importlib.util
import re
from pathlib import Path

from .openjiuwen_shapes import AgentFailed

# Each patch the bridge relies on, its file in the driver's MCP package, the marker and its minimum revision.
# An older patch passed a check for the file alone (review 12-18).
# Revision 7 knows the Windows driver's own exit watcher. Earlier cleanup can reset a healthy driver.
REQUIRED = {
    "0003-end-what-a-call-leaves-running.patch": ("leftover.py", "REVISION", 7),
    "0009-disable-session-journal.patch": ("diagnostics.py", "OPENSKYDIVE_NO_JOURNAL_REVISION", 1),
}

_find = importlib.util.find_spec  # where the driver's package is, without importing it (tests stand in for it)

UNPATCHED = ("The computer-use driver installed here lacks openSkydive's patch {names}, or has an older version of "
             "it. This fork requires worker cleanup and a disabled session journal. "
             "Run scripts\\setup-agent.ps1 on Windows, "
             "or scripts/setup-agent.sh on macOS and Linux.")


def missing() -> list[str]:
    """The patches in ``REQUIRED`` the installed driver lacks, or has at an older revision; all of them when its MCP
    package is not found."""
    try:
        spec = _find("computer_use_mcp")
    except (ImportError, ValueError):
        spec = None
    folders = [Path(folder) for folder in (spec.submodule_search_locations or ())] if spec is not None else []
    return [patch for patch, (filename, marker, revision) in REQUIRED.items()
            if not any(_revision(folder / filename, marker) >= revision for folder in folders)]


def _revision(path: Path, marker: str) -> int:
    """The marker revision written in the patch's file; 0 when the file or the line is not there."""
    try:
        found = re.search(rf"^{re.escape(marker)} = (\d+)$", path.read_text(encoding="utf-8"), re.MULTILINE)
    except (OSError, UnicodeDecodeError):
        return 0
    return int(found.group(1)) if found else 0


def require() -> None:
    """Raise AgentFailed, saying which patch and what to do, when the installed driver lacks one."""
    gone = missing()
    if gone:
        raise AgentFailed(UNPATCHED.format(names=", ".join(gone)))
