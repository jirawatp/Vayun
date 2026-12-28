# Windows migration check 13

This check starts from `dbbf9d86` on `vayun/preview`. It covers the
isolated Windows Rust build, not a default installer rollout. The
installed copy was not replaced.

## What changed

- A completed typed Act task on the hosted bar can receive a follow-up
  on the same worker. The new turn requires an explicit foreground mode,
  an exact match to the previous request and summary, and fresh network
  consent. A single in-memory digest binds the previous result to the task
  ID, provider and model. The tests check consent, revocation, disallowed
  origins, changed text, rejection, replay, language and the text payloads
  for Chat Completions, Messages and Qwen. The first action still needs
  a read. No remote Handoff mode or model key was enabled.
- A longer local visual task can request `locate_for_plan`. Three separate
  approvals cover processing, capture and the one-time return of a position
  to the local model. The production path uses the pinned GUI-Actor
  search. The tests supply a synthetic point and assert the full outgoing
  JSON, rejection of direct input or a read of another app, a new read
  prompt for the same app, interruptions, expiry and stale answers.
  Terminal `/locate`, single clicks and watches retain their existing scope.
- The audio-only Windows bar can now use Qwen. Tests use an in-memory
  transport, simulated detector and synthetic PCM. They exercise the
  manual audio protocol, workspace binding, region-based usage estimates,
  interruption, renewal and refusal of screen sharing. Setup tests check
  saved provider changes during the model check, local assets and
  provider-specific credentials. The task provider and Decision Model
  cannot redirect a voice worker.

## Collaboration

Codex integrated four Rust sources from a separate checkout of the same
commit. Claude Code CLI returned `claude-opus-5-6` in its model usage
report. The invocation requested `--effort max` and
`--settings '{"ultracode":true}'`. The CLI did not confirm either setting
separately. It emitted an unrecognized-model diagnostic and reported
USD 3.9236584 for this run. This is the CLI estimate, not a receipt.
Claude had no shell or device tools and did not run the checks.

## Reproduction

Run one Windows guard job at a time with a gap between jobs. The
aggregate job limits were 10% CPU, 1,920 MiB committed memory and
32 concurrent processes. Cargo ran offline, single-worker, with
`CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0` and
`CARGO_PROFILE_TEST_DEBUG=0`. Live tests and downloads were disabled.
The TypeScript and Vitest commands ran serially in one job with a
38-second gap. Node used a 768 MiB old-space limit.

```text
cargo test --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-agent -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-shell -- --test-threads=1
cargo clippy --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --test voice_setup --features native-runtime -- --test-threads=1
node node_modules/typescript/bin/tsc --noEmit
node node_modules/vitest/vitest.mjs run --pool=threads --maxWorkers=1 --no-file-parallelism tests/voiceSetup.test.ts tests/voiceSetupPlatforms.test.ts tests/voiceSound.test.ts tests/keptVoice.test.ts tests/voice.test.ts tests/controller.test.ts tests/overlayState.test.ts tests/followUpBox.test.ts tests/settingsView.test.ts
```

## Results

| Job | Outcome | Peak MiB |
| --- | --- | ---: |
| Claude CLI | Completed | 300.4 |
| Rustfmt on selected files | Completed | 45.6 |
| Realtime library | 88 passed | 227.5 |
| Realtime Clippy | Passed | 191.7 |
| Native application Clippy, all tests | Passed | 1,383.4 |
| Native Agent partition | 902 passed, 19 ignored | 1,873.6 |
| Native shell partition | 988 passed, 16 ignored | 1,803.7 |
| Default library | 996 passed, 27 ignored | 1,764.8 |
| Default Clippy | Passed | 1,263.8 |
| Native voice setup integration | 15 passed | 1,547.7 |
| TypeScript and nine Vitest files | Type check passed, 617 tests passed | 340.7 |

Windows printed a process-not-found cleanup message during the default
library test for restoring the bar after the bridge process exits.
That test passed.

The first application lint check (1,355.5 MiB) identified a missing provider field in
an old test backend. The first Agent run (1,872.2 MiB) had 901 passes and one failure.
The test had expected every byte in a frame to be the synthetic activity
marker. The device fixture sets only its first byte. The corrected test
compares both full frames with the exact device payloads.

The native library suite ran in the two [existing partitions](migration-12.md#running-all-the-tests-on-a-low-memory-host).
Additional independent UI, layout, voice and remote tests now run only
in the shell partition when splitting. They remain selected when running
without either partition flag. Comparing test names and statuses with
`voice-agent-12d` and `voice-shell-12e`, accounting for the module rename
from `voice_setup::packaged::openai` to `voice_setup::packaged::cloud`,
found all 1,158 previous cases unchanged and 20 new passing cases.
The union contained 1,156 passes and 22 ignored cases. Shared tests were
counted once. Realtime library, setup integration and frontend tests are
separate from this total.

## Outstanding checks

The full `scripts/test.sh` was not run. The scoped Windows checks above
exclude the remaining UI and Cargo integration tests, the Python bridge,
build scripts, driver patches, workflow lint and the unchanged vision
crate. No Linux Xvfb replay, remote Linux safety run, macOS WebKit check
or clean-machine Windows installer run took place. There was no live
Vayun provider, device, capture, desktop input or GUI-Actor inference.
These checks cannot establish live compatibility, timing or billing.

The normal package still depends on Python. Remaining work includes
spoken desktop tasks, other voice providers, unsupported planner and
policy combinations and distribution. Phase 1 performance is to be
compared against `70aabdfa` after migration. The peaks here measure the
compiler and test jobs and do not substitute for that comparison.
