"""The desktop bridge has no Python MCP entry point or server fallback."""

from importlib.util import find_spec
from pathlib import Path
import tomllib

from openskydive_bridge.app_paths import app_directory

BRIDGE = Path(__file__).resolve().parents[1]


def test_reference_server_is_outside_the_runtime_package():
    for module in ("mcp_server", "mcp_forms", "mcp_plan", "remote_control", "remote_state", "app_link", "decision_model"):
        assert find_spec(f"openskydive_bridge.{module}") is None
    build = tomllib.loads((BRIDGE / "pyproject.toml").read_text(encoding="utf-8"))
    project = build["project"]
    assert "vayun-mcp" not in project["scripts"]
    assert project["scripts"]["vayun-bridge"] == "openskydive_bridge.__main__:main"
    assert "mcp" not in project["optional-dependencies"]
    assert build["tool"]["hatch"]["build"]["targets"]["wheel"]["packages"] == ["openskydive_bridge"]
    assert "/tests" in build["tool"]["hatch"]["build"]["targets"]["sdist"]["exclude"]


def test_live_voice_ledger_uses_the_profile_directory_without_an_endpoint(tmp_path):
    endpoint = tmp_path / "isolated" / "custom.json"
    assert app_directory({"VAYUN_MCP_FILE": str(endpoint)}, "win32", tmp_path) == endpoint.parent
    assert not endpoint.exists()
