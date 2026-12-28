# Native Unicode comparisons for Windows voice commands

[Before](voice-unicode-before.json) uses ABI 2 with Python NFKC and
case folding and Rust script conversion. [After](voice-unicode-after.json)
uses ABI 3 in the same staged interpreter. The new release library
normalizes each comparison field with the Unicode 15 tables compiled
into Rust, then applies full case folding. It preserves exact control
labels. No new normalization runs on the user's saved request.

Each host ran 38 synthetic checks once cold and 30 times warm.
See [the previous measurement](voice-t2s.md) for the previous DLL
and the separate change to Chinese text conversion. The below timings
show one process launch per variant on Windows and include loader and
scheduling noise. CPU deltas can round to zero and summed peaks need
not be simultaneous. This does not measure recognition or model latency.

| Metric | Before | After |
|---|---:|---:|
| Process creation (ms) | 24.091 | 17.761 |
| Ready (ms) | 1868.693 | 2046.934 |
| Launch through first trial (ms) | 1903.371 | 2072.774 |
| intent cold (µs) | 33676.4 | 24833.5 |
| intent warm median (µs) | 180.15 | 192.1 |
| intent warm p95 (µs) | 449 | 499.9 |
| echo cold (µs) | 215.4 | 187.9 |
| echo warm median (µs) | 109.15 | 118.4 |
| echo warm p95 (µs) | 507.1 | 324.4 |
| numbers cold (µs) | 260.7 | 250 |
| numbers warm median (µs) | 88.2 | 98.7 |
| numbers warm p95 (µs) | 400.7 | 155.2 |
| hold cold (µs) | 39.9 | 61.8 |
| hold warm median (µs) | 33.15 | 34.9 |
| hold warm p95 (µs) | 82.3 | 57.7 |
| cold wall time (ms) | 34.569 | 25.67 |
| warm wall time (ms) | 17.062 | 17.027 |
| Close (ms) | 50.941 | 546.966 |
| cold CPU (ms) | 343.75 | 296.875 |
| cold private (MiB) | 18.598 | 19.281 |
| cold working set (MiB) | 34.184 | 34.629 |
| cold peak commit sum (MiB) | 20.082 | 19.777 |
| cold peak working set sum (MiB) | 34.922 | 34.84 |
| warm CPU (ms) | 15.625 | 15.625 |
| warm private (MiB) | 18.598 | 19.281 |
| warm working set (MiB) | 34.188 | 34.629 |
| warm peak commit sum (MiB) | 20.082 | 19.777 |
| warm peak working set sum (MiB) | 34.922 | 34.84 |
| Warm processes | 2 | 2 |
| Warm python | 1 | 1 |
| Warm handles | 249 | 249 |
| Warm threads | 7 | 7 |
| Warm read bytes | 2992769 | 2985820 |
| Warm write bytes | 1637 | 1649 |
| Surviving children | 0 | 0 |

The first comparison batch used less wall and CPU time, but the process
took longer to become ready and to close. All four warm medians increased.
Echo, number and hold p95 decreased. Private bytes and resident memory
increased despite lower summed peaks. No child remained. **Performance
qualification failed.** The installed app was left in place.

The DLL grew from 542,720 to 678,912 bytes (SHA-256
`8FF31B0F27570B98AAF488EE1729E313481BC1BBF503578AA7FD81A5DBF3AEA3`).
The two adapters together shrank by 117 bytes. The net increase across
these three files was 136,075 bytes. The subsequent playback adapter fix added 400 bytes, bringing the net
increase for all four files to 136,475 bytes. Only development artifacts changed.
The staged package still contains 98 first-party Python sources and the
private runtime.

## Reproduction and limits

See [job receipts](voice-unicode-jobs.csv). Each Windows Job Object
limited aggregate committed memory to 1,920 MiB and CPU to 10%.
Cargo and libtest used one worker. Release flags came from
`scripts/windows-rustflags.ps1`. These checks ran serially.

- With `--locked --manifest-path native/speech/Cargo.toml`,
  `cargo test --lib -- --test-threads=1 --include-ignored --skip sherpa::tests::pinned_models_can_process_synthetic_silence_and_restart`
  passed 62 with one filtered out. `cargo clippy --tests -- -D warnings`
  and `cargo build --release` passed. Model inference was outside this
  text-only change.
- `python -I -B -S qa/check_voice_unicode.py` matched CPython 3.12 for
  all 1,112,063 non-NUL scalar values, 42,052 decomposition and composition
  cases, and 5,940 combinations and multilingual contexts. Boundary,
  malformed encoding and output atomicity checks passed. Regenerate the
  tables with [the pinned generator](../../scripts/voice_unicode.py).
- `python -I -B qa/bench_voice_policy.py rust --out REPORT.json`
  was run once on each staged revision, using distinct output names.
  The two reports contain the same four test fingerprints.
- `python -I -B -S qa/check_voice_policy.py --fixture` matched 6,522
  OpenCC entries, 4,096 contexts, 39,936 hearing and state pairs and
  19,980 text and number comparisons. Exact labels, readbacks, failed
  conversions and budgets were checked. The fixture and staged library
  had the same hash.
- Targeted packaging, generator, runner limits, probe and license
  tests in `scripts.tests` passed 96 tests. A staging check then stopped
  on a hash mismatch. Both staged Python adapters already matched the
  new fixture, while the library still matched the old one. All three
  old hashes were checked against the preserved ABI 2 fixture, and
  each replacement against its ABI 3 test copy before restaging.
- The first session suite stopped at 826 passes and six failures.
  The separate playback adapter still imported a removed Python function.
  Playback now calls the Rust normalizer directly. The benchmark above
  ran before that playback fix and covers the command policy only.
  It does not exercise playback. The staged policy recheck added direct
  playback adapter assertions. `python -I -B qa/check_voice_sessions.py`
  then passed all 1,149 tests with the packaged adapters.
- Staged `python -B -s scripts/check_runtime.py` was run with
  `VAYUN_CHECK_SCREEN_STREAM=1` and local model loading disabled.
  This checks the packaged imports. It does not test the installed
  app, drivers, devices, providers, model accuracy or an installer.
  For broader suite exclusions on this machine, see
  [the Windows test record](background-read.md#checks-and-resource-limits).
