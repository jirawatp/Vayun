"""The Windows half of qa/phase_bench.py: job objects, process counters, GPU counters and the TCP table.

Everything Windows is behind Host and Job, so that the rest of the kit can be tested with a made-up pair. A Job holds
one run of one build. Only processes the kit put in a Job are counted, and only those are ever ended.
"""

import asyncio
import ctypes as ct
from ctypes import wintypes as win
import ipaddress
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
from time import perf_counter, sleep

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "qa"), str(ROOT / "scripts")]
import test_windows as limits
from bench_mcp_handoff import Entry, sample
from bench_window import BenchWindow

PROCESS_IDS, IO_ACCOUNTING = 3, 8  # JobObjectBasicProcessIdList, JobObjectBasicAndIoAccountingInformation
CREATE_SUSPENDED, CREATE_NO_WINDOW = 0x4, 0x08000000
MOST = 2 * limits.MAX_PROCESSES
TCP_LISTEN, TCP_ESTABLISHED = 2, 5
MORE_DATA, FORMAT_DOUBLE, NO_CAP = 0x800007D2, 0x200, 0x8000
GPU = {"percent": r"\GPU Engine(*)\Utilization Percentage",
       "dedicated": r"\GPU Process Memory(*)\Dedicated Usage", "shared": r"\GPU Process Memory(*)\Shared Usage"}


class Processes(ct.Structure):
    _fields_ = [("assigned", win.DWORD), ("listed", win.DWORD), ("ids", ct.c_size_t * MOST)]


class IoAccounting(ct.Structure):
    _fields_ = [("basic", limits.Accounting), ("io", ct.c_ulonglong * 6)]


class Thread(ct.Structure):
    _fields_ = [("size", win.DWORD), ("usage", win.DWORD), ("id", win.DWORD), ("owner", win.DWORD),
                ("priority", win.LONG), ("delta", win.LONG), ("flags", win.DWORD)]


class CounterItem(ct.Structure):
    """PDH_FMT_COUNTERVALUE_ITEM_W with a double value."""

    _fields_ = [("name", win.LPWSTR), ("status", win.DWORD), ("value", ct.c_double)]


def tcp_rows(data, version):
    """(state, local, remote, pid) for each row of a TCP table with owners, as Windows fills it in."""
    size, = struct.unpack_from("<I", data)
    layout = struct.Struct("<6I" if version == 4 else "<16s2I16s4I")
    for n in range(size):
        fields = layout.unpack_from(data, 4 + n * layout.size)
        if version == 4:
            state, local, _, remote, _, pid = fields
            # The table holds addresses in network order, read here as little-endian numbers.
            local, remote = (ipaddress.IPv4Address(part.to_bytes(4, "little")) for part in (local, remote))
        else:
            local, _, _, remote, _, _, state, pid = fields
            local, remote = ipaddress.IPv6Address(local), ipaddress.IPv6Address(remote)
        yield state, local, remote, pid


def inside(address):
    mapped = getattr(address, "ipv4_mapped", None)
    return (mapped or address).is_loopback


def connections(rows, pids):
    """Open loopback connections of these processes, and everything of theirs that reaches past this computer."""
    near = far = 0
    for state, local, remote, pid in rows:
        if pid not in pids:
            continue
        if state == TCP_LISTEN:
            far += not inside(local)
        elif inside(remote):
            near += state == TCP_ESTABLISHED
        else:
            far += not remote.is_unspecified
    return near, far


def gpu_total(items, pids):
    """The sum over these processes. An unreadable value makes the whole sum unknown instead of too small."""
    total = 0.0
    for name, status, value in items:
        found = re.match(r"pid_(\d+)_", name or "")
        if found and int(found[1]) in pids:
            if status > 1:  # Neither valid nor new data.
                return None
            total += value
    return total


def _api(library, name, result, *types):
    function = getattr(ct.WinDLL(library, use_last_error=True), name)
    function.argtypes, function.restype = types, result
    return function


