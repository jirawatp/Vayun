"""The run log: one JSONL file per run, the latest few kept, timings and lengths only."""

import json
import os
from pathlib import Path

from openskydive_bridge.plan_runner import PlanRun
from openskydive_bridge.run_log import RunLog, folder

from .test_plan_runner import Calculator, instant


class Clock:
    def __init__(self):
        self.now = 100.0

    def __call__(self) -> float:
        return self.now


def lines(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]


def test_explicit_timing_folder_and_off_values(tmp_path):
    assert folder({}) is None
    assert folder({"OPENSKYDIVE_MCP_FILE": str(tmp_path / "mcp.json")}) is None
    assert folder({"OPENSKYDIVE_RUN_LOGS": str(tmp_path)}) == tmp_path
    for off in ("", "off", "OFF", "0", "no", "false"):
        assert folder({"OPENSKYDIVE_RUN_LOGS": off}) is None


def test_each_mark_is_one_line_timed_from_the_start(tmp_path):
    clock = Clock()
    log = RunLog.start(tmp_path, clock=clock)
    log.mark("task_received", query_len=12)
    clock.now += 0.25
    log.mark("agent_built", ms=250.0)
    assert lines(log.path) == [{"event": "task_received", "t_ms": 0.0, "query_len": 12},
                               {"event": "agent_built", "t_ms": 250.0, "ms": 250.0}]


def test_only_the_latest_runs_are_kept(tmp_path):
    for n in range(5):
        old = tmp_path / f"20261201-10000{n}-42-00000{n}.jsonl"
        old.write_text("{}\n")
        os.utime(old, (1000 + n, 1000 + n))
    (tmp_path / "notes.txt").write_text("not a run")
    log = RunLog.start(tmp_path, keep=3, now=lambda: 2000.0)  # within MAX_AGE of them: only the count prunes
    kept = sorted(path.name for path in tmp_path.glob("*.jsonl"))
    assert kept == sorted(["20261201-100003-42-000003.jsonl", "20261201-100004-42-000004.jsonl", log.path.name])
    assert (tmp_path / "notes.txt").exists()


def test_other_jsonl_files_in_the_folder_are_never_removed(tmp_path):
    """(review 1, item 12) OPENSKYDIVE_RUN_LOGS may name a folder that holds other files."""
    for n in range(5):
        other = tmp_path / f"data-{n}.jsonl"
        other.write_text("{}\n")
        os.utime(other, (1000 + n, 1000 + n))
    RunLog.start(tmp_path, keep=2)
    assert all((tmp_path / f"data-{n}.jsonl").exists() for n in range(5))


def test_a_folder_that_cannot_be_written_logs_nothing_and_fails_nothing(tmp_path):
    blocker = tmp_path / "file"
    blocker.write_text("")
    log = RunLog.start(blocker / "runs")
    assert log.path is None
    log.mark("task_received")  # no error
    off = RunLog.start(None)
    off.mark("task_received")
    assert off.path is None


async def test_a_plan_records_typed_text_by_its_length_only():
    secret = "my secret words"
    step = {"kind": "type", "title": "Type the note", "text": secret, "expect": {"kind": "none"}}
    outcome = await PlanRun(Calculator(), sleep=instant)({"app": "Calculator", "steps": [step]})
    assert outcome.records[0]["text_len"] == len(secret)
    assert secret not in json.dumps(outcome.records) and secret not in json.dumps(outcome.before)


def test_runs_are_kept_for_seven_days_not_by_count(tmp_path):
    """(v8.1 Mac runs, 12-21) Twenty runs were less than one evening's tasks: a run is kept for seven days."""
    from openskydive_bridge.run_log import MAX_AGE

    now = 10_000_000.0
    for n in range(30):
        recent = tmp_path / f"20261221-1000{n:02d}-42-0000{n:02d}.jsonl"
        recent.write_text("{}\n")
        os.utime(recent, (now - 3600 - n, now - 3600 - n))
    old = tmp_path / "20261201-100000-42-000099.jsonl"
    old.write_text("{}\n")
    os.utime(old, (now - MAX_AGE - 1, now - MAX_AGE - 1))
    log = RunLog.start(tmp_path, now=lambda: now)
    assert MAX_AGE == 7 * 24 * 3600
    assert not old.exists() and len(list(tmp_path.glob("*.jsonl"))) == 31 and log.path.exists()
