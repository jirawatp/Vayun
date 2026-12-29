# Phase 1 MCP comparison

The original source for Phase 1 is [70aabdfa](https://github.com/jirawatp/Vayun/commit/70aabdfafb1513f54b5112568661c4c000f26b0c).
Its immediate successor [862cf946](https://github.com/jirawatp/Vayun/commit/862cf94617f78d201e0b0eb31b7344dd6e139611)
started removing Python from Handoff. This checkout-only Rust tool reads
reports. It never launches the app, reads a key or generates a benchmark.
It has no option to substitute a different baseline.

The original Windows desktop executable was 15,017,472 bytes. Its reported
SHA-256 was `724719d96e32362a3212c08e5f35b5e663d52a335d892bb2037b76dbb82c3030`.
That hash identifies the executable only. The Python worker and resources
must also correspond to the original version when repeating the workload.

| Original report | Rounds | Clients per round | Commands per round |
|---|---:|---:|---:|
| [Drive](../../qa/drive/70aabdfa.json) | 5 | 4 | 82 |
| [Handoff](../../qa/handoff/70aabdfa.json) | 5 | 4 | 16 |
| [Decision and vision](../../qa/decision/70aabdfa.json) | 5 | 4 | 453 |

The [source](src/main.rs) includes these three reports at compile time and
checks their SHA-256 after CRLF to LF conversion. Rebuild the checker after
any change to the checkout. The Handoff repeat and intermediate releases
stay outside the comparison.

## Use

Run Cargo under the [Windows guard](../guard/README.md) with one job and one
test thread. Use `--offline --locked --manifest-path native/phase-check/Cargo.toml --target-dir build/phase-check`.
Use `cargo test` for synthetic checks, then `cargo build` for the standalone checker.

- `vayun-phase-check --verify-original` checks the embedded archives without an end result.
- `vayun-phase-check --compare-end DIRECTORY COMMIT SHA256` reads `drive.json`,
  `handoff.json` and `decision.json` from DIRECTORY. Supply the reviewed phase-end
  commit (40 lowercase hex characters) and executable SHA-256 (64 lowercase hex
  characters). The tool checks the reported digest and size across all three
  files. The commit is a label supplied by the operator. Verify provenance,
  release configuration, approvals, observations, order and pacing separately.

Use five matched rounds with the same workload and machine. Compare the same
desktop entry point. Keep the small standalone launcher as a separate series.
A missing or invalid sample, wrong command count, changed Decision sequence,
unexpected process tree or leftover process invalidates the comparison.
Times use milliseconds, median and nearest-rank p95. Process-tree counters
use the median and maximum across rounds. The report includes all differences
with no allowance to offset a regression in one operation by a gain in another.
A value has to be better than before. `no gain` marks one that stayed the same,
unless it is a counter at zero.

Exit 0 means the requested check succeeded. Exit 1 indicates at least one
regression or value without a gain. Exit 2 means the input cannot be compared. No outcome authorizes
installation. Read the [full phase requirements](../../docs/performance.md#rust-migration-phase-comparisons)
for the missing workloads and release checks. The original and completed
builds for Phases 2 and 3 will be different pairs.

## Offline Windows package checks

The separate `runtime` integration tests audit the shipping resource maps,
the isolated routes in both Windows entry points, the native build
configuration and the reviewed licence files. The finished inventory
requires the Realtime notice as well as the native component notices.
These checks never start a packaged executable. Run the following
inside a limited Windows job.

```powershell
cargo test --locked --offline --manifest-path native/phase-check/Cargo.toml --target-dir build/phase-check --test runtime -- --test-threads=1
```

The finished-package test is explicitly ignored until there is a new
package with both receipts. Set `VAYUN_TEST_NATIVE_RUNTIME` to the folder
name under `build` such as `native-runtime-08` and include
`--include-ignored` after the final `--` to check its complete inventory.
The checker verifies the desktop and notice receipts, generated notices,
pinned speech libraries, other staged resources and link counts. It also
refuses a managed (.NET) image and the names of the retired C# driver. A
package from before the native notice change has no notice receipt, and one
with another number of resources than the seven of today comes from an older
commit. Keep those as archives and use the audit procedure of the commit that
built them.
