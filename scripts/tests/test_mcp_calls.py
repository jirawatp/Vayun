"""Keep the three first-call targets tied to the complete original workload."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import AsyncMock, patch

from qa import profile_mcp_calls as profile

from qa.compare_mcp_calls import QA, SUITES, TARGETS, check


class Pacing(unittest.IsolatedAsyncioTestCase):
    async def test_slow_start_cannot_consume_the_next_launch_gap(self):
        pacer = profile.Pacer()
        with patch.object(profile, "now", side_effect=[10, 40_000_000_000, 41_000_000_000]), \
                patch.object(profile.asyncio, "sleep", new_callable=AsyncMock) as sleep:
            await pacer.wait()
            sleep.assert_not_awaited()
            pacer.started()
            await pacer.wait()
            sleep.assert_awaited_once_with(29)

    def test_resident_trials_alternate_order(self):
        paths = {"prior": 1, "candidate": 2}
        self.assertEqual(profile.order(paths, 0), ["prior", "candidate"])
        self.assertEqual(profile.order(paths, 1), ["candidate", "prior"])


class CallTargets(unittest.TestCase):
    def test_original_24_pairs_have_exactly_three_misses(self):
        targets, results = check(QA / "response", "matched-", 24)
        self.assertEqual(len(results), 531)
        self.assertEqual({(s, m) for s, m, _, _, higher in results if higher}, TARGETS)
        self.assertEqual(len(targets), 3)
        self.assertTrue(all(not paired and not old for *_, paired, old in targets))

    def test_do_not_combine_trials_or_change_the_reference(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            for suite in SUITES:
                for side in ("prior", "native"):
                    name = f"{suite}-paired-{side}.json"
                    raw = (QA / "response" / ("matched-" + name)).read_text(encoding="utf8")
                    data = json.loads(raw)
                    if side == "prior":
                        data["sha256"] = "f" * 64
                    (root / name).write_text(json.dumps(data), encoding="utf8")
            with self.assertRaisesRegex(ValueError, "paired reference"):
                check(root, "", 24)
            path = root / "handoff-paired-native.json"
            sample = json.loads(path.read_text(encoding="utf8"))
            path.write_text(json.dumps(dict(sample, run="c" * 32)), encoding="utf8")
            with self.assertRaisesRegex(ValueError, "Mixed paired runs"):
                check(root, "", 24)
