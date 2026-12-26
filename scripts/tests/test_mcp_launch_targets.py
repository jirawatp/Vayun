"""A native pair must be complete even when two runs used the same binaries."""

from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from qa.compare_mcp_launch_targets import QA, SUITES, compare, handoff_metrics


def report(suite, label):
    path = QA / "launcher" / f"current-{suite}-{label}.json"
    return json.loads(path.read_text(encoding="utf8"))


class LaunchTargets(unittest.TestCase):
    def test_replay_all_13_targets_and_reject_stale_or_missing_decision_run(self):
        with TemporaryDirectory() as folder, redirect_stdout(StringIO()):
            root = Path(folder)
            for suite in SUITES:
                for side in ("prior", "native"):
                    data = dict(report(suite, side), run="a" * 32)
                    path = root / f"{suite}-paired-{side}.json"
                    path.write_text(json.dumps(data), encoding="utf8")
            targets, increases = compare(root, "", 6)
            self.assertEqual(len(targets), 13)
            self.assertEqual(len(increases), 13)
            self.assertFalse(any(row[-2] for row in targets))
            path = root / "decision-paired-native.json"
            data = report("decision", "native")
            for stale in (data, dict(data, run="b" * 32)):
                path.write_text(json.dumps(stale), encoding="utf8")
                with self.assertRaisesRegex(ValueError, "run identifiers"):
                    compare(root, "", 6)

    def test_all_handoff_phases_require_every_process(self):
        for phase in ("active", "after_stop", "pending"):
            data = report("handoff", "native")
            data["rows"][0][phase]["processes"] -= 1
            with self.subTest(phase=phase), self.assertRaises(ValueError):
                dict(handoff_metrics(data))

    def test_bad_samples_cannot_hide_behind_valid_medians(self):
        data = report("handoff", "native")
        data["rows"][0]["status_ms"][0] = float("nan")
        with self.assertRaises(ValueError):
            dict(handoff_metrics(data))
        data = report("handoff", "native")
        data["rows"][0]["active"]["private"] = -1
        with self.assertRaises(ValueError):
            dict(handoff_metrics(data))
