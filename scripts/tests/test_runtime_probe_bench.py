"""Synthetic reports and counters only. Do not launch the staged runtime."""

import json
import os
from pathlib import Path
import tempfile
from time import perf_counter_ns
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, call, patch

from qa import bench_runtime_probe as bench


class ProbeContract(unittest.TestCase):
    def test_only_the_staged_interpreter_and_local_offline_settings(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            stage = home / "old"
            runtime = stage / "runtime/python.exe"
            doctor = stage / "openskydive_bridge/doctor.py"
            probe = home / "bridge/openskydive_bridge/runtime_probe.py"
            for path in (runtime, doctor, probe):
                path.parent.mkdir(parents=True)
                path.touch()
            dirty = dict(PATH="ignored", PYTHONPATH="ignored", VAYUN_PROVIDER="other", VAYUN_LOCATE="on",
                         VAYUN_API_BASE="ignored", VAYUN_MODEL="other", HOME="ignored")
            with patch.object(bench, "ROOT", home), patch.object(bench, "STAGED", stage), \
                    patch.object(bench, "PYTHON", runtime), patch.dict(os.environ, dirty, clear=True):
                with self.assertRaises(ValueError):
                    bench.command(home, "reference")
                doctor.write_bytes(b"def runtime_problem(load): pass")
                for variant in ("reference", "full", "status"):
                    env, argv = bench.command(home, variant)
                    self.assertEqual(bench.source(variant), doctor if variant == "reference" else probe)
                    self.assertEqual(argv[:5], [str(runtime), "-B", "-s", "-E", "-P"])
                    self.assertEqual(argv[6:], ["--worker", variant])
                    self.assertEqual(env["HOME"], folder)
                    self.assertEqual(env["USERPROFILE"], folder)
                    self.assertEqual(env["VAYUN_LOCATE"], "off")
                    self.assertFalse({"PATH", "PYTHONPATH", "VAYUN_API_BASE"} & env.keys())
                    self.assertEqual(env.get("VAYUN_PROVIDER"), "ollama" if variant == "reference" else None)
                    self.assertEqual(env.get("VAYUN_MODEL"), "offline-check" if variant == "reference" else None)
                doctor.with_name("runtime_probe.py").touch()
                for wrong in ("reference", "--ping", "other"):
                    with self.assertRaises(ValueError):
                        bench.command(home, wrong)

    def test_only_the_windows_manifest_files_are_loaded_for_the_candidate(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            source = root / "bridge/openskydive_bridge"
            source.mkdir(parents=True)
            for name in ("__init__.py", "runtime_probe.py", "doctor.py", "providers.json"):
                (source / name).touch()
            manifest = root / "src-tauri/tauri.windows.conf.json"
            manifest.parent.mkdir()
            files = ["bridge/openskydive_bridge/" + name for name in ("__init__.py", "runtime_probe.py")]
            with patch.object(bench, "ROOT", root):
                for idx, suffix in enumerate(("", "../doctor.py", "doctor.py")):
                    home = root / str(idx)
                    home.mkdir()
                    selected = files + (["bridge/openskydive_bridge/" + suffix] if suffix else [])
                    resources = {"../" + path: path for path in selected}
                    manifest.write_text(json.dumps({"bundle": {"resources": resources}}), encoding="utf-8")
                    if suffix:
                        with self.assertRaises(ValueError):
                            bench.stage_candidate(home)
                    else:
                        bench.stage_candidate(home)
                        self.assertEqual(sorted(f.name for f in (home / source.name).iterdir()),
                                         ["__init__.py", "providers.json", "runtime_probe.py"])

    def test_network_and_child_processes_blocked(self):
        for event in ("socket.connect", "socket.getaddrinfo", "socket.sendto", "urllib.Request",
                      "subprocess.Popen", "os.startfile", "os.system"):
            with self.subTest(event), self.assertRaises(PermissionError):
                bench.offline(event, ())

    def test_only_exact_success_for_each_scope(self):
        disabled = dict(agent=True, locate=False, watch_and_click=False, stream=None,
                        reason="turned off with VAYUN_LOCATE")
        for variant, fields in (("reference", dict(model=None, ping=None)), ("full", dict(scope="imports")),
                                ("status", dict(scope="local"))):
            report = dict(runtime=None, local_model=disabled, **fields)
            valid = json.dumps(report)
            bench.validate(variant, valid + "\n")
            for override in (dict(runtime="failed"), dict(local_model=None), dict(scope="wrong"), dict(extra=False),
                             dict(local_model={**disabled, "agent": 1}), dict(local_model={**disabled, "locate": True})):
                with self.subTest(variant, override=override), self.assertRaises(ValueError):
                    bench.validate(variant, json.dumps({**report, **override}))
            for bad in (valid + valid, '{"runtime":null,' + valid[1:], valid.replace('"agent":', '"agent":true,"agent":')):
                with self.assertRaises(ValueError):
                    bench.validate(variant, bad)


async def run_case(*, warm=b"[3, 5, 4, 1, 2]\n", birth=20, driver=0, leftovers=0, tail=b"", code=0):
    lines = [b"READY\r\n", b"[8]\n", warm, tail]
    process = SimpleNamespace(pid=7, stdout=SimpleNamespace(readline=AsyncMock(side_effect=lines)),
                              stdin=SimpleNamespace(write=Mock(), drain=AsyncMock(), close=Mock()),
                              wait=AsyncMock(return_value=code))
    cold = dict(processes=1, console=0, python=1, driver=0, capture_helper=0, session_helper=0, native_adapter=0,
                cpu_ms=12.5, peak_commit_sum=300)
    samples = [(cold, {7: 20}), (dict(cold, cpu_ms=15, driver=driver), {7: birth}), (dict(processes=leftovers), {})]
    job = Mock(side_effect=[(2, 2, 0), (2, 2, 0), (2, 1, 0)])
    return process, await bench.exercise(process, perf_counter_ns(), Mock(side_effect=samples), job)


class ProbeMetrics(unittest.IsolatedAsyncioTestCase):
    async def test_one_cold_and_five_warm_samples_same_host(self):
        worker, report = await run_case()
        self.assertEqual(worker.stdin.write.call_args_list, [call(b"cold\n"), call(b"warm\n"), call(b"quit\n")])
        worker.wait.assert_awaited_once()
        self.assertEqual(report["cold_ns"], 8)
        self.assertEqual(report["warm_ns"], [3, 5, 4, 1, 2])
        self.assertEqual(report["warm_median_ns"], 3)
        self.assertEqual(report["cpu_ms"], dict(cold=12.5, warm=2.5))
        self.assertEqual(report["snapshots"]["warm"]["peak_commit_sum"], 300)
        self.assertEqual(report["leftover_processes"], 0)

    async def test_refuse_changed_or_extra_process_bad_exit_and_unexpected_output(self):
        for bad in (dict(birth=21), dict(driver=1), dict(leftovers=1), dict(tail=b"extra\n"), dict(code=1),
                    dict(warm=b"[1]"), dict(warm=b"[1,2,3,4,true]"), dict(warm=b"[1,2,3,4,0]")):
            with self.subTest(bad), self.assertRaises(ValueError):
                await run_case(**bad)
