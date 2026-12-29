"""The pass or fail rule of a phase comparison, as pure functions over two saved reports.

The rule is docs/rust-migration.md "Functional checks and phase benchmarks": every metric must pass on its own for
every workload against the original build. To pass is to be better. Nothing is averaged across workloads and nothing is
traded. Evidence that is missing, noisy, inconclusive or shows no gain has its own verdict, and it blocks like a failure.
"""

from functools import cache
from math import ceil, comb
import re
from statistics import median, quantiles
from typing import NamedTuple

FORMAT, KIT_NAME = 2, "vayun-phase-bench"
LABEL = re.compile(r"[a-z0-9][a-z0-9.-]{0,31}")
# A run is a block of four: reference, end, end, reference. A slow drift of the computer then hits both alike.
ORDER = (0, 1, 1, 0)
# Before the first block each build is started once, and none of its times is used: the first start after a restart also
# loads what both builds share. In the order of the last two runs of a block, so that the first block follows what every
# other block follows.
UNTIMED = ORDER[2:]
# How often a wrong answer is accepted: 2.5% on each side, so the interval holds with at least 95% confidence.
SIDE = 0.025
# Quartile distance over the median. Above this a build disagrees with itself, and more runs alone will not help.
NOISY = 0.25

PASS, FAIL, EQUAL, INCONCLUSIVE, NOISE, MISSING = "pass", "fail", "no gain", "inconclusive", "noisy", "missing"


class Metric(NamedTuple):
    unit: str
    about: str
    kind: str = "value"  # value: one number a run. samples: many a run. once: one a run, and its worst case counts too.
    higher: bool = False  # Whether more is better.