class Gpu:
    """The counters Task Manager reads. A computer without them reports None, never zero."""

    def __init__(self):
        self.counters = {}
        self.query = win.HANDLE()
        add = _api("pdh", "PdhAddEnglishCounterW", win.DWORD, win.HANDLE, win.LPCWSTR, ct.c_size_t, ct.c_void_p)
        if _api("pdh", "PdhOpenQueryW", win.DWORD, win.LPCWSTR, ct.c_size_t, ct.c_void_p)(None, 0, ct.byref(self.query)):
            return
        for name, path in GPU.items():
            counter = win.HANDLE()
            if not add(self.query, path, 0, ct.byref(counter)):
                self.counters[name] = counter
        self._collect = _api("pdh", "PdhCollectQueryData", win.DWORD, win.HANDLE)
        self._array = _api("pdh", "PdhGetFormattedCounterArrayW", win.DWORD, win.HANDLE, win.DWORD,
                           ct.POINTER(win.DWORD), ct.POINTER(win.DWORD), ct.c_void_p)

    def _items(self, counter):
        size, count = win.DWORD(), win.DWORD()
        for _ in range(3):  # The number of instances can grow between the two calls.
            data = ct.create_string_buffer(size.value or 1)
            status = self._array(counter, FORMAT_DOUBLE | NO_CAP, ct.byref(size), ct.byref(count),
                                 data if size.value else None)
            if status != MORE_DATA:
                if status:
                    return None
                rows = ct.cast(data, ct.POINTER(CounterItem))
                return [(rows[n].name, rows[n].status, rows[n].value) for n in range(count.value)]
            if size.value > 2**24:
                return None
        return None

    def read(self, pids):
        """Engine use since the previous read, and memory now."""
        values = dict.fromkeys(GPU)
        if self.counters and not self._collect(self.query):
            for name, counter in self.counters.items():
                items = self._items(counter)
                values[name] = None if items is None else gpu_total(items, pids)
        memory = None if None in (values["dedicated"], values["shared"]) else int(values["dedicated"] + values["shared"])
        return dict(percent=values["percent"], memory=memory)


def snapshot(kind, entry, first, following):
    """Every process or thread of the computer, one after another in the same entry."""
    take = _api("kernel32", "CreateToolhelp32Snapshot", win.HANDLE, win.DWORD, win.DWORD)
    handle = win.HANDLE(take(kind, 0))
    if handle.value in (None, ct.c_void_p(-1).value):
        raise ct.WinError(ct.get_last_error())
    step = {name: _api("kernel32", name, win.BOOL, win.HANDLE, ct.c_void_p) for name in (first, following)}
    try:
        entry.size = ct.sizeof(entry)
        more = step[first](handle, ct.byref(entry))
        while more:
            yield entry
            more = step[following](handle, ct.byref(entry))
    finally:
        _api("kernel32", "CloseHandle", win.BOOL, win.HANDLE)(handle)


def processes():
    """The parent and the name of each process."""
    return {entry.pid: (entry.parent, entry.name.lower())
            for entry in snapshot(2, Entry(), "Process32FirstW", "Process32NextW")}


def tcp_table():
    """The TCP table of this computer. Only the rows of the run are looked at, and no address is kept."""
    table = _api("iphlpapi", "GetExtendedTcpTable", win.DWORD, ct.c_void_p, ct.POINTER(win.DWORD), win.BOOL,
                 win.ULONG, ct.c_int, win.ULONG)
    for version, family in ((4, 2), (6, 23)):
        size = win.DWORD(2**16)
        for _ in range(5):
            data = ct.create_string_buffer(size.value)
            status = table(data, ct.byref(size), False, family, 5, 0)  # 5: every state, with its owner.
            if status != 122 or size.value > 2**24:  # 122: the table grew.
                break
        if status:
            raise ct.WinError(status)
        yield from tcp_rows(data.raw, version)


