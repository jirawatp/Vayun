"""Compare a candidate with the original 13 timing regressions and the whole paired workload."""

import argparse
import csv
import json
from math import isfinite
from pathlib import Path
import re
import sys

QA = Path(__file__).resolve().parent
sys.path.insert(0, str(QA))
import compare_mcp_decision as decision
import compare_mcp_drive as drive
import compare_mcp_handoff as handoff

def handoff_metrics(report, native=True):
    for row in report["rows"]:
        if row["leftover"] != dict.fromkeys(drive.COUNTERS, 0):
            raise ValueError("Incomplete cleanup in Handoff")
        for phase in ("1", "2", "4", "active", "after_stop", "pending"):
            clients = int(phase) if phase.isdigit() else 4
            data = row["idle"][phase] if phase.isdigit() else row[phase]
            if (data.keys() != set(drive.COUNTERS)
                    or any(type(n) not in (int, float) or not isfinite(n) or n < 0 for n in data.values())
                    or data["python"] != (0 if native else clients)
                    or data["processes"] != clients + data["python"] + data["console"]):
                raise ValueError(f"Bad Handoff process counts in {phase}")
        for key, timings in row.items():
            if key.endswith("_ms") and any(type(t) not in (int, float) or not isfinite(t) or t < 0 for t in timings):
                raise ValueError(f"Bad Handoff timings in {key}")
    return handoff.metrics(report)


SUITES = {"drive": (drive.metrics, 165), "handoff": (handoff_metrics, 157),
          "decision": (decision.metrics, 209)}


def measures(path, suite, rounds):
    report = json.loads(path.read_text(encoding="utf8"))
    if len(report["rows"]) != rounds or not re.fullmatch("[a-f0-9]{64}", report["sha256"]):
        raise ValueError(f"Incomplete pair in {path.name}")
    calculate, count = SUITES[suite]
    values = dict(calculate(report, True))
    if len(values) != count or not all(isfinite(value) and value >= 0 for value in values.values()):
        raise ValueError(f"Bad counters in {path.name}")
    return (report["sha256"], report["size"]), values, report.get("run")


def compare(folder, prefix, rounds):
    revisions = {}
    runs = set()
    targets, increases = [], []
    for suite in SUITES:
        def load(label, path, count=None):
            revision, values, run = measures(path, suite, count or 6)
            if count is not None:
                runs.add(run)
            if revisions.setdefault(label, revision) != revision:
                raise ValueError(f"Different executable for {label} in {path.name}")
            return values

        # The older reference (d476a606) must be identical in the archive and the new pair.
        original = load("reference", QA / "launcher" / f"current-{suite}-prior.json")
        before = load("previous", QA / "launcher" / f"current-{suite}-native.json")
        prior = load("reference", folder / f"{prefix}{suite}-paired-prior.json", rounds)
        after = load("candidate", folder / f"{prefix}{suite}-paired-native.json", rounds)
        for key in handoff.compare(before, original):
            targets.append((suite, key, original[key], before[key], prior[key], after[key],
                            after[key] <= prior[key], after[key] <= original[key]))
        higher = handoff.compare(after, prior)
        increases.extend((suite, key, prior[key], after[key]) for key in higher)
        print(suite, len(higher), "higher of", len(prior))
    # The early archived trials predate run IDs. Newly collected pairs must
    # come from one invocation, even for a repeat with identical executables.
    archived = (folder.resolve() == QA / "latency"
                and prefix in {"initial-", "before-", "first-", "compact-", "events-", "verify-", "extended-"})
    if len(runs) != 1 or not (archived and runs == {None} or re.fullmatch("[a-f0-9]{32}", next(iter(runs)) or "")):
        raise ValueError("Mixed or missing paired run identifiers")
    if len(targets) != 13:
        raise ValueError("Historical target set changed")
    return targets, increases


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, nargs="?", default=handoff.BUILD)
    parser.add_argument("--prefix", default="")
    parser.add_argument("--rounds", type=int, choices=(6, 24), default=6)
    args = parser.parse_args()
    if not re.fullmatch("[a-z0-9-]*", args.prefix):
        parser.error("Use a simple filename prefix")
    targets, higher = compare(args.folder, args.prefix, args.rounds)
    handoff.BUILD.mkdir(exist_ok=True)
    for name, header, rows in (
        ("targets", ["suite", "metric", "original_reference", "original_launcher",
                     "paired_reference", "candidate", "paired_pass", "historical_pass"], targets),
        ("higher", ["suite", "metric", "paired_reference", "candidate"], higher),
    ):
        with (handoff.BUILD / f"mcp-{args.prefix}{name}.csv").open("w", encoding="utf8", newline="") as out:
            writer = csv.writer(out, lineterminator="\n")
            writer.writerow(header)
            writer.writerows(rows)
    print("Of 13 original targets, passing in the pair:", sum(r[-2] for r in targets),
          "and against the historical values:", sum(r[-1] for r in targets))
    if higher or not all(r[-1] for r in targets):
        raise SystemExit("Performance comparison incomplete. Keep the current default.")


if __name__ == "__main__":
    main()