METRICS = {
    "start_cold_ms": Metric("ms", "new profile, process start to the first usable answer", "once"),
    "start_warm_ms": Metric("ms", "second start in the same profile to the first usable answer", "once"),
    "client_start_ms": Metric("ms", "MCP process start to its first answer from the open app", "once"),
    "close_ms": Metric("ms", "end of input to the end of the process", "once"),
    "tools_list_ms": Metric("ms", "tools/list", "samples"),
    "status_ms": Metric("ms", "task_status while idle", "samples"),
    "begin_ms": Metric("ms", "a task is accepted", "samples"),
    "handoff_ms": Metric("ms", "a detached Handoff task is accepted", "samples"),
    "task_ms": Metric("ms", "one scripted Agent task, start to done", "samples"),
    "observe_ms": Metric("ms", "one observation", "samples"),
    "first_observe_ms": Metric("ms", "the first observation of a window, which opens the driver", "once"),
    "observe_new_ms": Metric("ms", "one observation of a window that has just changed", "samples"),
    "picture_age_ms": Metric("ms", "age of a window's picture when the client has it", "samples"),
    "stale_frames": Metric("pictures", "pictures that show the window as it was before"),
    "labels_missed": Metric("names", "names in the window that the first observation leaves out"),
    "act_ms": Metric("ms", "one accepted synthetic step", "samples"),
    "plan_ms": Metric("ms", "one checked plan", "samples"),
    "plan_external_ms": Metric("ms", "a plan with a mock status choice", "samples"),
    "plan_vision_ms": Metric("ms", "a plan with mock choices over synthetic pictures", "samples"),
    "frame_age_ms": Metric("ms", "age of the last synthetic picture when the click that relies on it arrives", "samples"),
    "finish_ms": Metric("ms", "a task is finished", "samples"),
    "approval_ms": Metric("ms", "a step needs a yes until the client has its question", "samples"),
    "shown_ms": Metric("ms", "a step needs a yes until its question is on the screen", "samples"),
    "cancel_ms": Metric("ms", "a request is cancelled until it is answered", "samples"),
    "stop_ms": Metric("ms", "stop until the task has stopped", "samples"),
    "reconnect_ms": Metric("ms", "lost app connection until the next answer", "samples"),
    "transaction_ms": Metric("ms", "one empty driver transaction", "samples"),
    "work_per_s": Metric("1/s", "completed cycles of the same work, back to back", "once", True),
    "cpu_start_ms": Metric("ms CPU", "CPU time of the cold start"),
    "cpu_idle_ms": Metric("ms CPU", "CPU time of the idle window"),
    "cpu_active_ms": Metric("ms CPU", "CPU time of the paced work"),
    "cpu_total_ms": Metric("ms CPU", "CPU time of the whole run up to its last stop"),
    "cpu_active_percent": Metric("% of one core", "CPU use while the work is paced"),
    "private_idle": Metric("bytes", "private bytes, idle"),
    "private_peak": Metric("bytes", "peak commit of the whole tree", "once"),
    "private_stopped": Metric("bytes", "private bytes after stop"),
    "ws_idle": Metric("bytes", "working set, idle"),
    "ws_peak": Metric("bytes", "sum of the peak working sets", "once"),
    "ws_stopped": Metric("bytes", "working set after stop"),
    "handles_idle": Metric("handles", "handles, idle"),
    "handles_peak": Metric("handles", "most handles seen", "once"),
    "handles_stopped": Metric("handles", "handles after stop"),
    "threads_idle": Metric("threads", "threads, idle"),
    "threads_peak": Metric("threads", "most threads seen", "once"),
    "threads_stopped": Metric("threads", "threads after stop"),
    "processes_idle": Metric("processes", "processes, idle"),
    "processes_peak": Metric("processes", "most processes seen", "once"),
    "processes_stopped": Metric("processes", "processes after stop"),
    "gpu_idle_percent": Metric("%", "GPU engine use, idle"),
    "gpu_active_percent": Metric("%", "GPU engine use during the paced work"),
    "gpu_memory_idle": Metric("bytes", "GPU memory, idle"),
    "gpu_memory_peak": Metric("bytes", "most GPU memory seen", "once"),
    "gpu_memory_stopped": Metric("bytes", "GPU memory after stop"),
    "io_read": Metric("bytes", "bytes read, files and pipes together"),
    "io_write": Metric("bytes", "bytes written, files and pipes together"),
    "net_connections": Metric("connections", "most open TCP connections seen"),
    "net_requests": Metric("messages", "messages the MCP process sends to the app"),
    "net_bytes": Metric("bytes", "loopback bytes between the MCP process and the app"),
    "growth_private": Metric("bytes", "private bytes gained over the paced cycles", "once"),
    "growth_handles": Metric("handles", "handles gained over the paced cycles", "once"),
    "growth_threads": Metric("threads", "threads gained over the paced cycles", "once"),
}
# A program that runs has some of each. A zero here is a counter that does not work, not a saving. The CPU time of one
# short phase is not in the list: Windows adds it up in steps of about 16 ms, and a small program can stay below one.
NEVER_ZERO = {"cpu_total_ms", "io_read", "io_write", "net_connections", "net_requests", "net_bytes",
              *(f"{name}_{state}" for name in ("private", "ws", "handles", "threads", "processes")
                for state in ("idle", "peak", "stopped"))}
# A value that cannot get better: a program is at least one process, and the rest cannot fall below nothing. An end build
# that is there in every run passes without a gain. Anything else that stays the same is for a person to decide.
LEAST = {**{f"processes_{state}": 1 for state in ("idle", "peak", "stopped")},
         **dict.fromkeys((name for name in METRICS if name.startswith(("gpu_", "growth_"))), 0),
         "stale_frames": 0, "labels_missed": 0}
RESOURCES = tuple(name for name in METRICS if name.split("_")[0] in (
    "cpu", "private", "ws", "handles", "threads", "processes", "gpu", "io", "net", "growth"))
