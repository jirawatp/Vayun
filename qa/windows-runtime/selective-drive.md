# Selective Demo Drive and manual review on Windows

This Phase 1 change moves the simulator profile with Confirm All disabled
to the in-process worker. Real native input still requires a separate
approval. The full package still needs Python for other routes, including
the previous simulator when chosen explicitly. No installer was run.

## Matched simulation

The [test client](../bench_ui_demo.py) used the same optimized
[host](../../src-tauri/src/agent/demo_bench.rs) for both workers.
The host SHA-256 was `67D24B7E24F9D8AAC899835EF8F58C5FC90B1694BFD09B08D122305A2B060B94`.
The staged reference uses the previous Python worker. Its gate, authorizer,
driver, Drive input guard, notice detector and session sources were
byte-identical to the checkout. Each run started with an empty profile,
Dictation selected and no microphone, model, desktop, keys or real input.
The client sends only fixed simulated operations. Its only answer is No.

One cold task and two warm tasks ran in each family. Each task returned
two simulated reads, a declined Delete request, pause and resume, and a
simulated Check click without another prompt. Each of the three simulated
steps has a one-second timer. The client verified every event and twelve
step results per family before accepting the timing. Both families drained.
The reference used one Python worker and Rust used none.

| Simulated Drive | [Python](sky-drive-reference.json) | [Rust](sky-drive-rust.json) |
|---|---:|---:|
| Process creation, ms | 9.954 | 9.848 |
| Ready, ms | 36.599 | 77.332 |
| Launch to first response, ms | 478.632 | 77.932 |
| First task after ready, ms | 3583.568 | 3029.202 |
| First refusal, ms | 32.445 | 3.694 |
| First ordinary click, ms | 1017.551 | 1001.438 |
| Warm refusal median, ms | 32.380 | 0.516 |
| Warm ordinary click median, ms | 999.803 | 1009.236 |
| Warm done median, ms | 3108.042 | 3024.146 |
| Close, ms | 10.892 | 5.950 |
| Total CPU, ms | 671.875 | 15.625 |
| Private bytes | 31891456 | 4358144 |
| Sum of peak commits, bytes | 40792064 | 4960256 |
| Processes at last sample | 4 | 2 |

Ready measures the test host before the first request. Launch to first
response also includes worker startup. The ready interval was longer in
the Rust sample and the warm simulated click was about 9.4 ms slower.
First response, warm task completion, sampled private memory and CPU
improved. The CPU counter has coarse resolution. Private bytes and the sum
of process peak commits are from the last measurement before closing the
family. The peak sum need not have been committed simultaneously.
Two warm observations cannot estimate a tail percentile. This comparison
does not measure WebView startup, the installed app or real desktop input.
It does not establish a performance pass.

## Manual review on the real Drive route

The native session checks returned text after scrubbing. It pauses when
an approved named-app observation reports a verification request or
rate limit. The reason never copies the source line. A numeric Retry-After
uses a monotonic deadline. The user must resume the task explicitly and
approve a new full read of the same app. Missing OCR rows leave the
observation invalid. Tests use synthetic text only. No real service or
desktop was contacted.

The [checkout reference](../bench_drive_notice.py) and optimized Rust
test each verified all [27 shared cases](drive-notice-cases.json) in
one first batch and 30 warm batches. These measurements cover only
classification of prepared text. Module imports, process startup,
the user wait and OCR are excluded. Rust's first batch includes lazy
initialization of the expressions. The Rust-only tests also check the
native visual and status rows.

| Batch of 27, ms | [Python](sky-notice-python.json) | [Rust](sky-notice-rust.json) |
|---|---:|---:|
| First | 0.313 | 2.5636 |
| Warm median | 0.17625 | 0.0441 |
| Warm p95 | 0.3263 | 0.0515 |

## Checks

See the [Windows Job Object ledger](sky-jobs.csv). Every test and build
used the existing limiter with a 10% hard CPU cap, a 1,920 MiB job commit
limit, one Cargo build job and one test thread. Jobs ran serially with
spaced launches and two memory readiness checks. No security settings
were changed.

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  first passed 803 and failed one new case. The test supplied the wrong
  syntax for a global click. After correcting the example and adding
  review tests, 812 passed and 19 were ignored.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings` passed.
- The same library suite with `--release --config src-tauri/native-release.toml`
  and the Windows release flags passed 811 with 20 ignored. The release
  build included the long Thai prompt assertion and separate timing test.
- `qa/bench_ui_demo.py --drive --selective --dictation` with `--reference`
  then `--rust`, each pointing at the release library test executable.
  Both passed. The report paths were fresh files in `build/`.
- `qa/bench_drive_notice.py` and the ignored release test
  `native_agent::drive_notice::tests::notice_benchmark` both passed.
- `python -B -m pytest -q -p no:cacheprovider tests/test_gate.py tests/test_drive_input.py tests/test_drive_notice.py tests/test_drive_safeguards.py tests/test_driving.py`
  in `bridge` passed 378. The AnyIO plugin printed a pytest deprecation warning.
- `node node_modules/vitest/vitest.mjs run tests/view.test.ts tests/overlayState.test.ts tests/panelKeys.test.ts --pool=threads --maxWorkers=1`
  passed 450 tests across the three files.
- `rustfmt --edition 2021 --config skip_children=true --check` passed
  for the modified native agent modules and the Demo test host.
  The existing mixed formatting in `app.rs` was left alone.
- Peak job memory was 1,820.5 MiB. The failed first run is included.

On Windows the relevant suites ran individually. The Unix wrapper and
the full TypeScript type check, other UI tests and unrelated Python and
script suites were skipped for this native worker change. The ignored
benchmarks outside these two traces and the `mcp_mode`, `update` and
`doctor` process tests were skipped to avoid repeated executable launches.
No real input, API requests, speech, VM, installer, packaged desktop or
live service checks were performed. Cloud Handoff remains experimental.
