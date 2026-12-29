"""qa/phase_bench.py without Windows: the plan, the order, the reports, and the workloads over a made-up process tree.

The end-to-end part runs the real workloads against the Python MCP server and worker of this checkout, on a host whose
counters are invented. It checks the protocol and the bookkeeping. It measures nothing.
"""

import ast
import asyncio
import ctypes as ct
from contextlib import redirect_stderr, redirect_stdout
from importlib.util import find_spec
import io
import ipaddress
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, patch

ROOT = Path(__file__).resolve().parents[2]
STAND_INS = Path(__file__).with_name("phase_stand_ins.py")
sys.path.insert(0, str(ROOT / "qa"))
import bench_window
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

    def __init__(self, cpu_percent=10, **odd):
        self.cpu_percent, self.odd, self.jobs = cpu_percent, odd, []
        self.window = SimpleNamespace(front=AsyncMock(), close=AsyncMock())

    def headroom(self):
        pass

    def machine(self):
        return dict(windows_build=1)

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
        self.assertRegex(text, r"question .* 1 metric   a question")
        self.assertIn("Before the first block of a workload each build is started once, the end build first", text)

        code = ("import sys; sys.path.insert(0, sys.argv.pop(1)); import phase_bench; phase_bench.main(['plan']); "
                "assert not {'phase_windows', 'phase_workloads'} & set(sys.modules)")
        subprocess.run([sys.executable, "-B", "-c", code, str(ROOT / "qa")], capture_output=True, timeout=60, check=True)

    def test_the_time_counts_the_gaps_that_no_work_fills(self):
        # The run before the first block has no warm start, and `window` never has one.
        for name, gaps, untimed in (("mcp-drive", 1, 1), ("desktop-demo", 2, 2), ("window", 1, 2), ("question", 1, 1)):
            self.assertAlmostEqual(kit.minutes([name], 5) * 60, 20 * (gaps * kit.GAP_S + rules.WORKLOADS[name].seconds)
                                   + 2 * untimed * kit.GAP_S)

    def test_the_guide_gives_the_times_of_the_plan(self):
        text = (ROOT / "qa/windows-runtime/phase-bench.md").read_text(encoding="utf8")
        evenings = re.findall(r"@Run ((?:--only \S+ +)+)# about ([\d.]+) hours?", text)
        told = [(re.findall(r"--only (\S+)", only), float(hours)) for only, hours in evenings]
        self.assertEqual(sorted(name for names, _ in told for name in names), sorted(rules.WORKLOADS))
        for names, hours in told:
            self.assertAlmostEqual(kit.minutes(names, kit.BLOCKS) / 60, hours, delta=0.06, msg=names)
        whole = re.search(r"about ([\d.]+) hours for the seven workloads\s+of Phase 1 and ([\d.]+) hours", text)
        phase_1 = [name for name, work in rules.WORKLOADS.items() if not work.needs]
        for names, hours in ((phase_1, whole[1]), (rules.WORKLOADS, whole[2])):
            self.assertAlmostEqual(kit.minutes(names, kit.BLOCKS) / 60, float(hours), delta=0.06)

    def test_the_digest_of_the_kit_covers_every_file_it_imports(self):
        """Also what is imported late, or only on Windows, so the sources are read and nothing is run."""
        roots = [ROOT / "qa", ROOT / "scripts", ROOT / "bridge"]

        def files(module, base):
            parts = module.split(".")
            for n in range(1, len(parts) + 1):  # A package runs its own file before the module in it.
                path = base.joinpath(*parts[:n])
                yield from (found for found in (path.with_suffix(".py"), path / "__init__.py") if found.is_file())

        waiting, seen = [ROOT / "qa/phase_bench.py"], set()
        while waiting:
            path = waiting.pop()
            if path in seen:
                continue
            seen.add(path)
            for node in ast.walk(ast.parse(path.read_text(encoding="utf8"))):
                if isinstance(node, ast.Import):
                    names, bases = [alias.name for alias in node.names], roots
                elif isinstance(node, ast.ImportFrom):
                    module = node.module or ""
                    names = [module, *(f"{module}.{alias.name}".lstrip(".") for alias in node.names)]
                    bases = [path.parents[node.level - 1]] if node.level else roots
                else:
                    continue
                waiting += [found for name in names if name for base in bases for found in files(name, base)]
        seen = {path.relative_to(ROOT).as_posix() for path in seen}
        self.assertLessEqual({"bridge/openskydive_bridge/session.py", "qa/bench_remote_demo.py"}, seen)
        self.assertLessEqual(seen, set(kit.kit_files()))
        self.assertIn("bridge/openskydive_bridge/providers.json", kit.kit_files())  # Read by the import of a module.
        self.assertTrue(all((ROOT / name).is_file() for name in kit.kit_files()))

    def test_the_table_for_the_owner_names_every_metric_and_the_work_that_gives_it(self):
        text = (ROOT / "qa/windows-runtime/phase-bench.md").read_text(encoding="utf8")
        rows = [[cell.strip() for cell in line.strip("|").split("|")] for line in
                text.split("## What is measured", 1)[1].split("\n## ", 1)[0].splitlines() if line.startswith("| ")][1:]
        points = {row[0]: (set(re.findall(r"`(\w+)`", row[1])), row[2]) for row in rows}
        self.assertEqual({point: names for point, (names, _) in points.items() if names},
                         {topic: set(names) for topic, names in rules.TOPICS.items()})
        for topic, (names, where) in points.items():
            giving = {name for name, work in rules.WORKLOADS.items() if names & set(work.metrics)}
            if giving:  # The size comes from the folders, and what must stay at zero from every run.
                named = set(re.findall(r"`([\w-]+)`", where))
                self.assertEqual(set(rules.WORKLOADS) - named if where.startswith("every one") else named, giving, topic)

    def test_a_new_window_gets_back_every_name_that_the_later_steps_use(self):
        steps = (ROOT / "qa/windows-runtime/phase-bench.md").read_text(encoding="utf8").split("\n## 4. ", 1)[1]
        names, *later = re.findall(r"^```powershell\n(.*?)^```", steps, re.M | re.S)
        def given(block):
            return set(re.findall(r"\$(\w+) =", block))
        self.assertLessEqual({"Kit", "Work", "Py", "Reference", "End", "Report"}, given(names))
        for block in (names, *later):
            used = set(re.findall(r"[$@](\w+)\b(?!:)", block)) - {"LASTEXITCODE"}
            self.assertLessEqual(used, given(names) | given(block), block)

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

    def test_the_report_names_the_largest_files_and_adds_up_the_rest(self):
        (self.folder / "LICENSE").write_bytes(b"x" * 5)
        build = kit.open_build(f"reference={self.folder}")
        with patch.object(kit, "LARGEST", 2):
            found = kit.package(build.sizes, ())
        self.assertEqual(found, dict(largest=[["vayun.exe", 20], ["LICENSE", 5]], others=[1, 2]))
        found = kit.package({"bridge/run~time/someone.pyd": 7, f"{'long/' * 40}end.dll": 3}, ["Someone"])
        self.assertEqual(found["largest"][0], ["file 1", 7])  # A file can carry the name of the person.
        self.assertTrue(found["largest"][1][0].endswith("long > end.dll"))
        rules.check_private(found, ["someone"])
        self.assertEqual(kit.package({"a/b~c": 1}, ())["largest"], [["a > b_c", 1]])

    @unittest.skipIf(sys.platform == "win32", "Links need a privilege there")
    def test_an_installation_a_cargo_folder_and_a_link_are_refused_without_their_path(self):
        def link():
            (self.folder / "link").symlink_to(self.folder / "vayun.exe")

        for change in (lambda: (self.folder / "uninstall.exe").touch(), lambda: (self.folder / "deps").mkdir(), link,
                       lambda: (self.folder / ".cargo-lock").touch()):
            change()
            with self.assertRaises(SystemExit) as refused:
                kit.open_build(f"end={self.folder}")
            self.assertNotIn(str(self.folder), str(refused.exception))
            for name in ("uninstall.exe", "link", ".cargo-lock"):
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
        self.calls, self.untimed = [], []

    async def measure(self, kind, build, home, host, pacer, *, stage, untimed):
        if untimed:
            self.untimed.append(build.label)
            return dict(net_remote=0, leftover=0)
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

    def test_each_build_is_started_once_before_the_first_block_as_before_every_other_block(self):
        order = []

        async def noted(kind, build, *args, stage, untimed):
            order.append((build.label, untimed))
            return dict(net_remote=0, leftover=0)

        self.run_session(["mcp-drive"], measure=noted)
        first, *blocks = [order[n:n + 4] for n in (0, 2, 6)]
        self.assertEqual(first[:2], [("after", True), ("before", True)])
        self.assertEqual([label for label, _ in first[:2]], [label for label, _ in blocks[0][2:]])
        self.assertFalse(any(untimed for block in blocks for _, untimed in block))
        for report in self.saved():
            entry = report["workloads"]["mcp-drive"]
            self.assertEqual(entry["untimed"], [dict(ok=True, metrics=dict(net_remote=0, leftover=0))])
            self.assertEqual((len(entry["runs"]), report["protocol"]["untimed_starts"]), (4, 1))

    def test_a_failure_before_the_first_block_counts_and_the_blocks_still_run(self):
        async def first_fails(kind, build, *args, stage, untimed):
            stage("cold start")
            if untimed and build.label == "after":
                raise TimeoutError
            return dict(net_remote=0, leftover=0)

        self.run_session(["mcp-drive"], measure=first_fails)
        entry = self.saved()[1]["workloads"]["mcp-drive"]
        self.assertEqual(entry["untimed"], [dict(ok=False, stage="cold start", error="TimeoutError", metrics={})])
        self.assertEqual(len(entry["runs"]), 4)
        row = next(row for row in rules.compare(*self.saved())["rows"] if row["metric"] == "failed_runs")
        self.assertEqual((row["verdict"], row["reference"], row["end"]), (rules.FAIL, 0, 1))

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
        async def broken(kind, build, *args, stage, untimed):
            if not untimed:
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
            self.assertEqual((report["workloads"], report["interrupted"]), ({}, [dict(workload="mcp-drive", runs=0, failed=0)]))

    def test_memory_running_short_during_a_run_ends_it_and_is_not_held_against_a_build(self):
        ended = []

        async def long(*args, **more):
            try:
                await asyncio.sleep(60)
            finally:
                await asyncio.sleep(0)  # Ending the programs takes a moment, and the kit has to wait for it.
                ended.append(True)

        with (patch.object(kit, "WATCH_S", 0.01), patch.object(kit, "RUN_LIMIT_S", 2),
              patch.object(Computer, "headroom", side_effect=[None, Refused("Low")])):
            with self.assertRaises(Refused):
                self.run_session(["mcp-drive"], measure=long)
        self.assertEqual(ended, [True])
        self.assertEqual(self.saved()[0]["workloads"], {})

    def test_a_run_that_never_ends_is_a_failed_run(self):
        async def long(*args, stage, **more):
            stage("idle")
            await asyncio.sleep(60)

        with patch.object(kit, "RUN_LIMIT_S", 0.01):
            self.run_session(["mcp-drive"], 1, long)
        run = self.saved()[1]["workloads"]["mcp-drive"]["runs"][0]
        self.assertEqual((run["ok"], run["stage"], run["error"]), (False, "idle", "TimeoutError"))

    def test_stopping_the_kit_does_not_hide_a_run_that_failed(self):
        async def stopped(kind, build, *args, untimed, **more):
            if untimed:
                return dict(net_remote=0, leftover=0)
            self.calls.append(build.label)
            if len(self.calls) == 3:
                raise asyncio.CancelledError
            if build.label == "after":
                raise ValueError
            return dict(net_remote=0, leftover=0)

        with self.assertRaises(asyncio.CancelledError):
            self.run_session(["mcp-drive"], measure=stopped)
        self.assertEqual([report["interrupted"] for report in self.saved()],
                         [[dict(workload="mcp-drive", runs=1, failed=0)], [dict(workload="mcp-drive", runs=1, failed=1)]])

        async def at_once(kind, build, *args, untimed, **more):
            raise ValueError if untimed and build.label == "after" else asyncio.CancelledError

        with self.assertRaises(asyncio.CancelledError):  # Before the first block it does not hide one either.
            self.run_session(["worker"], measure=at_once)
        self.assertEqual(self.saved()[1]["interrupted"][1:], [dict(workload="worker", runs=0, failed=1)])

    def test_the_driver_alone_has_no_counterpart_before_phase_1(self):
        self.builds[0] = self.builds[0]._replace(python=ROOT)
        self.run_session(["driver-pipe"])
        self.assertEqual(self.calls, [])
        self.assertEqual([set(report["no_counterpart"]) for report in self.saved()], [{"driver-pipe"}] * 2)


