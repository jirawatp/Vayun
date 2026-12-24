import asyncio
from io import BytesIO

import pytest
from PIL import Image

from openskydive_bridge.locate import Locate, unusable
from openskydive_bridge.locate_model import Located
from openskydive_bridge.window_frames import Frame


def png(width=300, height=200) -> bytes:
    out = BytesIO()
    Image.new("RGB", (width, height), (200, 200, 200)).save(out, "PNG")
    return out.getvalue()


def frame(**facts) -> Frame:
    return Frame(png(), 300, 200, 0.0, **facts)


class Frames:
    def __init__(self, answer):
        self.answer = answer
        self.asked = []

    async def latest(self, app):
        self.asked.append(app)
        return self.answer


class Model:
    name = "stand-in"

    def __init__(self, point=Located(120.4, 80.6, 0.71)):
        self.point = point
        self.seen = []

    def locate(self, image, description):
        self.seen.append((image.size, description))
        return self.point


async def test_the_target_is_found_in_a_fresh_picture_and_given_in_its_pixels():
    frames, model = Frames(frame(on_screen=True)), Model()
    found = await Locate(frames, model)({"app": "Calculator", "target": "the 7 key"})
    assert frames.asked == ["Calculator"] and model.seen == [((300, 200), "the 7 key")]
    assert found.point == Located(120, 81, 0.71)
    assert "(120, 81)" in found.text and "300x200" in found.text and "0.71" in found.text
    assert found.record["result"] == "found" and found.record["target_len"] == len("the 7 key")
    assert "the 7 key" not in str(found.record)


async def test_the_model_runs_off_the_event_loop():
    ran = []

    async def run(function, *args):
        ran.append(function)
        return function(*args)

    model = Model()
    await Locate(Frames(frame()), model, run=run)({"app": "A", "target": "x"})
    assert ran == [model.locate]


async def test_no_picture_means_no_model_call_and_the_reason_is_told():
    model = Model()
    found = await Locate(Frames("Paused: you used the mouse or keyboard"), model)({"app": "A", "target": "x"})
    assert found.point is None and model.seen == []
    assert found.text == "Not found: Paused: you used the mouse or keyboard."


async def test_a_window_not_on_screen_or_with_stale_coordinates_is_not_pointed_at():
    for facts in ({"on_screen": False}, {"points_usable": False}):
        model = Model()
        found = await Locate(Frames(frame(**facts)), model)({"app": "A", "target": "x"})
        assert found.point is None and model.seen == [] and found.text.startswith("Not found: ")
    assert unusable(frame(on_screen=None)) is None


async def test_a_point_outside_the_picture_is_not_given():
    found = await Locate(Frames(frame()), Model(Located(300, 10, 0.9)))({"app": "A", "target": "x"})
    assert found.point is None and found.record["result"] == "outside"


async def test_an_unreadable_picture_is_not_given_to_the_model():
    model = Model()
    found = await Locate(Frames(Frame(b"junk", 300, 200, 0.0)), model)({"app": "A", "target": "x"})
    assert found.point is None and model.seen == []


async def test_missing_or_empty_arguments_run_nothing():
    frames = Frames(frame())
    for arguments in (None, {}, {"app": "A"}, {"app": " ", "target": "x"}, {"app": "A", "target": 3}):
        found = await Locate(frames, Model())(arguments)
        assert found.point is None and found.text.startswith("Not run:")
    assert frames.asked == []


async def test_a_stop_while_the_model_runs_ends_the_call():
    started = asyncio.Event()

    async def run(function, *args):
        started.set()
        await asyncio.sleep(10)

    task = asyncio.create_task(Locate(Frames(frame()), Model(), run=run)({"app": "A", "target": "x"}))
    await started.wait()
    task.cancel()
    done, _ = await asyncio.wait({task}, timeout=1)
    assert task in done and task.cancelled()


class Failing:
    name = "stand-in"

    def __init__(self, error):
        self.error = error
        self.calls = 0

    def locate(self, image, description):
        self.calls += 1
        raise self.error


