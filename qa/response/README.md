# Native MCP timings and process counters on Windows

These [measurements](../../docs/performance.md#connection-and-shutdown) use offline
release binaries, synthetic commands and an authenticated loopback stub. Only the
discovery test omits the stub. It never submits a tool call.

[Metrics](metrics.csv) lists each comparison. [Increases](increases.csv) filters
the same rows to higher values. The native counter checks use the unchanged
[Drive](../compare_mcp_drive.py), [Handoff](../compare_mcp_handoff.py) and
[Decision](../compare_mcp_decision.py) definitions. Every sample counts, including
cold starts, shutdowns and individual maxima. The [13 earlier timings](targets.csv)
are a separate check against the same reference measured again and its historical
numbers. Each paired workload records the full binary SHA-256, size and one run identifier
across the paired reports. No executable or user profile is included.

## Experiments

| Label | First executable | Second executable | Pairs per suite |
| --- | --- | --- | ---: |
| before | Older standalone 4bd9c151 | Previous compact fa2dfdc2 | 6 |
| profile | Previous compact | Early EOF cleanup, lighter greeting and profile initialization | 6 |
| parser | Previous compact | Added window and dimension parsers | 6 |
| paths | Previous compact | Reused the standard profile resolver when no explicit profile was supplied | 6 |
| frames | Previous compact | Direct buffered reads and size optimization level z | 6 |
| size | Previous compact | Same Rust source, optimization level s and eight codegen units | 6 |
| direct | Older standalone | Selected binary | 6 |
| matched | Previous compact | Selected binary | 24 |
| combined | Combined Decision preview d476a606 | Selected binary | 24 |

The selected executable uses Rust source `63cec0af` and the checked-in standalone
[build script](../../scripts/build-windows-mcp.ps1). Its SHA-256 is
`d923c901a33f4b7ab43b6e84629d0b7ba9879118ce8c8eacb9b3338c923c9a3c`.
The earlier standalone and compact hashes start with `c29dcdcd` and `0ebfcc03`.
The combined preview starts with `cdedb898`. An experiment name followed by
`-direct` compares that intermediate version with the older standalone.
The [pair runner](../bench_mcp_preview_pair.py) alternates which process starts first.
Files use `<label>-<suite>-paired-{prior,native}.json`. Use `--decision` and
`--rounds 24` for the longer comparisons. Recheck the older 13 measures using
`qa/compare_mcp_launch_targets.py qa/response --prefix combined- --rounds 24`
inside the [Windows guard](../latency/README.md#recheck-the-archived-24-pairs-on-windows).

## Additional checks

* `<suite>-native.json` contains five full trials for the selected binary.
  `frozen` uses each suite's 70aabdfa baseline. `default` uses the corresponding
  Python reference from [qa/decision](../decision/). These values come from earlier
  recorded Python runs. No new Python desktop build was needed.
* The [discovery runner](../bench_mcp_discovery.py) uses 24 pairs per path mode.
  `explicit` gives the launcher a disposable endpoint path. `default` lets Windows
  resolve profile locations. Both stop after the tool list and never read the
  endpoint file. These runs measure one process. The normal authenticated tests
  always use explicit isolated paths, so their speedups do not establish the cost
  of a live session with the default AppData location.
* The [session runner](../profile_mcp_session.py) connects four clients and runs 128
  tasks through one. In the session filenames only, the runner's three labels
  `before`, `combined`, `after` refer to 4bd9c151, fa2dfdc2 and the selected binary
  respectively. Each archived intermediate session has a trial prefix. Post-stop
  samples occur every eight tasks.
* The [guard log](jobs.csv) records failures too. The first EOF test failed against
  the pre-change code. Each paired runner returns 1 for any increase, even when
  every interaction and teardown succeeded. The final archive check also returns
  1 for a blocked transition. The initial trials ran during high background CPU
  use. No slow sample was removed. The results cannot assign individual delays
  to the launcher or the host scheduler.
