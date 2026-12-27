"""Compare the known unpacked Windows payloads for the bridge migration.

Supply the previous application folder and the new Windows staging folder.
Only enumerate package inputs and staged source modules. Ignore personal additions
in the installed profile. Do not execute the application or a helper.
"""

import argparse
from collections import Counter
from functools import lru_cache
import json
import os
from pathlib import Path
import stat
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from prune_runtime import WINDOWS_LINK_LIBRARIES, WINDOWS_TEST_EXTENSIONS


def checked(path):
    if path.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError("Redirected package path")
    return path


@lru_cache(maxsize=512)
def parent_dir(root, parent):
    path = checked(root)
    for part in parent.parts:
        path = checked(path / part)
    return path


def length(root, relative):
    info = (parent_dir(root, relative.parent) / relative.name).lstat()
    if info.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT or not stat.S_ISREG(info.st_mode):
        raise ValueError("Missing or redirected package file")
    return info.st_size


def compare(before, after, runtime, *, before_pruned=False):
    if os.name != "nt" or not all(p.is_absolute() and p.is_dir() for p in (before, after, runtime)):
        raise ValueError("Supply absolute Windows application and staging folders")
    parent_dir.cache_clear()
    old, new, counts = Counter(), Counter(), Counter()

    def measure(key, rel):
        old[key] += length(before, rel)
        new[key] += length(after, rel)
        counts["retained"] += 1

    def removed(key, rel, *, earlier=False):
        if os.path.lexists(after / rel):
            raise ValueError("Retired resource present in staging")
        if earlier and before_pruned:
            if os.path.lexists(before / rel):
                raise ValueError("Expected a baseline with the earlier runtime pruning already applied")
            return
        old[key] += length(before, rel)
        counts["removed"] += 1

    for filename in ("vayun.exe", "vayun-mcp.exe", "THIRD_PARTY_LICENSES.txt", "LICENSE", "NOTICE"):
        measure(filename, Path(filename))
    bridge = checked(after / "bridge")

    def fail(error):
        raise error

    # Tauri takes runtime files from its build input. Debugging a staged
    # driver can create extra caches under target that never enter NSIS.
    for area in ("runtime", "openskydive_bridge", "screen-stream-win"):
        source = checked(runtime if area == "runtime" else bridge / area)
        for directory, children, files in os.walk(source, onerror=fail, followlinks=False):
            parent = Path(directory)
            for name in children:
                checked(parent / name)
            for name in files:
                rel = (parent / name).relative_to(source)
                target = Path("bridge") / area / rel
                if length(source, rel) != length(after, target):
                    raise ValueError("Runtime size differs from package input")
                measure(area, target)

    for name in ("x11.py", "gui_actor_mlx.py"):
        removed("openskydive_bridge", Path("bridge/openskydive_bridge") / name)
    for name in ("running_apps.py", "voice_models.py"):
        removed("openskydive_bridge", Path("bridge/openskydive_bridge") / name, earlier=True)
    for name in sorted(WINDOWS_TEST_EXTENSIONS):
        removed("runtime", Path("bridge/runtime/DLLs") / name, earlier=True)
    for parts in sorted(WINDOWS_LINK_LIBRARIES):
        removed("runtime", Path("bridge/runtime/Lib/site-packages").joinpath(*parts), earlier=True)
    return dict(before_bytes=old, after_bytes=new, counts=counts, before_sum=sum(old.values()),
                after_sum=sum(new.values()), change_bytes=sum(new.values()) - sum(old.values()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--before-pruned", action="store_true",
                        help="The baseline already omits the two setup modules and 13 runtime build/test files.")
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--runtime", type=Path, default=ROOT / "build/runtime")
    args = parser.parse_args()
    print(json.dumps(compare(args.before, args.after, args.runtime, before_pruned=args.before_pruned), indent=2))