async def test_a_model_that_cannot_run_is_told_as_not_available_and_its_reason_stays_in_the_local_log(caplog):
    # The reason can name this computer's folders (the weights', the cache's): the model may be a remote one, so
    # it gets a plain sentence and the bridge's own log gets the reason.
    from openskydive_bridge.locate_model import BackendError

    folder = "/Users/someone/.cache/vayun/gui-actor"
    model = Failing(BackendError(f"model.safetensors in {folder} is not the pinned revision 8f87b366: its content "
                                 "differs"))
    with caplog.at_level("WARNING", logger="openskydive_bridge.locate"):
        found = await Locate(Frames(frame(on_screen=True)), model)({"app": "A", "target": "x"})
    assert found.point is None and found.text == "Not available: the local model cannot run here; go on without it."
    assert folder not in found.text and "someone" not in found.text and "safetensors" not in found.text
    assert folder not in str(found.record) and found.record["result"] == "model unavailable"
    assert folder in caplog.text


async def test_a_model_short_of_memory_now_is_told_to_try_later_without_its_reason():
    from openskydive_bridge.locate_model import NotNow

    model = Failing(NotNow("out of memory while loading the model (/Users/someone/w/model.safetensors)"))
    found = await Locate(Frames(frame(on_screen=True)), model)({"app": "A", "target": "x"})
    assert found.point is None and "try again" in found.text and "/Users" not in found.text
    assert found.record["result"] == "model unavailable"


async def test_a_model_that_gave_nothing_usable_is_told_so_without_its_reason():
    from openskydive_bridge.locate_model import ModelError

    found = await Locate(Frames(frame(on_screen=True)), Failing(ModelError("the model's scores were not finite")))(
        {"app": "A", "target": "x"})
    assert found.text == "Not available: the local model gave no usable answer for this picture."


async def test_any_other_model_failure_is_told_too_and_never_raised_into_the_agent():
    found = await Locate(Frames(frame(on_screen=True)), Failing(RuntimeError("MPS backend out of sync")))(
        {"app": "A", "target": "x"})
    assert found.point is None and found.text == "Not available: the local model failed (RuntimeError)."
    assert found.record["result"] == "model failed"


async def test_an_answer_that_is_not_a_number_is_not_a_point():
    found = await Locate(Frames(frame(on_screen=True)), Model(Located(float("nan"), 3, 0.5)))(
        {"app": "A", "target": "x"})
    assert found.point is None and "not a number" in found.text


async def test_a_failed_load_is_said_at_once_on_later_calls_and_the_load_time_is_noted():
    from openskydive_bridge.locate_model import OnFirstUse

    loads = []

    def broken():
        loads.append(1)
        raise FileNotFoundError(2, "No such file", "/Users/someone/.cache/vayun/staged/model.safetensors")

    locate = Locate(Frames(frame(on_screen=True)), OnFirstUse("stand-in", broken))
    first = await locate({"app": "A", "target": "x"})
    second = await locate({"app": "A", "target": "x"})
    assert loads == [1] and first.text == "Not available: the local model cannot run here; go on without it."
    assert "/Users" not in first.text and second.text == first.text

    loaded = await Locate(Frames(frame(on_screen=True)), OnFirstUse("stand-in", Model))({"app": "A", "target": "x"})
    assert loaded.point is not None and isinstance(loaded.record["load_ms"], float)


async def test_a_low_score_is_not_found_and_its_guess_is_not_given_as_a_point():
    found = await Locate(Frames(frame(on_screen=True)), Model(Located(120.4, 80.6, 0.08)))(
        {"app": "A", "target": "the star"})
    assert found.point is None and found.record["result"] == "low score"
    assert found.text.startswith("Not found with enough confidence: nothing in the app's latest picture")
    assert "'the star'" in found.text and "0.08" in found.text and "may not be in the window" in found.text
    assert "120" not in found.text and "81" not in found.text, "no coordinates the model could click"


