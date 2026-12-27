"""Compare the known unpacked Windows payloads for the bridge migration.

Supply the previous application folder and the new Windows staging folder.
Stages with runtime_probe.py accept both the installed baseline and the
previously pruned Windows stages. The native grid stage also accepts the
first vision package as a baseline. Match the six driver files across
the wheel and standalone layouts, counting each once as retained.
Count the retired Python speech bindings only on a transition to the native DLL.
Reject partial or mixed file sets.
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
sys.path.insert(0, str(ROOT))
from scripts.prepare_windows_speech import RETAINED, RETIRED
from scripts.prune_runtime import WINDOWS_LINK_LIBRARIES, WINDOWS_TEST_EXTENSIONS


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


SDK_ASSETS = Path("Lib/site-packages/computer_use/_resources")
DRIVER = "windows-driver"
BINARIES = Path("os_adapter/windows/.build")
DRIVER_CACHES = {"%SystemDrive%", "NVIDIA Corporation"}
DRIVER_TREE = {
    Path(): {"backend.json", "manifest.json", "os_adapter"},
    Path("os_adapter"): {"windows"},
    Path("os_adapter/windows"): {".build"},
    BINARIES: {"computer-use-driver.exe", "computer-use-capture.exe", "computer-use-child-session.exe",
               "Interop.NativeUIA.dll"},
}


def driver_entries(directory, *, allow_caches=False):
    if not stat.S_ISDIR(directory.lstat().st_mode):
        raise ValueError("Unexpected Windows driver directory")
    names = set()
    for item in directory.iterdir():
        if allow_caches and item.name in DRIVER_CACHES:
            # These two OS-created directories are not package inputs.
            # Inspect the directory entry only. Never visit its contents.
            info = item.lstat()
            if info.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT or not stat.S_ISDIR(info.st_mode):
                raise ValueError("Invalid Windows driver cache directory")
            continue
        names.add(item.name)
    return names


def retired_wheel(root):
    """An in-place upgrade removes the six files but can leave empty ancestor directories."""
    directory = root
    for child in BINARIES.parts:
        names = driver_entries(directory)
        if not names:
            return True
        if names != {child}:
            return False
        directory = checked(directory / child)
    return not driver_entries(directory, allow_caches=True)


def driver_files(runtime, *, installed=False):
    """Inspect only the two known locations. Never follow a redirect or a manifest-supplied name."""
    locations = {}
    for area, path in (("runtime", Path(runtime.name) / SDK_ASSETS), (DRIVER, Path(DRIVER))):
        try:
            directory = parent_dir(runtime.parent, path)
        except FileNotFoundError:
            continue
        locations[area] = directory
    if len(locations) == 2:
        if not installed or not retired_wheel(locations["runtime"]):
            raise ValueError("Duplicate Windows driver locations")
        del locations["runtime"]
    if not locations:
        # A bridge-only comparison has neither an SDK nor a driver.
        if os.path.lexists(runtime / SDK_ASSETS.parent / "paths.py"):
            raise ValueError("Missing Windows driver")
        return None, {}
    area, root = locations.popitem()
    for relative, names in DRIVER_TREE.items():
        directory = parent_dir(root, relative)
        if driver_entries(directory, allow_caches=installed and relative == BINARIES) != names:
            raise ValueError("Incomplete or unexpected Windows driver files")
    files = [Path("backend.json"), Path("manifest.json"), *(BINARIES / name for name in DRIVER_TREE[BINARIES])]
    sizes = {file: length(root, file) for file in files}
    if not all(sizes.values()):
        raise ValueError("Empty Windows driver file")
    return area, sizes


SITE = Path("Lib/site-packages")
SHERPA = SITE / "sherpa_onnx"
SPEECH_DLL = Path("bridge/openskydive_bridge/vayun_speech.dll")
SPEECH_OVERLAP = SPEECH_DLL.with_name("voice_overlap.py")
SPEECH_ADAPTERS = {SPEECH_DLL.with_name(name) for name in ("speech_detect.py", "local_words.py", "voice_decide.py", "voice_numbers.py")}
SPEECH_KEPT = {
    *(SHERPA / name for name in RETAINED),
    SITE / "sherpa_onnx-2.0.4.dist-info/METADATA",
    SITE / "sherpa_onnx_core-2.0.4.dist-info/METADATA",
}
SPEECH_RETIRED = {SHERPA / name for name in RETIRED}


def speech_files(root, candidates):
    """Probe only known paths, including the installed baseline's compiled modules."""
    found = set()
    for path in candidates:
        try:
            size = length(root, path)
        except FileNotFoundError:
            continue
        if not size:
            raise ValueError("Empty speech package file")
        found.add(path)
    return found


