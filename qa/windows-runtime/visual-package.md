# Windows staged application with 104 Python modules

27 December 2026. The installed reference is `07b38d43`. This full
Windows build adds the opt-in [visual Act path](visual-agent.md).
The flag was off in both runs. These are **dry Demo Handoff** timings,
not model, input or screen capture timings. Cloud Handoff stays experimental.

## Full application

The [runner](../bench_remote_demo.py) used `--expect-native` and the same
launcher on both sides. One isolated profile, desktop and MCP client per
side. Desktop and MCP launches were separated by 31.037 and 31.015
seconds respectively. The deliberate wait is excluded from both cold
timers. Nine tasks per side, one cold and eight warm, all completed.
No Python worker was sampled. Both test trees drained after shutdown.
Each first measurement is one process start. No disk or antivirus cache
was cleared and no antivirus setting was changed.

| Metric | [Installed](prism-app-before.json) | [Staged](prism-app-after.json) | Difference |
|---|---:|---:|---:|
| Desktop creation, ms | 11.243 | 1,522.771 | +1,511.528 |
| Launch to process birth, ms | 2.571 | 1,506.269 | +1,503.698 |
| Desktop endpoint, ms | 13,333.679 | 13,379.158 | +45.479 |
| After desktop creation, ms | 13,322.449 | 11,856.399 | -1,466.05 |
| MCP creation, ms | 11.691 | 10.545 | -1.146 |
| MCP initialized, ms | 29.827 | 25.137 | -4.69 |
| MCP idle, ms | 33.304 | 28.238 | -5.066 |
| First task, ms | 2,937.786 | 2,780.187 | -157.599 |
| Warm median, ms | 1,776.988 | 1,501.345 | -275.644 |
| Warm p95, ms | 4,748.367 | 4,155.232 | -593.135 |
| MCP close, ms | 580.571 | 4.983 | -575.587 |
| Desktop idle private bytes | 155,226,112 | 154,382,336 | -843,776 |
| Idle with MCP, private bytes | 156,897,280 | 156,041,216 | -856,064 |
| First task CPU, ms | 359.375 | 250 | -109.375 |
| Warm CPU, ms | 2,703.125 | 2,625 | -78.125 |
| Tree CPU at last sample, ms | 5,140.625 | 4,390.625 | -750 |
| Peak sampled private bytes | 205,496,320 | 205,451,264 | -45,056 |
| Peak commit sum, bytes | 217,182,208 | 215,719,936 | -1,462,272 |
| Largest sampled working set sum, bytes | 423,145,472 | 420,433,920 | -2,711,552 |
| Last sample threads | 217 | 215 | -2 |
| Last sample handles | 3,588 | 3,567 | -21 |
| Last sample processes | 8 | 8 | 0 |
| Last sample read bytes | 5,475,825 | 5,448,473 | -27,352 |
| Last sample write bytes | 6,147,822 | 6,213,201 | +65,379 |

**Keep the candidate staged.** The desktop endpoint took 45.479 ms
longer to appear and the last sample had 65,379 more bytes written.
Most of the increased creation time occurred before the child was born.
The portion after creation was shorter. These results do not establish
the cause of the delay. Tree CPU and sampled memory decreased. One
pair with eight warm tasks cannot establish equivalence under normal load.
A peak sum adds each sampled process's reported peak and is not a
simultaneous peak of the whole machine. See also the independent
[request benchmark](visual-agent.md) for warm CPU and thread costs.

## Windows package

The [unpacked comparison](prism-sizes.json) measures known installation
inputs only. It excludes personal files and installer compression.
The previous installation had 108 Python source modules. Two Windows
setup modules were removed earlier. This build drops two more platform
backends, Linux X11 and Apple silicon MLX, while retaining their source
for other systems. The Windows staging list falls from 106 to 104 files
and from 1,708,955 to 1,677,460 source bytes. The build compared every
staged module with its source. Upgrade hooks remove the old copies.
This is a reduction in packaged files. CPython, native extensions and
C# components remain required for supported full-app features.

| Unpacked component | Installed, bytes | Staged, bytes |
|---|---:|---:|
| Desktop | 13,570,560 | 13,843,968 |
| MCP launcher | 2,975,744 | 2,975,744 |
| Runtime | 492,569,209 | 491,424,811 |
| Bridge including catalogue | 1,719,004 | 1,680,011 |
| All compared files | 513,444,569 | 512,585,940 |

The desktop grew 273,408 bytes. The measured payload shrank 858,629
bytes. Compared with the [previous staging](sprig-sizes.json), the
combined payload instead grew 26,361 bytes. No installer was published
or applied from this build.

- Installed SHA-256 `8f8b2eddb7284ed68b25791f9d2d09e4955826f9a0c56e7f859d6bc9cd7c2a44`
- Staged SHA-256 `179ad822ff26d14d962e28c94c387ef2850c99af1a0ee81955da45b7ee3c79bd`
- Shared launcher SHA-256 `7abcfb2ed9f1ac872d6d6a0ee6dd859962d87036a9d447d79cab5495501ee58e`

## Commands and limits

The [Windows Job records](prism-jobs.csv) cover both experiments. The
guard set a 10% hard CPU cap and 1,920 MiB aggregate commit limit, used
one Cargo worker and ran jobs serially at below-normal priority.

- Run `qa/bench_remote_demo.py --exe DESKTOP --mcp LAUNCHER --expect-native --out OUTPUT`
  with the installed files first, then with reviewed staged files.
- Build with `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive`.
  The path audit passed. The staged interpreter ran `scripts/check_runtime.py`
  with `VAYUN_CHECK_SCREEN_STREAM=1`. Runtime, voice and local inference
  imports passed. The bundled helper listed displays without capturing pixels.
- Run `qa/compare_windows_runtime.py --before INSTALLED --after STAGED`.
  It found 33,388 retained inputs and 17 removed files including 13 prior
  runtime test and development files.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  passed 65 Windows integration tests. The MCP test made one stdio discovery
  call against the application in its own process.
- Other commands were `cargo test --lib -- --test-threads=1`,
  `cargo clippy -- -D warnings` in the Tauri package, `npm run typecheck`,
  `npm run test -- --maxWorkers=1`, `python -B -m unittest discover -s scripts/tests`
  and `python -B -m pytest -q -m "not live"` on the six bridge suites
  in the [request report](visual-agent.md). The focused Python runs emitted
  an AnyIO warning about the future pytest rename of CallSpec2.
- The full non-live Python bridge suite was already run on these same
  unchanged bridge sources and tests earlier on 27 December. It reported
  5,858 passed, 204 skipped, 3 deselected and 3 expected failures.
  Only the affected bridge suites and the new packaging checks were
  repeated here to limit process launches. The full Unix wrapper was
  not run on Windows. Live model, microphone, real input, capture, clean VM,
  installer upgrade, unrelated ignored benchmarks and non-Windows checks
  are outside this offline comparison. No API key was needed.
