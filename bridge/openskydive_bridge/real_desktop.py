"""The computer-use helper behind the Desktop port, for tasks another agent drives.

Nothing here can run without the computer-use library, so it is kept to wiring.
"""

import asyncio
from contextlib import asynccontextmanager
from typing import Any, AsyncIterator, Mapping

from . import driver_patches
from .driver_options import background_input
from .openjiuwen_shapes import AgentFailed
from .real_agent import GATED_TOOL, NOT_INSTALLED, RESET_TOOL


def _driver_types():
    try:
        from computer_use_agent import AgentConfig
        from computer_use_agent.connection import McpConnection
    except ModuleNotFoundError as error:
        raise AgentFailed(NOT_INSTALLED) from error
    return AgentConfig, McpConnection


class ComputerUseDesktop:
    """Starts the helper on first use and keeps it for the life of the bridge.

    # ponytail: its own helper process beside RealAgent's; share one if both run in a session and memory matters.
    """

    def __init__(self) -> None:
        self._connection = None
        self._turn = None
        self._loading: asyncio.Task | None = None

    def warm(self) -> None:
        """Import the client off the event loop. Do not start a helper or open a connection."""
        if self._connection is None and self._loading is None:
            self._loading = asyncio.create_task(asyncio.to_thread(_driver_types))
            self._loading.add_done_callback(self._loaded)

    def _loaded(self, task: asyncio.Task) -> None:
        # A cancelled first turn need not be waiting for the result. Retry failures on demand.
        if task.cancelled() or task.exception() is not None:
            if self._loading is task:
                self._loading = None

    async def _ready(self):
        if self._connection is not None:
            return self._connection
        self.warm()
        assert self._loading is not None
        types = await asyncio.shield(self._loading)
        self._loading = None
        return self._connected(types)

    @asynccontextmanager
    async def turn(self) -> AsyncIterator[None]:
        connection = await self._ready()
        async with connection.activity_turn() as turn:
            self._turn = turn
            try:
                yield
            finally:
                self._turn = None

    async def call(self, title: str, code: str) -> Mapping[str, Any]:
        connection = await self._ready()
        calling = connection.call(GATED_TOOL, {"title": title, "code": code})
        result = await (self._turn.run(calling) if self._turn is not None else calling)
        return result.model_dump(mode="json", by_alias=True, exclude_none=True)

    async def reset(self) -> Any:
        """Kill the worker running the code of a call that was cancelled (code_loop.py): the driver is not told."""
        connection = await self._ready()
        return await connection.call(RESET_TOOL, {})

    async def close(self) -> None:
        connection, self._connection = self._connection, None
        if connection is not None:
            await connection.close()

    def _connected(self, types=None):
        if self._connection is None:
            AgentConfig, McpConnection = types or _driver_types()
            driver_patches.require()
            config = AgentConfig(allow_global_input=not background_input())
            self._connection = McpConnection(config.mcp_config())
        return self._connection
