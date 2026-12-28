"""Measure the Windows driver behind its pipe, using only empty read transactions.

Run --python and --rust EXE separately, paced by the caller under the Windows
resource limiter. Each adapter launches the driver once. The driver is
vayun.exe itself in the native build. In a build with a staged C# driver, which
--python needs, it can start a second process from its own executable. This
measures startup and protocol overhead, never inspection, capture or input.
"""

import asyncio
import os
import shutil
from pathlib import Path
import subprocess
import sys
from time import perf_counter_ns


ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / "src-tauri/target/release"
RUNTIME = RELEASE / "bridge/runtime"
PYTHON = RUNTIME / "python.exe"
DRIVER = RELEASE / "bridge/windows-driver/os_adapter/windows/.build/computer-use-driver.exe"
READS = 30


async def sdk_probe():
    """Private child mode. Only the staged Python and its own SDK may run here."""
    if not (sys.flags.isolated and sys.flags.dont_write_bytecode and PYTHON.samefile(sys.executable)):
        raise RuntimeError("Use the staged isolated interpreter")
    driver = str(DRIVER.resolve(strict=True))
    expected = subprocess.list2cmdline([driver])
    launches = 0

    def check_launch(event, args):
        nonlocal launches
        if event == "subprocess.Popen":
            launches += 1
            if launches != 1 or args[0] not in (None, driver) or args[1] != expected:
                raise RuntimeError("Unexpected SDK subprocess")
        elif event in ("os.system", "os.startfile", "os.exec", "os.spawn"):
            raise RuntimeError("Unexpected SDK launch")

    sys.addaudithook(check_launch)
    from computer_use.native.connection import Connection

    # Select the exact same driver as the Rust adapter. The only operation
    # is an empty read. The SDK must not reconnect or launch other commands.
    connection = Connection(lambda: None, driver=dict(command=driver), allow_global_input=False)
    try:
        hello = await connection.connect()
        if hello["globalInputAllowed"] is not False or hello["platform"] != "windows" or launches != 1:
            raise RuntimeError("Unexpected driver hello")
        target = dict(session=hello["session"], instance=None, rootWindow=None, surface=None, node=None, capture=None)
        params = dict(mode="read", target=target, intent=dict(kind="read", parameters={}))
        with connection.retain_session(connection.session_identity):
            print("ready", flush=True)
            while line := sys.stdin.buffer.readline(16):
                if line != b"read\n":
                    raise RuntimeError("Expected an empty transaction")
                begun = await connection.request("begin", params)
                finished = await connection.request("finish", dict(operation=begun["operation"]))
                if (begun["target"] != target or finished["cleanup"] != "complete"
                        or finished.get("foregroundPending") or launches != 1):
                    raise RuntimeError("Unexpected driver response")
                print("ok", flush=True)
    finally:
        connection.close()
        await connection.wait_closed()
    if launches != 1:
        raise RuntimeError("Unexpected SDK process count")


def own_driver(exe):
    """Whether the program is its own driver, as the native build is. Older builds have the C# driver beside them."""
    return not (exe.parent / "bridge/windows-driver").exists()


def standalone(home, exe):
    """Copy just the reviewed executable, and the six fixed files of a C# driver."""
    alone = own_driver(exe)
    if exe.name != "vayun.exe" or not alone and exe.resolve(strict=True) != RELEASE / "vayun.exe":
        raise ValueError("A staged Vayun executable is required")
    folder = home / "standalone"
    folder.mkdir()
    target = folder / "vayun.exe"
    shutil.copyfile(exe, target)
    if alone:
        return target
    base = RELEASE / "bridge/windows-driver"
    for path in [base / "backend.json", base / "manifest.json",
                 *(DRIVER.parent / name for name in ("computer-use-driver.exe", "computer-use-child-session.exe",
                                                     "computer-use-capture.exe", "Interop.NativeUIA.dll"))]:
        dest = folder / path.relative_to(RELEASE)
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, dest)
    if {p.name for p in (folder / "bridge").iterdir()} != {"windows-driver"}:
        raise RuntimeError("Unexpected runtime in standalone probe")
    return target


def command(home, rust, isolated=False):
    # A private empty PATH also prevents SDK source provenance from starting
    # git.exe. The adapter and driver are both started by absolute path.
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR") if k in os.environ}
    env.update(dict.fromkeys(("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA",
                              "VAYUN_HOME", "PATH"), str(home)))
    env.update(OTEL_SDK_DISABLED="true", NoDefaultCurrentDirectoryInExePath="1")
    if rust is None:
        if not DRIVER.is_file():
            raise FileNotFoundError("Missing staged Windows driver")
        return [str(PYTHON.resolve(strict=True)), "-I", "-B", str(Path(__file__).resolve()), "--sdk-probe"], env
    exe = rust.resolve(strict=True)
    if not own_driver(exe) and not (exe.parent / DRIVER.relative_to(RELEASE)).samefile(DRIVER):
        raise ValueError("The adapters must share the staged driver")
    if isolated:
        exe = standalone(home, exe)
    return [str(exe), "--native-bridge", "--probe-driver"], env


