"""Windows development package checks. No app, driver, interpreter or installer is launched.

Set VAYUN_TEST_NATIVE_RUNTIME to the staged folder name (e.g. native-runtime)
to inspect a finished build. The other tests run without build artifacts.
"""

import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = (ROOT / "scripts/build-windows-native-runtime.ps1").read_text(encoding="utf-8")
TAURI = ROOT / "src-tauri"
PACKAGE = os.environ.get("VAYUN_TEST_NATIVE_RUNTIME")


def config(name):
    return json.loads((TAURI / name).read_text(encoding="utf-8"))


def merge(value, patch):
    """The JSON Merge Patch used after Tauri's platform configuration."""
    if not isinstance(patch, dict):
        return patch
    result = value.copy() if isinstance(value, dict) else {}
    for key, part in patch.items():
        if part is None:
            result.pop(key, None)
        else:
            result[key] = merge(result.get(key), part)
    return result


def resources():
    # Reconstruct the mapping independently from the shipping resource lists.
    provider = "bridge/openskydive_bridge/providers.json"
    result = {provider: provider}
    for group in ("licenses", "mcp-win", "speech-libs-win"):
        for source, dest in config(f"tauri.{group}.conf.json")["bundle"]["resources"].items():
            if dest in result or not source.startswith("../"):
                raise ValueError("Duplicate resource or unexpected source")
            result[dest] = source.removeprefix("../")
    return result


class NativeRuntime(unittest.TestCase):
    def test_overlay_replaces_both_resource_maps(self):
        platform = merge(config("tauri.conf.json"), config("tauri.windows.conf.json"))
        provider = "bridge/openskydive_bridge/providers.json"
        self.assertEqual(platform["bundle"]["resources"], {f"../{provider}": provider})
        bundle = merge(platform, config("tauri.native-runtime.conf.json"))["bundle"]
        self.assertIs(bundle["active"], False)
        self.assertEqual(bundle["resources"], [])
        self.assertEqual(bundle["externalBin"], [])
        self.assertEqual(bundle["windows"]["webviewInstallMode"], {"type": "skip"})
        self.assertNotIn("nsis", bundle["windows"])
        self.assertIn("src-tauri/tauri.native-runtime.conf.json", SCRIPT)
        self.assertLess(SCRIPT.index("$env:TAURI_CONFIG = $ConfigText"), SCRIPT.index("cargo build"))
        self.assertIn("$env:TAURI_CONFIG = $ConfigBefore", SCRIPT)

    def test_exact_allowlist_and_no_interpreter_or_python_extensions(self):
        entries = SCRIPT.split("$Resources = [ordered]@{\n", 1)[1].split("\n}", 1)[0].splitlines()
        pairs = [re.fullmatch(r"    '([^']+)' = '([^']+)'", line).groups() for line in entries]
        self.assertEqual(len(pairs), 7)
        self.assertEqual(dict(pairs), resources())
        for dest, source in pairs:
            for path in (dest, source):
                self.assertRegex(path, r"^[A-Za-z0-9_./-]+$")
                self.assertFalse(PurePosixPath(path).is_absolute())
                self.assertFalse({"..", "runtime", ".venv", "__pycache__"} & set(PurePosixPath(path).parts))
                self.assertNotRegex(path.lower(), r"python|\.py[a-z0-9]*$|\.zip$")
        self.assertNotRegex(SCRIPT.lower(), r"\b(remove-item|invoke-expression|npm|python|nsis)\b|::delete\(")

    def test_desktop_origin_and_safe_release_restore(self):
        self.assertIn("'--features', 'tauri/custom-protocol', '--config'", SCRIPT)
        self.assertIn("cargo build --offline --locked --release --jobs 1", SCRIPT)
        self.assertIn("--bin vayun", SCRIPT)
        # test_windows_artifact.ps1 runs both checks: what Cargo reports and what the finished program holds.
        self.assertIn("if (!(Test-VayunDesktopArtifact $Artifact $Desktop)) { throw", SCRIPT)
        self.assertIn("Assert-VayunExecutable (Join-Path $Folder 'vayun.exe') -Desktop\n", SCRIPT)
        self.assertIn("$Saved['vayun.exe'] -eq $Digest", SCRIPT)
        build = SCRIPT.split("function New-VayunDesktop", 1)[1]
        self.assertLess(build.index("[IO.File]::Copy($Live, $Backup)"), build.index("Invoke-VayunNativeCargo"))
        restore = build.split("} finally {", 1)[1]
        self.assertIn("[IO.File]::Replace($Backup, $Live", restore)
        self.assertIn("Compare-Object $BridgeBefore @(Get-VayunBridgeSnapshot)", restore)
        self.assertIn("ReparsePoint", SCRIPT)
        self.assertIn("$Item.LinkType", SCRIPT)
        self.assertLess(build.index("Assert-VayunInventory $Stage"), build.index("[IO.Directory]::Move($Stage"))

    @unittest.skipUnless(PACKAGE, "Specify VAYUN_TEST_NATIVE_RUNTIME after staging a Windows candidate")
    def test_independent_audit_of_finished_package(self):
        self.assertRegex(PACKAGE, r"\Anative-runtime(?:-[0-9]{1,6})?\Z")
        build = ROOT / "build"
        folder = build / PACKAGE
        expected = resources()
        files = set(expected) | {"vayun.exe"}
        dirs = {p.as_posix() for file in files for p in PurePosixPath(file).parents}
        found = set()

        def visit(path):
            entry = path.lstat()
            self.assertFalse(getattr(entry, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
            name = path.relative_to(folder).as_posix()
            if stat.S_ISDIR(entry.st_mode):
                self.assertIn(name, dirs)
                for item in path.iterdir():
                    visit(item)
                return
            self.assertTrue(stat.S_ISREG(entry.st_mode))
            self.assertEqual(entry.st_nlink, 1)
            self.assertIn(name, files)
            self.assertTrue(0 < entry.st_size <= 64 * 1024 * 1024)
            if name == "vayun.exe":
                digest = (build / (PACKAGE + "-work/native.sha256")).read_text(encoding="ascii").strip().lower()
            elif name == "THIRD_PARTY_LICENSES.txt":
                work = build / (PACKAGE + "-work")
                digest = (work / "native-notices.sha256").read_text(encoding="ascii").strip().lower()
                self.assertEqual(hashlib.sha256((work / name).read_bytes()).hexdigest(), digest)
            else:
                digest = hashlib.sha256((ROOT / expected[name]).read_bytes()).hexdigest()
            self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), digest)
            found.add(name)

        visit(folder)
        self.assertEqual(found, files)
