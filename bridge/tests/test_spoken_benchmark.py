"""qa/live's spoken benchmark, run against a stand-in for the bridge (no desktop, no sound, no cloud)."""

import json
import os
import sys
import urllib.request
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
LIVE = REPO / "qa" / "live"
sys.path.insert(0, str(LIVE))

import speech  # noqa: E402
import spoken  # noqa: E402
from spoken_tasks import SENTENCES  # noqa: E402

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="the benchmark is for macOS; its stand-ins are POSIX")

# Speaks the bridge's protocol on stdin and stdout; the tenth frame is the last of a 0.1 s sentence.
FAKE_BRIDGE = """
import json, os, sys
from pathlib import Path
folder, how, frames, runs = Path(os.environ["FAKE"]), os.environ["FAKE_HOW"], 0, 0
say = lambda **event: print(json.dumps(event), flush=True)
(folder / "began.json").write_text(json.dumps([sys.argv[1:], os.environ["PYTHONPATH"], os.environ["VAYUN_AGENT"]]))
for line in sys.stdin:
    command = json.loads(line)
    assert command.pop("dir") == "command"
    if command["type"] != "voice_pcm":
        with (folder / "commands.jsonl").open("a") as out:
            print(json.dumps(command), file=out)
    if command["type"] == "set_live_voice":
        if how == "exits":
            sys.exit(3)
        if how == "refused":
            say(type="live_voice", on=False, reason="no key")
        elif how != "silent":
            say(type="live_voice", on=False, reason="")
            say(type="voice_ready")
    if command["type"] == "voice_pcm":
        frames += 1
        if frames % 10 == 0 and how != "ignores":
            say(type="voice_audio", pcm="AAAA")
            say(type="voice_request", text="add them", submit=True)
    if command["type"] == "stop":
        say(type="stopped", task=command["task"])
    if command["type"] == "follow_up":
        (folder / "Calculator").touch()
        say(type="thinking", task=command["task"])
        say(type="done", task=command["task"], summary="130,543")
    if command["type"] == "start" and how == "changes":
        say(type="thinking", task=command["task"])
        say(type="done", task=command["task"], summary="nothing")
        say(type="voice_request", text="no, add these", submit=True)
    elif command["type"] == "start":
        runs += 1
        (folder / "Calculator").touch()
        say(type="thinking", task=command["task"])
        if how == "dies":
            sys.exit(3)
        if how == "touched":
            say(type="paused", task=command["task"], reason="You moved the mouse")
        if how != "works":
            continue
        log = [{"event": "task_received", "t_ms": 0.0}, {"event": "model_call_ended", "t_ms": 9.0, "n": 1, "ms": 5.0}]
        (Path(os.environ["VAYUN_RUN_LOGS"]) / f"{runs}.jsonl").write_text(chr(10).join(map(json.dumps, log)))
        say(type="step", task=command["task"], preview="a picture")
        say(type="done", task=command["task"], summary="130,543")
"""


@pytest.fixture
def desk(tmp_path, monkeypatch):
    """A desktop where Calculator is open while its file exists, and a run's bridge is the stand-in."""
    live = tmp_path / "qa" / "live"
    live.mkdir(parents=True)
    (live / "locked_bridge.py").write_text(FAKE_BRIDGE)
    (tmp_path / "commands.jsonl").touch()
    monkeypatch.setattr(spoken, "HERE", live)
    monkeypatch.setattr(spoken, "LATE_S", 0.3)
    monkeypatch.setattr(speech, "LEAD_S", 0.04)
    monkeypatch.setattr(speech, "TRAILING_S", 0.06)
    monkeypatch.setattr(spoken, "recording", lambda words, voice, folder: b"\1\0" * 1600)
    monkeypatch.setattr(spoken, "pids", lambda app: {4242} if (tmp_path / app).exists() else set())
    monkeypatch.setattr(spoken, "calc_tree", lambda: "1 text Description: result, Value: 130,543")
    kill = os.kill
    monkeypatch.setattr(os, "kill", lambda pid, sig: (tmp_path / "Calculator").unlink() if pid == 4242 else kill(pid, sig))
    monkeypatch.setenv("FAKE", str(tmp_path))
    monkeypatch.setenv("FAKE_HOW", "works")
    return tmp_path


