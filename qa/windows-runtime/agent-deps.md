# Smaller Windows runtime for the remaining agents

The packaged app uses neither the Milvus vector store nor its data
analysis tools. The Windows build now omits `pymilvus`, `grpcio`
and `pandas`, including the latter's private DLLs. This change
applies to the embedded Windows worker only. The agent still needs
the Python interpreter and its other dependencies.

The previous development inputs and staged runtime contained identical
copies of 992 files under seven package directories. Their content
hashes matched before archival outside both package trees. This removes
**50,595,901 bytes (48.25 MiB)** from one unpacked payload. Installer
compression and disk savings after an upgrade were not measured.
The inventory comparison pins the seven directory names, file layout,
and empty file markers for the reviewed versions. A change to that
layout requires review. The installed Vayun was left in place.

## Workload

[Before](agent-deps-before.json) and [after](agent-deps-after.json)
each use one new staged Windows interpreter. A cold and five warm trials
check the packaged imports and construct both Jiuwen and Classic.
The worker verifies that neither agent tries to load any omitted module,
even inside optional imports. Both hosts received the same import guard.
The new early-speech adapter was staged between measurements. No speech,
desktop actions or model turns ran here. The worker uses a dummy driver
connection, isolated settings and blocked networking. This covers
construction and import readiness only. It cannot establish parity for a
complete turn or all optional integrations.

Times include Windows loading and scheduling. The small number of warm
samples is reported with its maximum. Do not use it as a stable estimate
of tail latency. CPU values can round to zero and peak sums combine
maxima that may occur at different times.

| Metric | Before | After |
|---|---:|---:|
| Host ready (ms) | 150.077 | 210.554 |
| Launch through first build of both agents (ms) | 52996.889 | 73807.346 |
| Cold workload (ms) | 52846.601 | 73596.542 |
| Warm workload median (ms) | 567.826 | 578.349 |
| Slowest warm sample (ms) | 577.194 | 584.305 |
| Warm batch (ms) | 1822.292 | 2375.954 |
| Close (ms) | 8300.765 | 8901.137 |
| cold CPU (ms) | 6171.875 | 9000 |
| cold private (MiB) | 266.648 | 265.988 |
| cold working set (MiB) | 294 | 293.551 |
| cold peak commit sum (MiB) | 266.688 | 266.023 |
| cold peak working set sum (MiB) | 294.02 | 293.57 |
| warm CPU (ms) | 265.625 | 281.25 |
| warm private (MiB) | 266.648 | 265.988 |
| warm working set (MiB) | 294.574 | 294.125 |
| warm peak commit sum (MiB) | 266.688 | 266.023 |
| warm peak working set sum (MiB) | 294.594 | 294.145 |
| Warm processes | 2 | 2 |
| Warm python | 1 | 1 |
| Warm threads | 10 | 7 |
| Warm handles | 499 | 497 |
| Warm read bytes | 66900041 | 66900474 |
| Warm write bytes | 1289 | 1290 |
| Surviving children | 0 | 0 |

The two agents built successfully in every trial and no omitted import
was attempted. The warm private memory measurement fell by 0.66 MiB.
**The performance gate failed.** First construction took 73.81 s
after the change against 53.00 s before it. Median and maximum warm time,
close time and CPU also rose. The import guard prevents either version
from using the removed components. This single pair of samples therefore
does not explain the increased times, or measure startup of the desktop
app. No installation or default agent switch was made.

## Installed baseline

The [unpacked file inventory](agent-deps-size.json) covered known bridge
files, the bundled runtime, native speech, vision and driver files.
Across **all** changes since the installed `07b38d43` build, these files
fell from 513,444,569 to 444,581,522 bytes (65.67 MiB less).
The three omitted dependencies account for 48.25 MiB of that total.
The installed application still has 108 first-party Python files, and
the candidate has 98. No app or installer executable is included in
this size claim.

The initial inventory invocation rejected relative paths. The check with
absolute paths passed using `python -I -B qa/compare_windows_runtime.py
--before INSTALLED --after STAGED --runtime BUILD_RUNTIME`. The staged
`scripts/check_runtime.py` check also passed with the screen stream helper
check enabled, and validated speech and driver resolution.

## Checks

See [job receipts](agent-deps-jobs.csv) for serial Windows runs under
10% CPU and 1,920 MiB of aggregate job commit. The test and benchmark
hosts were spaced by at least 30 seconds.

- `python -I -B qa/check_no_milvus.py --before --out BEFORE.json` and
  `--after --out AFTER.json` check the real development package
  composition before launching a single worker per variant.
- Two packaging tests failed on the first attempt when the new check
  searched the host interpreter for dependencies. Scoping the lookup to
  the intended package fixed both cases. PowerShell parsed the bundle
  script. The targeted unittest suite for bundle construction, package
  comparison, probes and launch accounting passed 64 tests.
- The standard Windows `scripts/check_left_out.py` check used the two
  existing exclusion lists and the new Windows-only list. The
  standalone unit module that starts a Python process per exclusion case
  was deferred to avoid repeated launches.
- Full rebuild from downloaded wheels, live inference, actual device
  input, fresh installation and clean Windows VM tests remain outstanding.
  See [the shared scope](background-read.md#checks-and-resource-limits)
  for the suite exclusions on this machine.
