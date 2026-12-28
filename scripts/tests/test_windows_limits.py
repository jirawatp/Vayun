"""Exercise the resource limits without allocating a large buffer or running a load test."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import test_windows


class WindowsRunner(unittest.TestCase):
    def test_call_profile_uses_existing_binaries_and_stays_out_of_all(self):
        command = test_windows.call_command("prior build.exe", "candidate.exe")
        self.assertEqual(command[1:], ["-I", "-B", "qa/profile_mcp_calls.py", "prior build.exe", "candidate.exe"])
        profiled = test_windows.call_command("prior build.exe", "candidate.exe", instrumented=True)
        self.assertEqual(profiled, [*command, "--instrumented"])
        self.assertTrue((test_windows.ROOT / command[3]).is_file())
        self.assertNotIn("calls", test_windows.suites())

    def test_powershell_from_the_store_is_refused_because_it_leaves_the_job(self):
        command = ["pwsh", "-NoProfile", "-NonInteractive", "-File", "scripts/build-windows-app.ps1"]
        for path in (r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\pwsh.exe",
                     r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.7.1.0_x64__8wekyb3d8bbwe\pwsh.exe"):
            with patch.object(test_windows.shutil, "which", return_value=path):
                with self.assertRaisesRegex(SystemExit, "Microsoft Store"):
                    test_windows.stays_in_job(command)
                test_windows.stays_in_job(["cargo", "test"])
        for path in (r"C:\Program Files\PowerShell\7\pwsh.exe", None):
            with patch.object(test_windows.shutil, "which", return_value=path):
                test_windows.stays_in_job(command)

    def test_native_stage_is_explicit_and_builds_without_installing_or_opening_the_app(self):
        self.assertNotIn("native-stage", test_windows.suites())
        self.assertEqual(list(test_windows.native_stage_commands()), [
            ["pwsh", "-NoProfile", "-NonInteractive", "-File",
             "scripts/build-windows-native-runtime.ps1", "-UseReleaseCache"]
        ])

    def test_building_the_profiler_never_starts_an_mcp_client(self):
        self.assertNotIn("profiler-build", test_windows.suites())
        commands = list(test_windows.profiler_build_commands())
        self.assertEqual(len(commands), 1)
        self.assertEqual(commands[0][-2:], ["scripts/build-windows-mcp.ps1", "-Profiler"])

    def test_release_sample_uses_the_desktop_executable_and_one_pacer(self):
        self.assertNotIn("release-sample", test_windows.suites())
        commands = list(test_windows.release_sample_commands())
        self.assertEqual(len(commands), 1)
        self.assertEqual(commands[0][-4:], ["qa/profile_mcp_release.py", "src-tauri/target/release/vayun.exe",
                                             "--through", "drive"])
        self.assertTrue((test_windows.ROOT / commands[0][3]).is_file())

    def test_default_mcp_builds_run_only_the_paced_scenarios(self):
        for mode in ("handoff", "drive", "decision"):
            self.assertNotIn(mode, test_windows.suites())
            build, sample = test_windows.native_commands(mode)
            self.assertEqual(build[-2:], ["-File", "scripts/build-windows-app.ps1"])
            self.assertEqual(sample, next(test_windows.release_sample_commands(mode)))
        test, lint, build, sample = test_windows.native_commands("decision", launcher=True)
        self.assertEqual(test[:2], ["cargo", "test"])
        self.assertIn("--test-threads=1", test)
        self.assertEqual(lint[:2], ["cargo", "clippy"])
        for command in (test, lint):
            self.assertEqual(command[command.index("--features") + 1], "mcp-launcher")
        self.assertEqual(build[-1], "scripts/build-windows-mcp.ps1")
        self.assertEqual(sample, next(test_windows.release_sample_commands("decision", launcher=True)))

    def test_stress_runs_keep_all_native_wire_and_comparison_checks(self):
        modes = ("handoff", "drive", "decision")
        for size, mode in enumerate(modes, 1):
            for launcher in (True, False):
                commands = list(test_windows.native_commands(mode, launcher=launcher, stress=True))
                tasks = commands[3 if launcher else 1:]
                self.assertEqual(len(tasks), 3 * size)
                exe = "src-tauri/target/release/" + ("vayun-mcp.exe" if launcher else "vayun.exe")
                for i, group in enumerate(modes[:size]):
                    flags = ["--native"] if group == "handoff" else []
                    self.assertEqual(tasks[i][3:], [f"qa/check_mcp_{group}.py", exe, *flags])
                    self.assertEqual(tasks[size+i][3:], [f"qa/bench_mcp_{group}.py", exe, "--native"])
                    self.assertEqual(tasks[-1-i][3:], [f"qa/compare_mcp_{group}.py"])
                for command in tasks:
                    self.assertTrue((test_windows.ROOT / command[3]).is_file())

    def test_non_live_suites_limit_parallelism(self):
        commands = test_windows.suites()
        self.assertIn("--maxWorkers=1", commands["ui"][1])
        self.assertIn("--test-threads=1", commands["rust"][0])
        vision = [command for command in commands["rust"] if "native/vision/Cargo.toml" in command]
        self.assertEqual([command[:2] for command in vision], [["cargo", "test"], ["cargo", "clippy"]])
        self.assertIn("--test-threads=1", vision[0])
        self.assertTrue(all("--locked" in command for command in vision))
        self.assertIn("not live", commands["bridge"][0])
        for command in commands["rust-native"]:
            self.assertEqual(command[command.index("--features") + 1], "native-runtime")
        self.assertIn("--test-threads=1", commands["rust-native"][0])

    def test_low_headroom_stops_the_job_before_the_next_child(self):
        self.assertIsNone(test_windows.pressure(8192, 10000, 64000))
        self.assertIn("physical", test_windows.pressure(1024, 10000, 64000))
        self.assertIn("commit", test_windows.pressure(8192, 62000, 64000))

    def test_limits_are_bounded_even_for_long_hung_commands(self):
        self.assertLessEqual(test_windows.CPU_PERCENT, 10)
        self.assertLessEqual(test_windows.MEMORY_MIB, 1920)
        self.assertLessEqual(test_windows.MAX_PROCESSES, 32)
        self.assertLessEqual(test_windows.MAX_SECONDS, 900)

    @unittest.skipUnless(sys.platform == "win32", "Windows performance counters")
    def test_low_memory_preflight_never_launches_or_records_the_command(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(test_windows, "ROOT", Path(temp)), \
                patch.object(test_windows, "pressure", return_value="Low memory"), \
                patch.object(subprocess, "call") as call:
            def peak():
                return 1

            peak.accounting = lambda: (1, 0.0)
            with self.assertRaisesRegex(SystemExit, "Low memory"):
                test_windows.run_guarded(["do-not-start"], peak)
            call.assert_not_called()
            log = (Path(temp) / "build/windows-test-resources.csv").read_text()
            self.assertIn(",stopped,", log)
            self.assertNotIn("do-not-start", log)

    @unittest.skipUnless(sys.platform == "win32", "Windows job objects")
    def test_child_inherits_the_combined_cpu_and_memory_limits(self):
        # The Windows venv launcher adds a job of its own. Use the base interpreter for
        # the child so QueryInformationJobObject(NULL, ...) reads the runner's limits.
        child = """
import ctypes as ct
from scripts.test_windows import CpuRate, Limits
query = ct.windll.kernel32.QueryInformationJobObject
cpu, memory = CpuRate(), Limits()
assert query(None, 15, ct.byref(cpu), ct.sizeof(cpu), None)
assert query(None, 9, ct.byref(memory), ct.sizeof(memory), None)
assert cpu.flags & 5 == 5 and cpu.rate == 1000
assert memory.flags & 0x200 and memory.job_memory == 1920 * 1024**2
assert memory.flags & 0x8 and memory.active_process_limit == 32
assert memory.flags & 0x20 and memory.priority_class == 0x4000
"""
        runner = f"""
import subprocess, sys
from scripts.test_windows import limit_process_tree
peak = limit_process_tree()
subprocess.run([sys._base_executable, '-c', {child!r}], check=True)
assert peak() > 0
"""
        subprocess.run([sys.executable, "-c", runner], cwd=test_windows.ROOT, check=True, timeout=20)
