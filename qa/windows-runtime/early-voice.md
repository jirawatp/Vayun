# Windows decisions on partial speech

The packaged speech library now evaluates the early-start threshold
while it checks the same utterance for a short hold. The initial
normalization is shared. Word counts use the boundaries from NFKC
and lowercase. The hold check uses full case folding. The two forms
can differ for dotted I, Greek letters, combining marks and apostrophes.
Filler syllables do not count. An invalid or incomplete result cannot
start a task. The live session still decides when early start is
enabled, how to handle an interruption, and whether a task may run.

[Reference](early-voice-before.json) and [candidate](early-voice-after.json)
use the same staged Windows interpreter, one host per revision, with
the existing Rust hold rule. The reference counts meaningful words in
Python. The candidate evaluates both predicates in Rust. Each of the
31 trials checks 34 partial sentences. Timings are per group of inputs.
No audio device, provider call or user text is involved. The check does
not measure microphone, recognition, network or desktop latency.

| Metric | Before | After |
|---|---:|---:|
| Process creation (ms) | 9.647 | 12.898 |
| Ready (ms) | 1254.15 | 1588.778 |
| Launch through first trial (ms) | 1256.652 | 1590.714 |
| threshold cold (µs) | 918.7 | 1431.1 |
| threshold warm median (µs) | 34.95 | 20.15 |
| threshold warm p95 (µs) | 69 | 39.1 |
| controls cold (µs) | 42.1 | 46.4 |
| controls warm median (µs) | 32.3 | 22.3 |
| controls warm p95 (µs) | 43.7 | 40.1 |
| unicode cold (µs) | 1242.6 | 68.3 |
| unicode warm median (µs) | 44.3 | 26 |
| unicode warm p95 (µs) | 71.9 | 46.7 |
| cold wall time (ms) | 2.391 | 1.815 |
| warm wall time (ms) | 4.018 | 2.666 |
| Close (ms) | 49.21 | 575.389 |
| cold CPU (ms) | 171.875 | 203.125 |
| cold private (MiB) | 23.094 | 22.465 |
| cold working set (MiB) | 38.348 | 37.484 |
| cold peak commit sum (MiB) | 28.492 | 27.621 |
| cold peak working set sum (MiB) | 43.148 | 42.332 |
| warm CPU (ms) | 15.625 | 0 |
| warm private (MiB) | 23.094 | 22.465 |
| warm working set (MiB) | 38.352 | 37.484 |
| warm peak commit sum (MiB) | 28.492 | 27.621 |
| warm peak working set sum (MiB) | 43.148 | 42.332 |
| Warm processes | 2 | 2 |
| Warm python | 1 | 1 |
| Warm handles | 249 | 249 |
| Warm threads | 7 | 7 |
| Warm read bytes | 3196338 | 3249200 |
| Warm write bytes | 1251 | 1250 |
| Surviving children | 0 | 0 |

All three warm medians and p95 values fell. The observed worker also
used fewer private bytes. **The performance gate failed.** Startup,
two cold groups, cold CPU, cumulative reads and close time rose.
There was no surviving worker. This is one process launch per version.
CPU counters have coarse resolution and peak sums combine maxima.

The library grew by 7,168 bytes, and the two script files grew by
571 bytes combined. The net increase was 7,739 bytes. The release
DLL SHA-256 is
`DBF4F134D876E59C0BA070E872CB9DFA23FD99A4DB6B6A15E7FAE0884314AA56`.

## Reproducing the comparison

Use [the Windows limits](../../scripts/test_windows.py) and [job receipts](early-voice-jobs.csv).
Each host ran under a hard cap of 10% CPU and 1,920 MiB job commit.
Use a single Cargo worker and a single test thread. Keep at least 30 s
between host launches. Build flags came from `scripts/windows-rustflags.ps1`.
Use `python -I -B qa/bench_early_voice.py reference --out BEFORE.json`
before changing the staged library and adapters. Use
`python -I -B qa/bench_early_voice.py rust --out AFTER.json` after staging.
Both paths require the Windows runtime and matching adapters. The
reference is the previous ABI 3 payload from `50655bd4`.

- With `--locked --manifest-path native/speech/Cargo.toml`,
  `cargo test --lib -- --test-threads=1 --include-ignored --skip sherpa::tests::pinned_models_can_process_synthetic_silence_and_restart`
  passed 65 with the model-only check filtered out.
  `cargo clippy --tests -- -D warnings` passed.
- `cargo build --release` produced the tested ABI 3 library.
  `python -I -B -S qa/check_early_voice.py --fixture` checked lowercase
  token classes for 1,111,936 non-ASCII scalars, then matched 22,181
  partial utterances and holds. It also checked a missing DLL, malformed
  input and exhaustion of the text budget.
- `python -I -B -S qa/check_voice_unicode.py` matched all 1,112,063 non-NUL
  scalar values, 42,052 decomposition and composition cases and 5,940
  multilingual and combining contexts. `python -I -B -S qa/check_voice_policy.py`
  verified 39,936 state and hearing pairs, 19,980 text and number cases,
  6,522 OpenCC entries and 4,096 contexts in the staged build.
- `python -I -B qa/check_voice_sessions.py` passed 1,149 tests with
  staged adapters. `--checkout` passed 1,158 with two skipped. The
  checkout suite was in a combined job that later failed two separate
  Windows packaging tests. Both failures concerned searching the host
  interpreter's dependencies while testing an isolated package.
- Staged `python -B -s scripts/check_runtime.py` passed with the stream
  helper check enabled. The worker and model checks are offline. See the
  [scope of Windows verification](background-read.md#checks-and-resource-limits).
  Neither a live microphone nor installed package was exercised.
