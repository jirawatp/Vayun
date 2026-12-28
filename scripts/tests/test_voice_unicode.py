"""Offline inventory checks. The full differential run uses qa/check_voice_unicode.py."""

import ast
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "native/speech/unicode"


class VoiceUnicode(unittest.TestCase):
    def test_unicode_notice_is_identical_in_source_and_installer_inventory(self):
        source = (DATA / "LICENSE-UNICODE").read_text(encoding="utf-8")
        standard = ROOT / "scripts/license-texts/Unicode-3.0.txt"
        self.assertEqual(source, standard.read_text(encoding="utf-8"))
        self.assertIn("Copyright © 1991-2023 Unicode, Inc.", source)
        entries = json.loads((ROOT / "scripts/adapted-code.json").read_text(encoding="utf-8"))
        [record] = [entry for entry in entries if "native/speech/unicode/tables.rs" in entry["files"]]
        self.assertEqual(record["license"], "Unicode-3.0")
        self.assertIn(record["copyright"], source)
        table = (DATA / "tables.rs").read_text(encoding="utf-8")
        self.assertIn(record["source"], table)
        self.assertIn("Unicode Character Database 15.0.0", table)
        self.assertIn("LICENSE-UNICODE", table)

    def test_windows_voice_adapters_leave_normalization_to_the_library(self):
        for module in ("voice_decide", "voice_numbers"):
            path = ROOT / "bridge/windows" / f"{module}.py"
            tree = ast.parse(path.read_text(encoding="utf-8"))
            for node in ast.walk(tree):
                if isinstance(node, ast.Import):
                    self.assertNotIn("unicodedata", {x.name for x in node.names})
                elif isinstance(node, ast.ImportFrom):
                    self.assertNotEqual(node.module, "unicodedata")
                elif isinstance(node, ast.Attribute):
                    self.assertNotIn(node.attr, ("normalize", "casefold"))


if __name__ == "__main__":
    unittest.main()
