"""Where one benchmark run's time went, as four lanes: what the person waits on, their words, the brain and the hands.

Zero is the end of the sentence, or the moment a typed task was sent. Drawn from the bridge's events and its run log.

    python run_profile.py DIR    # one page, profiles.html, of every profile in a results folder
"""

import json
import sys
from collections.abc import Mapping
from dataclasses import dataclass
from html import escape
from itertools import groupby
from pathlib import Path

LANES = ("Waiting on", "You", "Brain", "Hands")
COLOURS = {"You": "#c9c7c0", "hearing": "#d4537e", "between steps": "#1d9e75", "Brain": "#378add", "Hands": "#d85a30"}
DARKER = "#993c1d"  # every second action, so that neighbours can be told apart
MODEL_CALL = ("model_call_started", "model_call_ended")
SPENT_ON = ("hearing", "Brain", "Hands", "between steps")
LEFT, WIDTH, TOP, LANE = 90, 860, 48, 30
BOTTOM = TOP + LANE * len(LANES)


@dataclass(frozen=True)
class Span:
    """Seconds from the end of the sentence; ``kind`` names its colour."""

    kind: str
    start: float
    end: float
    label: str


@dataclass(frozen=True)
class Profile:
    title: str
    ending: str
    ended_s: float
    spans: tuple[Span, ...]

    def of(self, kind: str) -> list[Span]:
        return [span for span in self.spans if span.kind == kind]

    @property
    def first_step_s(self) -> float | None:
        return min((span.start for span in self.of("Hands")), default=None)


def starts(events: list[dict]) -> list[float]:
    """When each task began: the first ``thinking`` after the task before it ended."""
    found, between = [], True
    for event in events:
        kind = event["ev"].get("type")
        if kind == "thinking" and between:
            found.append(event["t"])
        between = kind in ("done", "failed", "stopped") or (between and kind != "thinking")
    return found


def _unanswered(log: list[dict], began: float, ended: float) -> list[Span]:
    """Model calls with no answer: each lasted until the next one was made, or the task ended."""
    found, made = [], None
    for line in [*(line for line in log if line["event"] in MODEL_CALL), None]:
        at = ended if line is None else began + line["t_ms"] / 1000
        if made is not None and (line is None or line["event"] == "model_call_started"):
            found.append(Span("Brain", round(made, 3), round(at, 3), "no answer"))
        made = at if line is not None and line["event"] == "model_call_started" else None
    return found


def spans(log: list[dict], began: float, ended: float) -> list[Span]:
    """A run log's model and tool calls: a finished call's line is written as it ends and says how long it took."""
    kinds = {"model_call_ended": "Brain", "tool_call": "Hands"}
    found = _unanswered(log, began, ended)
    for line in log:
        if line["event"] in kinds:
            end = began + line["t_ms"] / 1000
            label = f"call {line['n']}" if "n" in line else str(line.get("name", ""))
            found.append(Span(kinds[line["event"]], round(end - line["ms"] / 1000, 3), round(end, 3), label))
    return sorted(found, key=lambda span: span.start)


def _spent_on(working: list[Span], start: float, end: float) -> str:
    """Hands count before the brain where both work; with neither, the first words are still being heard, or it is over."""
    busy = {span.kind for span in working if span.start < end and span.end > start}
    if not busy:
        return "between steps" if any(span.start < end for span in working) else "hearing"
    return "Hands" if "Hands" in busy else "Brain"


def waiting(found: list[Span], ended_s: float) -> list[Span]:
    """What each moment from zero to the end was spent on."""
    working = [span for span in found if span.kind in ("Hands", "Brain")]
    inside = {min(max(at, 0.0), ended_s) for span in working for at in (span.start, span.end)}
    edges = sorted({0.0, ended_s} | inside)
    pieces = [(_spent_on(working, start, end), start, end) for start, end in zip(edges, edges[1:])]
    joined = [list(same) for _, same in groupby(pieces, key=lambda piece: piece[0])]
    return [Span(same[0][0], same[0][1], same[-1][2], same[0][0]) for same in joined]


def profile(title: str, events: list[dict], logs: list[list[dict]], zero: float, spoke_s: float) -> Profile:
    """``events``: the bridge's, each with its time; ``zero``: that clock's time at the end of the sentence."""
    found = [Span("You", -spoke_s, 0.0, "the sentence")] if spoke_s else []
    last = events[-1] if events else {"t": zero, "ev": {}}
    began = starts(events)
    for at, until, log in zip(began, [*began[1:], last["t"]], logs):
        found += spans(log, at - zero, until - zero)
    return Profile(title, str(last["ev"].get("type", "none")), round(last["t"] - zero, 3), tuple(found))


def totals(run: Profile) -> dict[str, float | int | None]:
    parts = waiting(list(run.spans), run.ended_s)
    spent = {kind: round(sum(p.end - p.start for p in parts if p.kind == kind), 2)
             for kind in SPENT_ON}
    return {"first_step_s": run.first_step_s, "ended_s": run.ended_s, "brain_calls": len(run.of("Brain")),
            "actions": len(run.of("Hands")), **{f"waiting_on_{k.lower().replace(' ', '_')}_s": v for k, v in spent.items()}}


