"""Compare the known unpacked Windows payloads for the bridge migration.

Supply the previous application folder and the new Windows staging folder.
Stages with runtime_probe.py accept both the installed baseline and the
previously pruned Windows stages. The native grid stage also accepts the
first vision package as a baseline. Match the six driver files across
the wheel and standalone layouts, counting each once as retained.
Count the retired Python speech bindings only on a transition to the native DLL.
Count the complete retired OpenCC wheel only on a transition to native conversion.
Count the optional Milvus stack only when all three packaged wheels retire.
Match the two speech libraries by content across runtime and standalone layouts.
Reject partial or mixed file sets.
A staging folder with no Python module is a native package. It must hold exactly the
ten shipped files. Its baseline can be another native package, the 17-file native
package that still had the C# driver, or a package with an interpreter. For the last
one, --runtime names the runtime folder that package was built from.
Only enumerate package inputs and staged source modules. Ignore personal additions
in the installed profile. Do not execute the application or a helper.
"""

import argparse
from collections import Counter
from functools import lru_cache
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import stat
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from scripts.prepare_windows_speech import OPENCC, RETAINED, RETIRED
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
# The pruned Windows CPython 3.12 wheels, including their bytecode, native
# libraries and metadata. Pin names and zero-length markers, not file sizes:
# regenerated bytecode may differ. Never take a path from an installed RECORD.
MILVUS_ROOTS = {
    "grpc", "grpcio-1.86.1.dist-info", "pandas", "pandas.libs", "pandas-3.1.2.dist-info",
    "pymilvus", "pymilvus-2.6.9.dist-info",
}
MILVUS_LAYOUT = (992, "4b704f790e4d19fc0b9ad0f987cba1c0151bae566f3cbcf0f8335619b64b7266")
SHERPA = SITE / "sherpa_onnx"
SPEECH = "windows-speech"
SPEECH_DLL = Path("bridge/openskydive_bridge/vayun_speech.dll")
SPEECH_OVERLAP = SPEECH_DLL.with_name("voice_overlap.py")
SPEECH_ADAPTERS = {SPEECH_DLL.with_name(name) for name in ("speech_detect.py", "local_words.py", "voice_decide.py", "voice_numbers.py")}
SPEECH_METADATA = {
    SITE / "sherpa_onnx-2.0.4.dist-info/METADATA",
    SITE / "sherpa_onnx_core-2.0.4.dist-info/METADATA",
}
SPEECH_KEPT = SPEECH_METADATA | {SHERPA / name for name in RETAINED}
SPEECH_RETIRED = {SHERPA / name for name in RETIRED}


def milvus_files(runtime):
    """Accept an absent stack or the complete known Windows layout."""
    try:
        site = parent_dir(runtime, SITE)
    except FileNotFoundError:
        return {}
    roots = set()
    for entry in site.iterdir():
        name = entry.name.lower()
        if (name in MILVUS_ROOTS or name in {"grpc.py", "pandas.py", "pymilvus.py"}
                or (name.startswith(("grpcio-", "pandas-", "pymilvus-")) and name.endswith(".dist-info"))):
            roots.add(checked(entry).name)
    if not roots:
        return {}
    if roots != MILVUS_ROOTS:
        raise ValueError("Incomplete or unexpected Milvus package roots")
    files = {}
    pending = [site / name for name in roots]
    while pending:
        folder = pending.pop()
        if not stat.S_ISDIR(folder.lstat().st_mode):
            raise ValueError("Invalid Milvus package directory")
        for entry in folder.iterdir():
            info = entry.lstat()
            if info.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT or stat.S_ISLNK(info.st_mode):
                raise ValueError("Redirected Milvus package entry")
            if stat.S_ISDIR(info.st_mode):
                pending.append(entry)
            elif stat.S_ISREG(info.st_mode):
                files[entry.relative_to(site).as_posix()] = info.st_size
            else:
                raise ValueError("Invalid Milvus package entry")
    layout = "\n".join(sorted(name + str(int(size > 0)) for name, size in files.items()))
    if (len(files), sha256(layout.encode("utf-8")).hexdigest()) != MILVUS_LAYOUT:
        raise ValueError("Incomplete or unexpected Milvus package files")
    return files


