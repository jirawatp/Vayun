# Windows migration checks after package 07

These are functional checks of the Phase 1 development sources on Windows
x64. The [phase benchmark](../../docs/performance.md#rust-migration-phase-comparisons)
will compare the final Phase 1 build with `70aabdfa`. [07](surface-07.md)
is an intermediate snapshot. No app timing or performance acceptance
decision was made here. No client, installation or model setting changed.

## Rust code

Use single-job Cargo with `--offline --locked`, debug information and
incremental compilation disabled, and `-- --test-threads=1` for tests.
The Windows Job Object limited the child tree to 10% CPU and 1,920 MiB of
aggregate committed memory. Checks were serialized with pauses between
executable runs. Peak values below refer to test and compilation jobs,
not the Vayun app.

| Checkout command | Result |
|---|---|
| `cargo test --manifest-path native/guard/Cargo.toml --target-dir build/rust-guard` | 5 passed. The debug build and Clippy passed. |
| `cargo test --manifest-path native/vision/Cargo.toml --target-dir build/vision --lib` | 44 passed. Clippy passed. |
| `cargo test --manifest-path src-tauri/Cargo.toml --lib --features native-runtime` | 1,065 passed, 22 ignored. |
| `cargo test --manifest-path src-tauri/Cargo.toml --lib` | 988 passed, 27 ignored. |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --tests -- -D warnings` | Passed both with and without `--features native-runtime`. |
| `cargo test --manifest-path native/phase-check/Cargo.toml --target-dir build/phase-check` | 4 passed. Clippy passed. |

The checker verified the three pinned five-round MCP reports. A read-only
SHA-256 check of the retained `build/handoff-py.exe` matched their
executable digest. This does not authenticate the original Python
environment, driver or provider configuration. The four tests include
synthetic data and do not constitute a new performance comparison.

The guard smoke checks ran a synthetic file test, propagated exit 37 and
stopped a sleeping fixture at its four-second deadline with exit 124.
The fixture did not leave its delayed marker. The new runner needs no Python
supervisor after bootstrap. The largest observed child-job peak was 1,887.7 MiB.

The [local search](../../docs/local-model.md#read-only-search-in-the-native-windows-build)
has synthetic coverage for file pins and validation, tokenizer and image
preparation, checkpoint shape and dtype, attention, pointer scores and
coordinates. A local planner fixture verifies initial model consent, the
two search prompts and the original deadline. Explicit `/locate` stays
independent of the planner. The native remote parser rejects the reserved
prefix before Drive or Handoff can show it on the bar. Model-authored
targets cannot select a substring of a longer app name. Invalid shapes,
changed task, interrupted input, denied, expired and replayed approvals
have separate negative checks.

During development the compiler identified an incomplete match for cloud
responses. The cloud route now rejects search proposals. The first full
planner test reused the direct-command fixture that forbids a model name.
The ordinary visual planner must identify its model before sharing a task.
The revised fixture checks that disclosure and retains the direct-command
test. Earlier incomplete and failed jobs remain in the local resource log.

## Packaging and legacy reference checks

- `scripts/tests/test_windows_artifact.ps1` passed on synthetic PE inputs.
  The standalone launcher and Demo packager no longer require a Python
  path checker.
- `scripts/tests/test_stage_windows_native_deps.ps1 -SourceName native-runtime-07`
  and `scripts/stage-windows-native-deps.ps1 -SourceName native-runtime-07 -Name native-deps-01`
  passed. The stager accepted eight pinned files. It needs a previously
  reviewed package and does not rebuild the third-party driver.
- `scripts/build-windows-native-runtime.ps1 -Name native-runtime-07 -DepsName native-deps-01 -AuditOnly`
  verified 17 existing files. This checked package 07, without rebuilding
  it from the newer sources.
- `scripts/tests/test_package_windows_demo.ps1` and
  `scripts/tests/test_windows_native_notices.ps1` passed. A real
  offline Cargo inventory produced 277 Rust and 2 npm entries. The
  notices matched the former Python generator byte for byte with
  `--no-python` and `--rust-target x86_64-pc-windows-msvc`.
- On the transition tree, `python -B -m unittest scripts.tests.test_native_runtime scripts.tests.test_bundle_runtime_windows scripts.tests.test_windows_paths scripts.tests.test_third_party_licenses.AdaptedTest`
  passed 30 checks against 07. The Python path checker and its old tests
  were then retired. `python -B -m unittest scripts.tests.test_portable_payload scripts.tests.test_third_party_licenses.AdaptedTest`
  passed 16 checks. Counts overlap. Independent reference tests still
  use the checkout interpreter.

## What is unverified

- The 11 local weight files were unavailable. Real inference quality,
  agreement with the original and completion within the deadline are open.
  Neither model downloads nor API calls were made.
- No real user windows, input, capture, microphone, model keys or live
  suites were used. Background focus and text insertion still need
  controlled two-window qualification.
- The full `scripts/test.sh` was not run. The unchanged WebView suites
  (`npx tsc --noEmit` and `npx vitest run`) and bridge pytest were outside
  these changes. The Rust `mcp_mode`, `update`, `doctor` integration
  binaries and broad Python script discovery were omitted to avoid
  repeatedly starting executables. Only the targeted suites above ran.
- No new release, installer, clean Windows VM, installed-client or end-of-phase
  performance run. Multi-step visual search, realtime voice and planning,
  remaining Agent and background profiles and the ordinary installer
  still need the compatibility runtime.
