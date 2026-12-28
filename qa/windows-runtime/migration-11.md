# Windows migration check 11

This checkpoint covers the Rust agent, Realtime connection owners and the
isolated Windows build entry points. It is a functional check. The final
Phase 1 comparison against `70aabdfa` remains pending.

## Scope

- The CLI collaborator worked in a separate checkout at `b004eba4`
  with file tools only. Its output was reviewed before integration.
  The CLI process and all test/build jobs ran separately. The Windows job
  runner capped CPU at 10%, aggregate committed memory at 1,920 MiB and
  simultaneous processes at 32. Cargo used one worker, one test thread,
  offline locked dependencies, disabled incremental compilation and no
  debug symbols. Jobs were spaced out to avoid repeated launches.
- The library tests simulate the network, time and cancellation. Four
  tests first failed against the draft implementation. They reproduced
  an extra reply after the spending limit, late or cancelled setup, late
  or cancelled replies, and providers returning a non-completed state.
  The fixes charge reported usage before discarding the answer, check
  the cap before sending follow-up frames and recheck stop and time
  after receiving events. A fifth test covers the valid path.
- The desktop tests cover direct Qwen selection, consent refusal,
  independent worker origins, text-only responses and protected data.
  The locator uses synthetic driver and image fixtures. Background edit
  tests cover distinct proposals, a literal text requirement, fresh
  images and revocation. No paid Vayun requests or real inputs ran.
- The PowerShell tests use synthetic stages and metadata. The entry point
  fixture replaces packaged programs with local test functions. No setup
  executable or packaged desktop ran.

## Commands

Each command ran inside the guard. The first three script checks shared
one PowerShell process. The library notice test ran with the dependency audit. Cargo test and lint jobs ran directly as separate guarded commands.

```powershell
& ./scripts/tests/test_windows_native_bundle.ps1
& ./scripts/tests/test_windows_native_entrypoints.ps1
& ./scripts/tests/test_windows_native_notices.ps1
& ./scripts/tests/test_windows_native_library_notices.ps1
cargo test --locked --offline --manifest-path native/phase-check/Cargo.toml --target-dir build/phase-check --config profile.test.package.vayun-phase-check.codegen-units=16 --test runtime -- --test-threads=1
cargo clippy --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --tests -- -D warnings
cargo test --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --lib -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings
```

## Results

| Suite | Passed | Failed | Ignored | Peak job commit (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Realtime library | 72 | 0 | 0 | 237.2 |
| Desktop with native-runtime | 1,099 | 0 | 22 | 1,904.5 |
| Desktop with default features | 994 | 0 | 27 | 1,758.7 |
| Runtime package checks | 6 | 0 | 1 | 239.6 |

The initial package test build stopped at LNK1104 on an existing test
executable. The reason that file could not be opened is unknown. A paced
retry changed code generation units for the phase-check test package only.
It produced a separate test artifact without changing app build profiles.

All three final Clippy checks finished with warnings denied. The desktop
check initially caught a deprecated atomic method and an infallible match.
The fixes use `try_update` and direct destructuring in the production path.
Maximum job commit for Clippy was 186.3 MiB for Realtime, 1,345.6 MiB for
native-runtime and 1,297.6 MiB for the default desktop. Rustfmt formatted
27 Rust files in one invocation. The CLI collaboration peaked at 239.6 MiB.

The three packaging checks reported success for the 16 mapped resources,
version and entry point validation, and offline licence tests. A separate
job ran the native library notice test and `Write-VayunNativeNotices` with
the actual offline Cargo feature graph and checked-in npm lock. It verified
the local manifest and two speech DLL digests under `build/native-deps-01`.
The generated output included 278 Rust entries and two npm entries. The
new Realtime entry was present. The two jobs peaked at 68.9 MiB and 139.3 MiB.

## Native Windows build

The cached build ran under a separate guarded PowerShell process. It used
the existing frontend, launcher, native libraries and screen stream, plus
eight verified Windows dependencies from `native-deps-01`. It recompiled
the current desktop and Realtime code offline with a single Cargo worker.
The six original release files were fingerprinted outside the packaging
script and compared after it restored its own backups. All six matched.
The installed app was left running throughout.

```powershell
& ./scripts/build-windows-native-runtime.ps1 -Name native-runtime-11 -DepsName native-deps-01 -UseReleaseCache
& ./scripts/build-windows-native-runtime.ps1 -Name native-runtime-11 -DepsName native-deps-01 -AuditOnly
$env:VAYUN_TEST_NATIVE_RUNTIME = 'native-runtime-11'
cargo test --locked --offline --manifest-path native/phase-check/Cargo.toml --target-dir build/phase-check --config profile.test.package.vayun-phase-check.codegen-units=16 --test runtime -- --test-threads=1 --include-ignored
```

The stage and audit both reported 17 files. These include the desktop
binary, 16 resources and no Python runtime, extension or Python scripts.
The build job peaked at 1,798.3 MiB. The separate Rust inventory run
passed all seven tests including `check_finished_package` at 16.3 MiB.
The initial six-test result above is a subset of those seven tests.

| Receipt | SHA-256 |
| --- | --- |
| Windows desktop | `DDD5B61E65D8D37A43CC0789796E4D06FB8C8827F7A9549E65083D1A4B30E5D3` |
| Licence notices | `F6DE5219F4DBBAE95E6D5138CE4C212FC4673E868CC2B7D92F0400CDEE6EC89B` |
| QA installer | `7C773E518E933FA47FB8A5531C6EAEFB5382B009B2CADA48B28CE6B5EA4A8227` |

### Installer qualification

The QA bundle was made from the same stage, without starting the staged
application or the setup executable. The NSIS toolchain was already cached.

```powershell
& ./scripts/build-exe.ps1 -NativeRuntime -Name native-runtime-11 -DepsName native-deps-01 -FromStage
```

The bundle job verified all 17 staged files again, checked the installer
manifest, clean-machine hook, version and QA identity and wrote one x64
setup file (11,752,517 bytes, product version 0.3.0). Peak job commit was
251.2 MiB. An independent readback confirmed its hash and all six prior
release checksums. No binary is committed. This is an isolated test build
of [eeece8a8](https://github.com/jirawatp/Vayun/commit/eeece8a87c0adce539e88169740183793ea70f05).

## Boundaries

The separate native package was built and audited, never launched or
installed. The ordinary installer still includes the compatibility worker.
A clean Windows VM, loaded-module and child-process checks, live desktop
input, full model weights, audio endpoints, external provider credentials
and installed-client behaviour remain unverified.
Cloud Handoff stays experimental and was not called.

The repository-wide `scripts/test.sh` was not run. Its frontend type check
and Vitest suites were omitted because there were no WebView source changes.
The legacy bridge pytest suite requires a Python environment and covers
unchanged compatibility code. Desktop integration tests `mcp_mode`,
`update` and `doctor` launch additional binaries and were excluded from this
paced library run. Ignored manual, timing, packaged and live cases are
excluded from the pass counts. No Phase 1 benchmark was run. Development
job memory and CPU counters are not application performance results.