def opencc_files(runtime):
    """Probe the exact previous wheel, leaving any unrelated files alone."""
    try:
        site = parent_dir(runtime, SITE)
    except FileNotFoundError:
        return {}
    if not any(os.path.lexists(site / name) for name in ("opencc", "opencc.libs", "opencc-1.4.2.dist-info")):
        return {}
    found = {}
    for name, fingerprint in OPENCC.items():
        path = SITE / name
        try:
            size = length(runtime, path)
        except FileNotFoundError:
            continue
        # py.typed, REQUESTED and the clib initializer are empty markers.
        if (size == 0) != (fingerprint == sha256(b"").hexdigest()):
            raise ValueError("Invalid OpenCC package file")
        found[path] = size
    if found and len(found) != len(OPENCC):
        raise ValueError("Incomplete OpenCC package")
    return found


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


def speech_entries(directory):
    if not stat.S_ISDIR(checked(directory).lstat().st_mode):
        raise ValueError("Invalid speech directory")
    return {item.name for item in directory.iterdir()}


def speech_payload(runtime):
    """Normalize the standalone pair to its former names for the layout checks."""
    folder = runtime.parent / SPEECH
    if os.path.lexists(folder):
        # A previous install or build can leave empty Python directories.
        # Refuse any remaining files, including unexpected extension modules.
        package = runtime / SHERPA
        if os.path.lexists(package):
            names = speech_entries(parent_dir(runtime, SHERPA))
            if names - {"lib", "__pycache__"} or any(speech_entries(package / name) for name in names):
                raise ValueError("Duplicate or mixed speech locations")
        if (speech_entries(folder) != {"lib"}
                or speech_entries(folder / "lib") != {Path(name).name for name in RETAINED}):
            raise ValueError("Incomplete or unexpected standalone speech files")
        libraries = speech_files(folder, (Path(name) for name in RETAINED))
        if len(libraries) != len(RETAINED):
            raise ValueError("Incomplete standalone speech libraries")
        metadata = speech_files(runtime, SPEECH_METADATA)
        return metadata | {SHERPA / name for name in libraries}, SPEECH
    return speech_files(runtime, SPEECH_KEPT | SPEECH_RETIRED), "runtime"


def speech_fingerprints(runtime, area):
    folder = runtime.parent / SPEECH if area == SPEECH else runtime / SHERPA
    result = {}
    for name in RETAINED:
        size = length(folder, Path(name))
        if not 0 < size <= 32 * 1024 * 1024:
            raise ValueError("Invalid speech library size")
        with (folder / name).open("rb") as stream:
            result[name] = size, file_digest(stream, "sha256").digest()
    return result


def speech_transition(before, after, runtime):
    """Account separately for the adapter, overlap helper and detached libraries."""
    resources = SPEECH_KEPT | SPEECH_RETIRED
    legacy = SPEECH_ADAPTERS | {SPEECH_OVERLAP}
    current = SPEECH_ADAPTERS | {SPEECH_DLL}
    modules = legacy | current
    previous = speech_files(before, modules)
    staged = speech_files(after, modules)
    old, old_area = speech_payload(before / "bridge/runtime")
    new, area = speech_payload(after / "bridge/runtime")
    source, source_area = speech_payload(runtime)
    if not (previous or staged or old or new or source):
        return False, False, None
    # Early native releases still shipped voice_overlap.py. Only the installed
    # baseline may have both files. A staged native update must remove it.
    if previous not in (legacy, modules, current) or staged not in (legacy, current):
        raise ValueError("Incomplete speech adapters")
    had_native = SPEECH_DLL in previous
    native = SPEECH_DLL in staged
    if (had_native and not native) or (old_area == SPEECH and area != SPEECH):
        raise ValueError("Incompatible speech downgrade")
    if old != (SPEECH_KEPT if had_native else resources) or (old_area == SPEECH and previous != current):
        raise ValueError("Incomplete or mixed speech baseline")
    if new != (SPEECH_KEPT if native else resources) or (source, source_area) != (new, area):
        raise ValueError("Incomplete or mixed speech package input or staging")
    moved = None
    if area == SPEECH:
        pair = speech_fingerprints(after / "bridge/runtime", area)
        if pair != speech_fingerprints(runtime, source_area):
            raise ValueError("Standalone speech content differs from package input")
        if pair != speech_fingerprints(before / "bridge/runtime", old_area):
            raise ValueError("Retained speech content differs from baseline")
        moved = old_area, sum(size for size, _ in pair.values())
    return native and not had_native, SPEECH_OVERLAP in previous and SPEECH_OVERLAP not in staged, moved


