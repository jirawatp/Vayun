"""Private and background Drive benchmarks. All child output and counters are in memory."""

import json
import os
from pathlib import Path
import tempfile
from time import perf_counter_ns
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, patch

from qa import bench_private_drive as bench
from qa.bench_background_drive import BACKGROUND


def reply(i, case, **changes):
    data = dict(dir="reply", type="step_result", id=f"s{i}", outcome="not_run", is_error=False, content=[],
                note=case.note)
    return case.event + json.dumps({**data, **changes}).encode() + b"\n"


def child(*, case=bench.PRIVATE, wrong=None, steps=0, passed=1, extra=False):
    lines = [b"\n", b"running 1 test\n", case.ready + b"\n"]
    lines.append(case.event + b'{"dir":"event","type":"thinking","task":"d1"}\n')
    lines.extend(reply(i, case, **(wrong if wrong and i == 1 else {})) for i in range(31))
    lines.append(case.event + json.dumps(dict(dir="event", type="done", task="d1",
                                              summary="Finished checks", steps=steps)).encode() + b"\n")
    lines.append(case.closed + b"\n")
    lines.extend([b".\n", f"test result: ok. {passed} passed; 0 failed; 0 ignored\n".encode()])
    if extra:
        lines.extend([b"\n", b"unexpected\n"])
    lines.append(b"")
    return SimpleNamespace(pid=9, stdin=SimpleNamespace(write=Mock(), drain=AsyncMock(), close=Mock()),
                           stdout=SimpleNamespace(readline=AsyncMock(side_effect=lines)), wait=AsyncMock(return_value=0))


async def measure(worker, *, case=bench.PRIVATE, changed=False, python=False, driver=False, orphan=False,
                  pipe_only=False, spawned=None, readings=None, console=0):
    def snapshot(cpu):
        ids = {9: 14 if changed and cpu > 10 else 13}
        if console:
            ids[10] = 21
        return (dict(console=console, python=int(python), driver=int(driver), native_adapter=0, capture_helper=0,
                     session_helper=0, processes=len(ids), cpu_ms=cpu), ids)

    sample = Mock(side_effect=[snapshot(10), snapshot(25), ({"processes": int(orphan)}, {})])
    job = Mock(side_effect=readings if readings is not None else [(2, 2, 0)] * 3 + [(2, 1, 0)])
    return await bench.exercise(worker, perf_counter_ns(), sample, job, case,
                                pipe_only=pipe_only, spawned=spawned)


class PrivateDrive(unittest.IsolatedAsyncioTestCase):
    def test_only_the_fixed_private_worker_and_test_host(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {"VAYUN_PROVIDER": "unexpected"}):
            home = Path(directory)
            host = home / "vayun_lib-123abcd.exe"
            host.touch()
            env, argv = bench.command(home, host)
            self.assertEqual(env[bench.MARKER], "1")
            self.assertTrue(all(env[k] == str(home) for k in bench.PROFILE))
            self.assertFalse(set(env) & {"VAYUN_PROVIDER", "VAYUN_TASK_POLICY", "PATH", "PYTHONPATH"})
            self.assertEqual(argv[1:4], ["--ignored", "--exact", "native_agent::tests::private_drive_benchmark"])
            for name in ("vayun.exe", "vayun_lib-other.exe"):
                exe = home / name
                exe.touch()
                with self.assertRaises(ValueError):
                    bench.command(home, exe)

    async def test_fixed_requests_exact_denial_counts_and_no_payloads(self):
        worker = child()
        report = await measure(worker)
        messages = [json.loads(call.args[0]) for call in worker.stdin.write.call_args_list]
        base = dict(dir="command", task="d1")
        expected = [dict(base, type="drive", text="Check Notes", mode="act")]
        expected += [dict(base, type="step", id=f"s{i}", title="Read Mail", code='computer.app("Mail").read()')
                     for i in range(31)]
        expected.append(dict(base, type="finish", summary="Finished checks"))
        self.assertEqual(messages, expected)
        self.assertEqual((report["denied"], report["executed"]), (31, 0))
        self.assertEqual(len(report["warm_denial_ms"]["samples"]), 30)
        self.assertEqual(report["cpu_ms"], {"cold": 10, "warm": 15})
        self.assertEqual(report["leftover_processes"], 0)
        worker.stdin.close.assert_called_once()
        worker.wait.assert_awaited_once()
        for text in ("Notes", "Mail", "Finished checks", "computer.app", str(bench.ROOT)):
            self.assertNotIn(text, json.dumps(report))

    async def test_reject_wrong_scope_result_or_missing_test(self):
        for bad in ({"type": "confirm"}, {"outcome": "ran"}, {"id": "s0"}, {"note": "unrelated denial"},
                    {"note": BACKGROUND.note}, {"content": [{}]}, {"is_error": 0}, {"extra": True}):
            with self.subTest(bad), self.assertRaises(ValueError):
                await measure(child(wrong=bad))
        for bad in ({"steps": 1}, {"steps": False}, {"passed": 0}, {"extra": True}):
            with self.subTest(bad), self.assertRaises(ValueError):
                await measure(child(**bad))
        with self.assertRaises(ValueError):
            bench.verify(bench.EVENT + b'{"steps":1,"steps":0}', {"steps": 0})

    async def test_refuse_unexpected_process_or_changed_identity(self):
        for bad in ({"changed": True}, {"python": True}, {"driver": True}, {"orphan": True}):
            with self.subTest(bad), self.assertRaises(ValueError):
                await measure(child(), **bad)


