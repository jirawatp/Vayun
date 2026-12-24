"""The computer-use commit is defined once (scripts/computer-use.ref), and the development setup follows it."""

import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]
REF_FILE = SCRIPTS / "computer-use.ref"
USERS = ("setup-agent.sh", "setup-agent.ps1", "bundle-runtime.sh", "bundle-runtime.ps1")


def ref_values(path: Path = REF_FILE) -> dict[str, str]:
    return dict(line.split("=", 1) for line in path.read_text(encoding="utf-8").splitlines() if line and not line.startswith("#"))


def git(*args: str, cwd: Path) -> str:
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


UNIT = "".join(f"// line {n}\n" for n in range(5)) + "    private var hitRequirement: HitRequirement = .ordinary\n" + \
    "".join(f"// line {n}\n" for n in range(5, 10))


class OneDefinition(unittest.TestCase):
    def test_the_file_names_a_repository_and_a_full_commit(self):
        values = ref_values()
        self.assertEqual(values["repo"], "https://github.com/openJiuwen-ai/computer-use")
        self.assertRegex(values["ref"], r"^[0-9a-f]{40}$")
        self.assertRegex(values["linux_ref"], r"^[0-9a-f]{40}$")

    def test_no_script_carries_its_own_commit_or_repository(self):
        for name in USERS:
            text = (SCRIPTS / name).read_text(encoding="utf-8")
            with self.subTest(name):
                self.assertIn("computer-use.ref", text)
                self.assertIn("computer_use_patches.py", text)
                self.assertIsNone(re.search(r"\b[0-9a-f]{40}\b", text))
                self.assertNotIn("github.com/openJiuwen-ai/computer-use", text)


