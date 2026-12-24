"""Refuse a Windows executable containing the build account or checkout path."""

from pathlib import Path
import sys


def contains_path(data: bytes, path: Path) -> bool:
    """Rust panic locations and constants can use either slash style."""
    forms = {str(path).replace("\\", "/"), str(path).replace("/", "\\")}
    return any(value.encode(encoding).lower() in data for value in forms for encoding in ("utf-8", "utf-16-le"))


def check(executable: Path) -> None:
    data = executable.read_bytes().lower()
    for label, path in (("user profile", Path.home()), ("checkout", Path(__file__).resolve().parents[1])):
        if path != Path(path.anchor) and contains_path(data, path):
            raise SystemExit(f"Windows build contains the {label} path. Rebuild with scripts/build-windows-app.ps1.")
    print("No local profile or checkout path found in the Windows executable.")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
