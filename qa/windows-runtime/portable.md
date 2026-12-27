# Windows portable Demo, 27 December 2026

The [dedicated executable](../../docs/building.md#windows-demo-preview) embeds the overlay.
The package and the full Windows installer are separate deliverables.

## Worker measurements

The same release test host measured the [Python reference](wisp-reference.json) first and
the [Rust preview](wisp-rust.json) second. Both used a fresh disposable profile, no inherited
keys and a fixed export. Each completed three tasks with six confirmation prompts, twelve
simulated steps, no driver, no capture, no real input and no leftover processes. The reference
started the staged fake Python bridge. Rust used the portable invocation and checked each
command against the portable allowlist. The extra console processes appear in both snapshots.

| Measurement | Python reference | Rust preview |
| --- | ---: | ---: |
| Host process creation, ms | 1203.006 | 15.716 |
| Host launch to first response, ms | 1755.655 | 79.051 |
| First request to first response, ms | 517.548 | 1.319 |
| First request to completion, ms | 4532.928 | 3972.408 |
| Warm response, median of two, ms | 19.838 | 0.495 |
| Warm response, worst of two, ms | 20.264 | 0.547 |
| Warm completion, median of two, ms | 4030.452 | 3968.390 |
| Warm completion, worst of two, ms | 4037.907 | 3970.092 |
| Close, ms | 31.618 | 8.329 |
| Total CPU through third task, ms | 828.125 | 46.875 |
| Private bytes after third task | 32,514,048 | 3,497,984 |
| Sum of process peak commit, bytes | 40,386,560 | 3,829,760 |
| Sum of process peak working set, bytes | 71,876,608 | 20,176,896 |
| Threads / handles after third task | 17 / 511 | 9 / 232 |
| Read / write bytes after third task | 4,751,817 / 6,717 | 1,431 / 3,573 |
| Python processes during task | 1 | 0 |

One cold task and two warm tasks per variant. The host was compiled before the window integration
and exercises the worker directly. Host creation is especially sensitive to file scanning and
cache order. There was no cache flush. The existing Rust script waits 984 ms per step and Python
waits 1,000 ms. That difference can account for the warm completion change. CPU deltas below the
Windows counter resolution can read as zero. Peak sums are upper bounds across process lifetimes.

Use `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-run`
with the Windows remap flags. Pass the resulting library test host to
`qa/bench_ui_demo.py --reference EXE` and then `qa/bench_ui_demo.py --rust EXE --portable`.
Run serially with a pause between launches inside the Windows job. See [job accounting](wisp-jobs.csv).
The cap was 10% CPU and 1,920 MiB aggregate commit, with one build job and one test thread.

This comparison excludes WebView and tray startup, real speech, GPU, network and the installed app.
The sample is too small to establish tail latency or qualify the full release against both baselines.

## Package check

The archived local staging folder contained 754 files and 47,693,771 bytes,
including 699 Python source files. The new preview contains six files and
14,477,227 bytes. Total size fell by 33,216,544 bytes. The executable itself
grew from 11,643,904 to 11,878,400 bytes. The old folder predates the README
and launcher and was inspected statically. The comparison includes other
build changes and refreshed license notices.

Before each packaged check, QA required exact byte equality with the reviewed
local release build. The final single launch of `--check-demo` verified two
approvals, two skips, rejection of a stale approval and stop on a third task.
The nested job accounted for just the checker and the executable. The
disposable home directory stayed empty.

Final executable SHA-256 `f82a8bb492065d196a3e198fe24998d420c29c5ae73324cc4b489fd9d86a2eea`.
The job log retains a Clippy failure for nested control flow, fixed before the final
build, and a failing regression test for Ctrl+Y intercepting Redo. The last job
ran TypeScript checking, 1,351 UI tests, 697 Rust library tests (12 ignored),
Clippy with warnings denied, the release build, 17 package tests and the static
and single-launch checks. The shortcut tests use mocked registrations and a
simulated webview. The real GUI was left closed.