ROOT_FILES = ("vayun.exe", "vayun-mcp.exe", "THIRD_PARTY_LICENSES.txt", "LICENSE", "NOTICE")
MODULES = Path("bridge/openskydive_bridge")
NATIVE = {MODULES / name for name in ("providers.json", "vayun_speech.dll", "vayun_vision.dll")} | {
    Path("bridge") / SPEECH / name for name in RETAINED}
STREAM = Path("bridge/screen-stream-win/vayun-screen-stream.exe")
# Every Python module a Windows package has had, by name.
PYTHON_MODULES = {
    Path(name).name for name in
    json.loads((ROOT / "qa/windows-python-modules.json").read_text("utf-8"))["bundle"]["resources"].values() if name
} | {f"{name}.py" for name in (
    "appearance", "color_block", "doctor", "gui_actor_mlx", "region_guard", "running_apps", "screen_text", "shell_ui",
    "textedit_save", "voice_ledger", "voice_models", "voice_overlap", "x11", "app_link", "remote_control",
    "remote_state", "mcp_forms", "mcp_plan", "mcp_server", "decision_model")}


def has_modules(root):
    return any(entry.name.endswith(".py") for entry in parent_dir(root, MODULES).iterdir())


def native_files(root):
    """List the bridge folder of a native package, which has no personal additions to ignore."""
    files = {}
    pending = [checked(root / "bridge")]
    while pending:
        for entry in pending.pop().iterdir():
            if stat.S_ISDIR(checked(entry).lstat().st_mode):
                pending.append(entry)
            else:
                rel = entry.relative_to(root)
                files[rel] = length(root, rel)
                if not files[rel]:
                    raise ValueError("Empty native package file")
    return files


def interpreter_files(before, runtime):
    """The shipped files of a package with an interpreter, as (area, size) by their place in that package."""
    files = {}
    for entry in parent_dir(before, MODULES).iterdir():
        rel = MODULES / entry.name
        if entry.name in PYTHON_MODULES or rel in NATIVE:
            files[rel] = "openskydive_bridge", length(before, rel)
    if os.path.lexists(before / STREAM):
        files[STREAM] = "screen-stream-win", length(before, STREAM)
    installed = before / "bridge/runtime"
    area, sizes = driver_files(installed, installed=True)
    folder = Path("bridge") / (DRIVER if area == DRIVER else Path("runtime") / SDK_ASSETS)
    files.update({folder / rel: (area, size) for rel, size in sizes.items()})
    if os.path.lexists(before / "bridge" / SPEECH):
        speech_payload(installed)  # refuses an incomplete or mixed pair
        for name in RETAINED:
            rel = Path("bridge") / SPEECH / name
            files[rel] = SPEECH, length(before, rel)
    # The build input names the runtime files, so packages a person added are never counted.
    if (milvus_files(installed) and not milvus_files(runtime)) or (opencc_files(installed) and not opencc_files(runtime)):
        raise ValueError("The runtime folder is not the input of the previous package")

    def fail(error):
        raise error

    for directory, children, names in os.walk(checked(runtime), onerror=fail, followlinks=False):
        parent = Path(directory)
        for name in children:
            checked(parent / name)
        for name in names:
            rel = (parent / name).relative_to(runtime)
            length(runtime, rel)
            try:
                size = length(before, Path("bridge/runtime") / rel)
            except FileNotFoundError:
                raise ValueError("The runtime folder is not the input of the previous package") from None
            files.setdefault(Path("bridge/runtime") / rel, ("runtime", size))
    return files


