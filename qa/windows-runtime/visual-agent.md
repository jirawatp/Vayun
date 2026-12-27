# Windows local visual Act

Windows x64, 27 December 2026. The comparison isolates preparation of
a model request. It does not measure inference, click latency, a complete
agent turn or a live model. This is an opt-in experiment.

## Request construction

The [runner](../bench_local_visual.py) uses a repository illustration
of 1040 × 1180 pixels, 129,200 PNG bytes. Both workers start timing with
the base64 available, attach it once, serialize a local request and check
the outgoing image outside the timer. Each worker handles one first call
and 51 consecutive warm calls over one pipe. No task launches a driver,
captures a window, retrieves credentials or contacts a model.

Python uses the existing ChatWire and HTTPX JSON encoding with networking
replaced by a recording transport. It is a reference for this operation,
not a measurement of the Jiuwen agent. Rust uses the production planner
and a simulated read result. The first implementation serialized the
entire JSON value. The revised version uses serde for the envelope and
inserts the validated base64 payload into a single slot in its own buffer.
The prompts differ. The new request includes typed action and privacy rules.

| Metric | [Python](prism-reference.json) | [Rust first version](prism-rust.json) | [Rust revised](prism2-rust.json) |
|---|---:|---:|---:|
| First request, ms | 0.6142 | 0.7446 | 0.1428 |
| Warm median, ms | 0.4508 | 0.4562 | 0.0762 |
| Warm p95, ms | 0.5747 | 0.6848 | 0.1172 |
| Serialized bytes | 172,746 | 174,020 | 174,020 |
| Create host, ms | 7.348 | 1,111.886 | 2,179.814 |
| Launch through first reply, ms | 2,836.718 | 1,144.894 | 2,759.818 |
| First pipe round trip, ms | 0.960 | 1.768 | 1.023 |
| Full warm batch, ms | 33.811 | 592.999 | 37.965 |
| Close, ms | 583.981 | 547.563 | 552.344 |
| CPU through first reply, ms | 375 | 46.875 | 31.25 |
| CPU for all 51 warm requests, ms | 31.25 | 62.5 | 46.875 |
| Peak working set sum, bytes | 45,674,496 | 19,668,992 | 19,275,776 |
| Peak commit sum, bytes | 29,179,904 | 4,562,944 | 4,034,560 |
| Warm handles / threads | 261 / 7 | 232 / 8 | 232 / 8 |
| Processes at sampling / after close | 2 / 0 | 2 / 0 | 2 / 0 |

The revised request median fell 83.1% and peak commit fell 86.2%.
**The no-regression gate remains open.** Both Rust hosts had higher
process creation time, larger payloads, one extra thread and higher warm
CPU. Revised warm CPU differs by one 15.625 ms accounting increment.
The host totals include fixture preparation, output inspection and pipe
traffic. Rust also decodes and validates the synthetic image on each
iteration, outside the request timer. The revised warm batch took 4.154 ms
longer than Python. The extra cost of starting a Rust test executable
cannot predict starting an in-process worker. The measurements do not
attribute delays to antivirus software.

## Reproduction and coverage

Use a Windows Job with CPU capped at 10%, aggregate committed memory
limited to 1,920 MiB, one Cargo worker and one test thread. The
[resource record](prism-jobs.csv) includes failed attempts. Space new
application launches by at least 31 seconds. Do not run jobs concurrently.

- Run `python -I -B qa/bench_local_visual.py --reference --out build/prism-reference.json`.
- Apply the remapped flags from `scripts/windows-rustflags.ps1` and build
  `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-run`.
- Use `python -I -B qa/bench_local_visual.py --rust EXE --out build/prism2-rust.json`
  with the resulting test executable. The revised SHA-256 was
  `4968a0316d9620741f29403e7483a5cd5d8fa796767879121fc728d6e19bd22e`.
  The first prototype was
  `d47c6fcca9a9524865b50cdd3c0edf22be8464b0f8000bc5283d62c9afb37585`.

Two initial reference attempts stopped at process accounting. The
console runner now accepts exactly the observed worker and optional
Windows console and requires their exit. The separate GUI check is unchanged.
A stale-control regression failed on the preview backend before the fix.
The main branch lacks this backend. A new injection test initially failed
because the goal filter already rejects image URLs. It now checks that
rejection and separately exercises escaping inside the serializer.

Final offline checks used Cargo library tests (710 passed, 13 ignored),
Clippy with warnings denied, TypeScript type checking, Vitest with one
worker (1,353 passed), scripts unittest discovery (257 run, 39 skipped)
and the focused bridge tests for area streams, foreground, frame source,
model location, screen streams and desktop policy (151 passed, 80 skipped).
No live approvals, microphone, model, Cloud Handoff, manual input, desktop
capture, clean VM or non-Windows platform checks were performed.
