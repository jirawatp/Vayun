"""qa/phase_bench.py without Windows: the plan, the order, the reports, and the workloads over a made-up process tree.

The end-to-end part runs the real workloads against the Python MCP server and worker of this checkout, on a host whose
counters are invented. It checks the protocol and the bookkeeping. It measures nothing.
"""

import asyncio
from contextlib import redirect_stderr, redirect_stdout
from importlib.util import find_spec
import io
import ipaddress
import json
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "qa"))
import phase_bench as kit
import phase_rules as rules
import phase_windows as windows
import phase_workloads as workloads
from test_phase_rules import report

# The reference MCP server is a test dependency of the bridge. Where it is not installed, the worker still runs.
WITH_MCP = unittest.skipUnless(find_spec("mcp") and find_spec("PIL"), "Needs the bridge's test packages")
STEADY = dict(processes=3, threads=14, handles=400, private=50_000_000, ws=80_000_000, ws_peak=81_000_000,
              private_peak=52_000_000, cpu_ms=0.0, io_read=1000, io_write=500, net_connections=2, net_remote=0,
              gpu_percent=0.0, gpu_memory=0)


class Refused(Exception):
    pass


class Tree:
    """A made-up run. Every reading adds a little CPU time, and a handle for as long as the paced work goes on."""

    def __init__(self, host):
        self.host, self.processes, self.readings, self.closed = host, [], 0, False

    async def start(self, argv, env, cwd, *, pipes=True):
        flow = subprocess.PIPE if pipes else subprocess.DEVNULL
        process = await asyncio.create_subprocess_exec(*map(str, argv), env=env, cwd=cwd, stdin=flow, stdout=flow,
                                                       stderr=subprocess.DEVNULL)
        self.processes.append(process)
        return process, 0.0

    def pids(self):
        return {process.pid for process in self.processes if process.returncode is None}

    def counters(self):
        self.readings += 1
        return {**STEADY, "cpu_ms": 15.0 * self.readings, "handles": 400 + self.readings, **self.host.odd}

    async def close(self):
        self.closed = True
        for process in self.processes:
            if process.returncode is None:
                process.kill()
            await process.wait()


class Computer:
    refused = Refused

    def __init__(self, **odd):
        self.odd, self.jobs = odd, []

    def headroom(self):
        pass

    def private(self):
        return ["someone", "their-pc"]

    def job(self):
        self.jobs.append(Tree(self))
        return self.jobs[-1]


class Pacer:
    launches = 0

    async def wait(self):
        self.launches += 1

    def started(self):
        pass


def short(kind, **more):
    return type(kind.__name__, (kind,), dict(cycles=6, period=0.01, burst=2, **more))


def built(label, digest="d"):
    return kit.Build(label, ROOT, ROOT / "vayun.exe", None, dict(digest=digest, bytes=1))


class Plan(unittest.TestCase):
    def test_the_plan_needs_no_windows_and_writes_nothing(self):
        text = subprocess.run([sys.executable, "-I", "-B", str(ROOT / "qa/phase_bench.py"), "plan", "--blocks", "4"],
                              capture_output=True, text=True, timeout=60, check=True).stdout
        for name in rules.WORKLOADS:
            self.assertIn(name, text)
        self.assertIn("Live models", text)

        code = ("import sys; sys.path.insert(0, sys.argv.pop(1)); import phase_bench; phase_bench.main(['plan']); "
                "assert not {'phase_windows', 'phase_workloads'} & set(sys.modules)")
        subprocess.run([sys.executable, "-B", "-c", code, str(ROOT / "qa")], capture_output=True, timeout=60, check=True)

    def test_the_time_counts_every_launch_gap(self):
        work = rules.WORKLOADS["mcp-drive"]
        self.assertEqual(kit.minutes(["mcp-drive"], 5) * 60, 20 * (2 * kit.GAP_S + work.seconds))

    def test_every_workload_has_its_work_and_every_metric_a_meaning(self):
        self.assertEqual(set(workloads.KINDS), set(rules.WORKLOADS))
        for work in rules.WORKLOADS.values():
            self.assertEqual(len(set(work.metrics)), len(work.metrics))
            self.assertLessEqual(set(work.metrics), set(rules.METRICS))