def compare_native(before, after, runtime):
    """Measure a native package. Everything else the previous package shipped counts as removed."""
    new_files = native_files(after)
    if new_files.keys() != NATIVE:
        raise ValueError("Incomplete or unexpected native package files")
    if has_modules(before):
        if not runtime.is_absolute() or not runtime.is_dir():
            raise ValueError("Supply the runtime folder the previous package was built from")
        old_files = interpreter_files(before, runtime)
    else:
        sizes = native_files(before)
        driver = {Path("bridge") / DRIVER / rel / name for rel, names in DRIVER_TREE.items() for name in names
                  if Path("bridge") / DRIVER / rel / name in sizes}
        if sizes.keys() - driver not in (NATIVE, NATIVE | {STREAM}) or len(driver) != (6 if STREAM in sizes else 0):
            raise ValueError("Incomplete or unexpected files in the native baseline")
        old_files = {rel: (rel.parts[1], size) for rel, size in sizes.items()}
    for name in RETAINED:
        # The two speech libraries are pinned, wherever the previous package kept them.
        for place in (Path("bridge") / SPEECH / name, Path("bridge/runtime") / SHERPA / name):
            if place in old_files:
                pair = [(root / rel).read_bytes() for root, rel in ((before, place), (after, Path("bridge") / SPEECH / name))]
                if pair[0] != pair[1]:
                    raise ValueError("Retained speech content differs from baseline")
    old, new, counts = Counter(), Counter(), Counter()
    for name in ROOT_FILES:
        old[name] += length(before, Path(name))
        new[name] += length(after, Path(name))
        counts["retained"] += 1
    moved = {Path("bridge/runtime") / SHERPA / name: Path("bridge") / SPEECH / name for name in RETAINED}
    kept = {moved.get(rel, rel) for rel in old_files} & NATIVE
    for area, size in old_files.values():
        old[area] += size
    for rel, size in new_files.items():
        new[rel.parts[1]] += size
    counts["retained"] += len(kept)
    counts["removed"] += len(old_files) - len(kept)
    counts["added"] += len(NATIVE) - len(kept)
    return dict(before_bytes=old, after_bytes=new, counts=counts, before_sum=sum(old.values()),
                after_sum=sum(new.values()), change_bytes=sum(new.values()) - sum(old.values()))


def compare(before, after, runtime, *, before_pruned=False):
    if os.name != "nt" or not all(p.is_absolute() and p.is_dir() for p in (before, after)):
        raise ValueError("Supply absolute Windows application and staging folders")
    parent_dir.cache_clear()
    if not has_modules(after):
        return compare_native(before, after, runtime)
    if not runtime.is_absolute() or not runtime.is_dir():
        raise ValueError("Supply absolute Windows application and staging folders")
    old, new, counts = Counter(), Counter(), Counter()
    modules = MODULES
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
    new_speech, retired_overlap, moved = speech_transition(before, after, runtime)
    previous_stack = milvus_files(before / "bridge/runtime")
    staged_stack = milvus_files(after / "bridge/runtime")
    if staged_stack != milvus_files(runtime) or (staged_stack and not previous_stack):
        raise ValueError("Incompatible Milvus package input or staging")
    if previous_stack and not staged_stack:
        # Retained files are already measured by the package input walk below.
        old["runtime"] += sum(previous_stack.values())
        counts["removed"] += len(previous_stack)
    previous_wheel = opencc_files(before / "bridge/runtime")
    staged_wheel = opencc_files(after / "bridge/runtime")
    if staged_wheel != opencc_files(runtime) or (staged_wheel and not previous_wheel):
        raise ValueError("Incompatible OpenCC package input or staging")
    if previous_wheel and not staged_wheel:
        if not os.path.lexists(after / SPEECH_DLL):
            raise ValueError("OpenCC removal requires native speech")
        old["runtime"] += sum(previous_wheel.values())
        counts["removed"] += len(previous_wheel)
    if moved:
        # Only the metadata remains in the ordinary runtime walk.
        speech_area, size = moved
        old[speech_area] += size
        new[SPEECH] += size
        counts["retained"] += len(RETAINED)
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

    for filename in ROOT_FILES:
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
    parser.add_argument("--runtime", type=Path, default=ROOT / "build/runtime",
                        help="The runtime build input. Not used when both packages are native.")
    args = parser.parse_args()
    print(json.dumps(compare(args.before, args.after, args.runtime, before_pruned=args.before_pruned), indent=2))