def _bench(desk, monkeypatch, *args):
    out = desk / "out"
    monkeypatch.setattr(sys, "argv", ["spoken.py", "--out", str(out), "--bridge-root", str(REPO), *args])
    spoken.main()
    return out, [json.loads(line) for line in (out / "runs.jsonl").read_text().splitlines()]


def _lets_it_read_everything(close):
    """The benchmark kills its bridge right after the last stop, so on a busy machine that line was never read."""
    def patient(bridge):
        bridge.process.stdin.close()
        bridge.process.wait(timeout=20)
        close(bridge)
    return patient


def test_a_sentence_is_said_judged_and_profiled_run_by_run(desk, monkeypatch):
    monkeypatch.setattr(spoken.VoiceBridge, "close", _lets_it_read_everything(spoken.VoiceBridge.close))
    out, runs = _bench(desk, monkeypatch, "--tasks", "sum", "--runs", "2")
    assert [(r["task"], r["run"], r["ok"], r["valid"], r["brain_calls"]) for r in runs] == [
        ("sum", 0, True, True, 1), ("sum", 1, True, True, 1)]
    assert runs[0]["seen"] == {"opened": ["Calculator"], "display": "130,543", "page": {}, "started": True, "ending": "done", "passed_on": ["add them"]}
    assert len(runs[0]["commit"]) == 40 and 0 <= runs[0]["ended_s"] < 10
    assert json.loads((desk / "began.json").read_text()) == [["Calculator", "Dictionary"], str(REPO / "bridge"), "jiuwen"]
    sent = [json.loads(line) for line in (desk / "commands.jsonl").read_text().splitlines()]
    assert [(c["type"], c.get("task")) for c in sent] == [
        ("set_live_voice", None), ("start", "sum-0"), ("stop", "sum-0"), ("start", "sum-1"), ("stop", "sum-1")]
    assert sent[0] == {"type": "set_live_voice", "on": True, "voice_provider": "gemini"}
    kept = [json.loads(line)["ev"] for line in (out / "sum-1.events.jsonl").read_text().splitlines()]
    assert kept[-1]["type"] == "done" and not any("preview" in ev or ev["type"] == "voice_audio" for ev in kept)
    assert (out / "profiles.html").read_text().count("<svg ") == 2
    assert "the sentence: -0.10 to 0.00 s" in (out / "sum-0.profile.svg").read_text()
    assert not (desk / "Calculator").exists()


@pytest.mark.parametrize(("how", "task", "found"), [
    ("ignores", "dont-open", {"ok": True, "valid": True, "why": ""}),
    ("ignores", "sum", {"ok": False, "valid": True, "why": "ended with timeout"}),
    ("hangs", "sum", {"ok": False, "valid": True, "why": "ended with timeout"}),
    ("hangs", "dont-open", {"ok": False, "valid": True, "false_start": True, "why": "started a task, opened Calculator"}),
    ("touched", "sum", {"valid": False, "invalid_because": "You moved the mouse"}),
])
def test_a_run_that_does_not_end_by_itself_is_recorded_for_what_it_was(desk, monkeypatch, how, task, found):
    monkeypatch.setenv("FAKE_HOW", how)
    monkeypatch.setattr(spoken, "LIMIT_S", 0.6)
    monkeypatch.setattr(spoken, "QUIET_S", 0.6)
    _, [run] = _bench(desk, monkeypatch, "--tasks", task)
    assert {key: run[key] for key in found} == found


@pytest.mark.parametrize(("how", "why"), [("refused", "not available: no key"), ("silent", "did not become ready"),
                                          ("exits", "The bridge exited")])
def test_a_bridge_without_cloud_voice_stops_the_benchmark(desk, monkeypatch, how, why):
    monkeypatch.setenv("FAKE_HOW", how)
    monkeypatch.setattr(spoken, "READY_S", 0.5 if how == "silent" else 20.0)
    with pytest.raises(SystemExit, match=why):
        _bench(desk, monkeypatch, "--tasks", "sum")


def test_a_change_that_comes_after_the_task_ended_goes_on_from_it(desk, monkeypatch):
    monkeypatch.setenv("FAKE_HOW", "changes")
    monkeypatch.setattr(spoken, "over", lambda task, events, said, now: sum(e["ev"]["type"] == "done" for e in events) == 2)
    _, [run] = _bench(desk, monkeypatch, "--tasks", "sum")
    sent = [json.loads(line) for line in (desk / "commands.jsonl").read_text().splitlines()]
    assert run["ok"] and sent[2] == {"type": "follow_up", "task": "sum-0", "text": "no, add these", "ui": ["confirm_picture"]}


