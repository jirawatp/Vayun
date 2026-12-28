# Windows migration check 10

The check covers a local read of the current window and the provider
state machines for realtime voice and planning. It does not authorize
a release, an installer update or a benchmark comparison.

## What ran

The Windows Job Object limited the process tree to 10% CPU, 1,920 MiB
of committed memory and 32 simultaneous processes. The build used
one Cargo job, no incremental compilation, no debug symbols and one
test thread. The final runs launched Cargo directly under the guard,
with 36 seconds between jobs. Each library has a separate test process.
The CLI collaboration finished before the first build started.

```powershell
cargo clippy --offline --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --tests -- -D warnings
cargo test --offline --locked --manifest-path native/realtime/Cargo.toml --target-dir src-tauri/target --lib -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime -- --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings
```

The first Clippy run rejected constant-size `chunks_exact` in the
upsampler. Production and test code now use `as_chunks::<2>()`.
Clippy subsequently passed for both desktop configurations. Compiling
all library tests into the same binary with 128 codegen units failed
in LLVM at the job memory limit. The guard recorded 1,920.2 MiB.
No tests from that attempt count toward the results.

The final arrangement compiles realtime separately, using the same
strict JSON visitor as MCP, and uses the standard test profile for
code generation. Cargo created the new local package's lockfile offline
on the first lint run. The other commands require locked dependencies.

| Suite | Passed | Failed | Ignored | Peak job commit (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Realtime library | 53 | 0 | 0 | 261.7 |
| Desktop with `native-runtime` | 1,081 | 0 | 22 | 1,880.1 |
| Compatibility desktop | 992 | 0 | 27 | 1,754.0 |

The two desktop suites share tests. Their counts are reported separately.
All three final Clippy runs passed with warnings denied. The peak job
commit was 312.6 MiB for realtime, 1,368.2 MiB for the isolated desktop
and 1,258.6 MiB for the compatibility build. The shared JSON visitor
matches the previous MCP parser apart from its module visibility.

## Coverage

- A synthetic monitor and foreground pin exercise separate local identification
  and image approvals, the shared deadline, denial, stale replies, pauses,
  resumption and a changed window. A synthetic pin cannot capture pixels.
  Directory cases distinguish a pinned process from the display name a user
  selected in Private. The restricted driver still requires matching opaque
  identifiers, native windows and a complete foreground result.
- Artificial audio and events exercise turn boundaries, one-picture consent,
  interruptions and replayed responses, utterances and calls. The tests keep
  transcripts separate from proposed intents. They check redacted diagnostics
  and extreme token counts.
- Planning tests exercise the OpenAI and Qwen message formats, reply identity,
  malformed calls, missing usage, timeouts and spending limits. All messages
  are constructed in memory. No session is connected to an external provider
  or a desktop action.

## What remains

The full `scripts/test.sh`, the standalone integration executables, packaging,
legacy Python and WebView suites were not run. This change is confined to
Rust and documentation and the machine must avoid repeated executable starts.
Ignored timing, live, manual and packaged checks remain unverified. No live
window, actual microphone, provider key, network transport, native installer,
upgrade, rollback or clean VM was exercised by the Vayun checks.

The standard package still includes Python. The comparison with the
[Phase 1 baseline](../../docs/rust-migration.md#functional-checks-and-phase-benchmarks)
is deferred until all Python dependencies have been removed. Guard figures
measure development workloads only.
