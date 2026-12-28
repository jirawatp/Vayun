# Windows Dry run with a submitted Dictation transcript

[Before](dictated-dry-before.json) and [after](dictated-dry-after.json)
compare the Python and Rust sessions once text reaches the worker.
One start and one follow-up with a recap each preview three proposed
actions. A second start tests stopping while pending. Separate selector
tests verify the connection between a completed transcript and this
local planner. Neither host opens a microphone or a WebView. The
measurements exclude speech recognition and preloading.

Use `python -I -B qa/bench_dry_plan.py --reference --out BEFORE.json`
and `python -I -B qa/bench_dry_plan.py --rust HOST --out AFTER.json`.

**Process count failed. These numbers are diagnostic.** The launcher
requested one test host. The Windows job recorded five processes rather
than the three expected for controller, test host and console. Two had
exited before the cold sample. Only the controller remained after
shutdown. The resource counters in the table describe sampled processes,
so they omit the cost of the two early exits. Process creation time
includes the delay. No cause has been established. This trace cannot
qualify an installation.

| Metric | Before | After |
|---|---:|---:|
| Process creation (ms) | 14.76 | 26399.939 |
| Ready (ms) | 2635.203 | 26430.123 |
| Launch through first trial (ms) | 2638.735 | 26436.973 |
| start cold (µs) | 1630.9 | 6391.7 |
| start warm median (µs) | 1279.5 | 72.8 |
| start warm p95 (µs) | 4724.7 | 96 |
| follow cold (µs) | 955.9 | 133 |
| follow warm median (µs) | 1339.45 | 82.65 |
| follow warm p95 (µs) | 3686 | 120.9 |
| stop cold (µs) | 258 | 2 |
| stop warm median (µs) | 100.9 | 1.8 |
| stop warm p95 (µs) | 273.8 | 1.9 |
| cold wall time (ms) | 3.527 | 6.845 |
| warm wall time (ms) | 1133.333 | 7.241 |
| Close (ms) | 46.189 | 27.879 |
| cold CPU (ms) | 421.875 | 46.875 |
| cold private (MiB) | 26.125 | 5 |
| cold working set (MiB) | 41.145 | 21.297 |
| cold peak commit sum (MiB) | 32.91 | 6.824 |
| cold peak working set sum (MiB) | 48.578 | 21.66 |
| warm CPU (ms) | 93.75 | 15.625 |
| warm private (MiB) | 26.125 | 5.273 |
| warm working set (MiB) | 41.156 | 21.375 |
| warm peak commit sum (MiB) | 32.91 | 6.824 |
| warm peak working set sum (MiB) | 48.578 | 21.66 |
| Warm processes | 2 | 2 |
| Warm python | 1 | 0 |
| Warm handles | 259 | 232 |
| Warm threads | 8 | 8 |
| Warm read bytes | 4400230 | 964 |
| Warm write bytes | 853 | 714 |
| Surviving children | 0 | 0 |

The worker's warm start, follow-up and stop timings were lower. Its
cold start was slower, including the first planner operation itself.
The measured worker's warm private memory was lower. The extra launches
and the cold results preclude promotion.

## Scope and reproducibility

Use Windows with `scripts/test_windows.py` Job Object containment before
starting any child process. Run the commands one at a time with one
Cargo worker and one test thread. Allow at least 30 seconds between
benchmark hosts. This review used the checkout interpreter in isolated
mode with bytecode disabled. No user configuration, microphone, real
model, client connection, input or screen content was used.

For the candidate, set the path remapping flags from
`scripts/windows-rustflags.ps1` and build the library test executable with
`cargo test --release --config src-tauri/native-release.toml --locked --manifest-path src-tauri/Cargo.toml --lib --no-run --message-format=json-render-diagnostics`.
Use the one `vayun_lib` test executable reported by Cargo as HOST.
The reference uses the existing Python implementation and not a second
copy of that Rust executable. Each report comes from one cold host
and thirty warm trials. Timings include process creation where indicated.
The reference and candidate hosts differ. A single process launch cannot
predict the installed desktop startup time. Process CPU deltas can round
to zero and peak sums combine maxima that may occur at different times.

See [the shared verification record](background-read.md#checks-and-resource-limits).
All runtime and installation gates remain in force.
