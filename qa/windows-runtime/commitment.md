# Recognizing sensitive wording in existing confirmations

## What changed

The Windows Rust worker checks the proposed operation, the Drive step
title, any explicit positive risk flag and the approved OCR line for a
numbered target. A match can add a short warning to the usual approval
question. The risk check supplies no permission. The approval stays
bound to the same request, with the same denial, stop and input checks.
The warning does not repeat an OCR label. The private preview still
uses the action kind and excludes the client title. The demo test
checks that a proposed string stays out of the simulated question.

The [title and action cases](commitment-cases.json) and
[label cases](commitment-labels.json) include Thai, CJK, Hindi,
Cyrillic and Latin scripts, punctuation, Unicode boundaries,
confirmation wording, prices, metadata and role exceptions.
An actual visual line has the generic role `visual`. This does not
infer a control's true role or open an accessibility session.
The extra role-specific test cases check the Python behavior for
a future source of explicit role information. They do not prove
that OCR can distinguish a product row from a buy button.

## Measurement

[Reference script](../bench_commitment.py) called once normally and
once with `--labels` in the same isolated interpreter. The [Rust test
host](../../src-tauri/src/native_agent/commitment/fixtures.rs) uses the
same order in one optimized process. Each batch runs once then 30 more
times. Expected values are checked outside the measured region.
The first labels batch can reuse code initialized by the first titles
batch. Python imports and module-level regex compilation precede timing.
Rust lazily initializes matchers during the first use. The Python reference
can reuse its existing word cache. The two startup boundaries differ.
See the [raw measurements](commitment-results.json). The median averages
ranks 15 and 16. P95 is rank 29. This comparison excludes model, driver,
window, input, prompt and process launch time.

| Workload per batch | Measurement | Python | Rust release |
|---|---|---:|---:|
| 100 titles and actions | First | 939.90 µs | 17753.90 µs |
| 100 titles and actions | Warm median | 900.60 µs | 39.00 µs |
| 100 titles and actions | Warm p95 | 1470.70 µs | 48.70 µs |
| 70 labels | First | 1959.10 µs | 7795.80 µs |
| 70 labels | Warm median | 994.50 µs | 159.15 µs |
| 70 labels | Warm p95 | 1325.30 µs | 269.70 µs |

All 170 synthetic cases agreed. In this workload Rust had slower
first-use timings for both functions. Warm medians and p95s were
lower than the Python reference. Warm results do not cancel the
first-use cost. The label comparison measures the role-aware function
in isolation. The separate raw OCR check is covered by unit tests and
is outside these timings.

## Simulated Drive

The [Windows Demo harness](../bench_ui_demo.py) uses one release
test host and an isolated temporary profile. The first simulated task
is followed by two warm tasks. Each runs two simulated reads with
one-second delays, refuses one simulated click and exercises pause,
resume and finish. Neither a real driver nor a language model is used.
The Dictation setting matches the [earlier run](dictation.md), with
no microphone access. The comparison is against the archived Rust
trace for this exact workload. Other code changed between the two
builds. It cannot isolate a cause for any difference.

Refusal time includes reaching the confirmation, a simulated decline
and receiving the matching result. The step uses an ordinary title,
so this verifies retention of the normal confirmation. Separate Rust
tests cover warnings and disallowing automatic execution on either
side of the classification. Counts are cumulative. The memory samples
are taken from the process tree. Peak commit is the sum of individual
peaks at the last sample. Two warm tasks cannot establish a p95 or
rule out a leak.

| Simulated Drive | [Earlier](quill-drive-rust.json) | [Current](grove-drive-rust.json) |
|---|---:|---:|
| Process creation, ms | 11.419 | 10.411 |
| Ready, ms | 44.318 | 37.080 |
| First task after ready, ms | 2009.640 | 2015.031 |
| First refusal, ms | 0.495 | 4.049 |
| Warm refusal median, ms | 0.996 | 0.560 |
| Warm done median, ms | 2022.412 | 2007.330 |
| Close, ms | 8.359 | 5.563 |
| Total CPU, ms | 15.625 | 46.875 |
| Private bytes | 3497984 | 4640768 |
| Sum of peak commits, bytes | 3825664 | 5038080 |

Both traces verified three tasks with six reads, three declined
actions, three pauses and three resumes. Neither left a worker or
started Python inside the measured host. The first refusal took
3.554 ms longer. Warm refusal and finish improved in the two samples.
CPU time increased by 31.25 ms and summed peak commit increased by
1,212,416 bytes. These increases block installation. They do not
establish which function caused the extra work.

## Coverage limits and checks

- Before changing the warning, the shared fixtures passed in the
  interpreter. `python -I -B qa/bench_commitment.py` and the
  `--labels` variant used one process with the checkout module.
- The first test for refusing a warning expected the result before the
  normal thinking event. The corrected assertion checks both events
  in order, the exact step ID, the outcome and the absence of a driver or timer.
- The first shared-case run matched all reference decisions. Further
  tests exposed missed text in long Thai titles and bracketed labels
  on the new path. Their checks failed before the fix. The warning now
  handles the byte size of 180 Unicode characters and scans raw visual
  wording as well as the role-aware form. Bracketed OCR lines can
  intentionally warn more often than the metadata-aware label rule.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1` was run under the Windows guard. The final development run passed 799 tests with 19 ignored.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings` passed.
- With the project's Windows Rust flags, `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-fail-fast -- --test-threads=1` passed 798 tests with 19 ignored. One release-specific runtime directory check replaces two development checkout tests.
- The same command with `native_agent::commitment::fixtures::warning_benchmark -- --ignored --exact --nocapture --test-threads=1` in place of the final test arguments runs the timed Rust comparison separately.
- `python -B -m pytest -q -p no:cacheprovider tests/test_gate.py` in the bridge directory passed 208 tests with one AnyIO deprecation warning about pytest's CallSpec2 alias.
- `qa/bench_ui_demo.py --drive --dictation --rust <release host> --out <report>` used release test host SHA-256 `75CA28F0E16F748289DE30C0964ED03ED406834C4D92819F7991FD5FB65E7869`.
- `node node_modules/vitest/vitest.mjs run tests/view.test.ts tests/overlayState.test.ts tests/panelKeys.test.ts --pool=threads --maxWorkers=1` passed 450 tests in three files.

The [job record](grove-jobs.csv) includes the earlier failed attempts.
All builds, test executions and benchmarks were serial under
`scripts/test_windows.py`. The job CPU hard cap was 10%, maximum
job commit 1,920 MiB, with one Cargo job and one Rust test thread.
Benchmark host launches were spaced more than 31 seconds apart.

The Unix test wrapper was replaced by targeted Windows commands.
Other ignored cases, the complete frontend and bridge suites and
build-script tests were not run in this increment. No UI or packaging
code changed. Repeated binary integration runs for `mcp_mode`, `doctor`
and `update` were deferred to avoid launching executables in bursts.
Real desktop input, live models and installer checks were out of scope
for these offline fixtures. Neither label equivalence on all possible
inputs nor full installer performance has been established. Python
still owns the legacy gate and the selective confirmation policy.
