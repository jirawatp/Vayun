"""The Windows build should reject paths without printing them in the build log."""

import contextlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts import check_windows_paths


class WindowsPaths(unittest.TestCase):
    def test_profile_paths_in_rust_strings_or_native_resources_stop_the_build(self):
        profile = Path("C:/Users/Example Builder")
        with tempfile.TemporaryDirectory() as folder, patch.object(Path, "home", return_value=profile):
            binary = Path(folder) / "sample.exe"
            for name in ("c:/users/example builder/.cargo", r"C:\Users\Example Builder\source"):
                for encoding in ("utf-8", "utf-16-le"):
                    with self.subTest(encoding=encoding, name=name):
                        binary.write_bytes(b"MZ" + name.encode(encoding))
                        with self.assertRaises(SystemExit) as error:
                            check_windows_paths.check(binary)
                        self.assertIn("user profile", str(error.exception))
                        self.assertNotIn("example builder", str(error.exception).lower())

    def test_a_checkout_outside_the_home_folder_is_also_private(self):
        checkout = Path(check_windows_paths.__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as folder, patch.object(Path, "home", return_value=Path("X:/Elsewhere")):
            binary = Path(folder) / "sample.exe"
            binary.write_bytes(b"MZ" + str(checkout / "src-tauri").encode())
            with self.assertRaisesRegex(SystemExit, "checkout"):
                check_windows_paths.check(binary)

    def test_remapped_paths_are_allowed(self):
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            binary = Path(folder) / "sample.exe"
            binary.write_bytes(b"MZ/build/home/.cargo/registry\0/build/vayun/src-tauri")
            check_windows_paths.check(binary)
