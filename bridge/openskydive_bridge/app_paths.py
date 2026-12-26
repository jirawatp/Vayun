"""Locate the profile directory shared by the overlay and the voice ledger."""

from pathlib import Path
from typing import Mapping

APP_ID = "com.jirawatp.vayun"


def app_directory(env: Mapping[str, str], platform: str, home: Path) -> Path:
    """Keep the voice ledger beside the endpoint, including in isolated profiles."""
    if env.get("VAYUN_MCP_FILE"):
        return Path(env["VAYUN_MCP_FILE"]).parent
    if platform == "darwin":
        data = home / "Library" / "Application Support"
    elif platform == "win32":
        data = Path(env["APPDATA"]) if env.get("APPDATA") else home / "AppData" / "Roaming"
    else:
        data = Path(env["XDG_DATA_HOME"]) if env.get("XDG_DATA_HOME") else home / ".local" / "share"
    return data / APP_ID
