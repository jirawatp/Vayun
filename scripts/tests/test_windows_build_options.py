"""What keeps the Windows programs small, and what the size settings must not take away."""

import json
import re
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TAURI = ROOT / "src-tauri"


def toml(name: str) -> dict:
    return tomllib.loads((TAURI / name).read_text(encoding="utf-8"))


def data(name: str) -> dict:
    return json.loads((TAURI / name).read_text(encoding="utf-8"))


class WindowsBuildOptions(unittest.TestCase):
    def test_only_the_windows_scripts_link_the_whole_program_at_once(self) -> None:
        release = toml("native-release.toml")["profile"]["release"]
        self.assertEqual(release["lto"], "fat")
        # macOS, Linux and the builds of tests keep Cargo's own profiles.
        self.assertNotIn("profile", toml("Cargo.toml"))
        for script in ("app", "mcp", "native-runtime", "demo"):
            text = (ROOT / f"scripts/build-windows-{script}.ps1").read_text(encoding="utf-8")
            self.assertIn("src-tauri/native-release.toml", text, script)

    def test_unwinding_and_the_speed_of_our_own_crates_stay(self) -> None:
        release = toml("native-release.toml")["profile"]["release"]
        # Held keys and buttons are let go in Drop, which needs unwinding.
        self.assertNotIn("panic", release)
        self.assertNotIn("opt-level", release)
        ours = {toml(str(path))["package"]["name"] for path in (ROOT / "native").glob("*/Cargo.toml")}
        self.assertIn("vayun-vision", ours)
        self.assertFalse(ours & release["package"].keys())

    def test_windows_leaves_out_the_permission_lists_that_only_dynamic_rules_need(self) -> None:
        cargo = toml("Cargo.toml")
        tauri = cargo["dependencies"]["tauri"]
        self.assertIs(tauri["default-features"], False)
        self.assertNotIn("dynamic-acl", tauri["features"])
        self.assertLessEqual({"common-controls-v6", "compression", "wry"}, set(tauri["features"]))
        # Tauri's defaults come back for macOS and Linux.
        self.assertNotIn("default-features", cargo["target"]["cfg(not(windows))"]["dependencies"]["tauri"])
        for path in (TAURI / "src").rglob("*.rs"):
            self.assertNotIn("add_capability", path.read_text(encoding="utf-8"), path.name)

    def test_a_build_leaves_the_checked_in_manifest_alone(self) -> None:
        # Tauri's own tool writes the features that the config asks for into every table that names tauri.
        cargo, app = toml("Cargo.toml"), data("tauri.conf.json")["app"]
        asked = {"macOSPrivateApi": "macos-private-api", "trayIcon": "tray-icon"}
        needed = {feature for key, feature in asked.items() if app.get(key)}
        self.assertIn("macos-private-api", needed)
        for table in (cargo, *cargo["target"].values()):
            tauri = table.get("dependencies", {}).get("tauri")
            if tauri is not None:
                self.assertIsInstance(tauri, dict)
                self.assertLessEqual(needed, set(tauri["features"]))

    def test_windows_pages_get_the_events_and_no_other_command_of_tauri(self) -> None:
        config, rules, others = data("tauri.windows.conf.json"), data("capabilities/windows.json"), data("capabilities/default.json")
        # Tauri then leaves out each command of its plugins that this file does not allow.
        self.assertIs(config["build"]["removeUnusedCommands"], True)
        self.assertEqual(config["app"]["security"]["capabilities"], [rules["identifier"]])
        self.assertEqual(rules["platforms"], ["windows"])
        self.assertEqual(rules["windows"], others["windows"])
        self.assertEqual(rules["permissions"], ["core:event:default"])
        # tests/tauriCommands.test.ts looks at what the pages call.
        # Tauri's own tool passes the setting on. Plain Cargo needs the variable. vayun-mcp has no page and none of
        # these commands with or without it.
        for name in ("native-runtime", "demo"):
            with self.subTest(name):
                script = (ROOT / f"scripts/build-windows-{name}.ps1").read_text(encoding="utf-8")
                self.assertLess(script.index("$env:REMOVE_UNUSED_COMMANDS = Join-Path $Root 'src-tauri'"),
                                script.index("cargo build"))
                self.assertIn("$env:REMOVE_UNUSED_COMMANDS = $UnusedBefore", script.split("} finally {", 1)[1])

    def test_what_the_driver_needs_to_stop_is_loaded_at_its_start(self) -> None:
        def source(name: str) -> str:
            return (TAURI / name).read_text(encoding="utf-8")

        build = source("build.rs")
        later, screen = (set(re.findall(r'"([a-z0-9_-]+)"', build.split(f"const {name}:", 1)[1].split("];", 1)[0]))
                         for name in ("LATER", "SCREEN"))
        self.assertIn("shell32", later)
        # With the program: processes and pipes, and the network's error codes.
        self.assertFalse((later | screen) & {"kernel32", "ntdll", "advapi32", "bcryptprimitives", "ws2_32", "webview2loader"})
        # Input and windows, COM for the button list, the lock screen and the display's power. `--mcp` leaves them out.
        needed = {"user32", "gdi32", "dwmapi", "combase", "ole32", "oleaut32", "bcrypt", "wtsapi32", "powrprof"}
        self.assertFalse(later & needed)
        self.assertLessEqual(needed, screen)
        # So the driver and the app load them before anything else, and do not start without them.
        self.assertIn('println!("cargo:rustc-env=VAYUN_SCREEN_LIBRARIES={}", SCREEN.join(" "));', build)
        self.assertIn('const NAMES: &str = env!("VAYUN_SCREEN_LIBRARIES");', source("src/libraries.rs"))
        driver = source("src/desktop_driver/process.rs").split("pub fn run()", 1)[1].split("\n}\n", 1)[0]
        self.assertLess(driver.index("if !crate::libraries::load() {\n        return Some(REFUSED);"), driver.index("stream::run("))
        self.assertLess(driver.index("crate::libraries::load()"), driver.index("drive()"))
        app = source("src/app.rs").split("\npub fn run() {", 1)[1]
        self.assertLess(app.index("mcp_mode::launch"), app.index("if !crate::libraries::load() {"))
        self.assertLess(app.index("crate::libraries::load()"), app.index("start_async_threads();"))
        # delayimp.lib comes with the MSVC linker only.
        self.assertIn('if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {\n'
                      '        delay("vayun", &[&LATER[..], &SCREEN].concat());', build)

    def test_the_check_on_a_real_desktop_starts_for_every_crate_the_driver_uses(self) -> None:
        paths = (ROOT / ".github/workflows/windows-desktop.yml").read_text(encoding="utf-8").split("workflow_dispatch", 1)[0]
        used = {crate for path in (TAURI / "src/desktop_driver").rglob("*.rs")
                for crate in re.findall(r"\bvayun_(\w+)::", path.read_text(encoding="utf-8"))}
        self.assertIn("vision", used)
        for crate in used:
            self.assertIn(f"- native/{crate}/**\n", paths)

    def test_the_tests_of_every_crate_in_the_app_run(self) -> None:
        cargo = toml("Cargo.toml")
        tables = (cargo["dependencies"], *(table.get("dependencies", {}) for table in cargo["target"].values()))
        ours = {Path(item["path"]).name for table in tables for item in table.values()
                if isinstance(item, dict) and "path" in item}
        self.assertLessEqual({"realtime", "speech", "vision"}, ours)
        for name, folder in ((".github/workflows/tests.yml", "native/"), ("scripts/test.sh", "")):
            text = (ROOT / name).read_text(encoding="utf-8")
            for crate in ours:
                self.assertTrue(f"cargo test --locked --quiet --manifest-path {folder}{crate}/Cargo.toml\n" in text, (name, crate))


if __name__ == "__main__":
    unittest.main()
