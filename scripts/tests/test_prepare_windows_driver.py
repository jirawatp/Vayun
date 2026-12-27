"""No native launches. Model just the six published files and the retired wheel path."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts import prepare_windows_driver as layout


def fixture(root):
    (root / layout.DRIVER).mkdir(parents=True)
    files = {}
    for name in layout.NAMES:
        leaf = layout.DRIVER / name
        data = b"fixture-" + name.encode()
        (root / leaf).write_bytes(data)
        files[leaf.as_posix()] = hashlib.sha256(data).hexdigest()
    meta = {"format": 1, "protocol": 6, "target": "windows-x86_64",
            "files": {name: {"sha256": digest} for name, digest in files.items()}}
    backend = json.dumps(meta).encode()
    (root / "backend.json").write_bytes(backend)
    files["backend.json"] = hashlib.sha256(backend).hexdigest()
    (root / "manifest.json").write_text(json.dumps(files), encoding="utf-8")


class WindowsDriverStage(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.build, self.stage = root / "build", root / "release/bridge"
        self.new = self.build / "windows-driver"
        self.old = self.build / layout.SDK / "_resources"
        self.previous = self.stage / layout.SDK / "_resources"
        self.module = self.old.parent / "paths.py"
        change = patch.multiple(layout, ROOT=root, BUILD=self.build, STAGED=self.stage)
        change.start()
        self.addCleanup(change.stop)
        fixture(self.old)
        fixture(self.previous)
        self.module.write_bytes(b"# placeholder")

    def prepare(self):
        with patch.object(layout, "deployed", return_value=layout.RESOLVER):
            layout.prepare()

    def test_one_shared_driver_and_idempotent_build(self):
        hashes = layout.verify(self.old)
        self.prepare()
        layout.prepare()
        self.assertEqual(layout.verify(self.new), hashes)
        self.assertFalse(self.old.exists())
        layout.prior_stage()
        self.assertFalse(self.previous.exists())
        self.assertTrue(self.previous.parent.is_dir())
        self.assertEqual(layout.verify(self.new), hashes)

    def test_wheel_cache_is_never_rewritten_through_a_hard_link(self):
        linked = self.build / "unrelated.py"
        os.link(self.module, linked)
        self.prepare()
        self.assertEqual(linked.read_bytes(), b"# placeholder")
        self.assertFalse(linked.samefile(self.module))

    def test_cache_folders_survive_in_an_ignored_build_directory(self):
        self.prepare()
        for name in ("%SystemDrive%", "NVIDIA Corporation"):
            folder = self.previous / layout.DRIVER / name
            folder.mkdir()
            (folder / "opaque.db").write_bytes(b"cache")
        layout.prior_stage()
        found = list(self.build.glob("driver-cache-*/*/opaque.db"))
        self.assertEqual({p.parent.name for p in found}, {"%SystemDrive%", "NVIDIA Corporation"})
        self.assertTrue(all(p.read_bytes() == b"cache" for p in found))
        self.assertFalse(self.previous.exists())

    def test_no_writes_through_preexisting_links_during_incremental_staging(self):
        self.prepare()
        link = self.stage / "windows-driver/backend.json"
        link.parent.mkdir()
        os.link(self.module, link)
        with self.assertRaisesRegex(ValueError, "Linked staging file"):
            layout.prior_stage()
        self.assertTrue(self.previous.exists())

    def test_runtime_reports_reader_failure_even_with_a_valid_driver(self):
        from functools import lru_cache
        namespace = {"lru_cache": lru_cache}
        exec(layout.RESOLVER, namespace)
        namespace.update(repository_root=lambda: self.new,
                         installed_read_engine_unavailable_reason=lambda: "native_build_failed")
        self.assertEqual(namespace["installed_backend_unavailable_reason"](), "native_build_failed")

    def test_unknown_sdk_source_stops_before_changing_layout(self):
        with self.assertRaisesRegex(ValueError, "Review updated"):
            layout.prepare()
        self.assertTrue(self.old.is_dir())
        self.assertFalse(self.new.exists())
        self.assertEqual(self.module.read_bytes(), b"# placeholder")

    def test_unknown_previous_build_not_removed(self):
        self.prepare()
        extra = self.previous / layout.DRIVER / "personal.txt"
        extra.write_bytes(b"keep this file")
        with self.assertRaises(ValueError):
            layout.prior_stage()
        self.assertEqual(extra.read_bytes(), b"keep this file")
        self.assertTrue(all((self.previous / name).is_file() for name in layout.FILES))

    def test_missing_or_changed_helper_cannot_replace_an_existing_build(self):
        fixture(self.new)
        before = layout.verify(self.new)
        target = self.old / layout.DRIVER / layout.NAMES[0]
        for broken in (b"wrong content", b"", None):
            if broken is None:
                target.unlink()
            else:
                target.write_bytes(broken)
            with self.assertRaises(ValueError):
                self.prepare()
            self.assertEqual(layout.verify(self.new), before)
            self.assertTrue(self.old.is_dir())

    def test_changed_manifest_cannot_be_used_to_remove_other_files(self):
        folder = self.previous
        keep = folder.parent / "keep"
        keep.write_text("keep", encoding="utf-8")
        (folder / "manifest.json").write_text('{"../keep":"digest"}', encoding="utf-8")
        with self.assertRaises(ValueError):
            layout.discard_generated(folder)
        self.assertEqual(keep.read_text(encoding="utf-8"), "keep")
        self.assertTrue((folder / layout.DRIVER / layout.NAMES[1]).is_file())

    def test_build_root_must_include_the_entire_directory_chain(self):
        with self.assertRaises(ValueError):
            layout.safe_directory(self.stage, self.build)
        with self.assertRaises(ValueError):
            layout.safe_directory(self.stage, self.stage / ".." / "bridge")

    def test_manifest_and_builds_package_the_same_six_files(self):
        root = Path(__file__).resolve().parents[2]
        config = "tauri.driver-win.conf.json"
        contents = json.loads((root / "src-tauri" / config).read_text(encoding="utf-8"))
        self.assertEqual(contents, {"bundle": {"resources": {
            "../build/windows-driver/" + p.as_posix(): "bridge/windows-driver/" + p.as_posix()
            for p in layout.FILES
        }}})
        for script in ("build-exe.ps1", "build-windows-app.ps1"):
            text = (root / "scripts" / script).read_text(encoding="utf-8").replace("\\", "/")
            self.assertEqual(text.count("src-tauri/" + config), 1)
        script = (root / "scripts/bundle-runtime.ps1").read_text(encoding="utf-8")
        pos = script.index('prepare_windows_driver.py" prepare')
        self.assertLess(script.index('prune_runtime.py"'), pos)
        self.assertLess(pos, script.index("-m compileall"))
