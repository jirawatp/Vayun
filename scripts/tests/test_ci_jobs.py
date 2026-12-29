"""Runs scripts/ci_jobs.py as tests.yml does: on a pull request's event file, in a git repository."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "ci_jobs.py"
WORKFLOW = SCRIPT.parents[1] / ".github/workflows/tests.yml"
EVERY_JOB = {"actionlint", "overlay", "overlay-macos", "overlay-windows", "core", "core-windows", "core-macos",
             "bridge", "bridge-jiuwen", "bridge-macos", "bridge-linux-stream", "package-windows", "linux-remote-start",
             "qa-demo", "ui-linux-smoke", "driver-patches", "demo-replay"}
OVERLAY = {"overlay", "overlay-macos", "overlay-windows"}
APP = {"linux-remote-start", "ui-linux-smoke"}
BRIDGE = {"bridge", "bridge-jiuwen", "bridge-macos", "bridge-linux-stream"}
CORE = {"core", "core-windows", "core-macos"}
PACKAGE = {"package-windows"}


class CiJobsTest(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.git("init", "-q")
        self.commit("start.txt")
        self.base = self.git("rev-parse", "HEAD")

    def git(self, *arguments: str) -> str:
        identity = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]
        return subprocess.check_output(["git", *identity, *arguments], cwd=self.root, text=True).strip()

    def commit(self, *paths: str) -> None:
        for path in paths:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text(path, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-qm", "change")

    def pull_request(self, changed_files: int, draft: bool, base: str) -> dict:
        return {"pull_request": {"draft": draft, "changed_files": changed_files, "base": {"sha": base},
                                 "head": {"sha": self.git("rev-parse", "HEAD")}}}

    def run_jobs(self, event_name: str, event: dict) -> set[str]:
        path = self.root / ".git" / "event.json"
        path.write_text(json.dumps(event), encoding="utf-8")
        environment = {**os.environ, "GITHUB_EVENT_NAME": event_name, "GITHUB_EVENT_PATH": str(path)}
        line = subprocess.check_output([sys.executable, str(SCRIPT)], cwd=self.root, env=environment, text=True)
        name, _, value = line.strip().partition("=")
        self.assertEqual(name, "skip")
        skipped = set(json.loads(value))
        self.assertLessEqual(skipped, EVERY_JOB)
        return EVERY_JOB - skipped

    def jobs_for(self, *paths: str) -> set[str]:
        self.git("checkout", "-q", "--detach", self.base)
        self.commit(*paths)
        return self.run_jobs("pull_request", self.pull_request(len(paths), False, self.base))

    def test_a_change_runs_the_jobs_that_read_it(self) -> None:
        bridge_code = BRIDGE | APP | {"core", "demo-replay"}
        cases = {
            "docs/using.md": set(),
            "bridge/tests/fixtures/driver/README.md": set(),
            "assets/demo/clip.gif": set(),
            "README.md": {"core"},
            ".github/pull_request_template.md": {"core"},
            ".github/workflows/build.yml": {"actionlint", "core"},
            ".github/workflows/windows-desktop.yml": {"actionlint", "core"},
            ".github/workflows/bridge-jiuwen.yml": {"actionlint", "bridge-jiuwen"},
            "src/ui/view.ts": OVERLAY | APP,
            "tests/view.test.ts": OVERLAY,
            "src-tauri/src/ring.rs": CORE | APP | PACKAGE,
            "src-tauri/src/app.rs": CORE | APP | PACKAGE | {"bridge"},
            "bridge/openskydive_bridge/gate.py": bridge_code,
            "bridge/openskydive_bridge/providers.json": bridge_code | OVERLAY | CORE | PACKAGE,
            "bridge/openskydive_bridge/languages.py": bridge_code | CORE,
            "bridge/tests/test_gate.py": BRIDGE,
            "bridge/tests/fake_app.py": BRIDGE | {"core"},
            "qa/phase_rules.py": {"core"},
            "qa/bench-window/main.rs": {"core"} | PACKAGE,
            "qa/windows-runtime/phase-bench.md": {"core"},
            "bridge/tests/mcp_reference/remote_control.py": BRIDGE | APP | {"core"},
            "bridge/tests/test_window_frames.py": BRIDGE | {"core"},
            "bridge/pyproject.toml": bridge_code,
            "bridge/tests/jiuwen_stand_ins.py": BRIDGE | {"linux-remote-start"},
            "bridge/tests/test_background_input.py": BRIDGE,
            "bridge/openskydive_bridge/watch_area.py": bridge_code | {"qa-demo"},
            "bridge/openskydive_bridge/agent_choice.py": bridge_code | {"qa-demo"},
            "protocol/fixtures.jsonl": OVERLAY | CORE | BRIDGE,
            "qa/demo/run_demo.py": {"qa-demo", "demo-replay"},
            "qa/replay/duplex_native.rs": CORE | {"bridge"},
            "qa/bench_picker.py": CORE,
            "qa/bench_ui_demo.py": CORE,
            "qa/handoff/70aabdfa.json": {"core"},
            "qa/compare_mcp_handoff.py": {"core"},
            "scripts/run-times.py": {"core"} | PACKAGE,
            "scripts/build-exe.ps1": {"core"} | PACKAGE,
            "native/phase-check/src/main.rs": PACKAGE,
            "scripts/computer-use.ref": PACKAGE | {"core", "bridge-jiuwen", "driver-patches", "linux-remote-start", "demo-replay"},
        }
        for path, jobs in cases.items():
            with self.subTest(path):
                self.assertEqual(self.jobs_for(path), jobs)

    def test_the_workflow_has_the_same_jobs_and_each_can_be_skipped_by_its_name(self) -> None:
        jobs = WORKFLOW.read_text(encoding="utf-8").partition("\njobs:\n")[2]
        parts = re.split(r"(?m)^  ([\w-]+):$", jobs)
        found = dict(zip(parts[1::2], parts[2::2], strict=True))
        found.pop("changes")
        # No pull request starts this one here: its own workflow has a path filter and also runs on drafts.
        self.assertIn("if: ${{ github.event_name == 'workflow_dispatch' }}\n", found.pop("windows-desktop"))
        self.assertEqual(set(found), EVERY_JOB)
        for name, body in found.items():
            with self.subTest(name):
                self.assertIn("    needs: changes\n", body)
                self.assertIn(f"""if: ${{{{ !cancelled() && !contains(needs.changes.outputs.skip, '"{name}"') }}}}\n""", body)

    def test_a_workflow_this_one_calls_has_a_concurrency_group_of_its_own(self) -> None:
        caller = WORKFLOW.read_text(encoding="utf-8")
        called = re.findall(r"uses: \./\.github/workflows/([\w-]+)\.yml", caller)
        self.assertEqual(sorted(called), ["bridge-jiuwen", "windows-desktop"])
        for name in called:
            text = WORKFLOW.with_name(f"{name}.yml").read_text(encoding="utf-8")
            self.assertIn("  workflow_call:\n", text)
            # github.workflow is the caller's name in both, so the group would cancel the run that waits for it.
            self.assertNotIn("${{ github.workflow }}", text, name)

    def test_several_files_run_the_jobs_of_each(self) -> None:
        self.assertEqual(self.jobs_for("docs/using.md", "tests/view.test.ts", "scripts/run-times.py"),
                         OVERLAY | {"core"} | PACKAGE)

    def test_a_file_no_rule_names_or_the_workflow_itself_runs_every_job(self) -> None:
        for path in ("new-folder/tool.py", "docs2/a.txt", "qa/new/check.py", ".github/workflows/tests.yml",
                     "scripts/ci_jobs.py"):
            with self.subTest(path):
                self.assertEqual(self.jobs_for("docs/using.md", path), EVERY_JOB)

    def test_a_file_moved_out_of_a_folder_runs_that_folders_jobs(self) -> None:
        self.commit("tests/old.test.ts")
        base = self.git("rev-parse", "HEAD")
        (self.root / "docs").mkdir()
        self.git("mv", "tests/old.test.ts", "docs/old.txt")
        self.git("commit", "-qm", "move")
        # GitHub counts a rename as one changed file; git --no-renames lists two.
        self.assertGreaterEqual(self.run_jobs("pull_request", self.pull_request(1, False, base)), OVERLAY)

    def test_a_push_or_a_manual_run_runs_every_job(self) -> None:
        for event in ("push", "workflow_dispatch"):
            self.assertEqual(self.run_jobs(event, {}), EVERY_JOB)

    def test_a_diff_that_cannot_be_read_in_full_runs_every_job(self) -> None:
        self.commit("docs/using.md")
        for event in ({}, self.pull_request(2, False, self.base), self.pull_request(1, False, "0" * 40)):
            self.assertEqual(self.run_jobs("pull_request", event), EVERY_JOB)
        self.git("checkout", "-q", "--detach", self.base)
        self.assertEqual(self.run_jobs("pull_request", self.pull_request(0, False, self.base)), EVERY_JOB)

    def test_a_draft_runs_nothing(self) -> None:
        self.commit("src/ui/view.ts")
        self.assertEqual(self.run_jobs("pull_request", self.pull_request(1, True, self.base)), set())


if __name__ == "__main__":
    unittest.main()
