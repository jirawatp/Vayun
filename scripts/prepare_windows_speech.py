"""Keep only Sherpa's pinned C API and ONNX Runtime in Windows builds.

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


def inspect_tree(root, base, allow_old):
    directory(root, base)
    found = set()
    for rel in ("", "lib", "__pycache__"):
        folder = base / rel
        if not folder.exists():
            continue
        for path in folder.iterdir():
            info = plain(path)
            name = path.relative_to(base).as_posix()
            if name in ("lib", "__pycache__") and stat.S_ISDIR(info.st_mode):
                continue
            if not stat.S_ISREG(info.st_mode) or name not in (*RETAINED, *RETIRED):
                raise ValueError("Unexpected speech package entry")
            found.add(name)
    old = found.intersection(RETIRED)
    if old and not allow_old:
        raise ValueError("Retired Sherpa bindings found")
    if not set(RETAINED) <= found or any(digest(base / name) != HASHES[name] for name in RETAINED):
        raise ValueError("Sherpa 2.0.4 Windows x64 libraries missing or changed")
    return [(base / name, digest(base / name)) for name in sorted(old)]


def prepare(root, *, check):
    source = root / "build/runtime" / PACKAGE
    stage = root / "src-tauri/target/release/bridge/runtime" / PACKAGE
    directory(root, stage)
    old = inspect_tree(root, source, not check)
    if check or stage.exists():
        old += inspect_tree(root, stage, not check)
    if check:
        return
    # Reject a conflicting or redirected backup before retiring either copy.
    moves = []
    for path, fingerprint in old:
        backup = directory(root, root / "build/speech/retired" / fingerprint, create=True) / path.name
        if os.path.lexists(backup) and digest(backup) != fingerprint:
            raise ValueError("Unexpected speech backup")
        moves.append((path, backup, fingerprint))
    for path, backup, fingerprint in moves:
        if digest(path) != fingerprint:
            raise ValueError("Speech build input changed")
        if os.path.lexists(backup):
            if digest(backup) != fingerprint:
                raise ValueError("Speech backup changed")
            path.unlink()  # identical copy retained in the build archive
        else:
            path.rename(backup)
    print(f"Archived {len(moves)} retired speech files outside package roots")


if __name__ == "__main__":
    if sys.platform != "win32" or sys.argv[1:] not in (["prepare"], ["check"]):
        sys.exit("Expected Windows speech prepare or check")
    prepare(ROOT, check=sys.argv[1] == "check")
    print("Verified Windows speech libraries")
