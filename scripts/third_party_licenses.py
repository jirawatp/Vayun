"""Writes the licence texts and notices of the third-party code a Vayun installer redistributes."""

# Usage: third_party_licenses.py --out FILE --standard-texts DIR --overrides FILE --adapted FILE
#          --cargo-manifest src-tauri/Cargo.toml --rust-target TRIPLE [--rust-target TRIPLE] --node-root DIR
#          (--python-site DIR --python-site-label PATH_IN_APP | --no-python)
# Exits non-zero, writing nothing, when a package has no licence identifier or no text for it.
# --overrides maps "name version" to an identifier per ecosystem (cargo, npm, python), for packages whose
# metadata states none; keying by version makes each upgrade need a fresh review. Its optional "embedded" part lists,
# per Python distribution ("name version"), the code compiled into its binaries that its own licence files do not
# cover (OpenCC's wheel links marisa-trie, darts-clone, RapidJSON and pybind11, its command-line tools TCLAP).
# --adapted lists code from other projects adapted into Vayun's own files: its source, licence, copyright
# line and the files it is in. Each file must exist and say where it comes from.

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from dataclasses import dataclass, replace
from importlib.metadata import PathDistribution
from pathlib import Path
from typing import TypedDict

LICENSE_NAME = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense)", re.IGNORECASE)
NOT_LICENSE_TEXT = frozenset({".spdx"})
SPDX_TOKEN = re.compile(r"[A-Za-z0-9.+-]+")
SPDX_OPERATORS = frozenset({"AND", "OR"})
RULE = "-" * 78


class Crate(TypedDict):
    id: str
    name: str
    version: str
    license: str | None
    license_file: str | None
    authors: list[str]
    manifest_path: str


class DepKind(TypedDict):
    kind: str | None


class Dep(TypedDict):
    pkg: str
    dep_kinds: list[DepKind]


class Node(TypedDict):
    id: str
    deps: list[Dep]


class Resolve(TypedDict):
    nodes: list[Node]


class CargoMetadata(TypedDict):
    packages: list[Crate]
    workspace_members: list[str]
    resolve: Resolve


class Overrides(TypedDict):
    cargo: dict[str, str]
    npm: dict[str, str]
    python: dict[str, str]


class Embedded(TypedDict):
    name: str
    version: str
    license: str
    copyright: str
    source: str


class Adapted(TypedDict):
    name: str
    source: str
    license: str
    copyright: str
    files: list[str]
    what: str


class LicenseError(Exception):
    """A package's licence cannot be stated in full."""


@dataclass(frozen=True)
class Package:
    name: str
    version: str
    license: str
    authors: tuple[str, ...]
    files: tuple[Path, ...]
    embedded: tuple[Embedded, ...] = ()


@dataclass(frozen=True)
class Section:
    title: str
    packages: tuple[Package, ...]
    # Set when the licence files already ship inside the app: the file lists them at this path.
    shipped_at: tuple[Path, str] | None


def licence_files(folder: Path) -> tuple[Path, ...]:
    names = (f for f in folder.iterdir() if f.is_file() and LICENSE_NAME.match(f.name))
    return tuple(sorted(f for f in names if f.suffix not in NOT_LICENSE_TEXT))


def spdx_identifiers(expression: str) -> list[str]:
    tokens = SPDX_TOKEN.findall(expression)
    exceptions = {tokens[i + 1] for i, token in enumerate(tokens[:-1]) if token == "WITH"}
    return [t for t in tokens if t not in SPDX_OPERATORS and t != "WITH" and t not in exceptions]


def cargo_metadata(manifest: Path, target: str) -> CargoMetadata:
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]
    metadata: CargoMetadata = json.loads(subprocess.check_output([*command, "--manifest-path", str(manifest)]))
    return metadata


def linked_crate_ids(metadata: CargoMetadata) -> set[str]:
    """Workspace dependencies reachable through normal edges, so build and dev dependencies are left out."""
    members = set(metadata["workspace_members"])
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    seen: set[str] = set()
    pending = list(members)
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                pending.append(dep["pkg"])
    return seen - members


def crate_package(crate: Crate) -> Package:
    folder = Path(crate["manifest_path"]).parent
    declared_file = crate["license_file"]
    files = licence_files(folder)
    if declared_file and (folder / declared_file) not in files:
        files = (*files, folder / declared_file)
    license = crate["license"] or (f"see {declared_file}" if declared_file else "")
    return Package(crate["name"], crate["version"], license, tuple(crate["authors"]), files)


def rust_packages(manifest: Path, targets: list[str]) -> list[Package]:
    crates: dict[str, Package] = {}
    for target in targets:
        metadata = cargo_metadata(manifest, target)
        by_id = {crate["id"]: crate for crate in metadata["packages"]}
        for crate_id in linked_crate_ids(metadata):
            crates[crate_id] = crate_package(by_id[crate_id])
    return list(crates.values())


