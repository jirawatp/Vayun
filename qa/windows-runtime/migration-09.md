# Phase 1 Windows offline checks for Handoff and packaging

These checks cover development sources after [migration 08](migration-08.md).
They do not time a phase-end build. The fixed [Phase 1 reference](../../docs/performance.md#rust-migration-phase-comparisons)
is `70aabdfa`. Keep the previous installer and the installed application
unchanged until the complete migration passes the phase comparison.

## Background Handoff

On Windows x64 run these commands once with the feature shown and once
without it. Use the [Windows job runner](../../native/guard/README.md)
with a 10% CPU cap, 1,920 MiB total committed memory, at most 32 live
processes, one Cargo job, incremental builds and debug symbols disabled.
The checks ran serially, with 33 to 38 seconds between Cargo commands.

```powershell
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib --features native-runtime -- --test-threads=1
```

| Suite | Isolated Windows build | Compatibility build |
| --- | --- | --- |
| Clippy | Passed | Passed |
| Library tests before queue revision check | 1,070 passed, 22 ignored | 991 passed, 27 ignored |
| Library tests with queue revision check | 1,071 passed, 22 ignored | 992 passed, 27 ignored |

The first pass used up to 1,898.3 MiB of job commit. The second reached 1,896.6 MiB.
These numbers describe compilation and testing under the limiter. They
are unrelated to the runtime memory comparison of Vayun releases.

- Verified separate launch profiles for the local bar, Drive and
  authenticated Handoff. A client cannot supply a profile in the task.
  A missing claim, voice session, forged flag, additional context or
  another worker's capture cannot grant background input.
- Checked approval text and local-only prompts, rejection, cancellation,
  changes to sharing and invalidation of a queued request. The mock
  worker must stop before contacting a real model or desktop.
- Verified the one-window binding across requests. Pointer and editor
  checks cover frame type, action shape, label exclusion, stale origin,
  unsupported keys and the one-edit allowance. No real Windows messages
  were sent to another application.

## Independent packaging checks

- `scripts/tests/test_windows_native_notices.ps1` and
  `scripts/tests/test_windows_native_library_notices.ps1` passed.
  The first attempt at generating the full inventory used the wrong
  output basename in the local test harness. The writer rejected it.
  With the required `THIRD_PARTY_LICENSES.txt` basename, the real
  offline graph produced 277 Rust entries, two npm packages, three
  adapted projects and the additional library notices. The native
  stage does not read the compatibility runtime licence inventory.
  The ONNX Runtime 1.28.2 [licence](https://github.com/microsoft/onnxruntime/blob/v1.28.2/LICENSE)
  and [third-party notices](https://github.com/microsoft/onnxruntime/blob/v1.28.2/ThirdPartyNotices.txt)
  match upstream Git blobs `48bc6bb4996ac924359e8e28b9ae88970e5ed3fc`
  and `fbd9f9a95f6013d8ecaef81e02b0033e5882a675`. The checks read local
  pinned copies.
- `cargo clippy --locked --offline --manifest-path native/phase-check/Cargo.toml --target-dir build/phase-check --tests -- -D warnings`
  passed. `cargo test --locked --offline --manifest-path native/phase-check/Cargo.toml --target-dir build/phase-check --test runtime -- --test-threads=1`
  passed five checks. One finished-package check was explicitly ignored.
  Package 07 predates the notice receipt. No newer release was built.
- `scripts/tests/test_windows_native_bundle.ps1` passed on the two
  actual Tauri maps and a synthetic NSIS manifest with 16 resources
  and one application. It rejected an inherited hook, production
  identity, stale source, extra entry, duplicate, missing file and
  alternate target. This does not run the NSIS compiler or installer.
- The existing checkout-only reference
  `python -I -B -m unittest discover -s scripts/tests -p test_native_runtime.py -v`
  passed three static checks and skipped the finished-package check.
  No Python executable is used by the isolated staging, notice or
  installer scripts. The Python reference remains for the transition.

## Limits of the evidence

The full `scripts/test.sh` was not run. No TypeScript or bridge behavior
was changed. The WebView type check, Vitest and legacy bridge pytest were
omitted. The separate Rust integration binaries `mcp_mode`, `doctor`
and `update` and broad script discovery were omitted to avoid repeated
process starts. Ignored timing, live and manual suites were left disabled.

A controlled two-window exercise, real model and voice calls, physical
input, a fresh native release, NSIS compilation and inspection, a clean
Windows VM, existing-client upgrade and rollback remain unverified.
The compatibility installer still includes Python. There is no
installation, release or performance approval in these results.
