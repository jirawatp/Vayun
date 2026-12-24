"""The Linux agent's AT-SPI driver runs on the system python3 (it needs the system's python3-gi). computer-use stages
the driver for one Python version, the one on the build machine. This script widens it to every version in VERSIONS,
so one .deb installs on Debian and Ubuntu releases with python3 3.11 to 3.14.

Only Pillow's compiled modules differ between versions, and their file names carry the version
(_imaging.cpython-313-aarch64-linux-gnu.so), so the versions share one folder: everything else must be identical.

  stage <runtime> <computer-use checkout>   build time (bundle-runtime.sh, on Linux): adds the other versions
  depends                                    build time (build-linux.sh): the .deb's python3 dependency
  check <driver folder>                      run with the system python3 (check-linux-install.sh, CI): the
                                             driver's version guard passes and the driver's imports load
"""

import filecmp
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

VERSIONS = ((3, 11), (3, 12), (3, 13), (3, 14))
# Inside the bundled runtime's site-packages (computer_use.paths.LINUX_RUNTIME under the wheel's _resources).
DRIVER = Path("computer_use/_resources/os_adapter/linux/.build/runtime")
GUARD = "vayun_python"
# What computer-use's stage_linux_runtime (scripts/native.py) writes; a different __main__.py stops the build, so
# a new computer-use commit that changes it is looked at.
UPSTREAM_VERSION = re.compile(r"sys\.version_info\[:2\] != \((\d+), (\d+)\)")
UPSTREAM_ENTRY = "from computer_use_linux.__main__ import main\n\nraise SystemExit(main())\n"

MAIN = f"""\
# Written by Vayun's scripts/linux_driver_pythons.py in place of computer-use's single-version check.
import {GUARD}  # noqa: F401  (exits on a system Python the driver is not staged for)

{UPSTREAM_ENTRY}"""


def guard_source(versions=VERSIONS) -> str:
    first, last = (f"{major}.{minor}" for major, minor in (versions[0], versions[-1]))
    return f'''\
"""Written by Vayun's scripts/linux_driver_pythons.py: the Python versions this driver is staged for."""
import sys
import sysconfig

VERSIONS = {tuple(versions)!r}
_soabi = sysconfig.get_config_var("SOABI") or ""
if (
    sys.implementation.name != "cpython"
    or sys.version_info[:2] not in VERSIONS
    or sysconfig.get_config_var("Py_GIL_DISABLED")
    or not _soabi.startswith("cpython-%d%d-" % sys.version_info[:2])
):
    raise SystemExit(
        "Vayun's desktop driver runs on the system python3 {first} to {last} (CPython, with the GIL); "
        "this is %s %d.%d (%s). Install Vayun on a system whose python3 is {first} to {last}."
        % (sys.implementation.name, *sys.version_info[:2], _soabi or "unknown ABI")
    )
'''


def pip_install(pip_python: str, native: Path, target: Path, version: tuple[int, int]) -> None:
    """What stage_linux_runtime runs for the build machine's version, for another version."""
    major, minor = version
    subprocess.run(
        [pip_python, "-m", "pip", "install", "-q", "--target", str(target), "--no-deps", "--no-compile",
         "--only-binary=:all:", "--python-version", f"{major}.{minor}", "--implementation", "cp",
         "--abi", f"cp{major}{minor}", "-r", "requirements.lock"],
        cwd=native, check=True,
    )


def merge(driver: Path, extra: Path, version: tuple[int, int]) -> list[str]:
    """Copies the version's compiled modules from `extra` into `driver`; every other file must be the same."""
    tag = re.compile(rf"\.cpython-{version[0]}{version[1]}-[^/]*\.so$")
    added, different = [], []
    for path in sorted(p for p in extra.rglob("*") if p.is_file() or p.is_symlink()):
        relative = path.relative_to(extra)
        if relative.parts[0].endswith(".dist-info") or "__pycache__" in relative.parts:
            continue  # RECORD and WHEEL name the wheel's tag; the build machine's copy stays
        here = driver / relative
        if tag.search(relative.name):
            if here.exists():
                different.append(f"{relative.as_posix()} (already there)")
                continue
            here.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, here)
            added.append(relative.as_posix())
        elif not here.is_file() or not filecmp.cmp(path, here, shallow=False):
            different.append(relative.as_posix())
    if different:
        raise SystemExit(
            f"The driver's dependencies for Python {version[0]}.{version[1]} differ from the build machine's in more "
            f"than their compiled modules, so one folder cannot serve both: {', '.join(different[:10])}"
        )
    if not added:
        raise SystemExit(f"No compiled modules for Python {version[0]}.{version[1]} came with the driver's dependencies.")
    return added


def stage(runtime: Path, computer_use: Path) -> None:
    sites = list(runtime.glob("lib/python3.*/site-packages"))
    if len(sites) != 1:
        raise SystemExit(f"Expected one site-packages in {runtime}, found {sites}")
    driver = sites[0] / DRIVER
    main = (driver / "__main__.py").read_text(encoding="utf-8")
    built = UPSTREAM_VERSION.search(main)
    if built is None or not main.endswith(UPSTREAM_ENTRY):
        raise SystemExit(f"{driver / '__main__.py'} is not what computer-use's stage_linux_runtime writes; look at "
                         "how the new computer-use stages the Linux driver before changing this script.")
    built_version = (int(built[1]), int(built[2]))
    if built_version not in VERSIONS:
        raise SystemExit(f"The driver was staged for Python {built_version}, which is not in {VERSIONS}.")
    native = computer_use / "os_adapter/linux"
    pip_python = str(computer_use / ".build/venv/bin/python")
    for version in VERSIONS:
        if version == built_version:
            continue
        with tempfile.TemporaryDirectory() as extra:
            pip_install(pip_python, native, Path(extra), version)
            added = merge(driver, Path(extra), version)
        print(f"Driver staged for Python {version[0]}.{version[1]} too: {len(added)} compiled modules")
    (driver / f"{GUARD}.py").write_text(guard_source(), encoding="utf-8")
    (driver / "__main__.py").write_text(MAIN, encoding="utf-8")


def depends(versions=VERSIONS) -> str:
    """The .deb's python3 dependency, as JSON strings for tauri's bundle.linux.deb.depends."""
    (low_major, low_minor), (high_major, high_minor) = versions[0], versions[-1]
    return json.dumps([f"python3 (>= {low_major}.{low_minor})", f"python3 (<< {high_major}.{high_minor + 1})"])[1:-1]


def check(driver: Path) -> None:
    """Run with the system python3: the driver's own guard, then the imports its installation check loads."""
    sys.path.insert(0, str(driver))
    __import__(GUARD)
    from computer_use_linux.runtime.resources import check_installation

    check_installation(6, installed=True)
    print(f"The driver loads on {sys.executable} {sys.version.split()[0]}: {driver}")


if __name__ == "__main__":
    command, *args = sys.argv[1:] or [""]
    if command == "stage" and len(args) == 2:
        stage(Path(args[0]), Path(args[1]))
    elif command == "depends" and not args:
        print(depends())
    elif command == "check" and len(args) == 1:
        check(Path(args[0]))
    else:
        sys.exit(__doc__)
