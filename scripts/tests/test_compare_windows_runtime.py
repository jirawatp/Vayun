"""Compare synthetic Windows bundles without starting a packaged application."""

import importlib.util
from hashlib import sha256
import os
from pathlib import Path
import shutil
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[2] / "qa/compare_windows_runtime.py"
spec = importlib.util.spec_from_file_location("compare_windows_runtime", SCRIPT)
comparison = importlib.util.module_from_spec(spec)
with patch.object(sys, "path", sys.path.copy()):
    spec.loader.exec_module(comparison)

MODULES = Path("bridge/openskydive_bridge")
DOCTOR = MODULES / "doctor.py"
PROBE = MODULES / "runtime_probe.py"
SPEECH_DLL = MODULES / "vayun_speech.dll"
SITE = Path("Lib/site-packages")
SHERPA = SITE / "sherpa_onnx"
SPEECH = Path("windows-speech")
SPEECH_KEPT = {
    SHERPA / "lib/onnxruntime.dll": 7,
    SHERPA / "lib/sherpa-onnx-c-api.dll": 11,
    SITE / "sherpa_onnx-2.0.4.dist-info/METADATA": 13,
    SITE / "sherpa_onnx_core-2.0.4.dist-info/METADATA": 17,
}
SHERPA_MODULES = ("__init__", "__main__", "_info", "cli", "display", "keyword_spotter",
                  "offline_recognizer", "online_recognizer", "utils")
SPEECH_RETIRED = (
    *(SHERPA / f"{name}.py" for name in SHERPA_MODULES),
    *(SHERPA / f"__pycache__/{name}.cpython-312.pyc" for name in SHERPA_MODULES),
    SHERPA / "lib/_sherpa_onnx.cp312-win_amd64.pyd", SHERPA / "lib/sherpa-onnx-cxx-api.dll",
)
WHEEL = Path("runtime/Lib/site-packages/computer_use/_resources")
STANDALONE = Path("windows-driver")
DRIVER_BIN = Path("os_adapter/windows/.build")
DRIVER_FILES = (
    Path("backend.json"), Path("manifest.json"), DRIVER_BIN / "computer-use-driver.exe",
    DRIVER_BIN / "computer-use-capture.exe", DRIVER_BIN / "computer-use-child-session.exe",
    DRIVER_BIN / "Interop.NativeUIA.dll",
)


def put(root, relative, size=1):
    file = root / relative
    file.parent.mkdir(exist_ok=True, parents=True)
    file.write_bytes(b"x" * size)


