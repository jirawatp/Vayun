# Windows preview and local region measurements

## Guard and scope

All jobs used [the Windows guard](../../scripts/test_windows.py), one at
a time with CPU capped at 10%, aggregate job commit at 1,920 MiB, one
Cargo worker and one test thread. The system commit guard stops work at
85%. [Job log](lily-jobs.csv) contains attempts that reached the guard.
Preflight checks that declined to launch a job have no run or result.
The benchmark hosts were spaced more than 31 seconds apart.
No live model, user desktop pixels, real input or microphone were used.

## Installed application reference

[Installed release](lily-demo-before.json) at `07b38d43` ran one desktop,
one stdio Handoff process and nine simulated Dry tasks. The model,
task, settings and profile were disposable. The first attempt using the
base interpreter alone failed to import Pillow before any app started. The working
harness uses the base interpreter with the project's packages on its import path.

```powershell
& $driver -I -B -c "import sys,runpy;sys.path.append('bridge/.venv/Lib/site-packages');runpy.run_path('qa/bench_remote_demo.py',run_name='__main__')" --exe $exe --mcp $mcp --expect-native --out $report
```

The desktop endpoint was ready at 937.833 ms. After the launch gap, MCP
was idle in 29.047 ms. The first task took 76.344 ms. The median of eight
warm tasks was 56.390 ms and their p95 was 499.277 ms. MCP closed in
6.360 ms. There was no Python worker and no leftover process. This is
one baseline with a long tail. It does not exercise Dictation or streaming.

## Local text preview

The bar can already submit Dictation as text. The previous real-model
selector rejected a microphone-enabled profile, even with a WebView
transcript and no live audio session. The candidate allows that transcript
on opted-in local Dry and Guide runs. The selector tests check exact
provider variables, worker equality for a follow-up, and exclusions.
The tests do not establish end-to-end voice quality or latency.

## OSSS v2 reader

The offline reference (`qa/bench_region_reader.py`) uses
`ScreenStream._map_header` and `ScreenStream.latest` on an anonymous
memory mapping. The Rust test (`qa/bench_region_reader.rs`) calls the
[decoder](../../src-tauri/src/native_agent/desktop/region.rs) with a
synthetic byte vector. No helper runs. A simulated writer advances by
one full revolution between reads. Both fixtures have three slots,
the same window, BGRA pattern, geometry and timing fields. The Rust
reader also validates target identity, conservative age and publication
stability. A wrong-size copy, a new generation or a stale window ends
the attempt without returning the previous pixels.

The timer includes selecting the slot, checking metadata and copying
the owned frame. It excludes fixture construction, advancing the writer
and checking the returned pixels. First read means the first copy at
that geometry. It excludes process startup. Each geometry has one first
read followed by 100 warm samples. Warm p95 uses the nearest rank.
A static input in the development runs exercised repeated copies of the
same slot. The final comparison advances the sequence on both sides.

```powershell
& $driver -I -B qa/bench_region_reader.py
rustc --test --edition=2021 -C opt-level=z -C debuginfo=0 -C codegen-units=1 qa/bench_region_reader.rs -o build/lily-reuse.exe
& ./build/lily-reuse.exe --test-threads=1 --nocapture
```

Each runner prints two `REGION` lines containing dimensions and raw
nanoseconds. The harness also records process CPU and elapsed time.
The Rust process runs the decoder tests in addition to the two timed
loops. Its launch and process totals cannot certify production memory,
CPU or latency. Windows shared-memory attachment, helper startup, focus,
occlusion, permission revocation, DPI changes and screen-to-action age
remain outside these in-memory checks. Production capture is unchanged.

## Development results

The first run allocated and zeroed a new buffer before copying. The
second copied directly into a new allocation. Both used a fixed slot.
Times below are microseconds per read. [Raw samples](lily-region.jsonl)
include all revisions and the first read separately.

| Reader | Frame | First | Warm median | Warm p95 |
| --- | --- | ---: | ---: | ---: |
| Python, fixed | 640×360 | 175.10 | 27.60 | 44.20 |
| Rust, zero then copy | 640×360 | 442.70 | 233.75 | 381.40 |
| Rust, single copy | 640×360 | 241.70 | 19.50 | 30.10 |
| Python, fixed | 1280×720 | 527.10 | 456.70 | 528.30 |
| Rust, zero then copy | 1280×720 | 1534.70 | 1380.50 | 2863.50 |
| Rust, single copy | 1280×720 | 898.50 | 629.45 | 883.10 |

The third version takes ownership of the previous frame. It requires
the same target and a sequence and time boundary at least as new as the
last result. It clears the length and writes the entire next frame. If
any check fails both frames are dropped. No previous image can escape
as a successful new read. Reuse is bounded to one approved read.

| Reader with advancing sequence | Frame | First, µs | Warm median, µs | Warm p95, µs |
| --- | --- | ---: | ---: | ---: |
| Python | 640×360 | 632.90 | 32.95 | 78.40 |
| Rust, reuse | 640×360 | 215.40 | 21.85 | 43.50 |
| Python | 1280×720 | 577.40 | 460.75 | 624.70 |
| Rust, reuse | 1280×720 | 577.10 | 128.15 | 243.70 |

The 720p warm median fell by 72.2%. That first read differed by just
0.3 µs. The fixed and advancing references also show substantial
first-read variation. The first-read result is inconclusive.
Python and Rust outer jobs peaked at 59.0 and 58.3 MiB, respectively,
including the runner. Each host covered both geometries. Process CPU
was 203.125 and 31.250 ms over its entire lifetime, repeated in the
two corresponding JSONL rows. These are not per-geometry CPU samples.
Keep the production reader and the rollout gate unchanged.

The final isolated Rust command passed ten decoder tests plus one
timing test. It checks short, missing, replaced and torn frames,
bounds, header and scale changes, process/window mismatch, chronology,
staleness and same-target reuse. Earlier builds passed eight and nine
decoder tests respectively, plus the timing test.

## Test coverage

`cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings`
and `cargo check --locked --manifest-path src-tauri/Cargo.toml --tests`
passed. The isolated Rust selector host ran 12 tests in
`app::handoff::tests`. This build used the source functions for selection,
model and address validation and the existing test cases. It omitted the
application-level request queue and the Tauri event loop. The equivalent full build command also checks the request queue.

```powershell
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib app::handoff::tests -- --test-threads=1
```

The separate region test host and selector host do not establish a
full application pass. The real Cloud Handoff and the desktop driver
were outside this test plan.
