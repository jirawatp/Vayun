# Contributing to Vayun

Thanks for helping. Vayun sees your screen and clicks and types in your apps, so a few rules below keep
it safe to run. Everything else is here to make your first pull request quick.

## Ways to help without writing code

- **Try it on your system** and say what happened. A result from another desktop is a contribution: another
  OS, display scale, keyboard layout, language or app. A success is useful too.
- **Reproduce an open bug**, or confirm that a fix works for you, on the issue or pull request.
- **Review a pull request.** Read the change, ask a question, or describe a case the author missed.
- **Answer a question** in [Q&A](https://github.com/jirawatp/Vayun/discussions/categories/q-a).
- **Improve the docs.** If a step in the README did not work for you, the fix is a good first pull request.

## Find something to work on

- Issues labelled [`good first issue`](https://github.com/jirawatp/Vayun/issues?q=is%3Aopen+label%3A%22good+first+issue%22)
  are small and say what done looks like. [`help wanted`](https://github.com/jirawatp/Vayun/issues?q=is%3Aopen+label%3A%22help+wanted%22)
  issues are larger.
- Say on the issue that you are taking it, so two people do not build the same thing.
- Small fixes and docs can go straight to a pull request. For a new feature, a change to the protocol, or
  anything that changes when the agent asks first, open a [proposal](https://github.com/jirawatp/Vayun/issues/new?template=proposal.yml)
  and agree on the scope before you build it.

## Set up a checkout

You need [uv](https://docs.astral.sh/uv/), [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and Git.
On Windows, follow the [PowerShell quick start](README.md#quick-start) for a scripted Demo.
On macOS install the Command Line Tools (`xcode-select --install`). On Debian or Ubuntu install the packages
in `scripts/linux-packages.txt`. For either Unix platform, start from the preview branch.

```bash
git clone --branch vayun/preview https://github.com/jirawatp/Vayun.git && cd Vayun
scripts/start.sh --demo
```

The first run takes a few minutes, once. It installs the agent and the bridge into `bridge/.venv` and the
overlay's packages into `node_modules`, then opens the overlay with a scripted agent. `--demo` needs no model
key and clicks nothing. It skips the welcome window. Open the panel from the tray or menu bar with
**Open Vayun**. Read [Privacy](docs/privacy.md) before configuring a real model.

Install the bridge with the `dev` and `live` extras. The tests use `websockets` for voice and
the Python MCP SDK for the [test reference](bridge/tests/mcp_reference/). The desktop app
serves MCP in Rust. On macOS and Linux Python still runs the task agent and the computer-use driver,
which has its own internal MCP dependency. To refresh a development checkout, run
`uv pip install --python bridge/.venv -e "bridge[dev,live]"`. The Windows app needs none of this. For the
bridge and script tests in a Windows checkout, run `uv venv --python 3.12 bridge/.venv` first.

Setup runs again at the next `scripts/start.sh` after a change raises `SETUP_VERSION` in it, such as a new driver
patch: it applies the patches again and rebuilds the driver's native helper. On macOS you may then have to grant the
helper Accessibility and Screen Recording again.

The Windows app has no separate helper to build: its driver is part of `vayun.exe`. To build it with its installer,
see [Windows setup .exe](docs/building.md#windows-setup-exe).

## Check your change

On Windows, run `bridge\.venv\Scripts\python.exe scripts/test_windows.py` to run the non-live
suites serially. The Windows job limits the runner and all its child processes together to 10% of
CPU time, 1,920 MiB of committed memory and 32 processes at below-normal priority. It aborts if
Windows cannot apply the limits. Append `ui`, `rust`, `bridge` or `scripts` to run
one suite. `rust` tests the build that ships on Windows, which needs no Cargo feature.
The runner checks memory before each command and every five seconds. It stops the job after 15 minutes
per command, below 2 GiB of available RAM, below 3 GiB of commit headroom or at 85% system commit.
Inspect the [local diagnostic counters](docs/privacy.md#windows-test-runner) if a suite stops early.
Use one invocation at a time. The limits apply to that invocation only.

For a short offline check of the built Windows desktop executable, run
`bridge\.venv\Scripts\python.exe scripts/test_windows.py release-sample`.
It exercises one Drive and one Handoff scenario with a synthetic app. For routine connection measurements, use
`bridge\.venv\Scripts\python.exe scripts/test_windows.py calls --prior <old.exe> --candidate <new.exe>`
with two reviewed native builds. [This test](docs/performance.md#measuring-mcp-connections)
reuses connected clients for repeated calls and reports startup separately.

The optional Windows suites `handoff`, `drive`, `decision` and `launcher` build Rust
and run one paced trial per selected workload. The last suite uses the
[standalone launcher](docs/performance.md#standalone-mcp-launcher). Allow at least
30 seconds between MCP launches. Run one suite at a time and keep antivirus
protection enabled. The separate `--stress` option runs the original high-frequency
wire checks and full comparisons against [archived Python measurements](docs/performance.md).
Avoid it on systems affected by overlapping antivirus scans.

`scripts/test.sh` runs every suite. Run `scripts/start.sh --demo` once before it, so that the environments it
uses exist. Continuous integration runs the same suites, one job each. `overlay`, `core`, `bridge` and `actionlint` must
pass or be skipped before a pull request can merge:

| CI job | What it runs | One file at a time |
| --- | --- | --- |
| `overlay` | `npx tsc --noEmit`, `npx vitest run` | `npx vitest run tests/voice.test.ts` |
| `core` | `cargo test` and `cargo clippy -- -D warnings` in `src-tauri`, `cargo test` in `native/voice-session`, `native/realtime`, `native/speech` and `native/vision`, and the build scripts' tests in `scripts/tests` | `cargo test --lib keys` in `src-tauri` |
| `bridge` | `pytest` in `bridge` | `bridge/.venv/bin/python -m pytest bridge/tests/test_gate.py -q` |
| `demo-replay` | Five recorded jiuwen demos on Linux Xvfb for code changes, with no paid calls | `bridge/.venv/bin/python qa/demo/selftest_cassette.py` ([Linux replay](qa/demo/README.md#replay-on-linux-x11)) |
| `actionlint` | the workflow files in `.github/workflows` | CI only |

`linux-remote-start` also exercises [takeover, typing interruption, payment consent and Esc Esc](qa/live/README.md#linux-safety-checks)
in isolated Xvfb sessions. These checks use scripted replies.

`overlay-macos` also runs `qa/overlay-webkit/run.sh`: the bar's picture questions in Apple's WebKit, in a page
that is never on screen (no model, no input). Run it yourself on a Mac when you change `src/ui/view.ts`.

`driver-patches` also checks that the patches in `scripts/computer-use-patches` apply to the pinned computer-use
commit, on Ubuntu (see that folder's README.md).

`core-windows` and `core-macos` run the core's tests on those systems. `core-macos` runs the library tests alone, with
stand-ins for the front app, the microphone and the permission tools.

`package-windows` runs the PowerShell tests of the Windows packaging scripts and the
[package audits](native/phase-check/README.md#offline-windows-package-checks) on Windows. No app or installer is built
there. In PowerShell 7, run one test with `pwsh -NoProfile -File scripts/tests/test_windows_artifact.ps1`. Most of them
also run on Linux. The job runs the tests of the standard build a second time in Windows PowerShell 5.1, because
`build-exe.ps1` has to work there too.

`windows-desktop` is a workflow of its own. It runs the Windows driver's tests with real windows, input and pictures on
the desktop of a hosted runner ([what it covers](qa/windows-runtime/rust-driver.md#the-hosted-check)). A pull request that
changes the driver starts it, and so does a manual run of `tests.yml`. Those tests skip themselves on your computer. Do not
set the variable that switches them on.

A pull request runs only the jobs that read a file it changes; a push to `main` runs all of them. The list is in
`scripts/ci_jobs.py`. When a job starts to read another file or folder, add it there. A file the list does not name
runs every job.

CI does not run the suites on draft pull requests. Mark yours ready for review when you want the checks. Until your first
pull request is merged, the checks on a pull request from a fork start after a maintainer approves the run.

`scripts/test-live.sh` runs the real agent and model in Dry run. It needs `OPENROUTER_API_KEY`, the macOS
permissions and a few cents of credit. It is optional; say in the pull request whether you ran it.

## Record clips and change the logo

`scripts/record-overlay.sh` records the demo agent and measures how the bar moves between frames, to catch
flicker (it needs ffmpeg, uv and Screen Recording permission). To record the README's scripted clips again, run
`uv run scripts/demo-grid/record.py` (it needs Chrome and ffmpeg).

To change the logo or the menu bar glyph, edit `brand/app-icon.svg` or `brand/tray-template.svg` and run
`scripts/export-icons.sh`. It renders both with transparent backgrounds and rebuilds `src-tauri/icons`.

## Where things live

The README says what Vayun is, how to start it and what a person must know before running it. Settings,
steps and limits go into a guide in [`docs/`](docs/README.md). A new guide gets a line in that index.

`README.zh-CN.md` is a translation of `README.md`, with the same sections in the same order. Change both in the same pull
request. The guides are in English only.

| Area | Start here |
| --- | --- |
| The bar, screen ink, the mascot, voice | `src/ui/`: `view.ts`, `inkView.ts`, `mascotView.ts`, `voice.ts` |
| Overlay state, shortcuts, the protocol in TypeScript | `src/core/` |
| The Settings and welcome windows | `src/settings/`, `src/welcome/` |
| Windows, tray, hotkeys, keychain, the bridge process, the MCP socket | `src-tauri/src/` |
| When the agent asks first | `bridge/openskydive_bridge/gate.py`, `confirmation.py` |
| Pause, resume and stop | `bridge/openskydive_bridge/arbiter.py`, `hands_off.py` |
| Private mode: which apps the agent may use | `bridge/openskydive_bridge/scope.py` |
| Models and providers | `bridge/openskydive_bridge/providers.json`, `model_config.py` |
| The agents | `jiuwen_agent.py` (default), `real_agent.py` (classic, `VAYUN_AGENT=classic`), `fake_agent.py` (`--demo` and tests) |
| The Windows app's agent, desktop driver and voice, with its own copy of the rows above on asking, pausing and Private mode | `src-tauri/src/native_agent/`, `src-tauri/src/desktop_driver/`, `src-tauri/src/native_voice/` |
| The MCP server and command line | `src-tauri/src/mcp_native/`, `src-tauri/src/mcp_mode.rs` |
| Keys kept out of text and logs | `bridge/openskydive_bridge/redact.py` |
| The contract every part tests against | `protocol/fixtures.jsonl` |
| Installers | `scripts/build-dmg.sh`, `scripts/build-exe.ps1`, `scripts/build-linux.sh`, `scripts/bundle-runtime.sh` |
| Logo and icons | `brand/`, then `scripts/export-icons.sh` |

## Rules

1. **Tests never touch your real screen, the network or a model.** Use the scripted agent and the fakes in
   `bridge/tests/` (`desk_fakes.py`, `fake_app.py`). A test that needs the real thing is marked `live` and
   runs only from `scripts/test-live.sh`.
2. **Keep the safety behaviour.** Asking before risky steps, Esc Esc, pausing when you touch the mouse or
   keyboard, and Private mode's one app stay as they are. A change that makes the agent ask less often needs a
   proposal first.
3. **Keys never appear in text.** Not in logs, errors, events, tests or fixtures. Keys come from the keychain
   or the environment; `redact.py` scrubs what the bridge sends.
4. **No telemetry.** A new network destination, permission or file on disk is named in the pull request and in
   [docs/privacy.md](docs/privacy.md). Change the README's
   [summary](README.md#what-leaves-your-computer) only when it stops being true.
5. **Pin what you add.** Give a new dependency a version range and say why it is needed. Pin GitHub Actions by
   full commit SHA, as the existing workflows do.
6. **Change the protocol first.** A new or changed event goes into `protocol/fixtures.jsonl`, which the
   TypeScript, Rust and Python tests all read.
7. **Match the code around you.** Rust is formatted with `rustfmt` (`src-tauri/rustfmt.toml`) and must pass
   `clippy -D warnings`. TypeScript and Python have no formatter yet.

## Recipes

### Teach "asks first" another language

The agent asks before a step whose title, code or pressed button names something hard to take back: sending,
deleting, paying, buying, publishing.

1. Add the words to `_RISKY_ELSEWHERE` in `bridge/openskydive_bridge/gate.py`. Words that confirm a dialog
   ("OK", "Confirm") go into `_CONFIRM`, which is read only in a button's label. Chinese, Japanese and Korean go
   into `_RISKY_CJK`.
2. Leave out words that also have a harmless meaning, and say so in the comment above the list, as it does for
   German *zahlen* and Russian *перевести*.
3. Add cases to `bridge/tests/test_risky_elsewhere.py`: titles and labels that must ask, and harmless ones that
   must not.
4. Do the same for the Windows app, which has its own lists: `src-tauri/src/native_agent/commitment.rs`, and
   `commitment/label.rs` for the words in a button's label. Their tests are in the same files.

[#41](https://github.com/jirawatp/Vayun/pull/41) added Russian this way. Say on
[#83](https://github.com/jirawatp/Vayun/issues/83) which language you are taking.

### Add a model provider

1. Add it to `bridge/openskydive_bridge/providers.json`: its id, name, address (`null` only when the person
   enters it), the variable that holds its key and the page where people get one. Use `null` for the key and its page
   when it runs locally. Set `suggestedModel` only to a model you ran a desktop task with, and leave it empty
   otherwise; `exampleModel` is grey text in an empty field. The bridge, the app's core and its windows all read this
   file: the welcome window and Settings then offer the provider, and `redact.py` scrubs its key.
2. If it needs more than an OpenAI-compatible client, choose its client in `resolve` in
   `bridge/openskydive_bridge/model_config.py`.
3. Add it to [docs/models.md](docs/models.md) and [docs/privacy.md](docs/privacy.md), and to the provider lists in the
   README.

Add its address and key variable to `bridge/tests/test_model_config.py`, and its key variable to the table in the
tests of `src-tauri/src/keys.rs`.

### Add an MCP tool

Start with the [Drive](protocol/mcp-drive.json) or [Handoff](protocol/mcp-handoff.json)
contract. Both sets include `task_status` and `stop`. Rust builds the tool lists in
`src-tauri/build.rs` and dispatches requests in `src-tauri/src/mcp_native/`.
`act` accepts a single [structured action](protocol/mcp-action.json) or one supported
literal SDK call. Keep both forms subject to the same checks in `action.rs`.
Add Rust tests for discovery, valid use and refusal, then update [the MCP guide](docs/mcp.md).
The previous Python implementation in `bridge/tests/mcp_reference/` is for compatibility tests only.

## Pull requests

- **One change per pull request.** Two fixes are two pull requests.
- **Keep it small.** Aim for under 300 changed lines of code. Tests, docs and generated files such as lock
  files are not counted. Above 500, say in the description why it is one pull request.
- **Title:** `[Fix]`, `[Feat]`, `[Docs]`, `[CI]` or `[Chore]`, then what changes for the user, for example
  `[Fix] Grey out the mic and say so when voice is not available`. Pull requests are squash-merged, so the
  title becomes the commit on `main`.
- **Fill in the template.** Start with why: the problem, and who has it. The `pr-text` check reads the title
  and the description and lists what is still missing. Edit them and it runs again. It does not block a
  merge.
- **A fix comes with a test** that fails without it.
- **Anything you can see** comes with a before and after picture or clip.
- **Licence.** Contributions are licensed under [Apache-2.0](LICENSE). No sign-off line is needed.

The maintainers in [`.github/CODEOWNERS`](.github/CODEOWNERS) are asked for a review automatically. If a week
passes without a reply, mention one of them on the pull request.

## Using AI tools

AI tools are welcome. You are responsible for what you submit:

- **Read every line** of the change and be able to explain it without the tool.
- **Run the checks yourself** and paste what they printed. List the checks you could not run; a result the
  tool wrote is not a test result.
- **Say which tool you used** and for what, in the pull request.
- **Edit what it wrote** in issues and comments, so they are accurate and short.

Coding agents should read [AGENTS.md](AGENTS.md). A pull request its author has not checked or cannot
explain may be closed.

## Safety when you review

A branch can click and type in your apps and read your keys. Do not run someone else's unreviewed branch on
your own desktop or with your own keys. Read the diff first, including scripts and workflows, and try it in a
virtual machine or a spare user account.

Report vulnerabilities privately: see [SECURITY.md](SECURITY.md). Everyone taking part follows the
[Code of Conduct](CODE_OF_CONDUCT.md).