OFFLINE = tuple(name for name in RESOURCES if not name.startswith("net_"))  # Pipes only, no connection to count.
# The points the owner wants better, in his order, and the metrics that answer each. Every metric answers one.
TOPICS = {
    "Start": ("start_cold_ms",),
    "Warm start": ("start_warm_ms",),
    "First answer": ("client_start_ms",),
    "Observation": ("first_observe_ms", "observe_new_ms", "observe_ms", "labels_missed"),
    "Frame age": ("picture_age_ms", "stale_frames", "frame_age_ms"),
    "Question to a person": ("shown_ms", "approval_ms"),
    "Stop": ("stop_ms", "cancel_ms", "close_ms"),
    "Throughput": ("work_per_s",),
    "Other waits": ("tools_list_ms", "status_ms", "begin_ms", "handoff_ms", "task_ms", "act_ms", "plan_ms",
                    "plan_external_ms", "plan_vision_ms", "finish_ms", "reconnect_ms", "transaction_ms"),
    "Memory, steady": ("private_idle", "ws_idle", "growth_private"),
    "Memory, peak": ("private_peak", "ws_peak"),
    "Memory after stop": ("private_stopped", "ws_stopped"),
    **{title: tuple(name for name in METRICS if name.startswith(starts)) for title, starts in {
        "CPU": "cpu_", "GPU": "gpu_",
        "Handles": ("handles_", "growth_handles"), "Threads": ("threads_", "growth_threads"),
        "Processes": "processes_"}.items()},
    "Disk space": ("disk_bytes",),
    "Disk traffic": ("io_read", "io_write"),
    "Network": ("net_connections", "net_requests", "net_bytes"),
    "Must stay at zero": ("failed_runs", "leftover", "net_remote"),
}
SESSION = ("start_cold_ms", "start_warm_ms", "close_ms", "work_per_s")
MCP = (*SESSION, "tools_list_ms", "status_ms", "cancel_ms", "stop_ms", "reconnect_ms")


class Workload(NamedTuple):
    about: str
    metrics: tuple
    launches: int  # Program starts a run needs. They are at least half a minute apart.
    seconds: int  # What a run takes besides those gaps, for the plan only.
    needs: str = ""  # A command line that only some builds have.
    least: dict = {}  # Like LEAST, where the least depends on what the workload starts.


# One end of the connection to the scripted app. In the desktop app both ends belong to the build.
LINKED, BOTH_ENDS = {"net_connections": 1}, {"net_connections": 2}


WORKLOADS = {
    "mcp-handoff": Workload("vayun.exe --mcp --tools handoff against a scripted app",
                            (*MCP, "begin_ms", *RESOURCES), 2, 50, least=LINKED),
    "mcp-drive": Workload("vayun.exe --mcp --tools drive against a scripted app",
                          (*MCP, "begin_ms", "observe_ms", "act_ms", "plan_ms", "finish_ms", *RESOURCES), 2, 50,
                          least=LINKED),
    "mcp-decision": Workload("checked plans with mock choices and synthetic pictures",
                             (*MCP, "begin_ms", "plan_ms", "plan_external_ms", "plan_vision_ms", "frame_age_ms",
                              *RESOURCES), 2, 60, least=LINKED),
    "desktop-demo": Workload("the whole desktop app in Demo, with one MCP client",
                             (*MCP, "client_start_ms", "begin_ms", "handoff_ms", "observe_ms", "approval_ms",
                              *RESOURCES), 3, 110, least=BOTH_ENDS),
    "window": Workload("the whole desktop app looks at the kit's own test window",
                       ("start_cold_ms", "client_start_ms", "begin_ms", "first_observe_ms", "observe_new_ms", "observe_ms",
                        "picture_age_ms", "stale_frames", "labels_missed", "stop_ms", "close_ms", "work_per_s", *RESOURCES),
                       2, 105, least=BOTH_ENDS),
    "question": Workload("a question on the bar of the desktop app in Demo", ("shown_ms",), 1, 10),
    "worker": Workload("the scripted Agent and Drive of the packaged worker, over its pipe",
                       (*SESSION, "task_ms", "observe_ms", "approval_ms", "stop_ms", *OFFLINE), 2, 50),
    "driver-pipe": Workload("empty transactions with the packaged Windows driver",
                            (*SESSION, "transaction_ms", *OFFLINE), 2, 50, "--probe-driver"),
}
# What no run of this kit can show. Printed with every result, so that a clean table is not read as a release.
UNCOVERED = (
    "The first start after the computer was restarted: each build is started once before anything is timed",
    "Reading a window of a person's, and streaming one: the kit only ever looks at its own small test window",
    "Real pointer and keyboard input and its latency: the kit never sends any",
    "What a person sees besides a question on the bar: the panel, the settings and the marks on the screen",
    "Live models, voice and the microphone: need keys and a person",
    "Installing, upgrading and downgrading: need a clean virtual machine",
)
NO_COMMAND = "The reference has no command that opens the driver alone"
STAGES = ("start", "cold start", "client start", "idle", "requests", "paced work", "back to back", "questions",
          "cancel, stop and reconnect", "close", "warm start")
