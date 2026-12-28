"""Only in-memory wire and process fixtures. No worker, model or desktop."""

import json
import os
from pathlib import Path
import tempfile
from time import perf_counter_ns
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, call, patch

from qa import bench_local_visual as bench


def message(samples, **extra):
    fields = {"ns": samples, "bytes": bench.ENCODED + 750, "png": bench.PNG, **extra}
    return bench.RESULT + json.dumps(fields).encode() + b"\n"


def child(rust, trailing=None):
    lines = [b"running 1 test\n", b"\n"] if rust else []
    lines += [bench.READY + b"\n", message([9]), message(list(range(51, 0, -1)))]
    if trailing is not None:
        lines += [trailing]
    elif rust:
        lines += [b".\n", b"test result: ok. 1 passed; 0 failed; 0 ignored\n"]
    lines.append(b"")
    return SimpleNamespace(pid=3, stdout=SimpleNamespace(readline=AsyncMock(side_effect=lines)),
                           stdin=SimpleNamespace(write=Mock(), drain=AsyncMock(), close=Mock()),
                           wait=AsyncMock(return_value=0))


def counters(rust, *, orphan=False, changed=False, driver=False):
    def snapshot(cpu):
        totals = dict(console=0, python=int(not rust), driver=int(driver), capture_helper=0,
                      session_helper=0, native_adapter=0, cpu_ms=cpu, processes=1, private=123, ws=321)
        return totals, {3: (23 if changed and cpu > 10 else 22)}

    return Mock(side_effect=[snapshot(10), snapshot(15), ({"processes": int(orphan)}, {})])


