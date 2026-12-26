"""Recompute paired call and Rust component timings without starting an MCP client."""
from math import ceil, isfinite
from statistics import median
from pathlib import Path
import argparse
import csv
import json
import sys


def stats(samples):
    if not samples or any(type(t) not in (int, float) or not isfinite(t) or t < 0 for t in samples):
        raise ValueError("Invalid timing samples")
    return len(samples), round(median(samples), 6), sorted(samples)[ceil(len(samples) * .95) - 1]


def table(data):
    if data["rounds"] != 24 or len(data["gaps_ns"]) != 9 or min(data["gaps_ns"]) < 30 * 10**9:
        raise ValueError("Unexpected launch schedule")
    if data["prior"]["sha256"] == data["candidate"]["sha256"]:
        raise ValueError("Missing paired executable")
    for suite, count in (("drive", 1), ("handoff", 4)):
        pair = [data[label][suite] for label in ("prior", "candidate")]
        for side in pair:
            if any(side["remaining"].values()) or len(side["rust"]) != count:
                raise ValueError("Unexpected client count")
        counts = dict(startup=count, first=count, startup_and_first=count, reconnect=96, warm_status=720, close=count)
        if suite == "handoff":
            counts.update(start=192, first_in_batch=24, next=168)
        for side in pair:
            values = side["samples_ms"]
            if suite == "handoff" and (values["first_in_batch"] != values["start"][::8] or
                                      values["next"] != [x for i, x in enumerate(values["start"]) if i % 8]):
                raise ValueError("Unexpected task batches")
            for client in side["rust"]:
                for name, phase in client.items():
                    expected = {"INIT": 1, "SEND_TASK": 48 if suite == "handoff" else 0,
                                "WAIT_ACCEPT": 48 if suite == "handoff" else 0}
                    if name in ("STATUS", "CLIENT_JSON", "APP_JSON", "PROGRESS"):
                        continue
                    if phase["count"] != expected.get(name, 1 + 96 // count) or phase["count"] != len(phase["ns"]):
                        raise ValueError(f"Incomplete phase {name}")
        for name, size in counts.items():
            a, b = (stats(side["samples_ms"][name]) for side in pair)
            if a[0] != size or b[0] != size:
                raise ValueError(f"Missing samples for {suite} {name}")
            yield suite, name, size, *a[1:], *b[1:]
        for name in ("WAKE", "ENDPOINT_OPEN", "ENDPOINT_READ", "ENDPOINT_JSON", "TCP", "LOGIN",
                     "HELLO", "HELLO_JSON", "OPEN_TOTAL", "READY", "SOCKET", "INIT", "SEND_TASK", "WAIT_ACCEPT"):
            if name in ("SEND_TASK", "WAIT_ACCEPT"):
                if suite == "drive":
                    continue
                groups = [("task", slice(None), 192)]
            elif name == "INIT":
                groups = [("startup", slice(None), count)]
            else:
                first = "startup" if name == "SOCKET" else "first"
                groups = [(first, slice(1), count), ("reconnect", slice(1, None), 96)]
            for group, select, size in groups:
                a, b = (stats([ns / 1e6 for client in side["rust"] for ns in client[name]["ns"][select]])
                        for side in pair)
                if a[0] != size or b[0] != size:
                    raise ValueError(f"Missing samples for {suite} {group} {name}")
                yield suite, f"{group}.{name}", size, *a[1:], *b[1:]


def targets(root, raw):
    """Keep release maxima separate from paired diagnostic measurements."""
    release = json.loads((root / "release.json").read_text(encoding="utf8"))
    if len(release["gaps_ns"]) != 7 or min(release["gaps_ns"]) < 30 * 10**9:
        raise ValueError("Unexpected release schedule")
    for suite, key, paired in (("drive", "first_ms", "first"), ("handoff", "first_ms", "first"),
                               ("handoff", "start_task_ms", "start")):
        source = root.parent / "response" / f"matched-{suite}-paired-prior.json"
        reference = json.loads(source.read_text(encoding="utf8"))
        per_round = 4 if paired == "first" else 8
        if len(reference["rows"]) != 24 or any(len(row[key]) != per_round for row in reference["rows"]):
            raise ValueError("Incomplete release reference")
        historical = [v for row in reference["rows"] for v in row[key]]
        samples = release[suite][key]
        if len(samples) != per_round or any(release[suite]["leftover"].values()):
            raise ValueError("Incomplete release sample")
        before, after = (raw[label][suite]["samples_ms"][paired] for label in ("prior", "candidate"))
        threshold = stats(historical)[2]
        yield (suite, key, len(historical), threshold, len(before), stats(before)[2], stats(after)[2],
               len(samples), max(samples), sum(t > threshold for t in samples))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", action="store_true", help="Compare diagnostics with historical p95 limits")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent / "profiler"
    raw = json.loads((root / "paired.json").read_text(encoding="utf8"))
    rows = list(table(raw))
    writer = csv.writer(sys.stdout, lineterminator="\n")
    if args.targets:
        writer.writerow(["suite", "metric", "historical_n", "historical_p95_ms", "profile_n_per_side",
                         "profile_before_p95_ms", "profile_after_p95_ms", "release_n", "release_max_ms",
                         "release_observations_above_limit"])
        writer.writerows(targets(root, raw))
    else:
        writer.writerow(["suite", "metric", "n_per_side", "before_median_ms", "before_p95_ms",
                         "after_median_ms", "after_p95_ms"])
        writer.writerows(rows)
