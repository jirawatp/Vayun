# Windows job runner for local checks

This developer tool runs one command and its children under Windows Job
Object limits. It is separate from the application and installer.

Build the runner once inside an already limited development job. For this
checkout the bootstrap command was `cargo build --locked --offline --jobs 1
--manifest-path native/guard/Cargo.toml --target-dir build/rust-guard`.
The existing development runner can limit this first build. The resulting
executable needs neither an interpreter nor a virtual environment.

From the checkout root, run one suite at a time. For example, after the
runner exists, the following runs a synthetic packaging check.

```powershell
$PowerShellPath = (Get-Command pwsh.exe).Source
& build/rust-guard/debug/vayun-guard.exe --idle --suite package --timeout 90 -- $PowerShellPath -NoProfile -NonInteractive -File scripts/tests/test_windows_artifact.ps1
```

* Supply an absolute executable path followed by argument values. No command
  string, shell expansion or interactive stdin. Use a safe short suite name
  containing only letters, digits, dashes or underscores, starting with a
  letter. It appears in the [local CSV](../../docs/privacy.md#windows-test-runner).
* The job has a 10% CPU cap, 1,920 MiB aggregate commit, below-normal
  priority, at most 32 processes and a maximum 900 second deadline.
  `--compile` raises the memory to 6 GiB and the deadline to 3,600 seconds,
  because one `rustc` needs about 3.5 GiB for the app, and it has no CPU cap
  and up to four compilers together.
  The owner of the PC allowed both for compiling. It takes only
  `cargo.exe` with `build`, `check`, `clippy`, `test --no-run` or
  `bench --no-run`, or a script `scripts\build-*.ps1` without `-Install`.
  Tests and measurements run without it. The
  supervisor and parent shell stay outside the child job. The child starts
  suspended inside the job. The supervisor verifies membership, limits
  and headroom before resuming the primary thread.
* PowerShell 7 from the Microsoft Store does not work here. Its path under
  `WindowsApps` is refused with "Access is denied", and when another program
  starts it, it leaves the job, so no limit applies to it. `Get-Command
  pwsh.exe` returns that path on such a PC. Use an installation from the MSI or
  the ZIP, or a copy of the Store version's folder outside `WindowsApps`.
* All runs check memory pressure before startup and at intervals of at most
  five seconds. `--idle` additionally requires 12 GiB of physical and commit
  headroom and physical memory usage below 70% at startup. Windows closes
  the job and terminates remaining children when the supervisor exits.
* A normal exit returns the child's exit code. Usage errors return 2,
  resource pressure or timeout returns 124, and supervisor errors return 125.
  The printed status distinguishes a matching child exit code.
* Use offline tests. The job limits resources, not access to the desktop,
  network or files. This tool neither installs an app nor schedules retries.
