# Windows migration check 17

This check starts from `8591d05b` on `vayun/preview`. It lets a spoken
request become text in the bar of the isolated Windows x64 voice worker.
A person reads it and presses Run. The installed application remains
unchanged.

## What the person authorizes

Drafts are off. `VAYUN_NATIVE_VOICE_DRAFT=1`, read once when a voice
worker starts, turns them on. No setting, command field or model reply
can. Without it, the instructions, events and tool replies are those of
round 16.

With it, one sentence can leave one `voice_request` with an empty `heard`
and `submit` false. The model must call `intent` with exactly four fields
and quote the whole transcript byte for byte. The worker refuses more
than 512 bytes, several transcripts for one sentence, hidden characters,
line breaks, a leading slash, links, addresses and anything the scrubber
would change. It drops the words on silence, a missing transcript, new
speech, a second waiting sentence, a sentence cut at 30 seconds, a new
connection, voice off, Private mode and any task. The model is told that
nothing was started.

The bar puts the words in an empty box and submits nothing. It keeps text
the person was typing and says so. It ignores a draft while voice is off
or disconnected, during a task, in Private mode or with GPT-Live.

## Collaboration

Claude Code in a cloud Linux container wrote and checked this round. Two
agents wrote `draft.rs` and the session wiring from one agreed interface.
The lead wrote the protocol case and the bar, reviewed both parts and ran
every suite. The person lifted the CPU and memory limits for the cloud
container only. They still apply on the Windows computer.

## Reproduction

The container has no Windows. The Windows code was compiled for
`x86_64-pc-windows-gnu` and its tests ran under Wine 9 with a clean
environment. That is not a Windows result: the release uses MSVC, and
Wine replaces every system service.

```text
rustfmt --edition 2021 --check --config-path src-tauri/rustfmt.toml src-tauri/src/native_voice/cloud.rs
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu --features native-runtime --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu --features native-runtime --lib --no-run
wine vayun_lib-*.exe --exact <names in 8 shards> --test-threads=1
cargo test --offline --locked --manifest-path native/realtime/Cargo.toml
npx tsc --noEmit
npx vitest run
```

| Suite | Result |
|---|---|
| Scoped rustfmt | Passed |
| Native runtime Clippy, Windows GNU target | Passed |
| Application library under Wine, before | 1,197 passed, 22 ignored |
| Application library under Wine, after | 1,223 passed, 22 ignored |
| Voice tests under Wine, four more runs | 80 passed each time |
| Realtime library | 151 passed |
| TypeScript | Type check passed |
| Vitest, all 32 files | 1,379 passed |

All 1,219 earlier test names remain with the same result. The 26 new ones
cover drafts. The first run failed one new test. Its imitation service
acknowledged a sentence after replying to it, and the OpenRouter session
closed as it should. The imitation now keeps the order the service uses.

## Not checked

- Windows itself: the MSVC build, the `qa-agent` and `qa-shell` partitions
  under the job guard, `voice_setup`, and any package.
- A microphone, speaker, key, provider or screen. How often a real model
  quotes the transcript exactly is unknown. Gemini often sends pieces and
  then offers no draft.
- The Python bridge, speech, vision and PowerShell suites. Nothing they
  cover changed.
- Pressing Run while voice is still on. `agent.rs` ends the conversation
  and then finds no worker, as it does for typed text. The next round
  changes this route.
