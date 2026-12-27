"""In-memory command, timing and process fixtures only. No actual worker."""

import asyncio
import json
import os
from pathlib import Path
import tempfile
from time import perf_counter_ns
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, patch

from qa import bench_local_follow_up as bench


def packet(phase, **changes):
    count = 30 if phase.endswith("_warm") else 1
    data = dict(phase=phase, prepare_ns=list(range(count, 0, -1)), stop_ns=[3] * count)
    return bench.RESULT + json.dumps({**data, **changes}).encode() + b"\n"


PHASES = ("act_cold", "act_warm", "dry_cold", "dry_warm", "guide_cold", "guide_warm")


def child(rust, *, thai=False, passed=1, extra=False, closed=True):
    lines = [b"\n", b"running 1 test\n"] if rust else []
    lines += [bench.READY + (b"_TH" if thai else b"") + b"\n", *map(packet, PHASES)]
    if closed:
        lines.append(bench.CLOSED + b"\n")
    if rust:
        lines.extend([b".\n", f"test result: ok. {passed} passed; 0 failed; 0 ignored\n".encode()])
    if extra:
        lines.extend([b"\n", b"unexpected\n"])
    lines.append(b"")
    return SimpleNamespace(pid=9, stdin=SimpleNamespace(write=Mock(), drain=AsyncMock(), close=Mock()),
                           stdout=SimpleNamespace(readline=AsyncMock(side_effect=lines)), wait=AsyncMock(return_value=0))


async def exercise(worker, rust, *, driver=False, changed=False, orphan=False):
    def snapshot(index):
        stats = dict(console=0, python=int(not rust), driver=int(driver), capture_helper=0, session_helper=0,
                     native_adapter=0, processes=1, cpu_ms=15 + index * 5)
        return stats, {9: 543 if changed and index else 123}

    sample = Mock(side_effect=[*(snapshot(i) for i in range(6)), ({"processes": int(orphan)}, {})])
    job = Mock(side_effect=[(2, 2, 0)] * 6 + [(2, 1, 0)])
    return await bench.exercise(worker, perf_counter_ns(), rust, sample, job)


