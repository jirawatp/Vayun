"""Stage Sherpa's pinned C API and ONNX Runtime outside the Python tree.

The wheel still supplies licenses and native libraries. Never modify the
checkout environment or an installed app. Old build inputs are preserved
outside both generated trees. No model or audio is opened.
"""

from hashlib import sha256
import os
from pathlib import Path
import stat
import sys

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = Path("Lib/site-packages/sherpa_onnx")
NATIVE = Path("windows-speech")
RETAINED = ("lib/onnxruntime.dll", "lib/sherpa-onnx-c-api.dll")
HASHES = {
    RETAINED[0]: "7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25",
    RETAINED[1]: "ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a",
}
_MODULES = ("__init__", "__main__", "_info", "cli", "display", "keyword_spotter",
            "offline_recognizer", "online_recognizer", "utils")
RETIRED = (*(name + ".py" for name in _MODULES),
           *("__pycache__/" + name + ".cpython-312.pyc" for name in _MODULES),
           "lib/_sherpa_onnx.cp312-win_amd64.pyd", "lib/sherpa-onnx-cxx-api.dll")


def plain(path):
    info = path.lstat()
    if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError("Redirected Windows speech resource")
    return info


def directory(root, path, *, create=False):
    if not root.is_absolute() or not stat.S_ISDIR(plain(root).st_mode):
        raise ValueError("Invalid speech staging root")
    current = root
    for part in path.relative_to(root).parts:
        if part in ("", ".", ".."):
            raise ValueError("Bad speech staging path")
        current /= part
        if create and not os.path.lexists(current):
            current.mkdir()
        if os.path.lexists(current) and not stat.S_ISDIR(plain(current).st_mode):
            raise ValueError("Invalid speech resource directory")
    return current


def digest(path):
    info = plain(path)
    if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= 32 * 1024 * 1024:
        raise ValueError("Invalid speech resource")
    h = sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(65536), b""):
            h.update(block)
    return h.hexdigest()


def inspect_tree(root, base, *, legacy):
    directory(root, base)
    folders = ("lib", "__pycache__") if legacy else ("lib",)
    found = {}
    for rel in ("", *folders):
        folder = base / rel
        if not folder.exists():
            continue
        for path in folder.iterdir():
            info = plain(path)
            name = path.relative_to(base).as_posix()
            if name in folders and stat.S_ISDIR(info.st_mode):
                continue
            if name not in RETAINED and not (legacy and name in RETIRED):
                raise ValueError("Unexpected speech package entry")
            found[name] = digest(path)
            if name in RETAINED and (info.st_nlink != 1 or found[name] != HASHES[name]):
                raise ValueError("Linked or changed Sherpa 2.0.4 Windows x64 library")
    return found


def prepare(root, *, check):
    # Validate both trees and all archive destinations before changing either.
    # A first build has no Tauri output. A repeated build may have a fresh
    # wheel alongside detached libraries, or have stopped between the two moves.
    moves, cleanup = [], []
    build = root / "build"
    for home in (build, root / "src-tauri/target/release/bridge"):
        old = home / "runtime" / PACKAGE
        native = home / NATIVE
        prior = inspect_tree(root, old, legacy=True)
        current = inspect_tree(root, native, legacy=False)
        if check and old.exists():
            raise ValueError("Legacy Sherpa namespace in Windows runtime")
        if check or home == build or prior or native.exists():
            if not set(RETAINED) <= prior.keys() | current.keys():
                raise ValueError("Sherpa 2.0.4 Windows x64 libraries missing")
        for name, fingerprint in prior.items():
            path = old / name
            target = native / name if name in RETAINED else build / "speech/retired" / fingerprint / path.name
            directory(root, target.parent)
            if os.path.lexists(target) and digest(target) != fingerprint:
                raise ValueError("Conflicting Windows speech resource")
            moves.append((path, target, fingerprint))
        if old.exists():
            cleanup.extend((old / "__pycache__", old / "lib", old))
    if check:
        return
    for path, target, fingerprint in moves:
        directory(root, path.parent)
        if digest(path) != fingerprint:
            raise ValueError("Speech build input changed")
        directory(root, target.parent, create=True)
        if os.path.lexists(target):
            if digest(target) != fingerprint:
                raise ValueError("Speech destination changed")
            path.unlink()  # identical verified copy retained
        else:
            path.rename(target)
    for folder in cleanup:
        if os.path.lexists(directory(root, folder)):
            folder.rmdir()  # only the known, now empty package directories
    print(f"Detached or archived {len(moves)} Windows speech files")


if __name__ == "__main__":
    if sys.platform != "win32" or sys.argv[1:] not in (["prepare"], ["check"]):
        sys.exit("Expected Windows speech prepare or check")
    prepare(ROOT, check=sys.argv[1] == "check")
    print("Verified Windows speech libraries")