OWN_WORDS = {KIT_NAME, "reference", "end", NO_COMMAND, *STAGES, *WORKLOADS, *METRICS}


class NotComparable(ValueError):
    """The two reports do not describe the same measurement. The text is fixed and safe to print."""


def need(ok, message):
    if not ok:
        raise NotComparable(message)


@cache
def _below(n, m, u):
    """In how many orders of n and m values u pairs or fewer are the other way round."""
    ways = [1] + [0] * u
    # The generating function of the Mann-Whitney count, multiplied out up to u.
    for i in range(1, min(n, m) + 1):
        for at in range(u, max(n, m) + i - 1, -1):
            ways[at] -= ways[at - max(n, m) - i]
        for at in range(i, u + 1):
            ways[at] += ways[at - i]
    return sum(ways)


def interval(reference, end):
    """How much higher the end build is: the range that holds the shift with at least 95% confidence.

    Every end run is paired with every reference run. The range runs from the k-th smallest to the k-th largest of
    those differences. k comes from counting orders (Mann-Whitney), so no bell curve is assumed. From seven runs a
    build on, one odd run cannot move it far. None when there are too few runs for any such statement.
    """
    n, m = len(reference), len(end)
    if not n or not m:
        return None
    k = 0
    while 2 * k < n * m and _below(n, m, k) <= SIDE * comb(n + m, n):
        k += 1
    if not k:
        return None
    differences = sorted(b - a for a in reference for b in end)
    return differences[k - 1], differences[-k]


def spread(values):
    middle = median(values)
    if len(values) < 2 or not middle:
        return 0.0
    low, _, high = quantiles(values, n=4, method="inclusive")
    return (high - low) / abs(middle)


def judge(reference, end, higher=False, least=None):
    """One metric of one workload: a verdict and the range it rests on. `least` is the value nothing can get below."""
    found = interval(reference, end)
    if found is None:
        return MISSING, None
    low, high = found
    worst, best = (-low, -high) if higher else (high, low)
    if worst < 0 or (least is not None and max(end) <= least):
        return PASS, found
    if best > 0:
        return FAIL, found
    if not worst:
        return EQUAL, found
    return (NOISE if max(spread(reference), spread(end)) > NOISY else INCONCLUSIVE), found


def p95(values):
    return sorted(values)[ceil(0.95 * len(values)) - 1]  # Nearest rank. Up to 20 values that is the slowest.


def number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and value == value and abs(value) < 2**63


def series(runs, name):
    """The values per run that are compared for a metric, by statistic. None where a run has no such value."""
    metric = METRICS[name]
    values = [run["metrics"].get(name) for run in runs]
    if metric.kind == "samples":
        if not values or not all(isinstance(v, list) and v and all(map(number, v)) for v in values):
            return None
        return {"median": [median(v) for v in values], "p95": [p95(v) for v in values]}
    if not values or not all(map(number, values)) or (name in NEVER_ZERO and min(values) <= 0):
        return None
    if metric.kind == "value":
        return {"value": values}
    # One value a run has no tail of its own, and a leak in two runs of ten would leave the middle alone. The worse run
    # of each block stands in for the tail.
    blocks = {}
    for run, value in zip(runs, values, strict=True):
        blocks.setdefault(run["block"], []).append(value)
    return {"value": values, "worst": [(min if metric.higher else max)(v) for v in blocks.values()]}


def row(workload, metric, statistic, verdict, reference=None, end=None, found=None, note=""):
    return dict(workload=workload, metric=metric, statistic=statistic, verdict=verdict, reference=reference, end=end,
                interval=None if found is None else list(found), note=note)


def _runs(report, name, side):
    """The runs of a workload, only when both builds were measured in turn as planned."""
    entry = report["workloads"][name]
    runs, slots = entry["runs"], [i for i, which in enumerate(ORDER) if which == side]
    need(len(runs) == entry["blocks"] * len(slots) > 0, "The runs are not complete blocks of four")
    planned = [(block, slot) for block in range(entry["blocks"]) for slot in slots]
    need([(run["block"], run["slot"]) for run in runs] == planned, "The runs are not complete blocks of four")
    need(len(entry["untimed"]) == 1, "A build was not started once before the first block")
    return runs