def test_a_bridge_that_exits_during_a_run_leaves_its_events(desk, monkeypatch):
    monkeypatch.setenv("FAKE_HOW", "dies")
    with pytest.raises(SystemExit, match="The bridge exited"):
        _bench(desk, monkeypatch, "--tasks", "sum")
    assert '"thinking"' in (desk / "out" / "sum-0.events.jsonl").read_text()


def test_a_browser_is_asked_for_before_anything_is_said(desk, monkeypatch):
    with pytest.raises(SystemExit, match="need --browser"):
        _bench(desk, monkeypatch, "--tasks", "sum,form")
    assert not (desk / "began.json").exists()


def test_a_run_whose_apps_cannot_be_read_keeps_its_events(desk, monkeypatch):
    monkeypatch.setattr(spoken, "calc_tree", lambda: 1 / 0)
    with pytest.raises(ZeroDivisionError):
        _bench(desk, monkeypatch, "--tasks", "sum")
    assert '"done"' in (desk / "out" / "sum-0.events.jsonl").read_text()


def test_the_benchmark_refuses_an_unknown_sentence_and_an_app_that_is_already_open(desk, monkeypatch):
    with pytest.raises(SystemExit, match="Unknown sentences: dance"):
        _bench(desk, monkeypatch, "--tasks", "sum,dance")
    (desk / "Calculator").touch()
    with pytest.raises(SystemExit, match="Close Calculator first"):
        _bench(desk, monkeypatch, "--tasks", "sum")
    assert (desk / "Calculator").exists()  # not closed: it is the person's


def test_a_page_sentence_opens_its_page_in_the_test_browser_and_closes_both(tmp_path, monkeypatch):
    monkeypatch.setattr(spoken.time, "sleep", lambda s: None)
    monkeypatch.setattr(spoken, "pids", lambda app: set())
    program = tmp_path / f"{spoken.BROWSER}.app" / "Contents" / "MacOS" / spoken.BROWSER
    program.parent.mkdir(parents=True)
    program.write_text("#!/bin/sh\nexec sleep 60\n")
    program.chmod(0o755)
    began, popen = [], spoken.subprocess.Popen
    monkeypatch.setattr(spoken.subprocess, "Popen", lambda args, **more: began.append((args, popen(args, **more))) or began[-1][1])
    for name, title in (("browse", b"Mock Travel"), ("form", b"Planner test page")):
        with spoken.test_page(SENTENCES[name], tmp_path / f"{spoken.BROWSER}.app") as page:
            args, browser = began[-1]
            assert args[0] == str(program) and f"--app={page.url}" in args and browser.poll() is None
            assert title in urllib.request.urlopen(page.url).read()
            assert spoken.look(SENTENCES[name], page, []).page == page.state
        assert browser.poll() is not None
        with pytest.raises(OSError):
            urllib.request.urlopen(page.url)


def test_a_test_browser_that_is_already_open_is_left_alone(monkeypatch):
    monkeypatch.setattr(spoken, "pids", lambda app: {4242})
    with pytest.raises(SystemExit, match="Close Google Chrome for Testing first"):
        with spoken.test_page(SENTENCES["form"], Path(f"/Applications/{spoken.BROWSER}.app")):
            pass


@pytest.mark.parametrize("browser", [None, Path("/Applications/Google Chrome.app")])
def test_a_page_sentence_needs_the_test_browser(browser):
    with pytest.raises(SystemExit, match=spoken.BROWSER), spoken.test_page(SENTENCES["form"], browser):
        pass


def test_a_sentence_without_a_page_opens_none():
    with spoken.test_page(SENTENCES["sum"], None) as page:
        assert page is None


@pytest.mark.parametrize(("event", "reply"), [
    ({"type": "voice_request", "text": " add 1 and 2 ", "submit": True},
     {"type": "start", "task": "t", "text": "add 1 and 2", "mode": "act", "ui": ["confirm_picture"]}),
    ({"type": "voice_request", "text": "add", "submit": False}, None),
    ({"type": "voice_steer", "task": "t", "text": "no, 3"},
     {"type": "follow_up", "task": "t", "text": "no, 3", "steer": True, "ui": ["confirm_picture"]}),
    ({"type": "confirm", "id": "q1"}, {"type": "answer", "task": "t", "id": "q1", "allow": False}),
    ({"type": "done"}, None),
])
def test_voice_events_are_answered_as_the_overlay_answers_them(event, reply):
    assert spoken.overlay_reply(event, "t", []) == reply


