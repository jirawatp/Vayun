"""One paced offline smoke run for native desktop or standalone MCP."""
import argparse
import asyncio
import json
from pathlib import Path
import sys
from hashlib import sha256

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_mcp_decision as decision
import bench_mcp_drive as drive
import bench_mcp_handoff as handoff
from profile_mcp_calls import Pacer, START_GAP


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--through", choices=("handoff", "drive", "decision"), default="drive")
    args = parser.parse_args()
    exe = args.candidate.resolve(strict=True)
    report = dict(sha256=sha256(exe.read_bytes()).hexdigest(), size=exe.stat().st_size)
    pacer = Pacer()
    scenarios = [("handoff", handoff)]
    if args.through != "handoff":
        scenarios.insert(0, ("drive", drive))
    if args.through == "decision":
        scenarios.append(("decision", decision))
    for name, scenario in scenarios:
        row = await asyncio.wait_for(scenario.trial(exe, True, pacer=pacer), timeout=240)
        assert not any(row["leftover"].values()) and len(row["first_ms"]) == 4
        print(name, "startup", row["start_ms"], "first", row["first_ms"], flush=True)
        report[name] = row
    assert len(pacer.gaps_ns) == 4 * len(scenarios) - 1 and min(pacer.gaps_ns) >= START_GAP * 10**9
    assert report["sha256"] == sha256(exe.read_bytes()).hexdigest()
    report["gaps_ns"] = pacer.gaps_ns
    (handoff.BUILD / "mcp-release-sample.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
