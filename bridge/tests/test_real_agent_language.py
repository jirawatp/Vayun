"""The instructions the real agent sends its model, read off the wire from a stand-in model server."""

import re

import pytest

from openskydive_bridge.real_agent import RealAgent

CHINESE = re.compile(r"[一-鿿]")


async def _allow(title: str, code: str) -> bool:
    return True


async def test_the_model_is_instructed_without_chinese(model_server):
    pytest.importorskip("computer_use_agent")
    api_base, requests = model_server
    agent = RealAgent({"VAYUN_PROVIDER": "custom", "VAYUN_API_BASE": api_base, "VAYUN_MODEL": "m"})
    try:
        await agent.run("Where is the Chrome icon?", "c", lambda kind, data: None, _allow)
    finally:
        await agent.close()

    system = "\n".join(m["content"] for m in requests[0]["messages"] if m["role"] == "system")
    assert system
    assert CHINESE.findall(system) == []
