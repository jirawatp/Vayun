# Windows MCP comparison data

See the [measurement notes](../../docs/performance.md#rechecking-the-13-latency-increases).
Tests used a scripted localhost app, synthetic choices and temporary profiles.

| SHA-256 prefix | Build |
| --- | --- |
| e3328d03 | 7f095c30, early combined Drive and Handoff preview |
| cdedb898 | d476a606, combined preview with Decision |
| c29dcdcd | 4bd9c151, earlier standalone launcher |
| 47f61370 | a17c6ea7, borrowed envelope and status, settings and observation checks |
| 0ebfcc03 | fa2dfdc2, compact launcher with directly serialized steps |
| 9c9dfcac | Discarded trial with an alternative event decoder |
| 6406e46d | Discarded trial with deferred profile lookup and smaller file buffers |

Full hashes are in the reports. `*-paired-prior.json` records the first executable
argument and `*-paired-native.json` the second. Process order alternates on each pair.
Each run uses six pairs per workload except `extended` with 24.

| Prefix | What was measured |
| --- | --- |
| initial | Earlier standalone against combined Decision before fixing PID attribution |
| before | Same executables after checking live ancestry |
| first | First iteration against combined Decision |
| compact, verify, extended | Three runs of the selected binary against combined Decision |
| events, idle | Discarded trials against combined Decision |
| verify-direct, idle-direct | Earlier standalone first, corresponding trial second |
| events-direct | Arguments were reversed. Event trial first, earlier standalone second. Diagnostic only. |
| verify-legacy, events-legacy, idle-legacy | Early combined preview first. It supports only the two shared workloads. |

The `targets.csv` suffix identifies the 13 timings from [the original comparison](../launcher/increases.csv).
`paired_pass` compares against the reference in this run. `historical_pass` compares
against its earlier recorded value. The `higher.csv` suffix covers increases across all
531 counters including any outside the original 13. The target check rejects any increase
and any missed historical target. It cannot authorize release.

Files such as `verify-decision.json` without `paired` hold five-trial samples.
Use the [Decision](../compare_mcp_decision.py), [Drive](../compare_mcp_drive.py)
and [Handoff](../compare_mcp_handoff.py) metrics with the default Python samples in
[qa/decision](../decision/) and the corresponding `70aabdfa.json` references.
The `session-` files hold 128-task diagnostics. Here `combined` means d476a606,
`before` means 4bd9c151 and `after` means the indicated variant. Four clients stay
connected while one client runs the tasks. Snapshots follow every eighth stop.

## Recheck the archived 24 pairs on Windows

From the repository root with the bridge environment prepared, this PowerShell
example rechecks the measurements under the same job cap. It runs no app or model.
The comparator writes two CSVs to `build` and exits with code 1 on this archive.

```powershell
@'
import sys
sys.path.insert(0, "scripts")
from test_windows import limit_process_tree, run_guarded
peak = limit_process_tree()
command = [sys.executable, "-I", "-B", "qa/compare_mcp_launch_targets.py",
           "qa/latency", "--prefix", "extended-", "--rounds", "24"]
sys.exit(run_guarded(command, peak, "recheck-latency"))
'@ | & bridge/.venv/Scripts/python.exe -I -B -
```

For a new measurement, use the same guarded runner with
`qa/bench_mcp_preview_pair.py <reviewed-reference> <candidate> --decision --rounds 24`
and then `qa/compare_mcp_launch_targets.py --rounds 24`. A complete pair with higher
counters exits with code 1. An interrupted job, traceback or inconsistent run ID
invalidates the comparison. The seven named archives preceding `idle` have no
run ID. New measurements and rechecks outside this archive require it.

[Job totals](jobs.csv) include failed experiments and gates. The early `tempo-before`
job detected an impossible process tree. Its incomplete files are excluded. See
`tempo-paired-before` for the replacement. The `tempo-red` failure reproduced
the isolated endpoint bug before the fix.
