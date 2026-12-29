"""The verdicts of qa/phase_rules.py, with made-up numbers only."""

from copy import deepcopy
from itertools import combinations
from pathlib import Path
from random import Random
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "qa"))
import phase_rules as rules

BLOCKS = 5


def report(role, scale=1.0):
    """Every workload of the kit, whose metrics are all a little below or above 100 times the scale."""
    side, workloads = ("reference", "end").index(role), {}
    slots = [slot for slot, which in enumerate(rules.ORDER) if which == side]
    for name, work in rules.WORKLOADS.items():
        runs = []
        for block in range(BLOCKS):
            for slot in slots:
                values = {}
                for metric in work.metrics:
                    kind = rules.METRICS[metric]
                    level = 100 * (1 / scale if kind.higher else scale) + block / 10 + slot / 100
                    values[metric] = [level + n / 1000 for n in range(20)] if kind.kind == "samples" else level
                runs.append(dict(block=block, slot=slot, ok=True, metrics=dict(values, net_remote=0, leftover=0)))
        workloads[name] = dict(session="a" * 32, blocks=BLOCKS, runs=runs,
                               untimed=[dict(ok=True, metrics=dict(net_remote=0, leftover=0))])
    return dict(format=rules.FORMAT, kit="vayun-phase-bench", role=role, label=role, machine=dict(windows_build=26100),
                identity=dict(bytes=1000 if side == 0 else 900, digest=role), protocol=dict(kit="k"),
                workloads=workloads, no_counterpart={}, interrupted=[])


def found(result, workload, metric):
    return {item["statistic"]: item["verdict"] for item in result["rows"]
            if (item["workload"], item["metric"]) == (workload, metric)}


class Interval(unittest.TestCase):
    def test_the_counted_orders_match_every_order_written_out(self):
        for n, m in ((1, 1), (2, 3), (4, 4), (5, 3), (3, 6)):
            counts = [sum(place - i for i, place in enumerate(places)) for places in combinations(range(n + m), n)]
            for u in range(n * m + 1):
                self.assertEqual(rules._below(n, m, u), sum(count <= u for count in counts))

    def test_three_runs_a_build_are_too_few_for_any_statement(self):
        self.assertIsNone(rules.interval([1, 2, 3], [7, 8, 9]))
        self.assertEqual(rules.interval([1, 2, 3, 4], [5, 6, 7, 8]), (1, 7))
        self.assertEqual(rules.judge([1, 2, 3], [0, 0, 0]), (rules.MISSING, None))

    def test_the_interval_misses_the_true_difference_in_at_most_one_case_of_twenty(self):
        random, missed = Random(7), [0, 0]
        for _ in range(3000):
            low, high = rules.interval([random.gauss(100, 9) for _ in range(6)], [random.gauss(103, 9) for _ in range(6)])
            missed[0] += low > 3
            missed[1] += high < 3
        # 2.5% a side is the promise. Six runs a build promise a little more than that.
        self.assertLess(max(missed) / 3000, 0.03)


