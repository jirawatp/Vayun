"""Synthetic process counts only. No children or desktop."""

from unittest import IsolatedAsyncioTestCase
from unittest.mock import Mock

from qa.bench_private_drive import JobMismatch, LaunchAudit, reject_failed_report


class LaunchAuditTest(IsolatedAsyncioTestCase):
    async def test_strict_trace_has_no_diagnostic(self):
        audit = LaunchAudit(Mock(side_effect=[(3, 3, 0), (3, 3, 0), (3, 1, 0)]))
        for phase in ("cold", "warm", "closed"):
            await audit.check(phase, 1)
        self.assertEqual(audit.report(), {})
        reject_failed_report(audit.report())

    async def test_early_exits_always_fail_even_if_console_also_exits(self):
        audit = LaunchAudit(Mock(side_effect=[(5, 3, 0), (5, 3, 0), (5, 2, 0), (5, 1, 0)]))
        for phase in ("cold", "warm", "closed"):
            await audit.check(phase, 1)
        report = audit.report()
        self.assertEqual(report["process_check"], "failed")
        self.assertEqual(report["unexpected_launches"]["closed"]["active"], 1)
        with self.assertRaises(SystemExit):
            reject_failed_report(report)

    async def test_new_process_or_kill_aborts_without_a_report(self):
        for cold, warm in [
            ((3, 3, 0), (4, 3, 0)),
            ((5, 3, 0), (6, 3, 0)),
            ((5, 3, 0), (5, 3, 1)),
            ((5, 3, 0), (5, 4, 0)),
            ((5, 3, 0), (5, 2, 0)),
        ]:
            audit = LaunchAudit(Mock(side_effect=[cold, warm]))
            await audit.check("cold", 1)
            with self.assertRaises(JobMismatch):
                await audit.check("warm", 1)

    async def test_unexpected_survivor_blocks_report(self):
        audit = LaunchAudit(Mock(side_effect=[(5, 2, 0), (5, 2, 0), (5, 2, 0)]))
        for phase in ("cold", "warm"):
            await audit.check(phase, 0)
        with self.assertRaises(JobMismatch):
            await audit.check("closed", 0)
