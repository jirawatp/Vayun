"""The bridge refuses drivers without worker cleanup and session journal suppression."""

from pathlib import Path

import pytest

from openskydive_bridge import driver_patches
from openskydive_bridge.openjiuwen_shapes import AgentFailed

pytestmark = pytest.mark.driver_patches

CLEANUP = "0003-end-what-a-call-leaves-running.patch"
PRIVACY = "0009-disable-session-journal.patch"
PATCHED = {
    "__init__.py": "",
    "leftover.py": "import os\n\nREVISION = 7\n",
    "diagnostics.py": "OPENSKYDIVE_NO_JOURNAL_REVISION = 1\n",
}


def _package(monkeypatch, tmp_path, files):
    package = tmp_path / "computer_use_mcp"
    package.mkdir()
    for name, text in files.items():
        (package / name).write_text(text)

    class Spec:
        submodule_search_locations = [str(package)]

    monkeypatch.setattr(driver_patches, "_find", lambda name: Spec() if name == "computer_use_mcp" else None)


def test_a_driver_with_the_patches_is_used(monkeypatch, tmp_path):
    _package(monkeypatch, tmp_path, PATCHED)
    assert driver_patches.missing() == []
    driver_patches.require()


def test_a_driver_without_the_patches_is_refused_with_what_to_do(monkeypatch, tmp_path):
    _package(monkeypatch, tmp_path, {"__init__.py": "", "session.py": ""})
    assert driver_patches.missing() == [CLEANUP, PRIVACY]
    with pytest.raises(AgentFailed) as failed:
        driver_patches.require()
    assert CLEANUP in str(failed.value)
    assert PRIVACY in str(failed.value)
    assert "scripts/setup-agent.sh" in str(failed.value)
    assert "setup-agent.ps1" in str(failed.value)


@pytest.mark.parametrize("text", ["", "REVISION = 5\n", "REVISION = 6\n", "# REVISION = 7\n"])
def test_repro_an_older_version_of_the_patch_is_refused(monkeypatch, tmp_path, text):
    """Review 12-18: the check looked for the patch's file only, so a driver with an older 0003 passed."""
    _package(monkeypatch, tmp_path, {**PATCHED, "leftover.py": text})
    assert driver_patches.missing() == [CLEANUP]


@pytest.mark.parametrize("text", ["", "REVISION = 7\n", "OPENSKYDIVE_NO_JOURNAL_REVISION = 0\n",
                                  "# OPENSKYDIVE_NO_JOURNAL_REVISION = 1\n"])
def test_a_driver_that_may_still_write_journals_is_refused(monkeypatch, tmp_path, text):
    _package(monkeypatch, tmp_path, {**PATCHED, "diagnostics.py": text})
    assert driver_patches.missing() == [PRIVACY]
    with pytest.raises(AgentFailed, match=PRIVACY):
        driver_patches.require()


def test_no_driver_found_counts_as_unpatched(monkeypatch):
    monkeypatch.setattr(driver_patches, "_find", lambda name: None)
    assert driver_patches.missing() == list(driver_patches.REQUIRED)


def test_the_markers_match_the_patch_files():
    patches = Path(__file__).parents[2] / "scripts" / "computer-use-patches"
    assert driver_patches.REQUIRED == {
        CLEANUP: ("leftover.py", "REVISION", 7),
        PRIVACY: ("diagnostics.py", "OPENSKYDIVE_NO_JOURNAL_REVISION", 1),
    }
    for patch, (filename, marker, revision) in driver_patches.REQUIRED.items():
        text = (patches / patch).read_text(encoding="utf-8")
        assert f"+++ b/interface_adapter/mcp/{filename}" in text
        assert f"+{marker} = {revision}\n" in text


def test_each_way_to_the_driver_refuses_the_previous_revision(monkeypatch, tmp_path):
    """Both agents and an MCP-driven task's desktop refuse the previous driver before using it."""
    import sys
    from unittest.mock import Mock

    from openskydive_bridge.jiuwen_agent import JiuwenAgent
    from openskydive_bridge.real_agent import RealAgent
    from openskydive_bridge.real_desktop import ComputerUseDesktop

    # Reach the patch check in a bridge-only install, without starting an SDK or a model.
    for name in ("computer_use_agent", "computer_use_agent.connection", "computer_use_agent.toolkit",
                 "openjiuwen.core.common.logging.log_config", "openjiuwen.core.context_engine.schema.config",
                 "openjiuwen.core.single_agent", "openjiuwen.harness", "openjiuwen.harness.factory"):
        monkeypatch.setitem(sys.modules, name, Mock())
    _package(monkeypatch, tmp_path, {**PATCHED, "diagnostics.py": ""})
    monkeypatch.setattr("openskydive_bridge.real_agent.from_env", lambda env: None)
    monkeypatch.setattr("openskydive_bridge.jiuwen_agent.from_env", lambda env: None)
    for build in (RealAgent({})._build, JiuwenAgent({})._build, ComputerUseDesktop()._connected):
        with pytest.raises(AgentFailed, match=PRIVACY):
            build()


def test_each_way_to_the_driver_checks_it(monkeypatch):
    """The default agent, the jiuwen agent and a driven task's desktop each refuse before they use the driver."""
    pytest.importorskip("computer_use_agent")
    pytest.importorskip("openjiuwen")
    from openskydive_bridge.jiuwen_agent import JiuwenAgent
    from openskydive_bridge.real_agent import RealAgent
    from openskydive_bridge.real_desktop import ComputerUseDesktop

    monkeypatch.setattr(driver_patches, "_find", lambda name: None)
    monkeypatch.setattr("openskydive_bridge.real_agent.from_env", lambda env: None)  # no model is reached
    monkeypatch.setattr("openskydive_bridge.jiuwen_agent.from_env", lambda env: None)
    for build in (RealAgent({})._build, JiuwenAgent({})._build, ComputerUseDesktop()._connected):
        with pytest.raises(AgentFailed, match="lacks openSkydive's patch"):
            build()
