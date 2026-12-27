# Local visual Handoff, verification and app notes

On Windows, the branch can now admit a local visual Act task from a
matched MCP Handoff request when both desktop options are on. See the
[selection rules](../../docs/rust-migration.md#local-visual-handoff-on-windows).
The visual path uses the Windows foreground driver. The worker does not
receive an MCP screen stream, a credential or the user's app notes. An
offline test admits a synthetic start and revokes the first question using
a settings change. It fails if a different worker, lookup of local notes
or frame lease is attempted. Other tests check that client-supplied
extra context or a forged approval cannot start the planner.

## Same-app verification

The previous worker asked the local model what to do after every input,
even though the only permissible next action was a read of the same app.
The [new check](../../src-tauri/src/native_agent/planner/verify.rs) records
the receipt and proposes that read locally. It charges the same turn and
does not renew a deadline. The user must still approve a new image.
Separate tests exercise interrupted, rejected, mismatched, missing-image
and over-budget cases. A local visual response may now propose a scroll
or drag only against the current approved image and its exact app. The
driver still checks the window and pixels before any real input.

The [paired test](../../src-tauri/src/native_agent/planner/tests/verification.rs)
starts with a synthetic Notes click and prepares the next proposal in
both paths. It alternates the order, validates history and remaining turns
and counts calls to a simulated model transport. The reference includes
construction of a local text request and decoding a fixed valid reply.
There is no HTTP latency or actual inference. The first measurement is
the first proposal with an existing planner. Subsequent 30 pairs use the
same host. Initialization of the planner, capture, input and time waiting
for permission are outside these proposal timings.

| Operation | First, ms | Warm median, ms | Warm p95, ms |
| --- | ---: | ---: | ---: |
| [Verification via simulated reply](frost-verify.json) | 0.0915 | 0.0256 | 0.0412 |
| [Direct same-app read proposal](frost-verify.json) | 0.0038 | 0.0026 | 0.0035 |
| [Note selection, Python](frost-notes.json) | 0.5050 | 0.2296 | 0.4371 |
| [Note selection, Rust](frost-notes.json) | 4.6825 | 0.1637 | 0.2521 |

The direct proposal required zero simulated model calls instead of one.
These timings only cover the proposal. Verification still needs an
approved read and a subsequent model assessment.

## App names on the local bar

The [20 fixed queries](notes-unicode-cases.json) cover Thai, Chinese
and mixed ASCII names, adjacent characters, punctuation, digits and
marks. Both workers had to return exactly the expected selections on
every batch. One cold selection batch and 30 warm batches exclude
interpreter and host startup. Rust's first batch was 4.1775 ms slower.
The local selector keeps the previous route for unsupported case folding.
These notes apply to the local bar only.

## Local model request

The [visual benchmark](../bench_local_visual.py) uses the same 129,200
byte PNG for the Python ChatWire reference and the Rust visual planner.
Each process prepares one first request and 51 more over a single pipe.
The in-process timer covers building and serializing a request from
prepared base64. Host totals also include fixture checks, communication
and inspection of output. Prompts differ. Both must contain exactly one
copy of the image. The measurements exclude inference, any network
latency and real capture. A cold test process and a worker running inside
an open desktop application have different startup costs.

| Measure | [Python](frost-visual-reference.json) | [Rust](frost-visual-rust.json) |
|---|---:|---:|
| First request, ms | 2.4204 | 0.2699 |
| Warm median, ms | 1.2088 | 0.108 |
| Warm p95, ms | 6.012 | 0.2385 |
| Serialized bytes | 172746 | 173923 |
| Create host, ms | 60.5791 | 13.6852 |
| Host ready, ms | 1643.7848 | 70.7366 |
| Launch through first reply, ms | 1647.6022 | 72.2609 |
| First pipe round trip, ms | 3.5949 | 1.5183 |
| All 51 warm requests, ms | 159.4298 | 55.7449 |
| Close, ms | 163.2876 | 42.5807 |
| CPU through first reply, ms | 453.125 | 62.5 |
| CPU for 51 warm requests, ms | 31.25 | 46.875 |
| Peak working set sum, bytes | 45604864 | 19410944 |
| Peak commit sum, bytes | 29020160 | 4042752 |
| Warm private bytes | 29020160 | 4018176 |
| Warm handles / threads | 261 / 7 | 232 / 8 |
| Processes at sampling / after close | 2 / 0 | 2 / 0 |

**The performance gate is still open.** The Rust request reached a lower
warm median, p95 and peak commit in this run. The warm batch consumed
one additional 15.625 ms CPU accounting increment, used one more thread
and produced a request 1,177 bytes larger. Cold measurements are single
samples. Do not use these figures to infer whole-application performance.
The [packaged comparison](iris-package.md) and
[Drive measurements](selective-drive.md) also retain unresolved regressions.

## Checks on Windows x64, 27 December 2026

Each [job](frost-jobs.csv) used a 10% CPU hard cap and an aggregate limit
of 1,920 MiB committed memory, with one Cargo worker, one test thread
and no overlapping suites. Paced benchmark launches were separated by
at least 33 seconds. Keep the same resource limits when reproducing.

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  passed 828 tests with 20 ignored before adding two timed comparisons.
- `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-fail-fast -- --test-threads=1`
  with the flags from `scripts/windows-rustflags.ps1` passed 828 tests
  with 22 ignored. The timed comparisons used that test executable,
  SHA-256 `0d29a90a9742e2699189338f2be3bad33df5cfd936e827d7341ede9fc3600414`.
- `python -I -B qa/bench_note_selection.py --unicode` passed. Cargo
  rejected a first attempt to pass two test names before the separator.
  With the release command through the config argument followed by
  `-- native_agent::planner::tests::verification::verification_benchmark native_agent::app_notes::comparison::unicode_selection_benchmark --ignored --exact --nocapture --test-threads=1`
  both comparisons passed in one process.
- `python -I -B qa/bench_local_visual.py --reference --out build/frost-visual-reference.json`
  and `python -I -B qa/bench_local_visual.py --rust EXE --out build/frost-visual-rust.json`
  both completed. The runner used Python 3.12 and the reviewed EXE above.
- From `bridge`, `python -B -m pytest -q -p no:cacheprovider tests/test_app_notes.py tests/test_drive_safeguards.py tests/test_plan_runner.py tests/test_gate.py`
  passed 333 tests with an AnyIO pytest deprecation warning.
- `node node_modules/vitest/vitest.mjs run tests/controller.test.ts tests/remoteRouter.test.ts tests/view.test.ts tests/overlayState.test.ts tests/panelKeys.test.ts --pool=threads --maxWorkers=1`
  passed 601 tests across five files.
- After clarifying the remote consent text and adding assertions for both
  the bar and Handoff, the same development test command passed 829 tests
  with 22 ignored. Compared with release, two development-only tests
  check checkout discovery and one release-only test checks isolation.
  The timed paths do not include consent text. The release build was
  not repeated for the subsequent message change.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
  passed. `rustfmt --edition 2021 --config skip_children=true --check`
  passed on the changed Rust modules except the one-line caller in
  `app.rs`, excluded due to unrelated existing formatting.
  `git diff --check` passed.

This focused Windows run skipped the POSIX `scripts/test.sh` wrapper,
the complete Python, script and Vitest suites and TypeScript compilation.
No TypeScript or build scripts changed. The `mcp_mode`, `doctor` and
`update` executable integration suites would launch additional processes
in bursts. Other ignored benchmarks stayed off. Live desktop input,
provider calls, captures, installer and clean-VM verification were outside
the offline run. Cloud Handoff stays experimental. Keep the existing
installation until the functional and performance gates are met.