def node_packages(root: Path) -> list[Package]:
    lock = json.loads((root / "package-lock.json").read_text(encoding="utf-8"))
    packages = []
    for path, entry in lock["packages"].items():
        if not path or entry.get("dev"):
            continue
        folder = root / path
        manifest = json.loads((folder / "package.json").read_text(encoding="utf-8"))
        license = manifest.get("license")
        author = manifest.get("author")
        authors = (author,) if isinstance(author, str) else (author["name"],) if isinstance(author, dict) else ()
        packages.append(
            Package(
                manifest["name"],
                manifest["version"],
                license if isinstance(license, str) else "",
                authors,
                licence_files(folder),
            )
        )
    return packages


def python_license(metadata: dict[str, list[str]]) -> str:
    if metadata["License-Expression"]:
        return metadata["License-Expression"][0]
    values = [value.strip() for value in metadata["License"]]
    short = [value for value in values if "\n" not in value and value not in ("", "UNKNOWN")]
    if short:
        return short[0]
    classifiers = [c.split(" :: ")[-1] for c in metadata["Classifier"] if c.startswith("License :: ")]
    return " OR ".join(classifiers)


def python_package(dist_info: Path) -> Package:
    message = PathDistribution(dist_info).metadata
    fields = ("License-Expression", "License", "Classifier", "Author", "Author-email", "Maintainer")
    metadata = {field: message.get_all(field) or [] for field in fields}
    nested = dist_info / "licenses"
    files = licence_files(dist_info)
    if nested.is_dir():
        files += tuple(sorted(f for f in nested.rglob("*") if f.is_file()))
    authors = metadata["Author"] or metadata["Author-email"] or metadata["Maintainer"]
    return Package(message["Name"], message["Version"], python_license(metadata), tuple(authors), files)


def python_packages(site: Path) -> list[Package]:
    packages = [python_package(dist_info) for dist_info in site.rglob("*.dist-info")]
    if not packages:
        raise FileNotFoundError(f"{site}: no Python distributions (*.dist-info) to list")
    return packages


def overridden(packages: list[Package], overrides: dict[str, str]) -> tuple[Package, ...]:
    return tuple(replace(p, license=overrides.get(f"{p.name} {p.version}", p.license)) for p in packages)


def with_embedded(packages: tuple[Package, ...], embedded: dict[str, list[Embedded]]) -> tuple[Package, ...]:
    """Each package with the code compiled into it, as listed for its exact version."""
    return tuple(replace(p, embedded=tuple(embedded.get(f"{p.name} {p.version}", ()))) for p in packages)


def embedded_problems(packages: tuple[Package, ...], embedded: dict[str, list[Embedded]],
                      standard_texts: Path) -> list[str]:
    """A listed package installed at another version (its compiled-in code was reviewed for that one only), and a
    compiled-in licence with no standard text."""
    problems = []
    installed = {p.name: p.version for p in packages}
    for key in embedded:
        name, _, version = key.rpartition(" ")
        if name in installed and installed[name] != version:
            problems.append(f"{name} {installed[name]}: its compiled-in code was reviewed for {version} only")
    for package in packages:
        for entry in package.embedded:
            if not (standard_texts / f"{entry['license']}.txt").is_file():
                problems.append(f"{package.name} {package.version}: no standard text for {entry['license']} "
                                f"({entry['name']})")
    return problems


def problem(package: Package, standard_texts: Path) -> str:
    label = f"{package.name} {package.version}"
    if not package.license:
        return f"{label}: no licence identifier"
    if package.files:
        return ""
    missing = [i for i in spdx_identifiers(package.license) if not (standard_texts / f"{i}.txt").is_file()]
    return f"{label}: no licence file and no standard text for {', '.join(missing)}" if missing else ""


def package_entry(package: Package, shipped_at: tuple[Path, str] | None) -> list[str]:
    lines = [RULE, f"{package.name} {package.version} ({package.license})", ""]
    if not package.files:
        lines += [f"Copyright: {', '.join(package.authors) or 'its authors'}"]
        lines += [f"Licence text: {package.license}, under Standard licence texts at the end of this file.", ""]
    elif shipped_at:
        site, label = shipped_at
        lines += [f"Licence file: {label}/{file.relative_to(site).as_posix()}" for file in package.files] + [""]
    else:
        for file in package.files:
            lines += [f"{file.name}:", "", file.read_text(encoding="utf-8").strip(), ""]
    if package.embedded:
        lines += ["Compiled into it, under their own licences (texts under Standard licence texts):", ""]
        for entry in package.embedded:
            lines += [f"- {entry['name']} {entry['version']} ({entry['license']}), {entry['copyright']}, "
                      f"{entry['source']}"]
        lines += [""]
    return lines


