"""qa/live's run profile: where a run's time went, from its events and its run log (no desktop, no cloud)."""

import json
import sys
from pathlib import Path

import pytest

LIVE = Path(__file__).resolve().parents[2] / "qa" / "live"
sys.path.insert(0, str(LIVE))

import run_profile  # noqa: E402


def _events(*rows):
    return [{"t": at, "ev": {"type": kind, **more}} for at, kind, more in rows]


LOG = [{"event": "task_received", "t_ms": 0.0}, {"event": "model_call_ended", "t_ms": 2000.0, "n": 1, "ms": 1500.0},
       {"event": "tool_call", "t_ms": 3000.0, "name": "computer_use", "ms": 1000.0},
       {"event": "model_call_ended", "t_ms": 4500.0, "n": 2, "ms": 1000.0}]
EVENTS = _events((101.0, "thinking", {}), (102.0, "step", {}), (103.0, "thinking", {}), (106.0, "done", {}))


def _run():
    return run_profile.profile("sum <1>", EVENTS, [LOG], 100.0, 2.5)


def test_a_profile_counts_from_the_end_of_the_sentence_and_accounts_for_every_second():
    run = _run()
    assert [(s.kind, s.start, s.end) for s in run.spans] == [
        ("You", -2.5, 0.0), ("Brain", 1.5, 3.0), ("Hands", 3.0, 4.0), ("Brain", 4.5, 5.5)]
    assert run_profile.totals(run) == {
        "first_step_s": 3.0, "ended_s": 6.0, "brain_calls": 2, "actions": 1, "waiting_on_hearing_s": 1.5,
        "waiting_on_brain_s": 2.5, "waiting_on_hands_s": 1.0, "waiting_on_between_steps_s": 1.0}


def test_hands_count_before_the_brain_and_work_before_the_end_of_the_sentence_is_not_waited_on():
    found = [run_profile.Span("Brain", -1.0, 2.0, ""), run_profile.Span("Hands", 1.0, 3.0, "")]
    assert [(p.kind, p.start, p.end) for p in run_profile.waiting(found, 3.0)] == [("Brain", 0.0, 1.0), ("Hands", 1.0, 3.0)]


def test_a_long_sentence_does_not_crowd_the_seconds_and_an_empty_run_is_still_drawn():
    assert list(run_profile.Axis(-20.0, 30.0).seconds()) == [-15, -10, -5, 0, 5, 10, 15, 20, 25, 30]
    assert ">1 s</text>" in run_profile.svg(run_profile.profile("nothing", [], [], 100.0, 0.0))


def test_a_second_task_is_placed_where_it_began():
    events = [*EVENTS, *_events((110.0, "thinking", {}), (111.0, "thinking", {}), (112.0, "done", {}))]
    assert run_profile.starts(events) == [101.0, 110.0]


DRAWN = Path(__file__).parent / "fixtures" / "run-profile.svg"  # looked at once by eye: its lanes, colours and labels


def test_a_profile_is_drawn_with_its_lanes_colours_and_moments():
    ended = [("model_call_ended", {"n": 1}, 1500, 1500), ("model_call_ended", {"n": 2}, 3500, 1500),
             ("model_call_ended", {"n": 3}, 6600, 1600), ("model_call_ended", {"n": 4}, 8000, 900),
             *(("tool_call", {"name": "computer_use"}, end, ms) for end, ms in ((2000, 500), (3800, 300), (5000, 1200)))]
    log = [LOG[0], *({"event": event, "t_ms": end, "ms": ms, **more} for event, more, end, ms in ended)]
    events = _events((101.0, "thinking", {}), (109.0, "done", {}))
    run = run_profile.profile("Open Calculator <spoken>", events, [log], 100.0, 3.0)
    assert run_profile.svg(run) == DRAWN.read_text(encoding="utf-8")


@pytest.mark.parametrize(("low", "high", "labels"), [
    (0.0, 14.0, [*range(1, 15)]), (0.0, 14.5, [2, 4, 6, 8, 10, 12, 14]), (-3.0, 3.9, [-2, -1, 0, 1, 2, 3]),
    (0.0, 70.0, [*range(5, 71, 5)]), (0.0, 141.0, [*range(20, 141, 20)]), (0.0, 300.0, [60, 120, 180, 240, 300]),
    (0.0, 9000.0, [3600, 7200])])
def test_the_time_axis_names_at_most_fourteen_whole_seconds(low, high, labels):
    assert list(run_profile.Axis(low, high).seconds()) == labels


def test_a_very_short_call_can_still_be_seen_and_a_typed_task_is_marked_as_sent():
    run = run_profile.Profile("typed", "done", 100.0, (run_profile.Span("Hands", 50.0, 50.001, "click"),))
    drawn = run_profile.svg(run)
    assert 'width="1.0" height="22" fill="#d85a30"><title>click: 50.00 to 50.00 s' in drawn
    assert ">sent<" in drawn and ">end of speech<" not in drawn