def opened(running):
    """The one Vayun that a person has open: a vayun.exe that no other vayun.exe started."""
    own = {pid for pid, (_, name) in running.items() if name == "vayun.exe"}
    roots = [pid for pid in own if running[pid][0] not in own]
    if len(roots) != 1:
        raise SystemExit("Open one Vayun first, and close the apps that use it over MCP" if roots else "No Vayun is open")
    return roots


def look(seconds, wait=sleep):
    """The counters of the Vayun that is open, once a second. Nothing is started, changed or ended."""
    if sys.platform != "win32":
        raise SystemExit("Looking at a running Vayun needs Windows")
    tree, gpu, readings = opened(processes()), Gpu(), []
    for n in range(seconds + 1):
        try:
            totals, tree = sample(tree)
        except OSError:  # A process ended between the list and its counters. The next second is as good.
            totals = None
        if totals:
            near, far = connections(tcp_table(), set(tree))
            shares = gpu.read(set(tree))
            readings.append(dict(totals, gpu_percent=shares["percent"], gpu_memory=shares["memory"],
                                 net_connections=near, net_remote=far, at=perf_counter()))
        if n < seconds:
            wait(1)
    return readings


class Job:
    """One run: its processes, their counters including those that already ended, and their end."""

    def __init__(self, host):
        self.host = host
        self.started = []
        # A job inside the capped job of the kit. The caps of the outer one keep applying to the sum.
        self.handle = host.create(None, None)
        limit = limits.Limits()
        # Windows only tracks the peak of a job that has a memory limit.
        limit.flags = limits.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | limits.JOB_OBJECT_LIMIT_JOB_MEMORY
        limit.job_memory = limits.MEMORY_MIB * 1024**2
        host.configure(self.handle, limits.EXTENDED_LIMIT_INFORMATION, ct.byref(limit), ct.sizeof(limit))

    async def start(self, argv, env, cwd, *, pipes=True):
        """Start a program inside the job. Returns it with the seconds spent on the job, which are not the program's."""
        flow = subprocess.PIPE if pipes else subprocess.DEVNULL
        process = await asyncio.create_subprocess_exec(
            *map(str, argv), env=env, cwd=cwd, stdin=flow, stdout=flow, stderr=subprocess.DEVNULL,
            creationflags=CREATE_SUSPENDED | CREATE_NO_WINDOW)
        began = perf_counter()
        self.started.append(process)
        try:
            handle = self.host.open_process(0x101, False, process.pid)  # Set quota and terminate, to assign it.
            try:
                self.host.assign(self.handle, handle)
            finally:
                self.host.close(handle)
            self.host.resume(process.pid)
        except BaseException:
            process.kill()  # Still suspended: it never ran an instruction.
            raise
        return process, perf_counter() - began

    def pids(self):
        found = Processes()
        self.host.query(self.handle, PROCESS_IDS, ct.byref(found), ct.sizeof(found), None)
        return set(found.ids[:found.listed])

    def counters(self):
        for attempt in range(3):
            pids = self.pids()
            try:
                totals, _ = sample(pids)
                break
            except OSError:  # A process of the run ended between the list and its counters.
                if attempt == 2:
                    raise
        used, limit = IoAccounting(), limits.Limits()
        self.host.query(self.handle, IO_ACCOUNTING, ct.byref(used), ct.sizeof(used), None)
        self.host.query(self.handle, limits.EXTENDED_LIMIT_INFORMATION, ct.byref(limit), ct.sizeof(limit), None)
        near, far = connections(self.host.tcp(), pids)
        gpu = self.host.gpu.read(pids)
        return dict(processes=totals["processes"], threads=totals["threads"], handles=totals["handles"],
                    private=totals["private"], ws=totals["ws"], ws_peak=totals["peak_ws_sum"],
                    private_peak=limit.peak_job_memory, cpu_ms=(used.basic.user + used.basic.kernel) / 10_000,
                    io_read=used.io[3], io_write=used.io[4], net_connections=near, net_remote=far,
                    gpu_percent=gpu["percent"], gpu_memory=gpu["memory"])

    async def close(self):
        """End what is left of this run, and nothing else."""
        if self.handle:
            handle = self.handle
            try:
                self.host.terminate(handle, 1)
                # Ending takes a moment, above all for a browser. Until then its files keep the settings folder in use.
                for _ in range(100):
                    if not self.pids():
                        break
                    await asyncio.sleep(0.05)
            finally:
                self.handle = None
                self.host.close(handle)  # The last handle: Windows ends the rest by itself if the call above failed.
            for process in self.started:
                await asyncio.wait_for(process.wait(), 10)