def adapted_problems(adapted: list[Adapted], root: Path, standard_texts: Path) -> list[str]:
    problems = []
    for entry in adapted:
        if not (standard_texts / f"{entry['license']}.txt").is_file():
            problems.append(f"adapted code {entry['name']}: no standard text for {entry['license']}")
        for name in entry["files"]:
            file = root / name
            if not file.is_file():
                problems.append(f"adapted code {entry['name']}: {name} does not exist")
            elif entry["source"].removeprefix("https://") not in file.read_text(encoding="utf-8"):
                problems.append(f"adapted code {entry['name']}: {name} does not name {entry['source']}")
    return problems


def adapted_lines(adapted: list[Adapted]) -> list[str]:
    lines = ["=" * 78, f"Code adapted into Vayun's own files ({len(adapted)})", "=" * 78, ""]
    for entry in sorted(adapted, key=lambda e: e["name"].lower()):
        lines += [RULE, f"{entry['name']} ({entry['license']})", "", f"Source: {entry['source']}",
                  f"Copyright: {entry['copyright']}", f"Adapted: {entry['what']}",
                  "In: " + ", ".join(entry["files"]),
                  f"Licence text: {entry['license']}, under Standard licence texts at the end of this file.", ""]
    return lines


def render(sections: list[Section], standard_texts: Path, adapted: list[Adapted] | None = None,
           root: Path | None = None) -> str:
    adapted = adapted or []
    problems = [p for section in sections for package in section.packages if (p := problem(package, standard_texts))]
    problems += adapted_problems(adapted, root or Path("."), standard_texts)
    if problems:
        raise LicenseError("\n".join(problems))
    lines = [
        "Third-party software in Vayun",
        "",
        "Vayun includes the software listed below. Each entry names the package, its version and its",
        "licence, followed by the licence texts and notices it ships with.",
        "",
    ]
    standard: set[str] = set()
    for section in sections:
        packages = sorted(section.packages, key=lambda p: (p.name.lower(), p.version, p.files))
        lines += ["=" * 78, f"{section.title} ({len(packages)})", "=" * 78, ""]
        if section.shipped_at:
            lines += ["Their licence files ship with them. Paths are relative to the folder of this file.", ""]
        for package in packages:
            lines += package_entry(package, section.shipped_at)
            if not package.files:
                standard.update(spdx_identifiers(package.license))
            standard.update(entry["license"] for entry in package.embedded)
    if adapted:
        lines += adapted_lines(adapted)
        standard.update(entry["license"] for entry in adapted)
    if standard:
        lines += ["=" * 78, "Standard licence texts", "=" * 78, ""]
        for identifier in sorted(standard):
            text = (standard_texts / f"{identifier}.txt").read_text(encoding="utf-8")
            lines += [RULE, identifier, "", text.strip(), ""]
    return "\n".join(lines)


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--standard-texts", type=Path, required=True)
    parser.add_argument("--overrides", type=Path, required=True)
    parser.add_argument("--adapted", type=Path, required=True)
    parser.add_argument("--cargo-manifest", type=Path, required=True)
    parser.add_argument("--rust-target", action="append", required=True)
    parser.add_argument("--node-root", type=Path, required=True)
    python = parser.add_mutually_exclusive_group(required=True)
    python.add_argument("--python-site", type=Path)
    python.add_argument("--no-python", action="store_true")
    parser.add_argument("--python-site-label")
    args = parser.parse_args(argv)
    if args.python_site and not args.python_site_label:
        parser.error("--python-site needs --python-site-label, the folder's path inside the installed app")
    return args


def main(argv: list[str]) -> None:
    args = parse_args(argv)
    args.out.unlink(missing_ok=True)
    overrides: Overrides = json.loads(args.overrides.read_text(encoding="utf-8"))
    crates = overridden(rust_packages(args.cargo_manifest, args.rust_target), overrides["cargo"])
    npm = overridden(node_packages(args.node_root), overrides["npm"])
    sections = [
        Section("Rust crates linked into the app", crates, None),
        Section("npm packages bundled into the app's interface", npm, None),
    ]
    if args.python_site:
        embedded: dict[str, list[Embedded]] = overrides.get("embedded", {}).get("python", {})  # type: ignore[attr-defined]
        python = with_embedded(overridden(python_packages(args.python_site), overrides["python"]), embedded)
        if problems := embedded_problems(python, embedded, args.standard_texts):
            sys.exit(f"Cannot write {args.out}: these packages need a licence decision:\n" + "\n".join(problems))
        shipped_at = (args.python_site, args.python_site_label)
        sections.append(Section("Python packages in the agent runtime", python, shipped_at))
    try:
        adapted: list[Adapted] = json.loads(args.adapted.read_text(encoding="utf-8"))
        text = render(sections, args.standard_texts, adapted, args.adapted.resolve().parent.parent)
    except LicenseError as error:
        sys.exit(f"Cannot write {args.out}: these packages need a licence decision:\n{error}")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(text, encoding="utf-8")
    print(f"Wrote {args.out}: " + ", ".join(f"{len(s.packages)} {s.title.split()[0]}" for s in sections))


if __name__ == "__main__":
    main(sys.argv[1:])