def speech_transition(before, after, runtime):
    """Identify the DLL addition and the later removal of the Python overlap helper."""
    resources = SPEECH_KEPT | SPEECH_RETIRED
    legacy = SPEECH_ADAPTERS | {SPEECH_OVERLAP}
    current = SPEECH_ADAPTERS | {SPEECH_DLL}
    modules = legacy | current
    previous = speech_files(before, modules)
    staged = speech_files(after, modules)
    old = speech_files(before / "bridge/runtime", resources)
    new = speech_files(after / "bridge/runtime", resources)
    source = speech_files(runtime, resources)
    if not (previous or staged or old or new or source):
        return False, False
    # Early native releases still shipped voice_overlap.py. Only the installed
    # baseline may have both files. A staged native update must remove it.
    if previous not in (legacy, modules, current) or staged not in (legacy, current):
        raise ValueError("Incomplete speech adapters")
    had_native = SPEECH_DLL in previous
    native = SPEECH_DLL in staged
    if had_native and not native:
        raise ValueError("Incompatible speech downgrade")
    if old != (SPEECH_KEPT if had_native else resources):
        raise ValueError("Incomplete or mixed speech baseline")
    if new != (SPEECH_KEPT if native else resources) or source != new:
        raise ValueError("Incomplete or mixed speech package input or staging")
    return native and not had_native, SPEECH_OVERLAP in previous and SPEECH_OVERLAP not in staged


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

    prior_area, prior_sizes = driver_files(before / "bridge/runtime", installed=True)
    staged_area, staged_sizes = driver_files(after / "bridge/runtime")
    if (staged_area, staged_sizes) != driver_files(runtime):
        raise ValueError("Windows driver layout or size differs from package input")
    if prior_sizes.keys() != staged_sizes.keys() or (prior_area == DRIVER and staged_area != DRIVER):
        raise ValueError("Missing or incompatible Windows driver layout")
    if staged_area == DRIVER:
        # Wheel-to-wheel comparisons still use the ordinary runtime walk.
        # The standalone tree is outside that walk on the destination side.
        old[prior_area] += sum(prior_sizes.values())
        new[DRIVER] += sum(staged_sizes.values())
        counts["retained"] += len(staged_sizes)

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
    new_speech, retired_overlap = speech_transition(before, after, runtime)
    if new_speech:
        added.add(SPEECH_DLL)
    if retired_overlap:
        retired.add(SPEECH_OVERLAP)
    # The 100-module package still has both Python control files. A new
    # Windows adapter replaces same_control.py and absorbs region_guard.py.
    control, region = modules / "same_control.py", modules / "region_guard.py"
    controls = {control, region}
    old_controls = {rel for rel in controls if os.path.lexists(before / rel)}
    new_controls = {rel for rel in controls if os.path.lexists(after / rel)}
    same_grid = staged_area is not None and had_vision and old_controls == {control}
    if prior_area == DRIVER and not same_grid:
        raise ValueError("Incompatible standalone Windows driver baseline")
    if staged_area == DRIVER and (not vision or new_controls != {control}):
        raise ValueError("Expected a native grid package with the standalone Windows driver")
    if old_controls or new_controls or had_vision:
        if old_controls != controls and not same_grid:
            raise ValueError("Incomplete control files in the baseline")
        if new_controls == {control} and vision:
            if not same_grid:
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

    if new_speech:
        for rel in SPEECH_RETIRED:
            removed("runtime", Path("bridge/runtime") / rel)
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