def _interrupted(reference, end):
    """The workloads that were stopped half way, with the runs they had and how many failed in each build."""
    pairs = list(zip(reference["interrupted"], end["interrupted"], strict=True))
    need(all(a["workload"] == b["workload"] for a, b in pairs), "The builds were not measured in turn in one session")
    return [dict(workload=a["workload"], runs=a["runs"] + b["runs"], failed=[a["failed"], b["failed"]]) for a, b in pairs]


def compare(reference, end):
    """Every verdict for two reports of the same session, and the overall one."""
    for report in (reference, end):
        need(isinstance(report, dict) and report.get("format") == FORMAT and report.get("kit") == KIT_NAME,
             "Not a report of this kit")
    need((reference["role"], end["role"]) == ("reference", "end"), "Give the reference report first, then the end report")
    itself = [report.get("itself", False) for report in (reference, end)]
    need(itself[0] is itself[1], "Only one report is of a build against itself")
    need((reference["identity"]["digest"] == end["identity"]["digest"]) is itself[0], "Both reports are of the same build")
    for key in ("protocol", "machine"):
        need(reference[key] == end[key], f"The two reports differ in their {key}")
    stopped = _interrupted(reference, end)
    rows = []
    for name, workload in WORKLOADS.items():
        sides = [report["workloads"].get(name) for report in (reference, end)]
        absent = [report["no_counterpart"].get(name) for report in (reference, end)]
        if any(absent):
            need(not any(sides), "A workload without a counterpart has runs")
            continue
        if not all(sides):
            rows.append(row(name, "all", "", MISSING, note="not measured"))
            continue
        need(sides[0]["session"] == sides[1]["session"] and sides[0]["blocks"] == sides[1]["blocks"],
             "The builds were not measured in turn in one session")
        runs = [_runs(report, name, side) for side, report in enumerate((reference, end))]
        # Only the times of the start before the first block are left out. What went wrong in it counts.
        tried = [side["untimed"] + part for side, part in zip(sides, runs)]
        # A failure does not go away because somebody then stopped the kit and started again.
        failed = [sum(not run["ok"] for run in part) + sum(item["failed"][side] for item in stopped if item["workload"] == name)
                  for side, part in enumerate(tried)]
        verdict = FAIL if failed[1] else MISSING if failed[0] else PASS
        rows.append(row(name, "failed_runs", "count", verdict, *failed, note="failed runs are not repeated or dropped"))
        good = [[run for run in part if run["ok"]] for part in runs]
        for key, note in (("net_remote", "must be loopback only"), ("leftover", "no process may stay behind")):
            counts = [[run["metrics"].get(key) for run in part if run["ok"]] for part in tried]
            known = [bool(part) and all(map(number, part)) for part in counts]
            most = [max(part) if ok else None for part, ok in zip(counts, known)]
            rows.append(row(name, key, "most", FAIL if most[1] else PASS if all(known) else MISSING, *most, note=note))
        for metric in workload.metrics:
            values = [series(part, metric) for part in good]
            if None in values:
                rows.append(row(name, metric, "", MISSING, note="unavailable or zero in at least one run"))
                continue
            for statistic in values[0]:
                a, b = values[0][statistic], values[1][statistic]
                verdict, found = judge(a, b, METRICS[metric].higher, {**LEAST, **workload.least}.get(metric))
                rows.append(row(name, metric, statistic, verdict, median(a), median(b), found,
                                "too few runs" if verdict == MISSING else ""))
    size = [report["identity"]["bytes"] for report in (reference, end)]
    verdict = PASS if size[1] < size[0] else FAIL if size[1] > size[0] else EQUAL
    rows.append(row("installation", "disk_bytes", "exact", verdict, *size,
                    found=(size[1] - size[0],) * 2))
    verdicts = {item["verdict"] for item in rows}
    overall = FAIL if FAIL in verdicts else PASS if verdicts == {PASS} else "blocked"
    skipped = {**reference["no_counterpart"], **end["no_counterpart"]}
    return dict(verdict="itself" if itself[0] else overall, rows=rows, no_counterpart=skipped, interrupted=stopped, uncovered=list(UNCOVERED),
                package=_package(reference, end), cpu_percent=reference["protocol"].get("cpu_percent"),
                builds=[report["identity"]["digest"] for report in (reference, end)])


