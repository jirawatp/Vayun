"""Verify the staged native Windows doctor once with an empty demo profile."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    if not __debug__ or sys.platform != "win32" or binary.name != "vayun.exe" or args.out.exists():
        raise ValueError("Use a staged Windows executable and a new report path")
    files = sorted(p for p in binary.parent.rglob("*") if p.is_file())
    assert len(files) == 17 and not any(
        p.suffix.lower() in {".py", ".pyd", ".pyc", ".pyw", ".pth"}
        or p.name.lower().startswith("python") for p in files
    )
    digest = sha256(binary.read_bytes()).hexdigest()
    with TemporaryDirectory(dir=args.out.parent.resolve()) as scratch:
        env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE")}
        env.update({key: scratch for key in ("VAYUN_HOME", "TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
        env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32")
        result = subprocess.run(
            [str(binary), "--doctor", "--json"], cwd=scratch, env=env,
            stdin=subprocess.DEVNULL, capture_output=True, timeout=60,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        if not result.stdout or len(result.stdout) > 64 * 1024:
            raise ValueError(f"Missing or oversized doctor response (exit {result.returncode})")
        data = json.loads(result.stdout)
        checks = {r["name"]: r["status"] for r in data["checks"]}
        print("Demo profile", result.returncode, checks)
        assert len(checks) == 5 and "model_reply" not in checks
        assert result.returncode == 0 and data["healthy"] and checks["agent_runtime"] == "ok"
        assert any(r["name"] == "agent_runtime" and r["text"].startswith("Native runtime") for r in data["checks"])
    assert sha256(binary.read_bytes()).hexdigest() == digest
    with args.out.open("x", encoding="utf-8") as report:
        json.dump({
            "sha256": digest, "doctor": checks, "files": len(files),
            "bytes": sum(p.stat().st_size for p in files),
            "inventory": {p.relative_to(binary.parent).as_posix(): p.stat().st_size for p in files}
        }, report, indent=2)
        report.write("\n")


if __name__ == "__main__":
    main()