async def test_the_threshold_comes_from_the_setting():
    from openskydive_bridge.locate import MIN_SCORE, min_score

    assert min_score({}) == MIN_SCORE and min_score({"VAYUN_LOCATE_MIN_SCORE": "0.4"}) == 0.4
    assert min_score({"VAYUN_LOCATE_MIN_SCORE": "x"}) == MIN_SCORE
    found = await Locate(Frames(frame()), Model(Located(10, 10, 0.3)), min_score=0.4)({"app": "A", "target": "x"})
    assert found.point is None


async def test_a_region_narrows_the_picture_and_the_point_is_given_in_the_whole_picture():
    model = Model(Located(10, 20, 0.9))
    found = await Locate(Frames(frame()), model)({"app": "A", "target": "x", "region": [100, 50, 220, 170]})
    assert model.seen == [((120, 120), "x")] and found.point == Located(110, 70, 0.9)
    assert found.record["region"] == [120, 120]


async def test_a_region_that_is_too_small_or_not_numbers_runs_nothing():
    for region in ([0, 0, 10, 10], [0, 0, 100, 100], [290, 190, 400, 300], "all", [1, 2, 3], [0, 0, True, 50]):
        model = Model()
        found = await Locate(Frames(frame()), model)({"app": "A", "target": "x", "region": region})
        assert found.point is None and found.text.startswith("Not run:") and model.seen == []


async def test_a_point_found_is_kept_in_the_driver_for_its_picture_and_the_name_is_given():
    from openskydive_bridge.locate import point_binder

    calls, asked = [], []

    async def call(name, arguments):
        calls.append(arguments["code"])
        from types import SimpleNamespace

        return SimpleNamespace(isError=False, content=[])

    async def authorize(title, code):
        asked.append(code)
        return None

    locate = Locate(Frames(frame()), Model(), bind=point_binder(call, authorize))
    found = await locate({"app": "Calculator", "target": "the 7 key"})
    assert calls == asked == ['osd_locate_1 = computer.app("Calculator").point((120, 81))']
    assert 'computer.app("Calculator").click(at=osd_locate_1)' in found.text and found.record["bound"]
    again = await locate({"app": "Calculator", "target": "the 8 key"})
    assert "osd_locate_2" in again.text


async def test_when_the_point_cannot_be_kept_the_bare_point_is_still_given():
    from openskydive_bridge.locate import point_binder

    async def call(name, arguments):
        raise ConnectionError("gone")

    async def refuse(title, code):
        return "Not run: paused"

    for binder in (point_binder(call, lambda title, code: asyncio.sleep(0)), point_binder(call, refuse)):
        found = await Locate(Frames(frame()), Model(), bind=binder)({"app": "A", "target": "x"})
        assert found.point == Located(120, 81, 0.71) and "click(at=(120, 81))" in found.text
        assert found.record["bound"] is False


async def test_a_guess_is_not_kept():
    bound = []

    async def bind(app, x, y):
        bound.append((x, y))
        return "osd_locate_1"

    found = await Locate(Frames(frame()), Model(Located(10, 10, 0.05)), bind=bind)({"app": "A", "target": "x"})
    assert found.point is None and bound == []


async def test_a_found_point_is_not_said_to_prove_the_target_is_there():
    """On a real machine (line 4, 8a849cb, Windows CPU) absent targets scored 0.66-0.92: the model
    points at the most similar element (no Delete button: it pointed at Cancel)."""
    from openskydive_bridge.locate import PROMPT_SECTION, TOOL_DESCRIPTION

    found = await Locate(Frames(frame()), Model())({"app": "A", "target": "the Delete button"})
    assert found.point is not None
    assert "most like" in found.text and "even when the target is not there" in found.text
    assert "may not be there" not in TOOL_DESCRIPTION and "even when it is not there" in TOOL_DESCRIPTION
    assert "even when it is not there" in PROMPT_SECTION


