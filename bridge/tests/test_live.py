"""Live runs: the real bridge, the real computer-use agent, the real model and the real screen.

Skipped unless VAYUN_LIVE=1, because they cost a little and read what is on screen.
They use dry run, so nothing is clicked or typed: the dry-run test checks that every call
which really ran only looked. Run them with scripts/test-live.sh.
"""

import asyncio
import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

from openskydive_bridge.gate import is_input
from openskydive_bridge.protocol import parse_command
from openskydive_bridge.real_agent import RealAgent
from openskydive_bridge.scope import EveryApp
from openskydive_bridge.session import Session

LIVE = os.environ.get("VAYUN_LIVE") == "1"
ENDINGS = ("done", "failed", "stopped")
# The first call builds the agent and starts the native helper; a few model calls follow.
RUN_TIMEOUT = 240

pytestmark = [pytest.mark.live, pytest.mark.skipif(not LIVE, reason="live run: set VAYUN_LIVE=1")]


def run_bridge(text: str, mode: str, env: dict[str, str], log: Path, timeout: float = RUN_TIMEOUT) -> list[dict]:
    """Starts the real bridge, gives it one task and returns its events up to the end of the task."""
    with log.open("w") as errors:
        bridge = subprocess.Popen(
            [sys.executable, "-m", "openskydive_bridge"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors, text=True, env=env,
        )
        lines: queue.Queue[str] = queue.Queue()
        threading.Thread(target=lambda: [lines.put(line) for line in bridge.stdout], daemon=True).start()
        start = {"dir": "command", "type": "start", "task": "live", "text": text, "mode": mode}
        bridge.stdin.write(json.dumps(start) + "\n")
        bridge.stdin.flush()
        events, deadline = [], time.monotonic() + timeout
        try:
            while not events or events[-1]["type"] not in ENDINGS:
                left = deadline - time.monotonic()
                if left <= 0:
                    pytest.fail(f"no ending after {timeout}s; events: {events}; log: {log}")
                try:
                    events.append(json.loads(lines.get(timeout=left)))
                except queue.Empty:
                    continue
        finally:
            bridge.kill()
            bridge.wait()
    return events


def bridge_env(**overrides: str) -> dict[str, str]:
    env = {**os.environ, "PYTHONUNBUFFERED": "1", "VAYUN_PROVIDER": "openrouter"}
    env.pop("VAYUN_MODEL", None)
    env.update(overrides)
    return env


@pytest.mark.skipif(not os.environ.get("OPENROUTER_API_KEY"), reason="needs OPENROUTER_API_KEY")
async def test_a_live_dry_run_plans_on_the_real_screen_and_runs_only_looks():
    # In process, so every call that really runs on the desktop can be seen: the toolkit reports
    # tool_call only for calls it carries out, and a dry run may carry out only calls that look.
    agent = RealAgent(bridge_env())
    ran, events = [], []
    real_run = agent.run

    async def watched(query, conversation_id, on_event, authorize):
        def heard(kind, data):
            if kind == "tool_call":
                ran.append(str((data.get("arguments") or {}).get("code", "")))
            on_event(kind, data)

        return await real_run(query, conversation_id, heard, authorize)

    agent.run = watched
    session = Session(agent, events.append, scope=EveryApp())
    start = {"dir": "command", "type": "start", "task": "live", "mode": "dry",
             "text": "Look at the screen and tell me which app is in front. Do not click or type anything."}
    try:
        await session.handle(parse_command(json.dumps(start)))
        async with asyncio.timeout(RUN_TIMEOUT):
            while not events or events[-1].type not in ENDINGS:
                await asyncio.sleep(0.1)
    finally:
        await session.close()
        await agent.close()
    ending = events[-1]
    assert ending.type == "done", ending
    assert ending.fields["summary"].strip()
    assert ran, "the agent never looked at the screen"
    assert not [code for code in ran if is_input(code)], f"input ran in a dry run: {ran}"


def test_a_refused_key_is_reported_in_plain_words(tmp_path):
    events = run_bridge(
        "Say hello.", "dry", bridge_env(OPENROUTER_API_KEY="sk-or-v1-not-a-real-key"), tmp_path / "bridge.log",
        timeout=120,
    )
    assert events[-1]["type"] == "failed"
    assert "key was refused" in events[-1]["reason"], events[-1]
