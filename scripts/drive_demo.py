"""Runs one task in a running Vayun through its MCP socket, then optionally a follow-up.

Development only: scripts/record-overlay.sh uses it to put the overlay through its paces.
Usage: drive_demo.py <mcp.json> <task> [follow-up]
"""

import asyncio
import sys
from pathlib import Path

# This recording helper exercises the app's local socket from a source checkout.
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
from tests.mcp_reference.app_link import AppLink, read_endpoint
from tests.mcp_reference.remote_control import RemoteControl


async def main(location: Path, task: str, follow_up: str | None) -> None:
    control = RemoteControl(lambda: AppLink.open(read_endpoint(location)))
    try:
        print("task:", await control.run_task(task, "act", wait=True), flush=True)
        if follow_up:
            await asyncio.sleep(2.0)
            print("follow-up:", await control.run_task(follow_up, "act", wait=True), flush=True)
    finally:
        await control.close()


if __name__ == "__main__":
    asyncio.run(main(Path(sys.argv[1]), sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else None))
