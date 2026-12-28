"""Runs scripts/third_party_licenses.py on tiny fake crate, npm and dist-info trees."""

import json
import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "third_party_licenses.py"
HOST = "aarch64-apple-darwin"


def write(path: Path, content: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(textwrap.dedent(content).lstrip(), encoding="utf-8")
    return path


def crate(root: Path, name: str, license_line: str, dependencies: str) -> Path:
    write(
        root / name / "Cargo.toml",
        f"""
        [package]
        name = "{name}"
        version = "1.0.0"
        edition = "2021"
        authors = ["{name} authors"]
        {license_line}
        {dependencies}
        """,
    )
    write(root / name / "src" / "lib.rs", "")
    return root / name


class Tree:
    """A fake build tree: an app crate with path dependencies, node_modules and a site-packages folder."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.vendor = root / "vendor"
        self.texts = root / "texts"
        self.node = root / "node"
        self.site = root / "site"
        self.out = root / "out" / "build" / "THIRD_PARTY_LICENSES.txt"
        self.overrides = root / "overrides.json"
        self.adapted = root / "scripts" / "adapted-code.json"
        write(self.texts / "MIT.txt", "Standard MIT text.\n")
        write(self.adapted, "[]")
        self.override({})

    def override(self, python: dict[str, str]) -> None:
        write(self.overrides, json.dumps({"cargo": {}, "npm": {}, "python": python}))

    def app(self, dependencies: str) -> Path:
        crate(self.root, "app", 'license = "Apache-2.0"', dependencies)
        write(self.root / "app" / "src" / "main.rs", "fn main() {}\n")
        manifest = self.root / "app" / "Cargo.toml"
        subprocess.run(["cargo", "generate-lockfile", "--offline", "--manifest-path", str(manifest)], check=True)
        return manifest

    def lock(self, packages: dict[str, dict[str, object]]) -> None:
        write(self.node / "package-lock.json", json.dumps({"packages": {"": {"name": "app"}, **packages}}))

    def node_package(self, name: str, fields: dict[str, object], files: dict[str, str]) -> None:
        folder = self.node / "node_modules" / name
        write(folder / "package.json", json.dumps({"name": name, "version": "2.0.0", **fields}))
        for file, content in files.items():
            write(folder / file, content)

    def dist(self, name: str, headers: str, files: dict[str, str]) -> None:
        folder = self.site / f"{name}-3.0.0.dist-info"
        write(folder / "METADATA", f"Metadata-Version: 2.4\nName: {name}\nVersion: 3.0.0\n{headers}\n")
        for file, content in files.items():
            write(folder / file, content)

    def run(self, *extra: str) -> subprocess.CompletedProcess[str]:
        return self.run_with([], dict(os.environ), *extra)

    def run_with(self, flags: list[str], env: dict[str, str], *extra: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [
                sys.executable, "-I", *flags, str(SCRIPT), "--out", str(self.out), "--standard-texts",
                str(self.texts), "--overrides", str(self.overrides), "--adapted", str(self.adapted), *extra,
            ],
            capture_output=True,
            text=True,
            check=False,
            env=env,
        )

    def run_rust(self, manifest: Path) -> subprocess.CompletedProcess[str]:
        self.lock({})
        return self.run(
            "--cargo-manifest", str(manifest), "--rust-target", HOST, "--node-root", str(self.node), "--no-python"
        )


class RustTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.tree = Tree(Path(self.tmp.name))

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_embeds_the_text_of_each_linked_crate_and_skips_build_dev_and_other_target_crates(self) -> None:
        vendor = self.tree.vendor
        linked = crate(vendor, "linked", 'license = "MIT OR Apache-2.0"', "")
        write(linked / "LICENSE-MIT", "Copyright (c) linked authors\n")
        write(linked / "NOTICE", "linked notice\n")
        for name in ("builder", "tester", "winonly"):
            write(crate(vendor, name, 'license = "MIT"', "") / "LICENSE", f"{name} licence\n")
        manifest = self.tree.app(
            f"""
            [dependencies]
            linked = {{ path = "{linked.as_posix()}" }}
            [build-dependencies]
            builder = {{ path = "{(vendor / 'builder').as_posix()}" }}
            [dev-dependencies]
            tester = {{ path = "{(vendor / 'tester').as_posix()}" }}
            [target.'cfg(windows)'.dependencies]
            winonly = {{ path = "{(vendor / 'winonly').as_posix()}" }}
            """
        )

        result = self.tree.run_rust(manifest)

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("linked 1.0.0 (MIT OR Apache-2.0)", text)
        self.assertIn("Copyright (c) linked authors", text)
        self.assertIn("linked notice", text)
        for skipped in ("builder", "tester", "winonly", "app 1.0.0"):
            self.assertNotIn(skipped, text)
        self.assertIn("1 Rust, 0 npm", result.stdout)

    def test_a_second_run_rewrites_the_same_file(self) -> None:
        linked = crate(self.tree.vendor, "linked", 'license = "MIT"', "")
        manifest = self.tree.app(f'[dependencies]\nlinked = {{ path = "{linked.as_posix()}" }}\n')
        self.tree.run_rust(manifest)
        first = self.tree.out.read_text()

        result = self.tree.run_rust(manifest)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.tree.out.read_text(), first)

    def test_a_declared_licence_file_outside_the_usual_names_is_embedded(self) -> None:
        custom = crate(self.tree.vendor, "custom", 'license-file = "legal/terms.txt"', "")
        write(custom / "legal" / "terms.txt", "custom terms\n")
        manifest = self.tree.app(f'[dependencies]\ncustom = {{ path = "{custom.as_posix()}" }}\n')

        result = self.tree.run_rust(manifest)

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("custom 1.0.0 (see legal/terms.txt)", text)
        self.assertIn("custom terms", text)

    def test_a_licence_exception_needs_no_standard_text_of_its_own(self) -> None:
        write(self.tree.texts / "Apache-2.0.txt", "Standard Apache text.\n")
        llvm = crate(self.tree.vendor, "llvm", 'license = "Apache-2.0 WITH LLVM-exception OR MIT"', "")
        manifest = self.tree.app(f'[dependencies]\nllvm = {{ path = "{llvm.as_posix()}" }}\n')

        result = self.tree.run_rust(manifest)

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("Standard Apache text.", text)
        self.assertIn("Standard MIT text.", text)

    def test_a_crate_without_licence_files_gets_its_authors_and_the_standard_text_once(self) -> None:
        bare = crate(self.tree.vendor, "bare", 'license = "MIT"', "")
        other = crate(self.tree.vendor, "other", 'license = "MIT"', "")
        manifest = self.tree.app(f'[dependencies]\nbare = {{ path = "{bare.as_posix()}" }}\nother = {{ path = "{other.as_posix()}" }}\n')

        result = self.tree.run_rust(manifest)

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("Copyright: bare authors", text)
        self.assertIn("Copyright: other authors", text)
        self.assertEqual(text.count("Standard MIT text."), 1)

    def test_fails_naming_each_crate_whose_licence_has_no_text(self) -> None:
        first = crate(self.tree.vendor, "first", 'license = "BSD-3-Clause"', "")
        second = crate(self.tree.vendor, "second", 'license = "Zlib OR MIT"', "")
        manifest = self.tree.app(f'[dependencies]\nfirst = {{ path = "{first.as_posix()}" }}\nsecond = {{ path = "{second.as_posix()}" }}\n')
        write(self.tree.out, "stale file from an earlier build\n")

        result = self.tree.run_rust(manifest)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("first 1.0.0: no licence file and no standard text for BSD-3-Clause", result.stderr)
        self.assertIn("second 1.0.0: no licence file and no standard text for Zlib", result.stderr)
        self.assertFalse(self.tree.out.exists())

    def test_fails_on_a_crate_with_no_licence_identifier_or_file(self) -> None:
        unlabelled = crate(self.tree.vendor, "unlabelled", "", "")
        manifest = self.tree.app(f'[dependencies]\nunlabelled = {{ path = "{unlabelled.as_posix()}" }}\n')

        result = self.tree.run_rust(manifest)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unlabelled 1.0.0: no licence identifier", result.stderr)


class NodeTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.tree = Tree(Path(self.tmp.name))
        self.manifest = self.tree.app("")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def run_node(self) -> subprocess.CompletedProcess[str]:
        return self.tree.run(
            "--cargo-manifest", str(self.manifest), "--rust-target", HOST, "--node-root", str(self.tree.node),
            "--no-python",
        )

    def test_embeds_production_packages_and_skips_dev_packages(self) -> None:
        self.tree.lock({"node_modules/@scope/lib": {"version": "2.0.0"}, "node_modules/devtool": {"dev": True}})
        self.tree.node_package("@scope/lib", {"license": "MIT"}, {"LICENSE": "Copyright (c) scope lib\n"})
        self.tree.node_package("devtool", {"license": "MIT"}, {"LICENSE": "devtool licence\n"})

        result = self.run_node()

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("@scope/lib 2.0.0 (MIT)", text)
        self.assertIn("Copyright (c) scope lib", text)
        self.assertNotIn("devtool", text)

    def test_an_spdx_document_is_not_licence_text(self) -> None:
        self.tree.lock({"node_modules/plugin": {"version": "2.0.0"}, "node_modules/named": {"version": "2.0.0"}})
        self.tree.node_package("plugin", {"license": "MIT", "author": "Plugin Author"}, {"LICENSE.spdx": "SPDX-2.1\n"})
        self.tree.node_package("named", {"license": "MIT", "author": {"name": "Named Author"}}, {})

        result = self.run_node()

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertNotIn("SPDX-2.1", text)
        self.assertIn("Copyright: Plugin Author", text)
        self.assertIn("Copyright: Named Author", text)
        self.assertIn("Standard MIT text.", text)

    def test_fails_on_a_package_without_a_licence_string(self) -> None:
        self.tree.lock({"node_modules/legacy": {"version": "2.0.0"}})
        self.tree.node_package("legacy", {"licenses": [{"type": "MIT"}]}, {"LICENSE": "legacy\n"})

        result = self.run_node()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("legacy 2.0.0: no licence identifier", result.stderr)


class PythonTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.tree = Tree(Path(self.tmp.name))
        self.manifest = self.tree.app("")
        self.tree.lock({})

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def python_options(self) -> list[str]:
        return [
            "--cargo-manifest", str(self.manifest), "--rust-target", HOST, "--node-root", str(self.tree.node),
            "--python-site", str(self.tree.site), "--python-site-label", "runtime/site-packages",
        ]

    def run_python(self) -> subprocess.CompletedProcess[str]:
        return self.tree.run(*self.python_options())

    def test_lists_distributions_vendored_inside_other_packages(self) -> None:
        self.tree.dist("top", "License: MIT", {"LICENSE": "top\n"})
        vendored = self.tree.site / "driver" / ".build" / "runtime" / "inner-1.0.0.dist-info"
        write(vendored / "METADATA", "Metadata-Version: 2.4\nName: inner\nVersion: 1.0.0\nLicense: MIT\n")
        write(vendored / "LICENSE", "inner\n")

        result = self.run_python()

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("inner 1.0.0 (MIT)", text)
        self.assertIn("runtime/site-packages/driver/.build/runtime/inner-1.0.0.dist-info/LICENSE", text)

    def test_writes_utf8_when_the_locale_encoding_is_ascii(self) -> None:
        self.tree.dist("accented", "License: MIT\nAuthor: Łukasz Gdańsk", {})
        write(self.tree.texts / "MIT.txt", "Standard MIT text, © its authors.\n")
        env = {**os.environ, "LC_ALL": "C", "LANG": "C"}

        result = self.tree.run_with(["-X", "utf8=0"], env, *self.python_options())

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_bytes().decode("utf-8")
        self.assertIn("Copyright: Łukasz Gdańsk", text)
        self.assertIn("© its authors", text)

    def test_points_to_shipped_dist_info_licence_files_without_copying_them(self) -> None:
        self.tree.dist("shipped", "License-Expression: Apache-2.0", {"licenses/NOTICE": "shipped notice\n"})
        self.tree.dist("classic", "Classifier: License :: OSI Approved :: MIT License", {"LICENSE.txt": "classic\n"})

        result = self.run_python()

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("shipped 3.0.0 (Apache-2.0)", text)
        self.assertIn("runtime/site-packages/shipped-3.0.0.dist-info/licenses/NOTICE", text)
        self.assertNotIn("shipped notice", text)
        self.assertIn("classic 3.0.0 (MIT License)", text)
        self.assertIn("runtime/site-packages/classic-3.0.0.dist-info/LICENSE.txt", text)

    def test_embeds_the_standard_text_when_a_distribution_ships_none(self) -> None:
        self.tree.dist("bare", "License: MIT\nAuthor: Bare Author", {})

        result = self.run_python()

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("bare 3.0.0 (MIT)", text)
        self.assertIn("Copyright: Bare Author", text)
        self.assertIn("Standard MIT text.", text)

    def test_skips_unknown_and_multi_line_licence_fields_for_the_classifier(self) -> None:
        mit = "Classifier: License :: OSI Approved :: MIT License"
        isc = "Classifier: License :: OSI Approved :: ISC"
        self.tree.dist("unknown", f"License: UNKNOWN\n{mit}", {"LICENSE": "u\n"})
        self.tree.dist("long", f"License: MIT License\n        Copyright (c) Long\n{isc}", {})
        write(self.tree.texts / "ISC.txt", "Standard ISC text.\n")

        result = self.run_python()

        self.assertEqual(result.returncode, 0, result.stderr)
        text = self.tree.out.read_text()
        self.assertIn("unknown 3.0.0 (MIT License)", text)
        self.assertIn("long 3.0.0 (ISC)", text)

    def test_falls_back_to_the_author_email_for_the_copyright_line(self) -> None:
        self.tree.dist("mailed", "License-Expression: MIT\nAuthor-email: Mail Author <m@example.com>", {})

        result = self.run_python()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Copyright: Mail Author <m@example.com>", self.tree.out.read_text())

    def test_fails_when_the_runtime_folder_holds_no_distributions(self) -> None:
        self.tree.site.mkdir(parents=True, exist_ok=True)

        result = self.run_python()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"{self.tree.site}: no Python distributions", result.stderr)
        self.assertFalse(self.tree.out.exists())

    def test_fails_when_the_runtime_folder_is_missing(self) -> None:
        result = self.run_python()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"{self.tree.site}: no Python distributions", result.stderr)

    def test_fails_on_a_distribution_with_no_licence_identifier(self) -> None:
        self.tree.dist("mystery", "Summary: no licence here", {"LICENSE": "some text\n"})

        result = self.run_python()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("mystery 3.0.0: no licence identifier", result.stderr)

    def test_an_override_for_the_exact_version_supplies_the_missing_identifier(self) -> None:
        self.tree.dist("mystery", "Summary: no licence here", {"LICENSE": "some text\n"})
        self.tree.dist("drifted", "Summary: no licence here", {"LICENSE": "other text\n"})
        self.tree.override({"mystery 3.0.0": "MIT", "drifted 2.9.0": "MIT"})

        result = self.run_python()

        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("mystery", result.stderr)
        self.assertIn("drifted 3.0.0: no licence identifier", result.stderr)

    def test_an_overridden_licence_is_shown_in_the_entry(self) -> None:
        self.tree.dist("mystery", "Summary: no licence here", {"LICENSE": "some text\n"})
        self.tree.override({"mystery 3.0.0": "MIT"})

        result = self.run_python()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("mystery 3.0.0 (MIT)", self.tree.out.read_text())


class UsageTest(unittest.TestCase):
    def test_every_input_option_is_required(self) -> None:
        options = ["--out", "a", "--standard-texts", "b", "--overrides", "c", "--adapted", "g", "--cargo-manifest", "d"]
        options += ["--rust-target", "e", "--node-root", "f", "--no-python"]
        pairs = [options[i : i + 2] for i in range(0, len(options) - 1, 2)] + [["--no-python"]]
        for dropped in pairs:
            kept = [o for pair in pairs if pair is not dropped for o in pair]
            command = [sys.executable, "-I", str(SCRIPT), *kept]
            result = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 2, dropped)
            self.assertIn("required", result.stderr)


class AdaptedTest(unittest.TestCase):
    """Code from other projects adapted into Vayun's own files: listed with its source, copyright and licence."""

    def setUp(self) -> None:
        sys.path.insert(0, str(SCRIPT.parent))
        import third_party_licenses

        self.module = third_party_licenses
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.texts = self.root / "texts"
        write(self.texts / "MIT.txt", "Standard MIT text.\n")
        self.entry = {"name": "Pointer", "source": "https://github.com/example/pointer", "license": "MIT",
                      "copyright": "Copyright (c) 2025 Example", "files": ["src/pointer.py"],
                      "what": "the pointer head"}

    def tearDown(self) -> None:
        self.tmp.cleanup()
        sys.path.remove(str(SCRIPT.parent))

    def test_it_is_listed_with_its_source_copyright_files_and_the_standard_text(self) -> None:
        write(self.root / "src" / "pointer.py", '"""Adapted from github.com/example/pointer."""\n')
        text = self.module.render([], self.texts, [self.entry], self.root)
        for line in ("Code adapted into Vayun's own files (1)", "Pointer (MIT)",
                     "Source: https://github.com/example/pointer", "Copyright: Copyright (c) 2025 Example",
                     "In: src/pointer.py", "Standard MIT text."):
            self.assertIn(line, text)

    def test_a_missing_file_a_file_that_does_not_name_its_source_or_an_unknown_licence_is_refused(self) -> None:
        write(self.root / "src" / "pointer.py", "no word of where it comes from\n")
        cases = [({**self.entry, "files": ["src/gone.py"]}, "src/gone.py does not exist"),
                 (self.entry, "does not name https://github.com/example/pointer"),
                 ({**self.entry, "license": "GPL-3.0"}, "no standard text for GPL-3.0")]
        for entry, why in cases:
            with self.assertRaises(self.module.LicenseError) as raised:
                self.module.render([], self.texts, [entry], self.root)
            self.assertIn(why, str(raised.exception))

    def test_the_repositorys_own_list_is_complete(self) -> None:
        root = SCRIPT.parents[1]
        adapted = json.loads((root / "scripts" / "adapted-code.json").read_text(encoding="utf-8"))
        self.assertEqual(self.module.adapted_problems(adapted, root, root / "scripts" / "license-texts"), [])
        self.assertIn("GUI-Actor", [entry["name"] for entry in adapted])

    def test_each_adapted_file_carries_its_licence_text(self) -> None:
        """The source tree and the wheel carry these files without THIRD_PARTY_LICENSES.txt: the MIT text
        has to travel inside them."""
        root = SCRIPT.parents[1]
        for entry in json.loads((root / "scripts" / "adapted-code.json").read_text(encoding="utf-8")):
            if entry["license"] != "MIT":
                continue
            for name in entry["files"]:
                head = (root / name).read_text(encoding="utf-8")[:3000]
                prefix = "//" if name.endswith(".rs") else "#"
                self.assertIn(f"{prefix} {entry['copyright']}", head, name)
                self.assertIn(f"{prefix} Permission is hereby granted, free of charge", head, name)
                self.assertIn(f'{prefix} THE SOFTWARE IS PROVIDED "AS IS"', head, name)

    def test_each_file_of_the_windows_driver_says_whose_it_is_and_that_it_changed(self) -> None:
        root = SCRIPT.parents[1]
        [entry] = [entry for entry in json.loads((root / "scripts" / "adapted-code.json").read_text(encoding="utf-8"))
                   if entry["name"] == "openJiuwen computer-use Windows driver"]
        for name in entry["files"]:
            head = (root / name).read_text(encoding="utf-8")[:600]
            self.assertTrue(head.startswith(f"// {entry['copyright']}\n"), name)
            self.assertIn("changed by Vayun", head, name)
            self.assertIn("Licensed under the Apache License, Version 2.0", head, name)
        # A ported file that is not in the list would ship without its credit.
        ported = {str(file.relative_to(root).as_posix()) for file in (root / "src-tauri" / "src").rglob("*.rs")
                  if "Huawei Technologies" in file.read_text(encoding="utf-8")[:600]}
        self.assertEqual(ported, set(entry["files"]))


if __name__ == "__main__":
    unittest.main()


class EmbeddedTest(unittest.TestCase):
    """Code compiled into a Python distribution's binaries, which its own licence files do not cover (OpenCC). These
    call the script's functions directly: they need no cargo."""

    def setUp(self) -> None:
        sys.path.insert(0, str(SCRIPT.parent))
        import third_party_licenses
        self.t = third_party_licenses
        self.tmp = tempfile.TemporaryDirectory()
        self.texts = Path(self.tmp.name)
        write(self.texts / "BSD-2-Clause.txt", "BSD two clause text\n")
        self.lic = write(Path(self.tmp.name) / "LICENSE", "Apache text\n")
        self.entry = {"name": "marisa-trie", "version": "0.3.1", "license": "BSD-2-Clause",
                      "copyright": "Copyright (c) Susumu Yata", "source": "https://github.com/s-yata/marisa-trie"}

    def tearDown(self) -> None:
        self.tmp.cleanup()
        sys.path.remove(str(SCRIPT.parent))

    def package(self, version: str = "1.4.2"):
        return self.t.Package("OpenCC", version, "Apache License 2.0", (), (self.lic,))

    def test_the_compiled_in_code_and_its_standard_text_are_listed(self) -> None:
        packages = self.t.with_embedded((self.package(),), {"OpenCC 1.4.2": [self.entry]})
        self.assertEqual(self.t.embedded_problems(packages, {"OpenCC 1.4.2": [self.entry]}, self.texts), [])
        text = self.t.render([self.t.Section("Python", packages, None)], self.texts)
        self.assertIn("- marisa-trie 0.3.1 (BSD-2-Clause), Copyright (c) Susumu Yata", text)
        self.assertIn("BSD two clause text", text)

    def test_another_version_of_the_package_needs_a_new_review(self) -> None:
        embedded = {"OpenCC 1.4.2": [self.entry]}
        packages = self.t.with_embedded((self.package("1.5.0"),), embedded)
        self.assertEqual(self.t.embedded_problems(packages, embedded, self.texts),
                         ["OpenCC 1.5.0: its compiled-in code was reviewed for 1.4.2 only"])

    def test_a_compiled_in_licence_needs_its_standard_text(self) -> None:
        embedded = {"OpenCC 1.4.2": [{**self.entry, "license": "LGPL-2.1-or-later"}]}
        packages = self.t.with_embedded((self.package(),), embedded)
        self.assertEqual(len(self.t.embedded_problems(packages, embedded, self.texts)), 1)