async def test_the_answer_is_a_candidate_with_what_the_check_found_under_it():
    from openskydive_bridge.point_check import Checked

    checked = []

    async def check(app, frame, x, y):
        checked.append((app, x, y))
        return Checked('Under the point the picture shows the text "Cancel".', "text", "Cancel")

    found = await Locate(Frames(frame()), Model(), check=check)({"app": "A", "target": "the Delete button"})
    assert checked == [("A", 120, 81)]
    assert found.text.startswith("Candidate for 'the Delete button': (120, 81)")
    assert 'the text "Cancel"' in found.text and found.record["checked"] == "text"
    assert "points at" not in found.text  # never said as if it were the target

    guess = await Locate(Frames(frame()), Model(Located(10, 10, 0.05)), check=check)({"app": "A", "target": "x"})
    assert guess.point is None and len(checked) == 1  # a guess is not checked


async def test_a_low_score_is_a_candidate_above_the_floor_with_a_region_suggested_only_without_one():
    from openskydive_bridge.locate import LOW_SCORE, MIN_SCORE

    assert MIN_SCORE == 0.1 and LOW_SCORE == 0.5
    found = await Locate(Frames(frame(on_screen=True)), Model(Located(120, 80, 0.3)))({"app": "A", "target": "the star"})
    assert found.point is not None and found.record["result"] == "found"
    assert found.text.startswith("Candidate for 'the star': (120, 80)")
    assert "the model gives one even when the target is not there" in found.text  # the same words as before
    assert "look again with `region` around this candidate (at least 112 px each way)" in found.text
    regional = await Locate(Frames(frame(on_screen=True)), Model(Located(60, 60, 0.3)))(
        {"app": "A", "target": "the star", "region": [0, 0, 150, 150]})
    assert regional.point is not None and "look again with `region`" not in regional.text
    high = await Locate(Frames(frame(on_screen=True)), Model(Located(120, 80, 0.7)))({"app": "A", "target": "the star"})
    assert "look again with `region`" not in high.text


# Review 4, N3: no call of locate waits for ever on the model or the driver.

async def test_a_model_that_does_not_answer_in_time_is_not_available_and_later_calls_wait_for_it(monkeypatch):
    from openskydive_bridge import locate as module

    release = asyncio.Event()

    async def run(function, *args):
        await release.wait()
        return function(*args)

    locate = Locate(Frames(frame()), Model(), run=run)
    # Only the deliberately blocked call needs an artificial deadline. A Windows
    # event loop tick can exceed 10 ms even when the subsequent model is ready.
    with monkeypatch.context() as waiting:
        waiting.setattr(module, "MODEL_TIMEOUT", 0.01)
        first = await locate({"app": "A", "target": "x"})
    assert first.point is None and "did not answer within 0.01 s" in first.text
    assert first.record["result"] == "model timed out"
    second = await locate({"app": "A", "target": "x"})
    assert second.point is None and "still working on an earlier picture" in second.text
    release.set()
    await asyncio.sleep(0)
    await asyncio.sleep(0)
    third = await locate({"app": "A", "target": "x"})
    assert third.point is not None and third.record["result"] == "found"


async def test_a_call_stopped_while_the_model_runs_keeps_later_calls_from_running_beside_it():
    """A stop cancels the call, not the model's thread: the next call answers "still working", never a second
    inference at the same time."""
    release, running, most = asyncio.Event(), [0], [0]

    async def run(function, *args):
        running[0] += 1
        most[0] = max(most[0], running[0])
        try:
            await release.wait()
            return function(*args)
        finally:
            running[0] -= 1

    locate = Locate(Frames(frame()), Model(), run=run)
    stopped = asyncio.ensure_future(locate({"app": "A", "target": "x"}))
    while running[0] == 0:
        await asyncio.sleep(0)
    stopped.cancel()
    with pytest.raises(asyncio.CancelledError):
        await stopped
    second = await asyncio.wait_for(locate({"app": "A", "target": "x"}), 1)  # a second inference would wait here
    assert second.point is None and "still working on an earlier picture" in second.text
    assert most[0] == 1
    release.set()
    for _ in range(3):
        await asyncio.sleep(0)
    third = await locate({"app": "A", "target": "x"})
    assert third.point is not None and most[0] == 1


