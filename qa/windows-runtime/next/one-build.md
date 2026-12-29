# One Windows build: remove what still starts Python or C#

Done in round 22, see [the record](../migration-22.md). This is the plan as it was before.

Goal: on Windows there is one build. `cargo build` without features on Windows is the app that ships. No code on Windows can start a Python or .NET process, look for bridge/, runtime/, windows-driver/ or a venv.

Decision: Windows itself decides, not a cargo feature. Drop features native-runtime and native-drive: their crates and windows/windows-sys features move to the windows target tables of Cargo.toml; cfg(all(windows, feature="native-runtime")) becomes cfg(windows); not(native-runtime) branches on Windows go. Check first that the exe of macOS/Linux does not change (feature lists, Cargo.lock).

Remove: Worker::Process and its launch path on Windows (cfg(not(windows))), bridge preparation in app.rs/bridge.rs on Windows, WINDOWS_DRIVER_BUILD, driver_path, verified_driver_path, doctor::verify_driver, package::{standalone,driver,DriverCheck,put_driver,...}, doctor/packaged.rs, doctor/runtime.rs (unless macOS/Linux use them), doctor/settings_bench.rs, voice_setup/packaged.rs compat half, bridge argument of running_apps, .NET comment and windows-driver test marker in agent.rs, bridge/windows/*.py with their tests and packaging lines, Python branches `sys.platform == "win32"` in bridge/openskydive_bridge ONLY where nothing else (tests, macOS/Linux) needs them: decide and list; prefer leaving shared modules.

Launcher variables that only chose the old path (VAYUN_BRIDGE_DIR on Windows, VAYUN_NATIVE_AGENT...) : same behaviour as native-runtime today.

Build scripts, artifact checks, phase-check, CI, docs, tests: no --features native-runtime any more, but the artifact check that proves "native only" must stay strong (e.g. a fixed marker compiled in under cfg(windows), or the inspection of the exe for retired names).

Phase bench kit: end build command. qa scripts that name features. 

After the Phase 2 baseline is recorded: delete qa/bench_driver_pipe.py, qa/bench_region_reader.py, qa/live/click_bench/screen_stream_win_check.py if dead.

Counts at 559112a: 650 mentions of native-runtime in src-tauri/src, 120 not(native-runtime).
