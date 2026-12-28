"""Static and mocked portable QA only. No Windows process or desktop is required."""

import io
import json
import os
from pathlib import Path
import shutil
from struct import pack_into
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from qa import check_windows_demo as demo


def sample_pe(marker: bytes = demo.MARKER, *, kind=0x40000040, flags=0x22, machine=0x8664) -> bytes:
    """An inert PE32+ header with one mapped data section, shared with the offline QA tests."""
    data = bytearray(1024)
    data[:2] = b"MZ"
    pe = 128
    pack_into("<I", data, 60, pe)
    pack_into("<4sHH12xHH", data, pe, b"PE\0\0", machine, 1, 240, flags)
    optional = pe + 24
    pack_into("<H", data, optional, 0x20B)
    pack_into("<II", data, optional + 56, 8192, 512)
    pack_into("<8sIIII12xI", data, optional + 240, b".rdata", 256, 4096, 512, 512, kind)
    data[512:512 + len(marker)] = marker
    return bytes(data)


RESULT = {"demo": "VAYUN_PORTABLE_RUST_DEMO_V1", "confirmed": 4, "skipped": 2,
          "prompts": 4, "stopped": True, "python": False}
OUTPUT = json.dumps(RESULT).encode("ascii") + b"\r\n"
NOTICES = """Third-party software in Vayun

Rust crates linked into the app (2)
npm packages bundled into the app's interface (1)
"""


class PortablePayload(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name) / "Vayun preview"
        self.folder.mkdir()
        self.exe = self.folder / "vayun.exe"
        self.exe.write_bytes(sample_pe())
        (self.folder / "Start-Vayun-Demo.cmd").write_bytes(demo.LAUNCHER)
        (self.folder / "README.txt").write_text(demo.INSTRUCTIONS, encoding="utf-8-sig", newline="\r\n")
        (self.folder / "THIRD_PARTY_LICENSES.txt").write_text(NOTICES, encoding="utf-8")
        for name in ("LICENSE", "NOTICE"):
            shutil.copyfile(demo.ROOT / name, self.folder / name)

    def test_rejects_wrong_versions_overlays_writable_data_and_malformed_images(self):
        bad = [
            b"", b"MZ" + demo.MARKER, sample_pe()[:600],
            sample_pe(marker=b"regular release") + demo.MARKER,
            sample_pe(marker=demo.MARKER + b"0"), sample_pe(marker=demo.MARKER.lower()),
            sample_pe(marker=b"\0" * 256 + demo.MARKER),
            sample_pe(kind=0xC0000040), sample_pe(kind=0x60000040),
            sample_pe(flags=0x2022), sample_pe(machine=0x14C),
        ]
        for index, payload in enumerate(bad):
            with self.subTest(index=index):
                self.exe.write_bytes(payload)
                with self.assertRaisesRegex(ValueError, "VAYUN_PORTABLE_RUST_DEMO_V1"):
                    demo.check_demo(self.exe)

    def test_no_launch_by_default_and_an_explicit_run_uses_the_checked_path(self):
        with patch.object(demo, "run") as run, patch("builtins.print"):
            demo.main([str(self.folder)])
            run.assert_not_called()
            demo.main(["--run", str(self.folder)])
            run.assert_called_once_with(self.exe)

    def test_missing_extra_and_old_runtime_files_fail_before_any_launch(self):
        with patch.object(demo, "run") as run:
            for path in list(self.folder.iterdir()):
                data = path.read_bytes()
                path.unlink()
                with self.subTest(path.name), self.assertRaises(ValueError):
                    demo.main([str(self.folder), "--run"])
                path.write_bytes(data)
            for name in ("bridge", ".venv", "runtime"):
                extra = self.folder / name
                extra.mkdir()
                with self.subTest(name), self.assertRaises(ValueError):
                    demo.main([str(self.folder), "--run"])
                extra.rmdir()
            for name in ("python.exe", "vayun-mcp.exe", "driver.dll", "settings.json", "module.py"):
                extra = self.folder / name
                extra.write_bytes(b"extra")
                with self.subTest(name), self.assertRaises(ValueError):
                    demo.main([str(self.folder), "--run"])
                extra.unlink()
            run.assert_not_called()

    def test_rejects_other_binaries_launcher_arguments_and_incomplete_notices(self):
        for name, data in [
                ("vayun.exe", sample_pe(marker=b"other")),
                ("vayun.exe", b"MZ" + RESULT["demo"].encode()),
                ("Start-Vayun-Demo.cmd", demo.LAUNCHER.replace(b'vayun.exe"', b'vayun.exe" %*')),
                ("README.txt", b"outdated preview"),
                ("LICENSE", b"incomplete"),
                ("NOTICE", b"incomplete"),
                ("THIRD_PARTY_LICENSES.txt", b"Third-party software in Vayun"),
                ("THIRD_PARTY_LICENSES.txt", (NOTICES + "Python packages in the agent runtime (1)").encode())]:
            path = self.folder / name
            saved = path.read_bytes()
            path.write_bytes(data)
            with self.subTest(name), self.assertRaises(ValueError):
                demo.payload(self.folder)
            path.write_bytes(saved)

    def test_no_links_to_another_copy(self):
        other = self.folder.parent / "other.exe"
        try:
            os.link(self.exe, other)
        except OSError:
            self.skipTest("Hard links unavailable")
        with self.assertRaises(ValueError):
            demo.payload(self.folder)

    def test_marker_does_not_authorize_execution_of_a_different_build(self):
        reference = self.folder.parent / "vayun-demo.exe"
        reference.write_bytes(sample_pe() + b"different")
        with patch.object(demo, "REFERENCE", reference), patch.object(demo, "single_child_job") as job:
            with self.assertRaises(ValueError):
                demo.main([str(self.folder), "--run"])
            job.assert_not_called()

    def test_a_failed_guard_never_starts_the_check(self):
        reference = self.folder.parent / "vayun-demo.exe"
        shutil.copyfile(self.exe, reference)
        with patch.object(demo, "REFERENCE", reference), patch.object(subprocess, "Popen") as launch, \
                patch.object(demo, "single_child_job", side_effect=OSError):
            with self.assertRaises(OSError):
                demo.main([str(self.folder), "--run"])
            launch.assert_not_called()

    def test_a_valid_report_cannot_hide_failed_exit_diagnostics_or_saved_data(self):
        reference = self.folder.parent / "vayun-demo.exe"
        shutil.copyfile(self.exe, reference)
        with patch.object(demo, "REFERENCE", reference), patch.dict(os.environ, {"SYSTEMROOT": "Windows"}), \
                patch.object(demo, "single_child_job"), patch.object(subprocess, "Popen") as launch, \
                patch.object(subprocess, "CREATE_NO_WINDOW", 123, create=True):
            child = launch.return_value.__enter__.return_value
            child.poll.return_value = 0
            for code, errors in ((1, b""), (0, b"warning"), (0, b"")):
                with self.subTest(code=code, errors=errors):
                    child.stdout = io.BytesIO(OUTPUT)
                    child.stderr = io.BytesIO(errors)
                    child.wait.return_value = code
                    if not code and not errors:
                        def leave_data(timeout):
                            (launch.call_args.kwargs["cwd"] / "settings.json").touch()
                            return 0
                        child.wait.side_effect = leave_data
                    with self.assertRaises(ValueError):
                        demo.run(self.exe)

    def test_one_bounded_offline_call_with_isolated_environment_and_no_retry(self):
        reference = self.folder.parent / "vayun-demo.exe"
        shutil.copyfile(self.exe, reference)
        env = {"SYSTEMROOT": "Windows", "VAYUN_FAKE": "1", "PYTHONPATH": "inherited"}
        with patch.object(demo, "REFERENCE", reference), patch.dict(os.environ, env), \
                patch.object(demo, "single_child_job") as job, patch.object(subprocess, "Popen") as launch, \
                patch.object(subprocess, "CREATE_NO_WINDOW", 123, create=True):
            child = launch.return_value.__enter__.return_value
            child.stdout = io.BytesIO(OUTPUT)
            child.stderr = io.BytesIO()
            child.wait.return_value = child.poll.return_value = 0
            demo.run(self.exe)
            job.return_value.assert_called_once_with(2)
            launch.assert_called_once()
            args, kwargs = launch.call_args
            self.assertEqual(args[0], [str(self.exe), "--check-demo"])
            self.assertEqual(kwargs["stdin"], subprocess.DEVNULL)
            self.assertEqual(kwargs["creationflags"], 123)
            self.assertEqual(kwargs["env"]["VAYUN_HOME"], str(kwargs["cwd"]))
            self.assertFalse(kwargs["cwd"].exists())
            self.assertFalse({"VAYUN_FAKE", "PYTHONPATH"} & kwargs["env"].keys())
            child.wait.assert_called_once_with(timeout=60)
            child.poll.return_value = None
            child.wait.side_effect = subprocess.TimeoutExpired("check", 60)
            with self.assertRaises(subprocess.TimeoutExpired):
                demo.run(self.exe)
            self.assertEqual(launch.call_count, 2)
            child.kill.assert_called_once()