async def expect(process, response):
    if (await process.stdout.readline()).rstrip(b"\r\n") != response:
        raise RuntimeError(f"Adapter did not return {response.decode()}")


async def exercise(process, launch, python):
    await expect(process, b"ready")
    ready_ms = elapsed(launch)
    snapshots = {}
    roots = {process.pid: None}

    def snapshot(stage):
        totals, ids = sample(roots, driver_counts=True)
        if (process.pid not in ids or totals["driver"] < 1 or totals["native_adapter"] != int(not python)
                or totals["python"] != int(python) or not roots.keys() <= ids.keys()):
            raise RuntimeError(f"Unexpected adapter or driver counts at {stage}: {totals}")
        roots.update(ids)
        snapshots[stage] = totals

    async def transaction():
        start = perf_counter_ns()
        process.stdin.write(b"read\n")
        await process.stdin.drain()
        await expect(process, b"ok")
        return elapsed(start)

    snapshot("ready")
    first_ms = await transaction()
    snapshot("first_read")
    warm = [await transaction() for _ in range(READS)]
    snapshot("warm_reads")

    start = perf_counter_ns()
    process.stdin.close()
    if await process.stdout.readline() or await process.wait() != 0:
        raise RuntimeError("Adapter did not shut down cleanly")
    close_ms = elapsed(start)
    # A driver may still be retiring when its parent exits. A PID can also
    # disappear between the process snapshot and OpenProcess on Windows.
    deadline = asyncio.get_running_loop().time() + 2
    while True:
        try:
            leftover, _ = sample(roots)
            if not leftover["processes"]:
                break
        except OSError as error:
            if error.winerror not in (5, 87):
                raise
        if asyncio.get_running_loop().time() >= deadline:
            raise RuntimeError("Could not confirm clean driver shutdown")
        await asyncio.sleep(.05)
    tree_closed_ms = elapsed(start)
    cpu_ms = {}
    previous = 0
    for name, totals in snapshots.items():
        cpu_ms[name] = totals["cpu_ms"] - previous
        previous = totals["cpu_ms"]
    return dict(
        cold_ms=dict(ready=ready_ms, first_read=first_ms), warm_ms=dict(read=distribution(warm)),
        close_ms=close_ms, tree_closed_ms=tree_closed_ms, snapshots=snapshots, cpu_ms=cpu_ms,
        counts=dict(hello=1, begin=READS + 1, finish=READS + 1), leftover_processes=0,
    )


async def trial(home, rust, isolated=False):
    argv, env = command(home, rust, isolated)
    launch = perf_counter_ns()
    process = await asyncio.create_subprocess_exec(
        *argv, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        async with asyncio.timeout(60):
            return await exercise(process, launch, rust is None)
    finally:
        if process.returncode is None:
            process.stdin.close()
            try:
                await asyncio.wait_for(process.wait(), 5)
            except TimeoutError:
                process.kill()
                await process.wait()


def main():
    import argparse
    import json
    import tempfile

    parser = argparse.ArgumentParser(description=__doc__)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--python", action="store_true")
    choice.add_argument("--rust", type=Path, metavar="EXE")
    parser.add_argument("--standalone", action="store_true",
                        help="run the staged Rust probe in an empty folder without the Python runtime")
    args = parser.parse_args()
    if args.standalone and not args.rust:
        parser.error("--standalone needs --rust")
    if sys.platform != "win32":
        parser.error("Windows process counters are required")
    variant = "standalone" if args.standalone else "python" if args.python else "rust"
    build = ROOT / "build"
    build.mkdir(exist_ok=True)
    path = build / f"driver-pipe-{variant}.json"
    with tempfile.TemporaryDirectory(dir=build) as folder:
        report = asyncio.run(trial(Path(folder), args.rust, args.standalone))
        pending = Path(folder) / path.name
        pending.write_text(json.dumps(dict(variant=variant, **report), indent=2) + "\n", encoding="utf8")
        pending.replace(path)
    print(path.name, "ready ms", round(report["cold_ms"]["ready"], 3),
          "warm read median ms", round(report["warm_ms"]["read"]["median"], 3))


if __name__ == "__main__":
    if sys.argv[1:] == ["--sdk-probe"]:
        asyncio.run(sdk_probe())
    else:
        sys.path.insert(0, str(ROOT / "qa"))
        from bench_native_agent import distribution, elapsed, sample

        main()
