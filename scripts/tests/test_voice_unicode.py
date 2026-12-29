"""The licence of the Unicode tables in the speech crate."""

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


if __name__ == "__main__":
    unittest.main()
