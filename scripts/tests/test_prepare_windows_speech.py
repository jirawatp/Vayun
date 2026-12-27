"""Package-only operations on synthetic trees. No native library is loaded."""
from hashlib import sha256
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts import prepare_windows_speech as speech


class SpeechPackage(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.source = self.root / "build/runtime" / speech.PACKAGE
        self.stage = self.root / "src-tauri/target/release/bridge/runtime" / speech.PACKAGE
        self.patch = patch.object(speech, "HASHES", {
            name: sha256(name.encode()).hexdigest() for name in speech.RETAINED
        })
        self.patch.start()
        self.addCleanup(self.patch.stop)
        self.populate(self.source)

    @staticmethod
    def populate(base):
        for name in (*speech.RETIRED, *speech.RETAINED):
            path = base / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())

    def test_fresh_staging_has_no_retired_files_and_preserves_backup(self):
        speech.prepare(self.root, check=False)
        for name in speech.RETIRED:
            self.assertFalse((self.source / name).exists())
            saved = self.root / "build/speech/retired" / sha256(name.encode()).hexdigest() / Path(name).name
            self.assertEqual(saved.read_bytes(), name.encode())
        for name in speech.RETAINED:
            self.assertEqual((self.source / name).read_bytes(), name.encode())
        self.assertFalse(self.stage.exists())
        with self.assertRaises(ValueError):
            speech.prepare(self.root, check=True)

    def test_incremental_release_builds_are_repeatable_but_check_never_repairs(self):
        self.populate(self.stage)
        with self.assertRaises(ValueError):
            speech.prepare(self.root, check=True)
        self.assertTrue((self.stage / "__init__.py").exists())
        for _ in range(2):
            speech.prepare(self.root, check=False)
            speech.prepare(self.root, check=True)
        self.assertEqual(len(list((self.root / "build/speech/retired").glob("*/*"))), len(speech.RETIRED))
        (self.stage / "__init__.py").write_bytes(b"unexpected")
        with self.assertRaises(ValueError):
            speech.prepare(self.root, check=True)

    def test_different_native_library_or_unknown_file_stops_before_retirement(self):
        for name in (*speech.RETAINED, "extra.py"):
            self.populate(self.stage)
            with self.subTest(name=name):
                bad = self.stage / name
                bad.write_bytes(b"different")
                with self.assertRaises(ValueError):
                    speech.prepare(self.root, check=False)
                self.assertTrue((self.source / "__init__.py").exists())
                self.assertTrue((self.stage / "__init__.py").exists())
                bad.unlink()

    def test_redirected_parent_is_not_traversed(self):
        other = self.root / "elsewhere"
        self.populate(other)
        self.stage.parent.mkdir(parents=True)
        try:
            self.stage.symlink_to(other, target_is_directory=True)
        except OSError:
            if sys.platform != "win32":
                raise
            # Directory junctions are reparse points too, and can be
            # created on NTFS without enabling Developer Mode.
            from _winapi import CreateJunction
            CreateJunction(str(other), str(self.stage))
            self.assertTrue(self.stage.is_junction())
        self.assertEqual(self.stage.resolve(), other)
        with self.assertRaisesRegex(ValueError, "Redirected"):
            speech.prepare(self.root, check=False)
        self.assertTrue((other / "__init__.py").exists())
        self.assertTrue((self.source / "__init__.py").exists())