@unittest.skipIf(os.name == "nt", "setup-agent.sh is the macOS and Linux setup")
class SetupFollowsTheRef(unittest.TestCase):
    """setup-agent.sh against a local stand-in of the computer-use repository; uv and the build are stubs."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cu-ref-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        up = self.tmp / "upstream"
        up.mkdir()
        git("init", "-q", cwd=up)
        git("config", "uploadpack.allowAnySHA1InWant", "true", cwd=up)
        unit = up / "os_adapter/macos/Sources/Control/NativeElementPointerUnit.swift"
        unit.parent.mkdir(parents=True)
        for n in (1, 2):
            (up / "version.txt").write_text(f"{n}\n")
            unit.write_text(UNIT)
            git("add", ".", cwd=up)
            git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", f"v{n}", cwd=up)
            setattr(self, f"v{n}", git("rev-parse", "HEAD", cwd=up))
        self.upstream = up
        self.root = self.tmp / "repo"
        (self.root / "scripts").mkdir(parents=True)
        for name in ("setup-agent.sh", "computer_use_patches.py"):
            shutil.copy(SCRIPTS / name, self.root / "scripts" / name)
        # The stand-in's own patch, the Swift edit the real one makes.
        (self.root / "scripts" / "computer-use-patches").mkdir()
        unit.write_text(UNIT.replace("private var", "var"))
        (self.root / "scripts" / "computer-use-patches" / "0001-swift.patch").write_text(
            "A note, as the real patches have.\n\n" + git("diff", cwd=up) + "\n")
        git("checkout", "-q", "--", ".", cwd=up)
        (self.root / "scripts" / "computer-use.ref").write_text(f"repo={up}\nref={self.v1}\n")
        build = self.root / "bridge" / ".venv" / "bin"
        build.mkdir(parents=True)
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        for stub in (build / "computer-use-build", self.bin / "uv"):
            stub.write_text("#!/bin/sh\nexit 0\n")
            stub.chmod(0o755)
        self.home = self.tmp / "home"
        self.home.mkdir()

    def setup(self, *args: str, extra_env: "dict | None" = None) -> subprocess.CompletedProcess:
        env = {**os.environ, "HOME": str(self.home), "PATH": f"{self.bin}:{os.environ['PATH']}",
               "COMPUTER_USE_PYTHON": "true", **(extra_env or {})}  # the Linux AT-SPI check passes
        return subprocess.run(["bash", str(self.root / "scripts" / "setup-agent.sh"), *args], env=env,
                              capture_output=True, text=True)

    @property
    def default_dir(self) -> Path:
        return self.home / ".vayun" / "computer-use"

    def test_a_new_checkout_is_the_ref(self):
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v1)

    def test_linux_override_is_only_used_on_linux(self):
        (self.root / "scripts" / "computer-use.ref").write_text(
            f"repo={self.upstream}\nref={self.v1}\nlinux_ref={self.v2}\n")
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        expected = self.v2 if sys.platform.startswith("linux") else self.v1
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), expected)

    def test_the_default_checkout_at_another_commit_is_moved_to_the_ref(self):
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(self.default_dir)], check=True)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v1)
        self.assertIn("Moving", r.stdout)

    def test_the_swift_patch_of_an_earlier_setup_does_not_keep_it_from_moving(self):
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(self.default_dir)], check=True)
        unit = self.default_dir / "os_adapter/macos/Sources/Control/NativeElementPointerUnit.swift"
        unit.write_text(unit.read_text().replace("private var", "var"))  # what the Swift patch (and its sed before) does
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v1)

    def test_the_default_checkout_with_changes_of_its_own_is_not_moved(self):
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(self.default_dir)], check=True)
        (self.default_dir / "version.txt").write_text("mine\n")
        r = self.setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("changes of its own", r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)
        self.assertEqual((self.default_dir / "version.txt").read_text(), "mine\n")

    def test_a_checkout_named_by_hand_is_used_as_it_is(self):
        mine = self.tmp / "mine"
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(mine)], check=True)
        r = self.setup(str(mine))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=mine), self.v2)
        self.assertIn("using it as it is", r.stdout)

    # Review of the PR that pinned the commit: changes of the user's own must never be lost, and a
    # checkout named by hand is used as it is.

    def test_a_hand_edit_beside_the_swift_patch_is_kept_and_the_checkout_not_moved(self):
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(self.default_dir)], check=True)
        unit = self.default_dir / "os_adapter/macos/Sources/Control/NativeElementPointerUnit.swift"
        mine = unit.read_text().replace("private var", "var") + "// my own line\n"
        unit.write_text(mine)
        r = self.setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("changes of its own", r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)
        self.assertEqual(unit.read_text(), mine)

    def test_a_hand_edit_of_the_swift_file_alone_is_kept_and_the_checkout_not_moved(self):
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(self.default_dir)], check=True)
        unit = self.default_dir / "os_adapter/macos/Sources/Control/NativeElementPointerUnit.swift"
        mine = unit.read_text() + "// my own line\n"
        unit.write_text(mine)
        r = self.setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)
        self.assertEqual(unit.read_text(), mine)

    def test_a_git_worktree_named_by_hand_is_used_as_it_is(self):
        clone = self.tmp / "clone"
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(clone)], check=True)
        mine = self.tmp / "mine"
        git("worktree", "add", "-q", "--detach", str(mine), self.v2, cwd=clone)
        self.assertTrue((mine / ".git").is_file())
        r = self.setup(str(mine))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=mine), self.v2)
        self.assertIn("using it as it is", r.stdout)

    def test_a_folder_that_is_not_a_checkout_and_not_empty_is_left_alone(self):
        mine = self.tmp / "mine"
        mine.mkdir()
        (mine / "notes.txt").write_text("mine\n")
        r = self.setup(str(mine))
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not a git checkout", r.stderr)
        self.assertEqual(sorted(p.name for p in mine.iterdir()), ["notes.txt"])

    # Second review: a failed first fetch must not leave setup stuck, commits of the user's own
    # must not be left behind, and a relative path means the same folder throughout.

    def point_ref_at(self, commit: str) -> None:
        (self.root / "scripts" / "computer-use.ref").write_text(f"repo={self.upstream}\nref={commit}\n")

    def test_a_first_fetch_that_fails_leaves_nothing_that_stops_the_next_setup(self):
        good = (self.root / "scripts" / "computer-use.ref").read_text()
        (self.root / "scripts" / "computer-use.ref").write_text(f"repo={self.tmp / 'nowhere'}\nref={self.v1}\n")
        self.assertNotEqual(self.setup().returncode, 0)
        (self.root / "scripts" / "computer-use.ref").write_text(good)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v1)

    def commit_in(self, checkout: Path) -> str:
        (checkout / "mine.txt").write_text("mine\n")
        git("add", "mine.txt", cwd=checkout)
        git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "mine", cwd=checkout)
        return git("rev-parse", "HEAD", cwd=checkout)

    def test_a_commit_of_the_users_own_in_the_default_checkout_keeps_it_from_moving(self):
        self.assertEqual(self.setup().returncode, 0)
        mine = self.commit_in(self.default_dir)
        self.point_ref_at(self.v2)
        r = self.setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("commits of its own", r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), mine)

    def test_a_commit_of_the_users_own_on_an_older_clone_keeps_it_from_moving(self):
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(self.default_dir)], check=True)
        mine = self.commit_in(self.default_dir)
        r = self.setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("commits of its own", r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), mine)

    def test_a_default_checkout_made_by_setup_moves_when_the_ref_changes(self):
        self.assertEqual(self.setup().returncode, 0)
        self.point_ref_at(self.v2)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)

    def test_a_default_checkout_an_earlier_setup_made_moves_when_the_ref_changes(self):
        self.assertEqual(self.setup().returncode, 0)
        git("update-ref", "-d", "refs/vayun/setup/head", cwd=self.default_dir)  # as before this mark
        self.point_ref_at(self.v2)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)

    def test_a_relative_folder_is_the_same_folder_for_git_and_for_the_install(self):
        work = self.tmp / "work"
        work.mkdir()
        log = self.tmp / "uv.log"
        (self.bin / "uv").write_text(f'#!/bin/sh\necho "$PWD $*" >> "{log}"\nexit 0\n')
        env = {**os.environ, "HOME": str(self.home), "PATH": f"{self.bin}:{os.environ['PATH']}", "COMPUTER_USE_PYTHON": "true"}
        r = subprocess.run(["bash", str(self.root / "scripts" / "setup-agent.sh"), "cu"], cwd=work, env=env,
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=work / "cu"), self.v1)
        self.assertIn(f"-e {work.resolve() / 'cu'}[agent]", log.read_text())

    def test_a_checkout_that_fails_after_writing_its_files_says_so_and_the_next_setup_goes_on(self):
        hooks = self.tmp / "hooks"
        hooks.mkdir()
        (hooks / "post-checkout").write_text("#!/bin/sh\nexit 1\n")
        (hooks / "post-checkout").chmod(0o755)
        failing = {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "core.hooksPath", "GIT_CONFIG_VALUE_0": str(hooks)}
        r = self.setup(extra_env=failing)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("failed", r.stderr)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v1)


    # The patches in scripts/computer-use-patches: applied by setup, known as setup's own when the checkout moves.

    def unit_text(self, checkout: Path) -> str:
        return (checkout / "os_adapter/macos/Sources/Control/NativeElementPointerUnit.swift").read_text()

    def test_setup_applies_the_patches_and_a_second_setup_finds_them_applied(self):
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("    var hitRequirement", self.unit_text(self.default_dir))
        self.assertIn("0001-swift.patch: applied", r.stdout)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("0001-swift.patch: already applied", r.stdout)

    def test_a_patch_that_does_not_apply_stops_setup_and_is_named(self):
        (self.root / "scripts" / "computer-use-patches" / "0002-broken.patch").write_text(
            "diff --git a/version.txt b/version.txt\n--- a/version.txt\n+++ b/version.txt\n@@ -1 +1 @@\n-9\n+10\n")
        r = self.setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("0002-broken.patch", r.stderr)

    def test_a_checkout_patched_by_setup_moves_when_the_ref_and_the_patches_change(self):
        self.assertEqual(self.setup().returncode, 0)
        # The next Vayun has a new ref and a patch this checkout's setup never saw.
        (self.root / "scripts" / "computer-use-patches" / "0002-version.patch").write_text(
            "diff --git a/version.txt b/version.txt\n--- a/version.txt\n+++ b/version.txt\n@@ -1 +1 @@\n-2\n+2 patched\n"
            "diff --git a/added.txt b/added.txt\nnew file mode 100644\n--- /dev/null\n+++ b/added.txt\n@@ -0,0 +1 @@\n+new\n")
        self.point_ref_at(self.v2)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)
        self.assertEqual((self.default_dir / "version.txt").read_text(), "2 patched\n")
        self.assertEqual((self.default_dir / "added.txt").read_text(), "new\n")
        # And back: the file the patch added does not stop the move, and is gone after it.
        (self.root / "scripts" / "computer-use-patches" / "0002-version.patch").unlink()
        self.point_ref_at(self.v1)
        r = self.setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v1)
        self.assertFalse((self.default_dir / "added.txt").exists())
        self.assertIn("    var hitRequirement", self.unit_text(self.default_dir))


    def test_own_changes_that_cannot_be_told_stop_setup_before_it_moves_anything(self):
        subprocess.run(["git", "clone", "-q", str(self.upstream), str(self.default_dir)], check=True)
        tool = self.root / "scripts" / "computer_use_patches.py"
        tool.write_text("import sys\nsys.exit(2 if sys.argv[1] == 'own-changes' else 0)\n")
        r = self.setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Setup stops", r.stderr)
        self.assertEqual(git("rev-parse", "HEAD", cwd=self.default_dir), self.v2)


if __name__ == "__main__":
    unittest.main()
