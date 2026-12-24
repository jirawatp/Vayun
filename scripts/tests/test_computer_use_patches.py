"""scripts/computer_use_patches.py: the driver patches apply the same way everywhere, and never silently fail."""

import contextlib
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import computer_use_patches as cup  # noqa: E402

REFS = dict(line.split("=", 1) for line in (SCRIPTS / "computer-use.ref").read_text(encoding="utf-8").splitlines()
            if line and not line.startswith("#"))
# Set by the tests workflow's driver-patches job to a checkout of the pinned commit.
PINNED = os.environ.get("OPENSKYDIVE_CU_CHECKOUT")


def write(path: Path, text: str) -> None:
    """LF as written: write_text would make CRLF on Windows, and the stand-in's files are LF, as the driver's are."""
    path.write_bytes(text.encode())


def git(*args: str, cwd: Path) -> str:
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


class TheRealPatches(unittest.TestCase):
    def test_each_platform_selects_its_shipped_driver(self):
        for platform, key in (("win32", "ref"), ("darwin", "ref"), ("linux", "linux_ref")):
            with self.subTest(platform):
                self.assertEqual(cup.driver_ref(platform), REFS[key])

    def test_the_driver_includes_the_worker_cleanup_patch(self):
        # The bridge requires its leftover.py marker before opening a real connection.
        self.assertIn("0003-end-what-a-call-leaves-running.patch", [p.name for p in cup.patches()])

    @unittest.skipUnless(PINNED, "needs OPENSKYDIVE_CU_CHECKOUT, a checkout of the pinned commit (CI's driver-patches)")
    def test_the_patched_driver_never_creates_a_session_journal(self):
        import json
        import runpy
        from types import SimpleNamespace
        from unittest.mock import patch

        # Exercise the driver's real journal without installing or starting the desktop SDK.
        sdk = {"computer_use.diagnostics": SimpleNamespace(SDK_VERSION="test"), "computer_use.json": json}
        checkout = Path(PINNED)
        with cup.Checkout(checkout) as c, patch.dict(sys.modules, sdk):
            c.apply()
            try:
                module = runpy.run_path(str(checkout / "interface_adapter/mcp/diagnostics.py"))
            finally:
                c.restore()
        for source in ("default", "environment", "argument"):
            with self.subTest(source), tempfile.TemporaryDirectory() as tmp:
                with patch.dict(os.environ), patch.object(Path, "home", return_value=Path(tmp)):
                    os.environ.pop("COMPUTER_USE_LOG_DIR", None)
                    if source == "environment":
                        os.environ["COMPUTER_USE_LOG_DIR"] = str(Path(tmp) / "configured")
                    directory = Path(tmp) / "explicit" if source == "argument" else None
                    journal = module["Journal"](directory, allow_global_input=False)
                    journal.record(dict(kind="execution_start", code="print('sample')"))
                    journal.record_pipeline("{}\n", 3)
                    journal.record_observation(b'{}', b'{"text":"sample"}')
                    journal.record(dict(kind="execution_end"))
                    metadata = journal.metadata()
                    self.assertEqual(list(Path(tmp).iterdir()), [])
                    self.assertEqual(metadata, {})
        # IPC still uses the same module to encode data for the worker.
        event = dict(kind="pipeline", phase="start")
        self.assertEqual(json.loads(module["dumps"](event)), event)

    def test_each_patch_says_what_it_is_for_and_when_it_goes(self):
        for patch in cup.patches():
            note = patch.read_text(encoding="utf-8").split("diff --git", 1)[0]
            with self.subTest(patch.name):
                for field in ("What:", "Default behaviour changed:", "Driver commit:", "Upstream:", "Remove when:"):
                    self.assertIn(field, note)
                for key in ("ref", "linux_ref"):
                    self.assertIn(REFS[key], note, "regenerate the patch when a driver pin moves")
                self.assertRegex(patch.name, r"^\d{4}-[a-z0-9.-]+\.patch$")

    def test_the_patches_have_unix_line_ends(self):
        # git apply reads the patch as it is: a CRLF patch would not match the driver's LF files.
        for patch in cup.patches():
            with self.subTest(patch.name):
                self.assertNotIn(b"\r\n", patch.read_bytes())

    @unittest.skipUnless(PINNED, "needs OPENSKYDIVE_CU_CHECKOUT, a checkout of the pinned commit (CI's driver-patches)")
    def test_every_patch_applies_to_the_pinned_commit(self):
        checkout = Path(PINNED)
        self.assertEqual(git("rev-parse", "HEAD", cwd=checkout), cup.driver_ref())
        with cup.Checkout(checkout) as c:
            self.assertEqual(c.apply(), [f"{p.name}: applied" for p in cup.patches()])
            self.assertEqual(c.apply(), [f"{p.name}: already applied" for p in cup.patches()])
            self.assertFalse(c.own_changes())
            c.restore()
        self.assertEqual(git("status", "--porcelain", cwd=checkout), "")

    @unittest.skipUnless(PINNED, "needs OPENSKYDIVE_CU_CHECKOUT, a checkout of the pinned commit (CI's driver-patches)")
    def test_the_patched_driver_passes_the_desktops_application_directories(self):
        # 0005: without these the MCP server's Gio app list misses snap and Flatpak apps (Ubuntu's Firefox).
        import ast

        xdg = {"XDG_DATA_HOME", "XDG_DATA_DIRS", "XDG_CONFIG_HOME", "XDG_CONFIG_DIRS", "XDG_CURRENT_DESKTOP"}

        def desktop_env(source: str) -> set:
            for node in ast.parse(source).body:
                if isinstance(node, ast.Assign) and [getattr(t, "id", None) for t in node.targets] == ["_DESKTOP_ENV"]:
                    return set(ast.literal_eval(node.value))
            self.fail("computer_use_agent/connection.py has no _DESKTOP_ENV")

        checkout = Path(PINNED)
        connection = checkout / "computer_use_agent" / "connection.py"
        before = desktop_env(connection.read_text(encoding="utf-8"))
        self.assertFalse(xdg & before, "the pinned commit passes them already: delete 0005")
        with cup.Checkout(checkout) as c:
            c.apply()
            after = desktop_env(connection.read_text(encoding="utf-8"))
            c.restore()
        self.assertEqual(after - before, xdg, "0005 adds exactly these, and drops nothing")
        self.assertLessEqual(before, after)


