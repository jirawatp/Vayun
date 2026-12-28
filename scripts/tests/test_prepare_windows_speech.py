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
        self.native = self.root / "build/windows-speech"
        self.staged_native = self.root / "src-tauri/target/release/bridge/windows-speech"
        self.patch = patch.object(speech, "HASHES", {
            name: sha256(name.encode()).hexdigest() for name in speech.RETAINED
        })
        self.patch.start()
        self.addCleanup(self.patch.stop)
        self.populate(self.source)

    @staticmethod
    def populate(base, names=(*speech.RETIRED, *speech.RETAINED)):
        for name in names:
            path = base / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())

    def test_fresh_staging_has_no_retired_files_and_preserves_backup(self):
        speech.prepare(self.root, check=False)
        self.assertFalse(self.source.exists())
        for name in speech.RETIRED:
            self.assertFalse((self.source / name).exists())
            saved = self.root / "build/speech/retired" / sha256(name.encode()).hexdigest() / Path(name).name
            self.assertEqual(saved.read_bytes(), name.encode())
        for name in speech.RETAINED:
            self.assertEqual((self.native / name).read_bytes(), name.encode())
        self.assertFalse(self.stage.exists())
        self.assertFalse(self.staged_native.exists())
        with self.assertRaises(ValueError):
            speech.prepare(self.root, check=True)
        self.populate(self.staged_native, speech.RETAINED)
        speech.prepare(self.root, check=True)

    def test_incremental_release_builds_are_repeatable_but_check_never_repairs(self):
        self.populate(self.stage)
        with self.assertRaises(ValueError):
            speech.prepare(self.root, check=True)
        self.assertTrue((self.stage / "__init__.py").exists())
        for _ in range(2):
            speech.prepare(self.root, check=False)
            speech.prepare(self.root, check=True)
            self.assertFalse(self.source.exists())
            self.assertFalse(self.stage.exists())
            for name in speech.RETAINED:
                self.assertEqual((self.staged_native / name).read_bytes(), name.encode())
        self.assertEqual(len(list((self.root / "build/speech/retired").glob("*/*"))), len(speech.RETIRED))
        self.stage.mkdir()
        with self.assertRaisesRegex(ValueError, "namespace"):
            speech.prepare(self.root, check=True)
        (self.stage / "__init__.py").write_bytes(b"unexpected")
        with self.assertRaises(ValueError):
            speech.prepare(self.root, check=True)
        self.assertEqual((self.stage / "__init__.py").read_bytes(), b"unexpected")

    def test_new_wheel_and_interrupted_old_stage_can_use_only_matching_copies(self):
        self.populate(self.native, speech.RETAINED)
        self.populate(self.stage, speech.RETAINED[:1])
        self.populate(self.staged_native, speech.RETAINED[1:])
        speech.prepare(self.root, check=False)
        speech.prepare(self.root, check=True)
        self.assertFalse(self.source.exists())
        self.assertFalse(self.stage.exists())
        for name in speech.RETAINED:
            self.assertEqual((self.native / name).read_bytes(), name.encode())
            self.assertEqual((self.staged_native / name).read_bytes(), name.encode())

    def test_archives_only_the_pinned_opencc_files_even_after_partial_staging(self):
        files = {"opencc/clib/__init__.py": b"", "opencc/__init__.py": b"adapter",
                 "opencc.libs/old.dll": b"dll", "opencc-1.4.2.dist-info/METADATA": b"metadata"}
        self.populate(self.stage)
        for path, data in files.items():
            for site in self.source.parent, self.stage.parent:
                (site / path).parent.mkdir(parents=True, exist_ok=True)
                (site / path).write_bytes(data)
        (self.stage.parent / "opencc.libs/old.dll").unlink()
        manifest = {name: sha256(data).hexdigest() for name, data in files.items()}
        with patch.object(speech, "OPENCC", manifest):
            with self.assertRaisesRegex(ValueError, "Legacy OpenCC"):
                speech.prepare(self.root, check=True)
            for _ in range(2):
                speech.prepare(self.root, check=False)
                speech.prepare(self.root, check=True)
            for path, data in files.items():
                archived = self.root / "build/speech/retired" / manifest[path] / Path(path).name
                self.assertEqual(archived.read_bytes(), data)
            for site in self.source.parent, self.stage.parent:
                self.assertFalse(list(site.glob("opencc*")))

    def test_unexpected_or_changed_opencc_file_stops_before_archiving_either_tree(self):
        original = self.source.parent / "opencc/py.typed"
        original.parent.mkdir(parents=True)
        original.write_bytes(b"")
        for name in ("opencc/py.typed", "opencc/other", "opencc-1.5.dist-info/METADATA"):
            with self.subTest(name=name):
                changed = self.stage.parent / name
                changed.parent.mkdir(parents=True, exist_ok=True)
                changed.write_bytes(b"changed")
                with self.assertRaisesRegex(ValueError, "OpenCC"):
                    speech.prepare(self.root, check=False)
                self.assertTrue(original.exists())
                self.assertTrue((self.source / "__init__.py").exists())
                self.assertFalse((self.root / "build/speech/retired").exists())
                changed.unlink()

    def test_redirected_opencc_directory_cannot_escape_generated_trees(self):
        other = self.root / "elsewhere"
        other.mkdir()
        (other / "py.typed").write_bytes(b"")
        self.redirected(self.stage.parent / "opencc", other)
        with self.assertRaisesRegex(ValueError, "Redirected"):
            speech.prepare(self.root, check=False)
        self.assertTrue((other / "py.typed").exists())
        self.assertFalse((self.root / "build/speech/retired").exists())

    def test_damaged_or_extra_detached_files_rejected_before_any_move(self):
        self.populate(self.stage)
        self.populate(self.staged_native, speech.RETAINED)
        for name in (*speech.RETAINED, "lib/extra.dll", "__init__.py"):
            with self.subTest(name=name):
                path = self.staged_native / name
                path.write_bytes(b"invalid")
                with self.assertRaises(ValueError):
                    speech.prepare(self.root, check=False)
                self.assertFalse(self.native.exists())
                self.assertFalse((self.root / "build/speech/retired").exists())
                self.assertTrue((self.source / "__init__.py").exists())
                self.assertTrue((self.stage / "__init__.py").exists())
                path.unlink()
                self.populate(self.staged_native, speech.RETAINED)

    def test_conflicting_backup_stops_before_creating_other_destinations(self):
        name = speech.RETIRED[-1]
        target = self.root / "build/speech/retired" / sha256(name.encode()).hexdigest() / Path(name).name
        target.parent.mkdir(parents=True)
        target.write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "Conflicting"):
            speech.prepare(self.root, check=False)
        self.assertEqual(target.read_bytes(), b"other")
        self.assertEqual(list(target.parent.parent.iterdir()), [target.parent])
        self.assertFalse(self.native.exists())
        for entry in (*speech.RETIRED, *speech.RETAINED):
            self.assertEqual((self.source / entry).read_bytes(), entry.encode())

    def test_missing_or_changed_native_dll_fails_read_only_check_in_either_tree(self):
        self.populate(self.stage)
        speech.prepare(self.root, check=False)
        for base in (self.native, self.staged_native):
            with self.subTest(base=base):
                name = speech.RETAINED[0]
                path = base / name
                path.unlink()
                with self.assertRaises(ValueError):
                    speech.prepare(self.root, check=True)
                self.assertFalse(path.exists())
                path.write_bytes(b"changed")
                with self.assertRaises(ValueError):
                    speech.prepare(self.root, check=True)
                self.assertEqual(path.read_bytes(), b"changed")
                path.write_bytes(name.encode())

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

    def redirected(self, path, other):
        path.parent.mkdir(parents=True, exist_ok=True)
        try:
            path.symlink_to(other, target_is_directory=True)
        except OSError:
            if sys.platform != "win32":
                raise
            # Junctions can be created on NTFS without enabling Developer Mode.
            from _winapi import CreateJunction
            CreateJunction(str(other), str(path))
            self.assertTrue(path.is_junction())
        self.assertEqual(path.resolve(), other)

    def test_redirected_parent_is_not_traversed(self):
        other = self.root / "elsewhere"
        self.populate(other)
        self.redirected(self.stage, other)
        with self.assertRaisesRegex(ValueError, "Redirected"):
            speech.prepare(self.root, check=False)
        self.assertTrue((other / "__init__.py").exists())
        self.assertTrue((self.source / "__init__.py").exists())

    def test_redirected_detached_destination_is_not_used(self):
        other = self.root / "elsewhere"
        self.populate(other, speech.RETAINED)
        self.redirected(self.staged_native / "lib", other / "lib")
        with self.assertRaisesRegex(ValueError, "Redirected"):
            speech.prepare(self.root, check=False)
        self.assertTrue((self.source / "__init__.py").exists())
        self.assertFalse(self.native.exists())

    def test_hard_linked_stage_cannot_be_overwritten_by_the_packager(self):
        name = speech.RETAINED[0]
        target = self.staged_native / name
        target.parent.mkdir(parents=True)
        target.hardlink_to(self.source / name)
        with self.assertRaisesRegex(ValueError, "Linked"):
            speech.prepare(self.root, check=False)
        self.assertTrue((self.source / "__init__.py").exists())
        self.assertFalse(self.native.exists())
