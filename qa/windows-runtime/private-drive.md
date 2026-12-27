# One-app Windows Drive

27 December 2026. This comparison covers a refused cross-app read. It
tests the policy and transport without opening a real desktop, clicking,
capturing, accepting prompts or contacting a model. It cannot establish
the cost of approved input or the full application's release readiness.

## Comparison

The [runner](../bench_private_drive.py) admits one Drive task sharing
a fictitious Notes app and submits 31 reads for a different app. A single
process handles the first step and the next 30. Both sides returned
31 refusals with empty content, zero executed operations and a successful
finish. No driver or orphan worker was observed.

The reference runs the existing Python Session, Driving, OneApp policy,
gate and Windows stdin reader with a device that fails if called. The
candidate runs the production Rust session and monitor in a release
library test with synthetic input ticks, a fixed command whitelist
and an absent driver path. The measurements include JSON pipes and
host-side validation. The Python reader polls and the Rust host blocks
on input. The difference cannot be attributed to policy parsing alone.

| Measure | [Python](iris-reference.json) | [Rust](iris-rust.json) |
|---|---:|---:|
| Standalone process creation, ms | 10.444 | 1,634.676 |
| Launch through first denial, ms | 2,590.392 | 1,675.269 |
| Drive admission, ms | 2.166 | 0.248 |
| First denial, ms | 2.709 | 0.244 |
| Warm median, ms | 16.490 | 0.123 |
| Warm p95, ms | 20.905 | 0.179 |
| Warm batch of 30, ms | 777.384 | 4.950 |
| Finish, ms | 8.000 | 2.288 |
| Shutdown, ms | 83.480 | 43.873 |
| CPU through first denial, ms | 390.625 | 46.875 |
| CPU in warm batch, ms | 62.500 | 0 measured |
| Peak working set sum, bytes | 42,078,208 | 18,644,992 |
| Peak commit sum, bytes | 25,473,024 | 3,403,776 |
| Warm handles / threads | 265 / 8 | 232 / 8 |
| Warm process count including console | 2 | 2 |
| Read / written bytes through warm batch | 4,533,879 / 10,523 | 14,672 / 5,890 |

The Rust test host took longer to create. The full first refusal was
35.3% faster. The zero CPU delta for the short Rust batch is below
the counter's resolution. The maximum committed-memory sum fell 86.6%.
Neither a new Rust executable nor a Python process is needed by the
production native worker inside Vayun. One test-host launch per side
is insufficient evidence for the full-app performance requirement.
The [most recent staged desktop](visual-package.md) predates this change.

## Checks

The [resource ledger](iris-jobs.csv) records a 10% CPU hard cap and
1,920 MiB aggregate committed memory. One job ran at a time, using
one Cargo worker and one test thread. Peak job memory was 1,526.5 MiB.
The first debug build caught an incorrect enum pattern in a desktop
guard. After correction both test runs and Clippy passed.

1. Run `python -I -B qa/bench_private_drive.py --reference --out build/iris-reference.json`
   using the existing staged Windows interpreter for the worker.
2. Apply `scripts/windows-rustflags.ps1` and build the release host with
   `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-run`.
3. Run `python -I -B qa/bench_private_drive.py --rust EXE --out build/iris-rust.json`
   against the reviewed host. SHA-256 for this measurement was
   `fba59e32d86bccbb2fcf333be74cd71def7918f771740495ecf7979d49713ec3`.
4. `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
   passed 726 library and 65 integration tests. Fourteen library tests
   were ignored in the standard run. The dedicated benchmark above
   invokes its ignored case separately. `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings`
   passed.
5. `npm run typecheck` and `npm run test -- --maxWorkers=1` passed with
   1,354 tests. `python -B -m unittest scripts.tests.test_private_drive_bench scripts.tests.test_local_visual_bench`
   passed 10 tests. Earlier [full scripts and bridge results](visual-package.md)
   cover the unchanged suites. Only the new and related benchmark tests
   were repeated to limit process launches.

This was an offline Windows check. No live one-app approvals, approved
window capture or physical input, provider API, microphone, Linux replay,
macOS, clean VM, installer or unrelated ignored benchmarks were exercised.
A tested safety path is denial, switching the selected app with a read
awaiting approval, starting again under the same task and step IDs, then
refusing the stale app and discarding its old answer. `run_plan` steps
requiring global window queries remain unavailable in Private mode.