class Mechanism(unittest.TestCase):
    """Against a small stand-in repository and patches of its own."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cu-patches-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.repo = self.tmp / "cu"
        self.repo.mkdir()
        git("init", "-q", cwd=self.repo)
        git("config", "core.autocrlf", "false", cwd=self.repo)
        write(self.repo / "a.py", "".join(f"line {n}\n" for n in range(10)))
        git("add", ".", cwd=self.repo)
        git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "one", cwd=self.repo)
        self.patches = self.tmp / "patches"
        self.patches.mkdir()
        self.addCleanup(setattr, cup, "PATCHES", cup.PATCHES)
        cup.PATCHES = self.patches

    def add_patch(self, name: str, edit) -> None:
        """A patch made by editing a.py from HEAD, with a note above it as the real ones have."""
        before = (self.repo / "a.py").read_text()
        edit(self.repo)
        diff = git("diff", cwd=self.repo) + "\n"
        added = git("ls-files", "--others", "--exclude-standard", cwd=self.repo).splitlines()
        if added:
            git("add", "-N", *added, cwd=self.repo)
            diff = git("diff", cwd=self.repo) + "\n"
            git("reset", "-q", cwd=self.repo)
            for name_ in added:
                (self.repo / name_).unlink()
        write(self.repo / "a.py", before)
        write(self.patches / name, "What: a test.\n\n" + diff)

    def run_apply(self) -> list:
        with cup.Checkout(self.repo) as c:
            return c.apply()

    def own_changes(self) -> bool:
        with cup.Checkout(self.repo) as c:
            return c.own_changes()

    def replace_in(self, old: str, new: str):
        def edit(repo: Path) -> None:
            p = repo / "a.py"
            write(p, p.read_text().replace(old, new))
        return edit

    def test_patches_apply_in_name_order_and_again_as_already_applied(self):
        self.add_patch("0002-b.patch", self.replace_in("line 8\n", "line eight\n"))
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        self.assertEqual(self.run_apply(), ["0001-a.patch: applied", "0002-b.patch: applied"])
        self.assertIn("line one\n", (self.repo / "a.py").read_text())
        self.assertIn("line eight\n", (self.repo / "a.py").read_text())
        self.assertEqual(self.run_apply(), ["0001-a.patch: already applied", "0002-b.patch: already applied"])
        self.assertFalse(self.own_changes())

    def test_a_patch_that_does_not_apply_is_named_with_gits_reason(self):
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        write(self.repo / "a.py", (self.repo / "a.py").read_text().replace("line 1\n", "line uno\n"))
        git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "upstream changed it", cwd=self.repo)
        with self.assertRaisesRegex(cup.PatchError, r"0001-a\.patch does not apply to computer-use [0-9a-f]+: .*a\.py"):
            self.run_apply()
        self.assertEqual(git("status", "--porcelain", cwd=self.repo), "", "nothing is half-applied")

    def test_a_patch_upstream_already_has_says_to_delete_it(self):
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        write(self.repo / "a.py", (self.repo / "a.py").read_text().replace("line 1\n", "line one\n"))
        git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "upstream took it", cwd=self.repo)
        with self.assertRaisesRegex(cup.PatchError, r"0001-a\.patch is already in computer-use [0-9a-f]{7}: upstream "
                                                    r"has this change\. Delete the patch"):
            self.run_apply()

    def test_a_patch_made_for_another_commit_says_so(self):
        first = git("rev-parse", "HEAD", cwd=self.repo)
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        patch = self.patches / "0001-a.patch"
        write(patch, f"Driver commit: {first}\n" + patch.read_text())
        write(self.repo / "a.py", (self.repo / "a.py").read_text().replace("line 1\n", "line(1)\n"))
        git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "upstream changed it", cwd=self.repo)
        with self.assertRaisesRegex(cup.PatchError, rf"(?s)0001-a\.patch was made for computer-use {first[:7]}, not "
                                                    r"computer-use [0-9a-f]{7}.*delete the patch; otherwise make it"):
            self.run_apply()

    def test_the_command_line_fails_with_the_patch_name(self):
        write(self.patches / "0001-bad.patch",
            "diff --git a/a.py b/a.py\n--- a/a.py\n+++ b/a.py\n@@ -1 +1 @@\n-nothing like this\n+x\n")
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(cup.main(["computer_use_patches.py", "apply", str(self.repo)]), 1)
        self.assertIn("Patching computer-use failed. The patch 0001-bad.patch does not apply", err.getvalue())

    def test_edits_of_the_users_own_are_told_from_the_patches(self):
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        self.run_apply()
        self.assertFalse(self.own_changes())
        p = self.repo / "a.py"
        write(p, p.read_text() + "mine\n")
        self.assertTrue(self.own_changes())
        with cup.Checkout(self.repo) as c, self.assertRaises(cup.PatchError):
            c.restore()
        self.assertIn("mine\n", p.read_text())

    def test_a_staged_change_is_the_users_own(self):
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        self.run_apply()
        git("add", "a.py", cwd=self.repo)
        self.assertTrue(self.own_changes())

    def test_a_checkout_with_edits_of_its_own_gets_the_patches_beside_them(self):
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        p = self.repo / "a.py"
        write(p, p.read_text() + "mine\n")
        self.assertEqual(self.run_apply(), ["0001-a.patch: applied"])
        self.assertEqual(self.run_apply(), ["0001-a.patch: already applied"])
        self.assertTrue(p.read_text().endswith("mine\n"))
        self.assertIn("line one\n", p.read_text())

    def test_patches_that_changed_since_the_last_setup_are_undone_and_applied_anew(self):
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        self.run_apply()
        patched = (self.repo / "a.py").read_text()
        git("checkout", "-q", "--", ".", cwd=self.repo)
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line ONE\n"))  # the next openSkydive's patch
        write(self.repo / "a.py", patched)
        self.assertFalse(self.own_changes())
        self.assertEqual(self.run_apply(), ["0001-a.patch: applied"])
        self.assertIn("line ONE\n", (self.repo / "a.py").read_text())
        self.assertNotIn("line one\n", (self.repo / "a.py").read_text())

    def test_a_file_a_patch_adds_is_removed_by_restore(self):
        def add(repo: Path) -> None:
            write(repo / "new.py", "new\n")
        self.add_patch("0001-new.patch", add)
        self.assertEqual(self.run_apply(), ["0001-new.patch: applied"])
        self.assertEqual((self.repo / "new.py").read_text(), "new\n")
        self.assertEqual(self.run_apply(), ["0001-new.patch: already applied"])
        with cup.Checkout(self.repo) as c:
            c.restore()
        self.assertFalse((self.repo / "new.py").exists())
        self.assertEqual(git("status", "--porcelain", cwd=self.repo), "")

    def test_a_patch_file_with_crlf_line_ends_still_applies(self):
        # As an openSkydive checkout without .gitattributes' eol=lf would leave it on Windows.
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        patch = self.patches / "0001-a.patch"
        patch.write_bytes(patch.read_bytes().replace(b"\n", b"\r\n"))
        self.assertEqual(self.run_apply(), ["0001-a.patch: applied"])
        self.assertEqual(self.run_apply(), ["0001-a.patch: already applied"])

    def test_a_file_of_the_users_own_where_a_patch_once_added_one_is_kept(self):
        # Review of #156: restore removed whatever was at a path an earlier patch added.
        def add(repo: Path) -> None:
            write(repo / "new.py", "new\n")
        self.add_patch("0001-new.patch", add)
        self.run_apply()
        with cup.Checkout(self.repo) as c:
            c.restore()
        (self.patches / "0001-new.patch").unlink()  # the next openSkydive has no such patch
        write(self.repo / "new.py", "mine\n")
        with cup.Checkout(self.repo) as c, self.assertRaisesRegex(cup.PatchError, "user's own"):
            c.restore()
        self.assertEqual((self.repo / "new.py").read_text(), "mine\n")

    def test_a_patch_file_as_another_known_tree_has_it_is_still_the_patches(self):
        # Review of #162: the recorded tree may be older than the checkout. The file is the patch's if any known tree
        # has it so, and restore goes on rather than stopping at the first tree that differs.
        def add(text):
            def edit(repo: Path) -> None:
                write(repo / "new.py", text)
            return edit
        self.add_patch("0001-new.patch", add("old\n"))
        self.run_apply()
        old_tree = git("rev-parse", cup.PATCHED_REF, cwd=self.repo)
        with cup.Checkout(self.repo) as c:
            c.restore()
        (self.patches / "0001-new.patch").unlink()
        self.add_patch("0001-new.patch", add("new\n"))
        self.run_apply()
        git("update-ref", cup.PATCHED_REF, old_tree, cwd=self.repo)  # the record says new.py is "old"; it is "new"
        with cup.Checkout(self.repo) as c:
            c.restore()
        self.assertFalse((self.repo / "new.py").exists())
        self.assertEqual(git("status", "--porcelain", cwd=self.repo), "")

    def test_own_changes_that_cannot_be_told_exit_2(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(cup.main(["computer_use_patches.py", "own-changes", str(self.tmp / "not-a-checkout")]), 2)
        self.assertIn("Could not tell", err.getvalue())

    def test_gits_variables_from_the_caller_do_not_point_it_elsewhere(self):
        other = self.tmp / "other"
        other.mkdir()
        git("init", "-q", cwd=other)
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        saved = {k: os.environ.get(k) for k in ("GIT_DIR", "GIT_WORK_TREE")}
        os.environ["GIT_DIR"], os.environ["GIT_WORK_TREE"] = str(other / ".git"), str(other)
        try:
            self.assertEqual(self.run_apply(), ["0001-a.patch: applied"])
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        self.assertIn("line one\n", (self.repo / "a.py").read_text())

    def test_a_crlf_checkout_is_patched_like_any_other(self):
        # Git for Windows checks out with core.autocrlf=true by default.
        self.add_patch("0001-a.patch", self.replace_in("line 1\n", "line one\n"))
        crlf = self.tmp / "crlf"
        subprocess.run(["git", "-c", "core.autocrlf=true", "clone", "-q", str(self.repo), str(crlf)], check=True)
        git("config", "core.autocrlf", "true", cwd=crlf)
        self.assertIn(b"\r\n", (crlf / "a.py").read_bytes())
        with cup.Checkout(crlf) as c:
            self.assertEqual(c.apply(), ["0001-a.patch: applied"])
            self.assertEqual(c.apply(), ["0001-a.patch: already applied"])
            self.assertFalse(c.own_changes())
        text = (crlf / "a.py").read_bytes()
        self.assertIn(b"line one\r\n", text)
        self.assertIsNone(re.search(rb"[^\r]\n", text), "line ends stay CRLF")
        with cup.Checkout(crlf) as c:
            c.restore()
        self.assertEqual(git("status", "--porcelain", cwd=crlf), "")


if __name__ == "__main__":
    unittest.main()
