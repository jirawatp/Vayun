# Windows Settings and local frames

## Installation and scope

The in-place update used `93b8ddda` before the subsequent Rust changes.
Cloud Handoff remained experimental. No cloud tests, external services
or live inputs were used. The old desktop was idle when the installer
started. It had six MCP peers and no active worker. The installer exited
with code 0. Settings, avatar and Codex configuration hashes were unchanged.

The installed desktop and launcher matched the verified NSIS payload.
The deployed Python modules matched all 108 sources and none of the
seven previously retired modules returned. The first installed launch
published the endpoint in 28.59 seconds. After a 32-second pause, a new
MCP connection returned all seven Drive tools and an idle status in
76.53 ms. An existing Codex conversation still reported a closed transport.
The update did not restart Codex.

| Artifact | SHA-256 |
| --- | --- |
| Installer | `a42bbf9331602bb9debfde225b5347b62b88a8c7fae9265e5461af2234736c1e` |
| Installed desktop | `b0915270548c5a85c721ad883e10518d561fba8ae9eb921f93cb80e4c5de9579` |

The following changes were developed after installation. No second
upgrade took place. The application version remains 0.3.0.

## Measurement conditions

The [job ledger](jobs.csv) records serial Windows Job Objects limited
to 10% CPU and 1,920 MiB aggregate committed memory. The measurements
use one test binary per run, a single test thread and the same staged
Windows runtime. The Rust test profile had debug symbols disabled.
The test controls were in `src-tauri/src/doctor/settings_bench.rs`, which is only in the history now,
and [frame processing](../../src-tauri/src/native_agent/desktop/frame_bench.rs).
Test output includes [before](before.txt) and [after](after.txt).
Repeated samples run in-process. Neither fixture test captures the desktop.

## Settings

| Uncached status check | Before | After |
| --- | ---: | ---: |
| First check in a new process | 10,013.482 ms | 3.661 ms |
| Warm probe median, 31 calls | Unmeasured | 2.204 ms |
| Warm probe p95 | Unmeasured | 4.044 ms |
| Additional Python interpreters | 1 | 0 |
| Peak commit of the combined benchmark job | 664.2 MiB | 46.6 MiB |
| CPU time of that job | 28.72 s | 13.09 s |

Both results produced the same digest for the full rendered status,
including severity and suggested fix. The previous probe imports a
large part of the agent. The new check inspects the Windows x64 bundle
and recognizes the known missing-backend state. Unusual configurations
retain the complete probe. The fast path cannot diagnose arbitrary
corruption inside a package. The CLI doctor still checks imports.

The first row measures the status query only. It excludes UI startup
and cache hits. The warm loop intentionally bypasses the minute-long
cache. The earlier Python probe ran once to avoid launching interpreters
repeatedly. Job CPU and memory include the test harness and frame
replay. The final harness exercised extra controls, so these job totals
cannot be attributed to one operation or to normal desktop idle usage.

## Frame processing

The input consists of three validated 1040 × 1180 window packets
constructed from two repository screenshots. The third repeats the
second with a distinct capture ID. Both implementations must produce
the same final PNG and geometry. The original run timed three uncached
snapshot decodes at 8.638 ms median, 9.324 ms p95. This workload does
extra work on the repeated image. Use the matched cached control below
for the comparison.

| In-process control, 51 samples each | Median | p95 | Base64 characters returned | PNG bytes available for new OCR |
| --- | ---: | ---: | ---: | ---: |
| Three uncached snapshots | 8.123 ms | 11.565 ms | 491,572 | 368,675 |
| Three snapshots with prior OCR reuse | 6.099 ms | 12.262 ms | 491,572 | 239,475 |
| Three streamed packets, last image only | 5.202 ms | 10.480 ms | 172,268 | 129,200 |
| One image, old decode | 1.274 ms | 2.712 ms | 172,268 | 0 |
| One image, new single-read path | 1.256 ms | 2.033 ms | 172,268 | 0 |

The matched controls run in the same binary against the same byte
sequence. They measure parsing of the simulated driver result, PNG
validation, decoding, fingerprinting, dropping older frames and
preparing the final data. No network transfer or OCR execution occurs.
The counts describe image payloads before MCP framing. The difference
in bytes comes from returning a single view instead of three. Workload
and system load varied. These small samples do not prove a latency
improvement on a live desktop.

Production deliberately spaces frame starts at least 250 ms apart.
This adds at least 250 ms for a pair or 500 ms for a three-frame read
relative to the first start. A single snapshot remains the default.
The stream does not run during planning or after the one read. No
background capture, model, new worker or recording is started for the
stream. The existing C# driver still supplies window captures. Hardware
capture latency, actual OCR, idle CPU under an active stream and
time to an observed postcondition remain unmeasured.

## Reproduction

Run each command separately under the Windows test guard. Use
`CARGO_BUILD_JOBS=1`, `CARGO_PROFILE_TEST_DEBUG=0` and
`CARGO_PROFILE_DEV_DEBUG=0`. Start with the staged release runtime at
`src-tauri/target/release/bridge`. The baseline probe launches one
interpreter with an environment allowlist, an offline local model
identifier and no ping. Choose a quiet period. Wait at least 31 seconds
between launching independent probes.

```powershell
$env:VAYUN_TEST_BRIDGE = (Resolve-Path src-tauri/target/release/bridge).Path
$env:VAYUN_TEST_STATUS = 'before'
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib -- --ignored --test-threads=1 --nocapture measure_packaged_settings measure_local_frame_processing
```

Repeat separately with `VAYUN_TEST_STATUS=after`. For the recorded
samples, compilation used the same Cargo command with `--no-run` and
the resulting test executable ran in a separate guarded job. Repeating
with the final test module also reports the matched cached baseline
and single-frame controls. The CLI doctor and Settings cache hits are
outside the timing window.

## Checks

- `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive`,
  `scripts/check_runtime.py` and the Windows NSIS bundle succeeded on
  the installed revision. The installer and deployed files were verified.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  passed 637 library and 65 integration tests. Eight library tests
  were ignored by the standard run. Two synthetic OCR tests and the two
  manual benchmarks ran separately. The staged input settings test
  also passed. The remaining four ignored cases need manual loopback
  measurements, a voice packaging comparison, audio devices or Qwen.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings`
  and `cargo check --locked --manifest-path src-tauri/Cargo.toml --bins --features mcp-launcher`
  passed on the development sources. New tests exercise early settlement,
  replay, geometry changes, revocation, disconnects, slow preparation,
  cancellation ownership and compatibility with prior clients.
- The [previous same-day full check](../cloud-default/README.md)
  covers the unchanged UI, bridge and build scripts. Those suites were
  not repeated for the Rust-only implementation. No hosted provider,
  real foreground capture, live input or other operating system was
  tested. The new sources were checked locally and have not been
  bundled into another installer.
