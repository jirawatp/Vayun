"""Windows build only. Keep the pinned C# helper outside the CPython tree.

The input wheel is private to the Windows package. Never rewrite a development
environment, an installed app, the SDK checkout or another platform's wheel.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import py_compile
import stat
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"
STAGED = ROOT / "src-tauri/target/release/bridge"
SDK = Path("runtime/Lib/site-packages/computer_use")
DRIVER = Path("os_adapter/windows/.build")
NAMES = ("computer-use-driver.exe", "computer-use-child-session.exe", "computer-use-capture.exe",
         "Interop.NativeUIA.dll")
FILES = tuple(DRIVER / name for name in NAMES) + (Path("backend.json"), Path("manifest.json"))
DIRS = (DRIVER, DRIVER.parent, DRIVER.parent.parent)
# Normalized LF, pinned a42ba925, before changing this single private wheel.
ORIGINAL = "a4a422f45283b908f0a739d679a4e6e820fb19948ed2c0d9a54ceb884f281ace"


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def regular(path, directory=False):
    mode = path.lstat()
    require(not getattr(mode, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            and (stat.S_ISDIR if directory else stat.S_ISREG)(mode.st_mode), "Unexpected driver entry")


def safe_directory(root, path):
    require(root.is_absolute() and path.is_relative_to(root) and ".." not in path.parts,
            "Outside the build tree")
    regular(root, True)
    for part in path.relative_to(root).parts:
        root = root / part
        regular(root, True)


def digest(path):
    regular(path)
    require(0 < path.stat().st_size <= 32 * 1024 * 1024, "Invalid Windows driver file size")
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(folder):
    """Read only the six fixed names. No path is taken from a manifest."""
    for directory in (Path("."), *reversed(DIRS)):
        regular(folder / directory, True)
        expected = {p.name for p in (*FILES, *DIRS) if p.parent == directory}
        require({p.name for p in (folder / directory).iterdir()} == expected, "Unexpected driver layout")
    hashes = {p.as_posix(): digest(folder / p) for p in FILES}
    for name in ("backend.json", "manifest.json"):
        require((folder / name).stat().st_size <= 65536, "Oversize driver metadata")
    backend = json.loads((folder / "backend.json").read_bytes())
    require((backend.get("format"), backend.get("protocol"), backend.get("target")) ==
            (1, 6, "windows-x86_64"), "Unexpected driver protocol")
    require(json.loads((folder / "manifest.json").read_bytes()) ==
            {p: h for p, h in hashes.items() if p != "manifest.json"}, "Unexpected driver manifest")
    require({k: v["sha256"] for k, v in backend["files"].items()} ==
            {p: h for p, h in hashes.items() if p not in ("backend.json", "manifest.json")},
            "Windows driver does not match its metadata")
    return hashes


# Only the packaged SDK needs a new resolver. Keep the upstream file checks
# and reader support. Eliminate the writable cache and checkout fallback.
RESOLVER = '''
# Vayun Windows bundle. The driver belongs to the app, alongside runtime.
@lru_cache(maxsize=1)
def repository_root():
    base = Path(__file__).resolve().parents[4]
    assets = base / "windows-driver"
    if (assets.resolve() != assets or (assets / "backend-status.json").exists()
            or _windows_bundled_driver(assets) is None):
        raise RuntimeError("Unavailable Vayun Windows driver")
    manifest = json.loads((assets / "manifest.json").read_bytes())
    files = _windows_file_manifest(assets)
    expected = {name: info["sha256"] for name, info in files.items()}
    expected["backend.json"] = hashlib.sha256((assets / "backend.json").read_bytes()).hexdigest()
    if manifest != expected:
        raise RuntimeError("Unexpected Vayun driver manifest")
    return assets


def installed_backend_unavailable_reason():
    try:
        repository_root()
    except (OSError, RuntimeError, ValueError, KeyError, TypeError, AttributeError):
        return "backend_missing"
    return installed_read_engine_unavailable_reason()


def native_driver(platform=None, root=None):
    assets = repository_root()
    if platform not in (None, "win32") or (root is not None and Path(root) != assets):
        raise RuntimeError("Invalid Vayun Windows driver location")
    return dict(command=str(assets / _WINDOWS_BUILD / _WINDOWS_DRIVER), args=[])
'''


def deployed(source):
    """Keep upstream copyright and Windows verification routines intact."""
    text = source.replace("\r\n", "\n")
    require(hashlib.sha256(text.encode()).hexdigest() == ORIGINAL, "Review updated computer-use paths.py")
    return (text[:text.index("def installed_backend_unavailable_reason(")]
            + text[text.index("def _windows_executables_fit("):text.index("@lru_cache(maxsize=1)")]
            + text[text.index("def macos_parent_driver_enabled("):text.index("def native_driver(")]
            + RESOLVER)


def discard_generated(folder):
    # Only this complete, verified set at a fixed build path. No recursive delete.
    verify(folder)
    for name in FILES:
        (folder / name).unlink()
    for name in DIRS:
        (folder / name).rmdir()
    folder.rmdir()


def prepare():
    sdk, target = BUILD / SDK, BUILD / "windows-driver"
    safe_directory(ROOT, sdk)
    legacy = sdk / "_resources"
    module = sdk / "paths.py"
    regular(module)
    if os.path.lexists(legacy):
        source = deployed(module.read_text(encoding="utf-8"))
        hashes = verify(legacy)
        # Only a previously generated, intact sibling can be replaced.
        if os.path.lexists(target):
            discard_generated(target)
        legacy.rename(target)
        require(verify(target) == hashes, "Moved helper differs from the wheel")
        # uv may hard-link an installed wheel to the cache. Replace only
        # this directory entry, without writing through to another copy.
        with tempfile.NamedTemporaryFile(dir=sdk, delete=False) as fh:
            fh.write(source.encode("utf-8"))
        try:
            os.replace(fh.name, module)
        finally:
            Path(fh.name).unlink(missing_ok=True)
    else:
        verify(target)
        require(module.read_text(encoding="utf-8").endswith(RESOLVER), "Incomplete SDK conversion")
    # An incremental build may have an unchecked-hash cache from the old
    # location. Refresh just this file before imports and before compileall.
    cache = sdk / "__pycache__"
    if os.path.lexists(cache):
        regular(cache, True)
    py_compile.compile(str(module), dfile=module.relative_to(BUILD / "runtime").as_posix(),
                       invalidation_mode=py_compile.PycInvalidationMode.UNCHECKED_HASH, doraise=True)


def destination(relative):
    """Check existing ancestors before Tauri writes its incremental output."""
    path = ROOT
    for name in (STAGED / relative).relative_to(ROOT).parts:
        path /= name
        if not os.path.lexists(path):
            return
        regular(path, path != STAGED / relative)
    require(path.stat().st_nlink == 1, "Linked staging file")


def preserve_caches(root):
    # Some Windows systems create caches under a process working directory.
    # Keep those outside the release tree, never inspect or delete their data.
    for name in ("%SystemDrive%", "NVIDIA Corporation"):
        path = root / DRIVER / name
        if os.path.lexists(path):
            safe_directory(ROOT, path)
            backup = Path(tempfile.mkdtemp(prefix="driver-cache-", dir=BUILD))
            safe_directory(ROOT, backup)
            require(path.resolve().is_relative_to(STAGED.resolve())
                    and backup.resolve().parent == BUILD.resolve(), "Unexpected cache location")
            path.rename(backup / name)


def prior_stage():
    safe_directory(ROOT, BUILD / SDK)
    require(not os.path.lexists(BUILD / SDK / "_resources"), "Rebuild the Windows runtime first")
    verify(BUILD / "windows-driver")
    # Tauri merges incrementally. A pre-split build can have one obsolete
    # SDK directory. Validate each ancestor before reading or removing it.
    for name in FILES:
        destination(Path("windows-driver") / name)
    for name in ("paths.py", "__pycache__/paths.cpython-312.pyc"):
        destination(SDK / name)
    preserve_caches(STAGED / "windows-driver")
    legacy = STAGED / SDK / "_resources"
    if os.path.lexists(legacy):
        safe_directory(ROOT, legacy)
        preserve_caches(legacy)
        discard_generated(legacy)


def check():
    safe_directory(ROOT, BUILD / SDK)
    safe_directory(ROOT, STAGED / SDK)
    for home in (BUILD, STAGED):
        safe_directory(ROOT, home / SDK / "__pycache__")
        require(not os.path.lexists(home / SDK / "_resources"), "Stale Python driver directory")
    require(verify(BUILD / "windows-driver") == verify(STAGED / "windows-driver"),
            "Different driver in staged application")
    for name in ("paths.py", "__pycache__/paths.cpython-312.pyc"):
        require(digest(BUILD / SDK / name) == digest(STAGED / SDK / name), "Stale packaged driver resolver")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("prepare", "prior-stage", "check"))
    parser.add_argument("--speech", action="store_true", help="Check the speech payload in this same staging process")
    args = parser.parse_args()
    if args.speech and args.operation == "prepare":
        parser.error("Retire the old speech bindings only when staging the app")
    require(sys.platform == "win32" and sys.version_info[:2] == (3, 12)
            and Path(sys.prefix).resolve() == BUILD / "runtime"
            and sys.flags.isolated and sys.dont_write_bytecode, "Use the private Windows build interpreter -I -B")
    {"prepare": prepare, "prior-stage": prior_stage, "check": check}[args.operation]()
    print("Verified Windows driver package", args.operation)
    if args.speech:
        # -I does not add the checkout. Import only the adjacent build helper.
        sys.path.insert(0, str(ROOT / "scripts"))
        from prepare_windows_speech import prepare as prepare_speech

        prepare_speech(ROOT, check=args.operation == "check")
        print("Verified Windows speech libraries")


if __name__ == "__main__":
    main()
