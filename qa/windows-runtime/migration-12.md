# Windows migration check 12

The Windows `native-runtime` candidate now has a terminal, bounded
[repeated-click command](../../docs/local-model.md#repeated-clicks-in-the-native-windows-build)
and an audio-only [OpenAI conversation worker](../../src-tauri/src/native_voice/cloud.rs).
The installed application and normal installer are unchanged.

## What the checks cover

- Only a local typed Act request can open a watch agreement. The
  separate planner proposal must match the literal app, target, count
  and duration. The planner is dropped before the first watch prompt.
  A direct request can also restrict matches to an image region.
  Fixtures cover malformed requests, grants for another route, denial,
  stale answers, cancellation, region and control changes, and count limits.
- The audio tests use a synthetic speech detector, PCM and in-memory
  transport. They check setup, spoken replies, interrupting playback,
  speech-only forwarding, broken audio, loss of service, shutdown and
  the spending limit. A simulated desktop request cannot perform an
  action. Device callbacks are scoped to the active worker generation.
  Setup checks include changing the selected voice before a reply,
  muting, provider-specific file requirements and Private mode.
- Codex integrated the contribution from Claude CLI in a separate
  checkout at `a678d5f8`. File editing was limited to the Windows voice
  adapter and the new cloud worker. The first job timed out after 900 s
  with the six files on disk. The review request returned model
  `claude-opus-5-6`. Both launches supplied `--effort max` and
  `--settings '{"ultracode":true}'`. The response did not attest to
  the effective effort or whether a workflow actually ran.
  No Vayun provider or device was used for this collaboration.

## Resource controls

Run one Windows guard job at a time and leave a gap between jobs.
The existing guard capped the job at 10% CPU, 1,920 MiB of committed
memory and 32 simultaneous processes, below the requested 2 GiB.
Cargo used offline locked dependencies, one build worker, a single
test thread, disabled incremental compilation and no debug symbols
in the test and dev profiles. Live test flags were off. These peaks
measure test and compiler jobs, not the installed application's usage.

A single native library test executable exceeded the compiler memory
limit at the default code generation settings and at 512 codegen units.
The guard reported 1,920.3 and 1,921.1 MiB at failure. Both attempts
ended before any test ran. The larger watch state was boxed, an old
inference test was updated to use the scoped search and the shared
test fixtures were made available in both partitions. The first shell
partition lacked mock input and planner helpers and failed to compile.

### Running all the tests on a low-memory host

Use both optional partitions below. Each compiles all product code and
a subset of test modules plus shared tests. They do not change release
behavior. With both flags absent, or with both present, Cargo selects
the usual complete suite. Ordinary Clippy checks use the complete suite.
Shared cases count once. Their union contained 1,158
unique cases, 1,136 passed and 22 explicitly ignored. Comparing names
and results with `reading-tests-11b` accounted for all 1,121 previous
cases and 37 new ones. The local override test's name now refers to
an unspecified provider. Its original assertions remain.

```text
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-agent -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-shell -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --test voice_setup --features native-runtime -- --test-threads=1
cargo test --offline --locked --manifest-path native/vision/Cargo.toml --target-dir src-tauri/target --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path native/vision/Cargo.toml --target-dir src-tauri/target --tests -- -D warnings
node node_modules/typescript/bin/tsc --noEmit
node node_modules/vitest/vitest.mjs run --pool=threads --maxWorkers=1 --no-file-parallelism tests/voiceSetup.test.ts tests/voiceSetupPlatforms.test.ts tests/voiceSound.test.ts tests/keptVoice.test.ts tests/voice.test.ts
```

| Guarded job | Outcome | Peak MiB |
|---|---|---:|
| Native Agent partition | 976 passed, 21 ignored | 1,916.8 |
| Native shell partition | 974 passed, 16 ignored | 1,783.4 |
| OpenAI and existing provider setup integration tests | 15 passed | 1,559.9 |
| Native Clippy, no partition | Passed | 1,409.5 |
| Default library | 996 passed, 27 ignored | 1,805.7 |
| Default Clippy | Passed | 1,263.1 |
| Vision library | 50 passed | 241.1 |
| Vision Clippy | Passed | 162.3 |
| TypeScript and five voice test files | Type check passed, 118 tests passed | 351.6 |

The default library emitted a Windows cleanup message that the fixture
process was already gone. The bridge-exit restoration test passed.
Three shell-only dead-code warnings concerned helpers used by the Agent
partition. They now follow their test modules. The first default Clippy
run flagged the two opt-in driver variants. The driver now compares the
two explicit values just as it did for the original single-click mode.

## Limits of this check

The following checks remain separate. The voice and watch tests did
not use real audio hardware, a real model or desktop input. Live tests
need an approved device, target and provider scope. The unmodified
compatibility bridge, unrelated UI suites and installer scripts were
outside this targeted run. Linux Xvfb, macOS WebKit and workflow lint
belong to their platform or CI jobs. Ignored benchmark and live fixtures
were not activated. No release build, installer, VM deployment or
performance comparison was requested for this checkpoint. Remaining
Agent and voice profiles still need migration before the phase-end
comparison with `70aabdfa`.
