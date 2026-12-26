"""The Windows runtime bundles what Cloud voice and the Qwen brain import, and the build checks that they load."""

import importlib
import re
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from types import ModuleType
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
PS1 = (SCRIPTS / "bundle-runtime.ps1").read_text(encoding="utf-8")
CHECK = (SCRIPTS / "check_runtime.py").read_text(encoding="utf-8")


def listed(name: str) -> set[str]:
    text = (SCRIPTS / name).read_text(encoding="utf-8")
    return {line.partition("#")[0].strip().lower() for line in text.splitlines() if line.partition("#")[0].strip()}


class WindowsRuntime(unittest.TestCase):
    def test_the_voice_and_brain_extras_are_installed(self) -> None:
        install = re.search(r"uv pip install -q --python \"\$Runtime\\python\.exe\".*?\n.*?\n", PS1, re.S)
        self.assertIsNotNone(install)
        for extra in ("live", "local-words"):
            self.assertIn(f"--extra {extra}", install.group())

    def test_both_platforms_install_the_driver_without_the_retired_bridge_extra(self) -> None:
        for name in ("bundle-runtime.ps1", "bundle-runtime.sh"):
            with self.subTest(name):
                script = (SCRIPTS / name).read_text(encoding="utf-8")
                self.assertIn('"$wheel[agent]"', script)
                self.assertNotIn("--extra mcp", script)
                self.assertNotIn("--extra dev", script)
        self.assertNotIn("mcp", listed("left-out-packages.txt") | listed("left-out-unless-mlx.txt"))

    def test_runtime_check_rejects_stale_bridge_files_without_importing_them(self) -> None:
        package = ModuleType("openskydive_bridge")
        doctor = ModuleType("openskydive_bridge.doctor")
        doctor.runtime_problem = lambda load: "reached the agent checks"
        with tempfile.TemporaryDirectory() as folder, patch.dict(
                sys.modules, {package.__name__: package, doctor.__name__: doctor}):
            package.__path__ = [folder]
            path = SCRIPTS / "check_runtime.py"
            with self.assertRaisesRegex(SystemExit, "reached the agent checks"):
                runpy.run_path(str(path))
            for name in ("mcp_server", "mcp_plan", "mcp_forms", "remote_control", "remote_state", "app_link", "decision_model"):
                with self.subTest(name):
                    stale = Path(folder, name + ".py")
                    stale.write_text("raise AssertionError('retired module imported')", encoding="utf-8")
                    importlib.invalidate_caches()
                    with self.assertRaisesRegex(SystemExit, "Retired Python MCP module.*" + name):
                        runpy.run_path(str(path))
                    stale.unlink()

    def test_in_place_updates_remove_only_the_retired_bridge_modules(self) -> None:
        root = SCRIPTS.parent
        hooks = (root / "src-tauri/windows/installer-hooks.nsh").read_text(encoding="utf-8")
        self.assertIn("!macro NSIS_HOOK_POSTINSTALL", hooks)
        post = hooks.split("!macro NSIS_HOOK_POSTINSTALL", 1)[1].split("!macroend", 1)[0]
        retired = {"app_link", "remote_control", "remote_state", "mcp_forms", "mcp_plan", "mcp_server", "decision_model"}
        expected = {rf'Delete "$INSTDIR\bridge\openskydive_bridge\{name}.py"' for name in retired}
        self.assertEqual({line.strip() for line in post.splitlines() if line.strip().startswith("Delete")}, expected)
        self.assertNotIn("RMDir", post)
        stage = (SCRIPTS / "build-windows-app.ps1").read_text(encoding="utf-8")
        for name in retired:
            self.assertFalse((root / "bridge/openskydive_bridge" / (name + ".py")).exists())
            self.assertIn(f"'{name}'", stage)

    def test_websockets_is_not_uninstalled_on_windows(self) -> None:
        # left-out-unless-mlx.txt lists websockets for the Linux and Intel Mac runtimes, which bundle no Cloud voice.
        self.assertIn("websockets", listed("left-out-unless-mlx.txt"))
        self.assertRegex(PS1, r"Bundled\s*=\s*@\(\s*\"websockets\"")

    def test_the_build_checks_that_they_load_where_they_are_bundled(self) -> None:
        self.assertRegex(CHECK, r"VOICE_MODULES\s*=\s*\(\"websockets\", \"sherpa_onnx\", \"numpy\", \"certifi\", \"opencc\"\)")
        self.assertIn('sys.platform == "win32"', CHECK)


if __name__ == "__main__":
    unittest.main()
