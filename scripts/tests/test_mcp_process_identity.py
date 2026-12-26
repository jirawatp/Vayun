"""Synthetic Windows process trees. No process enumeration or live clients."""

import unittest

from qa.bench_mcp_handoff import _family


class ProcessIdentity(unittest.TestCase):
    def test_previous_owner_of_reused_pid_cannot_add_a_fifth_process(self):
        # PID 9 outlived the old PID 1. Even 9's newer child belongs to that old tree.
        processes = {pid: (0, 1) for pid in (1, 2, 3, 4)}
        processes.update({9: (1, 1), 10: (9, 1)})
        created = {1: 100, 2: 101, 3: 102, 4: 103, 9: 50, 10: 115}
        self.assertEqual(_family(iter([1, 2, 3, 4]), processes, created.__getitem__), {1, 2, 3, 4})

    def test_after_exit_birth_time_excludes_older_tree_but_keeps_new_orphans(self):
        processes = {9: (1, 1), 10: (9, 1), 11: (1, 1)}
        created = {9: 50, 10: 115, 11: 110}
        self.assertEqual(_family({1: 100}, processes, created.__getitem__), {11})

    def test_reusing_a_tracked_pid_during_cleanup_invalidates_measurement(self):
        with self.assertRaises(ValueError):
            _family({1: 100}, {1: (0, 1)}, lambda _: 200)

    def test_every_generation_is_checked_and_equal_times_are_kept(self):
        processes = {1: (0, 1), 2: (1, 1), 3: (2, 1), 4: (2, 1), 5: (4, 1)}
        created = {1: 10, 2: 20, 3: 15, 4: 20, 5: 25}
        self.assertEqual(_family([1], processes, created.__getitem__), {1, 2, 4, 5})

    def test_dead_root_still_finds_live_orphans_at_teardown(self):
        processes = {2: (1, 1), 3: (2, 1), 4: (0, 1)}
        created = {2: 50, 3: 60}
        self.assertEqual(_family([1], processes, created.__getitem__), {2, 3})

    def test_a_tracked_pid_is_never_excluded_by_its_parent(self):
        processes = {1: (0, 1), 2: (1, 1)}
        created = {1: 50, 2: 10}
        self.assertEqual(_family([1, 2], processes, created.__getitem__), {1, 2})

    def test_inaccessible_creation_time_invalidates_the_sample(self):
        def created(pid):
            if pid == 2:
                raise PermissionError
            return 10

        with self.assertRaises(PermissionError):
            _family([1], {1: (0, 1), 2: (1, 1)}, created)