@dataclass(frozen=True)
class Axis:
    low: float
    high: float

    def x(self, at: float) -> float:
        return LEFT + (at - self.low) * WIDTH / (self.high - self.low)

    def seconds(self) -> range:
        """The labelled whole seconds: at most 14 of them, one an hour in the longest runs."""
        step = next((step for step in (1, 2, 5, 10, 20, 60, 600) if self.high - self.low <= 14 * step), 3600)
        return range(int(self.low // step + 1) * step, int(self.high) + 1, step)


def _text(x: float, y: int, words: str, more: str) -> str:
    return f'<text x="{x:.1f}" y="{y}"{more}>{escape(words)}</text>'


def _bar(axis: Axis, y: int, span: Span, colour: str) -> str:
    left = axis.x(span.start)
    return (f'<rect x="{left:.1f}" y="{y}" width="{max(1.0, axis.x(span.end) - left):.1f}" height="{LANE - 8}" '
            f'fill="{colour}"><title>{escape(span.label)}: {span.start:.2f} to {span.end:.2f} s</title></rect>')


def _lane(axis: Axis, y: int, name: str, found: list[Span]) -> list[str]:
    second = DARKER if name == "Hands" else None
    return [_text(4, y + 16, name, ""),
            *(_bar(axis, y, span, second if second and n % 2 else COLOURS[span.kind]) for n, span in enumerate(found))]


def _moments(run: Profile) -> list[tuple[float, str]]:
    first = run.first_step_s
    return sorted([(0.0, "end of speech" if run.of("You") else "sent"), (run.ended_s, run.ending),
                   *([] if first is None else [(first, f"first step {first:.1f} s")])])


def _marks(axis: Axis, run: Profile) -> list[str]:
    """Every second label sits higher, so that two close moments can both be read."""
    return [f'<path d="M{axis.x(at):.1f} {TOP - 6}V{BOTTOM}" stroke="#444" stroke-dasharray="3 3"/>'
            + _text(axis.x(at) + 3, TOP - 8 - 12 * (n % 2), label, "") for n, (at, label) in enumerate(_moments(run))]


def _legend() -> list[str]:
    return [f'<rect x="{LEFT + n * 130}" y="{BOTTOM + 28}" width="10" height="10" fill="{COLOURS[kind]}"/>'
            + _text(LEFT + 15 + n * 130, BOTTOM + 37, kind.lower(), "") for n, kind in enumerate(SPENT_ON)]


def svg(run: Profile) -> str:
    low = min((span.start for span in run.spans), default=0.0)
    axis = Axis(low, max(low + 1.0, run.ended_s, *(span.end for span in run.spans)))
    found = {"Waiting on": waiting(list(run.spans), run.ended_s), **{lane: run.of(lane) for lane in LANES[1:]}}
    title = f"{run.title} · final: {run.ending} at {run.ended_s:.1f} s"
    return "\n".join([
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {LEFT + WIDTH + 60} {BOTTOM + 52}" '
        'font-family="sans-serif" font-size="12" fill="#444">',
        _text(4, 16, title, ' font-size="14" font-weight="600"'),
        *(part for row, lane in enumerate(LANES) for part in _lane(axis, TOP + row * LANE, lane, found[lane])),
        *(_text(axis.x(at), BOTTOM + 14, f"{at} s", ' text-anchor="middle"') for at in axis.seconds()),
        *_marks(axis, run), *_legend(), "</svg>"])


def _line(text: str) -> dict | None:
    """One line of a run log, or None when it is damaged."""
    try:
        line = json.loads(text)
        times = [line["t_ms"], line["ms"]] if line["event"] in ("model_call_ended", "tool_call") else [line["t_ms"]]
        return line if all(isinstance(ms, (int, float)) for ms in times) else None
    except (ValueError, KeyError, TypeError):
        return None


def _lines(path: Path) -> list[dict]:
    """The log's readable lines: a damaged one costs its bar, never the benchmark's record."""
    found = [_line(text) for text in path.read_text(encoding="utf-8", errors="replace").splitlines()]
    if damaged := found.count(None):
        print(f"{path.name}: {damaged} damaged lines are left out of the profile", file=sys.stderr)
    return [line for line in found if line is not None]


def read_logs(folder: Path, known: set[Path]) -> list[list[dict]]:
    """The agent's run logs that are new since ``known``, oldest first; cloud voice's own log is left out."""
    new = [_lines(path) for path in sorted(set(folder.glob("*.jsonl")) - known)]
    return [log for log in new if log and log[0]["event"] == "task_received"]


def log_folder(env: Mapping[str, str], out: Path, label: str) -> Path:
    """Where the bridge writes its run logs: the folder already set for it, or one of this benchmark's own."""
    chosen = env.get("VAYUN_RUN_LOGS")
    return Path(chosen).expanduser() if chosen else out / f"{label}.logs"


def save(logs: Path, known: set[Path], title: str, events: list[dict], sent: float, path: Path) -> dict | None:
    """Draws where a typed task's time went and returns its totals; None for v1, which writes no run log."""
    new = read_logs(logs, known)
    if not new:
        return None
    run = profile(title, events, new, sent, 0.0)
    try:
        path.write_text(svg(run), encoding="utf-8")
    except OSError as error:
        print(f"{path.name} was not written: {error}", file=sys.stderr)
    return totals(run)


def save_typed(spoken: bool, logs: Path, known: set[Path], title: str, events: list[dict], sent: float,
               path: Path) -> dict | None:
    """As ``save``; None for a spoken run, whose clock starts before the sentence is said."""
    return None if spoken else save(logs, known, title, events, sent, path)


def page(folder: Path) -> Path:
    out = folder / "profiles.html"
    drawn = [path.read_text(encoding="utf-8") for path in sorted(folder.glob("*.profile.svg"))]
    out.write_text('<!doctype html><meta charset="utf-8"><title>Run profiles</title>'
                   '<body style="max-width:1000px;margin:24px auto">' + "\n".join(drawn), encoding="utf-8")
    return out


if __name__ == "__main__":
    print(page(Path(sys.argv[1])))