async def test_keeping_the_point_that_does_not_answer_in_time_gives_the_bare_point(monkeypatch):
    from openskydive_bridge import locate as module
    from openskydive_bridge.locate import point_binder

    monkeypatch.setattr(module, "BIND_TIMEOUT", 0.01)

    async def allow(title, code):
        return None

    async def hangs(name, arguments):
        await asyncio.Event().wait()

    found = await Locate(Frames(frame()), Model(), bind=point_binder(hangs, allow))({"app": "A", "target": "x"})
    assert found.point is not None and found.record["bound"] is False and "click(at=(120, 81))" in found.text


async def test_a_check_that_does_not_answer_in_time_gives_the_bare_point_not_a_name_the_reset_dropped():
    """A check cut off by its limit cancels the driver call, which resets the driver and drops osd_locate_N:
    the answer then offers the numbers only."""
    from openskydive_bridge.locate import point_binder
    from openskydive_bridge.point_check import text_checker

    async def allow(title, code):
        return None

    async def keeps(name, arguments):
        from types import SimpleNamespace
        return SimpleNamespace(isError=False, content=[])

    async def hangs(name, arguments):
        await asyncio.Event().wait()

    found = await Locate(Frames(frame()), Model(), bind=point_binder(keeps, allow),
                         check=text_checker(hangs, allow, timeout=0.01))({"app": "A", "target": "x"})
    assert found.point is not None and found.record["bound"] is False
    assert "osd_locate" not in found.text and "click(at=(120, 81))" in found.text
    assert "Not checked: the window could not be read again." in found.text


def test_with_timing_the_record_gets_each_stage_and_the_wait_for_the_models_thread():
    import time

    from openskydive_bridge.locate import locate_with

    class Timed:
        def __init__(self, parts):
            self.parts = parts

        def locate(self, image, description):
            parts = None if self.parts is None else {"entered": time.monotonic(), **self.parts}
            return Located(3, 4, 0.9, parts=parts)

    async def later(function, *args):
        await asyncio.sleep(0.02)  # the thread pool taking its time
        return function(*args)

    record: dict = {}
    point = asyncio.run(locate_with(Timed({"prep": 5.0, "vision": 90.0, "language": 180.0, "head": 20.0}), None,
                                    "x", later, record))
    assert (point.x, point.y) == (3, 4)
    parts = record["model_parts"]
    assert parts["queue"] >= 15 and {k: v for k, v in parts.items() if k != "queue"} == {
        "prep": 5.0, "vision": 90.0, "language": 180.0, "head": 20.0}
    untimed: dict = {}
    asyncio.run(locate_with(Timed(None), None, "x", later, untimed))
    assert "model_parts" not in untimed


def test_the_prompt_says_to_locate_rather_than_estimate_a_point():
    from openskydive_bridge.locate import PROMPT_SECTION

    text = " ".join(PROMPT_SECTION.split())
    assert "call locate rather than estimating the point from a screenshot yourself" in text
    assert "a tool of its own (call it directly, never inside computer_use code)" in text


def test_every_own_tool_s_section_says_it_is_not_in_computer_use_code():
    from openskydive_bridge import watch_click
    from openskydive_bridge.plan_steps import PROMPT_SECTION as PLAN

    words = "call it directly, never inside computer_use code"
    for section in (PLAN, watch_click.PROMPT_SECTION, watch_click.CONTROL_SECTION):
        assert words in " ".join(section.split())


# Two passes in a picture the model would see scaled down: a coarse pass on the whole picture, then a fine
# pass on a 448 x 448 crop of the original pixels around the coarse point.

RULER = (0, 0, 0)


