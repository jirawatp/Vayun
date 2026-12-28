"""The Windows runtime bundles what Cloud voice and the Qwen brain import, and the build checks that they load."""

import ast
import importlib
import json
import os
import re
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from types import ModuleType
from unittest.mock import Mock, patch

SCRIPTS = Path(__file__).resolve().parents[1]
WINDOWS_OMITTED = {"running_apps", "voice_models", "x11", "gui_actor_mlx", "doctor",
                   "textedit_save", "shell_ui", "screen_text", "appearance", "color_block", "region_guard",
                   "voice_overlap", "voice_ledger"}
PS1 = (SCRIPTS / "bundle-runtime.ps1").read_text(encoding="utf-8")
CHECK = (SCRIPTS / "check_runtime.py").read_text(encoding="utf-8")


def listed(name: str) -> set[str]:
    text = (SCRIPTS / name).read_text(encoding="utf-8")
    return {line.partition("#")[0].strip().lower() for line in text.splitlines() if line.partition("#")[0].strip()}


def windows_sources():
    """Apply the Windows replacements to the import audit as well as the resource map."""
    bridge = SCRIPTS.parent / "bridge"
    for path in (bridge / "openskydive_bridge").glob("*.py"):
        if path.stem not in WINDOWS_OMITTED:
            yield bridge / "windows" / path.name if path.name in {"pixels.py", "same_control.py", "speech_detect.py", "local_words.py", "voice_decide.py", "voice_numbers.py"} else path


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

    def test_windows_omits_only_replaced_modules_and_foreign_backends(self) -> None:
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
        for path in windows_sources():
            expected["../" + path.relative_to(root).as_posix()] = f"bridge/openskydive_bridge/{path.name}"
        self.assertEqual(windows, expected)
        self.assertEqual(len(set(windows.values()) - {None}), 98)
        for name in ("pixels.py", "same_control.py", "speech_detect.py", "local_words.py", "voice_decide.py", "voice_numbers.py"):
            self.assertTrue((source / name).is_file())
            self.assertNotIn(f"../bridge/openskydive_bridge/{name}", windows)
            self.assertEqual(windows[f"../bridge/windows/{name}"], f"bridge/openskydive_bridge/{name}")
        self.assertEqual(windows["../bridge/openskydive_bridge/pixel_types.py"],
                         "bridge/openskydive_bridge/pixel_types.py")

    def test_both_windows_profiles_package_the_checked_rust_speech_worker(self) -> None:
        config = "tauri.speech-win.conf.json"
        root = SCRIPTS.parent
        overlay = json.loads((root / "src-tauri" / config).read_text(encoding="utf-8"))
        self.assertEqual(overlay["bundle"]["resources"], {
            "../build/speech/release/vayun_speech.dll": "bridge/openskydive_bridge/vayun_speech.dll",
        })
        stage = (SCRIPTS / "build-windows-app.ps1").read_text(encoding="utf-8")
        self.assertIn(f"'--config', 'src-tauri/{config}'", stage.split("if ($WithRuntime)", 1)[0])
        self.assertLess(stage.index("native/speech/Cargo.toml"), stage.index("npm run tauri"))
        for name in ("speech_detect.py", "local_words.py", "voice_decide.py", "voice_numbers.py"):
            self.assertIn(f"'{name}' = 'bridge/windows/{name}'", stage)
        self.assertIn("'vayun_speech.dll' = 'build/speech/release/vayun_speech.dll'", stage)
        installer = (SCRIPTS / "build-exe.ps1").read_text(encoding="utf-8")
        self.assertIn(rf"--config src-tauri\{config}", installer.split("npx tauri bundle", 1)[1])
        self.assertIn('"sherpa-onnx-core==2.0.4"', PS1)
        self.assertIn('"sherpa-onnx==2.0.4"', PS1)
        self.assertIn("speech_detect.check_native()", CHECK)
        self.assertIn('prepare_windows_driver.py" prior-stage --speech', stage)
        self.assertIn('prepare_windows_driver.py" check --speech', stage)

    def test_only_the_full_runtime_bundles_the_detached_speech_pair(self) -> None:
        config = "tauri.speech-libs-win.conf.json"
        speech = runpy.run_path(str(SCRIPTS / "prepare_windows_speech.py"))
        expected = {f"../build/windows-speech/{file}": f"bridge/windows-speech/{file}"
                    for file in speech["RETAINED"]}
        overlay = json.loads((SCRIPTS.parent / "src-tauri" / config).read_text(encoding="utf-8"))
        self.assertEqual(overlay, {"bundle": {"resources": expected}})
        stage = (SCRIPTS / "build-windows-app.ps1").read_text(encoding="utf-8")
        prefix, runtime = stage.split("if ($WithRuntime) {", 1)
        self.assertNotIn(config, prefix)
        self.assertIn(f"'--config', 'src-tauri/{config}'", runtime.split("\n}", 1)[0])
        installer = (SCRIPTS / "build-exe.ps1").read_text(encoding="utf-8")
        self.assertIn(rf"--config src-tauri\{config}", installer.split("npx tauri bundle", 1)[1])
        self.assertIn('--link-mode copy', PS1)
        self.assertIn('find_spec("sherpa_onnx")', CHECK)

    def test_both_release_profiles_and_installer_ship_the_same_rust_vision_library(self) -> None:
        config = "tauri.vision-win.conf.json"
        config_dir = SCRIPTS.parent / "src-tauri"
        overlay = json.loads((config_dir / config).read_text(encoding="utf-8"))
        self.assertEqual(overlay, {"bundle": {"resources": {
            "../build/vision/release/vayun_vision.dll": "bridge/openskydive_bridge/vayun_vision.dll",
        }}})
        for name in ("tauri.conf.json", "tauri.windows.conf.json", "tauri.runtime.conf.json"):
            self.assertNotIn("vayun_vision.dll", (config_dir / name).read_text(encoding="utf-8"))
        stage = (SCRIPTS / "build-windows-app.ps1").read_text(encoding="utf-8")
        self.assertIn(f"'--config', 'src-tauri/{config}'", stage.split("if ($WithRuntime)", 1)[0])
        build = "cargo build --locked --release --manifest-path native/vision/Cargo.toml --target-dir build/vision"
        self.assertEqual(stage.count(build), 1)
        self.assertLess(stage.index(build), stage.index("npm run tauri"))
        self.assertEqual(stage.count("npm run tauri -- build --no-bundle @Options"), 2)
        self.assertIn("'pixel_types.py' = 'bridge/openskydive_bridge/pixel_types.py'", stage)
        self.assertIn("'pixels.py' = 'bridge/windows/pixels.py'", stage)
        self.assertIn("'same_control.py' = 'bridge/windows/same_control.py'", stage)
        self.assertIn("'vayun_vision.dll' = 'build/vision/release/vayun_vision.dll'", stage)
        self.assertIn("Get-FileHash -LiteralPath $StagedFile -Algorithm SHA256", stage)
        installer = (SCRIPTS / "build-exe.ps1").read_text(encoding="utf-8")
        bundle = installer.split("npx tauri bundle", 1)[1].split("if ($LASTEXITCODE)", 1)[0]
        self.assertIn(rf"--config src-tauri\{config}", bundle)
        self.assertIn('$env:VAYUN_CHECK_SCREEN_STREAM = "1"', installer)

    def test_probe_stages_both_windows_adapters_beside_one_library(self) -> None:
        with patch.object(sys, "path", [str(SCRIPTS.parent), *sys.path]):
            from qa import bench_runtime_probe as bench

        with tempfile.TemporaryDirectory() as folder, patch.object(bench, "ROOT", Path(folder)):
            root = Path(folder)
            prefix = "bridge/openskydive_bridge/"
            source = root / prefix
            windows = root / "bridge/windows"
            manifest = root / "src-tauri/tauri.windows.conf.json"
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

    def test_only_the_other_platforms_can_import_an_omitted_module(self) -> None:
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
        for path in windows_sources():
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

    def test_only_the_final_windows_check_loads_the_staged_pixel_library(self) -> None:
        package = ModuleType("openskydive_bridge")
        probe = ModuleType("openskydive_bridge.runtime_probe")
        probe.runtime_problem = lambda load: "reached the agent checks"
        pixels = ModuleType("openskydive_bridge.pixels")
        controls = ModuleType("openskydive_bridge.same_control")
        pixels.check_native = Mock()
        controls.check_native = Mock()
        speech = ModuleType("openskydive_bridge.speech_detect")
        speech.check_native = Mock()
        words = ModuleType("openskydive_bridge.local_words")
        policy = ModuleType("openskydive_bridge.voice_decide")
        numbers = ModuleType("openskydive_bridge.voice_numbers")
        policy.check_native = Mock()
        package.voice_decide, package.voice_numbers = policy, numbers
        package.speech_detect, package.local_words = speech, words
        package.pixels, package.same_control = pixels, controls
        check = str(SCRIPTS / "check_runtime.py")
        flag = "VAYUN_CHECK_SCREEN_STREAM"
        with tempfile.TemporaryDirectory() as folder, patch.dict(
                sys.modules, {module.__name__: module for module in (package, probe, pixels, controls, speech, words, policy, numbers)}):
            root = Path(folder)
            source = root / "openskydive_bridge"
            source.mkdir()
            package.__path__ = [str(source)]
            pixels.__file__ = str(source / "pixels.py")
            controls.__file__ = str(source / "same_control.py")
            speech.__file__ = str(source / "speech_detect.py")
            words.__file__ = str(source / "local_words.py")
            policy.__file__ = str(source / "voice_decide.py")
            numbers.__file__ = str(source / "voice_numbers.py")
            for name in WINDOWS_OMITTED:
                sys.modules.pop(f"openskydive_bridge.{name}", None)
            with patch.object(sys, "prefix", str(root / "runtime")), patch.dict(os.environ, {flag: ""}):
                for platform, value in (("win32", ""), ("linux", "1"), ("darwin", "1"), ("win32", "1")):
                    pixels.check_native.reset_mock()
                    controls.check_native.reset_mock()
                    speech.check_native.reset_mock()
                    policy.check_native.reset_mock()
                    os.environ[flag] = value
                    with patch.object(sys, "platform", platform), self.assertRaisesRegex(SystemExit, "reached"):
                        runpy.run_path(check)
                    for adapter in (pixels, controls, speech, policy):
                        self.assertEqual(adapter.check_native.call_count, int(platform == "win32" and value == "1"))
                with patch.object(sys, "platform", "win32"):
                    for adapter in (pixels, controls, speech, policy):
                        with self.subTest(adapter=adapter.__name__):
                            adapter.check_native.side_effect = RuntimeError("incompatible library")
                            with self.assertRaisesRegex(RuntimeError, "incompatible library"):
                                runpy.run_path(check)
                            adapter.check_native.side_effect = None
                            adapter.check_native.reset_mock()
                            checkout = root / "checkout" / Path(adapter.__file__).name
                            with patch.object(adapter, "__file__", str(checkout)):
                                with self.assertRaisesRegex(SystemExit, "staged bridge"):
                                    runpy.run_path(check)
                            adapter.check_native.assert_not_called()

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
        wheel = r"$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources"
        old = ["backend.json", "manifest.json"]
        old.extend(r"os_adapter\windows\.build" + "\\" + name for name in (
            "computer-use-driver.exe", "computer-use-capture.exe",
            "computer-use-child-session.exe", "Interop.NativeUIA.dll"))
        expected.update('Delete "' + wheel + '\\' + path + '"' for path in old)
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

    def test_unused_windows_store_dependencies_are_pruned_and_audited(self):
        packages = listed("left-out-windows.txt")
        self.assertEqual(packages, {"pymilvus", "pandas", "grpcio"})
        self.assertTrue(packages.isdisjoint(listed("left-out-packages.txt") | listed("left-out-unless-mlx.txt")))
        self.assertIn('left-out-windows.txt"', PS1)
        self.assertIn('-r $leftOut[2] opencc', PS1)
        self.assertIn('check_left_out.py" @leftOut', PS1)
        for path in windows_sources():
            for node in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
                if isinstance(node, ast.ImportFrom):
                    imports = [node.module or ""]
                elif isinstance(node, ast.Import):
                    imports = [alias.name for alias in node.names]
                else:
                    continue
                for name in imports:
                    self.assertNotIn(name.partition(".")[0], {"grpc", "pandas", "pymilvus"}, path)

    def test_windows_runtime_blocks_stale_vector_store_files(self):
        package = ModuleType("openskydive_bridge")
        probe = ModuleType("openskydive_bridge.runtime_probe")
        probe.runtime_problem = lambda load: "reached the agent checks"
        with tempfile.TemporaryDirectory() as tmp, patch.dict(
                sys.modules, {package.__name__: package, probe.__name__: probe}):
            package.__path__ = [tmp]
            runtime = Path(tmp) / "runtime"
            site = runtime / "Lib/site-packages"
            site.mkdir(parents=True)
            path = SCRIPTS / "check_runtime.py"
            with patch.object(sys, "prefix", str(runtime)), patch.object(sys, "platform", "win32"):
                with self.assertRaisesRegex(SystemExit, "reached the agent checks"):
                    runpy.run_path(str(path))
                for name in ("pymilvus", "pandas.libs", "grpcio-1.0.dist-info", "pandas", "grpc"):
                    with self.subTest(name):
                        folder = site / name
                        folder.mkdir()
                        with self.assertRaisesRegex(SystemExit, "Unexpected Windows vector-store dependency"):
                            runpy.run_path(str(path))
                        folder.rmdir()

    def test_opencc_is_reference_only_on_windows(self) -> None:
        self.assertRegex(PS1, r"uv pip uninstall [^\n]+ opencc\n")
        self.assertIn('importlib.util.find_spec("opencc") is not None', CHECK)
        for path in windows_sources():
            self.assertNotRegex(path.read_text(encoding="utf-8"), r"(?m)^\s*(?:import|from) opencc\b", path)


if __name__ == "__main__":
    unittest.main()
