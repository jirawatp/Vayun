"""What the Windows installer ships and removes: native files only, and what earlier versions left behind.

The checks of the interpreter that macOS and Linux bundle are here too.
"""

import fnmatch
import importlib
import json
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from types import ModuleType
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
# Modules that Windows packages stopped shipping while they still held an interpreter.
WINDOWS_OMITTED = {"running_apps", "voice_models", "x11", "gui_actor_mlx", "doctor",
                   "textedit_save", "shell_ui", "screen_text", "appearance", "color_block", "region_guard",
                   "voice_overlap", "voice_ledger"}
CHECK = (SCRIPTS / "check_runtime.py").read_text(encoding="utf-8")


def listed(name: str) -> set[str]:
    text = (SCRIPTS / name).read_text(encoding="utf-8")
    return {line.partition("#")[0].strip().lower() for line in text.splitlines() if line.partition("#")[0].strip()}


def resources(name: str) -> dict[str, str | None]:
    config = SCRIPTS.parent / "src-tauri" / name
    return json.loads(config.read_text(encoding="utf-8"))["bundle"]["resources"]


class WindowsPackage(unittest.TestCase):
    def test_the_unix_runtime_installs_the_driver_without_the_retired_bridge_extra(self) -> None:
        script = (SCRIPTS / "bundle-runtime.sh").read_text(encoding="utf-8")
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

    def test_only_macos_and_linux_ship_the_python_bridge(self) -> None:
        wildcard = "../bridge/openskydive_bridge/*.py"
        provider = "bridge/openskydive_bridge/providers.json"
        self.assertEqual(resources("tauri.conf.json"), {wildcard: "bridge/openskydive_bridge/", f"../{provider}": provider})
        # Tauri merges this file on Windows by itself. An empty map there would be an empty bundle setting.
        self.assertEqual(resources("tauri.windows.conf.json"), {wildcard: None})
        self.assertEqual(resources("tauri.runtime.conf.json")["../build/runtime"], "bridge/runtime")
        for path in (SCRIPTS.parent / "src-tauri").glob("tauri.*win*.conf.json"):
            for source, target in resources(path.name).items():
                if target is not None:
                    self.assertNotRegex(f"{source} {target}".lower(), r"python|\.py|\.zip|runtime/|driver|screen-stream", path.name)

    def test_the_overlays_ship_the_launcher_and_the_pinned_speech_pair_and_no_library_of_ours(self) -> None:
        overlays = {
            "tauri.mcp-win.conf.json": {"../build/launcher/vayun-mcp.exe": "vayun-mcp.exe"},
            "tauri.speech-libs-win.conf.json": {f"../build/windows-speech/lib/{file}": f"bridge/windows-speech/lib/{file}"
                                                for file in ("onnxruntime.dll", "sherpa-onnx-c-api.dll")},
        }
        app = (SCRIPTS / "build-windows-app.ps1").read_text(encoding="utf-8")
        installer = (SCRIPTS / "build-exe.ps1").read_text(encoding="utf-8").split("tauri.js bundle --bundles nsis", 1)[1]
        for name, expected in overlays.items():
            with self.subTest(name):
                self.assertEqual(resources(name), expected)
                self.assertIn(f"src-tauri/{name}", app)
                self.assertIn(f"--config src-tauri/{name}", installer.split("if ($LASTEXITCODE)", 1)[0])
        # vayun.exe links the vision and speech crates itself, so no overlay and no script makes a library of them.
        tauri = SCRIPTS.parent / "src-tauri"
        self.assertEqual({path.name for path in tauri.glob("tauri.*win*.conf.json")}, {*overlays, "tauri.windows.conf.json"})
        for path in tauri.glob("tauri*.conf.json"):
            self.assertNotRegex(path.read_text(encoding="utf-8"), r"vayun_(speech|vision)", path.name)
        for path in SCRIPTS.glob("*.ps1"):
            self.assertNotRegex(path.read_text(encoding="utf-8"), r"native/(vision|speech|\$Library)/Cargo\.toml|build/(vision|speech)\b",
                                path.name)

    def test_the_checkout_holds_no_managed_source_and_no_windows_python_build(self) -> None:
        root = SCRIPTS.parent
        for name in ("bundle-runtime.ps1", "setup-agent.ps1", "build-screen-stream-win.ps1", "prepare_windows_driver.py",
                     "left-out-windows.txt", "../src-tauri/tauri.driver-win.conf.json",
                     "../src-tauri/tauri.screen-stream-win.conf.json"):
            self.assertFalse((SCRIPTS / name).exists(), name)
        for folder in ("bridge/native", "native", "src-tauri/src", "src-tauri/windows", "scripts"):
            self.assertEqual([path for path in (root / folder).rglob("*.cs*") if path.suffix in {".cs", ".csproj"}], [])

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

    def test_an_update_removes_the_python_runtime_and_elsewhere_only_files_that_vayun_shipped(self) -> None:
        root = SCRIPTS.parent
        hooks = (root / "src-tauri/windows/installer-hooks.nsh").read_text(encoding="utf-8")
        self.assertIn("!macro NSIS_HOOK_POSTINSTALL", hooks)
        post = hooks.split("!macro NSIS_HOOK_POSTINSTALL", 1)[1].split("!macroend", 1)[0]
        retired = {"app_link", "remote_control", "remote_state", "mcp_forms", "mcp_plan", "mcp_server", "decision_model"}
        expected = {rf'Delete "$INSTDIR\bridge\openskydive_bridge\{name}.py"' for name in retired | WINDOWS_OMITTED}
        # The last package with an interpreter held these modules. The bridge of macOS and Linux can change since then.
        frozen = json.loads((root / "qa/windows-python-modules.json").read_text(encoding="utf-8"))["bundle"]["resources"]
        modules = {path.rsplit("/", 1)[1] for path in frozen.values() if path}
        self.assertEqual(len(modules), 98)
        self.assertFalse(modules & {name + ".py" for name in retired | WINDOWS_OMITTED})
        expected.update(rf'Delete "$INSTDIR\bridge\openskydive_bridge\{name}"' for name in modules)
        old = ["backend.json", "manifest.json"]
        old.extend(r"os_adapter\windows\.build" + "\\" + name for name in (
            "computer-use-driver.exe", "computer-use-capture.exe",
            "computer-use-child-session.exe", "Interop.NativeUIA.dll"))
        expected.update('Delete "$INSTDIR\\bridge\\windows-driver\\' + path + '"' for path in old)
        expected.add(r'Delete "$INSTDIR\bridge\screen-stream-win\vayun-screen-stream.exe"')
        # The two libraries that the Python worker loaded.
        libraries = [rf'Delete "$INSTDIR\bridge\openskydive_bridge\vayun_{name}.dll"' for name in ("speech", "vision")]
        expected.update(libraries)
        # The only pattern: compiled copies of the modules.
        expected.add(r'Delete "$INSTDIR\bridge\openskydive_bridge\__pycache__\*.cpython-312.pyc"')
        self.assertEqual(sum("*" in line for line in expected), 1)
        steps = [line.strip() for line in post.splitlines() if line.strip() and not line.strip().startswith(";")]
        self.assertEqual({line for line in steps if line.startswith("Delete")}, expected)
        # One folder goes with everything in it. The others go only when they are empty. Nothing waits for a restart and
        # nothing else happens here.
        folders = (r"windows-driver\os_adapter\windows\.build", r"windows-driver\os_adapter\windows",
                   r"windows-driver\os_adapter", "windows-driver", "screen-stream-win", r"openskydive_bridge\__pycache__")
        runtime = [r'Push "$INSTDIR\bridge\runtime"', "Call VayunRemoveTree"]
        self.assertEqual([line for line in steps if not line.startswith("Delete")],
                         runtime + [rf'RMDir "$INSTDIR\bridge\{folder}"' for folder in folders])
        self.assertEqual(len(steps), len(expected) + len(folders) + len(runtime))
        # RMDir /r follows links out of the folder, so it serves only for the webview's own data.
        code = [line.split(";")[0] for line in hooks.splitlines()]
        self.assertEqual([line.strip() for line in code if "/r" in line.lower().split()],
                         [r'RMDir /r "$LOCALAPPDATA\${BUNDLEID}\EBWebView"'])
        self.assertIn(r"kernel32::GetFileAttributesW(w r0) i .r3", hooks)
        uninstall = hooks.split("!macro NSIS_HOOK_POSTUNINSTALL", 1)[1].split("!macroend", 1)[0]
        self.assertIn("\n    ".join(('  ${If} $UpdateMode <> 1', runtime[0], "Call un.VayunRemoveTree", *libraries,
                                     r'RMDir "$INSTDIR\bridge\openskydive_bridge"', r'RMDir "$INSTDIR\bridge"',
                                     'RMDir "$INSTDIR"')), uninstall)
        for name in retired:
            self.assertFalse((root / "bridge/openskydive_bridge" / (name + ".py")).exists())
        # No file of the new package is among them.
        shipped = {target for name in ("tauri.conf.json", "tauri.licenses.conf.json", "tauri.mcp-win.conf.json",
                                       "tauri.speech-libs-win.conf.json") for target in resources(name).values()}
        self.assertEqual(len(shipped), 7 + 1)  # and the bridge's modules, which tauri.windows.conf.json takes out
        for path in shipped:
            target = "$INSTDIR\\" + path.replace("/", "\\")
            self.assertFalse([line for line in expected if fnmatch.fnmatch(target, line.split('"')[1])], path)

    def test_the_build_checks_that_they_load_where_they_are_bundled(self) -> None:
        self.assertRegex(CHECK, r"VOICE_MODULES\s*=\s*\(\"websockets\", \"sherpa_onnx\", \"numpy\", \"certifi\", \"opencc\"\)")
        self.assertNotIn("win32", CHECK)


if __name__ == "__main__":
    unittest.main()
