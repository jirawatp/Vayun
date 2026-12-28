"""One isolated MCP process, synthetic desktop, no real app or model."""
import argparse
import asyncio
from hashlib import sha256
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from profile_mcp_calls import BUILD, Pacer, ROUNDS, compare


async def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    if not __debug__ or sys.platform != "win32" or binary.name != "vayun.exe" or args.out.exists():
        raise ValueError("Use a Windows desktop executable and a new output file")
    BUILD.mkdir(exist_ok=True)
    digest = sha256(binary.read_bytes()).hexdigest()
    report = {"worker": dict(sha256=digest, size=binary.stat().st_size, rounds=ROUNDS)}
    await asyncio.wait_for(compare({"worker": binary}, "drive", Pacer(), report), timeout=200)
    result = report["worker"]
    assert digest == sha256(binary.read_bytes()).hexdigest()
    assert not any(result["drive"]["remaining"].values())
    with args.out.open("x", encoding="utf-8") as file:
        json.dump(result, file, indent=2)
        file.write("\n")
    for label, data in result["drive"]["timings_ms"].items():
        print(label, data["n"], data["median"], data["p95"])


if __name__ == "__main__":
    asyncio.run(main())
