"""The parts of the Windows checks in qa/ that a person runs, as far as they work without Windows."""

import re
import tempfile
import unittest
from pathlib import Path

from qa import check_native_runtime
from qa.bench_driver_pipe import command, own_driver, standalone
from qa.bench_mcp_handoff import _roles

ROOT = Path(__file__).resolve().parents[2]
C_SHARP = "bridge/windows-driver/os_adapter/windows/.build/computer-use-driver.exe"


def package(folder: Path, files) -> Path:
    for name in files:
        (folder / name).parent.mkdir(parents=True, exist_ok=True)
        (folder / name).write_bytes(b"xy")
    return folder


class NativePackage(unittest.TestCase):
    def test_the_check_expects_exactly_what_the_package_script_stages(self) -> None:
        script = (ROOT / "scripts/build-windows-native-runtime.ps1").read_text(encoding="utf-8")
        resources = script.split("$Resources = [ordered]@{", 1)[1].split("}", 1)[0]
        staged = set(re.findall(r"^\s*'([^']+)' = '", resources, re.MULTILINE))
        self.assertGreater(len(staged), 5)
        self.assertEqual(check_native_runtime.PACKAGE, staged | {"vayun.exe"})

    def test_a_missing_file_and_a_leftover_of_an_older_package_are_refused(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            folder = package(Path(temp), check_native_runtime.PACKAGE)
            self.assertEqual(set(check_native_runtime.inventory(folder).values()), {2})
            for extra in ("bridge/runtime/python.exe", C_SHARP):
                with self.subTest(extra):
                    path = package(folder, [extra]) / extra
                    with self.assertRaisesRegex(ValueError, "not expected.*" + re.escape(path.name)):
                        check_native_runtime.inventory(folder)
                    path.unlink()
            (folder / "vayun-mcp.exe").unlink()
            with self.assertRaisesRegex(ValueError, "Missing.*vayun-mcp.exe"):
                check_native_runtime.inventory(folder)


class DriverProcess(unittest.TestCase):
    def count(self, processes: dict[int, tuple[int, str | None]]) -> dict[str, int]:
        return _roles(set(processes), {pid: (parent, 1) for pid, (parent, _) in processes.items()},
                      {pid: kind for pid, (_, kind) in processes.items()})

    def test_the_driver_of_the_native_build_is_not_taken_for_the_app(self) -> None:
        app = "native_adapter"
        none = dict(driver=0, capture_helper=0, session_helper=0, native_adapter=0)
        # The app, its driver, its web view and an MCP client that the person's tool started.
        self.assertEqual(self.count({1: (90, app), 2: (1, app), 3: (1, None), 4: (91, app)}),
                         dict(none, driver=1, native_adapter=2))
        self.assertEqual(self.count({1: (90, app), 2: (1, "driver"), 3: (2, "capture_helper"), 4: (1, "python")}),
                         dict(none, driver=1, capture_helper=1, native_adapter=1))
        self.assertEqual(self.count({1: (90, app)}), dict(none, native_adapter=1))

    def test_the_pipe_measurement_takes_a_native_package_without_csharp_files(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            native = package(Path(temp, "native"), check_native_runtime.PACKAGE) / "vayun.exe"
            older = package(Path(temp, "older"), ["vayun.exe", C_SHARP]) / "vayun.exe"
            self.assertEqual([own_driver(native), own_driver(older)], [True, False])
            home = Path(temp, "home")
            home.mkdir()
            self.assertEqual(command(home, native)[0], [str(native.resolve()), "--native-bridge", "--probe-driver"])
            copy = standalone(home, native)
            self.assertEqual([p.name for p in copy.parent.iterdir()], ["vayun.exe"])
            with self.assertRaises((OSError, ValueError)):
                command(home, older)


if __name__ == "__main__":
    unittest.main()