class TokenGrid:
    """A stand-in with the model's resolution, in Pillow only (the bridge's CI has no numpy): it finds the red
    pixels in the picture as the model sees it (longest side at most 448, uniform resize) and answers the centre
    of the 28 px image token holding their centre, mapped back to the picture. In a large picture one token
    covers many pixels, so it misses small targets; in a crop seen at its own pixels it does not."""

    name = "stand-in"

    def __init__(self, confidence=0.8):
        self.confidence = confidence
        self.seen = []
        self.crops = []

    def locate(self, image, description):
        self.seen.append(image.size)
        self.crops.append(image)
        scale = min(1.0, 448 / max(image.size))
        shown = image.convert("RGB")
        if scale < 1:
            shown = shown.resize((max(1, round(image.width * scale)), max(1, round(image.height * scale))),
                                 Image.BILINEAR)
        data = shown.tobytes()  # RGB, row by row
        red = [(i % shown.width, i // shown.width) for i in range(shown.width * shown.height)
               if data[3 * i] - data[3 * i + 1] > 40]
        if not red:
            return Located(0.0, 0.0, 0.0)
        cx, cy = sum(x for x, _ in red) // len(red), sum(y for _, y in red) // len(red)
        u, v = (cx // 28 + 0.5) * 28, (cy // 28 + 0.5) * 28
        return Located(min(u / scale, image.width - 1), min(v / scale, image.height - 1), self.confidence)


def picture(width, height, square, margins=(0, 0)) -> Frame:
    """A white picture with a red square (x, y, side) and black rulers (the driver's, right and bottom)."""
    image = Image.new("RGB", (width, height), RULER)
    image.paste((255, 255, 255), (0, 0, width - margins[0], height - margins[1]))
    x, y, side = square
    image.paste((220, 30, 30), (x, y, x + side, y + side))
    out = BytesIO()
    image.save(out, "PNG")
    return Frame(out.getvalue(), width, height, 0.0, margins=margins)


def inside(point, square) -> bool:
    x, y, side = square
    return x <= point.x < x + side and y <= point.y < y + side


async def test_a_small_target_in_a_large_window_is_found_by_a_second_pass_at_the_pictures_own_pixels():
    square = (1000, 700, 30)  # one pass at 448: the token's centre is (960, 704), 40 px left of the square
    model = TokenGrid()
    found = await Locate(Frames(picture(2048, 1280, square)), model)({"app": "A", "target": "red"})
    assert found.point is not None and inside(found.point, square), found.point
    assert model.seen == [(2048, 1280), (448, 448)]
    assert found.record["passes"] == 2 and found.record["result"] == "found"
    assert "model_ms" in found.record and "fine_ms" in found.record
    shift = found.record["fine_shift"]
    assert len(shift) == 2 and all(isinstance(v, int) for v in shift) and shift != [0, 0]


async def test_the_fine_crop_stays_inside_the_window_near_its_edges_and_never_on_the_rulers():
    margins = (64, 38)  # the driver's rulers, right and bottom
    width, height = 2048 + margins[0], 1280 + margins[1]
    for square in ((2, 3, 30), (2010, 1240, 30), (2010, 2, 30), (3, 1240, 30)):
        model = TokenGrid()
        found = await Locate(Frames(picture(width, height, square, margins=margins)), model)(
            {"app": "A", "target": "red"})
        assert model.seen[1] == (448, 448), square
        assert found.point is not None and inside(found.point, square), (square, found.point)
        fine = model.crops[1].convert("RGB")
        assert RULER not in {color for _, color in fine.getcolors(1 << 20)}, square  # no ruler pixel in the crop


async def test_the_fine_box_ends_inside_the_windows_part_of_the_picture():
    from openskydive_bridge.locate import fine_box

    frame = picture(2048 + 64, 1280 + 38, (0, 0, 1), margins=(64, 38))
    for x, y in ((0, 0), (2100, 1300), (2047, 0), (5000, -40), (1000, 640)):
        x0, y0, x1, y1 = fine_box(x, y, *frame.content)
        assert 0 <= x0 and 0 <= y0 and (x1, y1) <= frame.content and x1 <= frame.content[0]
        assert y1 <= frame.content[1] and (x1 - x0, y1 - y0) == (448, 448)


async def test_a_window_narrower_than_the_crop_one_way_is_cropped_to_its_own_size_that_way():
    square = (1700, 200, 30)
    model = TokenGrid()
    found = await Locate(Frames(picture(2048, 400, square)), model)({"app": "A", "target": "x"})
    assert model.seen == [(2048, 400), (448, 400)]
    assert found.point is not None and inside(found.point, square)


async def test_on_a_retina_screen_the_crop_and_the_point_are_in_the_delivered_pictures_pixels():
    # The driver sends a 1440 x 900 pt window on a 2x screen as 1944 x 1215 px (at most 2048 on the longer
    # side), and its `at` takes those pixels: the crop is 448 of them, and the point is given in them.
    square = (1300, 880, 24)
    model = TokenGrid()
    found = await Locate(Frames(picture(1944, 1215, square)), model)({"app": "A", "target": "x"})
    assert found.point is not None and inside(found.point, square), found.point
    assert model.seen == [(1944, 1215), (448, 448)]
    assert f"({found.point.x}, {found.point.y})" in found.text and "1944x1215" in found.text


async def test_a_picture_the_model_sees_at_its_own_pixels_takes_one_pass():
    cases = (((448, 300), (0, 0), None),
             ((2048, 1280), (0, 0), [900, 600, 1300, 900]))
    for size, margins, region in cases:
        model = TokenGrid()
        square = (100, 100, 30) if region is None else (1000, 700, 30)
        found = await Locate(Frames(picture(*size, square, margins=margins)), model)(
            {"app": "A", "target": "x", **({"region": region} if region else {})})
        assert len(model.seen) == 1 and "passes" not in found.record, size
        assert "fine_shift" not in found.record and "fine_ms" not in found.record


async def test_a_window_the_model_saw_scaled_only_because_of_its_rulers_is_looked_at_again_without_them():
    # 448 x 300 px of window plus the rulers is 512 x 338: the first pass sees it scaled by 448/512, and its
    # token's centre (112, 112) misses the square. The second pass sees the window's part at its own pixels.
    square = (93, 93, 10)
    model = TokenGrid()
    found = await Locate(Frames(picture(448 + 64, 300 + 38, square, margins=(64, 38))), model)(
        {"app": "A", "target": "red"})
    assert model.seen == [(512, 338), (448, 300)]
    assert RULER not in {color for _, color in model.crops[1].convert("RGB").getcolors(1 << 20)}
    assert found.point is not None and inside(found.point, square), found.point
    assert found.record["passes"] == 2


async def test_a_large_region_takes_two_passes_and_its_crop_stays_in_the_region():
    square = (1000, 700, 30)
    model = TokenGrid()
    found = await Locate(Frames(picture(2048, 1280, square)), model)(
        {"app": "A", "target": "x", "region": [600, 400, 1600, 1100]})
    assert model.seen == [(1000, 700), (448, 448)]
    assert found.point is not None and inside(found.point, square), found.point


async def test_the_fine_pass_score_is_the_answers_and_a_failed_fine_pass_gives_no_point():
    class Second(TokenGrid):
        fail = False

        def locate(self, image, description):
            point = super().locate(image, description)
            if len(self.seen) == 2:
                if self.fail:
                    raise RuntimeError("boom")
                return Located(point.x, point.y, 0.42)
            return point

    found = await Locate(Frames(picture(2048, 1280, (1000, 700, 30))), Second())({"app": "A", "target": "x"})
    assert found.point.confidence == 0.42 and found.record["confidence"] == 0.42
    model = Second()
    model.fail = True
    found = await Locate(Frames(picture(2048, 1280, (1000, 700, 30))), model)({"app": "A", "target": "x"})
    assert found.point is None and found.text.startswith("Not available")
    assert found.record["result"] == "model failed" and found.record["fine_error"] == "RuntimeError"
    assert "error" not in found.record and "model_ms" in found.record and "fine_ms" in found.record


async def test_a_coarse_pass_below_the_floor_takes_no_second_pass():
    model = TokenGrid(confidence=0.05)
    found = await Locate(Frames(picture(2048, 1280, (1000, 700, 30))), model)({"app": "A", "target": "x"})
    assert len(model.seen) == 1 and found.point is None and found.record["result"] == "low score"


def test_the_fine_crop_is_the_models_input_side():
    from openskydive_bridge import locate

    gui_actor = pytest.importorskip("openskydive_bridge.gui_actor")
    assert locate.FINE_SIDE == gui_actor.SIDE == 448
