"""Compare the known unpacked Windows payloads for the bridge migration.

Supply the previous application folder and the new Windows staging folder.
Stages with runtime_probe.py accept both the installed baseline and the
previously pruned Windows stages. The native grid stage also accepts the
first vision package as a baseline. Reject partial or mixed file sets.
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
    modules = Path("bridge/openskydive_bridge")
    doctor, probe = modules / "doctor.py", modules / "runtime_probe.py"
    parent_dir(before, modules)
    parent_dir(after, modules)
    split = os.path.lexists(after / probe)
    if split == os.path.lexists(after / doctor):
        raise ValueError("Expected exactly one of doctor.py or runtime_probe.py in staging")
    length(after, probe if split else doctor)

    # Both adapters replace a module in place. The DLL and pixel_types.py
    # are additions only when measuring against a pre-vision baseline.
    had_probe = split and os.path.lexists(before / probe)
    adapter = modules / "pixels.py"
    helpers = {modules / "appearance.py", modules / "color_block.py"}
    library = {modules / "pixel_types.py", modules / "vayun_vision.dll"}
    pixels = helpers | library | {adapter}
    previous = {rel for rel in pixels if os.path.lexists(before / rel)}
    staged = {rel for rel in pixels if os.path.lexists(after / rel)}
    had_vision = previous == library | {adapter}
    vision = staged == library | {adapter}
    if previous or staged:
        if previous != helpers | {adapter} and not (had_vision and had_probe):
            raise ValueError("Incomplete or mixed pixel files in the baseline")
        if not (staged == previous or (split and vision)):
            raise ValueError("Incomplete or mixed pixel files in staging")
        for root, files in ((before, previous), (after, staged)):
            if any(not length(root, rel) for rel in files):
                raise ValueError("Empty pixel package file")

    added = library.copy() if vision and not had_vision else set()
    retired = helpers.copy() if vision and not had_vision else set()
    # The 100-module package still has both Python control files. A new
    # Windows adapter replaces same_control.py and absorbs region_guard.py.
    control, region = modules / "same_control.py", modules / "region_guard.py"
    controls = {control, region}
    old_controls = {rel for rel in controls if os.path.lexists(before / rel)}
    new_controls = {rel for rel in controls if os.path.lexists(after / rel)}
    if old_controls or new_controls or had_vision:
        if old_controls != controls:
            raise ValueError("Incomplete control files in the baseline")
        if new_controls == {control} and vision:
            retired.add(region)
        elif new_controls != controls or had_vision:
            raise ValueError("Incomplete or stale control files in staging")
        for root, files in ((before, old_controls), (after, new_controls)):
            if any(not length(root, rel) for rel in files):
                raise ValueError("Empty control package file")

    foreign = ("x11.py", "gui_actor_mlx.py")
    presence = [os.path.lexists(before / modules / name) for name in foreign]
    if split and any(presence) and not all(presence):
        raise ValueError("Mixed platform files in the baseline")
    already_omitted = split and not any(presence)
    if had_probe and (not vision or not already_omitted or os.path.lexists(before / doctor)):
        raise ValueError("Expected a clean baseline with one diagnostic entry point")
    if split and not had_probe:
        added.add(probe)

    def measure(key, rel):
        old[key] += length(before, rel)
        new[key] += length(after, rel)
        counts["retained"] += 1

    def removed(key, rel, *, earlier=False):
        if os.path.lexists(after / rel):
            raise ValueError("Retired resource present in staging")
        if earlier and (before_pruned or already_omitted):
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
                size = length(source, rel)
                if size != length(after, target):
                    raise ValueError("Runtime size differs from package input")
                if target in added:
                    new[area] += size
                    counts["added"] += 1
                else:
                    measure(area, target)

    for rel in retired:
        removed("openskydive_bridge", rel)
    if split:
        removed("openskydive_bridge", doctor, earlier=had_probe)
        for name in ("textedit_save.py", "shell_ui.py", "screen_text.py"):
            removed("openskydive_bridge", modules / name, earlier=had_probe)
    for name in foreign:
        removed("openskydive_bridge", modules / name, earlier=already_omitted)
    for name in ("running_apps.py", "voice_models.py"):
        removed("openskydive_bridge", modules / name, earlier=True)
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