class Judge(unittest.TestCase):
    def verdict(self, reference, end, **more):
        return rules.judge(reference, end, **more)[0]

    def test_lower_passes_equal_is_no_gain_and_higher_fails(self):
        steady = [100, 101, 102, 103, 104, 105]
        self.assertEqual(self.verdict(steady, [v - 20 for v in steady]), rules.PASS)
        self.assertEqual(self.verdict([3] * 6, [3] * 6), rules.EQUAL)
        self.assertEqual(self.verdict([3] * 6, [2] * 3 + [3] * 3), rules.EQUAL)
        self.assertEqual(self.verdict(steady, [v + 20 for v in steady]), rules.FAIL)
        self.assertEqual(self.verdict([3] * 6, [4] * 6), rules.FAIL)

    def test_a_value_that_cannot_get_better_passes_only_when_every_run_is_there(self):
        self.assertEqual(self.verdict([1] * 6, [1] * 6, least=1), rules.PASS)
        self.assertEqual(self.verdict([2] * 6, [2] * 6, least=1), rules.EQUAL)
        self.assertEqual(self.verdict([1] * 6, [1] * 5 + [2], least=1), rules.INCONCLUSIVE)
        self.assertEqual(self.verdict([1] * 6, [2] * 6, least=1), rules.FAIL)
        self.assertEqual(rules.judge([1] * 3, [1] * 3, least=1), (rules.MISSING, None))

    def test_only_counts_with_a_floor_have_one(self):
        self.assertEqual({name.split("_")[0] for name in rules.LEAST},
                         {"processes", "gpu", "growth", "stale", "labels"})
        self.assertLessEqual(set(rules.LEAST), set(rules.METRICS))
        for name, work in rules.WORKLOADS.items():
            # Only a workload with a connection has a least number of them.
            self.assertEqual(set(work.least), {"net_connections"} & set(work.metrics), name)

    def test_there_is_no_tolerance_for_a_small_but_certain_loss(self):
        self.assertEqual(self.verdict([1000, 1001, 1002, 1003], [1004, 1005, 1006, 1007]), rules.FAIL)

    def test_a_range_that_only_touches_worse_neither_passes_nor_fails(self):
        self.assertEqual(rules.judge([10] * 4, [10, 10, 10, 10.1]), (rules.INCONCLUSIVE, (0, 10.1 - 10)))

    def test_a_better_middle_alone_is_not_enough(self):
        reference, end = [100, 104, 108, 112, 116, 120], [98, 102, 107, 110, 117, 119]
        self.assertEqual(self.verdict(reference, end), rules.INCONCLUSIVE)

    def test_a_build_that_disagrees_with_itself_is_noisy(self):
        self.assertEqual(self.verdict([100, 101, 102, 103, 104, 105], [40, 60, 90, 130, 180, 260]), rules.NOISE)

    def test_noise_cannot_hide_a_certain_difference(self):
        self.assertEqual(self.verdict([10, 20, 30, 40, 50, 60], [200, 300, 400, 500, 600, 700]), rules.FAIL)

    def test_one_odd_run_does_not_decide(self):
        for runs in range(7, 13):
            steady, faster = list(range(100, 100 + runs)), list(range(80, 80 + runs))
            self.assertEqual(self.verdict(steady, [*faster[1:], 900]), rules.PASS, runs)

    def test_with_six_runs_or_fewer_one_odd_run_is_enough_for_doubt(self):
        for runs in range(4, 7):
            steady, faster = list(range(100, 100 + runs)), list(range(80, 80 + runs))
            self.assertEqual(self.verdict(steady, faster), rules.PASS)
            self.assertIn(self.verdict(steady, [*faster[1:], 900]), (rules.INCONCLUSIVE, rules.NOISE), runs)

    def test_more_is_better_for_throughput(self):
        slow, fast = [10, 11, 12, 13, 14], [20, 21, 22, 23, 24]
        self.assertEqual(self.verdict(slow, fast, higher=True), rules.PASS)
        self.assertEqual(self.verdict(fast, slow, higher=True), rules.FAIL)


