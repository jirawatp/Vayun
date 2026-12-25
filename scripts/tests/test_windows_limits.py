"""Exercise the resource limits without allocating a large buffer or running a load test."""

import subprocess
import sys
import unittest

from scripts import test_windows


class WindowsRunner(unittest.TestCase):
    def test_non_live_suites_limit_parallelism(self):
        commands = test_windows.suites()
        self.assertIn("--maxWorkers=1", commands["ui"][1])
        self.assertIn("--test-threads=1", commands["rust"][0])
        self.assertIn("not live", commands["bridge"][0])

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
assert cpu.flags & 5 == 5 and cpu.rate == 2500
assert memory.flags & 0x200 and memory.job_memory == 4 * 1024**3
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