class CompareWindowsRuntime(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        self.before, self.after, self.runtime = root / "old", root / "stage", root / "runtime"
        for app in (self.before, self.after):
            for name in ("vayun.exe", "vayun-mcp.exe", "THIRD_PARTY_LICENSES.txt", "LICENSE", "NOTICE",
                         "bridge/screen-stream-win/helper", "bridge/runtime/core", MODULES / "__init__.py"):
                put(app, name)
        put(self.runtime, "core")
        put(self.before, DOCTOR, 7)
        for name in ("textedit_save.py", "shell_ui.py", "screen_text.py"):
            put(self.before, MODULES / name)
        put(self.before, "unrelated", 42)
        self.addCleanup(comparison.parent_dir.cache_clear)
        if os.name != "nt":
            # Supply only the Windows attributes missing from a POSIX fixture.
            lstat = Path.lstat

            def attributes(path):
                info = lstat(path)
                return SimpleNamespace(st_file_attributes=0, st_mode=info.st_mode, st_size=info.st_size)

            self.enterContext(patch.object(Path, "lstat", attributes))
            self.enterContext(patch.object(comparison, "os", SimpleNamespace(name="nt", path=os.path, walk=os.walk)))

    def compare(self, **kwargs):
        return comparison.compare(self.before, self.after, self.runtime, **kwargs)

    def test_doctor_split_counts_the_new_probe_and_the_removed_entry_point_once(self):
        put(self.after, PROBE, 3)
        for flag in (False, True):
            with self.subTest(before_pruned=flag):
                result = self.compare(before_pruned=flag)
                self.assertEqual(result["counts"], {"retained": 8, "removed": 4, "added": 1})
                self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (18, 11, -7))
                self.assertEqual(result["before_bytes"]["openskydive_bridge"], 11)
                self.assertEqual(result["after_bytes"]["openskydive_bridge"], 4)

    def test_split_accepts_the_installed_108_module_baseline_and_the_106_stage(self):
        put(self.after, PROBE, 3)
        for name in ("x11.py", "gui_actor_mlx.py"):
            put(self.before, MODULES / name)
        intermediate = self.compare(before_pruned=True)
        self.assertEqual(intermediate["counts"], {"retained": 8, "removed": 6, "added": 1})
        for name in ("running_apps.py", "voice_models.py"):
            put(self.before, MODULES / name)
        for name in comparison.WINDOWS_TEST_EXTENSIONS:
            put(self.before, Path("bridge/runtime/DLLs") / name)
        for parts in comparison.WINDOWS_LINK_LIBRARIES:
            put(self.before, Path("bridge/runtime/Lib/site-packages").joinpath(*parts))
        full = self.compare()
        self.assertEqual(full["counts"], {"retained": 8, "removed": 21, "added": 1})
        self.assertEqual(full["change_bytes"], -24)

    def test_split_rejects_mixed_stages_and_stale_baselines(self):
        with self.assertRaisesRegex(ValueError, "exactly one"):
            self.compare()
        put(self.after, DOCTOR)
        put(self.after, PROBE)
        with self.assertRaisesRegex(ValueError, "exactly one"):
            self.compare()
        (self.after / DOCTOR).unlink()
        for extra in (PROBE, MODULES / "x11.py", MODULES / "running_apps.py"):
            with self.subTest(extra=extra):
                put(self.before, extra)
                with self.assertRaisesRegex(ValueError, "baseline"):
                    self.compare()
                (self.before / extra).unlink()
        for name in ("textedit_save.py", "shell_ui.py", "screen_text.py"):
            put(self.after, MODULES / name)
            with self.assertRaisesRegex(ValueError, "Retired resource"):
                self.compare()
            (self.after / MODULES / name).unlink()
        put(self.after, "bridge/runtime/core", 2)
        with self.assertRaisesRegex(ValueError, "Runtime size differs"):
            self.compare()

    def stage_vision(self):
        put(self.after, PROBE, 3)
        for name, size in (("pixels.py", 11), ("appearance.py", 13), ("color_block.py", 17)):
            put(self.before, MODULES / name, size)
        for name, size in (("pixels.py", 19), ("pixel_types.py", 23), ("vayun_vision.dll", 29)):
            put(self.after, MODULES / name, size)

    def test_vision_retains_the_adapter_and_counts_each_replacement_once(self):
        self.stage_vision()
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 9, "removed": 6, "added": 3})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (59, 82, 23))
        self.assertEqual(result["before_bytes"]["openskydive_bridge"], 52)
        self.assertEqual(result["after_bytes"]["openskydive_bridge"], 75)

        # The 101-module reference had already replaced doctor.py.
        for name in ("doctor.py", "textedit_save.py", "shell_ui.py", "screen_text.py"):
            (self.before / MODULES / name).unlink()
        put(self.before, PROBE, 2)
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 10, "removed": 2, "added": 2})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (51, 82, 31))
        self.assertEqual(result["before_bytes"]["openskydive_bridge"], 44)
        put(self.before, DOCTOR)
        with self.assertRaisesRegex(ValueError, "baseline"):
            self.compare()

    def test_previous_vision_helpers_can_still_be_compared_as_retained(self):
        put(self.after, PROBE, 3)
        for app in (self.before, self.after):
            for name in ("pixels.py", "appearance.py", "color_block.py"):
                put(app, MODULES / name, 5)
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 11, "removed": 4, "added": 1})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (33, 26, -7))
        (self.after / MODULES / "appearance.py").unlink()
        with self.assertRaisesRegex(ValueError, "pixel files in staging"):
            self.compare()

    def test_vision_rejects_partial_empty_and_stale_package_files(self):
        self.stage_vision()
        for app, required, stale in (
                (self.before, ("appearance.py", "color_block.py"), ("pixel_types.py", "vayun_vision.dll")),
                (self.after, ("pixel_types.py", "vayun_vision.dll"), ("appearance.py", "color_block.py"))):
            for name in (*required, "pixels.py"):
                with self.subTest(app=app.name, missing=name):
                    path = app / MODULES / name
                    path.unlink()
                    with self.assertRaisesRegex(ValueError, "pixel files"):
                        self.compare()
                    put(app, MODULES / name, 0)
                    with self.assertRaisesRegex(ValueError, "Empty pixel"):
                        self.compare()
                    put(app, MODULES / name)
            for name in stale:
                with self.subTest(app=app.name, stale=name):
                    put(app, MODULES / name)
                    with self.assertRaisesRegex(ValueError, "mixed pixel"):
                        self.compare()
                    (app / MODULES / name).unlink()
        (self.after / PROBE).unlink()
        put(self.after, DOCTOR)
        with self.assertRaisesRegex(ValueError, "pixel files in staging"):
            self.compare()

    def stage_controls(self):
        self.stage_vision()
        put(self.before, MODULES / "same_control.py", 31)
        put(self.before, MODULES / "region_guard.py", 37)
        put(self.after, MODULES / "same_control.py", 41)

    def first_vision_baseline(self):
        for name in ("doctor.py", "textedit_save.py", "shell_ui.py", "screen_text.py",
                     "appearance.py", "color_block.py"):
            (self.before / MODULES / name).unlink()
        put(self.before, PROBE, 2)
        put(self.before, MODULES / "pixel_types.py", 23)
        put(self.before, MODULES / "vayun_vision.dll", 25)

    def test_control_stage_charges_each_retired_helper_to_the_pre_vision_baseline(self):
        self.stage_controls()
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 10, "removed": 7, "added": 3})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (127, 123, -4))
        self.assertEqual(result["before_bytes"]["openskydive_bridge"], 120)
        self.assertEqual(result["after_bytes"]["openskydive_bridge"], 116)

        # A comparison to the original 100-module stage still includes the grid helper.
        put(self.after, MODULES / "region_guard.py", 43)
        prior = self.compare()
        self.assertEqual(prior["counts"], {"retained": 11, "removed": 6, "added": 3})
        self.assertEqual((prior["before_sum"], prior["after_sum"]), (127, 166))
        (self.after / MODULES / "region_guard.py").unlink()
        for name in ("doctor.py", "textedit_save.py", "shell_ui.py", "screen_text.py"):
            (self.before / MODULES / name).unlink()
        put(self.before, PROBE, 2)
        split = self.compare()
        self.assertEqual(split["counts"], {"retained": 11, "removed": 3, "added": 2})
        self.assertEqual((split["before_sum"], split["after_sum"], split["change_bytes"]), (119, 123, 4))

    def test_100_to_99_keeps_both_adapters_and_the_resized_dll(self):
        self.stage_controls()
        self.first_vision_baseline()
        for pruned in (False, True):
            result = self.compare(before_pruned=pruned)
            self.assertEqual(result["counts"], {"retained": 13, "removed": 1})
            self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (137, 123, -14))
            self.assertEqual(result["before_bytes"]["openskydive_bridge"], 130)
            self.assertEqual(result["after_bytes"]["openskydive_bridge"], 116)

    def test_control_stage_rejects_partial_or_stale_files(self):
        self.stage_controls()
        self.first_vision_baseline()
        for app, name in ((self.before, "region_guard.py"), (self.before, "same_control.py"),
                          (self.after, "same_control.py")):
            with self.subTest(app=app.name, name=name):
                (app / MODULES / name).unlink()
                with self.assertRaisesRegex(ValueError, "control files"):
                    self.compare()
                put(app, MODULES / name, 0)
                with self.assertRaisesRegex(ValueError, "Empty control"):
                    self.compare()
                put(app, MODULES / name)
        put(self.after, MODULES / "region_guard.py")
        with self.assertRaisesRegex(ValueError, "stale control"):
            self.compare()
        (self.after / MODULES / "region_guard.py").unlink()
        (self.before / MODULES / "vayun_vision.dll").unlink()
        with self.assertRaisesRegex(ValueError, "pixel files in the baseline"):
            self.compare()

    def drivers(self, before=WHEEL, after=STANDALONE):
        for size, name in enumerate(DRIVER_FILES, start=1):
            put(self.before / "bridge", before / name, size)
            put(self.after / "bridge", after / name, size + 1)
            put(self.runtime.parent, after / name, size + 1)

    def installed_bundle(self):
        self.stage_controls()
        self.drivers()
        for name in ("x11.py", "gui_actor_mlx.py", "running_apps.py", "voice_models.py"):
            put(self.before, MODULES / name)
        for name in comparison.WINDOWS_TEST_EXTENSIONS:
            put(self.before, Path("bridge/runtime/DLLs") / name)
        for parts in comparison.WINDOWS_LINK_LIBRARIES:
            put(self.before, Path("bridge/runtime/Lib/site-packages").joinpath(*parts))

    def test_standalone_driver_against_the_installed_bundle(self):
        self.installed_bundle()
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 16, "removed": 24, "added": 3})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (165, 150, -15))
        self.assertEqual(result["before_bytes"]["runtime"], 35)
        self.assertNotIn("windows-driver", result["before_bytes"])
        self.assertEqual(result["after_bytes"]["runtime"], 1)
        self.assertEqual(result["after_bytes"]["windows-driver"], 27)

    def speech(self, *, before_native=False, after_native=True):
        for app, native, size in ((self.before, before_native, 3), (self.after, after_native, 7)):
            put(app, MODULES / "speech_detect.py", size)
            put(app, MODULES / "local_words.py", size + 2)
            put(app, MODULES / "voice_decide.py", 5)
            put(app, MODULES / "voice_numbers.py", 3)
            if native:
                put(app, SPEECH_DLL, 29 if app == self.before else 31)
            else:
                put(app, MODULES / "voice_overlap.py", 11)
        for root, native in ((self.before / "bridge/runtime", before_native),
                             (self.after / "bridge/runtime", after_native), (self.runtime, after_native)):
            for name, size in SPEECH_KEPT.items():
                put(root, name, size)
            if not native:
                for size, name in enumerate(SPEECH_RETIRED, start=1):
                    put(root, name, size)

    def test_native_speech_against_installed_counts_twenty_runtime_files_and_overlap(self):
        self.installed_bundle()
        self.speech()
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 24, "removed": 45, "added": 4})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (450, 253, -197))
        self.assertEqual(result["before_bytes"]["runtime"], 35 + 48 + 210)
        self.assertEqual(result["after_bytes"]["runtime"], 1 + 48)
        self.assertEqual(result["after_bytes"]["openskydive_bridge"], 116 + 16 + 8 + 31)

    def milvus(self, *roots):
        # A small synthetic inventory exercises the production name and
        # zero-marker check without copying any real wheels into the tests.
        files = {
            "pymilvus/__init__.py": 1, "pymilvus/orm/schema.py": 2,
            "pymilvus-2.6.9.dist-info/METADATA": 3,
            "grpc/_cython/cygrpc.pyd": 4, "grpcio-1.86.1.dist-info/RECORD": 5,
            "pandas/__pycache__/module.pyc": 6, "pandas.libs/native.dll": 7,
            "pandas-3.1.2.dist-info/METADATA": 8, "pandas-3.1.2.dist-info/REQUESTED": 0,
        }
        inventory = "\n".join(sorted(name + ("1" if size else "0") for name, size in files.items()))
        self.enterContext(patch.object(comparison, "MILVUS_LAYOUT", (9, sha256(inventory.encode()).hexdigest())))
        for root in roots:
            for name, size in files.items():
                put(root, SITE / name, size)

    def test_removing_milvus_counts_all_three_wheels_once_and_ignores_unrelated_packages(self):
        put(self.after, PROBE, 3)
        reference = self.compare()
        previous = self.before / "bridge/runtime"
        put(previous, SITE / "pandas_extra/personal", 42)
        self.assertEqual(self.compare(), reference)
        self.milvus(previous)
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 8, "removed": 13, "added": 1})
        self.assertEqual(result["before_bytes"]["runtime"], 37)
        self.assertEqual(result["after_bytes"], reference["after_bytes"])
        self.assertEqual(result["change_bytes"], reference["change_bytes"] - 36)

    def test_milvus_unchanged_uses_normal_walk_and_rejects_staged_size_drift(self):
        put(self.after, PROBE, 3)
        previous, staged = self.before / "bridge/runtime", self.after / "bridge/runtime"
        self.milvus(previous, staged, self.runtime)
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 17, "removed": 4, "added": 1})
        self.assertEqual((result["before_sum"], result["after_sum"]), (54, 47))
        put(staged, SITE / "pandas.libs/native.dll", 99)
        with self.assertRaisesRegex(ValueError, "Milvus package input"):
            self.compare()

    def test_milvus_rejects_complete_stale_stage_and_reintroduction(self):
        put(self.after, PROBE, 3)
        staged = self.after / "bridge/runtime"
        self.milvus(staged)
        with self.assertRaisesRegex(ValueError, "Milvus package input"):
            self.compare()
        self.milvus(self.runtime)
        with self.assertRaisesRegex(ValueError, "Milvus package input"):
            self.compare()

    def test_milvus_rejects_partial_baseline_and_stale_stage_or_input(self):
        put(self.after, PROBE, 3)
        previous, staged = self.before / "bridge/runtime", self.after / "bridge/runtime"
        self.milvus(previous)
        missing = previous / SITE / "pymilvus/orm/schema.py"
        for size in (None, 0):
            missing.unlink()
            if size == 0:
                missing.touch()
            with self.assertRaisesRegex(ValueError, "Milvus package files"):
                self.compare()
            put(previous, SITE / "pymilvus/orm/schema.py", 2)
        for root in (staged, self.runtime):
            for name in (*comparison.MILVUS_ROOTS, "grpcio-0.9.dist-info", "pandas.py"):
                with self.subTest(root=root, name=name):
                    put(root, SITE / name)
                    with self.assertRaisesRegex(ValueError, "Milvus package roots"):
                        self.compare()
                    (root / SITE / name).unlink()

    def test_milvus_does_not_follow_reparse_points(self):
        put(self.after, PROBE, 3)
        previous, staged = self.before / "bridge/runtime", self.after / "bridge/runtime"
        self.milvus(previous, staged, self.runtime)
        lstat = Path.lstat
        for root in (previous, staged, self.runtime):
            for name in ("pandas.libs", "grpc/_cython", "pymilvus-2.6.9.dist-info/METADATA"):
                def redirected(path):
                    info = lstat(path)
                    if path == root / SITE / name:
                        return SimpleNamespace(st_file_attributes=comparison.stat.FILE_ATTRIBUTE_REPARSE_POINT,
                                               st_mode=info.st_mode, st_size=info.st_size)
                    return info

                with self.subTest(root=root, name=name), patch.object(Path, "lstat", redirected):
                    with self.assertRaisesRegex(ValueError, "[Rr]edirected"):
                        self.compare()

    def test_opencc_transition_counts_every_retired_file_once_and_rejects_mixed_trees(self):
        put(self.after, PROBE, 3)
        self.speech(before_native=True)
        reference = self.compare()
        previous, staged = self.before / "bridge/runtime", self.after / "bridge/runtime"
        for root in previous, staged, self.runtime:
            for name, fingerprint in comparison.OPENCC.items():
                put(root, SITE / name, 0 if fingerprint == sha256(b"").hexdigest() else 1)
        retained = self.compare()
        self.assertEqual(retained["change_bytes"], reference["change_bytes"])
        self.assertEqual(retained["counts"]["retained"], reference["counts"]["retained"] + 67)
        for name in comparison.OPENCC:
            (self.runtime / SITE / name).unlink()
        with self.assertRaisesRegex(ValueError, "OpenCC"):
            self.compare()
        for name in comparison.OPENCC:
            (staged / SITE / name).unlink()
        removed = self.compare()
        self.assertEqual(removed["counts"]["removed"], reference["counts"]["removed"] + 67)
        self.assertEqual(removed["before_sum"], reference["before_sum"] + 64)
        self.assertEqual(removed["after_sum"], reference["after_sum"])
        (previous / SITE / "opencc/py.typed").unlink()
        with self.assertRaisesRegex(ValueError, "Incomplete OpenCC"):
            self.compare()

    def detach(self, *runtimes):
        for runtime in runtimes:
            for name, size in SPEECH_KEPT.items():
                if name.suffix == ".dll":
                    put(runtime.parent / SPEECH, name.relative_to(SHERPA), size)
                    (runtime / name).unlink()

    def test_standalone_speech_from_installed_keeps_both_dlls_once_alongside_the_driver(self):
        self.installed_bundle()
        self.speech()
        self.detach(self.after / "bridge/runtime", self.runtime)
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 24, "removed": 45, "added": 4})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (450, 253, -197))
        self.assertEqual(result["before_bytes"]["runtime"], 35 + 48 + 210)
        self.assertNotIn("windows-speech", result["before_bytes"])
        self.assertEqual(result["after_bytes"]["runtime"], 1 + 30)
        self.assertEqual(result["after_bytes"]["windows-speech"], 18)
        self.assertEqual(result["after_bytes"]["windows-driver"], 27)

    def test_native_speech_migration_and_rebuild_move_only_the_dll_bytes(self):
        put(self.after, PROBE, 3)
        self.speech(before_native=True)
        reference = self.compare()
        self.detach(self.after / "bridge/runtime", self.runtime)
        detached = self.compare()
        self.assertEqual(detached["before_bytes"], reference["before_bytes"])
        self.assertEqual(detached["after_bytes"]["runtime"], 31)
        self.assertEqual(detached["after_bytes"]["windows-speech"], 18)
        self.detach(self.before / "bridge/runtime")
        rebuilt = self.compare()
        self.assertEqual(rebuilt["after_bytes"], detached["after_bytes"])
        self.assertEqual(rebuilt["before_bytes"]["runtime"], 31)
        self.assertEqual(rebuilt["before_bytes"]["windows-speech"], 18)
        for result in (detached, rebuilt):
            self.assertEqual(result["counts"], {"retained": 17, "removed": 4, "added": 1})
            self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (111, 114, 3))

    def test_standalone_speech_requires_a_complete_matching_pair_and_metadata_at_all_locations(self):
        put(self.after, PROBE, 3)
        self.speech(before_native=True)
        roots = self.before / "bridge/runtime", self.after / "bridge/runtime", self.runtime
        self.detach(*roots)
        for runtime in roots:
            for name, size in SPEECH_KEPT.items():
                dll = name.suffix == ".dll"
                path = runtime.parent / SPEECH / name.relative_to(SHERPA) if dll else runtime / name
                with self.subTest(path=path):
                    path.unlink()
                    with self.assertRaisesRegex(ValueError, "speech"):
                        self.compare()
                    path.touch()
                    with self.assertRaisesRegex(ValueError, "Empty speech"):
                        self.compare()
                    if dll:
                        path.write_bytes(b"y" * size)
                        with self.assertRaisesRegex(ValueError, "speech content differs"):
                            self.compare()
                    path.write_bytes(b"x" * size)

    def test_standalone_speech_rejects_stale_unexpected_and_redirected_files(self):
        put(self.after, PROBE, 3)
        self.speech(before_native=True)
        roots = self.before / "bridge/runtime", self.after / "bridge/runtime", self.runtime
        self.detach(*roots)
        lstat = Path.lstat
        for runtime in roots:
            folder = runtime.parent / SPEECH
            for path in (runtime / SHERPA / "lib/onnxruntime.dll", runtime / SPEECH_RETIRED[0],
                         runtime / SHERPA / "lib/unknown.pyd", folder / "extra.py", folder / "lib/extra.dll"):
                with self.subTest(path=path):
                    put(path.parent, path.name)
                    with self.assertRaisesRegex(ValueError, "speech"):
                        self.compare()
                    path.unlink()
            for path in (folder, folder / "lib", folder / "lib/onnxruntime.dll", runtime / SHERPA / "lib"):
                def redirected(item):
                    info = lstat(item)
                    if item == path:
                        return SimpleNamespace(st_file_attributes=comparison.stat.FILE_ATTRIBUTE_REPARSE_POINT,
                                               st_mode=info.st_mode, st_size=info.st_size)
                    return info

                with self.subTest(path=path), patch.object(Path, "lstat", redirected):
                    with self.assertRaisesRegex(ValueError, "[Rr]edirected"):
                        self.compare()

    def test_standalone_speech_rejects_downgrade_and_different_source_layout(self):
        put(self.after, PROBE, 3)
        self.speech(before_native=True)
        self.detach(self.before / "bridge/runtime")
        with self.assertRaisesRegex(ValueError, "speech downgrade"):
            self.compare()
        self.detach(self.after / "bridge/runtime")
        with self.assertRaisesRegex(ValueError, "speech package input"):
            self.compare()
        self.detach(self.runtime)
        put(self.before, MODULES / "voice_overlap.py", 11)
        with self.assertRaisesRegex(ValueError, "speech baseline"):
            self.compare()

    def test_unchanged_speech_layouts_never_charge_a_second_migration(self):
        put(self.after, PROBE, 3)
        self.speech(after_native=False)
        legacy = self.compare()
        self.assertEqual(legacy["counts"], {"retained": 37, "removed": 4, "added": 1})
        self.assertEqual((legacy["before_sum"], legacy["after_sum"]), (303, 304))
        for app in (self.before, self.after):
            (app / MODULES / "voice_overlap.py").unlink()
        for root in (self.before / "bridge/runtime", self.after / "bridge/runtime", self.runtime):
            for name in SPEECH_RETIRED:
                (root / name).unlink()
        self.speech(before_native=True)
        native = self.compare()
        self.assertEqual(native["counts"], {"retained": 17, "removed": 4, "added": 1})
        self.assertEqual((native["before_sum"], native["after_sum"]), (111, 114))
        self.speech(before_native=True, after_native=False)
        (self.after / SPEECH_DLL).unlink()
        with self.assertRaisesRegex(ValueError, "speech"):
            self.compare()

    def test_native_speech_upgrade_counts_only_overlap_and_rejects_a_stale_copy(self):
        put(self.after, PROBE, 3)
        self.speech(before_native=True)
        put(self.before, MODULES / "voice_overlap.py", 11)
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 17, "removed": 5, "added": 1})
        self.assertEqual((result["before_sum"], result["after_sum"]), (122, 114))
        put(self.after, MODULES / "voice_overlap.py", 11)
        with self.assertRaisesRegex(ValueError, "speech"):
            self.compare()

    def test_no_speech_fixtures_remain_valid_only_if_all_three_locations_agree(self):
        put(self.after, PROBE, 3)
        self.assertEqual(self.compare()["counts"], {"retained": 8, "removed": 4, "added": 1})
        for root, name in ((self.before, MODULES / "local_words.py"), (self.after, SPEECH_DLL),
                           (self.before, MODULES / "voice_overlap.py"),
                           (self.runtime, SHERPA / "lib/onnxruntime.dll")):
            with self.subTest(root=root, name=name):
                put(root, name)
                with self.assertRaisesRegex(ValueError, "speech"):
                    self.compare()
                (root / name).unlink()

    def test_speech_needs_both_adapters_and_a_complete_nonempty_payload(self):
        put(self.after, PROBE, 3)
        self.speech()
        required = [app / MODULES / name for app in (self.before, self.after)
                    for name in ("speech_detect.py", "local_words.py", "voice_decide.py", "voice_numbers.py")]
        required.extend((self.before / MODULES / "voice_overlap.py", self.after / SPEECH_DLL))
        for root in (self.before / "bridge/runtime", self.after / "bridge/runtime", self.runtime):
            required.extend(root / name for name in SPEECH_KEPT)
        required.extend(self.before / "bridge/runtime" / name for name in SPEECH_RETIRED)
        for path in required:
            with self.subTest(path=path):
                size = path.stat().st_size
                path.unlink()
                with self.assertRaisesRegex(ValueError, "speech"):
                    self.compare()
                path.touch()
                with self.assertRaisesRegex(ValueError, "Empty speech"):
                    self.compare()
                path.write_bytes(b"x" * size)

    def test_native_speech_rejects_mixed_inputs_and_stale_files(self):
        put(self.after, PROBE, 3)
        self.speech()
        for root in (self.after / "bridge/runtime", self.runtime):
            for name in (SPEECH_RETIRED[0], SPEECH_RETIRED[9], *SPEECH_RETIRED[-2:]):
                with self.subTest(root=root, name=name):
                    put(root, name)
                    with self.assertRaisesRegex(ValueError, "speech"):
                        self.compare()
                    (root / name).unlink()
        put(self.runtime, SHERPA / "lib/onnxruntime.dll", 999)
        with self.assertRaisesRegex(ValueError, "differs from package input"):
            self.compare()

    def test_99_module_stages_match_all_six_driver_files_once(self):
        self.stage_controls()
        self.first_vision_baseline()
        (self.before / MODULES / "region_guard.py").unlink()
        for old, new in ((WHEEL, WHEEL), (WHEEL, STANDALONE), (STANDALONE, STANDALONE)):
            with self.subTest(old=old, new=new):
                self.drivers(old, new)
                result = self.compare()
                self.assertEqual(result["counts"], {"retained": 19})
                self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (121, 150, 29))
                for areas, layout, size in ((result["before_bytes"], old, 21), (result["after_bytes"], new, 27)):
                    self.assertEqual(areas["runtime"], 1 + (size if layout == WHEEL else 0))
                    self.assertEqual(areas.get("windows-driver", 0), size if layout == STANDALONE else 0)
                for root, folder in ((self.before / "bridge", old), (self.after / "bridge", new),
                                     (self.runtime.parent, new)):
                    for name in DRIVER_FILES:
                        (root / folder / name).unlink()
                    for path in (DRIVER_BIN, DRIVER_BIN.parent, DRIVER_BIN.parent.parent, Path()):
                        (root / folder / path).rmdir()

    def test_driver_rejects_missing_empty_unknown_and_duplicate_resources(self):
        self.stage_controls()
        self.drivers()
        for root, folder in ((self.before / "bridge", WHEEL), (self.after / "bridge", STANDALONE),
                             (self.runtime.parent, STANDALONE)):
            with self.subTest(root=root):
                for name in DRIVER_FILES:
                    path = root / folder / name
                    size = path.stat().st_size
                    path.unlink()
                    with self.assertRaisesRegex(ValueError, "Incomplete"):
                        self.compare()
                    put(root, folder / name, 0)
                    with self.assertRaisesRegex(ValueError, "Empty Windows driver"):
                        self.compare()
                    put(root, folder / name, size)
                for unexpected in ("backend-status.json", DRIVER_BIN / "other.dll"):
                    put(root, folder / unexpected)
                    with self.assertRaisesRegex(ValueError, "unexpected"):
                        self.compare()
                    (root / folder / unexpected).unlink()
                other = STANDALONE if folder == WHEEL else WHEEL
                put(root, other / "backend.json")
                with self.assertRaisesRegex(ValueError, "Duplicate Windows driver"):
                    self.compare()
                (root / other / "backend.json").unlink()
                (root / other).rmdir()

    def test_installed_driver_ignores_only_known_cache_directories_without_descending(self):
        self.stage_controls()
        self.drivers()
        expected = self.compare()
        driver = self.before / "bridge" / WHEEL / DRIVER_BIN
        for name in ("%SystemDrive%", "NVIDIA Corporation"):
            put(driver / name, "nested/cache.bin", 300)
        iterdir = Path.iterdir

        def bounded(path):
            if driver in path.parents:
                self.fail("Visited an installed cache")
            return iterdir(path)

        with patch.object(Path, "iterdir", bounded):
            self.assertEqual(self.compare(), expected)
        for stray in (driver / "NVIDIA", driver.parent / "%SystemDrive%"):
            stray.mkdir()
            with self.assertRaisesRegex(ValueError, "unexpected"):
                self.compare()
            stray.rmdir()

    def test_installed_driver_never_accepts_files_or_redirects_as_caches(self):
        self.stage_controls()
        self.drivers()
        driver = self.before / "bridge" / WHEEL / DRIVER_BIN
        lstat = Path.lstat
        for name in ("%SystemDrive%", "NVIDIA Corporation"):
            entry = driver / name
            put(driver, name)
            with self.assertRaisesRegex(ValueError, "cache directory"):
                self.compare()
            entry.unlink()
            entry.mkdir()

            def redirected(item):
                info = lstat(item)
                if item == entry:
                    return SimpleNamespace(st_file_attributes=comparison.stat.FILE_ATTRIBUTE_REPARSE_POINT,
                                           st_mode=info.st_mode)
                return info

            with patch.object(Path, "lstat", redirected), self.assertRaisesRegex(ValueError, "cache directory"):
                self.compare()

    def test_installed_upgrade_allows_only_retired_wheel_prefixes_and_leaf_caches(self):
        self.stage_controls()
        self.first_vision_baseline()
        (self.before / MODULES / "region_guard.py").unlink()
        self.drivers(before=STANDALONE)
        expected = self.compare()
        bridge = self.before / "bridge"
        old = bridge / WHEEL
        for prefix in (Path(), DRIVER_BIN.parent.parent, DRIVER_BIN.parent, DRIVER_BIN):
            (old / prefix).mkdir(parents=True)
            self.assertEqual(self.compare(), expected)
        for root in (old, bridge / STANDALONE):
            for name in ("%SystemDrive%", "NVIDIA Corporation"):
                put(root / DRIVER_BIN / name, "cache/data", 222)
        self.assertEqual(self.compare(), expected)
        for stale in (*DRIVER_FILES, DRIVER_BIN / "unexpected", DRIVER_BIN.parent / "%SystemDrive%"):
            put(old, stale)
            with self.assertRaisesRegex(ValueError, "Duplicate Windows driver"):
                self.compare()
            (old / stale).unlink()
        (bridge / STANDALONE / "manifest.json").unlink()
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            self.compare()

    def test_release_and_package_inputs_cannot_contain_caches_or_an_empty_old_layout(self):
        self.stage_controls()
        self.drivers()
        for base in (self.after / "bridge", self.runtime.parent):
            for name in ("%SystemDrive%", "NVIDIA Corporation"):
                cache = base / STANDALONE / DRIVER_BIN / name
                cache.mkdir()
                with self.assertRaisesRegex(ValueError, "unexpected"):
                    self.compare()
                cache.rmdir()
            (base / WHEEL).mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, "Duplicate Windows driver"):
                self.compare()
            (base / WHEEL).rmdir()

    def test_driver_input_size_and_redirect_guards(self):
        self.stage_controls()
        self.drivers()
        lstat = Path.lstat
        for path in (self.runtime.parent / STANDALONE, self.before / "bridge" / WHEEL / "os_adapter",
                     self.after / "bridge" / STANDALONE / DRIVER_BIN / "computer-use-driver.exe"):
            def redirected(item):
                info = lstat(item)
                if item == path:
                    return SimpleNamespace(st_file_attributes=comparison.stat.FILE_ATTRIBUTE_REPARSE_POINT,
                                           st_mode=info.st_mode, st_size=info.st_size)
                return info

            with self.subTest(path=path), patch.object(Path, "lstat", redirected):
                with self.assertRaisesRegex(ValueError, "[Rr]edirected"):
                    self.compare()
        put(self.runtime.parent, STANDALONE / "manifest.json", 23)
        with self.assertRaisesRegex(ValueError, "differs from package input"):
            self.compare()

    def native(self, root, *, driver=False):
        shutil.rmtree(root)
        for name in ("vayun.exe", "vayun-mcp.exe", "THIRD_PARTY_LICENSES.txt", "LICENSE", "NOTICE"):
            put(root, name, 2)
        for size, name in enumerate(("providers.json", "vayun_speech.dll", "vayun_vision.dll"), 3):
            put(root, MODULES / name, size)
        for name, size in (("onnxruntime.dll", 7), ("sherpa-onnx-c-api.dll", 11)):
            put(root, Path("bridge/windows-speech/lib") / name, size)
        if driver:
            put(root, "bridge/screen-stream-win/vayun-screen-stream.exe", 5)
            for name in DRIVER_FILES:
                put(root, Path("bridge/windows-driver") / name, 5)

    def test_a_native_package_is_measured_against_both_older_shapes(self):
        self.native(self.after)
        self.native(self.before)
        shutil.rmtree(self.runtime)  # two native packages have no runtime input
        same = self.compare()
        self.assertEqual((same["counts"], same["change_bytes"], same["after_sum"]),
                         ({"retained": 10, "removed": 0, "added": 0}, 0, 40))
        self.native(self.before, driver=True)
        result = self.compare()
        self.assertEqual(result["counts"], {"retained": 10, "removed": 7, "added": 0})
        self.assertEqual((result["before_sum"], result["after_sum"], result["change_bytes"]), (75, 40, -35))
        self.assertEqual(result["before_bytes"]["windows-driver"], 30)
        self.assertNotIn("windows-driver", result["after_bytes"])

    def test_a_native_package_is_measured_against_a_package_with_an_interpreter(self):
        for detached in (False, True):
            with self.subTest(detached=detached):
                self.setUp()
                put(self.before, MODULES / "providers.json", 4)
                put(self.before, MODULES / "vayun_speech.dll", 4)
                put(self.before, MODULES / "vayun_vision.dll", 4)
                put(self.before, "bridge/screen-stream-win/vayun-screen-stream.exe", 5)
                driver = STANDALONE if detached else WHEEL
                for name in DRIVER_FILES:
                    put(self.before / "bridge" / driver, name, 5)
                    if not detached:
                        put(self.runtime.parent / WHEEL, name, 5)
                for name, size in SPEECH_KEPT.items():
                    if detached and name.suffix == ".dll":
                        put(self.before / "bridge/windows-speech/lib", name.name, size)
                        continue
                    put(self.before / "bridge/runtime", name, size)
                    put(self.runtime, name, size)
                # What a person added is not part of any package.
                put(self.before / "bridge/runtime", SITE / "torch/__init__.py", 1000)
                put(self.before, MODULES / "my_notes.py", 1000)
                self.native(self.after)
                result = self.compare()
                # Removed: five modules, the stream helper, the driver, and runtime/core with two metadata files.
                self.assertEqual(result["counts"], {"retained": 10, "removed": 15, "added": 0})
                self.assertEqual((result["before_sum"], result["after_sum"]), (5 + 12 + 11 + 5 + 30 + 1 + 48, 40))
                speech = result["before_bytes"]["windows-speech"]
                self.assertEqual(speech, 18 if detached else 0)
                (self.before / "bridge/runtime/core").unlink()
                with self.assertRaisesRegex(ValueError, "not the input of the previous package"):
                    self.compare()

    def test_a_native_package_with_a_driver_a_module_or_a_gap_is_refused(self):
        self.native(self.before, driver=True)
        for extra in ("bridge/windows-driver/backend.json", "bridge/runtime/python.exe", "bridge/screen-stream-win/helper",
                      "bridge/openskydive_bridge/vayun_speech.pyd"):
            with self.subTest(extra=extra):
                self.native(self.after)
                put(self.after, extra)
                with self.assertRaisesRegex(ValueError, "unexpected native package"):
                    self.compare()
        self.native(self.after)
        (self.after / MODULES / "providers.json").unlink()
        with self.assertRaisesRegex(ValueError, "unexpected native package"):
            self.compare()
        self.native(self.after)
        put(self.after, MODULES / "vayun_vision.dll", 0)
        with self.assertRaisesRegex(ValueError, "Empty native"):
            self.compare()
        self.native(self.after)
        put(self.after, "bridge/windows-speech/lib/onnxruntime.dll", 8)
        with self.assertRaisesRegex(ValueError, "speech content differs"):
            self.compare()
        self.native(self.after)
        put(self.after, MODULES / "session.py")  # a module makes it a package with an interpreter
        with self.assertRaisesRegex(ValueError, "exactly one of doctor.py or runtime_probe.py"):
            self.compare()
        self.native(self.after)
        (self.before / "bridge/windows-driver/manifest.json").unlink()
        with self.assertRaisesRegex(ValueError, "native baseline"):
            self.compare()

    def test_pre_split_comparisons_keep_both_previous_baselines(self):
        put(self.after, DOCTOR, 7)
        for name in ("x11.py", "gui_actor_mlx.py"):
            put(self.before, MODULES / name)
        pruned = self.compare(before_pruned=True)
        self.assertEqual(pruned["counts"], {"retained": 9, "removed": 2})
        self.assertEqual(pruned["change_bytes"], -2)
        for name in ("running_apps.py", "voice_models.py"):
            put(self.before, MODULES / name)
        for name in comparison.WINDOWS_TEST_EXTENSIONS:
            put(self.before, Path("bridge/runtime/DLLs") / name)
        for parts in comparison.WINDOWS_LINK_LIBRARIES:
            put(self.before, Path("bridge/runtime/Lib/site-packages").joinpath(*parts))
        full = self.compare()
        self.assertEqual(full["counts"], {"retained": 9, "removed": 17})
        self.assertEqual(full["change_bytes"], -17)