class Run(unittest.TestCase):
    """The run command as a whole, with an invented computer and invented runs."""

    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        for name in ("before", "after"):
            (self.folder / name).mkdir()
            (self.folder / name / "vayun.exe").write_text(name, encoding="utf8")

    def run_kit(self, *labels, more=(), host=Computer):
        async def measure(*args, **more):
            return dict(net_remote=0, leftover=0)

        argv = ["run", "--out", str(self.folder / "out"), "--only", "worker", "--blocks", "1", *more]
        for label, name in zip(labels, ("before", "after")):
            argv += ["--build", f"{label}={self.folder / name}"]
        with (patch.object(kit, "find_spec", return_value=True), patch.object(kit, "Gap"), redirect_stdout(io.StringIO()),
              patch.object(windows, "Host", host), patch.object(workloads, "measure", measure),
              patch.dict(sys.modules, profile_mcp_calls=SimpleNamespace(Pacer=Pacer))):  # The real one needs mcp.
            return kit.main(argv)

    def test_it_writes_one_report_for_each_build(self):
        self.assertEqual(self.run_kit("before", "after"), 0)
        reports = [json.loads((self.folder / f"out/{name}.json").read_text(encoding="utf8")) for name in ("before", "after")]
        self.assertEqual([report["role"] for report in reports], ["reference", "end"])
        self.assertEqual([len(report["workloads"]["worker"]["runs"]) for report in reports], [2, 2])
        self.assertEqual(rules.compare(*reports)["verdict"], "blocked")

    def test_one_build_can_take_both_places_and_says_so(self):
        self.assertEqual(self.run_kit("before", more=["--itself"]), 0)
        reports = [json.loads((self.folder / f"out/{name}.json").read_text(encoding="utf8"))
                   for name in ("before", "before-again")]
        self.assertEqual([(report["role"], report["itself"]) for report in reports], [("reference", True), ("end", True)])
        self.assertEqual(rules.compare(*reports)["verdict"], "itself")
        with self.assertRaisesRegex(SystemExit, "one build with --itself"):
            self.run_kit("before", "after", more=["--itself"])
        with self.assertRaisesRegex(SystemExit, "another build"):  # A later evening without the switch.
            self.run_kit("before", "after")

    def test_a_run_without_the_cpu_cap_tells_the_computer_and_the_report(self):
        hosts = []

        def host(*args):
            hosts.append(Computer(*args))
            return hosts[-1]

        self.assertEqual(self.run_kit("before", "after", more=["--without-cpu-cap"], host=host), 0)
        with self.assertRaisesRegex(SystemExit, "another build, kit or computer"):  # Never into the same report.
            self.run_kit("before", "after", host=host)
        self.assertEqual([made.cpu_percent for made in hosts], [100, 10])
        report = json.loads((self.folder / "out/after.json").read_text(encoding="utf8"))
        self.assertEqual((report["protocol"]["cpu_percent"], report["protocol"]["memory_mib"]), (100, 1920))

    def test_a_build_named_after_the_person_is_refused_before_anything_runs(self):
        with self.assertRaisesRegex(SystemExit, "without the name"):
            self.run_kit("before", "someone-build")
        self.assertEqual(list((self.folder / "out").iterdir()), [])

    def test_the_test_window_is_built_first_and_open_only_around_the_work_that_needs_it(self):
        with patch.object(bench_window, "EXE", self.folder / "none"), self.assertRaisesRegex(SystemExit, "cargo build"):
            self.run_kit("before", "after", more=["--only", "window"])

        async def work():
            raise KeyError

        for names, opened in ((["worker"], 0), (["worker", "window"], 1)):
            host = Computer()
            with self.assertRaises(KeyError):
                asyncio.run(kit.opened(host, names, work()))
            self.assertEqual((host.window.front.await_count, host.window.close.await_count), (opened, 1))

    def test_a_start_that_failed_is_followed_by_the_same_gap(self):
        class Paced:
            ready, waited, begun = 0, 0, 0

            async def wait(self):
                self.waited += 1

            def started(self):
                self.ready, self.begun = 1, self.begun + 1

        async def twice(gap):
            await gap.wait()  # Nothing says that this start succeeded.
            await gap.wait()

        paced = Paced()
        with patch.object(kit.asyncio, "sleep", AsyncMock()) as sleep:
            asyncio.run(twice(kit.Gap(paced)))
        self.assertEqual((paced.waited, paced.begun, [call.args[0] for call in sleep.await_args_list]), (2, 2, [0, 1]))


