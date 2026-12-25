"""The MCP proxy handles text and forwards images without loading the desktop driver."""

import subprocess
import sys
from pathlib import Path

import pytest


def test_the_proxy_can_scrub_text_without_the_desktop_stack():
    # A fresh interpreter without site-packages catches imports masked by other tests
    # or by the full desktop runtime. Only the MCP transport needs the MCP SDK.
    script = """
import os
import sys
sys.path.insert(0, sys.argv[1])
from openskydive_bridge.redact import Redactor
from openskydive_bridge.remote_control import for_caller

os.environ['HOME'] = os.environ['USERPROFILE'] = '/home/SampleUser'
scrub = for_caller(Redactor(()))
assert scrub('/home/SampleUser/project/report') == '~/project/report'
assert 'openskydive_bridge.watch_area' not in sys.modules
assert 'openskydive_bridge.watch_click' not in sys.modules
assert 'PIL' not in sys.modules
"""
    root = Path(__file__).resolve().parents[1]
    subprocess.run([sys.executable, "-I", "-S", "-B", "-c", script, str(root)], check=True, timeout=30)


def test_the_stdio_proxy_keeps_warnings_without_formatting_each_request():
    pytest.importorskip("mcp")
    from openskydive_bridge.mcp_server import EVERY_TOOL_SET, build_server
    from openskydive_bridge.remote_control import RemoteControl

    async def disconnected():
        raise AssertionError("Building a proxy must not open the desktop app")

    server = build_server(RemoteControl(disconnected, scrub=lambda text: text), EVERY_TOOL_SET)
    assert server.settings.log_level == "WARNING"