class Compare(unittest.TestCase):
    def setUp(self):
        self.reference, self.end = report("reference"), report("end", 0.5)

    def compare(self):
        return rules.compare(self.reference, self.end)

    def runs(self, side, workload="mcp-drive"):
        return getattr(self, side)["workloads"][workload]["runs"]

    def test_a_better_build_passes_and_the_open_points_stay_listed(self):
        result = self.compare()
        self.assertEqual({item["verdict"] for item in result["rows"]}, {rules.PASS})
        self.assertEqual(result["verdict"], rules.PASS)
        self.assertIn("Live models", " ".join(result["uncovered"]))
        self.assertEqual(found(result, "mcp-drive", "act_ms"), dict(median="pass", p95="pass"))
        self.assertEqual(found(result, "mcp-drive", "start_cold_ms"), dict(value="pass", worst="pass"))

    def test_one_worse_metric_of_one_workload_fails_whatever_the_others_gain(self):
        for run in self.runs("end"):
            run["metrics"]["handles_idle"] = 101.5
        result = self.compare()
        self.assertEqual(result["verdict"], rules.FAIL)
        self.assertEqual([item["workload"] for item in result["rows"] if item["verdict"] != rules.PASS], ["mcp-drive"])

    def test_a_metric_that_stays_the_same_blocks_unless_it_is_at_its_least(self):
        for side in ("reference", "end"):
            for run in self.runs(side):
                run["metrics"].update(threads_idle=7, processes_idle=1, gpu_idle_percent=0.0)
        result = self.compare()
        self.assertEqual(found(result, "mcp-drive", "threads_idle"), {"value": rules.EQUAL})
        self.assertEqual(found(result, "mcp-drive", "processes_idle"), {"value": rules.PASS})
        self.assertEqual(found(result, "mcp-drive", "gpu_idle_percent"), {"value": rules.PASS})
        self.assertEqual(result["verdict"], "blocked")

    def test_a_package_of_the_same_size_is_no_gain(self):
        for size, verdict in ((999, rules.PASS), (1000, rules.EQUAL), (1001, rules.FAIL)):
            self.end["identity"]["bytes"] = size
            self.assertEqual(found(self.compare(), "installation", "disk_bytes"), {"exact": verdict})

    def test_a_worse_tail_fails_while_the_median_passes(self):
        for run in self.runs("end"):
            run["metrics"]["act_ms"] = [50.0] * 18 + [900.0 + run["block"]] * 2
        self.assertEqual(found(self.compare(), "mcp-drive", "act_ms"), dict(median="pass", p95="fail"))

    def test_the_tail_of_a_start_is_the_worse_run_of_each_block(self):
        for run in self.runs("end"):
            if run["slot"] == 1:
                run["metrics"]["start_cold_ms"] = 400.0 + run["block"]
        verdicts = found(self.compare(), "mcp-drive", "start_cold_ms")
        self.assertEqual(verdicts["worst"], rules.FAIL)
        self.assertNotEqual(verdicts["value"], rules.PASS)

    def test_a_leak_or_a_peak_in_two_runs_of_ten_does_not_pass(self):
        for metric in ("growth_handles", "private_peak"):
            self.end = report("end", 0.5)
            for run in self.runs("end")[2:6:2]:
                run["metrics"][metric] = 5000.0
            verdicts = found(self.compare(), "mcp-drive", metric)
            self.assertEqual(verdicts["value"], rules.PASS)
            self.assertNotEqual(verdicts["worst"], rules.PASS)

    def test_the_worse_run_of_a_block_is_the_slower_start_and_the_lower_throughput(self):
        runs = [dict(block=0, metrics=dict(work_per_s=rate, start_cold_ms=ms)) for rate, ms in ((5, 70), (3, 90))]
        self.assertEqual(rules.series(runs, "work_per_s")["worst"], [3])
        self.assertEqual(rules.series(runs, "start_cold_ms")["worst"], [90])

    def test_an_unavailable_counter_blocks(self):
        self.runs("end")[3]["metrics"]["gpu_memory_peak"] = None
        result = self.compare()
        self.assertEqual(found(result, "mcp-drive", "gpu_memory_peak"), {"": rules.MISSING})
        self.assertEqual(result["verdict"], "blocked")

    def test_a_counter_that_reads_zero_for_a_running_program_blocks(self):
        broken = ("cpu_total_ms", "io_write", "private_stopped", "net_connections", "net_bytes")
        for side in ("reference", "end"):
            for run in self.runs(side):
                run["metrics"].update(dict.fromkeys(broken, 0))
        result = self.compare()
        for metric in broken:
            self.assertEqual(found(result, "mcp-drive", metric), {"": rules.MISSING})

    def test_a_start_below_one_step_of_the_cpu_clock_is_not_a_broken_counter(self):
        for run in self.runs("end"):
            run["metrics"].update(cpu_start_ms=0, cpu_idle_ms=0)
        result = self.compare()
        for metric in ("cpu_start_ms", "cpu_idle_ms"):
            self.assertEqual(found(result, "mcp-drive", metric), {"value": rules.PASS})

    def test_a_workload_nobody_ran_blocks(self):
        for side in (self.reference, self.end):
            del side["workloads"]["desktop-demo"]
        result = self.compare()
        self.assertEqual(found(result, "desktop-demo", "all"), {"": rules.MISSING})
        self.assertEqual(result["verdict"], "blocked")

    def test_a_workload_without_a_counterpart_is_listed_and_not_judged(self):
        for side in (self.reference, self.end):
            del side["workloads"]["driver-pipe"]
            side["no_counterpart"]["driver-pipe"] = "No such command"
        result = self.compare()
        self.assertEqual((result["verdict"], result["no_counterpart"]), (rules.PASS, {"driver-pipe": "No such command"}))

    def test_a_failed_run_of_the_end_build_fails_and_one_of_the_reference_blocks(self):
        self.runs("end")[0].update(ok=False, metrics={})
        self.assertEqual(self.compare()["verdict"], rules.FAIL)
        self.end = report("end", 0.5)
        self.runs("reference")[0].update(ok=False, metrics={})
        result = self.compare()
        self.assertEqual((result["verdict"], found(result, "mcp-drive", "failed_runs")), ("blocked", {"count": "missing"}))

    def test_a_failed_run_still_counts_after_the_kit_was_stopped_and_started_again(self):
        self.reference["interrupted"] = [dict(workload="mcp-drive", runs=2, failed=0)]
        self.end["interrupted"] = [dict(workload="mcp-drive", runs=1, failed=0)]
        result = self.compare()
        self.assertEqual((result["verdict"], result["interrupted"]),
                         (rules.PASS, [dict(workload="mcp-drive", runs=3, failed=[0, 0])]))
        self.end["interrupted"][0]["failed"] = 1
        result = self.compare()
        self.assertEqual((result["verdict"], found(result, "mcp-drive", "failed_runs")), (rules.FAIL, {"count": rules.FAIL}))
        self.assertEqual(found(result, "worker", "failed_runs"), {"count": rules.PASS})

    def test_a_connection_past_this_computer_or_a_process_left_behind_fails(self):
        for key in ("net_remote", "leftover"):
            self.end = report("end", 0.5)
            self.runs("end")[7]["metrics"][key] = 1
            self.assertEqual(found(self.compare(), "mcp-drive", key), {"most": rules.FAIL})
            self.end = report("end", 0.5)  # Only the times of the start before the first block are left out.
            self.end["workloads"]["mcp-drive"]["untimed"][0]["metrics"][key] = 1
            self.assertEqual(found(self.compare(), "mcp-drive", key), {"most": rules.FAIL})
        del self.runs("end")[2]["metrics"]["net_remote"]
        self.assertEqual(found(self.compare(), "mcp-drive", "net_remote"), {"most": rules.MISSING})

    def test_a_larger_installation_fails_by_a_single_byte(self):
        self.end["identity"]["bytes"] = 1001
        self.assertEqual(self.compare()["verdict"], rules.FAIL)

    def test_too_few_blocks_are_missing_evidence(self):
        for side in (self.reference, self.end):
            for entry in side["workloads"].values():
                entry["blocks"], entry["runs"] = 1, entry["runs"][:2]
        self.assertEqual(self.compare()["verdict"], "blocked")
        self.assertEqual(found(self.compare(), "worker", "task_ms"), dict(median="missing", p95="missing"))

    def test_reports_of_two_sessions_computers_kits_or_orders_are_refused(self):
        def session(end):
            end["workloads"]["worker"]["session"] = "b" * 32

        def dropped(end):
            end["workloads"]["worker"]["runs"].pop(4)

        changes = [session, dropped, lambda end: end["machine"].update(windows_build=1),
                   lambda end: end["workloads"]["worker"].update(untimed=[]),
                   lambda end: end["protocol"].update(kit="other"), lambda end: end.update(format=rules.FORMAT + 1),
                   lambda end: end["identity"].update(digest="reference")]
        for change in changes:
            end = deepcopy(self.end)
            change(end)
            with self.assertRaises(rules.NotComparable):
                rules.compare(self.reference, end)
        with self.assertRaises(rules.NotComparable):
            rules.compare(self.end, self.reference)

    def test_a_huge_number_of_blocks_in_a_file_is_refused_before_it_is_counted_out(self):
        for side in (self.reference, self.end):
            side["workloads"]["worker"]["blocks"] = 10**12

        def small(*limits):
            assert max(limits) < 10**6, "Counted out"
            return range(*limits)

        with patch.object(rules, "range", small, create=True):
            with self.assertRaises(rules.NotComparable):
                self.compare()