class BackgroundDrive(unittest.IsolatedAsyncioTestCase):
    async def test_early_counter_change_stops_and_identifies_the_observation_before_any_request(self):
        worker = child(case=BACKGROUND)
        with self.assertRaises(bench.JobMismatch) as failed:
            await measure(worker, case=BACKGROUND, pipe_only=True, spawned=(2, 2, 0), readings=[(4, 2, 0)])
        worker.stdin.write.assert_not_called()
        self.assertEqual(failed.exception.phase, "ready")
        self.assertEqual(failed.exception.args, (4, 2, 0, 0, 0))

    async def test_aborted_trial_yields_only_a_failed_diagnostic_and_does_not_launch_a_replacement(self):
        worker = child(case=BACKGROUND)
        worker.returncode = None
        worker.kill = Mock(side_effect=lambda: setattr(worker, "returncode", 1))
        read = Mock(side_effect=[(2, 2, 0), (4, 2, 0), (4, 1, 0)])
        read.notifications.return_value = {"other_paired": 2}
        with (tempfile.TemporaryDirectory() as folder, patch.object(bench, "BUILD", Path(folder)),
              patch.object(bench, "command", return_value=({}, ["fixture"])),
              patch.object(bench, "worker_job", return_value=read),
              patch.object(bench.subprocess, "DETACHED_PROCESS", 8, create=True),
              patch("asyncio.create_subprocess_exec", new_callable=AsyncMock, return_value=worker) as create):
            result = await bench.trial(Path("fixture"), None, BACKGROUND, pipe_only=True)
        create.assert_awaited_once()
        worker.stdin.write.assert_not_called()
        worker.kill.assert_called_once()
        worker.wait.assert_awaited_once()
        read.close.assert_called_once()
        self.assertEqual(result["aborted_at"], "ready")
        self.assertEqual(result["process_check"], "failed")
        self.assertEqual(result["job_at_spawn"], (2, 2, 0))
        self.assertEqual(result["job_after_stop"], (4, 1, 0))
        self.assertNotIn("warm_denial_ms", result)
        self.assertNotIn("leftover_processes", result)
        with self.assertRaises(SystemExit):
            bench.reject_failed_report(result)

    async def test_an_excess_process_that_exits_before_ready_is_still_a_failed_diagnostic(self):
        # Reproduce the observed 06 sequence without starting a Windows binary.
        ready = (4, 2, 0)
        report = await measure(child(case=BACKGROUND), case=BACKGROUND, pipe_only=True,
                               spawned=(4, 3, 0), readings=[ready, ready, ready, (4, 1, 0)])
        self.assertEqual(report["process_check"], "failed")
        self.assertEqual(report["job_at_ready"], ready)
        self.assertEqual(report["denied"], 31)
        self.assertEqual(report["executed"], 0)
        with self.assertRaises(SystemExit):
            bench.reject_failed_report(report)
        for spawned, current in [
            ((4, 3, 0), (4, 3, 0)), ((3, 3, 0), ready), ((4, 3, 1), ready),
            ((4, 3, 0), (4, 2, 1)), ((3, 3, 0), (2, 2, 0)), ((4, 1, 0), ready),
        ]:
            worker = child(case=BACKGROUND)
            with self.subTest(spawned=spawned, current=current), self.assertRaises(bench.JobMismatch):
                await measure(worker, case=BACKGROUND, pipe_only=True, spawned=spawned, readings=[current])
            worker.stdin.write.assert_not_called()

    async def test_pipe_only_retains_excess_start_diagnosis_but_never_passes_it(self):
        for case in (BACKGROUND, bench.PRIVATE):
            extra = (4, 2, 0)
            report = await measure(child(case=case), case=case, pipe_only=True, spawned=extra,
                                   readings=[extra, extra, extra, (4, 1, 0)])
            self.assertEqual(report["job_at_ready"], extra)
            self.assertEqual(report["process_check"], "failed")
            self.assertEqual(set(report["unexpected_launches"]), {"cold", "warm", "closed"})
            self.assertEqual(report["unexpected_launches"]["closed"]["active"], 1)
            with self.assertRaises(SystemExit):
                bench.reject_failed_report(report)

    async def test_detached_worker_does_not_accept_a_console_or_an_extra_warm_launch(self):
        expected = (2, 2, 0)
        clean = await measure(child(case=BACKGROUND), case=BACKGROUND,
                              pipe_only=True, spawned=expected)
        self.assertEqual(clean["job_at_ready"], expected)
        self.assertNotIn("unexpected_launches", clean)
        for console, readings in [(1, [expected, (3, 3, 0)]), (0, [expected, expected, (3, 2, 0)])]:
            with self.subTest(console=console), self.assertRaises(bench.JobMismatch):
                await measure(child(case=BACKGROUND), case=BACKGROUND, pipe_only=True,
                              spawned=expected, console=console, readings=readings)

    def test_the_background_host_gets_its_own_marker_and_no_setting_of_the_person(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {"VAYUN_BACKGROUND_INPUT": "0"}):
            home = Path(directory)
            host = home / "vayun_lib-123abcd.exe"
            host.touch()
            env, argv = bench.command(home, host, BACKGROUND)
            self.assertEqual(env["VAYUN_BENCH_BACKGROUND_DRIVE"], "1")
            self.assertFalse(set(env) & {"VAYUN_BACKGROUND_INPUT", "VAYUN_TASK_POLICY", "PATH", "PYTHONPATH",
                                         bench.MARKER})
            self.assertEqual(argv[1:4],
                             ["--ignored", "--exact", "native_agent::background_bench::background_drive_benchmark"])

    async def test_shutdown_phases_cover_the_original_interval_without_another_launch(self):
        for case in (BACKGROUND, bench.PRIVATE):
            worker = child(case=case)
            result = await measure(worker, case=case)
            durations = result["close_ns"]
            self.assertEqual(list(durations), ["acknowledgement", "stdout_eof", "process_wait", "job_audit"])
            self.assertTrue(all(isinstance(v, int) and v >= 0 for v in durations.values()))
            self.assertEqual(sum(durations.values()) / 1_000_000, result["close_ms"])
            worker.stdin.close.assert_called_once_with()
            worker.wait.assert_awaited_once_with()

    async def test_only_counts_the_fixed_global_click_and_matching_refusals(self):
        worker = child(case=BACKGROUND)
        report = await measure(worker, case=BACKGROUND)
        messages = [json.loads(call.args[0]) for call in worker.stdin.write.call_args_list]
        self.assertEqual(messages[1:-1], [
            dict(dir="command", type="step", task="d1", id=f"s{i}", title="Click", code="computer.click(at=(10,20))")
            for i in range(31)
        ])
        self.assertEqual(report["trace"], "background_drive_global_click")
        self.assertEqual((report["denied"], report["executed"]), (31, 0))
        self.assertEqual(len(report["warm_denial_ms"]["samples"]), 30)
        self.assertNotIn("computer.click", json.dumps(report))
        for bad in ({"type": "confirm"}, {"outcome": "ran"}, {"note": bench.NOTE}, {"content": [{}]}):
            with self.subTest(bad), self.assertRaises(ValueError):
                await measure(child(case=BACKGROUND, wrong=bad), case=BACKGROUND)
        with self.assertRaises(ValueError):
            await measure(child(), case=BACKGROUND)