def test_the_page_has_every_profile_of_the_folder_in_order(tmp_path):
    for name in ("b", "a"):
        (tmp_path / f"{name}.profile.svg").write_text(f"<svg>{name}</svg>", encoding="utf-8")
    page = run_profile.page(tmp_path)
    assert page == tmp_path / "profiles.html"
    assert "<svg>a</svg>\n<svg>b</svg>" in page.read_text(encoding="utf-8")


def test_a_run_in_which_nothing_happened_can_be_drawn():
    assert "final: none" in run_profile.svg(run_profile.profile("quiet", [], [], 100.0, 1.0))


def test_only_the_agents_own_new_logs_are_read(tmp_path):
    for name, event in (("1", "task_received"), ("2", "voice_on"), ("3", "task_received")):
        (tmp_path / f"{name}.jsonl").write_text(json.dumps({"event": event, "t_ms": int(name)}) + "\n", encoding="utf-8")
    assert run_profile.read_logs(tmp_path, {tmp_path / "1.jsonl"}) == [[{"event": "task_received", "t_ms": 3}]]


def test_a_damaged_log_line_costs_its_bar_and_not_the_run(tmp_path, capsys):
    good = [json.dumps(line) for line in LOG]
    damaged = ['{"event": "tool_ca', "[]", '{"t_ms": 1}', '{"event": "tool_call", "t_ms": 5}',
               '{"event": "tool_call", "t_ms": 5, "ms": "x"}']
    (tmp_path / "a.jsonl").write_text("\n".join([*good, *damaged]), encoding="utf-8")
    assert run_profile.read_logs(tmp_path, set()) == [LOG]
    assert "a.jsonl: 5 damaged lines" in capsys.readouterr().err


def test_a_model_call_that_never_answered_is_waited_on_as_the_brain():
    log = [LOG[0], {"event": "model_call_started", "t_ms": 500.0, "n": 1},
           {"event": "model_call_started", "t_ms": 1500.0, "n": 2}, {"event": "model_call_ended", "t_ms": 2000.0, "n": 2, "ms": 500.0},
           {"event": "model_call_started", "t_ms": 3000.0, "n": 3}]
    run = run_profile.profile("hung", EVENTS, [log], 100.0, 0.0)
    assert [(s.start, s.end, s.label) for s in run.of("Brain")] == [
        (1.5, 2.5, "no answer"), (2.5, 3.0, "call 2"), (4.0, 6.0, "no answer")]
    assert run_profile.totals(run)["waiting_on_brain_s"] == 3.5


def test_the_logs_folder_already_set_for_the_bridge_is_the_one_read(tmp_path):
    assert run_profile.log_folder({"VAYUN_RUN_LOGS": "/logs"}, tmp_path, "v2") == Path("/logs")
    assert run_profile.log_folder({"VAYUN_RUN_LOGS": "~/logs"}, tmp_path, "v2") == Path.home() / "logs"
    assert run_profile.log_folder({}, tmp_path, "v2") == tmp_path / "v2.logs"


def test_a_typed_run_is_drawn_and_its_totals_kept_and_a_run_with_no_log_is_neither(tmp_path):
    drawn = tmp_path / "r0.profile.svg"
    assert run_profile.save(tmp_path, set(), "typed", EVENTS, 100.0, drawn) is None and not drawn.exists()
    (tmp_path / "a.jsonl").write_text("\n".join(json.dumps(line) for line in LOG), encoding="utf-8")
    kept = run_profile.save(tmp_path, set(), "typed", EVENTS, 100.0, drawn)
    assert kept["first_step_s"] == 3.0 and ">sent<" in drawn.read_text(encoding="utf-8")


def test_a_spoken_demo_run_is_not_drawn_and_a_typed_one_is(tmp_path):
    (tmp_path / "a.jsonl").write_text("\n".join(json.dumps(line) for line in LOG), encoding="utf-8")
    drawn = tmp_path / "r0.profile.svg"
    assert run_profile.save_typed(True, tmp_path, set(), "local r0", EVENTS, 100.0, drawn) is None and not drawn.exists()
    assert run_profile.save_typed(False, tmp_path, set(), "local r0", EVENTS, 100.0, drawn)["actions"] == 1
    assert "local r0" in drawn.read_text(encoding="utf-8")


def test_a_picture_that_cannot_be_written_does_not_cost_the_run(tmp_path, capsys):
    (tmp_path / "a.jsonl").write_text("\n".join(json.dumps(line) for line in LOG), encoding="utf-8")
    kept = run_profile.save(tmp_path, set(), "typed", EVENTS, 100.0, tmp_path / "gone" / "r0.profile.svg")
    assert kept["actions"] == 1 and "r0.profile.svg was not written" in capsys.readouterr().err


def test_a_task_begun_long_before_the_end_of_the_sentence_sets_the_left_edge():
    drawn = run_profile.svg(run_profile.Profile("early", "none", -4.0, (run_profile.Span("Brain", -5.0, -4.9, "call 1"),)))
    assert '<rect x="90.0" y="108" width="86.0"' in drawn  # one second is the least that is drawn across the whole width