class Itself(unittest.TestCase):
    """One build in both places."""

    def setUp(self):
        self.pair = report("reference"), report("end")
        for side in self.pair:
            side.update(itself=True)
            side["identity"].update(digest="one", bytes=1000)

    def test_it_never_becomes_a_verdict_however_good_it_looks(self):
        for run in self.pair[1]["workloads"]["worker"]["runs"]:
            run["metrics"]["handles_idle"] = 1.0
        result = rules.compare(*self.pair)
        self.assertEqual(result["verdict"], "itself")
        apart = {item["metric"] for item in rules.noise(result) if item["apart"]}
        self.assertEqual(apart, {"handles_idle"})

    def test_the_noise_is_the_far_end_of_the_range(self):
        for at, side in enumerate(self.pair):
            for run in side["workloads"]["worker"]["runs"]:
                run["metrics"].update(threads_idle=7, handles_idle=100 + (-3 if run["block"] % 2 else 5) * (at or -1))
        noise = {(item["workload"], item["metric"]): item for item in rules.noise(rules.compare(*self.pair))}
        self.assertEqual(noise["worker", "threads_idle"], dict(workload="worker", metric="threads_idle", statistic="value",
                                                               value=7, off=0, apart=False))
        self.assertEqual(noise["worker", "handles_idle"]["off"], 10)

    def test_it_is_refused_for_two_builds_and_two_equal_builds_without_it(self):
        self.pair[1]["identity"]["digest"] = "other"
        with self.assertRaises(rules.NotComparable):
            rules.compare(*self.pair)
        self.pair[1]["identity"]["digest"] = "one"
        self.pair[1]["itself"] = False
        with self.assertRaises(rules.NotComparable):
            rules.compare(*self.pair)