class Verdict(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def compare(self, reference, end, *more, command="compare"):
        paths = [self.folder / "reference.json", self.folder / "end.json"]
        for path, content in zip(paths, (reference, end)):
            path.write_text(json.dumps(content), encoding="utf8")
        self.text = io.StringIO()
        with redirect_stdout(self.text), redirect_stderr(self.text):
            return kit.main([command, *map(str, paths), *more])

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

    def test_a_build_against_itself_prints_its_noise_and_never_a_verdict(self):
        pair = report("reference"), report("end")
        for side in pair:
            side.update(itself=True)
            side["identity"]["digest"] = "one"
        for run in pair[1]["workloads"]["worker"]["runs"]:
            run["metrics"]["handles_idle"] = 50
        for command in ("compare", "summary"):
            self.assertEqual(self.compare(*pair, command=command), 2)
            self.assertRegex(self.text.getvalue(), r"worker +handles_idle +value +100\S* +50\S* +50\.\d% +a false difference")
            self.assertIn("1 show a difference that is not there", self.text.getvalue())
            self.assertNotIn("passed", self.text.getvalue())

    def test_the_summary_says_better_or_not_for_a_reader_and_keeps_the_open_points(self):
        end = report("end", 0.9)
        self.assertEqual(self.compare(report("reference"), end, command="summary"), 0)
        self.assertIn("| Start | new profile, process start to the first usable answer | worker |", self.text.getvalue())
        self.assertNotIn("Not better", self.text.getvalue().split("**Better**")[0].split("\n\n", 1)[1])
        for run in end["workloads"]["worker"]["runs"]:
            run["metrics"]["private_idle"] = 3 * 2**20
        self.assertEqual(self.compare(report("reference"), end, command="summary"), 1)
        first = self.text.getvalue().split("**Not better, or not shown**")[1].split("**Better**")[0]
        self.assertRegex(first, r"Memory, steady \| private bytes, idle \| worker \| 100 bytes \| 3\.0 MiB \| NO, WORSE")
        self.assertIn("Live models", self.text.getvalue())
        self.assertIn("FAIL", self.text.getvalue())

    def test_the_times_without_the_cap_stand_next_to_the_others(self):
        def pair(percent, scale):
            made = report("reference"), report("end", scale)
            for side in made:
                side["protocol"]["cpu_percent"] = percent
            return made

        def summary(*reports):
            paths = [self.folder / f"{n}.json" for n in range(len(reports))]
            for path, content in zip(paths, reports):
                path.write_text(json.dumps(content), encoding="utf8")
            self.text = io.StringIO()
            with redirect_stdout(self.text), redirect_stderr(self.text):
                return kit.main(["summary", *map(str, paths)])

        self.assertEqual(summary(*pair(10, 0.5), *pair(100, 0.9)), 0)
        capped, free = self.text.getvalue().split("**The times without the CPU cap**")
        self.assertIn("| yes |", capped)
        rows = [line.split("|") for line in free.split("\n\n")[1].splitlines()[2:]]
        self.assertEqual({row[2].strip() for row in rows}, {
            metric.about for name, metric in rules.METRICS.items() if metric.unit in ("ms", "1/s")})
        # Worse without the cap is worse, although it is better with it.
        self.assertEqual(summary(*pair(10, 0.5), *pair(100, 1.5)), 1)
        self.assertEqual(summary(*pair(10, 0.5), *pair(10, 0.5)), 2)
        self.assertIn("without the CPU cap", self.text.getvalue())
        self.assertEqual(summary(*pair(10, 0.5), report("reference")), 2)

    def test_numbers_are_written_as_a_person_writes_them(self):
        for value, unit, text in ((1234.5, "ms", "1.23 s"), (12.345, "ms", "12.3 ms"), (2500, "ms CPU", "2.50 s CPU"),
                                  (2048, "bytes", "2.0 KiB"), (-3 * 2**20, "bytes", "-3.0 MiB"), (7, "handles", "7 handles"),
                                  (3.5, "% of one core", "3.5% of one core"), (None, "ms", "-"), (0, "bytes", "0 bytes")):
            self.assertEqual(kit.readable(value, unit), text)

    def test_a_verdict_that_cannot_be_saved_does_not_look_like_a_worse_build(self):
        saved = self.folder / "verdict.json"
        saved.write_text("earlier", encoding="utf8")
        self.assertEqual(self.compare(report("reference"), report("end", 0.9), "--json", str(saved)), 2)
        self.assertEqual(saved.read_text(encoding="utf8"), "earlier")
        with patch.object(kit, "report_result", side_effect=BrokenPipeError):  # As in "compare ... | head".
            self.assertEqual(self.compare(report("reference"), report("end", 0.9)), 2)
        self.assertNotIn(str(self.folder), self.text.getvalue())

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
        # What vayun.exe --mcp starts in a build with Python: the MCP server, with the arguments passed on. Without
        # arguments it is the desktop app.
        exe.write_text(f'#!/bin/sh\n[ $# = 0 ] && exec "{sys.executable}" -B "{STAND_INS}" desktop\n'
                       f'shift\ncd "{ROOT / "bridge"}" || exit 1\n'
                       f'exec "{sys.executable}" -B -m tests.mcp_reference.mcp_server "$@"\n', encoding="utf8")
        exe.chmod(0o755)
        self.build = SimpleNamespace(label="reference", folder=ROOT, exe=exe, python=sys.executable)

    def measure(self, name, untimed=False, **odd):
        return self.measure_kind(short(workloads.KINDS[name]), untimed, **odd)

    def measure_kind(self, kind, untimed=False, **odd):
        self.host, self.pacer, self.stages = Computer(**odd), Pacer(), []
        self.host.window = bench_window.BenchWindow(Refused, (sys.executable, "-B", STAND_INS, "window",
                                                             self.home.parent / "screen"))

        async def run():
            try:
                return await asyncio.wait_for(workloads.measure(
                    kind, self.build, self.home, self.host, self.pacer, idle=0, settle=0,
                    stage=self.stages.append, untimed=untimed), 60)
            finally:
                await self.host.window.close()

        return asyncio.run(run())

    def check(self, name):
        values = self.measure(name)
        self.assertEqual(set(rules.WORKLOADS[name].metrics) - set(values), set())
        self.assertEqual(set(values) - set(rules.WORKLOADS[name].metrics), {"leftover", "net_remote"})
        self.assertEqual((values["leftover"], values["net_remote"]), (0, 0))
        self.assertEqual(self.pacer.launches, rules.WORKLOADS[name].launches)
        self.assertLessEqual(set(self.stages), set(rules.STAGES))
        self.assertTrue(all(job.closed and not job.pids() for job in self.host.jobs))
        rules.check_private(values)
        return values

    @WITH_MCP
    def test_handoff(self):
        values = self.check("mcp-handoff")
        self.assertEqual([len(values[name]) for name in ("begin_ms", "cancel_ms", "reconnect_ms")], [6, 8, 8])
        self.assertGreater(values["net_bytes"], 1000)
        # Every task is one message and so is every stop. The rest are the first lines of the connections.
        self.assertGreaterEqual(values["net_requests"], 2 * 8 + 8)

    @WITH_MCP
    def test_drive(self):
        values = self.check("mcp-drive")
        self.assertEqual([len(values[name]) for name in ("observe_ms", "plan_ms", "stop_ms")], [6, 6, 14])

    @WITH_MCP
    def test_decision_with_the_age_of_each_picture(self):
        values = self.check("mcp-decision")
        self.assertEqual(len(values["frame_age_ms"]), 6 * 4)
        self.assertGreater(min(values["frame_age_ms"]), 0)

    @WITH_MCP
    def test_the_desktop_app_in_demo(self):
        values = self.check("desktop-demo")
        self.assertEqual([len(values[name]) for name in ("observe_ms", "approval_ms", "handoff_ms", "reconnect_ms")],
                         [8, 6, 6, 8])

    @WITH_MCP
    def test_the_app_looks_at_the_test_window(self):
        values = self.check("window")
        self.assertEqual([len(values[name]) for name in ("observe_new_ms", "observe_ms", "picture_age_ms", "begin_ms")], [6] * 4)
        self.assertEqual((values["labels_missed"], values["stale_frames"]), (0, 0))
        self.assertGreater(values["net_bytes"], 10_000)  # The pictures.
        self.assertTrue(all(0 <= age < 5000 for age in values["picture_age_ms"]))

    @WITH_MCP
    def test_a_name_left_out_and_a_picture_from_before_are_counted(self):
        (self.home.parent / "blind").touch()
        self.assertEqual(self.measure("window")["labels_missed"], 1)
        (self.home.parent / "stale").touch()
        for path in sorted(self.home.rglob("*"), reverse=True):
            path.rmdir() if path.is_dir() else path.unlink()
        with self.assertRaises(workloads.Unexpected):  # The very first picture has to be the one asked for.
            self.measure("window")

    @WITH_MCP
    def test_a_question_is_timed_until_the_page_has_it(self):
        values = self.check("question")
        self.assertEqual(len(values["shown_ms"]), 8)
        self.assertEqual(self.stages, ["cold start", "questions"])

    @WITH_MCP
    def test_the_start_before_the_first_block_opens_everything_once_and_gives_no_times(self):
        base = self.home.parent
        for name, launches in (("mcp-drive", 1), ("desktop-demo", 2), ("window", 2), ("question", 1), ("worker", 1)):
            with self.subTest(name), TemporaryDirectory(dir=base) as home:
                self.home = Path(home) / "home"
                self.home.mkdir()
                self.assertEqual(self.measure(name, untimed=True), dict(leftover=0, net_remote=0))
                self.assertEqual(self.pacer.launches, launches)
                self.assertLessEqual(set(self.stages), set(rules.STAGES))
                # The first look at a window opens the driver, so it belongs to what is loaded here.
                self.assertIn("questions" if name == "question" else "requests", self.stages)
                self.assertNotIn("paced work", self.stages)
                self.assertTrue(all(job.closed and not job.pids() for job in self.host.jobs))

    def test_the_only_look_that_gets_a_yes_is_the_one_at_the_test_window(self):
        head = "Vayun needs your permission for this step.\n\n"
        for share in ("the window image and text recognized locally from it",
                      "the window image and text recognized locally from it, or instead of that text the names, states and "
                      "text of its controls,"):
            self.assertTrue(workloads.LOOK.fullmatch(f"{head}Capture vayun-bench-window and share {share} with the MCP client?"))
        for other in ("Capture Notes and share the window image with the MCP client?",
                      "Capture vayun-bench-window and Notes and share the window image with the MCP client? Allow all",
                      "Allow this one action on the observed window? computer.click(at=(1, 2))"):
            self.assertFalse(workloads.LOOK.fullmatch(head + other), other)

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
        # The reading after the last stop: start, idle twice, before and after the work, six cycles, eight questions.
        self.assertEqual((values["cpu_total_ms"], values["io_read"]), (15.0 * 20, 1000))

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


class BenchWindow(unittest.TestCase):
    """What the kit says to its window and reads out of a picture of it, with a stand-in for the window."""

    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.screen = Path(folder.name) / "screen"

    def talk(self, use, *front):
        async def run():
            window = bench_window.BenchWindow(Refused, (sys.executable, "-B", STAND_INS, "window", self.screen, *front))
            try:
                return await use(window)
            finally:
                await window.close()

        self.text = io.StringIO()
        with redirect_stdout(self.text), patch.object(bench_window, "CLICK_S", 5), patch.object(
                bench_window, "CLICK_GAP_S", 0), patch.object(bench_window, "CALM_S", 0):
            return asyncio.run(run())

    def test_it_asks_the_person_only_when_windows_does_not_let_it_to_the_front(self):
        async def use(window):
            await window.front()
            return await window.tell("show 7")

        self.assertTrue(self.talk(use))
        self.assertEqual((self.text.getvalue(), self.screen.read_text(encoding="utf8")), ("", "7"))
        self.assertTrue(self.talk(use, 3))
        self.assertEqual(self.text.getvalue().count("Click once"), 1)
        with self.assertRaisesRegex(Refused, "did not come to the front"):
            self.talk(use, 9)

    def test_a_window_that_was_closed_says_nothing_about_a_build(self):
        async def use(window):
            await window.front()
            window.process.kill()
            await window.tell("clock")

        with self.assertRaisesRegex(Refused, "is gone"):
            self.talk(use)

    @unittest.skipUnless(find_spec("PIL"), "Needs pillow")
    def test_the_number_comes_out_of_a_picture_of_any_usual_size_or_is_refused(self):
        from PIL import Image
        from phase_stand_ins import picture

        for shown in (0, 1, 0x8000, 0xA53C, 0xFFFF):
            for scale in (0.5, 0.8, 1, 1.5, 2.25):
                self.assertEqual(bench_window.number(picture(shown, scale)), shown)

        def changed(change):
            with Image.open(io.BytesIO(picture(0xA53C))) as image:
                data = io.BytesIO()
                change(image).save(data, "PNG")
            return bench_window.number(data.getvalue())

        def covered(image):
            image.paste("gray", (140, 40, 220, 90))
            return image

        self.assertIsNone(changed(covered))
        self.assertIsNone(changed(lambda image: image.crop((0, 0, 400, 429))))
        self.assertIsNone(changed(lambda image: Image.new("RGB", image.size)))

    def test_the_age_survives_the_moment_the_clock_starts_again(self):
        self.assertEqual(bench_window.age_ms(65530, 3 * 65536 + 4), 10)

    def test_the_program_and_the_reader_agree_on_names_and_colors(self):
        source = (ROOT / "qa/bench-window/main.rs").read_text(encoding="utf8")
        self.assertEqual(re.findall(r'BS_\w+, "(\w+)"|"STATIC", 0, "(\w+)"', source),
                         [(name, "") for name in bench_window.LABELS[:8]] + [("", name) for name in bench_window.LABELS[8:]])
        for name, color in (("GREEN", bench_window.GREEN), ("RED", bench_window.RED)):
            found = re.search(rf"const {name}: u32 = 0x([0-9a-f_]+);", source)[1].replace("_", "")
            self.assertEqual(bytes.fromhex(found)[::-1][:3], bytes(color))  # Windows writes blue first.
        self.assertIn("name = \"vayun-bench-window\"", (ROOT / "qa/bench-window/Cargo.toml").read_text(encoding="utf8"))


class Clock:
    """Time that only moves when something says so. A sleep takes exactly what it was asked for."""

    now = 0.0

    def __call__(self):
        return self.now

    async def sleep(self, seconds, *_):
        self.now += seconds


class Arithmetic(unittest.TestCase):
    """The numbers themselves, with invented work under an invented clock."""

    def setUp(self):
        self.clock = Clock()
        for target, name, value in ((workloads, "perf_counter", self.clock), (asyncio, "sleep", self.clock.sleep)):
            change = patch.object(target, name, value)
            change.start()
            self.addCleanup(change.stop)

    def measure(self, tree=Tree, cost=0.4, **odd):
        clock = self.clock

        class Steady(workloads.Work):
            cycles, period, burst = 3, 1.0, 4

            async def start(self, job):
                return 5.0

            async def cycle(self):
                clock.now += cost
                self.note("task_ms", clock.now - cost)

            async def close(self):
                clock.now += 0.25

        host = Computer(**odd)
        host.job = lambda: host.jobs.append(tree(host)) or host.jobs[-1]
        return asyncio.run(workloads.measure(Steady, None, Path("unused"), host, Pacer()))

    def test_use_is_a_share_of_one_core_and_throughput_is_work_per_second(self):
        values = self.measure()
        # 15 ms of CPU at each of four readings, over three paced seconds.
        self.assertAlmostEqual(values["cpu_active_ms"], 60.0)
        self.assertAlmostEqual(values["cpu_active_percent"], 2.0)
        self.assertAlmostEqual(values["work_per_s"], 1 / 0.4)
        self.assertAlmostEqual(values["close_ms"], 250.0)
        self.assertEqual((values["start_cold_ms"], values["start_warm_ms"], values["leftover"]), (5.0, 5.0, 0))
        # Back to back is another load. Its times are not mixed with those of the paced work.
        self.assertEqual([round(ms) for ms in values["task_ms"]], [400] * 3)

    def test_the_use_of_a_build_that_cannot_keep_the_pace_is_no_evidence(self):
        for cost, kept in ((1.0, True), (1.3, True), (1.4, False)):
            values = self.measure(cost=cost, gpu_percent=3.0)
            found = [values[name] is not None for name in ("gpu_active_percent", "cpu_active_percent")]
            self.assertEqual(found, [kept] * 2, cost)
            self.assertAlmostEqual(values["cpu_active_ms"], 60.0)
        self.assertEqual(self.measure(gpu_percent=3.0)["gpu_active_percent"], 3.0)

    def test_the_paced_work_already_fills_the_gap_before_the_warm_start(self):
        clock, waited = self.clock, []

        class Paced:
            """The rule of qa/profile_mcp_calls.py: the next program starts 30 s after the last one was ready."""

            ready = 0

            async def wait(self):
                waited.append(max(0, self.ready - clock.now))
                clock.now += waited[-1]

            def started(self):
                self.ready = clock.now + 30

        class Quick(workloads.Work):
            async def start(self, job):
                return 5.0

            async def cycle(self):
                clock.now += 0.01

            async def close(self):
                pass

        gap = kit.Gap(Paced())

        async def runs():
            for _ in range(3):
                await workloads.measure(Quick, None, Path("unused"), Computer(), gap)

        asyncio.run(runs())
        self.assertEqual([seconds > 0 for seconds in waited], [False, False, True, False, True, False])

    def test_a_process_that_stays_is_counted_and_waited_for_only_so_long(self):
        class Stays(Tree):
            def pids(self):
                return {7, 8}

        self.assertEqual(self.measure(Stays)["leftover"], 2)
        self.assertLess(self.clock.now, 60)

    def test_an_outside_connection_of_the_warm_start_alone_is_kept(self):
        class Later(Tree):
            def counters(self):
                return {**super().counters(), "net_remote": int(len(self.host.jobs) > 1)}

        self.assertEqual(self.measure(Later)["net_remote"], 1)

    def test_an_answer_from_memory_is_no_reconnection(self):
        class App:
            clients, asked = 1, 0

            async def drop_clients(self):
                self.clients = 0

            async def request(self, *args, **more):
                self.asked += 1
                self.clients = int(self.asked == 3)
                return {}

        work = workloads.Mcp(None, None)
        work.app = work.client = App()
        asyncio.run(work.reconnect())
        self.assertEqual((work.app.asked, work.times), (3, dict(reconnect_ms=[20.0])))

    def test_cancelling_is_timed_from_the_cancellation(self):
        clock = self.clock

        class Client:
            async def send(self, **message):
                clock.now += 0.001

            async def read(self):
                clock.now += 0.02
                return dict(id="old", error=dict(message="Request cancelled"))

        work = workloads.Handoff(None, None)
        work.app, work.client = SimpleNamespace(busy=True), Client()
        asyncio.run(work.cancel(lambda: setattr(clock, "now", clock.now + 5), "run_task"))
        self.assertEqual(work.times, dict(cancel_ms=[21.0]))

    def test_both_directions_of_the_connection_are_counted(self):
        async def talk():
            app, reader, written = workloads.ScriptedApp(), asyncio.StreamReader(), []
            reader.feed_data(b"four\n")
            line = await workloads.Counted(reader, app).readline()
            await app._tell(SimpleNamespace(write=written.append, drain=AsyncMock()), "\u00e9")
            return app.bytes, app.requests, len(line), sum(map(len, written))

        self.assertEqual(asyncio.run(talk()), (8, 1, 5, 3))

    def test_the_relay_counts_what_the_client_asks_and_every_byte(self):
        async def talk():
            async def app(reader, writer):
                writer.write(b"one\ntwo\n" if await reader.readline() else b"")
                writer.close()

            server = await asyncio.start_server(app, "127.0.0.1", 0)
            async with server, workloads.Relay(server.sockets[0].getsockname()[1]) as relay:
                reader, writer = await asyncio.open_connection("127.0.0.1", relay.port)
                writer.write(b"ask\n")
                answer = await reader.read()
                writer.close()
                return answer, relay.requests, relay.bytes

        self.assertEqual(asyncio.run(talk()), (b"one\ntwo\n", 1, 12))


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

    def test_the_vayun_a_person_opened_is_found_and_never_guessed(self):
        running = {4: (0, "system"), 10: (4, "explorer.exe"), 20: (10, "vayun.exe"), 21: (20, "vayun.exe"),
                   22: (20, "msedgewebview2.exe")}
        self.assertEqual(windows.opened(running), [20])
        for changed, words in (({30: (10, "vayun.exe")}, "Open one Vayun"), ({20: (10, "other.exe"), 21: (20, "x")}, "No Vayun")):
            with self.assertRaisesRegex(SystemExit, words):
                windows.opened(running | changed)

    def test_looking_at_an_open_vayun_only_reads(self):
        counters = dict(processes=3, handles=500, threads=40, private=100 * 2**20, ws=150 * 2**20)
        rounds = [dict(counters, cpu_ms=1000 + 20 * n, read_bytes=10 * n, write_bytes=0) for n in range(6)]
        rounds[4]["cpu_ms"], rounds[5]["cpu_ms"] = 500, 520  # A process ended and took its share along.
        clock = Clock()
        taken = iter([rounds[0], rounds[1], OSError(), *rounds[3:]])

        def sample(tree):
            self.assertIn(tree, ([20], {20: 1, 21: 2}))
            if isinstance(totals := next(taken), OSError):
                raise totals
            return totals, {20: 1, 21: 2}

        gpu = SimpleNamespace(read=lambda pids: dict(percent=0.0, memory=5 * 2**20))
        rows = [(2, windows.ipaddress.ip_address("127.0.0.1"), windows.ipaddress.ip_address("0.0.0.0"), 20)]

        def wait(seconds):
            clock.now += seconds

        text = io.StringIO()
        with (patch.object(windows, "processes", lambda: {20: (1, "vayun.exe")}), patch.object(windows, "sample", sample),
              patch.object(windows, "Gpu", lambda: gpu), patch.object(windows, "tcp_table", lambda: rows),
              patch.object(windows, "perf_counter", clock), patch.object(windows.look, "__defaults__", (wait,)),
              patch.object(windows.sys, "platform", "win32"), redirect_stdout(text)):
            self.assertEqual(kit.main(["look", "--seconds", "5"]), 0)
        for line in ("| CPU | 1.6% of one core | - |", "| Private memory | 100.0 MiB | 100.0 MiB |", "| GPU | 0% | 0% |",
                     "| Connections past this computer | 0 connections | 0 connections |", "| Read, files and pipes | 50 bytes | - |"):
            self.assertIn(line, text.getvalue())

    def test_gpu_use_is_summed_for_the_run_and_unknown_when_one_part_is(self):
        items = [("pid_70_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 0, 1.5), ("pid_7_luid_0x0_0x1_phys_0", 1, 2.0),
                 ("pid_7_luid_0x0_0x1_phys_1", 0, 0.5)]
        self.assertEqual(windows.gpu_total(items, {7}), 2.5)
        self.assertEqual(windows.gpu_total(items, {9}), 0)
        self.assertIsNone(windows.gpu_total([*items, ("pid_7_x", 0xC0000BC6, 0.0)], {7}))

    def test_a_run_reads_its_own_job_and_is_gone_before_its_files_are(self):
        class Kernel:
            """What Job asks of Windows, over two processes of which one takes a moment to end."""

            pids, ending, closed, configured = [70, 7], False, [], None
            gpu = SimpleNamespace(read=lambda pids: dict(percent=1.5, memory=9))

            def create(self, *args):
                return 5

            def configure(self, handle, kind, data, size):
                self.configured = ct.cast(data, ct.POINTER(windows.limits.Limits)).contents.flags

            def query(self, handle, kind, data, size, _):
                assert handle == 5 and not self.closed
                if kind == windows.PROCESS_IDS:
                    found = ct.cast(data, ct.POINTER(windows.Processes)).contents
                    found.listed = len(self.pids)
                    found.ids[:len(self.pids)] = self.pids
                    if self.ending:
                        self.pids = self.pids[1:]
                elif kind == windows.IO_ACCOUNTING:
                    used = ct.cast(data, ct.POINTER(windows.IoAccounting)).contents
                    used.basic.user, used.basic.kernel, used.io[3], used.io[4] = 20_000, 10_000, 300, 400
                else:
                    ct.cast(data, ct.POINTER(windows.limits.Limits)).contents.peak_job_memory = 800

            def tcp(self):
                loopback = ipaddress.IPv4Address("127.0.0.1")
                return [(windows.TCP_ESTABLISHED, loopback, loopback, pid) for pid in (7, 8)]

            def terminate(self, handle, code):
                self.ending = True

            def close(self, handle):
                assert not self.pids
                self.closed = [*self.closed, handle]

        totals = dict(processes=2, threads=3, handles=4, private=500, ws=600, peak_ws_sum=700)
        kernel = Kernel()
        job = windows.Job(kernel)
        self.assertTrue(kernel.configured & windows.limits.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
        with patch.object(windows, "sample", return_value=(totals, {})) as sample:
            self.assertEqual(job.counters(), dict(
                processes=2, threads=3, handles=4, private=500, ws=600, ws_peak=700, private_peak=800, cpu_ms=3.0,
                io_read=300, io_write=400, net_connections=1, net_remote=0, gpu_percent=1.5, gpu_memory=9))
        sample.assert_called_once_with({7, 70})
        asyncio.run(job.close())
        asyncio.run(job.close())
        self.assertEqual(kernel.closed, [5])

    @unittest.skipIf(sys.platform == "win32", "Would put the tests under the caps")
    def test_measuring_is_refused_elsewhere(self):
        with self.assertRaisesRegex(SystemExit, "64-bit Windows"):
            windows.Host()
        with patch.object(windows.sys, "platform", "linux"), self.assertRaisesRegex(SystemExit, "needs Windows"):
            windows.look(5)


if __name__ == "__main__":
    unittest.main()
