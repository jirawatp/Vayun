"""Windows directed input is opt-in and applies to both ways of driving the desktop."""

from types import SimpleNamespace

import pytest

from openskydive_bridge import driver_options, local_status, preamble
from openskydive_bridge.gate import Decision, Gate, OutOfScope
from openskydive_bridge.scope import EveryApp, OneApp

SWITCH = "VAYUN_BACKGROUND_INPUT"


@pytest.fixture
def background(monkeypatch):
    # Do not change Python's own platform or create a driver process.
    monkeypatch.setattr(driver_options, "sys", SimpleNamespace(platform="win32"), raising=False)
    monkeypatch.setenv(SWITCH, "1")


@pytest.mark.parametrize("system, value, directed", [
    ("win32", "1", True), ("win32", "0", False), ("win32", None, False),
    ("darwin", "1", False), ("linux", "1", False),
])
def test_every_driver_launch_gets_the_same_input_policy(monkeypatch, system, value, directed):
    connection = pytest.importorskip("computer_use_agent.connection")
    pytest.importorskip("openjiuwen")
    from openskydive_bridge.jiuwen_agent import JiuwenAgent
    from openskydive_bridge.real_agent import RealAgent
    from openskydive_bridge.real_desktop import ComputerUseDesktop

    monkeypatch.setattr(driver_options, "sys", SimpleNamespace(platform=system), raising=False)
    monkeypatch.setattr(connection, "McpConnection", lambda config: config)
    env = {} if value is None else {SWITCH: value}
    if value is None:
        monkeypatch.delenv(SWITCH, raising=False)
    else:
        monkeypatch.setenv(SWITCH, value)
    for config in (RealAgent(env)._config().mcp_config(), JiuwenAgent(env)._config().mcp_config(),
                   ComputerUseDesktop()._connected()):
        assert ("--no-allow-global-input" in config.args) == directed
        assert ("--allow-global-input" in config.args) != directed


def test_background_preserves_app_input_and_approvals_and_refuses_global_input(background):
    gate = Gate("act", EveryApp())
    assert gate.check("Inspect", "a = computer.app('Editor'); a.read()") is Decision.ALLOW
    assert gate.check("Click", "a.element(4).click()") is Decision.ALLOW
    assert gate.check("Send", "a.element(5).click()") is Decision.CONFIRM
    for code in ("computer.click(target=p)", "c = computer; c.type_text('x')", "computer.press_key('a')"):
        for confirm in (False, True):
            result = Gate("act", EveryApp(), confirm=confirm).check("Try", code)
            assert isinstance(result, OutOfScope) and "background input" in result.note


def test_background_tells_the_model_to_stay_in_the_app_and_omits_global_repeated_clicks(background):
    text = preamble.mode_preamble("act")
    assert "App and Element" in text and "computer.click" not in text
    assert "allow_foreground" in text
    assert "background input" in local_status.watch_unavailable({SWITCH: "1"}, "win32", True, None)


def test_background_keeps_private_mode_and_dry_run_limits(background):
    click = 'computer.app("Mail").element(5).click()'
    assert Gate("act", OneApp("Mail")).check("Click", click) is Decision.ALLOW
    assert isinstance(Gate("act", OneApp("Editor")).check("Click", click), OutOfScope)
    assert Gate("act", EveryApp(), confirm_all=True).check("Click", click) is Decision.CONFIRM
    for mode in ("dry", "guide"):
        assert Gate(mode, EveryApp()).check("Click", click) is Decision.REFUSE


def test_other_systems_keep_the_existing_takeover_prompt_even_with_the_variable(monkeypatch):
    monkeypatch.setattr(driver_options, "sys", SimpleNamespace(platform="darwin"))
    monkeypatch.setenv(SWITCH, "1")
    assert Gate("act", EveryApp()).check("Click", "computer.click(target=p)") is Decision.CONFIRM
    assert "computer.click" in preamble.mode_preamble("act")
