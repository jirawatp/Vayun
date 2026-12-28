# Windows migration check 15

This check starts at `b7a2e98c` on `vayun/preview`. It covers the
isolated Windows x64 Rust build and the shared voice checklist.
No installer was launched.

## Conversation only

The native Windows worker connects the existing Duplex microphone and
speaker path to Gemini Live. The local detector decides when to send
16 kHz mono speech. The worker can play a 24 kHz response and interrupt
playback when speech starts again. A provider change or task ends the
voice session. Screen sharing, spoken approvals and desktop tasks are
excluded. The bar can only ask to open a provider selected in Settings.

The Gemini transport uses the existing fixed TLS endpoint and a header
specific to Google. The credential cannot select an address, appear in
the URL or be attached to the other providers. The readiness check and
connection both reject an unsupported `VAYUN_LIVE_MODEL`. Only the
existing default voice model has prices in this port. The hourly
ledger is shared across providers. Missing usage is estimated. There
is no new billing file. See [privacy](../../docs/privacy.md#native-windows-development-package).

The tests exercise the production message processing with an in-memory
transport, synthetic audio, simulated activity and fake playback. They
check fragmented binary messages, strict UTF-8, cancellation, expired
replies, noise, interruptions, reconnection, accounting, refusals,
provider isolation and revoked settings. They never open a microphone
or send audio to Google.

## Collaboration

Claude Code CLI returned `claude-opus-5-6` as the response and usage
model after an unrecognized-model diagnostic. The command requested
`--effort max` and `--settings '{"ultracode":true}'`. The CLI did not
confirm the effective settings. Claude reported working alone without
a parallel workflow. Its estimated cost was USD 4.6496314. The run
took 853.4 seconds with 274.0 MiB of peak committed memory. A first
guard invocation rejected an unsupported timeout before launching
Claude. The successful job used the guard's 900-second maximum.

Claude edited eleven Rust sources in a separate checkout. Codex checked
the change set and source hashes, integrated it, added the readiness
and UI checks and ran the guarded suites. Claude had no shell, device
or Vayun tools.

## Checks

Each process tree ran in its own Windows Job Object. The cap was
10% CPU, 1,920 MiB aggregate committed memory and 32 simultaneous
processes. Jobs were serialized with at least 36 seconds between
launches. Cargo used one worker, offline and locked dependencies,
no incremental compilation and no dev or test debug information.
The Node heap limit was 768 MiB. Live Vayun calls were disabled.

```text
rustfmt --edition 2021 --config skip_children=true <14 changed Rust sources>
cargo clippy --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --tests -- -D warnings
cargo test --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
node node_modules/typescript/bin/tsc --noEmit
node node_modules/vitest/vitest.mjs run --pool=threads --maxWorkers=1 --no-file-parallelism tests/voiceSetup.test.ts tests/voiceSetupPlatforms.test.ts tests/voiceSound.test.ts tests/keptVoice.test.ts tests/voice.test.ts tests/controller.test.ts tests/overlayState.test.ts tests/followUpBox.test.ts tests/settingsView.test.ts
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-agent -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-shell -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --test voice_setup --features native-runtime -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings
```

| Job | Result | Peak MiB |
|---|---|---:|
| Scoped rustfmt | Formatted 14 files | 43.1 |
| Realtime Clippy | Passed | 206.3 |
| Realtime library | 112 passed | 234.7 |
| Native runtime Clippy | Passed | 1,415.3 |
| TypeScript and nine Vitest files | Type check passed, 619 tests passed | 344.4 |
| Native Agent partition | 814 passed, 19 ignored | 1,886.8 |
| Native shell partition | 1,010 passed, 16 ignored | 1,824.2 |
| Native voice setup integration | 15 passed | 1,524.7 |
| Default library | 1,016 passed, 27 ignored | 1,781.7 |
| Default Clippy | Passed | 1,278.9 |

The default suite retained all 1,043 earlier results. Windows again
reported that a process was already absent during cleanup near
`hands::tests::the_agent_puts_the_bar_back_when_its_bridge_exits`.
The test passed.

The two native partitions together passed 1,184 distinct tests with
22 ignored. All 1,196 results from [check 14](migration-14.md) were
retained, plus ten new passes. To stay within the existing job limit,
the hands, notes and settings test modules run in the shell partition
instead of running in both. The normal test selection is unchanged.
The Realtime library retained all 88 earlier passes and added 24. The
UI tests covered the detector-only download and audio-only controls for
Gemini. The default, native and integration counts overlap and should
not be added together.

## Outstanding validation

These Windows jobs do not replace the complete `scripts/test.sh` matrix.
Unchanged driver, vision, Python, packaging and CI suites, unrelated
integration and frontend tests, Linux and macOS checks were not run.
No live provider call, real microphone, speaker playback, desktop control
or clean Windows installation was attempted. Offline fixtures cannot
verify provider acceptance, the device path or actual charges.
OpenRouter and spoken desktop tasks still need the compatibility
worker. Keep the installation unchanged and reserve performance
comparison against `70aabdfa` for the completed phase.
