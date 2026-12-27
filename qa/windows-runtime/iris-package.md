# Windows release candidate with 101 bridge modules

The reference is the installed desktop from `07b38d43`. The candidate
was built from [bf3dcb09](https://github.com/jirawatp/Vayun/commit/bf3dcb0953856c878c6bd072b468163c10e7c885)
on the same Windows machine. The [offline Demo](../bench_remote_demo.py)
uses the default local routing and the same MCP launcher with
`--expect-native`. Both profiles are disposable. Neither local planner
experiment was active. See the [Thai worker test](reply-language.md)
for the separate language path. Cloud Handoff stays experimental.

## Desktop and MCP

In this first pair both runs completed one first task and eight warm tasks.
Each task had the same four simulated steps. No actual window content,
microphone, real input or remote model was used. The benchmark checks
the profile and script results and closes its own processes. It sampled
no Python worker or Windows driver. Both process trees drained.
The separate launch delays were 31.022 and 31.023 seconds and were
excluded from the cold metrics. No security or cache settings changed.

| Metric | [Installed](lily-demo-before.json) | [Candidate](iris-app-after.json) | Change |
|---|---:|---:|---:|
| Create desktop, ms | 9.9547 | 1,272.1267 | +1,262.172 |
| Launch until process birth, ms | 1.0971 | 1,260.1929 | +1,259.0958 |
| After creation until endpoint, ms | 927.8903 | 905.1626 | -22.7277 |
| Desktop endpoint, ms | 937.8333 | 2,177.2558 | +1,239.4225 |
| Create MCP, ms | 14.3417 | 649.2442 | +634.9025 |
| MCP initialized, ms | 26.582 | 664.8194 | +638.2374 |
| MCP idle, ms | 29.0474 | 668.6759 | +639.6285 |
| First task, ms | 76.3438 | 87.9271 | +11.5833 |
| Warm task median, ms | 56.3901 | 67.3666 | +10.9765 |
| Warm task p95, ms | 499.2771 | 520.0513 | +20.7742 |
| Close MCP, ms | 6.3597 | 5.3439 | -1.0158 |
| Private bytes at desktop | 155,308,032 | 156,782,592 | +1,474,560 |
| Private bytes at idle | 158,191,616 | 158,060,544 | -131,072 |
| Private bytes at first | 172,449,792 | 171,229,184 | -1,220,608 |
| Private bytes at last task | 192,839,680 | 200,105,984 | +7,266,304 |
| CPU first, ms | 312.5 | 312.5 | 0 |
| CPU warm, ms | 2,031.25 | 2,109.375 | +78.125 |
| CPU total at last sample, ms | 4,390.625 | 4,703.125 | +312.5 |
| Largest private sample, bytes | 212,905,984 | 206,114,816 | -6,791,168 |
| Peak commit sum, bytes | 218,308,608 | 214,786,048 | -3,522,560 |
| Largest working set sum, bytes | 420,827,136 | 419,131,392 | -1,695,744 |
| Last handles | 3,543 | 3,557 | +14 |
| Last threads | 207 | 208 | +1 |
| Last processes | 8 | 8 | 0 |
| Last read bytes | 5,300,767 | 5,386,932 | +86,165 |
| Last write bytes | 4,659,263 | 4,710,962 | +51,699 |

Although peak commit fell by 3,522,560 bytes and MCP shutdown was
1.0158 ms faster, CPU through the last task rose 312.5 ms. Last private
memory rose 7,266,304 bytes. The first task, warm median and warm p95
all took longer. Last-sample memory is not a leak test. Both trees exited.

The desktop took 1,239.4225 ms longer to publish its local endpoint.
The time before the child existed increased by 1,259.0958 ms. From
creation to the endpoint the duration fell 22.7277 ms. Even the unchanged
MCP executable took an additional 634.9025 ms to create at its staged
location. This experiment cannot attribute the delay to antivirus or
to an application module.

## Second launch in reverse order

The staged package ran first in the second pair. Each launch used a
fresh profile. The same executable paths were reused after the earlier
processes exited. This keeps the separate costs of opening a host and
running warm tasks visible. No cache flush or warm-up task was added.
Desktop and MCP launches were spaced by 31.024 and 31.014 seconds on
the installed and staged sides respectively.

| Metric | [Installed](iris-reopen-before.json) | [Candidate](iris-reopen-after.json) | Change |
|---|---:|---:|---:|
| Create desktop, ms | 12.3429 | 7.7487 | -4.5942 |
| Launch until process birth, ms | 0.9828 | 1.8342 | +0.8514 |
| After creation until endpoint, ms | 714.013 | 673.4818 | -40.5312 |
| Desktop endpoint, ms | 726.3409 | 681.2213 | -45.1196 |
| Create MCP, ms | 10.8469 | 10.2791 | -0.5678 |
| MCP initialized, ms | 26.7908 | 20.62 | -6.1708 |
| MCP idle, ms | 29.1897 | 23.7672 | -5.4225 |
| First task, ms | 86.8675 | 83.284 | -3.5835 |
| Warm task median, ms | 62.829 | 63.7326 | +0.9036 |
| Warm task p95, ms | 506.8632 | 214.698 | -292.1652 |
| Close MCP, ms | 5.8978 | 4.741 | -1.1568 |
| Private bytes at desktop | 156,708,864 | 154,980,352 | -1,728,512 |
| Private bytes at idle | 158,384,128 | 156,647,424 | -1,736,704 |
| Private bytes at first | 170,680,320 | 170,770,432 | +90,112 |
| Private bytes at last task | 200,007,680 | 200,667,136 | +659,456 |
| CPU first, ms | 359.375 | 406.25 | +46.875 |
| CPU warm, ms | 2,312.5 | 2,171.875 | -140.625 |
| CPU total at last sample, ms | 4,546.875 | 4,484.375 | -62.5 |
| Largest private sample, bytes | 203,960,320 | 205,598,720 | +1,638,400 |
| Peak commit sum, bytes | 214,814,720 | 214,646,784 | -167,936 |
| Largest working set sum, bytes | 418,910,208 | 417,419,264 | -1,490,944 |
| Last handles | 3,581 | 3,560 | -21 |
| Last threads | 213 | 207 | -6 |
| Last processes | 8 | 8 | 0 |
| Last read bytes | 5,261,877 | 5,123,497 | -138,380 |
| Last write bytes | 4,825,313 | 4,691,249 | -134,064 |

**Keep the installed build.** On the second launch the desktop endpoint
was ready 45.1196 ms sooner and the launcher reached idle 5.4225 ms
sooner. But the median warm task still increased by about 0.90 ms.
The first task used 46.875 ms more CPU, the largest private sample
grew by 1,638,400 bytes and private memory at the last task grew by
659,456 bytes. The first pair had a different pattern, especially
before the child existed. Neither pair establishes non-regression.
In both pairs CPU and memory are snapshots of the same task sequence,
including the WebView processes. They do not isolate the Rust planner.
See the [migration criteria](../../docs/rust-migration.md#mandatory-gates-for-every-change-and-every-phase).

## Unpacked files

[Size report](iris-sizes.json) comparing known application files in bytes.

| Group | Installed | Candidate | Change |
|---|---:|---:|---:|
| Desktop executable | 13,570,560 | 14,029,312 | +458,752 |
| MCP launcher | 2,975,744 | 2,975,744 | 0 |
| Third-party notices | 2,567,188 | 2,618,542 | +51,354 |
| Python runtime and packages | 492,569,209 | 491,424,811 | -1,144,398 |
| Bridge including providers | 1,719,004 | 1,657,525 | -61,479 |
| Region capture helper | 30,720 | 30,720 | 0 |
| Total with LICENSE and NOTICE | 513,444,569 | 512,748,798 | -695,771 |

The bridge includes 101 source files (1,654,974 bytes), down from
108 in the installed release. Compared with the earlier
[104-module staging run](visual-package.md), the new probe module
replaces the old import checks and the Windows package now omits
`doctor.py`, `textedit_save.py`, `shell_ui.py` and `screen_text.py`.
The executable itself grew. Total files are smaller than the installed
reference and larger than the previous staging result by 162,858 bytes.
The runtime import checks passed including local speech dependencies.

| Build | Desktop SHA-256 |
|---|---|
| Installed | `8f8b2eddb7284ed68b25791f9d2d09e4955826f9a0c56e7f859d6bc9cd7c2a44` |
| Staged | `88aaeac8fca7432d62b10b9e818803ff7af05eac3cf46271dcf9c939916ce06d` |

Both launches used MCP SHA-256
`7abcfb2ed9f1ac872d6d6a0ee6dd859962d87036a9d447d79cab5495501ee58e`.

The candidate is a staging directory. The comparison excludes installer
compression, personal data and unrelated files. Tauri's incremental output
had a mix of current and obsolete modules. The first inventory check
stopped before building. The previous desktop executable and all 105
staging modules were backed up. The package builder removes retired
generated files, verifies the exact list and checks source path remapping.
Each of the 101 staged Python files was checked against the checkout by
SHA-256. CPython, optional inference and voice dependencies, both Windows
helper groups and the WebView remain in the package.

## Checks and limits

The [job log](iris-package-jobs.csv) covers packaging and measurement.
The first installed reference attempt failed before producing a sample.
The subsequent reference and candidate runners used the same isolated
interpreter with the project test dependencies available. Each job used the same Windows guard with 10% CPU and 1,920 MiB aggregate
commit, one Cargo job, one test thread and deliberate spacing between
host launches. Run the following individually inside that guard.

- `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive`
- `scripts/check_runtime.py` with the staged interpreter,
  staged bridge import path and disposable home
- `qa/compare_windows_runtime.py --before INSTALLED --after STAGED`
- `qa/bench_remote_demo.py --exe DESKTOP --mcp LAUNCHER --expect-native --out NEW.json`

Peak sums combine reported per-process peaks. They can occur at
different times. Warm p95 is the slowest of eight observations. The four
runs occurred at different times under changing system load. Two starts
per build cannot characterize tail variability. No clean VM, full installer,
downgrade, GPU measurement, live input, screen capture, credentials, API,
or production planner checks were performed in this comparison.