class Summary(unittest.TestCase):
    def lines(self, **metrics):
        reference, end = report("reference"), report("end", 0.5)
        for side in (reference, end):
            for run in side["workloads"]["mcp-drive"]["runs"]:
                run["metrics"].update({name: values[side is end] for name, values in metrics.items()})
        return {(line["metric"], line["workload"]): line for line in rules.summary(rules.compare(reference, end))}

    def test_every_metric_answers_one_point_of_the_owner(self):
        listed = [name for names in rules.TOPICS.values() for name in names]
        self.assertEqual(len(set(listed)), len(listed))
        self.assertEqual(set(rules.METRICS) | set(rules.OTHER_ROWS), set(listed) | {"all"})

    def test_each_metric_of_each_workload_is_one_line_with_a_plain_answer(self):
        lines = self.lines(handles_idle=(100, 130), threads_idle=(7, 7), processes_idle=(1, 1), net_connections=(1, 1),
                           gpu_memory_idle=(5, None))
        counted = sum(len(work.metrics) + 3 for work in rules.WORKLOADS.values()) + 1
        self.assertEqual(len(lines), counted)
        answers = {name: lines[name, "mcp-drive"]["answer"] for name in (
            "act_ms", "handles_idle", "threads_idle", "processes_idle", "net_connections", "gpu_memory_idle", "leftover")}
        self.assertEqual(answers, dict(act_ms="yes", handles_idle="NO, WORSE", threads_idle="no, the same",
                                       processes_idle="cannot get better", net_connections="cannot get better",
                                       gpu_memory_idle="not measured", leftover="zero"))
        self.assertEqual(lines["disk_bytes", "installation"]["reference"], [1000])

    def test_a_metric_is_as_good_as_its_worse_statistic(self):
        lines = self.lines(act_ms=([100.0] * 20, [50.0] * 18 + [900.0] * 2))
        self.assertEqual((lines["act_ms", "mcp-drive"]["answer"], len(lines["act_ms", "mcp-drive"]["end"])), ("NO, WORSE", 2))

    def test_a_workload_that_did_not_run_is_a_line_too(self):
        reference, end = report("reference"), report("end", 0.5)
        for side in (reference, end):
            del side["workloads"]["worker"]
        line = [line for line in rules.summary(rules.compare(reference, end)) if line["workload"] == "worker"]
        self.assertEqual([(item["topic"], item["answer"]) for item in line], [("Not run", "not measured")])

    def test_the_files_of_both_packages_stand_side_by_side(self):
        reference, end = report("reference"), report("end", 0.5)
        reference["package"] = dict(largest=[["vayun.exe", 90], ["python.exe", 40]], others=[2, 5])
        end["package"] = dict(largest=[["vayun.exe", 70], ["new.dll", 60]], others=[0, 0])
        self.assertEqual(rules.compare(reference, end)["package"], dict(
            files=[["vayun.exe", 90, 70], ["new.dll", None, 60], ["python.exe", 40, None]], others=[[2, 5], [0, 0]]))


class Private(unittest.TestCase):
    def test_a_report_takes_numbers_and_short_plain_words_only(self):
        rules.check_private(dict(label="end-1", stage="cancel, stop and reconnect", values=[1, 2.5, None, True]))
        for text in (r"C:\Users\someone", "/home/someone", "someone@example.com", "http:", "x" * 121, "two\nlines"):
            with self.assertRaises(ValueError) as refused:
                rules.check_private([dict(error=text)])
            self.assertNotIn(text, str(refused.exception))

    def test_the_names_of_the_person_and_the_computer_are_refused(self):
        for text in ("Somchai", "run of somchai"):
            with self.assertRaises(ValueError):
                rules.check_private({text: 1}, ["SOMCHAI", ""])
        for text in ("somchai-build", "old.somchai", "build-pc-7"):
            with self.assertRaises(ValueError):
                rules.check_private(text, ["somchai", "PC-7"])
        rules.check_private("somchairs", ["somchai"])

    def test_an_account_with_the_name_of_a_kits_word_can_still_measure(self):
        rules.check_private(dict(role="end", kit="vayun-phase-bench", stage="cold start"), ["end", "vayun", "start"])

    def test_a_number_that_is_none_is_refused(self):
        with self.assertRaises(ValueError):
            rules.check_private([float("nan")])


if __name__ == "__main__":
    unittest.main()