def _package(*reports):
    """The bytes of each file by name, for both builds. None where a build has no such file among its largest."""
    listed = [dict(report.get("package", {}).get("largest", ())) for report in reports]
    others = [report.get("package", {}).get("others") for report in reports]
    names = sorted(listed[0].keys() | listed[1].keys(), key=lambda name: -max(part.get(name, 0) for part in listed))
    return dict(files=[[name, *(part.get(name) for part in listed)] for name in names], others=others)


def noise(result):
    """For a build against itself: how far apart the same program measures, per row. A smaller gain cannot be shown.

    `apart` marks a range without zero. There is no real difference, so the computer or the kit made this one.
    """
    return [dict(workload=item["workload"], metric=item["metric"], statistic=item["statistic"], value=item["reference"],
                 off=max(map(abs, item["interval"])), apart=not item["interval"][0] <= 0 <= item["interval"][1])
            for item in result["rows"] if item["interval"] and item["workload"] != "installation"]


ANSWERS = {PASS: "yes", FAIL: "NO, WORSE", EQUAL: "no, the same", INCONCLUSIVE: "not shown, measure more",
           NOISE: "not shown, unsteady", MISSING: "not measured"}
# From the best to the worst. A metric with two statistics is as good as the worse one.
SEVERITY = (PASS, EQUAL, INCONCLUSIVE, NOISE, MISSING, FAIL)
OTHER_ROWS = {"disk_bytes": ("bytes", "size of the package"), "failed_runs": ("runs", "failed runs"),
              "leftover": ("processes", "processes left behind"),
              "net_remote": ("connections", "connections past this computer"), "all": ("", "the whole workload")}


def summary(result):
    """One line per metric and workload, in the owner's order, with the answer in plain words."""
    groups = {}
    for item in result["rows"]:
        groups.setdefault((item["metric"], item["workload"]), []).append(item)
    lines = []
    for topic, metrics in {**TOPICS, "Not run": ("all",)}.items():
        for (metric, workload), items in groups.items():
            if metric not in metrics:
                continue
            verdict = max((item["verdict"] for item in items), key=SEVERITY.index)
            unit, about = METRICS[metric][:2] if metric in METRICS else OTHER_ROWS[metric]
            answer = ANSWERS[verdict]
            if verdict == PASS and topic == "Must stay at zero":
                answer = "zero"
            elif verdict == PASS and any(low <= 0 <= high for low, high in (item["interval"] for item in items)):
                answer = "cannot get better"  # A pass whose range reaches "the same": the value is at its least.
            lines.append(dict(topic=topic, metric=metric, about=about, workload=workload, unit=unit, verdict=verdict,
                              answer=answer, **{side: [item[side] for item in items] for side in ("reference", "end")}))
    return lines


UNSAFE = re.compile(r"[\\/:@%$~\r\n]")


def names_someone(text, private):
    """Whether one of these names stands in the text by itself, also between dashes or dots."""
    return any(name and re.search(rf"(?<![^\W_]){re.escape(name)}(?![^\W_])", text, re.IGNORECASE) for name in private)


def check_private(value, private=()):
    """Refuse a report with anything but numbers and short plain words. The message never repeats what was found."""
    if isinstance(value, dict):
        for key, item in value.items():
            check_private(key, private)
            check_private(item, private)
    elif isinstance(value, (list, tuple)):
        for item in value:
            check_private(item, private)
    elif isinstance(value, str):
        # The kit's own words say nothing about anybody, even where an account is called "end".
        if len(value) > 120 or UNSAFE.search(value) or (value not in OWN_WORDS and names_someone(value, private)):
            raise ValueError("A report holds text that could be personal")
    elif value is not None and not number(value) and not isinstance(value, bool):
        raise ValueError("A report holds an unexpected value")
