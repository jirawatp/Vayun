"""Keep the three first-call targets tied to the complete original workload."""

import json
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import AsyncMock, patch

from qa import profile_mcp_calls as profile
from qa.summarize_mcp_profile import table, targets

from qa.compare_mcp_calls import QA, SUITES, TARGETS, check


class InternalTimings(unittest.TestCase):
    def test_counts_are_explicit_and_sample_storage_is_bounded(self):
        raw = [[name, [0, []]] for name in sorted(profile.PHASES)]
        raw[0][1] = [300, list(range(256))]
        parsed = profile.decode_profile(json.dumps(raw))
        self.assertEqual(parsed[raw[0][0]]["count"], 300)
        self.assertEqual(len(parsed[raw[0][0]]["ns"]), 256)
        for invalid in ([257, [1] * 257], [1, []], [True, [1]], [1, [True]], [1, ["text"]], [1, [-1]]):
            bad = deepcopy(raw)
            bad[0][1] = invalid
            with self.assertRaises(ValueError):
                profile.decode_profile(json.dumps(bad))

    def test_diagnostics_cannot_be_passed_through_as_report_fields(self):
        raw = [[name, [1, [4]]] for name in sorted(profile.PHASES)]
        for invalid in [raw[:-1], raw[1:] + [raw[-1]], raw[1:] + [["message", [1, [2]]]]]:
            with self.assertRaises(ValueError):
                profile.decode_profile(json.dumps(invalid))
        with self.assertRaisesRegex(ValueError, "^Missing or invalid MCP timing record$"):
            profile.decode_profile(b"not a timing record")


class ArchivedProfile(unittest.TestCase):
    def test_release_observations_stay_separate_from_the_historical_population(self):
        root = QA / "profiler"
        raw = json.loads((root / "paired.json").read_text(encoding="utf8"))
        results = list(targets(root, raw))
        self.assertEqual({(s, f"{name}.p95") for s, name, *_ in results}, TARGETS)
        for _, _, historical, _, _, _, _, samples, _, over in results:
            self.assertEqual(historical, 24 * samples)
            self.assertLessEqual(over, samples)

    def test_separate_cold_and_warm_counts_and_reject_incomplete_phases(self):
        data = json.loads((QA / "profiler" / "paired.json").read_text(encoding="utf8"))
        n = {(suite, metric): count for suite, metric, count, *_ in table(data)}
        self.assertEqual(n["drive", "first"], 1)
        self.assertEqual(n["handoff", "first"], 4)
        self.assertEqual(n["handoff", "startup.SOCKET"], 4)
        self.assertEqual(n["handoff", "reconnect.SOCKET"], 96)
        self.assertEqual(n["handoff", "start"], 192)
        self.assertEqual(n["handoff", "warm_status"], 720)
        data["prior"]["handoff"]["rust"][0]["TCP"]["count"] -= 1
        with self.assertRaisesRegex(ValueError, "Incomplete phase"):
            list(table(data))


class Pacing(unittest.IsolatedAsyncioTestCase):
    async def test_an_early_timer_wakeup_cannot_shorten_the_gap(self):
        pacer = profile.Pacer()
        with patch.object(profile, "now", side_effect=[0, 29_000_000_000, 29_999_000_000, 30_001_000_000]), \
                patch.object(profile.asyncio, "sleep", new_callable=AsyncMock) as sleep:
            pacer.started()
            await pacer.wait()
            self.assertEqual(sleep.await_count, 2)
            self.assertEqual(pacer.gaps_ns, [30_001_000_000])

    async def test_slow_start_cannot_consume_the_next_launch_gap(self):
        pacer = profile.Pacer()
        with patch.object(profile, "now", side_effect=[10, 40_000_000_000, 41_000_000_000, 70_000_000_000]), \
                patch.object(profile.asyncio, "sleep", new_callable=AsyncMock) as sleep:
            await pacer.wait()
            sleep.assert_not_awaited()
            pacer.started()
            await pacer.wait()
            sleep.assert_awaited_once_with(29)
            self.assertEqual(pacer.gaps_ns, [30_000_000_000])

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
