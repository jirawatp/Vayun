"""The migration gate must not average away a regression on one workload."""

import json
from pathlib import Path
import unittest

from qa.compare_mcp_handoff import compare, metrics


class HandoffGate(unittest.TestCase):
    def setUp(self):
        original = Path(__file__).resolve().parents[2] / "qa/handoff/70aabdfa.json"
        self.report = json.loads(original.read_text(encoding="utf8"))
        self.baseline = dict(metrics(self.report))

    def test_faster_startup_does_not_mask_a_slower_tail_or_larger_file(self):
        for row in self.report["rows"]:
            row["start_ms"] = [1] * 4
            row["stop_ms"][-1] += 100
        self.report["size"] += 1
        worse = compare(dict(metrics(self.report)), self.baseline)
        self.assertIn("exe_bytes", worse)
        self.assertIn("stop_ms.p95", worse)
        self.assertNotIn("start_ms.median", worse)

    def test_a_single_memory_spike_counts(self):
        self.report["rows"][0]["idle"]["2"]["private"] *= 2
        self.assertIn("2.private.max", compare(dict(metrics(self.report)), self.baseline))

    def test_incomplete_or_leaking_samples_cannot_pass(self):
        row = self.report["rows"][0]
        row["leftover"]["processes"] = 1
        with self.assertRaises(ValueError):
            dict(metrics(self.report))
        row["leftover"]["processes"] = 0
        row["status_ms"].pop()
        with self.assertRaises(ValueError):
            dict(metrics(self.report))
