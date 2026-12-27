"""The Windows runtime bundles what Cloud voice and the Qwen brain import, and the build checks that they load."""

import ast
import importlib
import json
import re
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from types import ModuleType
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
WINDOWS_ONLY = {"running_apps", "voice_models"}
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

    def test_windows_omits_only_native_entry_points_and_keeps_other_platforms_intact(self) -> None:
        root = SCRIPTS.parent
        source = root / "bridge/openskydive_bridge"

        def resources(name):
            config = root / "src-tauri" / name
            return json.loads(config.read_text(encoding="utf-8"))["bundle"]["resources"]

        base = resources("tauri.conf.json")
        windows = resources("tauri.windows.conf.json")
        runtime = resources("tauri.runtime.conf.json")
        wildcard = "../bridge/openskydive_bridge/*.py"
        self.assertEqual(base[wildcard], "bridge/openskydive_bridge/")
        self.assertEqual(base["../bridge/openskydive_bridge/providers.json"], "bridge/openskydive_bridge/providers.json")
        self.assertEqual(runtime["../build/runtime"], "bridge/runtime")
        # The optional runtime overlay is merged after the target platform.
        self.assertFalse(any(name.endswith(".py") for name in runtime))
        expected = {wildcard: None}
        for path in source.glob("*.py"):
            if path.stem not in WINDOWS_ONLY:
                target = f"bridge/openskydive_bridge/{path.name}"
                expected["../" + target] = target
        self.assertEqual(windows, expected)

    def test_no_shipped_bridge_module_imports_an_omitted_module(self) -> None:
        package = SCRIPTS.parent / "bridge/openskydive_bridge"
        for path in package.glob("*.py"):
            if path.stem in WINDOWS_ONLY:
                continue
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
            for node in ast.walk(tree):
                names = []
                if isinstance(node, ast.Import):
                    names = [item.name for item in node.names]
                elif isinstance(node, ast.ImportFrom):
                    prefix = "openskydive_bridge." if node.level else ""
                    module = (prefix + (node.module or "")).rstrip(".")
                    names = [module, *(f"{module}.{item.name}" for item in node.names)]
                for name in WINDOWS_ONLY:
                    self.assertNotIn(f"openskydive_bridge.{name}", names, path.name)

    def test_only_a_paired_windows_runtime_rejects_the_two_checkout_modules(self) -> None:
        package = ModuleType("openskydive_bridge")
        doctor = ModuleType("openskydive_bridge.doctor")
        doctor.runtime_problem = lambda load: "reached the agent checks"
        with tempfile.TemporaryDirectory() as folder, patch.dict(
                sys.modules, {package.__name__: package, doctor.__name__: doctor}):
            root = Path(folder)
            source = root / "openskydive_bridge"
            source.mkdir()
            package.__path__ = [str(source)]
            for name in WINDOWS_ONLY:
                with self.subTest(name):
                    stale = source / (name + ".py")
                    stale.write_text("raise AssertionError('module imported')", encoding="utf-8")
                    importlib.invalidate_caches()
                    for platform, prefix, expected in [
                            ("win32", root / "runtime", "Retired Python Windows setup module.*" + name),
                            ("win32", root / "build/runtime", "reached the agent checks"),
                            ("linux", root / "runtime", "reached the agent checks"),
                            ("darwin", root / "runtime", "reached the agent checks")]:
                        with patch.object(sys, "platform", platform), patch.object(sys, "prefix", str(prefix)):
                            with self.assertRaisesRegex(SystemExit, expected):
                                runpy.run_path(str(SCRIPTS / "check_runtime.py"))
                    stale.unlink()

    def test_in_place_updates_remove_only_retired_modules_and_build_files(self) -> None:
        root = SCRIPTS.parent
        hooks = (root / "src-tauri/windows/installer-hooks.nsh").read_text(encoding="utf-8")
        self.assertIn("!macro NSIS_HOOK_POSTINSTALL", hooks)
        post = hooks.split("!macro NSIS_HOOK_POSTINSTALL", 1)[1].split("!macroend", 1)[0]
        retired = {"app_link", "remote_control", "remote_state", "mcp_forms", "mcp_plan", "mcp_server", "decision_model"}
        expected = {rf'Delete "$INSTDIR\bridge\openskydive_bridge\{name}.py"' for name in retired | WINDOWS_ONLY}
        rules = runpy.run_path(str(SCRIPTS / "prune_runtime.py"))
        paths = {"DLLs/" + name for name in rules["WINDOWS_TEST_EXTENSIONS"]}
        paths.update("Lib/site-packages/" + "/".join(parts) for parts in rules["WINDOWS_LINK_LIBRARIES"])
        self.assertEqual(paths, {
            "DLLs/_ctypes_test.pyd",
            "DLLs/_testbuffer.pyd",
            "DLLs/_testcapi.pyd",
            "DLLs/_testclinic.pyd",
            "DLLs/_testconsole.pyd",
            "DLLs/_testimportmultiple.pyd",
            "DLLs/_testinternalcapi.pyd",
            "DLLs/_testmultiphase.pyd",
            "DLLs/_testsinglephase.pyd",
            "Lib/site-packages/numpy/_core/lib/npymath.lib",
            "Lib/site-packages/numpy/random/lib/npyrandom.lib",
            "Lib/site-packages/sherpa_onnx/lib/sherpa-onnx-c-api.lib",
            "Lib/site-packages/sherpa_onnx/lib/sherpa-onnx-cxx-api.lib",
        })
        expected.update('Delete "$INSTDIR\\bridge\\runtime\\' + path.replace("/", "\\") + '"' for path in paths)
        self.assertEqual({line.strip() for line in post.splitlines() if line.strip().startswith("Delete")}, expected)
        self.assertNotIn("RMDir", post)
        stage = (SCRIPTS / "build-windows-app.ps1").read_text(encoding="utf-8")
        for name in WINDOWS_ONLY:
            self.assertTrue((root / "bridge/openskydive_bridge" / (name + ".py")).is_file())
            self.assertIn(f"'{name}'", stage)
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
