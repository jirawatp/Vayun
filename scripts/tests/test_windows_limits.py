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

    def test_building_the_profiler_never_starts_an_mcp_client(self):
        self.assertNotIn("profiler-build", test_windows.suites())
        commands = list(test_windows.profiler_build_commands())
        self.assertEqual(len(commands), 1)
        self.assertEqual(commands[0][-2:], ["scripts/build-windows-mcp.ps1", "-Profiler"])

    def test_release_sample_requires_an_explicit_request_and_uses_one_pacer(self):
        self.assertNotIn("release-sample", test_windows.suites())
        commands = list(test_windows.release_sample_commands())
        self.assertEqual(len(commands), 1)
        self.assertEqual(commands[0][-2:], ["qa/profile_mcp_release.py", "src-tauri/target/release/vayun-mcp.exe"])
        self.assertTrue((test_windows.ROOT / commands[0][-2]).is_file())

    def test_handoff_compares_both_release_builds_in_order(self):
        commands = list(test_windows.handoff_commands())
        self.assertEqual(len(commands), 7)
        self.assertIn("qa/compare_mcp_handoff.py", commands[-1])
        for i in (0, 3):
            build, check, bench = commands[i:i+3]
            self.assertIn("-WithRuntime", build)
            self.assertEqual("-NativeHandoff" in build, i == 3)
            self.assertIn("qa/check_mcp_handoff.py", check)
            self.assertIn("qa/bench_mcp_handoff.py", bench)
            for command in (check, bench):
                self.assertTrue((test_windows.ROOT / command[3]).is_file())
                self.assertIn("src-tauri/target/release/vayun.exe", command)
                self.assertEqual("--native" in command, i == 3)

    def test_drive_compares_every_filter_with_both_binaries(self):
        commands = list(test_windows.drive_commands())
        self.assertEqual(len(commands), 11)
        self.assertNotIn("-NativeDrive", commands[0])
        self.assertIn("-NativeDrive", commands[4])
        self.assertIn("qa/check_mcp_drive.py", commands[6])
        for i, group in enumerate(("handoff", "drive")):
            before, after = commands[2+i], commands[7+i]
            self.assertIn(f"qa/bench_mcp_{group}.py", before)
            self.assertEqual(after, [*before, "--native"])
            self.assertIn(f"qa/compare_mcp_{group}.py", commands[-1-i])
        for command in commands:
            if "-I" in command:
                self.assertTrue((test_windows.ROOT / command[3]).is_file())

    def test_decision_checks_the_combined_release_against_all_three_baselines(self):
        self.assertNotIn("decision", test_windows.suites())
        commands = list(test_windows.decision_commands())
        self.assertEqual(len(commands), 15)
        self.assertIn("-WithRuntime", commands[0])
        self.assertNotIn("-NativeDrive", commands[0])
        self.assertEqual(commands[5], [*commands[0], "-NativeDrive"])
        python = [str(test_windows.ROOT / "bridge/.venv/Scripts/python.exe"), "-I", "-B"]
        exe = "src-tauri/target/release/vayun.exe"
        self.assertEqual(commands[1], [*python, "qa/check_mcp_handoff.py", exe])
        for i, group in enumerate(("handoff", "drive", "decision")):
            flags = ["--native"] if group == "handoff" else []
            self.assertEqual(commands[6+i], [*python, f"qa/check_mcp_{group}.py", exe, *flags])
            self.assertEqual(commands[2+i], [*python, f"qa/bench_mcp_{group}.py", exe])
            self.assertEqual(commands[9+i], [*commands[2+i], "--native"])
            self.assertEqual(commands[-1-i], [*python, f"qa/compare_mcp_{group}.py"])
        for command in commands:
            if "-I" in command:
                self.assertTrue((test_windows.ROOT / command[3]).is_file())

    def test_launcher_uses_the_full_checks_and_preserves_the_default_executable(self):
        test, lint, *commands = test_windows.launcher_commands()
        self.assertEqual(test[:2], ["cargo", "test"])
        self.assertIn("--test-threads=1", test)
        self.assertEqual(lint[:2], ["cargo", "clippy"])
        for command in (test, lint):
            self.assertEqual(command[command.index("--features") + 1], "mcp-launcher")
        combined = list(test_windows.decision_commands())
        self.assertEqual(len(commands), len(combined))
        self.assertEqual(commands[:5], combined[:5])
        self.assertEqual(commands[5][-1], "scripts/build-windows-mcp.ps1")
        self.assertTrue((test_windows.ROOT / commands[5][-1]).is_file())
        for command, source in zip(commands[6:12], combined[6:12], strict=True):
            self.assertEqual(command, [word.replace("/vayun.exe", "/vayun-mcp.exe") for word in source])
        self.assertEqual(commands[12:], combined[12:])

    def test_non_live_suites_limit_parallelism(self):
        commands = test_windows.suites()
        self.assertIn("--maxWorkers=1", commands["ui"][1])
        self.assertIn("--test-threads=1", commands["rust"][0])
        self.assertIn("not live", commands["bridge"][0])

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
