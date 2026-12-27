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
WINDOWS_OMITTED = {"running_apps", "voice_models", "x11", "gui_actor_mlx", "doctor",
                   "textedit_save", "shell_ui", "screen_text"}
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
        probe = ModuleType("openskydive_bridge.runtime_probe")
        probe.runtime_problem = lambda load: "reached the agent checks"
        with tempfile.TemporaryDirectory() as folder, patch.dict(
                sys.modules, {package.__name__: package, probe.__name__: probe}):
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

    def test_windows_omits_only_native_entry_points_and_foreign_backends(self) -> None:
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
        self.assertEqual(windows["../bridge/openskydive_bridge/runtime_probe.py"],
                         "bridge/openskydive_bridge/runtime_probe.py")
        self.assertNotIn("../bridge/openskydive_bridge/doctor.py", windows)
        expected = {wildcard: None}
        for path in source.glob("*.py"):
            if path.stem not in WINDOWS_OMITTED:
                target = f"bridge/openskydive_bridge/{path.name}"
                expected["../" + target] = target
        self.assertEqual(windows, expected)

    def test_only_the_other_platforms_can_import_an_omitted_module(self) -> None:
        package = SCRIPTS.parent / "bridge/openskydive_bridge"
        # Keep the shared sources intact. Only these lazy imports in the Linux
        # and Apple silicon branches are allowed. Never allow a setup import.
        allowed = {
            ("x11", "area_stream", "x11_title", None),
            ("x11", "desk_input", "left_down", None),
            ("x11", "desk_input", "_linux", None),
            ("x11", "foreground", "_x11_front", "display is None"),
            ("x11", "frame_source", "missing", "system.startswith('linux')"),
            ("x11", "screen_stream", "offered", "system == 'linux'"),
            ("shell_ui", "area_stream", "open_window_stream", "system.startswith('linux') and here"),
            ("screen_text", "local_status", "watch_unavailable",
             "system not in ('darwin', 'win32') and (not recognizes) and system.startswith('linux')"),
            ("screen_text", "jiuwen_local_tools", "local_tools", "system.startswith('linux')"),
            ("screen_text", "point_check", "text_available", "system.startswith('linux')"),
            ("screen_text", "point_check", "with_local_text", None),
            ("textedit_save", "session", "_textedit_save", None),
            ("gui_actor_mlx", "locate_model", "_load", "kind == 'mlx'"),
        }
        for path in package.glob("*.py"):
            if path.stem in WINDOWS_OMITTED:
                continue
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
            parents = {child: parent for parent in ast.walk(tree) for child in ast.iter_child_nodes(parent)}
            for node in ast.walk(tree):
                if isinstance(node, ast.Import):
                    names = [item.name for item in node.names]
                elif isinstance(node, ast.ImportFrom):
                    prefix = "openskydive_bridge." if node.level else ""
                    module = (prefix + (node.module or "")).rstrip(".")
                    names = [module, *(f"{module}.{item.name}" for item in node.names)]
                else:
                    continue
                for name in WINDOWS_OMITTED:
                    if f"openskydive_bridge.{name}" not in names:
                        continue
                    owner = parents[node]
                    guards = []
                    child = node
                    while isinstance(owner, ast.If) and child in owner.body:
                        guards.append(ast.unparse(owner.test))
                        child, owner = owner, parents[owner]
                    guard = " and ".join(reversed(guards)) or None
                    if isinstance(owner, ast.Try):  # frame_source.missing handles a failed system check
                        owner = parents[owner]
                    if guard == "TYPE_CHECKING" and isinstance(owner, ast.Module):
                        self.assertIn((name, path.stem), {
                            ("textedit_save", "authorizer"), ("textedit_save", "session"),
                            ("screen_text", "watch_click"),
                        })
                        continue
                    self.assertIsInstance(owner, (ast.FunctionDef, ast.AsyncFunctionDef), path.name)
                    self.assertIn((name, path.stem, owner.name, guard), allowed)

    def test_windows_selectors_work_without_x11_or_mlx(self) -> None:
        # Use an isolated package name so previously imported checkout modules
        # cannot hide a missing dependency. No OS input, capture or model load.
        package = ModuleType("_staged_windows_bridge")
        package.__path__ = [str(SCRIPTS.parent / "bridge/openskydive_bridge")]
        blocked = {f"{package.__name__}.{name}": None for name in WINDOWS_OMITTED}
        with patch.dict(sys.modules, {package.__name__: package, **blocked}):
            desk = importlib.import_module(".desk_input", package.__name__)
            with patch.object(desk, "_windows", return_value=object()) as reader:
                self.assertIs(desk.desk_input("win32"), reader.return_value)
            focus = importlib.import_module(".foreground", package.__name__)
            self.assertIsInstance(focus.front_reader("win32", user32=object()).__self__, focus.WindowsFront)
            stream = importlib.import_module(".screen_stream", package.__name__)
            with patch.object(stream.os, "access", return_value=True):
                self.assertIsNone(stream.offered("win32", helper=Path("unused")))
            model = importlib.import_module(".locate_model", package.__name__)
            for machine in ("x86_64", "arm64"):
                result = model.choose({model.CHOICE: "mlx"}, system="win32", machine=machine,
                                      installed=lambda _: self.fail("Windows must reject MLX before import"))
                self.assertIsInstance(result, model.Unavailable)

    def test_runtime_dependencies_are_checked_without_the_doctor_entry_point(self) -> None:
        package = ModuleType("openskydive_bridge")
        probe = ModuleType("openskydive_bridge.runtime_probe")
        probe.WALKED = ("agent",)
        probe.CALL_TIME_PACKAGES = ("dependency",)
        with patch.dict(sys.modules, {package.__name__: package, probe.__name__: probe,
                                      "openskydive_bridge.doctor": None}):
            check = runpy.run_path(str(SCRIPTS / "check_left_out.py"))
            self.assertIs(check["WALKED"], probe.WALKED)
            self.assertIs(check["CALL_TIME_PACKAGES"], probe.CALL_TIME_PACKAGES)

    def test_only_a_paired_windows_runtime_rejects_the_omitted_checkout_modules(self) -> None:
        package = ModuleType("openskydive_bridge")
        probe = ModuleType("openskydive_bridge.runtime_probe")
        probe.runtime_problem = lambda load: "reached the agent checks"
        with tempfile.TemporaryDirectory() as folder, patch.dict(
                sys.modules, {package.__name__: package, probe.__name__: probe}):
            root = Path(folder)
            source = root / "openskydive_bridge"
            source.mkdir()
            package.__path__ = [str(source)]
            for name in WINDOWS_OMITTED:
                sys.modules.pop(f"openskydive_bridge.{name}", None)
            with patch.object(sys, "platform", "win32"), patch.object(sys, "prefix", str(root / "runtime")):
                with self.assertRaisesRegex(SystemExit, "reached the agent checks"):
                    runpy.run_path(str(SCRIPTS / "check_runtime.py"))
            for name in WINDOWS_OMITTED:
                with self.subTest(name):
                    stale = source / (name + ".py")
                    stale.write_text("raise AssertionError('module imported')", encoding="utf-8")
                    importlib.invalidate_caches()
                    for platform, prefix, expected in [
                            ("win32", root / "runtime", "Omitted Windows bridge module.*" + name),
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
        expected = {rf'Delete "$INSTDIR\bridge\openskydive_bridge\{name}.py"' for name in retired | WINDOWS_OMITTED}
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
        for name in WINDOWS_OMITTED:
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
