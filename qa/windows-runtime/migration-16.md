# Windows migration check 16

This check starts from `4c698b3a` on `vayun/preview`. It covers
OpenRouter in the isolated Windows x64 voice worker. The installed
application remains unchanged.

## What the person authorizes

Selecting OpenRouter and activating cloud voice on an idle bar permits
two paid requests for the same speech. The bar explains both before
activation. Realtime audio goes over WebSocket. The transcription
request uses HTTPS with a single 16 kHz PCM WAV encoded in JSON. The
language hint goes with the transcription only. Both fixed OpenRouter
addresses restrict routing to OpenAI and use the OpenRouter credential.
The Decision Model and OpenAI keys cannot substitute. The app checks
the saved voice, input scope and detector before opening. See
[privacy](../../docs/privacy.md#native-windows-development-package).

The separate transcription path has one request in flight, a bounded
sentence queue, an eight-second timeout and a 256 KiB response limit.
The worker matches replies to turns, ignores in-band transcripts,
drops late replies, and charges for an outstanding request even if the
connection closes before usage arrives. Cancellation stops the pending
request. The tests substitute memory transports and synthetic PCM.
They exercise queue ordering, provider isolation, body and response
limits, malformed messages, cancellation, budget exhaustion and
reconnection. No desktop action is authorized by a conversation.

## Collaboration

Claude Code worked in a separate checkout with access to two Rust
source directories for edits and no shell, credentials or device tools.
Its CLI returned `claude-opus-5-6` in response and usage data after
an unrecognized-model diagnostic. The invocation requested
`--effort max` and `--settings '{"ultracode":true}'`. Claude reported
a second agent participated in the review. No separate effective
settings were returned. The CLI estimated USD 10.2294184 for this job.
The job took 844.5 seconds and peaked at 299.0 MiB. Codex verified all
fourteen source hashes, integrated the changes, implemented setup checks
and UI disclosure, and ran the guarded suites.

## Reproduction

Jobs used the existing Windows Job Object guard in series, with at
least 36 seconds between launches. Each tree was limited to 10% CPU,
1,920 MiB committed memory and 32 simultaneous processes. Cargo ran
offline and locked with one worker, one test thread, incremental builds
off and no dev or test debug information. Node used a 768 MiB heap
limit. The application had live calls disabled.

```text
rustfmt --edition 2021 --config skip_children=true <17 changed Rust sources>
cargo clippy --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --tests -- -D warnings
cargo test --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
node node_modules/typescript/bin/tsc --noEmit
node node_modules/vitest/vitest.mjs run --pool=threads --maxWorkers=1 --no-file-parallelism tests/voiceSetup.test.ts tests/voiceSetupPlatforms.test.ts tests/voiceSound.test.ts tests/keptVoice.test.ts tests/voice.test.ts tests/controller.test.ts tests/overlayState.test.ts tests/followUpBox.test.ts tests/settingsView.test.ts
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-agent -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-shell -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --test voice_setup --features native-runtime -- --test-threads=1
```

| Suite | Result | Peak MiB |
|---|---|---:|
| Scoped rustfmt | Formatted 17 files | 44.2 |
| Realtime Clippy | Passed | 219.1 |
| Realtime library | 151 passed | 249.8 |
| Native runtime Clippy | Passed | 1,439.3 |
| TypeScript and nine Vitest files | Type check passed, 622 tests passed | 347.7 |
| Agent partition | 804 passed, 19 ignored | 1,897.2 |
| Shell partition | 1,019 passed, 16 ignored | 1,846.6 |
| Voice setup integration | 15 passed | 1,535.8 |

The first application lint job (1,413.9 MiB) rejected a one-element
loop in an availability test. The revised test explicitly checks all
providers according to architecture. The first Agent compile (1,530.7
MiB) lacked the shared Decision Model fixtures after partitioning.
Restoring them in both builds fixed the missing imports. Only the keys
and history test modules moved to the shell partition. Production and
unpartitioned test selection do not depend on these two test flags.

Comparing unique names and statuses to [check 15](migration-15.md),
the native application retained every previous test with 13 additional
passes. The union is 1,197 passed and 22 ignored. Realtime retained all
112 previous tests and added 39. Frontend checks added three tests.

## Outstanding verification

The scoped Windows checks excluded the full `scripts/test.sh` matrix,
the default compatibility feature suite, unrelated frontend and
integration tests, driver, vision, Python, CI and installer tests,
Linux and macOS. No live keys, real network connection from Vayun,
mic, speaker, capture, real input or clean VM installation were used.
All four cloud conversation providers have offline coverage. Spoken
tasks, the remaining planner profiles and distribution still require
work. This is not an application benchmark. Retain the installed copy
until Phase 1 passes comparison with `70aabdfa`.
