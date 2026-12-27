"""Distinguish a Windows process exit from its observation by the MCP client."""

import asyncio
import ctypes as ct
from ctypes import wintypes as win
from time import perf_counter


QUERY_LIMITED_INFORMATION = 0x1000


async def measure(proc, expected_birth):
    # Keep the process object alive for GetProcessTimes even after asyncio has
    # consumed the exit notification and closed its own handle. Open before
    # timing so this extra instrumentation does not count as shutdown work.
    api = ct.WinDLL("kernel32", use_last_error=True)
    api.OpenProcess.argtypes = (win.DWORD, win.BOOL, win.DWORD)
    api.OpenProcess.restype = win.HANDLE
    api.GetProcessTimes.argtypes = (win.HANDLE,) + (ct.POINTER(ct.c_uint64),) * 4
    api.GetProcessTimes.restype = win.BOOL
    # Python 3.11/3.12 on Windows may use a coarser wall clock than the
    # shutdown being measured. Use the same FILETIME epoch on both sides.
    precise = api.GetSystemTimePreciseAsFileTime
    precise.argtypes = (ct.POINTER(ct.c_uint64),)
    precise.restype = None
    wall_start, wall_wait = ct.c_uint64(), ct.c_uint64()
    api.CloseHandle.argtypes = (win.HANDLE,)
    api.CloseHandle.restype = win.BOOL
    handle = api.OpenProcess(QUERY_LIMITED_INFORMATION, False, proc.pid)
    if not handle:
        raise ct.WinError(ct.get_last_error())
    try:
        # Preserve bench_mcp_handoff.Client.close's ordering, timeout, zero
        # return code and empty stderr checks. Keep the entire original interval.
        precise(ct.byref(wall_start))
        start = perf_counter()
        proc.stdin.close()
        code = await asyncio.wait_for(proc.wait(), 10)
        waited = perf_counter()
        precise(ct.byref(wall_wait))
        if code != 0:
            raise RuntimeError("MCP returned a nonzero exit code")
        diagnostics = await proc.stderr.read()
        end = perf_counter()
        if diagnostics:
            raise RuntimeError("Unexpected MCP diagnostics")

        birth, exit_time, kernel, user = (ct.c_uint64() for _ in range(4))
        if not api.GetProcessTimes(handle, ct.byref(birth), ct.byref(exit_time), ct.byref(kernel), ct.byref(user)):
            raise ct.WinError(ct.get_last_error())
        if birth.value != expected_birth or not exit_time.value:
            raise RuntimeError("MCP process identity or exit time unavailable")
    finally:
        if not api.CloseHandle(handle):
            raise ct.WinError(ct.get_last_error())

    # FILETIME counts 100 ns since 1601. A wall clock jump or a coarse clock
    # can put the reported exit outside the monotonic wait. Never clamp it to
    # make the exit look faster. Leave only the cross-clock split unavailable.
    wait_ms = (waited - start) * 1000
    exit_ms = (exit_time.value - wall_start.value) / 10_000
    skew_ms = (wall_wait.value - wall_start.value) / 10_000 - wait_ms
    valid = abs(skew_ms) <= 2 and 0 <= exit_ms <= wait_ms
    parts = dict(wait=round(wait_ms, 4), stderr=round((end - waited) * 1000, 4),
                 windows_exit=round(exit_ms, 4) if valid else None,
                 after_exit_to_wait=round(wait_ms - exit_ms, 4) if valid else None,
                 clock_skew=round(skew_ms, 4))
    return round((end - start) * 1000, 4), parts