class Host:
    """This computer. The process that makes one is under the CPU cap and the 1,920 MiB from then on, for good."""

    def __init__(self, cpu_percent=limits.CPU_PERCENT):
        if sys.platform != "win32" or struct.calcsize("P") != 8:
            raise SystemExit("Measuring needs 64-bit Windows. The plan and compare commands run anywhere.")
        from bench_remote_demo import ProbeFailure, guard, headroom

        self.refused = ProbeFailure
        self.headroom = headroom
        if "VAYUN_TASK_POLICY" in os.environ:
            raise SystemExit("Unset VAYUN_TASK_POLICY first")
        bind = lambda name, result, *types: limits._bind(ct.WinDLL("kernel32", use_last_error=True), name, result, *types)
        handle, pointer, dword = win.HANDLE, ct.c_void_p, win.DWORD
        self.create = bind("CreateJobObjectW", handle, pointer, win.LPCWSTR)
        self.configure = bind("SetInformationJobObject", win.BOOL, handle, ct.c_int, pointer, dword)
        self.query = bind("QueryInformationJobObject", win.BOOL, handle, ct.c_int, pointer, dword, pointer)
        self.assign = bind("AssignProcessToJobObject", win.BOOL, handle, handle)
        self.terminate = bind("TerminateJobObject", win.BOOL, handle, win.UINT)
        self.open_process = bind("OpenProcess", handle, dword, win.BOOL, dword)
        self.open_thread = bind("OpenThread", handle, dword, win.BOOL, dword)
        self.close = bind("CloseHandle", win.BOOL, handle)
        if self._named("vayun.exe"):
            raise SystemExit("Close Vayun and the apps that use it over MCP first. The kit does not touch a running copy")
        try:
            guard(cpu_percent)
            headroom()
        except ProbeFailure as error:
            raise SystemExit(f"Not started: {error}") from None
        self.gpu = Gpu()
        self.window = BenchWindow(ProbeFailure)  # Under the caps of the kit, but in no run, so it is never counted.

    tcp = staticmethod(tcp_table)

    def job(self):
        return Job(self)

    def machine(self):
        """Enough to see that two reports are from one computer in one state, and no name of it."""
        info = limits.Performance()
        limits._bind(ct.WinDLL("psapi", use_last_error=True), "GetPerformanceInfo", win.BOOL,
                     ct.POINTER(limits.Performance), win.DWORD)(ct.byref(info), ct.sizeof(info))
        version = sys.getwindowsversion()
        return dict(windows_build=version.build, logical_processors=os.cpu_count(),
                    memory_gib=round(info.physical * info.page / 2**30))

    def private(self):
        """Names that must not appear in a report."""
        return [os.environ.get(name, "") for name in ("USERNAME", "COMPUTERNAME", "USERDOMAIN")]

    def _named(self, name):
        return any(found == name for _, found in processes().values())

    def resume(self, pid):
        threads = [entry.id for entry in snapshot(4, Thread(), "Thread32First", "Thread32Next") if entry.owner == pid]
        if len(threads) != 1:
            raise RuntimeError("Expected one thread in a program that has not run yet")
        thread = self.open_thread(2, False, threads[0])
        try:
            before = _api("kernel32", "ResumeThread", win.DWORD, win.HANDLE)(thread)
            if before != 1:
                raise RuntimeError("The program did not start as expected")
        finally:
            self.close(thread)
