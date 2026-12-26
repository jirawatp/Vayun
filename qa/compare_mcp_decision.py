"""Reject any Decision or Vision regression against either Python release."""

import json
from math import ceil, isfinite
from pathlib import Path
import re
from statistics import median
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_decision import BUILD, CASES, CHOICES, COMMANDS, CYCLES, TIMINGS, fingerprint
from compare_mcp_drive import COUNTERS
from compare_mcp_handoff import compare

ORIGINAL = Path(__file__).resolve().parent / "decision/70aabdfa.json"


def valid(value):
    return type(value) in (int, float) and isfinite(value) and value >= 0


def metrics(report, native):
    rows = report["rows"]
    if len(rows) < 5 or not re.fullmatch("[a-f0-9]{64}", report["sha256"]):
        raise ValueError("Expected at least five trials and a release fingerprint")
    if type(report["size"]) is not int or report["size"] <= 0:
        raise ValueError("Invalid executable size")
    expected = fingerprint(COMMANDS)
    for row in rows:
        if (row["commands"] != len(COMMANDS) or row["fingerprint"] != expected
                or row["choices"] != [CHOICES] * CYCLES):
            raise ValueError("Different command sequence or visual choices")
        if row["leftover"] != dict.fromkeys(COUNTERS, 0):
            raise ValueError("Missing cleanup measurements or leftover processes")
    yield "exe_bytes", report["size"]
    for op, count in TIMINGS.items():
        if any(len(row[op]) != count for row in rows):
            raise ValueError(f"Incomplete timing samples for {op}")
        times = [t for row in rows for t in row[op]]
        if not all(valid(t) for t in times):
            raise ValueError(f"Invalid timings for {op}")
        yield op + ".median", median(times)
        yield op + ".p95", sorted(times)[ceil(.95 * len(times)) - 1]
    for phase in ("1", "2", "4", *CASES, "after_stop", "pending"):
        samples = [row["idle"][phase] if phase.isdigit() else row[phase] for row in rows]
        clients = int(phase) if phase.isdigit() else 4
        for sample in samples:
            if (sample.keys() != set(COUNTERS) or not all(valid(v) for v in sample.values())
                    or sample["python"] != (0 if native else clients)
                    or sample["processes"] != clients + sample["python"] + sample["console"]):
                raise ValueError(f"Invalid process tree sample for {phase}")
        for counter in COUNTERS:
            values = [sample[counter] for sample in samples]
            yield f"{phase}.{counter}.median", median(values)
            yield f"{phase}.{counter}.max", max(values)


def main():
    reports = {label: json.loads(path.read_text(encoding="utf8")) for label, path in (
        ("original", ORIGINAL), ("archived", Path(__file__).resolve().parent / "decision/default.json"),
        ("rust", BUILD / "mcp-decision-rust.json"))}
    if len({len(report["rows"]) for report in reports.values()}) != 1:
        raise SystemExit("Different numbers of Decision trials")
    scores = {name: dict(metrics(report, name == "rust")) for name, report in reports.items()}
    print("metric original archived rust")
    for op in TIMINGS:
        for suffix in ("median", "p95"):
            metric = f"{op}.{suffix}"
            print(metric, *(f"{score[metric]:.4f}" for score in scores.values()))
    blocked = False
    after = scores["rust"]
    for label in ("original", "archived"):
        baseline = scores[label]
        for metric in compare(after, baseline):
            print(f"Decision regression vs {label} {metric}: {baseline[metric]} -> {after[metric]}")
            blocked = True
    if blocked:
        raise SystemExit("Keep the current release. Decision regression detected.")
    print(f"No measured Decision regression across {len(after)} metrics and both baselines.")
    print("Scripted app replies exclude provider latency and model accuracy.")


if __name__ == "__main__":
    main()
