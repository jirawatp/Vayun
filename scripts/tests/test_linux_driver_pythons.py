"""scripts/linux_driver_pythons.py: one driver folder for several system Python versions, the guard it gets, and
the .deb dependency built from the same list."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import linux_driver_pythons as ldp  # noqa: E402

UPSTREAM_MAIN = (
    "import sys\nimport sysconfig\n\nif (\n    sys.version_info[:2] != (3, 12)\n"
    "    or bool(sysconfig.get_config_var('Py_GIL_DISABLED')) != False\n"
    "    or sysconfig.get_config_var('SOABI') != 'cpython-312-x86_64-linux-gnu'\n):\n"
    "    raise SystemExit('Desktop Python changed. Rebuild the Computer Use wheel without the pip cache.')\n\n"
    + ldp.UPSTREAM_ENTRY
)


def write(root: Path, files: dict[str, bytes]) -> None:
    for name, data in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_bytes(data)


def pillow(version: str) -> dict[str, bytes]:
    """The parts of a Pillow wheel that matter here: shared code and libraries, and the version's own modules."""
    return {
        "PIL/__init__.py": b"shared", "pillow.libs/libjpeg-1.so.62": b"libjpeg",
        f"PIL/_imaging.cpython-{version}-x86_64-linux-gnu.so": f"imaging {version}".encode(),
        "pillow-11.3.0.dist-info/WHEEL": f"Tag: cp{version}".encode(), "Xlib/__init__.py": b"xlib",
    }


class Merge(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.driver, self.extra = self.tmp / "driver", self.tmp / "extra"
        write(self.driver, pillow("312"))

    def test_adds_the_versions_compiled_modules_beside_the_others(self):
        write(self.extra, pillow("313"))
        added = ldp.merge(self.driver, self.extra, (3, 13))
        self.assertEqual(added, ["PIL/_imaging.cpython-313-x86_64-linux-gnu.so"])
        self.assertEqual((self.driver / "PIL/_imaging.cpython-312-x86_64-linux-gnu.so").read_bytes(), b"imaging 312")
        self.assertEqual((self.driver / "pillow-11.3.0.dist-info/WHEEL").read_bytes(), b"Tag: cp312")

    def test_refuses_when_anything_else_differs(self):
        write(self.extra, {**pillow("313"), "pillow.libs/libjpeg-1.so.62": b"another libjpeg"})
        with self.assertRaises(SystemExit) as raised:
            ldp.merge(self.driver, self.extra, (3, 13))
        self.assertIn("pillow.libs/libjpeg-1.so.62", str(raised.exception))

    def test_refuses_a_file_the_build_machine_did_not_get(self):
        write(self.extra, {**pillow("313"), "PIL/new.py": b"only for 3.13"})
        with self.assertRaises(SystemExit):
            ldp.merge(self.driver, self.extra, (3, 13))

    def test_refuses_when_no_compiled_modules_came(self):
        files = pillow("313")
        del files["PIL/_imaging.cpython-313-x86_64-linux-gnu.so"]
        write(self.extra, files)
        with self.assertRaises(SystemExit):
            ldp.merge(self.driver, self.extra, (3, 13))


class Stage(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.runtime = self.tmp / "runtime"
        self.driver = self.runtime / "lib/python3.12/site-packages" / ldp.DRIVER
        write(self.driver, pillow("312"))

    def stage(self):
        def install(_python, _native, target, version):
            write(target, pillow(f"{version[0]}{version[1]}"))

        with mock.patch.object(ldp, "pip_install", side_effect=install) as pip:
            ldp.stage(self.runtime, self.tmp / "computer-use")
        return [call.args[3] for call in pip.call_args_list]

    def test_stages_every_other_version_and_replaces_the_single_version_check(self):
        (self.driver / "__main__.py").write_text(UPSTREAM_MAIN, encoding="utf-8")
        self.assertEqual(self.stage(), [v for v in ldp.VERSIONS if v != (3, 12)])
        for major, minor in ldp.VERSIONS:
            self.assertTrue((self.driver / f"PIL/_imaging.cpython-{major}{minor}-x86_64-linux-gnu.so").is_file())
        main = (self.driver / "__main__.py").read_text(encoding="utf-8")
        self.assertNotIn("version_info", main)
        self.assertTrue(main.startswith("# Written by Vayun") and f"import {ldp.GUARD}" in main)
        self.assertTrue((self.driver / f"{ldp.GUARD}.py").is_file())

    def test_refuses_a_main_computer_use_no_longer_writes(self):
        (self.driver / "__main__.py").write_text("from computer_use_linux.app import run\nrun()\n", encoding="utf-8")
        with self.assertRaises(SystemExit):
            self.stage()


class Guard(unittest.TestCase):
    def run_guard(self, versions):
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "guard.py").write_text(ldp.guard_source(versions), encoding="utf-8")
            return subprocess.run([sys.executable, "-I", str(Path(folder) / "guard.py")], capture_output=True,
                                  text=True)

    @unittest.skipIf(sys.platform == "win32", "the driver is Linux's: the guard refuses Windows' ABI tag, as it should")
    def test_passes_on_a_listed_version(self):
        self.assertEqual(self.run_guard((sys.version_info[:2],)).returncode, 0)

    def test_says_which_versions_it_needs_on_another(self):
        result = self.run_guard(((3, 1), (3, 2)))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("system python3 3.1 to 3.2", result.stderr)
        self.assertIn("this is cpython %d.%d" % sys.version_info[:2], result.stderr)


class Depends(unittest.TestCase):
    def test_the_deb_asks_for_the_staged_range(self):
        self.assertEqual(ldp.depends(((3, 11), (3, 12), (3, 13), (3, 14))),
                         '"python3 (>= 3.11)", "python3 (<< 3.15)"')

    def test_build_linux_takes_it_from_the_script(self):
        build = (SCRIPTS / "build-linux.sh").read_text(encoding="utf-8")
        self.assertIn('depends="$(python3 scripts/linux_driver_pythons.py depends)"', build)
        self.assertIn('linux_driver_pythons.py" stage', (SCRIPTS / "bundle-runtime.sh").read_text(encoding="utf-8"))

    def test_versions_are_consecutive_and_start_where_computer_use_does(self):
        self.assertEqual(ldp.VERSIONS[0], (3, 11))
        self.assertEqual(list(ldp.VERSIONS), [(3, minor) for minor in range(11, 11 + len(ldp.VERSIONS))])


if __name__ == "__main__":
    unittest.main()
