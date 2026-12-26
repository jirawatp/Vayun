"""Recheck the three p95 increases from qa/response alongside every paired measure."""

import argparse
import csv
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare_mcp_launch_targets import QA, SUITES, measures
from compare_mcp_handoff import BUILD, compare

TARGETS = {("drive", "first_ms.p95"), ("handoff", "first_ms.p95"), ("handoff", "start_task_ms.p95")}


def paired(folder, prefix, rounds):
    versions, samples, runs = {}, {}, set()
    for suite in SUITES:
        for side in ("prior", "native"):
            path = folder / f"{prefix}{suite}-paired-{side}.json"
            identity, values, run = measures(path, suite, rounds)
            if versions.setdefault(side, identity) != identity:
                raise ValueError(f"Different executables for {side}")
            if not re.fullmatch("[a-f0-9]{32}", run or ""):
                raise ValueError(f"Missing run identifier in {path.name}")
            runs.add(run)
            samples[suite, side] = values
    if len(runs) != 1:
        raise ValueError("Mixed paired runs")
    return versions, samples


def check(folder, prefix, rounds):
    original, archived = paired(QA / "response", "matched-", 24)
    versions, samples = paired(folder, prefix, rounds)
    if original["prior"] != versions["prior"]:
        raise ValueError("Expected fa2dfdc2 as the paired reference")
    targets, results = [], []
    for suite in SUITES:
        old, previous = archived[suite, "prior"], archived[suite, "native"]
        prior, candidate = samples[suite, "prior"], samples[suite, "native"]
        original_increases = compare(previous, old)
        higher = compare(candidate, prior)
        for key in prior:
            results.append((suite, key, prior[key], candidate[key], key in higher))
            if key in original_increases:
                targets.append((suite, key, old[key], previous[key], prior[key], candidate[key],
                                candidate[key] <= prior[key], candidate[key] <= old[key]))
    if {(suite, key) for suite, key, *_ in targets} != TARGETS:
        raise ValueError("The three archived target metrics changed")
    return targets, results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", nargs="?", type=Path, default=BUILD)
    parser.add_argument("--prefix", default="")
    parser.add_argument("--rounds", choices=(6, 24), type=int, default=24)
    args = parser.parse_args()
    if not re.fullmatch("[a-z0-9-]*", args.prefix):
        parser.error("Use a simple filename prefix")
    targets, results = check(args.folder, args.prefix, args.rounds)
    BUILD.mkdir(exist_ok=True)
    for suffix, header, rows in (
        ("targets", "suite metric original prior_launcher paired candidate paired_pass historical_pass", targets),
        ("metrics", "suite metric paired candidate higher", results),
    ):
        with (BUILD / f"calls-{args.prefix}{suffix}.csv").open("w", newline="", encoding="utf8") as stream:
            writer = csv.writer(stream, lineterminator="\n")
            writer.writerow(header.split())
            writer.writerows(rows)
    for row in targets:
        print(*row)
    increased = [row for row in results if row[-1]]
    print(len(increased), "increases out of", len(results))
    if increased or not all(row[-1] for row in targets):
        raise SystemExit("At least one paired measure or historical target was missed.")


if __name__ == "__main__":
    main()