class FollowUpBench(unittest.IsolatedAsyncioTestCase):
    def test_fixed_launch_and_clean_profile(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {"VAYUN_PROVIDER": "unexpected"}):
            home = Path(directory)
            runtime = home / "src-tauri/target/release/bridge/runtime"
            runtime.mkdir(parents=True)
            (runtime / "python.exe").touch()
            with patch.object(bench, "ROOT", home):
                env, argv = bench.command(home, None)
            self.assertEqual(argv[1:4], ["-I", "-B", "-S"])
            self.assertEqual(argv[5:], ["--worker"])
            host = home / "vayun_lib-123abcd.exe"
            host.touch()
            native_env, argv = bench.command(home, host)
            self.assertEqual(env, native_env)
            self.assertEqual(env["VAYUN_BENCH_LOCAL_FOLLOW_UP"], "1")
            self.assertTrue(all(env[k] == str(home) for k in bench.PROFILE))
            self.assertFalse(set(env) & {"VAYUN_PROVIDER", "VAYUN_TASK_POLICY", "PATH", "PYTHONPATH"})
            self.assertEqual(argv[1:4], ["--ignored", "--exact", "native_agent::tests::local_follow_up_benchmark"])
            bad = home / "vayun.exe"
            bad.touch()
            with self.assertRaises(ValueError):
                bench.command(home, bad)

    async def test_mode_recap_and_stop_at_stub_without_approval(self):
        seen = set()
        for mode in ("act", "dry", "guide"):
            for i in range(31):
                select, follow, stop = map(json.loads, bench.commands(mode, i))
                self.assertEqual(select, dict(dir="command", type="set_mode", mode=mode))
                self.assertEqual(follow, dict(dir="command", type="follow_up", task=f"{mode}-{i}",
                                              ui=["confirm_picture"], text="What changed?",
                                              previous_request="Check the draft.", previous_summary='The draft says "Ready".'))
                self.assertEqual(stop, dict(dir="command", type="stop", task=follow["task"]))
                self.assertNotIn(follow["task"], seen)
                seen.add(follow["task"])

        agent, events = bench.BeforeModel(), []
        query = ('Earlier in this task you were asked: "Check the draft.". It ended with: '
                 '"The draft says "Ready".". Carry on from there.\n\nWhat changed?')

        async def handle(command):
            if command["type"] == "follow_up":
                events.append(json.dumps(dict(dir="event", type="thinking", task=command["task"])))
                session.worker = asyncio.create_task(agent.run(query, None, None, None))
            if command["type"] == "stop":
                session.worker.cancel()
                await asyncio.gather(session.worker, return_exceptions=True)
                events.append(json.dumps(dict(dir="event", type="stopped", task=command["task"])))

        session = SimpleNamespace(handle=handle)
        for i in range(2):
            times = await bench.measure(session, agent, events, "dry", i, json.loads, lambda mode, text: text)
            self.assertTrue(all(t > 0 for t in times))
            self.assertTrue(session.worker.cancelled())
            self.assertIsNone(agent.pending)
            self.assertEqual(events, [])

    def test_strict_phase_and_timing_packet(self):
        packet0 = packet("act_cold")
        for bad in (packet("dry_cold"), packet("act_warm"), packet("act_cold", extra="x"),
                    packet("act_cold", prepare_ns=[0]), packet("act_cold", stop_ns=[False]),
                    packet("act_cold", stop_ns=[-1]), packet("act_cold", stop_ns=[1.0]),
                    packet0.replace(b"{", b'{"phase":"act_cold",'), b"bad", b"x" * 2049):
            with self.assertRaises(ValueError):
                bench.timings(bad, "act_cold", 1)

    async def test_only_one_host_and_six_separate_measurements(self):
        for rust in (False, True):
            process = child(rust)
            report = await exercise(process, rust)
            writes = [c.args[0] for c in process.stdin.write.call_args_list]
            self.assertEqual(writes, [f"{phase}\n".encode() for phase in (*PHASES, "quit")])
            self.assertEqual(tuple(report["phases"]), PHASES)
            self.assertEqual(tuple(report["snapshots"]), PHASES)
            self.assertEqual(report["phases"]["act_cold"]["cpu_ms"], 15)
            for phase in PHASES[1:]:
                group = report["phases"][phase]
                self.assertEqual(group["cpu_ms"], 5)
                self.assertEqual(group["stop_ns"]["p95"], 3)
                if phase.endswith("_warm"):
                    self.assertEqual(group["prepare_ns"]["median"], 15.5)
                    self.assertEqual(group["prepare_ns"]["p95"], 29)
            for value in (bench.REQUEST, bench.GOAL, "Ready", str(bench.ROOT)):
                self.assertNotIn(value, json.dumps(report))
            process.wait.assert_awaited_once()

    async def test_explicit_language_is_scoped_and_requires_matching_greeting(self):
        for mode in bench.MODES:
            plain = list(map(json.loads, bench.commands(mode, 0)))
            tagged = list(map(json.loads, bench.commands(mode, 0, thai=True)))
            self.assertEqual(tagged[1].pop("language"), "th")
            self.assertEqual(tagged, plain)
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory)
            host = home / "vayun_lib-abc.exe"
            host.touch()
            with patch.dict(os.environ, {bench.THAI: "1"}):
                normal, _ = bench.command(home, host)
                tagged, _ = bench.command(home, host, thai=True)
            self.assertNotIn(bench.THAI, normal)
            self.assertEqual(tagged, {**normal, bench.THAI: "1"})
        for rust in (False, True):
            with self.assertRaises(ValueError):
                await exercise(child(rust, thai=True), rust)
            with self.assertRaises(ValueError):
                await bench.exercise(child(rust), perf_counter_ns(), rust, Mock(), Mock(), thai=True)

    async def test_fail_closed_on_teardown_or_worker_mismatch(self):
        for bad in ({"extra": True}, {"passed": 0}, {"closed": False}):
            with self.subTest(bad), self.assertRaises(ValueError):
                await exercise(child(True, **bad), True)
        for bad in ({"driver": True}, {"changed": True}, {"orphan": True}):
            with self.subTest(bad), self.assertRaises(ValueError):
                await exercise(child(False), False, **bad)
