"""Synthetic Windows times and pipes. Never start a process or use a credential."""

import asyncio
import ctypes as ct
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, patch


class CloseTiming(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.proc = SimpleNamespace(pid=17, stdin=Mock(), wait=AsyncMock(return_value=0),
                                    stderr=SimpleNamespace(read=AsyncMock(return_value=b"")))
        self.api = Mock()
        self.api.OpenProcess.return_value = 42
        self.api.CloseHandle.return_value = True
        self.api.GetProcessTimes.side_effect = self.times
        self.birth = 123
        self.exit_ms = 5
        self.wall_end_ms = 580

    def times(self, handle, created, ended, kernel, user):
        self.assertEqual(handle, 42)
        ct.cast(created, ct.POINTER(ct.c_uint64))[0] = self.birth
        ct.cast(ended, ct.POINTER(ct.c_uint64))[0] = 116444736000000000 + self.exit_ms * 10_000
        return True

    async def measure(self):
        from qa import cloud_close

        walls = iter([0, self.wall_end_ms])

        def precise(out):
            ct.cast(out, ct.POINTER(ct.c_uint64))[0] = 116444736000000000 + next(walls) * 10_000

        self.api.GetSystemTimePreciseAsFileTime.side_effect = precise
        with (patch.object(ct, "WinDLL", create=True, return_value=self.api),
              patch.object(cloud_close, "perf_counter", side_effect=[0, .580, .583])):
            return await cloud_close.measure(self.proc, 123)

    async def test_process_exit_is_distinct_from_wait_and_stderr_without_discounting_total(self):
        total, parts = await self.measure()
        self.assertEqual(total, 583)
        self.assertEqual(parts["windows_exit"], 5)
        self.assertEqual(parts["after_exit_to_wait"], 575)
        self.assertEqual(parts["wait"], 580)
        self.assertEqual(parts["stderr"], 3)
        self.proc.stdin.close.assert_called_once_with()
        self.proc.wait.assert_awaited_once_with()
        self.proc.stderr.read.assert_awaited_once_with()
        self.api.OpenProcess.assert_called_once_with(0x1000, False, 17)
        self.api.CloseHandle.assert_called_once_with(42)

    async def test_clock_jump_does_not_turn_a_bad_sample_into_a_faster_exit(self):
        self.wall_end_ms = 950
        total, parts = await self.measure()
        self.assertEqual(total, 583)
        self.assertIsNone(parts["windows_exit"])
        self.assertIsNone(parts["after_exit_to_wait"])
        self.api.CloseHandle.assert_called_once_with(42)

    async def test_reused_pid_invalidates_the_trial(self):
        self.birth += 1
        with self.assertRaises(RuntimeError):
            await self.measure()
        self.api.CloseHandle.assert_called_once_with(42)

    async def test_io_failures_and_cancellation_always_release_the_handle(self):
        for case in ("bad exit", "diagnostic", "cancelled", "query failed"):
            with self.subTest(case=case):
                self.api.CloseHandle.reset_mock()
                self.proc.wait.return_value = int(case == "bad exit")
                self.proc.wait.side_effect = asyncio.CancelledError if case == "cancelled" else None
                self.proc.stderr.read.return_value = b"unexpected" if case == "diagnostic" else b""
                if case == "query failed":
                    self.api.GetProcessTimes.side_effect = OSError
                with self.assertRaises({"cancelled": asyncio.CancelledError,
                                        "query failed": OSError}.get(case, RuntimeError)):
                    await self.measure()
                self.api.CloseHandle.assert_called_once_with(42)


class DemoProbe(unittest.TestCase):
    """What qa/bench_remote_demo.py lends to the other probes."""

    def setUp(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "qa"))
        self.addCleanup(sys.path.pop, 0)
        import bench_remote_demo
        self.probe = bench_remote_demo

    def test_the_demo_probe_passes_on_windows_folders_and_nothing_of_the_person(self):
        outside = dict(SystemRoot="C:/Windows", PATH="kept", OPENAI_API_KEY="made-up", HTTPS_PROXY="made-up",
                       VAYUN_BRIDGE_DIR="made-up", VAYUN_FAKE="made-up", PYTHONPATH="made-up")
        with patch.dict("os.environ", outside, clear=True):
            env = self.probe.environment(Path("profile"))
        self.assertNotIn("made-up", env.values())
        self.assertEqual({k.upper() for k in env}, {"SYSTEMROOT", "PATH", "VAYUN_NATIVE_DRIVE", "VAYUN_HOME",
                                                    "VAYUN_MCP_FILE", "WEBVIEW2_USER_DATA_FOLDER"})
        self.assertEqual(env["VAYUN_HOME"], "profile")

    def test_a_probe_without_the_cpu_cap_never_hides_a_cap_that_is_there(self):
        probe = self.probe

        def window(rate):
            """The job this console window is in: with this CPU cap, or without a job."""
            def query(_, kind, data, *rest):
                if rate is None:
                    return 0
                if kind == probe.limits.CPU_RATE_CONTROL_INFORMATION:
                    data._obj.flags, data._obj.rate = 5, rate
                else:
                    data._obj.flags = (probe.limits.JOB_OBJECT_LIMIT_JOB_MEMORY
                                       | probe.limits.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
                    data._obj.job_memory = 1920 * 1024**2
                return 1
            return SimpleNamespace(QueryInformationJobObject=query)

        for rate, asked, given in ((None, (), [10]), (None, (100,), [100]), (1000, (), []), (1000, (100,), None)):
            with (patch.object(probe.ct, "WinDLL", create=True, return_value=window(rate)),
                  patch.object(probe.limits, "limit_process_tree") as limit):
                if given is None:
                    with self.assertRaisesRegex(probe.ProbeFailure, "new one"):
                        probe.guard(*asked)
                    limit.assert_not_called()
                else:
                    probe.guard(*asked)
                    self.assertEqual([call.args[0] for call in limit.call_args_list], given)


class ProbeSettings(unittest.TestCase):
    def test_default_cloud_selects_only_openai_without_a_routing_override(self):
        # Stub the Windows-only desktop dependencies even on Windows.
        def environment(folder):
            return dict(VAYUN_HOME=str(folder), VAYUN_MCP_FILE=str(folder / "mcp.json"),
                        WEBVIEW2_USER_DATA_FOLDER=str(folder / "webview"))

        def require(ok, message):
            if not ok:
                raise RuntimeError(message)

        import runpy
        import sys
        script = Path(__file__).resolve().parents[2] / "qa" / "bench_cloud_handoff.py"
        with (patch.dict(sys.modules, bench_remote_demo=Mock(environment=environment, require=require)),
              patch.object(sys, "path", sys.path.copy())):
            probe = runpy.run_path(str(script))
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for default, model in [(True, "gpt-5.4-mini"), (False, "offline-check")]:
                env = probe["isolated"](folder, folder / "bridge", default_cloud=default)
                saved = json.loads((folder / "settings.json").read_text(encoding="utf-8"))
                self.assertEqual(saved["model"], dict(provider="openai", model=model))
                self.assertEqual(env["OPENAI_API_KEY"], " ")
                self.assertEqual("VAYUN_NATIVE_CLOUD_HANDOFF" in env, not default)
                probe["check_profile"](folder, env, default_cloud=default)
                with self.assertRaises(RuntimeError):
                    probe["check_profile"](folder, dict(env, VAYUN_NATIVE_CLOUD_HANDOFF="0"), default_cloud=default)
