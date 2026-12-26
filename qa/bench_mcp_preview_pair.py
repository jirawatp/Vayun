"""Compare the common commands of two native previews, alternating order each round."""

import argparse
import asyncio
import hashlib
import json
from pathlib import Path
import sys
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_mcp_drive as drive
import bench_mcp_handoff as handoff
from compare_mcp_drive import metrics as drive_metrics
from compare_mcp_handoff import compare
from compare_mcp_launch_targets import handoff_metrics


async def pair(name, trial, metrics, paths, rounds, run):
    reports = {
        label: dict(run=run, sha256=hashlib.sha256(path.read_bytes()).hexdigest(), size=path.stat().st_size, rows=[])
        for label, path in paths.items()
    }
    for index in range(rounds):
        order = list(paths) if index % 2 == 0 else list(reversed(paths))
        for label in order:
            row = await asyncio.wait_for(trial(paths[label], True), 100)
            reports[label]["rows"].append(row)
    results = {}
    for label, report in reports.items():
        path = handoff.BUILD / f"{name}-paired-{label}.json"
        path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
        results[label] = dict(metrics(json.loads(path.read_text(encoding="utf8"))))
    before, after = results["prior"], results["native"]
    increases = compare(after, before)
    print(name, len(increases), "higher of", len(before))
    for key in before:
        if key in increases or key.startswith(("start_ms.", "status_ms.", "run_plan_ms.",
                                              "active.private.", "active.cpu_ms.", "active.ws.")):
            print(key, before[key], after[key])
    return len(increases)


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prior", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--decision", action="store_true",
                        help="also run all three decision cases when both previews support choose")
    parser.add_argument("--rounds", type=int, choices=(6, 24), default=6,
                        help="balanced pairs per workload, including every cold start")
    args = parser.parse_args()
    run = uuid4().hex
    paths = {k: getattr(args, k).resolve(strict=True) for k in ("prior", "native")}
    handoff.BUILD.mkdir(exist_ok=True)
    higher = await pair("drive", drive.trial, lambda data: drive_metrics(data, True), paths, args.rounds, run)
    higher += await pair("handoff", handoff.trial, handoff_metrics, paths, args.rounds, run)
    if args.decision:
        import bench_mcp_decision as decision
        from compare_mcp_decision import metrics as decision_metrics
        higher += await pair("decision", decision.trial, lambda data: decision_metrics(data, True), paths, args.rounds, run)
    if higher:
        raise SystemExit("Some common-operation counters increased. Keep the comparison separate from release gates.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