def test_a_request_on_a_sentences_first_words_is_passed_on_as_early():
    said = {"type": "voice_request", "text": "Open Calculator and", "submit": True, "early": True}
    assert spoken.overlay_reply(said, "t", [])["early"] is True
    assert spoken.overlay_reply(said, "t", _events((1.0, "asked", {}), (2.0, "done", {})))["early"] is True
    assert "early" not in spoken.overlay_reply({**said, "early": False}, "t", [])


@pytest.mark.parametrize(("early", "started"), [(True, False), (False, True)])
def test_a_task_that_began_early_is_judged_by_what_it_did(monkeypatch, early, started):
    monkeypatch.setattr(spoken, "pids", lambda app: set())
    seen = spoken.look(SENTENCES["side-talk"], None, _events((1.0, "asked", {"early": early}), (2.0, "stopped", {})))
    assert seen.started is started and spoken.judge(SENTENCES["side-talk"], seen).ok is early


ASIDE = "Mum, I will call you back after lunch, okay?"
OPENED = [(1.0, "asked", {"early": True}), (2.0, "voice_steer", {"text": "Open Calculator, please."}), (3.0, "done", {}),
          (4.0, "asked", {"early": True})]


@pytest.mark.parametrize(("then", "ok"), [
    ([(5.0, "stopped", {})], True), ([], True),
    ([(5.0, "voice_steer", {"text": ASIDE}), (6.0, "done", {})], False),
    ([(5.0, "voice_steer", {"text": ASIDE}), (6.0, "stopped", {})], False)])
def test_words_for_somebody_else_after_a_request_are_right_only_when_they_are_dropped(monkeypatch, then, ok):
    monkeypatch.setattr(spoken, "pids", lambda app: {7} if app == "Calculator" else set())
    task = SENTENCES["aside"]
    events = _events(*(OPENED if then else OPENED[:3]), *then)
    assert spoken.judge(task, spoken.look(task, None, events)).ok is ok


def test_side_talk_that_is_taken_for_a_request_fails_though_nothing_opened(monkeypatch):
    monkeypatch.setattr(spoken, "pids", lambda app: set())
    task, rows = SENTENCES["side-talk"], [(1.0, "asked", {"early": True}), (2.0, "voice_steer", {"text": ASIDE}), (3.0, "done", {})]
    assert not spoken.judge(task, spoken.look(task, None, _events(*rows))).ok


def test_a_request_made_while_a_task_runs_starts_no_second_one():
    said = {"type": "voice_request", "text": "add", "submit": True}
    assert spoken.overlay_reply(said, "t", _events((1.0, "asked", {}))) is None
    assert spoken.overlay_reply(said, "t", _events((1.0, "asked", {}), (2.0, "done", {}), (3.0, "asked", {}))) is None
    assert spoken.overlay_reply(said, "t", _events((1.0, "asked", {}), (2.0, "done", {})))["type"] == "follow_up"


def _events(*rows):
    return [{"t": at, "ev": {"type": kind, **more}} for at, kind, more in rows]


def test_a_quiet_sentence_is_watched_for_its_whole_time_and_another_until_it_ends():
    done, quiet, task = _events((1.0, "asked", {}), (5.0, "done", {})), SENTENCES["dont-open"], SENTENCES["sum"]
    assert not spoken.over(quiet, done, 0.0, 11.9) and spoken.over(quiet, [], 0.0, 12.0)
    assert not spoken.over(task, done, 0.0, 7.9) and spoken.over(task, done, 0.0, 8.0)  # a late change may still come
    assert not spoken.over(task, done, 6.0, 8.9) and spoken.over(task, done, 6.0, 9.0)
    assert not spoken.over(task, [], 0.0, 99.0) and spoken.over(task, [], 0.0, 100.0)


def test_speech_during_a_task_is_nobodys_hands():
    assert spoken.touched(_events((1.0, "paused", {"reason": "Holding…"}))) == ""


def test_only_hands_on_the_desk_make_a_run_invalid():
    assert spoken.touched(_events((1.0, "paused", {"reason": "Paused by voice"}))) == ""
    assert spoken.touched(_events((1.0, "paused", {"reason": "You moved the mouse"}))) == "You moved the mouse"
