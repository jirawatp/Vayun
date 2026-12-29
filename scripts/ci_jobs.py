"""Prints the tests.yml jobs a pull request can skip, as a step output: skip=["core", ...].

A job is skipped only when no changed file is one it reads. A file no rule names runs every job, and so does a push, a
manual run or a diff that cannot be read in full. A draft skips every job.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

# A name ending in / is a folder; any other is one file.
EVERY_JOB_READS = (".github/workflows/tests.yml", "scripts/ci_jobs.py")
NO_JOB_READS = ("docs/", "assets/", "qa/local-model/", "qa/screen_probe/", ".github/ISSUE_TEMPLATE/",
                ".github/CODEOWNERS", ".github/dependabot.yml", "LICENSE", "CITATION.cff", ".gitignore")

PAGE = ("src/", "public/", "brand/", "index.html", "package.json", "package-lock.json", "tsconfig.json",
        "vite.config.ts", "bridge/openskydive_bridge/providers.json")
OVERLAY = (*PAGE, "tests/", "protocol/", "qa/overlay-webkit/")
CORE = ("src-tauri/", "protocol/", "qa/replay/duplex_native.rs", "qa/bench_picker.py", "qa/bench_ui_demo.py",
        "bridge/openskydive_bridge/providers.json", "bridge/openskydive_bridge/languages.py")
BRIDGE_CODE = ("bridge/openskydive_bridge/", "bridge/native/", "bridge/pyproject.toml")
BRIDGE = ("bridge/", "protocol/")
SCREEN_STREAM = (*BRIDGE, "scripts/build-screen-stream.sh", "scripts/build-linux.sh",
                 "scripts/check_runtime.py", "scripts/linux-packages.txt",
                 "src-tauri/tauri.screen-stream-linux.conf.json")
APP = (*PAGE, "src-tauri/", *BRIDGE_CODE, "bridge/tests/mcp_reference/", "scripts/linux-packages.txt", "qa/live/")
PACKAGE_WINDOWS = ("scripts/", "src-tauri/", "native/phase-check/", "qa/bench-window/", "package.json", "package-lock.json",
                   "LICENSE", "NOTICE", "bridge/openskydive_bridge/providers.json")
DRIVER = ("scripts/computer-use.ref", "scripts/computer-use-patches/", "scripts/computer_use_patches.py")

READS = {
    "actionlint": (".github/workflows/",),
    "overlay": OVERLAY,
    "overlay-macos": OVERLAY,
    "overlay-windows": OVERLAY,
    "core": (*CORE, "scripts/", "qa/compare_mcp_handoff.py", "qa/handoff/", "qa/check_mcp_handoff.py",
             "qa/bench_mcp_handoff.py", "bridge/openskydive_bridge/", "README.md", "bridge/tests/fake_app.py",
             "bridge/pyproject.toml", "bridge/tests/__init__.py", "bridge/tests/mcp_reference/",
             "bridge/tests/test_driving.py", "bridge/tests/test_window_frames.py",
             "qa/phase_bench.py", "qa/phase_page.py", "qa/phase_rules.py", "qa/phase_windows.py", "qa/phase_workloads.py",
             "qa/bench_window.py", "qa/bench-window/", "qa/bench_remote_demo.py", "qa/windows-runtime/phase-bench.md",
             ".github/pull_request_template.md", ".github/workflows/build.yml", ".github/workflows/windows-desktop.yml"),
    "core-windows": CORE,
    "core-macos": CORE,
    "package-windows": PACKAGE_WINDOWS,
    "bridge": (*SCREEN_STREAM, "scripts/computer-use-patches/", "src-tauri/src/app.rs", "qa/live/", "qa/replay/"),
    "bridge-jiuwen": (*BRIDGE, *DRIVER, ".github/workflows/bridge-jiuwen.yml"),
    "bridge-macos": SCREEN_STREAM,
    "bridge-linux-stream": SCREEN_STREAM,
    "linux-remote-start": (*APP, *DRIVER, "bridge/tests/__init__.py", "bridge/tests/jiuwen_stand_ins.py",
                           "scripts/setup-agent.sh", "qa/linux-remote-start/", "qa/isolated_x11.py"),
    "qa-demo": ("qa/demo/", "qa/live/", "bridge/openskydive_bridge/watch_click.py",
                "bridge/openskydive_bridge/watch_area.py", "bridge/openskydive_bridge/agent_choice.py",
                "bridge/openskydive_bridge/jiuwen_agent.py"),
    "ui-linux-smoke": (*APP, "qa/linux-smoke/"),
    "driver-patches": (*DRIVER, "scripts/tests/test_computer_use_patches.py"),
    "demo-replay": (*BRIDGE_CODE, *DRIVER, "scripts/setup-agent.sh", "scripts/build-screen-stream.sh", "qa/demo/",
                    "qa/live/", "qa/isolated_x11.py"),
}


def reads(names: tuple[str, ...], path: str) -> bool:
    if path.endswith((".md", ".rst")):
        return path in names
    return any(path.startswith(name) if name.endswith("/") else path == name for name in names)


def jobs_for(path: str) -> set[str]:
    jobs = {job for job, names in READS.items() if reads(names, path)}
    known = jobs or path.endswith((".md", ".rst")) or reads(NO_JOB_READS, path)
    return jobs if known and not reads(EVERY_JOB_READS, path) else set(READS)


def changed_paths(pull_request: dict) -> list[str]:
    revision = f"{pull_request['base']['sha']}...{pull_request['head']['sha']}"
    listed = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", revision, "--"])
    paths = [os.fsdecode(path) for path in listed.split(b"\0") if path]
    # GitHub counts a rename once and --no-renames lists both names, so fewer paths than its count means some are missing.
    if not paths or len(paths) < pull_request["changed_files"]:
        raise ValueError(f"git lists {len(paths)} changed files, GitHub {pull_request['changed_files']}")
    return paths


def jobs_to_run() -> set[str]:
    if os.environ["GITHUB_EVENT_NAME"] != "pull_request":
        return set(READS)
    try:
        pull_request = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))["pull_request"]
        if pull_request["draft"]:
            return set()
        return set().union(*map(jobs_for, changed_paths(pull_request)))
    except (KeyError, ValueError, subprocess.CalledProcessError) as error:
        print(f"::warning::Running every job, the changed files cannot be read: {error!r}", file=sys.stderr)
        return set(READS)


if __name__ == "__main__":
    print("skip=" + json.dumps(sorted(set(READS) - jobs_to_run())))
