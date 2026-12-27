# Windows local task changes and speech setup

## Scope

This comparison uses the same [offline Thai follow-up](../bench_local_follow_up.py)
as the [previous release host](reply-language.md). Each executable was
started once with an isolated profile. Act, Dry run and Guide each have
one first request and 30 warm repetitions. The test stops at consent.
Only Act is the first request in the process. The first Dry and Guide
requests reuse the same host. A launch here is the test executable,
not the installed desktop. One launch cannot establish a typical cold cost.

Preparation ends at the local confirmation question. Stop is timed
separately. CPU and I/O are cumulative in the process group. Memory is
in bytes. Peak commit is the sum of process peaks at the sample. A
sampled maximum cannot rule out a short spike or a leak during real use.
This workload checks the shared route. It does not measure model time,
microphone latency, approval turnaround or streaming throughput.

| Thai session, release host | [Before](reply-release.json) | [After](wind-release.json) |
|---|---:|---:|
| process create ms | 1430.970 | 11.967 |
| ready ms | 1464.544 | 46.877 |
| launch through first trial ms | 1466.759 | 49.543 |
| close ms | 33.301 | 34.371 |
| act prepare first, µs | 1772.400 | 2223.700 |
| act prepare warm median, µs | 16.050 | 15.300 |
| act prepare warm p95, µs | 28.500 | 65.300 |
| act stop first, µs | 5.200 | 5.600 |
| act stop warm median, µs | 2.000 | 2.000 |
| act stop warm p95, µs | 4.200 | 4.300 |
| act cpu ms | 31.250 | 31.250 |
| act private | 3432448 | 3768320 |
| act peak commit sum | 3768320 | 3792896 |
| act handles | 232 | 232 |
| act threads | 8 | 8 |
| act read bytes | 12153 | 528 |
| act write bytes | 527 | 528 |
| dry prepare first, µs | 884.700 | 872.800 |
| dry prepare warm median, µs | 14.350 | 22.800 |
| dry prepare warm p95, µs | 39.300 | 80.300 |
| dry stop first, µs | 5.700 | 6.800 |
| dry stop warm median, µs | 1.900 | 2.100 |
| dry stop warm p95, µs | 3.900 | 4.200 |
| dry cpu ms | 31.250 | 31.250 |
| dry private | 4067328 | 3776512 |
| dry peak commit sum | 4091904 | 4116480 |
| dry handles | 232 | 232 |
| dry threads | 8 | 8 |
| dry read bytes | 12171 | 546 |
| dry write bytes | 1011 | 1012 |
| guide prepare first, µs | 580.700 | 955.900 |
| guide prepare warm median, µs | 14.450 | 14.600 |
| guide prepare warm p95, µs | 34.000 | 22.700 |
| guide stop first, µs | 3.700 | 6.300 |
| guide stop warm median, µs | 2.000 | 1.900 |
| guide stop warm p95, µs | 3.700 | 3.100 |
| guide cpu ms | 31.250 | 31.250 |
| guide private | 3608576 | 3620864 |
| guide peak commit sum | 4096000 | 4120576 |
| guide handles | 232 | 232 |
| guide threads | 8 | 8 |
| guide read bytes | 12193 | 568 |
| guide write bytes | 1500 | 1500 |

The launch was faster in this one run. The cost of creating the process
alone moved by 1.419 seconds. That variation cannot be attributed to
the code change. The Dry median and p95, Act p95, first Guide request,
close time and sampled peak commit increased. CPU samples were unchanged.
Both runs ended without a leftover process. This is not a passing gate.

## Function checks

- A new test first reproduced the short approval path on the in-progress
  change. The final code uses the existing full-panel review for a
  revised task. The dispatcher test checks the same running worker,
  pause and resume, stale answers and refusal. A simulated visual model
  checks that a discarded click becomes a fresh read, that only one
  approved image accompanies the edited goal and that the original
  deadline and request allowance still apply.
- Dictation tests use submitted text in Windows Act. They exercise
  routing with microphone and live voice settings. No microphone is opened.
- The OSSS adapter tests open an actual named Windows mapping filled
  with synthetic pixels. They cover the handshake, invalid sizes,
  identity, revocation and cleanup. The adapter is test-only.
  The [previous decoder timings](region-reader.md) exclude mapping
  setup and are not timings for the Windows adapter.
- Checkout speech setup checks metadata. The fixture covers a virtual
  environment and a bundle in the same tree. No asset download was made.

All builds, tests and benchmarks were serial under the [Windows process
guard](../../scripts/test_windows.py). CPU was limited to 10% and job
commit to 1,920 MiB, with one Cargo job and one Rust test thread. The
[ledger](wind-jobs.csv) includes failed attempts. The first Clippy run
over tests flagged an integer ceiling expression in a stream assertion.
The equivalent `usize::div_ceil` assertion retains the expected count.
Executable benchmark runs were spaced at least 31 seconds apart.
The first release command uses the project's Windows Rust flags and
`--config src-tauri/native-release.toml`, also used for the following
release commands.

## Checkout speech status

One reference invocation used the checkout Python module in an isolated
profile. Rust checked the same checkout first once, then 30 times in
this test process. The complete status objects and missing byte totals
agreed. No model was installed, opened or downloaded. Python took
246.9766 ms including launching the interpreter. Rust took 0.5692 ms
for the first call, then 0.1407 ms median and 0.2224 ms p95.
There is no warm Python series. Neither this metadata comparison nor
these timings validate live speech inference or atypical package roots.

## Checks run

- `cargo check --tests` during development and `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1` passed in development. The latter had 771 passes and 16 ignored before the checkout comparison was added.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings` and the `--tests` version passed after fixing the test lint.
- `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-run` produced SHA-256 `3083CD0454CAC50662E3B6F65397A974F1BF11DFAC0BBB31913FD790ED2B53EA`.
- Same release command with `--no-fail-fast -- --test-threads=1` replacing `--no-run` passed 771 tests with 17 ignored. The separate `voice_setup::packaged::tests::compare_checkout_status -- --ignored --exact --nocapture --test-threads=1` passed once.
- `qa/bench_local_follow_up.py --rust <test-host> --thai --out <report>` used a single launch.

The Unix wrapper, full Python and frontend suites were skipped for this
Rust-only Windows change. Repeated-process binary integration tests,
installer and upgrade checks were deferred to avoid repeated launches
and changing the installed app. Other ignored benchmarks and real input,
live model, network, camera, microphone and desktop tests were not run.
No service credentials, installed settings or production binaries were
changed. The [desktop results](iris-package.md) still block installation.
