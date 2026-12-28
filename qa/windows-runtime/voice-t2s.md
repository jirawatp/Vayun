# Windows voice comparisons in Rust

Rust now compares Traditional and Simplified Chinese text with four
OpenCC 1.4.2 dictionaries in the speech library. The old adapter called
back into Python and loaded the converter extension. The new adapter
provides the existing normalization and case folding to ABI version 2.
Conversion is used only for comparison. It cannot rewrite the user's
request, grant consent on error or send text to a provider.

[Before](voice-t2s-before.json) used the development payload from
`0f1a0505` at checkout `c5eb3c37`. [After](voice-t2s-after.json) used
the same staged interpreter, with the new adapter and release DLL.
Each host ran a fixed set of 38 synthetic checks once cold and 30 times
warm. The four result fingerprints agreed. Time for each group includes
all its cases. CPU counters have limited precision. The peak sums combine
individual process peaks and may exceed the simultaneous total.

| Metric | Before | After |
|---|---:|---:|
| Process creation (ms) | 11.639 | 24.091 |
| Ready (ms) | 746.226 | 1868.693 |
| Launch through first trial (ms) | 757.563 | 1903.371 |
| intent cold (µs) | 10576.5 | 33676.4 |
| intent warm median (µs) | 110.95 | 180.15 |
| intent warm p95 (µs) | 160.6 | 449 |
| echo cold (µs) | 182.4 | 215.4 |
| echo warm median (µs) | 113.4 | 109.15 |
| echo warm p95 (µs) | 180 | 507.1 |
| numbers cold (µs) | 214.9 | 260.7 |
| numbers warm median (µs) | 51.4 | 88.2 |
| numbers warm p95 (µs) | 88.4 | 400.7 |
| hold cold (µs) | 28.3 | 39.9 |
| hold warm median (µs) | 21.2 | 33.15 |
| hold warm p95 (µs) | 38.4 | 82.3 |
| cold wall time (ms) | 11.242 | 34.569 |
| warm wall time (ms) | 10.199 | 17.062 |
| Close (ms) | 569.942 | 50.941 |
| cold CPU (ms) | 203.125 | 343.75 |
| cold private (MiB) | 22.809 | 18.598 |
| cold working set (MiB) | 38.953 | 34.184 |
| cold peak commit sum (MiB) | 22.809 | 20.082 |
| cold peak working set sum (MiB) | 38.953 | 34.922 |
| warm CPU (ms) | 15.625 | 15.625 |
| warm private (MiB) | 22.809 | 18.598 |
| warm working set (MiB) | 38.953 | 34.188 |
| warm peak commit sum (MiB) | 22.809 | 20.082 |
| warm peak working set sum (MiB) | 38.953 | 34.922 |
| Warm processes | 2 | 2 |
| Warm python | 1 | 1 |
| Warm handles | 249 | 249 |
| Warm threads | 7 | 7 |
| Warm read bytes | 3091408 | 2992769 |
| Warm write bytes | 1637 | 1637 |
| Surviving children | 0 | 0 |

**Release held.** Warm private memory fell by 4.21 MiB and shutdown was
faster. First use and most warm timings regressed. One startup per
version is insufficient to assign a cause. These are offline session
measurements with no provider, device, model or desktop startup.

## Payload and verification

- Removed 67 files totalling 10,305,977 bytes from each generated runtime
  (the input and the Tauri resource directory). Known files are archived
  by hash. Unknown entries fail the preparation step. The checkout still
  supplies the reference wheel. No installed file was changed.
- The speech DLL grew from 475,136 to 542,720 bytes. The adapter shrank
  from 3,431 to 2,742 bytes. The net reduction for these files and the
  retired wheel is 10,239,082 bytes, before any installer compression.
- DLL SHA-256 before `4BBD0D9EFCD4915A1BA34C5F1CD11DB4D5A40D9C09127A1DF347E7330F566DCA`
  and after `ACB5ADF3DD09C81F94290249D07CB406544A2A32D988B09DCC7AA038F8A8F92B`.
- `python -I -B -S scripts/voice_t2s.py` regenerated first-choice tables
  from the pinned local dictionaries. Each dictionary tool launch was
  separated by at least 32 seconds. An ordinary build reads the tables
  directly. `python -I -B -S qa/check_voice_policy.py --fixture` checked
  the new DLL before staging. All 6,522 dictionary rows, 4,096 generated
  contexts, 39,936 state and hearing pairs and 19,980 text and number
  checks matched. Invalid inputs and failed comparisons were also tested.
- With the remapping flags from `scripts/windows-rustflags.ps1` and
  `CARGO_TARGET_DIR=build/speech`, ran `cargo test --locked --manifest-path native/speech/Cargo.toml --lib -- --test-threads=1 --include-ignored --skip sherpa::tests::pinned_models_can_process_synthetic_silence_and_restart`.
  57 passed. The recognizer model test was excluded. Clippy for tests
  with warnings denied and `cargo build --locked --release` passed
  for the same manifest. Only the native libraries were loaded.
- Python unittest passed 100 checks across the Windows speech, packaging,
  runtime comparison, probe, driver, resource limit, benchmark and
  adapted/embedded license tests. `scripts/prepare_windows_speech.py prepare`
  and `check` verified both generated trees. Stage the matching adapter
  and DLL together, then run `python -I -B qa/bench_voice_policy.py rust --out REPORT.json`
  once per variant with distinct output paths.

- The Windows runtime check passed, including the native speech ABI, SDK
  path, dependencies and screen stream helper self-test. The offline
  session harness `qa/check_voice_sessions.py` passed 1,149 checks with
  the staged adapters. With `--checkout` it passed 1,158 and skipped two.
  The validation job also ran a separate Unicode generator and the
  Python reference for Dry Handoff. Both are outside this comparison.

[Job counters](voice-t2s-jobs.csv) include the complete serial test groups.
The Windows job limits CPU to 10%, committed memory to 1,920 MiB and
process count to 32. No live voice session, paid API, actual input, clean
VM installation or installer upgrade was run. Installer cleanup and a full
distribution rebuild are still pending.
