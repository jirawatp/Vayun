"""Apply the handoff no-regression gates to matched Python and Rust Drive trials."""

import json
from math import ceil, isfinite
from pathlib import Path
from statistics import median
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_drive import BUILD, COMMANDS, TIMINGS
from compare_mcp_handoff import compare

COUNTERS = ("processes", "python", "console", "threads", "handles", "cpu_ms", "private",
            "ws", "peak_ws_sum", "peak_commit_sum", "read_bytes", "write_bytes")


def metrics(report, native):
    rows = report["rows"]
    if len(rows) < 5 or any(r["commands"] != len(COMMANDS) or r["leftover"]["processes"] for r in rows):
        raise ValueError("Incomplete run or leftover processes")
    yield "exe_bytes", report["size"]
    for op, count in TIMINGS.items():
        if any(len(row[op]) != count for row in rows):
            raise ValueError(f"Incomplete timing samples for {op}")
        times = sorted(t for row in rows for t in row[op])
        if any(not isfinite(t) or t < 0 for t in times):
            raise ValueError(f"Invalid timing for {op}")
        yield op + ".median", median(times)
        yield op + ".p95", times[ceil(.95 * len(times)) - 1]
    for phase in ("1", "2", "4", "active", "after_stop", "pending"):
        samples = [row["idle"][phase] if phase.isdigit() else row[phase] for row in rows]
        clients = int(phase) if phase.isdigit() else 4
        for sample in samples:
            if (sample.keys() != set(COUNTERS) or any(not isfinite(v) or v < 0 for v in sample.values())
                    or sample["python"] != (0 if native else clients)
                    or sample["processes"] != clients + sample["python"] + sample["console"]):
                raise ValueError(f"Invalid process tree sample for {phase}")
        for counter in COUNTERS:
            values = [sample[counter] for sample in samples]
            yield f"{phase}.{counter}.median", median(values)
            yield f"{phase}.{counter}.max", max(values)


if __name__ == "__main__":
    python = json.loads((Path(__file__).resolve().parent / "drive/default.json").read_text(encoding="utf8"))
    rust = json.loads((BUILD / "mcp-drive-rust.json").read_text(encoding="utf8"))
    if len(python["rows"]) != len(rust["rows"]):
        raise SystemExit("Different numbers of Drive trials")
    before, after = dict(metrics(python, False)), dict(metrics(rust, True))
    for op in TIMINGS:
        for suffix in ("median", "p95"):
            metric = f"{op}.{suffix}"
            print(f"{metric} {before[metric]:.4f} -> {after[metric]:.4f}")
    frozen = json.loads((Path(__file__).resolve().parent / "drive/70aabdfa.json").read_text(encoding="utf8"))
    blocked = False
    for label, baseline in (("archived", before), ("original", dict(metrics(frozen, False)))):
        for metric in compare(after, baseline):
            print(f"Drive regression vs {label} {metric}: {baseline[metric]} -> {after[metric]}")
            blocked = True
    if blocked:
        raise SystemExit("Keep the current release. Drive regression detected.")
    print("No measured Drive regression. Full application and migration gates remain separate.")
