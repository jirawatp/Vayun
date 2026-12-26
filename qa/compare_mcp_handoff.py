"""Check each handoff metric against the two archived Python releases."""
import json
from math import ceil
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"


def metrics(report):
    rows = report["rows"]
    if len(rows) < 5 or any(r["commands"] != 16 or r["leftover"]["processes"] for r in rows):
        raise ValueError("Incomplete run or leftover processes")
    yield "exe_bytes", report["size"]
    for op, n in (("start_ms", 4), ("first_ms", 4), ("status_ms", 30), ("start_task_ms", 8),
                  ("stop_ms", 8), ("close_ms", 4)):
        if any(len(row[op]) != n for row in rows):
            raise ValueError("Incomplete timing samples")
        samples = sorted(t for row in rows for t in row[op])
        yield op + ".median", median(samples)
        yield op + ".p95", samples[ceil(.95 * len(samples)) - 1]
    for count in ("1", "2", "4", "active", "after_stop", "pending"):
        samples = [row["idle"][count] if count.isdigit() else row[count] for row in rows]
        for counter in samples[0]:
            values = [sample[counter] for sample in samples]
            yield f"{count}.{counter}.median", median(values)
            yield f"{count}.{counter}.max", max(values)


def compare(candidate, baseline):
    if candidate.keys() != baseline.keys():
        raise ValueError("Different measurements")
    return [name for name in candidate if candidate[name] > baseline[name]]


def read(path):
    return dict(metrics(json.loads(path.read_text(encoding="utf8"))))


if __name__ == "__main__":
    after = read(BUILD / "mcp-handoff-rust.json")
    blocked = False
    for label, path in (("original", ROOT / "qa/handoff/70aabdfa.json"),
                        ("archived", Path(__file__).resolve().parent / "handoff/rebuilt-default.json")):
        before = read(path)
        for metric in compare(after, before):
            print(f"Regression vs {label} {metric}: {before[metric]} -> {after[metric]}")
            blocked = True
    if blocked:
        raise SystemExit("Keep the current release. Handoff regression detected.")
    print("No measured handoff regression. Full application and migration gates remain separate.")