class DemoReport(unittest.TestCase):
    def test_strict_consent_skip_stop_and_no_python_report(self):
        demo.report(OUTPUT)
        for key, value in [("demo", "other"), ("confirmed", 3), ("confirmed", 4.0), ("skipped", 4),
                           ("prompts", 2), ("stopped", False), ("stopped", 1),
                           ("python", True), ("python", 0), ("unexpected", True)]:
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                demo.report(json.dumps({**RESULT, key: value}).encode())
        for key in RESULT:
            with self.subTest(missing=key), self.assertRaises(ValueError):
                demo.report(json.dumps({k: v for k, v in RESULT.items() if k != key}).encode())

    def test_fail_closed_on_malformed_multiple_or_oversized_results(self):
        for raw in (b"", b"\xff", b"[]", b"\n" + OUTPUT, OUTPUT * 2, b" " * 1024 + OUTPUT,
                    OUTPUT.replace(b"{", b'{"confirmed":4,'), OUTPUT + b"unexpected"):
            with self.subTest(size=len(raw)), self.assertRaises(ValueError):
                demo.report(raw)

    def test_accounting_includes_already_exited_and_denied_children(self):
        demo.accounting(SimpleNamespace(total=2, active=1, terminated=0), 2)
        for total, active, terminated in ((3, 1, 0), (2, 2, 0), (2, 1, 1), (1, 1, 0)):
            with self.subTest(total=total, active=active, terminated=terminated), self.assertRaises(ValueError):
                demo.accounting(SimpleNamespace(total=total, active=active, terminated=terminated), 2)
