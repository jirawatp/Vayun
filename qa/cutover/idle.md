# Windows installation and the next Python removal

## Installed release

The Windows desktop application from `3138bb70` was installed on 26 December
2026. Its stdio MCP server uses Rust. This version still preloads the Python
desktop bridge and has the older, unused Python classifier file.

The existing NSIS installer was backed up before bundling the reviewed
[desktop build](rust.json) with `npm run tauri -- bundle --bundles nsis`
and the staged runtime, licenses, capture helper and zlib compression.
A local unpacking check verified 109 bridge sources. The bundled app matched
the tested binary except for the three-byte NSIS bundle marker.

| Artifact | SHA-256 |
| --- | --- |
| Previous installer | `f95a2f8b60a2183890f83af256b585e92aded7188063071576b8b94ad6c2eae7` |
| New installer | `4100f9db3d545dc82184feec989d8c04d7d52dd18b6e215b8141845bfb701b62` |
| Installed executable | `79994df1c1262f57da6731564c272d38588ed52fe8830adef3725b7bffabdbd4` |

Task status was idle before `/S /UPDATE`. The installer returned 0 and
the executable matched. Hash comparisons confirmed that settings, Lumi and
Codex configuration were unchanged. The post-install check caught six stale
Python modules. The first backup attempt stopped before writing because the
expected executable hash was missing from the temporary verification script.
After correcting the guard, the six files were copied to the ignored local
build directory, verified and removed from the installation. All 109 expected
sources matched with no extras.

After reopening, the installed interpreter passed `scripts/check_runtime.py`.
The configured command with an intentionally absent bridge path returned all
seven enabled Drive tools and authenticated to the desktop app. Its read-only
`task_status` returned `idle`. A fresh Codex app-server also listed the seven
tools, including `run_plan` with visual choices. The previous stdio connection
in the already open conversation closed during the update. Existing clients
may need a new session. No live action, capture or model request was made.

## Follow-up source only

Revision `353a60c6` removes the unused Python classifier from the product
and changes how the desktop app prepares its bridge. It has not been installed.
The [resource log](idle-jobs.csv) covers the update and follow-up jobs. Each job
ran separately under a Windows Job Object with a 10% CPU hard cap and a
1,920 MiB aggregate commit limit. The installer and verification are recorded
together, which is why the stale-file finding marks the install job as failed.

| Scenario | Before | After |
| --- | --- | --- |
| Idle MCP startup plus settings reload with voice and preloading off | 2 calls to construct a bridge invocation | 0 calls |
| Closing voice before any bridge exists | Tried to start Python | Rust returned the existing voice-off event |
| First Drive task after deferral | Required the bridge | 1 attempt to construct a bridge invocation |
| Python source files in the product | 109 | 108 |
| Old sources left by an in-place update | 6 observed at installation | 0 of 7 remaining in the simulated update |

Invocation counts measure the Rust startup decision. The test uses an empty
temporary directory and deliberately has no interpreter. A separate fake-driver
integration test exercises the first successful task. The change can shift import
time into the first task. Neither end-to-end first-action latency nor resident
desktop memory was measured for the uninstalled revision.

## Checks

- The pre-fix run reproduced two Rust failures with `cargo test --lib idle_mcp_`
  and two packaging failures in `test_bundle_runtime_windows.py`. The reproduction
  job expected those failures. Both Rust tests and all six packaging tests
  passed after the fix.
- `cargo test --locked --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  passed 520 library tests, 1 discovery, 22 update, 27 doctor and 15 voice setup
  tests. Three manual timing or live audio tests were ignored.
  `cargo clippy --locked -- -D warnings` passed. Cargo used the manifest in
  `src-tauri` and one build job.
- `cargo test --locked --test input_settings -- --ignored --test-threads=1`
  with a fake desktop and checkout bridge passed one test. A running task
  received its updated switches.
- `uv build --offline` produced a wheel and source archive. Inspection found
  no retired modules or test fixtures, and only the bridge command was registered.
- A temporary installer compiled with the local Tauri NSIS toolchain ran the
  new post-install hook twice in a synthetic directory. All seven obsolete
  files were gone. Three sibling modules and the settings fixture survived.
- `python -B -m pytest -q -m "not live" bridge/tests` passed 5,858 tests,
  with 204 skipped, 3 deselected, 3 expected failures and 2,792 warnings.
- `python -B -m unittest discover -s scripts/tests` ran 224 tests with
  39 skipped and no failures.
- `npm run typecheck` passed. `npm run test -- --maxWorkers=1` passed
  1,341 tests in 31 files. `git diff --check` passed.

The largest observed job peak was 1,357.9 MiB. These local Windows checks
use the suites in `scripts/test.sh`. The high-frequency MCP stress suites and
rapid process-launch tests were skipped to avoid repeated antivirus scans.
No macOS, Linux, portable demo, live audio, real desktop action, real model,
unattended upgrade of the next revision or full CI run was performed. The
new cleanup hook was exercised separately from the actual installation.