class Builds(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        (self.folder / "vayun.exe").write_bytes(b"MZ" * 10)
        (self.folder / "bridge/runtime").mkdir(parents=True)
        (self.folder / "bridge/runtime/python.exe").write_bytes(b"MZ")

    def test_the_identity_has_sizes_and_digests_and_no_path(self):
        build = kit.open_build(f"reference={self.folder}")
        self.assertEqual((build.identity["files"], build.identity["bytes"], build.identity["python"]), (2, 22, True))
        rules.check_private(build.identity)
        before = build.identity["digest"]
        (self.folder / "bridge/runtime/python.exe").write_bytes(b"ZM")
        self.assertNotEqual(kit.open_build(f"reference={self.folder}").identity["digest"], before)

    @unittest.skipIf(sys.platform == "win32", "Links need a privilege there")
    def test_an_installation_a_cargo_folder_and_a_link_are_refused_without_their_path(self):
        def link():
            (self.folder / "link").symlink_to(self.folder / "vayun.exe")

        for change in (lambda: (self.folder / "uninstall.exe").touch(), lambda: (self.folder / "deps").mkdir(), link):
            change()
            with self.assertRaises(SystemExit) as refused:
                kit.open_build(f"end={self.folder}")
            self.assertNotIn(str(self.folder), str(refused.exception))
            for name in ("uninstall.exe", "link"):
                (self.folder / name).unlink(missing_ok=True)
            if (self.folder / "deps").exists():
                (self.folder / "deps").rmdir()
        for text in ("end", "End=x", f"../end={self.folder}", f"end={self.folder / 'absent'}"):
            with self.assertRaises(SystemExit):
                kit.open_build(text)


class Session(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name)
        self.builds = [built("before", "a"), built("after", "b")]
        self.calls = []

    async def measure(self, kind, build, home, host, pacer, *, stage):
        self.calls.append(build.label)
        stage("paced work")
        if build.label == "after" and len(self.calls) == 6:
            raise ExceptionGroup("private text", [ValueError(str(home))])
        return dict(net_remote=0, leftover=0)

    def run_session(self, names, blocks=2, measure=None):
        reports = kit.prepare(self.out, self.builds, names, dict(windows_build=1))
        with redirect_stdout(io.StringIO()):
            asyncio.run(kit.session(self.builds, names, blocks, Computer(), Pacer(), self.out, reports,
                                    dict.fromkeys(rules.WORKLOADS), measure or self.measure))

    def saved(self):
        return [json.loads((self.out / f"{name}.json").read_text(encoding="utf8")) for name in ("before", "after")]

    def test_the_builds_take_turns_and_a_failed_run_stays_on_record(self):
        self.run_session(["mcp-drive"])
        self.assertEqual(self.calls, ["before", "after", "after", "before"] * 2)
        before, after = (report["workloads"]["mcp-drive"] for report in self.saved())
        self.assertEqual(before["session"], after["session"])
        self.assertEqual([(run["block"], run["slot"]) for run in after["runs"]], [(0, 1), (0, 2), (1, 1), (1, 2)])
        self.assertEqual(after["runs"][2], dict(block=1, slot=1, ok=False, stage="paced work", error="ValueError", metrics={}))
        rows = rules.compare(*self.saved())["rows"]
        self.assertIn(("mcp-drive", "failed_runs", rules.FAIL), {(r["workload"], r["metric"], r["verdict"]) for r in rows})

    def test_a_report_holds_no_path_and_no_name(self):
        self.run_session(["mcp-drive"])
        for name in ("before", "after"):
            text = (self.out / f"{name}.json").read_text(encoding="utf8")
            self.assertNotRegex(text, r"[/\\]|private text|someone")

        async def leaky(*args, **more):
            return dict(note="run of someone")

        with self.assertRaisesRegex(ValueError, "could be personal"):
            self.run_session(["worker"], measure=leaky)
        self.assertNotIn("someone", (self.out / "after.json").read_text(encoding="utf8"))

    def test_more_workloads_join_the_same_reports_and_none_is_measured_twice(self):
        self.run_session(["mcp-drive"], 1)
        self.run_session(["worker"], 1)
        self.assertEqual([set(report["workloads"]) for report in self.saved()], [{"mcp-drive", "worker"}] * 2)
        with self.assertRaisesRegex(SystemExit, "Already measured"):
            self.run_session(["worker"], 1)
        self.builds[1] = built("after", "c")
        with self.assertRaisesRegex(SystemExit, "another build"):
            self.run_session(["mcp-handoff"], 1)

    def test_a_build_that_never_works_ends_the_workload_after_one_block(self):
        async def broken(kind, build, *args, stage, **more):
            self.calls.append(build.label)
            if build.label == "after":
                raise OSError("private text")
            return {}

        self.run_session(["mcp-drive"], 5, broken)
        self.assertEqual(len(self.calls), 4)
        self.assertEqual(self.saved()[1]["workloads"]["mcp-drive"]["blocks"], 1)

    def test_lack_of_room_on_the_computer_is_not_held_against_a_build(self):
        async def full(*args, **more):
            raise Refused("Insufficient memory headroom")

        with self.assertRaises(Refused):
            self.run_session(["mcp-drive"], measure=full)
        for report in self.saved():
            self.assertEqual((report["workloads"], report["interrupted"]), ({}, [dict(workload="mcp-drive", runs=0)]))

    def test_the_driver_alone_has_no_counterpart_before_phase_1(self):
        self.builds[0] = self.builds[0]._replace(python=ROOT)
        self.run_session(["driver-pipe"])
        self.assertEqual(self.calls, [])
        self.assertEqual([set(report["no_counterpart"]) for report in self.saved()], [{"driver-pipe"}] * 2)


class Verdict(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def compare(self, reference, end, *more):
        paths = [self.folder / "reference.json", self.folder / "end.json"]
        for path, content in zip(paths, (reference, end)):
            path.write_text(json.dumps(content), encoding="utf8")
        self.text = io.StringIO()
        with redirect_stdout(self.text), redirect_stderr(self.text):
            return kit.main(["compare", *map(str, paths), *more])

    def test_the_exit_code_tells_pass_fail_and_blocked_apart(self):
        saved = self.folder / "verdict.json"
        self.assertEqual(self.compare(report("reference"), report("end", 0.9), "--json", str(saved)), 0)
        self.assertIn("not a permission", self.text.getvalue())
        self.assertIn("Live models", self.text.getvalue())
        self.assertEqual(json.loads(saved.read_text(encoding="utf8"))["verdict"], "pass")
        self.assertEqual(self.compare(report("reference"), report("end", 1.1)), 1)
        blocked = report("end", 0.9)
        blocked["workloads"]["worker"]["runs"][0]["metrics"]["gpu_memory_peak"] = None
        self.assertEqual(self.compare(report("reference"), blocked), 2)
        self.assertRegex(self.text.getvalue(), r"worker +gpu_memory_peak .* missing")

    def test_half_a_report_or_the_wrong_order_is_no_verdict(self):
        self.assertEqual(self.compare(report("end"), report("reference")), 2)
        self.assertEqual(self.compare({}, report("end")), 2)
        self.assertEqual(self.compare([1], report("end")), 2)
        self.assertNotIn(str(self.folder), self.text.getvalue())


class Workloads(unittest.TestCase):
    """The real clients and scripts, a real MCP server or worker, invented counters."""

    def setUp(self):
        if sys.platform == "win32":
            self.skipTest("The stand-in build is a shell script")
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name) / "home"
        self.home.mkdir()
        exe = Path(folder.name) / "vayun.exe"
        # What vayun.exe --mcp starts in a build with Python: the MCP server, with the arguments passed on.
        exe.write_text(f'#!/bin/sh\nshift\ncd "{ROOT / "bridge"}" || exit 1\n'
                       f'exec "{sys.executable}" -B -m tests.mcp_reference.mcp_server "$@"\n', encoding="utf8")
        exe.chmod(0o755)
        self.build = SimpleNamespace(label="reference", folder=ROOT, exe=exe, python=sys.executable)

    def measure(self, name, **odd):
        self.host, self.pacer, self.stages = Computer(**odd), Pacer(), []
        return asyncio.run(asyncio.wait_for(workloads.measure(
            short(workloads.KINDS[name]), self.build, self.home, self.host, self.pacer, idle=0, settle=0,
            stage=self.stages.append), 60))

    def check(self, name):
        values = self.measure(name)
        self.assertEqual(set(rules.WORKLOADS[name].metrics) - set(values), set())
        self.assertEqual(set(values) - set(rules.WORKLOADS[name].metrics), {"leftover", "net_remote"})
        self.assertEqual((values["leftover"], values["net_remote"]), (0, 0))
        self.assertEqual(self.pacer.launches, rules.WORKLOADS[name].launches)
        self.assertTrue(all(job.closed and not job.pids() for job in self.host.jobs))
        rules.check_private(values)
        return values

    @WITH_MCP
    def test_handoff(self):
        values = self.check("mcp-handoff")
        self.assertEqual([len(values[name]) for name in ("begin_ms", "cancel_ms", "reconnect_ms")], [6, 8, 8])
        self.assertGreater(values["net_bytes"], 1000)

    @WITH_MCP
    def test_drive(self):
        values = self.check("mcp-drive")
        self.assertEqual([len(values[name]) for name in ("observe_ms", "plan_ms", "stop_ms")], [6, 6, 14])

    @WITH_MCP
    def test_decision_with_the_age_of_each_picture(self):
        values = self.check("mcp-decision")
        self.assertEqual(len(values["frame_age_ms"]), 6 * 4)
        self.assertGreater(min(values["frame_age_ms"]), 0)

    def test_worker(self):
        values = self.check("worker")
        self.assertEqual([len(values[name]) for name in ("task_ms", "approval_ms", "stop_ms")], [6, 8, 8])
        self.assertNotIn("net_bytes", values)

    def test_the_counters_of_the_whole_tree_become_the_metrics(self):
        values = self.measure("worker")
        # Six cycles read the counters six times, with a handle more each time: the last three are three higher.
        self.assertEqual((values["growth_handles"], values["growth_private"]), (3, 0))
        self.assertEqual((values["private_idle"], values["private_peak"]), (50_000_000, 52_000_000))
        self.assertEqual((values["cpu_start_ms"], values["cpu_idle_ms"], values["cpu_active_ms"]), (15.0, 15.0, 105.0))
        self.assertGreater(values["handles_peak"], values["handles_idle"])

    def test_a_missing_gpu_counter_stays_missing_and_an_outside_connection_is_kept(self):
        values = self.measure("worker", gpu_percent=None, gpu_memory=None, net_remote=1)
        for name in ("gpu_idle_percent", "gpu_active_percent", "gpu_memory_idle", "gpu_memory_peak", "gpu_memory_stopped"):
            self.assertIsNone(values[name])
        self.assertEqual(values["net_remote"], 1)

    def test_a_build_that_answers_wrongly_fails_and_everything_it_started_ends(self):
        self.build.exe.write_text("#!/bin/sh\necho '{\"id\":1,\"result\":{}}'\nexec sleep 60\n", encoding="utf8")
        with self.assertRaises(Exception):
            self.measure("mcp-drive")
        self.assertEqual(self.stages, ["cold start"])
        self.assertTrue(self.host.jobs[0].closed and not self.host.jobs[0].pids())

    def test_no_key_proxy_or_switch_of_the_person_reaches_a_build(self):
        outside = dict(SYSTEMROOT="C:/Windows", OPENAI_API_KEY="made-up", HTTPS_PROXY="made-up", VAYUN_BRIDGE_DIR="made-up",
                       PATH="made-up", USERPROFILE="made-up", PYTHONPATH="made-up")
        with patch.dict("os.environ", outside, clear=True):
            env = workloads.environment(self.home)
        self.assertNotIn("made-up", env.values())
        self.assertEqual((env["VAYUN_HOME"], env["USERPROFILE"]), (str(self.home),) * 2)

    def test_demo_settings_keep_every_question_and_every_pause(self):
        settings = workloads.SETTINGS
        self.assertTrue(settings["confirmAll"] and settings["confirmRisky"] and settings["pauseOnInput"])
        self.assertEqual((settings["model"]["provider"], settings["mode"]), ("demo", "dry"))
        self.assertFalse(settings["checkUpdates"] or settings["micOn"] or settings["voiceOn"] or settings["keepHistory"])


class WindowsTables(unittest.TestCase):
    """The parts of the Windows module that only read what Windows filled in."""

    def test_connections_are_split_at_this_computer(self):
        def v4(state, local, remote, pid):
            return struct.pack("<6I", state, int.from_bytes(ipaddress.IPv4Address(local).packed, "little"), 1,
                               int.from_bytes(ipaddress.IPv4Address(remote).packed, "little"), 1, pid)

        def v6(state, local, remote, pid):
            return struct.pack("<16s2I16s4I", ipaddress.IPv6Address(local).packed, 0, 1,
                               ipaddress.IPv6Address(remote).packed, 0, 1, state, pid)

        rows = [v4(5, "127.0.0.1", "127.0.0.1", 7), v4(2, "127.0.0.1", "0.0.0.0", 7), v4(5, "192.0.2.1", "192.0.2.9", 8)]
        table = list(windows.tcp_rows(struct.pack("<I", 3) + b"".join(rows) + b"rest", 4))
        self.assertEqual(windows.connections(table, {7}), (1, 0))
        self.assertEqual(windows.connections(table, {7, 8}), (1, 1))
        rows = [v6(5, "::1", "::1", 7), v6(2, "::", "::", 7), v6(5, "::ffff:127.0.0.1", "::ffff:127.0.0.1", 7),
                v6(5, "2001:db8::1", "2001:db8::2", 7), v6(2, "::1", "::", 7)]
        table = list(windows.tcp_rows(struct.pack("<I", 5) + b"".join(rows), 6))
        self.assertEqual(windows.connections(table, {7}), (2, 2))  # The open port and the connection to outside.

    def test_gpu_use_is_summed_for_the_run_and_unknown_when_one_part_is(self):
        items = [("pid_70_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 0, 1.5), ("pid_7_luid_0x0_0x1_phys_0", 1, 2.0),
                 ("pid_7_luid_0x0_0x1_phys_1", 0, 0.5)]
        self.assertEqual(windows.gpu_total(items, {7}), 2.5)
        self.assertEqual(windows.gpu_total(items, {9}), 0)
        self.assertIsNone(windows.gpu_total([*items, ("pid_7_x", 0xC0000BC6, 0.0)], {7}))

    @unittest.skipIf(sys.platform == "win32", "Would put the tests under the caps")
    def test_measuring_is_refused_elsewhere(self):
        with self.assertRaisesRegex(SystemExit, "64-bit Windows"):
            windows.Host()


if __name__ == "__main__":
    unittest.main()
