# Windows migration check 14

This development check starts at `65a2d264` on `vayun/preview`.
The standard Windows feature set is `native-drive`. The separate
`native-runtime` feature includes it. No installer was launched.

## What changed

- Typed foreground Act and Guide on the built-in local Ollama and LM
  Studio profiles can now skip the interpreter in the standard build.
  Startup and admission check the saved mode, local model, microphone,
  voice, input monitoring and policy. A follow-up must still belong to
  the same task, worker, model and mode. A revoked turn cannot be
  restored by switching settings back. Active steering and late changes
  are tested separately.
- A pending MCP Handoff uses a separate text worker for those providers.
  It has no bar notes, previous turn, foreground hint or Drive capture
  channel. The synthetic provider sees only the goal, recent steps and
  a caption. The tests intercept the proposed read and supply a caption
  in memory. Guide shows two example suggestions without input. Act
  asks separately for a click and receives a denial. No real device is
  involved. Other tests stop the Rust worker at its initial prompt.
- Admission in both builds checks a revision recorded when the MCP
  request arrived. A change in sharing, provider, microphone, approval
  route or input monitoring can invalidate a queued request before the
  worker starts. Tests switch the setting back before trying to admit
  the original request. An independent Drive task keeps its own epoch.

## Collaboration

Claude Code CLI wrote the dispatch and follow-up code and tests in
three sources in a detached checkout. Codex checked the scope and
source hashes before integration and consolidated the marker check
with the native worker. The CLI reported `claude-opus-5-6` for the
response and usage. It also printed an unrecognized-model diagnostic.
The invocation requested `--effort max` and
`--settings '{"ultracode":true}'`. Neither effective setting was
reported independently. Its estimate was USD 3.9689506 for this run.
This job took 563.4 seconds and peaked at 282.8 MiB. Claude had no
shell, desktop or Vayun tools.

## Checks

Jobs used the Windows Job Object guard in series with at least 36
seconds between launches. Limits were 10% CPU, 1,920 MiB committed
memory for the whole worker tree, 32 processes at once and one Cargo
worker. The compiler ran with `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0`.
The guard's system pressure checks remained enabled. Live tests and
downloads were off. The first optional preflight deferred formatting
without starting a job. The subsequent preflight required at least
8 GiB of free physical memory and 11 GiB of free commit capacity.

```text
rustfmt --edition 2021 --config skip_children=true <10 changed Rust sources>
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-drive --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-agent -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime,qa-shell -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --no-default-features --tests -- -D warnings
```

| Job | Result | Peak MiB |
|---|---|---:|
| Scoped rustfmt | Formatted 10 files | 45.8 |
| Default Clippy | Passed | 1,279.4 |
| Default library | 1,016 passed, 27 ignored | 1,781.7 |
| Native runtime Clippy | Passed | 1,412.1 |
| Native Agent partition | 909 passed, 19 ignored | 1,907.8 |
| Native shell partition | 1,003 passed, 16 ignored | 1,820.8 |
| Clippy without default features | Passed | 1,285.5 |

Rustfmt excluded the existing large `agent.rs`, `app.rs`,
`app/handoff.rs` and `app/scope_epoch.rs` files to avoid unrelated
reformatting. During the default library run, Windows printed a
process-not-found cleanup message next to
`hands::tests::the_agent_puts_the_bar_back_when_its_bridge_exits`.
That test passed.

Both native partitions include some shared tests. After deduplication,
1,174 tests passed and 22 were ignored. All 1,178 names and statuses
from the two native suites in [check 13](migration-13.md) were present.
The 18 additional tests passed. The default library retained all 1,023
previous results and added 20 passes, including the compatibility voice
case and local Guide coverage already present in the native build.

## Remaining verification

This is a scoped Windows application check. The full `scripts/test.sh`
was not run. Separate UI, Rust integration, Realtime library, vision,
Python, driver, packaging, CI and platform suites were outside this
change. There was no real Vayun network request, mic, keyboard, mouse,
capture or isolated Windows VM installation. These results qualify
neither an installer nor live voice. Unsupported profiles and the
normal package still have Python dependencies. Compare the completed
Phase 1 build against `70aabdfa` before any installation. The job
peaks above measure the test and compile work only.
