"""Compare offline Windows stdio discovery with explicit and default path resolution.

No tools/call, app connection, desktop access or endpoint file is needed.
Run inside scripts.test_windows.run_guarded with reviewed native binaries.
"""

import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_handoff import BUILD, CONTRACT, Client, sample


async def discover(exe, home, explicit):
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "COMSPEC", "PATH") if k in os.environ}
    env.update(dict.fromkeys(("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA"), home))
    env.update(VAYUN_BRIDGE_DIR=str(Path(home) / "absent"), VAYUN_LIVE="0", OPENSKYDIVE_LIVE="0")
    if explicit:
        env.update(VAYUN_HOME=home, VAYUN_MCP_FILE=str(Path(home) / "absent.json"))
    start = perf_counter()
    proc = await asyncio.create_subprocess_exec(
        str(exe), "--mcp", "--tools", "handoff", stdin=-1, stdout=-1, stderr=-1, cwd=home, env=env,
        creationflags=subprocess.CREATE_NO_WINDOW)
    client = Client(proc)
    try:
        # Both binaries require a tool invocation before opening any endpoint.
        contract = await client.init({})
        elapsed = round((perf_counter() - start) * 1000, 4)
        assert contract == json.loads(CONTRACT.read_text(encoding="utf8"))
        await asyncio.sleep(.25)
        data, pids = sample([proc.pid])
        assert data["processes"] == 1 and not data["python"] and not data["console"]
        start = perf_counter()
        await client.close()
        close = round((perf_counter() - start) * 1000, 4)
        remaining, _ = sample(pids)
        assert remaining["processes"] == 0
        return dict(start_ms=elapsed, close_ms=close, idle=data, remaining=remaining)
    finally:
        await client.cleanup()


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prior", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    paths = {name: path.resolve(strict=True) for name, path in vars(args).items()}
    result = {name: dict(sha256=hashlib.sha256(path.read_bytes()).hexdigest(), explicit=[], default=[])
              for name, path in paths.items()}
    BUILD.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=BUILD) as home:
        for i in range(24):
            modes = ("explicit", "default") if i % 4 < 2 else ("default", "explicit")
            for mode in modes:
                for name in (list(paths) if i % 2 == 0 else list(reversed(paths))):
                    trial = await discover(paths[name], home, mode == "explicit")
                    result[name][mode].append(trial)
    (BUILD / "mcp-discovery.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")
    for mode in ("explicit", "default"):
        for name in paths:
            rows = result[name][mode]
            print(mode, name)
            for key in ("start_ms", "close_ms", "private", "ws", "handles", "cpu_ms"):
                values = sorted(row[key] if key in row else row["idle"][key] for row in rows)
                print(key, median(values), values[-2] if key.endswith("_ms") and key != "cpu_ms" else values[-1])


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
