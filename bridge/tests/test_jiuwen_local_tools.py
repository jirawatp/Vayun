import pytest

pytest.importorskip("openjiuwen", reason="the openJiuwen wrapper needs openJiuwen; CI installs only .[dev,live]")

from openskydive_bridge.jiuwen_local_tools import LocateTool  # noqa: E402
from openskydive_bridge.locate import Locate  # noqa: E402
from tests.test_locate import Frames, Model, frame  # noqa: E402


async def test_a_found_target_is_a_success_with_the_text_for_the_model():
    records = []
    tool = LocateTool(Locate(Frames(frame()), Model()), records.append)
    output = await tool.invoke({"app": "A", "target": "the 7 key"})
    assert output.success and "(120, 81)" in tool.render_for_llm(output)
    assert tool.card.name == "locate" and records[0].record["result"] == "found"


async def test_nothing_found_is_a_failure_that_says_why():
    tool = LocateTool(Locate(Frames("Paused"), Model()))
    output = await tool.invoke({"app": "A", "target": "x"})
    assert not output.success and output.error == "Not found: Paused."