class VisualWire(unittest.TestCase):
    def test_plan_preflight_checks_both_report_paths_without_creating_them(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "result.json"
            failed = target.with_suffix(".failed.json")
            bench.preflight_report(target, separate_failure=True)
            self.assertFalse(list(Path(folder).iterdir()))
            failed.touch()
            with self.assertRaises(ValueError):
                bench.preflight_report(target, separate_failure=True)
            bench.preflight_report(target)  # Single-path suites never write the second file.
            target.touch()
            with self.assertRaises(ValueError):
                bench.preflight_report(target)

    def test_fixture_and_worker_io_restrictions(self):
        self.assertEqual(len(bench.fixture()), 129200)
        for event in ("socket.connect", "socket.getaddrinfo", "subprocess.Popen", "os.system"):
            with self.subTest(event), self.assertRaises(RuntimeError):
                bench.offline(event, ())

    def test_only_the_fixed_benchmark_can_be_selected(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ, {"VAYUN_PROVIDER": "unexpected"}):
            home = Path(folder)
            host = home / "vayun_lib-abbc.exe"
            host.touch()
            env, argv = bench.command(home, host)
            self.assertEqual(argv[1:4], ["--ignored", "--exact", bench.TEST])
            self.assertEqual(env["USERPROFILE"], folder)
            self.assertFalse({"VAYUN_PROVIDER", "PATH", "PYTHONPATH"} & env.keys())
            for name in ("vayun.exe", "vayun-mcp.exe", "vayun_lib-xxxx.exe"):
                other = home / name
                other.touch()
                with self.assertRaises(ValueError):
                    bench.command(home, other)
            with patch.object(bench, "ROOT", home):
                runtime = home / "src-tauri/target/release/bridge/runtime"
                site = runtime / "Lib/site-packages/httpx"
                site.mkdir(parents=True)
                (site / "_content.py").touch()
                (runtime / "python.exe").touch()
                _, argv = bench.command(home, None)
                self.assertEqual(argv[1:4], ["-I", "-B", "-S"])
                self.assertEqual(argv[-1], "--worker")

    def test_reports_accept_only_the_expected_numeric_fields_and_fixture_size(self):
        self.assertEqual(bench.result(message([3]), 1), ([3], bench.ENCODED + 750))
        for bad in (
                message([]), message([False]), message([3.5]), message([0]), message([-1]),
                message([1, 1]), message([1], extra="unexpected"), message([1], png=0),
                message([1], bytes=bench.PNG), message([1], bytes=bench.ENCODED * 2),
                message([1]).replace(b"{", b'{"ns":[1],'), b"other", b" " * 2049):
            with self.assertRaises(ValueError):
                bench.result(bad, 1)


class VisualMetrics(unittest.IsolatedAsyncioTestCase):
    def job(self):
        return Mock(side_effect=[(2, 2, 0), (2, 2, 0), (2, 2, 0), (2, 1, 0)])

    async def test_piped_launch_reports_unexpected_processes_at_spawn(self):
        import subprocess
        from qa import bench_private_drive as drive

        for suite in (bench, drive):
            read = Mock(return_value=(4, 2, 0))
            process = SimpleNamespace(returncode=0, pid=101)
            read.notifications.return_value = {"other_paired": 2}
            with (tempfile.TemporaryDirectory() as folder,
                  patch.object(suite, "BUILD", Path(folder)),
                  patch.object(suite, "command", return_value=({}, ["simulated"])),
                  patch.object(suite, "worker_job", return_value=read),
                  patch.object(suite, "exercise", new_callable=AsyncMock,
                               return_value={"process_check": "failed"}) as exercise,
                  patch.object(subprocess, "DETACHED_PROCESS", 8, create=True),
                  patch("asyncio.create_subprocess_exec", new_callable=AsyncMock, return_value=process) as create):
                report = await suite.trial(Path("host"), None, pipe_only=True)
                self.assertEqual(create.await_count, 1)
                self.assertEqual(create.await_args.kwargs["creationflags"], 8)
                self.assertIs(exercise.await_args.args[4], read)
                self.assertEqual(exercise.await_args.kwargs, dict(pipe_only=True, spawned=(4, 2, 0)))
                self.assertEqual(report["job_at_spawn"], (4, 2, 0))
                read.close.assert_called_once_with()
                read.notifications.assert_called_once_with(process.pid)
                self.assertEqual(report["notifications"], {"other_paired": 2})
                self.assertTrue(report["pipe_only"])
                self.assertEqual(report["process_check"], "failed")

    def test_short_lived_process_evidence_reports_counts_only(self):
        events = [(6, 101), (6, 102), (6, 3431), (7, 3431), (6, 3401), (8, 3401),
                  (7, 102), (7, 7701), (3, None), (6, None)]
        self.assertEqual(bench.notification_counts(events, 101, 102),
                         dict(harness_started=1, worker_started=1, worker_exit=1,
                              other_started=2, other_exit=3, other_abnormal=1, other_paired=2, active_limit=1,
                              other_started_before_worker=0, other_exit_before_worker=0,
                              other_started_after_worker=2, other_exit_after_worker=3))

    def test_notification_order_needs_one_worker_start_and_never_reports_ids(self):
        events = [(6, 93331), (7, 93331), (6, 93332), (6, 102), (7, 93332)]
        counts = bench.notification_counts(events, 101, 102)
        self.assertEqual((counts["other_started_before_worker"], counts["other_exit_before_worker"]), (2, 1))
        self.assertEqual((counts["other_started_after_worker"], counts["other_exit_after_worker"]), (0, 1))
        self.assertTrue(all(type(n) is int and 0 <= n <= 2 for n in counts.values()))
        for missing_or_duplicate in (events[:3], events + [(6, 102)]):
            counts = bench.notification_counts(missing_or_duplicate, 101, 102)
            self.assertEqual(counts["other_started"], 2)
            self.assertFalse(any(k.endswith(("_before_worker", "_after_worker")) for k in counts))

    async def test_only_a_sampled_console_can_explain_a_third_process(self):
        await bench.check_job(lambda: (3, 3, 0), 1)
        with patch("asyncio.sleep", new_callable=AsyncMock) as delay:
            await bench.check_job(Mock(side_effect=[(3, 2, 0), (3, 1, 0)]), 1, finished=True)
            delay.assert_awaited_once()
        for stats in ((3, 2, 0), (2, 2, 1), (4, 2, 0)):
            with self.assertRaises(bench.JobMismatch):
                await bench.check_job(lambda: stats, 0)

    async def test_one_worker_separate_phases_and_cumulative_cpu_counters(self):
        for rust in (False, True):
            worker = child(rust)
            report = await bench.exercise(worker, perf_counter_ns(), rust, counters(rust), self.job())
            self.assertEqual(worker.stdin.write.call_args_list, [call(b"cold\n"), call(b"warm\n"), call(b"quit\n")])
            worker.wait.assert_awaited_once()
            self.assertEqual(report["cpu_ms"], {"cold": 10, "warm": 5})
            self.assertEqual(report["job_at_ready"], (2, 2, 0))
            self.assertEqual(report["cold_ns"], 9)
            self.assertEqual(report["warm_median_ns"], 26)
            self.assertEqual(report["warm_p95_ns"], 49)
            self.assertEqual(report["leftover_processes"], 0)
            for value in (bench.GOAL, bench.CAPTION, str(bench.ROOT), "data:image/"):
                self.assertNotIn(value, json.dumps(report))

    async def test_no_wrong_or_surviving_child_and_no_extra_output(self):
        for bad in ({"orphan": True}, {"changed": True}, {"driver": True}):
            with self.subTest(bad), self.assertRaises(ValueError):
                await bench.exercise(child(True), perf_counter_ns(), True, counters(True, **bad), self.job())
        for rust, line in [(True, b"test result: ok. 0 passed; 0 failed;\n"), (False, b"unexpected\n")]:
            with self.assertRaises(ValueError):
                await bench.exercise(child(rust, line), perf_counter_ns(), rust, counters(rust), self.job())

    @staticmethod
    def plan_worker():
        def packet(phase, count):
            data = dict(phase=phase, ns=list(range(1, count + 1)), model_calls=3, image_requests=2,
                        request_bytes=bench.ENCODED * 2 + 900, read_and_input_prompts=11)
            return b"VAYUN_PLAN_RESULT " + json.dumps(data).encode() + b"\n"
        worker = child(True)
        worker.stdout.readline = AsyncMock(side_effect=[b"running 1 test\n", b"VAYUN_PLAN_READY\n",
                                                       packet("cold", 1), packet("warm", 30),
                                                       b".\n", b"test result: ok. 1 passed; 0 failed;\n", b""])
        return worker

    async def test_plan_costs_and_strict_worker_count(self):
        report = await bench.exercise(self.plan_worker(), perf_counter_ns(), True, counters(True), self.job(), "batch")
        self.assertEqual(report["process_check"], "passed")
        self.assertEqual(report["unexpected_processes"], {})
        self.assertEqual(report["warm_median_ns"], 15.5)
        self.assertEqual(report["warm_p95_ns"], 29)
        self.assertEqual(report["model_calls"], 3)
        with self.assertRaises(ValueError):
            await bench.exercise(self.plan_worker(), perf_counter_ns(), True, counters(True), self.job(), "single")
        for bad in [(5, 3, 0), (2, 2, 1), (4, 2, 1), (1, 1, 0)]:
            with self.assertRaises(bench.JobMismatch):
                await bench.exercise(self.plan_worker(), perf_counter_ns(), True, counters(True), lambda: bad, "batch")
        with self.assertRaises(bench.JobMismatch):
            await bench.exercise(child(True), perf_counter_ns(), True, counters(True), lambda: (5, 2, 0))

    async def test_transient_worker_fails_the_comparison_even_when_the_new_host_exits_cleanly(self):
        job = Mock(side_effect=[(4, 2, 0), (4, 2, 0), (4, 2, 0), (4, 1, 0)])
        report = await bench.exercise(self.plan_worker(), perf_counter_ns(), True, counters(True), job, "batch",
                                      pipe_only=True, spawned=(4, 2, 0))
        self.assertEqual(report["job_at_ready"], (4, 2, 0))
        self.assertEqual(report["process_check"], "failed")
        self.assertEqual(report["leftover_processes"], 0)
        self.assertEqual(set(report["unexpected_processes"]), {"cold", "warm", "exit"})
        self.assertEqual(report["unexpected_processes"]["exit"]["total"], 4)

    async def test_abort_on_late_start_or_termination_even_in_an_already_failed_trace(self):
        normal, extra = (2, 2, 0), (4, 2, 0)
        for initial, readings in (
                (normal, [extra]), (normal, [(3, 3, 0)]), (extra, [(4, 2, 1)]),
                (normal, [normal, extra]), (normal, [normal, normal, extra]),
                (extra, [extra, extra, (5, 2, 0)]), (extra, [extra, extra, extra, (5, 1, 0)])):
            with self.subTest(readings=readings), self.assertRaises(bench.JobMismatch):
                await bench.exercise(self.plan_worker(), perf_counter_ns(), True, counters(True),
                                     Mock(side_effect=readings), "batch", pipe_only=True, spawned=initial)
        for readings in ([normal, normal, extra], [extra, extra, (5, 2, 0)]):
            with self.assertRaises(bench.JobMismatch):
                await bench.exercise(self.plan_worker(), perf_counter_ns(), True, counters(True),
                                     Mock(side_effect=readings), "batch")

    async def test_wait_for_sampled_console_keeps_a_transient_count_failure(self):
        console = counters(True)
        def sample(*args, **kwargs):
            totals, ids = console(*args, **kwargs)
            if ids:
                totals.update(console=1, processes=2)
                ids[4] = 22
            return totals, ids
        job = Mock(side_effect=[(5, 3, 0), (5, 3, 0), (5, 3, 0), (5, 2, 0), (5, 1, 0)])
        with patch("asyncio.sleep", new_callable=AsyncMock) as delay:
            report = await bench.exercise(self.plan_worker(), perf_counter_ns(), True, sample, job, "batch")
        self.assertEqual(report["process_check"], "failed")
        self.assertEqual(report["unexpected_processes"]["exit"]["active"], 1)
        delay.assert_awaited_once()
