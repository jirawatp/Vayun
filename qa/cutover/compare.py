"""Validate and summarize the two archived offline samples. Never starts an executable."""

import csv
import json
from pathlib import Path
from statistics import median
import sys

HERE = Path(__file__).resolve().parent
PAIRED = ("drive", "handoff")


def read(name, native):
    report = json.loads((HERE / name).read_text(encoding="utf-8"))
    scenarios = (*PAIRED, "decision") if native else PAIRED
    assert len(report["gaps_ns"]) == len(scenarios) * 4 - 1
    assert min(report["gaps_ns"]) >= 30_000_000_000
    for mode in scenarios:
        run = report[mode]
        assert not any(run["leftover"].values())
        for n in (1, 2, 4):
            snapshot = run["idle"][str(n)]
            assert snapshot["python"] == (0 if native else n)
            assert snapshot["processes"] == n + snapshot["python"] + snapshot["console"]
        for metric, values in run.items():
            if metric.endswith("_ms"):
                count = {"start_ms": 4, "first_ms": 4, "close_ms": 4, "status_ms": 30}.get(metric, 8)
                assert len(values) == count and all(v >= 0 for v in values)
            elif isinstance(values, dict) and "python" in values and native:
                assert values["python"] == 0
    return report


def metrics(run):
    for metric, values in run.items():
        if metric.endswith("_ms"):
            yield metric, values
    for state, snapshot in (("idle4", run["idle"]["4"]), ("active", run["active"]),
                            ("pending", run["pending"]), ("after_stop", run["after_stop"])):
        for key in ("processes", "python", "threads", "handles", "cpu_ms", "private", "ws"):
            if key in ("private", "ws"):
                yield state + "_" + key + "_MiB", [snapshot[key] / 2**20]
            else:
                yield state + "_" + key, [snapshot[key]]


def main():
    before = read("python.json", False)
    after = read("rust.json", True)
    assert before["sha256"] != after["sha256"]
    out = csv.writer(sys.stdout, lineterminator="\n")
    out.writerow(["mode", "metric", "n_each", "python_median", "rust_median", "python_max", "rust_max"])
    for mode in PAIRED:
        assert before[mode]["commands"] == after[mode]["commands"]
        a, b = (dict(metrics(report[mode])) for report in (before, after))
        assert a.keys() == b.keys()
        for key in a:
            assert len(a[key]) == len(b[key])
            out.writerow([mode, key, len(a[key]), *(round(fn(side[key]), 5)
                          for fn in (median, max) for side in (a, b))])


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    main()
