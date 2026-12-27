"""Only synthetic bytes and a stub license writer. No executable is run."""

import contextlib
import io
from pathlib import Path
from struct import pack_into
import tempfile
import unittest
from unittest.mock import patch

from scripts import build_windows_demo as demo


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


class PortableDemo(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.release = self.root / "src-tauri/target/release"
        self.release.mkdir(parents=True)
        self.source = self.release / "vayun-demo.exe"
        self.destination = self.root / "preview"
        for name in ("LICENSE", "NOTICE"):
            (self.root / name).write_text(name, encoding="utf8")
        for target, key, value in [(demo, "ROOT", self.root), (demo.sys, "platform", "win32")]:
            change = patch.object(target, key, value)
            change.start()
            self.addCleanup(change.stop)
        stub = patch.object(demo.subprocess, "run", side_effect=self.write_notices)
        self.child = stub.start()
        self.addCleanup(stub.stop)

    def write_notices(self, args, *, cwd, check):
        self.assertEqual(cwd, self.root)
        self.assertTrue(check)
        self.assertEqual(args[1:4], ["-I", "-B", "scripts/third_party_licenses.py"])
        self.assertIn("--no-python", args)
        self.assertNotIn("--python-site", args)
        output = args[args.index("--out") + 1]
        self.assertEqual(output.name, "THIRD_PARTY_LICENSES.txt")
        output.write_text("License notices", encoding="utf8")

    def package(self):
        with contextlib.redirect_stdout(io.StringIO()):
            demo.build(self.destination)

    def test_only_the_dedicated_binary_and_notices_are_published(self):
        self.source.write_bytes(sample_pe())
        (self.release / "vayun.exe").write_bytes(b"ordinary build")
        stale = self.release / "bridge/runtime"
        stale.mkdir(parents=True)
        (stale / "python.exe").write_bytes(b"old runtime")
        self.package()
        self.child.assert_called_once()
        files = {p.name for p in self.destination.iterdir()}
        self.assertEqual(files, {"vayun.exe", "README.txt", "Start-Vayun-Demo.cmd",
                                 "LICENSE", "NOTICE", "THIRD_PARTY_LICENSES.txt"})
        self.assertEqual((self.destination / "vayun.exe").read_bytes(), self.source.read_bytes())
        launcher = (self.destination / "Start-Vayun-Demo.cmd").read_bytes()
        self.assertEqual(launcher.decode("ascii"), demo.LAUNCHER.replace("\n", "\r\n"))
        self.assertIn(b'"%~dp0vayun.exe"', launcher)
        for token in (b"python", b"bridge", b"%*", b"VAYUN_", b"--"):
            self.assertNotIn(token, launcher)
        readme = (self.destination / "README.txt").read_text(encoding="utf-8-sig")
        self.assertIn("Start-Vayun-Demo.cmd", readme)
        self.assertIn("วายุน", readme)
        for name in ("LICENSE", "NOTICE"):
            self.assertEqual((self.destination / name).read_text(encoding="utf8"), name)

    def test_ordinary_release_is_never_a_fallback_or_an_alias(self):
        plain = self.release / "vayun.exe"
        plain.write_bytes(sample_pe())
        with self.assertRaisesRegex(SystemExit, "vayun-demo.exe"):
            self.package()
        with patch.object(Path, "samefile", return_value=True):
            self.source.write_bytes(sample_pe())
            with self.assertRaisesRegex(SystemExit, "vayun-demo.exe"):
                self.package()
        self.child.assert_not_called()
        self.assertFalse(self.destination.exists())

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
                self.source.write_bytes(payload)
                with self.assertRaisesRegex(ValueError, "VAYUN_PORTABLE_RUST_DEMO_V1"):
                    self.package()
                self.assertFalse(self.destination.exists())
        self.child.assert_not_called()

    def test_a_local_profile_path_still_blocks_publication(self):
        self.source.write_bytes(sample_pe() + b"C:/Users/Example Builder/source")
        with patch.object(Path, "home", return_value=Path("C:/Users/Example Builder")):
            with self.assertRaisesRegex(SystemExit, "user profile"):
                self.package()
        self.child.assert_not_called()
        self.assertFalse(self.destination.exists())

    def test_old_destination_and_stale_runtime_are_never_reused(self):
        self.source.write_bytes(sample_pe())
        old = self.destination / "bridge"
        old.mkdir(parents=True)
        with self.assertRaises(FileExistsError):
            self.package()
        self.assertTrue(old.is_dir())
        self.assertEqual(list(self.destination.iterdir()), [old])
        self.child.assert_not_called()

    def test_missing_notices_or_extra_files_leave_no_partial_package(self):
        self.source.write_bytes(sample_pe())
        self.child.side_effect = None
        with self.assertRaisesRegex(ValueError, "incomplete"):
            self.package()
        self.assertFalse(self.destination.exists())

        def extra_file(args, **kwargs):
            self.write_notices(args, **kwargs)
            (args[args.index("--out") + 1].parent / "bridge").mkdir()

        self.child.side_effect = extra_file
        with self.assertRaisesRegex(ValueError, "unexpected"):
            self.package()
        self.assertFalse(self.destination.exists())
        self.assertFalse(list(self.root.glob(".vayun-demo-*")))
