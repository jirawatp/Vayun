# Windows local Dry Handoff from MCP

[Before](dry-handoff-before.json) and [after](dry-handoff-after.json)
measure a synthetic plan of three actions reduced to safe preview titles,
then a separate request stopped while pending. The Python session stops
an in-flight synthetic planner. Rust stops while waiting for consent.
The successful Rust trial also checks the disclosure and responds only
to the local test fixture. No recap, audio or saved note enters this
trace. The difference between these pending states limits comparisons
of stop time. The host excludes MCP transport and real inference.

Use `python -I -B qa/bench_dry_plan.py --handoff --reference --out BEFORE.json`
and `python -I -B qa/bench_dry_plan.py --handoff --rust HOST --out AFTER.json`.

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
| Process creation (ms) | 22.55 | 26656.428 |
| Ready (ms) | 4573.222 | 26685.177 |
| Launch through first trial (ms) | 4578.558 | 26691.761 |
| start cold (µs) | 3924.3 | 6253 |
| start warm median (µs) | 2168.4 | 87.4 |
| start warm p95 (µs) | 28849.8 | 142.8 |
| stop cold (µs) | 140.6 | 2.4 |
| stop warm median (µs) | 118.3 | 1.9 |
| stop warm p95 (µs) | 7536.3 | 3 |
| cold wall time (ms) | 5.329 | 6.579 |
| warm wall time (ms) | 848.092 | 4.953 |
| Close (ms) | 635.906 | 35.585 |
| cold CPU (ms) | 609.375 | 31.25 |
| cold private (MiB) | 25.84 | 5.285 |
| cold working set (MiB) | 41.895 | 21.41 |
| cold peak commit sum (MiB) | 32.633 | 6.875 |
| cold peak working set sum (MiB) | 48.66 | 21.84 |
| warm CPU (ms) | 93.75 | 0 |
| warm private (MiB) | 25.895 | 5.285 |
| warm working set (MiB) | 41.926 | 21.438 |
| warm peak commit sum (MiB) | 32.633 | 6.875 |
| warm peak working set sum (MiB) | 48.66 | 21.84 |
| Warm processes | 2 | 2 |
| Warm python | 1 | 0 |
| Warm handles | 259 | 232 |
| Warm threads | 8 | 8 |
| Warm read bytes | 4394858 | 964 |
| Warm write bytes | 601 | 500 |
| Surviving children | 0 | 0 |

The warm worker started the synthetic plan in a median 87.4 µs.
Its first plan was slower and the job failed the process check.
This trial cannot establish startup or stop latency in a live client.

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
