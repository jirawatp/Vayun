# Windows MCP call measurements

Rust revision `eba11b36` is the candidate. It keeps the installed Python
command intact. The Windows release candidate is 2,961,920 bytes, down from
2,963,456. See [method and limits](../../docs/performance.md#measuring-mcp-connections).

## Clients that stay open

[resident.json](resident.json) is the direct before/after comparison.
`prior` is the native build measured at `42276459` and `candidate` is the
new build. Every recorded phase has raw samples in milliseconds. The
[profiler](../profile_mcp_calls.py) waits at least 30 seconds between launches
after initialization. There are five starts per version. For this comparison
the previous build was `build/lite-native.exe` and the candidate was the
release output `src-tauri/target/release/vayun-mcp.exe`. The report identifies
each actual binary by SHA-256.

Use the [guarded calls command](../../docs/performance.md#measuring-mcp-connections)
for routine development. The `first` metric has only one observation for
Drive and four for Handoff. The `reconnect` timings are measured in existing
clients. Neither set replaces a fresh-process release comparison.

## Earlier fresh-process data

Two six-pair trials used `fa2dfdc2` as a common reference. Each includes
Drive, Handoff and Decision. In the file names, `before` compares the reference
with the previous launcher and `borrow` compares it with the new candidate.
The latter coincided with heavy background activity and reports of overlapping
antivirus scans. These observations cannot establish how much time was spent
in antivirus processing. They also cannot support a rollout.

* [Before](before-targets.csv) and [candidate](borrow-targets.csv) show the
  three original p95 regressions, the paired values and historical targets.
* [Before metrics](before-metrics.csv) and [candidate metrics](borrow-metrics.csv)
  show all 531 measurements. The JSON reports use
  `<trial>-<suite>-paired-{prior,native}.json`. A shared run identifier ties
  each set of six reports together. No workloads or outliers were removed.
* [Before trace](before-trace.json) and [candidate trace](borrow-trace.json)
  came from the initial diagnostic, which opened four fresh processes per mode
  for each of 12 trials. It measured the interval to socket acceptance, login,
  sending hello and receiving the reply, plus the first and later task starts.
  This diagnostic was replaced by the paced profiler. No need to repeat the
  high-launch-rate trial to verify the CSV files.
* [Job results](jobs.csv) include the two failing regression tests before
  their fixes. A failed comparison also returns a nonzero exit code even
  when the protocol checks succeed.

To verify the archived comparisons without launching any MCP client, run
the following snippet in PowerShell from the repository root. It uses
the same job limits, writes comparison tables under `build/` and expects
both comparisons to report missed targets.

```powershell
@'
import sys
sys.path.insert(0, "scripts")
from test_windows import limit_process_tree, run_guarded
peak = limit_process_tree()
for name in ("before", "borrow"):
    command = [sys.executable, "-I", "-B", "qa/compare_mcp_calls.py",
               "qa/calls", "--prefix", name + "-", "--rounds", "6"]
    status = run_guarded(command, peak, "recheck-" + name)
    print(name, "comparison exit code", status)
'@ | & bridge/.venv/Scripts/python.exe -I -B -
```
