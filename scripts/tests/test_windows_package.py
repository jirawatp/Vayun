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

    def test_the_overlays_ship_the_rust_libraries_and_the_pinned_speech_pair(self) -> None:
        speech = runpy.run_path(str(SCRIPTS / "prepare_windows_speech.py"))
        folder = "bridge/openskydive_bridge"
        overlays = {
            "tauri.speech-win.conf.json": {"../build/speech/release/vayun_speech.dll": f"{folder}/vayun_speech.dll"},
            "tauri.vision-win.conf.json": {"../build/vision/release/vayun_vision.dll": f"{folder}/vayun_vision.dll"},
            "tauri.mcp-win.conf.json": {"../build/launcher/vayun-mcp.exe": "vayun-mcp.exe"},
            "tauri.speech-libs-win.conf.json": {f"../build/windows-speech/{file}": f"bridge/windows-speech/{file}"
                                                for file in speech["RETAINED"]},
        }
        app = (SCRIPTS / "build-windows-app.ps1").read_text(encoding="utf-8")
        installer = (SCRIPTS / "build-exe.ps1").read_text(encoding="utf-8").split("tauri.js bundle --bundles nsis", 1)[1]
        for name, expected in overlays.items():
            with self.subTest(name):
                self.assertEqual(resources(name), expected)
                self.assertIn(f"src-tauri/{name}", app)
                self.assertIn(f"--config src-tauri/{name}", installer.split("if ($LASTEXITCODE)", 1)[0])
        for name in ("tauri.conf.json", "tauri.windows.conf.json", "tauri.runtime.conf.json"):
            self.assertNotIn(".dll", (SCRIPTS.parent / "src-tauri" / name).read_text(encoding="utf-8"))
        for library in ("vision", "speech"):
            build = f"cargo build --locked --release --manifest-path native/{library}/Cargo.toml --target-dir build/{library}"
            self.assertEqual(app.count(build), 1)
            self.assertLess(app.index(build), app.index("build --no-bundle @Options"))

    def test_the_checkout_holds_no_managed_source_and_no_windows_python_build(self) -> None:
        root = SCRIPTS.parent
        for name in ("bundle-runtime.ps1", "setup-agent.ps1", "build-screen-stream-win.ps1", "prepare_windows_driver.py",
                     "left-out-windows.txt", "../src-tauri/tauri.driver-win.conf.json",
                     "../src-tauri/tauri.screen-stream-win.conf.json"):
            self.assertFalse((SCRIPTS / name).exists(), name)
        for folder in ("bridge/native", "native", "src-tauri/src", "src-tauri/windows", "scripts"):
            self.assertEqual([path for path in (root / folder).rglob("*.cs*") if path.suffix in {".cs", ".csproj"}], [])

    def test_probe_stages_both_windows_adapters_beside_one_library(self) -> None:
        with patch.object(sys, "path", [str(SCRIPTS.parent), *sys.path]):
            from qa import bench_runtime_probe as bench

        with tempfile.TemporaryDirectory() as folder, patch.object(bench, "ROOT", Path(folder)):
            root = Path(folder)
            prefix = "bridge/openskydive_bridge/"
            source = root / prefix
            windows = root / "bridge/windows"
            manifest = root / "qa/windows-python-modules.json"
            library = root / "build/vision/release/vayun_vision.dll"
            for directory in (source, windows, manifest.parent, library.parent):
                directory.mkdir(parents=True)
            library.write_bytes(b"fixture only")
            (source / "providers.json").write_text("{}", encoding="utf-8")
            base = {f"../{prefix}{name}": prefix + name
                    for name in ("__init__.py", "runtime_probe.py", "pixel_types.py")}
            adapters = {f"../bridge/windows/{name}": prefix + name for name in ("pixels.py", "same_control.py")}
            for target in (base | adapters).values():
                (root / target).write_bytes(b"shared")
            for target in adapters.values():
                (windows / Path(target).name).write_bytes(b"windows")

            def stage(label, resources):
                dest = root / label
                dest.mkdir()
                manifest.write_text(json.dumps({"bundle": {"resources": resources}}), encoding="utf-8")
                bench.stage_candidate(dest)
                return dest / source.name

            staged = stage("good", base | adapters)
            self.assertEqual((staged / library.name).read_bytes(), library.read_bytes())
            for key, target in adapters.items():
                name = Path(target).name
                self.assertEqual((staged / name).read_bytes(), b"windows")
                other = {k: v for k, v in adapters.items() if k != key}
                with self.assertRaisesRegex(ValueError, "Incomplete Windows vision"):
                    stage("missing-" + name, base | other)
                with self.assertRaisesRegex(ValueError, "Bad module"):
                    stage("wrong-" + name, base | other | {"../" + target: target})
            for name in ("region_guard.py", "voice_overlap.py", "voice_ledger.py"):
                stale = prefix + name
                with self.assertRaisesRegex(ValueError, "Bad module"):
                    stage("stale-" + name, base | adapters | {"../" + stale: stale})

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

    def test_in_place_updates_remove_only_files_that_vayun_shipped(self) -> None:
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
        wheel = r"$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources"
        old = ["backend.json", "manifest.json"]
        old.extend(r"os_adapter\windows\.build" + "\\" + name for name in (
            "computer-use-driver.exe", "computer-use-capture.exe",
            "computer-use-child-session.exe", "Interop.NativeUIA.dll"))
        expected.update('Delete "' + wheel + '\\' + path + '"' for path in old)
        expected.update('Delete "$INSTDIR\\bridge\\windows-driver\\' + path + '"' for path in old)
        expected.add(r'Delete "$INSTDIR\bridge\screen-stream-win\vayun-screen-stream.exe"')
        # The only patterns: compiled copies of the modules, and CPython's own programs and libraries. A person's
        # packages are in runtime\Lib and runtime\Scripts, where every path is a full name.
        expected.update(rf'Delete "$INSTDIR\bridge\{pattern}"' for pattern in (
            r"openskydive_bridge\__pycache__\*.cpython-312.pyc", r"runtime\python*.exe", r"runtime\python3*.dll",
            r"runtime\vcruntime140*.dll", r"runtime\DLLs\*.pyd", r"runtime\DLLs\*.dll"))
        self.assertEqual(sum("*" in line for line in expected), 6)
        # pywin32 came with the runtime, and prune_runtime.py kept this program, which starts Python inside itself.
        self.assertIn(("win32", "win32api.pyd"), rules["PYWIN32_NEEDED"])
        self.assertFalse([part for part in rules["PYWIN32_UNUSED"] if part in (("win32",), ("win32", "pythonservice.exe"))])
        expected.add(r'Delete "$INSTDIR\bridge\runtime\Lib\site-packages\win32\pythonservice.exe"')
        speech = runpy.run_path(str(SCRIPTS / "prepare_windows_speech.py"))
        self.assertEqual(len(speech["RETIRED"]), 20)
        self.assertFalse(set(speech["RETIRED"]) & set(speech["RETAINED"]))
        expected.update('Delete "$INSTDIR\\bridge\\runtime\\Lib\\site-packages\\sherpa_onnx\\'
                        + path.replace("/", "\\") + '"' for path in (*speech["RETIRED"], *speech["RETAINED"]))
        self.assertEqual(len(speech["OPENCC"]), 67)
        for path, fingerprint in speech["OPENCC"].items():
            self.assertRegex(path, r"^(opencc|opencc\.libs|opencc-1\.4\.2\.dist-info)/[A-Za-z0-9_./-]+$")
            self.assertNotIn("..", path)
            self.assertRegex(fingerprint, r"^[0-9a-f]{64}$")
            expected.add('Delete "$INSTDIR\\bridge\\runtime\\Lib\\site-packages\\' + path.replace("/", "\\") + '"')
        steps = [line.strip() for line in post.splitlines() if line.strip() and not line.strip().startswith(";")]
        self.assertEqual({line for line in steps if line.startswith("Delete")}, expected)
        # Folders go only when they are empty. Nothing waits for a restart and nothing else happens here.
        folders = (r"windows-driver\os_adapter\windows\.build", r"windows-driver\os_adapter\windows",
                   r"windows-driver\os_adapter", "windows-driver", "screen-stream-win", r"runtime\DLLs",
                   r"openskydive_bridge\__pycache__")
        self.assertEqual([line for line in steps if not line.startswith("Delete")],
                         [rf'RMDir "$INSTDIR\bridge\{folder}"' for folder in folders])
        self.assertEqual(len(steps), len(expected) + len(folders))
        for name in retired:
            self.assertFalse((root / "bridge/openskydive_bridge" / (name + ".py")).exists())
        # No file of the new package is among them.
        shipped = {target for name in ("tauri.conf.json", "tauri.licenses.conf.json", "tauri.mcp-win.conf.json",
                                       "tauri.speech-win.conf.json", "tauri.vision-win.conf.json",
                                       "tauri.speech-libs-win.conf.json") for target in resources(name).values()}
        for path in shipped:
            target = "$INSTDIR\\" + path.replace("/", "\\")
            self.assertFalse([line for line in expected if fnmatch.fnmatch(target, line.split('"')[1])], path)

    def test_the_build_checks_that_they_load_where_they_are_bundled(self) -> None:
        self.assertRegex(CHECK, r"VOICE_MODULES\s*=\s*\(\"websockets\", \"sherpa_onnx\", \"numpy\", \"certifi\", \"opencc\"\)")
        self.assertNotIn("win32", CHECK)


if __name__ == "__main__":
    unittest.main()
