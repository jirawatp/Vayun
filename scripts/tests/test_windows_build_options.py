"""What keeps the Windows programs small, and what the size settings must not take away."""

import json
import re
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TAURI = ROOT / "src-tauri"


def toml(name: str) -> dict:
    return tomllib.loads((TAURI / name).read_text(encoding="utf-8"))


def data(name: str) -> dict:
    return json.loads((TAURI / name).read_text(encoding="utf-8"))


class WindowsBuildOptions(unittest.TestCase):
    def test_only_the_windows_scripts_link_the_whole_program_at_once(self) -> None:
        release = toml("native-release.toml")["profile"]["release"]
        self.assertEqual(release["lto"], "fat")
        # macOS, Linux and the builds of tests keep Cargo's own profiles.
        self.assertNotIn("profile", toml("Cargo.toml"))
        for script in ("app", "mcp", "native-runtime", "demo"):
            text = (ROOT / f"scripts/build-windows-{script}.ps1").read_text(encoding="utf-8")
            self.assertIn("src-tauri/native-release.toml", text, script)

    def test_unwinding_and_the_speed_of_our_own_crates_stay(self) -> None:
        release = toml("native-release.toml")["profile"]["release"]
        # Held keys and buttons are let go in Drop, which needs unwinding.
        self.assertNotIn("panic", release)
        self.assertNotIn("opt-level", release)
        ours = {toml(str(path))["package"]["name"] for path in (ROOT / "native").glob("*/Cargo.toml")}
        self.assertIn("vayun-vision", ours)
        self.assertFalse(ours & release["package"].keys())

    def test_windows_leaves_out_the_permission_lists_that_only_dynamic_rules_need(self) -> None:
        cargo = toml("Cargo.toml")
        tauri = cargo["dependencies"]["tauri"]
        self.assertIs(tauri["default-features"], False)
        self.assertNotIn("dynamic-acl", tauri["features"])
        self.assertLessEqual({"common-controls-v6", "compression", "wry"}, set(tauri["features"]))
        # Tauri's defaults come back for macOS and Linux.
        self.assertEqual(cargo["target"]["cfg(not(windows))"]["dependencies"]["tauri"], "2")
        for path in (TAURI / "src").rglob("*.rs"):
            self.assertNotIn("add_capability", path.read_text(encoding="utf-8"), path.name)


if __name__ == "__main__":
    unittest.main()
