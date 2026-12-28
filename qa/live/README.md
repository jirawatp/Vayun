# Live QA: small desktop tasks against a baseline

A repeatable live check of Vayun on a real macOS desktop. It moves the mouse and types: do not
touch the mouse or keyboard while it runs (the preflight prints the estimated screen time).

```sh
python3 qa/live/run.py --preflight-only   # check the preconditions only
python3 qa/live/run.py --smoke-only       # preconditions + smoke check (~20 s, no cloud, clicks Calculator's AC once)
python3 qa/live/run.py                    # calc and form with v1, the classic agent (`default`), 1 cold + 3 warm runs each
python3 qa/live/selftest.py               # offline check of the reset, success and verdict rules (no screen, no cloud)
python3 qa/live/e2e.py                    # two checks through the app's own window (needs the debug app)
```

Options: `--tasks calc,form`, `--agents default,default:anthropic`, `--model claude-sonnet-5-5`, `--warm 3` (at least 1),
`--bridge-python` (default: this repository's `bridge/.venv`), `--out DIR`, `--diag` (log the pause
check's decisions next to each run), `--confirm allow|skip|off` (see below). `python3 qa/live/summarize.py DIR`
re-summarizes a results directory.

**Questions.** The bridge asks before risky steps, and once the change that asks before the agent takes over
the mouse and keyboard is merged, before those steps too. A question nobody answers would stop the run, so the
suite answers it: `--confirm allow` (the default) answers Allow at once, `skip` answers Skip, `off` starts the
bridge with `--no-confirm` so it never asks. Allow is the default because it keeps the agent's steps what
they are for a user who agrees, so time and calls stay comparable with the baseline (measured with
`--no-confirm`, when nothing asked); Skip changes what the agent does next and is for measuring that on
purpose. Each run records how many times it was asked and the questions (`asked`, `questions` in
`runs.jsonl`); `summary.md` shows the count per run.

**Status.** The offline self-test passes. On this branch, calc and form ran on a real macOS desktop
(`--tasks calc,form --agents default,default:anthropic --warm 3 --diag`), and `baseline.json` comes from that
run. That run's code also had two changes that come in their own pull requests: `HandsOff` keeping every
recent span of the agent's own input, and the computer-use commit pinned in `scripts/computer-use.ref`.
Without the first, a form run can pause with nobody at the desk; the suite counts such a run as invalid, not as
a failure. `e2e.py` has not been run on this branch.

### The fast agent (PR #6)

The `fast` agent value, the `click` benchmark task and the smoke checks `driver`, `capture`, `input-tap` and
`click-model` belong to the fast agent in `agent/`. On a checkout without `agent/` they are skipped with the
reason printed (`SKIP ...`), the defaults are `--tasks calc,form --agents default`, and the self-test skips the
two checks that need `vayun` importable. Where `agent/` is present they run as before; its helpers
(`agent/native/dist/`), the GUI-Actor-2B model and their permissions are then checked by the preflight.

### Agent values

- `default`: v1, the classic agent (`VAYUN_AGENT=classic`; the name is from when it was the bridge's
  default; [what it is](../../docs/jiuwen-agent.md#the-classic-agent-v1)) with provider `custom`, Anthropic's OpenAI-compatible endpoint through the
  recording proxy (no prompt caching). The baseline's configs use this one.
- `default:anthropic`: v1 with provider `anthropic`, so the bridge uses openJiuwen's Anthropic
  client with prompt caching; `anthropic_proxy.py` points that provider's address at the recording proxy for
  the run (QA only). `summary.json` then shows each run's `cache_read_tok` and `cache_write_tok`.
- `jiuwen`: v2, the bridge's default agent, with provider `custom` through the recording proxy. No baseline
  of its own yet: compare it with `default` in the same run.
- `fast`: the fast agent, only where `agent/` is present, and only for the `click` task: the bridge has no fast
  agent, so `calc` and `form` refuse it.

## Spoken tasks

```sh
bridge/.venv/bin/python qa/live/spoken.py --out DIR --browser "/path/to/Google Chrome for Testing.app"
bridge/.venv/bin/python qa/live/spoken.py --out DIR --tasks sum,open-only --bridge-root ../another-checkout
```

Eleven sentences ([`spoken_tasks.py`](spoken_tasks.py)), said by macOS `say` and sent to the bridge as microphone frames.
`--bridge-root` runs another checkout's bridge with the same sentences, to compare two commits. It needs
`GEMINI_API_KEY` for cloud voice, the brain's key (`OPENROUTER_API_KEY` by default), the local speech models
([docs/live-voice.md](../../docs/live-voice.md)) and the driver's permissions. The sentences and what the agent reads
of the test apps go to those two services, as in the app. Quit Calculator, Dictionary and Google Chrome for Testing
first: a run starts with them closed and closes them at its end.

[`locked_bridge.py`](locked_bridge.py) lets the agent use only Calculator and Dictionary, or for a page Google Chrome for
Testing. Each run writes its events, a [profile](../../docs/benchmarks.md#run-profiles) and a line in `runs.jsonl`;
`false_start` says that it did something the sentence does not ask for.

## Preconditions (checked by the preflight; it stops on any)

- `ANTHROPIC_API_KEY` in the environment. It is passed to the agent, never printed or written.
- `bridge/.venv` with this repository's `bridge` installed editable and the openJiuwen computer-use agent
  (`scripts/setup-agent.sh`). It must import this repository's `bridge/` unchanged; the preflight compares
  them. Do not rerun `scripts/setup-agent.sh` on a working setup: it rebuilds the driver, which then needs new
  grants. The venv must not carry a driver-redirect `.pth`: the bridge's agents drive the desktop from an MCP
  child with a minimal environment, and the preflight stops if that child would resolve another driver.
- Accessibility and Screen & System Audio Recording for the driver (`Jiuwen CUA.app`, at the path the
  preflight prints; it checks both). The suite always uses the driver as installed (`BENCH_GRANTED_DRIVER=0`).
- Google Chrome in `/Applications`.
- With two displays, each run records the task windows and the Dock's window (`windows_before` in `runs.jsonl`).

## Smoke check

After the preflight, `run.py` runs `smoke.py` with the bridge python: each agent's own path to the desktop,
in seconds, without cloud calls, and stops on any failure with the app and setting to fix (`--no-smoke` skips
it, and is refused together with `--smoke-only`; `bridge/.venv/bin/python qa/live/smoke.py --no-input` runs it without sending input).

| Check | For | What it proves |
| --- | --- | --- |
| `driver@mcp-env` | default, jiuwen | the driver as its MCP child reaches it (minimal environment): Accessibility and Screen Recording. Without Screen Recording nothing fails, the agent works blind from the tree and the form task takes ~4x longer |
| `calc-click` | default, jiuwen | input through the driver takes effect: the key 7 makes the display read 7, then Calculator's All Clear clicked by element makes it read 0 |
| `driver`, `capture`, `input-tap`, `click-model` | fast agent | see `smoke.py`; skipped without `agent/` |

Agents map to checks in `smoke.AGENT_CHECKS`; an agent value without a line there gets the shared driver checks
and a note, so a new agent only needs one line.

## Verdict and baseline

`summarize.py` (run by `run.py` at the end) judges the run against `qa/live/baseline.json` and writes the verdict
as the first line of `summary.md` and into `summary.json`; `run.py` exits with its code.

| Verdict | When (per config `<task>/<agent>`) |
| --- | --- |
| FAIL (exit 1) | warm success rate below the baseline's, or with no baseline any valid warm run failed; a valid cold run failed; click: accuracy more than 5 points lower |
| SLOWER (exit 1) | warm median time more than 30 % above the baseline's or more than 2 extra median cloud calls; click: hits/min 30 % lower or mean reaction 30 % higher |
| UNTRUSTED (exit 2) | fewer than half the planned warm runs valid, a different model, a baseline that never succeeded, a config's task run that crashed (exit code not 0), or a planned config with no result (NO_RESULT) |
| PASS (exit 0) | none of these |

A run where no config has a baseline also exits 2. Every baseline entry keeps the commit, model and results
directory it came from. `baseline.json` keeps `calc/default` and `form/default` from this repository's own run
(written by `verdict.write_baseline` from a clean run's summary, these two configs only). It replaced numbers
measured on the PR #6 branch, where `form/default` took 10.92 s against 14.65 s here.
The baseline changes only on request, and only from a run with clean `bridge/` (and `agent/` where present):
`run.py ... --write-baseline`, or `summarize.py RESULTS_DIR --write-baseline` for a finished run. It replaces the
run's configs and keeps the others; configs without a successful warm run are skipped. Configs of a new agent
value are reported as `NO_BASELINE` until one is written: their successes are judged (every valid warm run must
succeed), their times are not.

## End-to-end checks

`qa/live/e2e.py` drives the real app the way a person does: the debug build (`npx tauri build --debug --no-bundle`)
starts its own bridge and the bridge's default agent (v2), with a throwaway `VAYUN_HOME` (never the real settings or
keychain), provider `custom` through the recording proxy, microphone off. No voice.

- `ui-text`: type the Calculator request into the app's input, press Return; passes when the app shows the task
  done and Calculator reads 84.
- `pause-resume`: the same; while the agent works, Shift is pressed through the desktop driver. The app must show
  Paused within 2 s; Resume is clicked and the task must still end with 84.

The app's phase is read from its buttons (Resume, Retry, Follow up, Pause/Stop). A pause the test did not cause
is resumed and makes the case UNTRUSTED. `e2e.py` does not answer the app's questions: a step that asks waits in
the app until the case times out (`--timeout`, 120 s). Results: `results/e2e-*/e2e.json`, with every window read in
`<case>.timeline.txt`. Exit 0 pass, 1 fail, 2 untrusted or a precondition missing.

## Background mode (macOS, Windows, Linux)

`qa/live/background.py` opens two windows: the form page in a browser (the target) and, over it, a small text window
that has the keyboard focus (the front window, `background_front.py`). The task runs in the target. The front window
counts every loss of focus and every pointer move, and the app in front is sampled about 5 to 10 times a second.

```sh
bridge/.venv/bin/python qa/live/background_selftest.py                          # the verdict rules only: no window
bridge/.venv/bin/python qa/live/background_run_selftest.py                      # the runner's own logic: no window
bridge/.venv/bin/python qa/live/background.py --out DIR                         # scripted steps: no model, no key
bridge/.venv/bin/python qa/live/background.py --out DIR --brain live --runs 3   # the real model: costs a little
```

On Windows the program is `bridge\.venv\Scripts\python.exe`; set `PYTHONUTF8=1`. On Linux it needs X11, a window manager,
`xdotool` and Tk (`python3-tk`). On macOS add `--browser` with the program of Google Chrome for Testing, so that your own
Chrome is never the target. It sends real input: hands off the mouse and keyboard while it runs.

| Case | What runs | Passes when |
| --- | --- | --- |
| `driver` | the steps straight through the driver, no bridge | the form is right; the front window kept the focus; the pointer stayed |
| `task` | the same through the bridge in Background mode | as `driver`, with no question to take over the mouse and keyboard and no pause |
| `typing` | `task`, while the script types into the front window | as `task`, and the front window got exactly what was typed |
| `covered` | `task`, with the target fully under the front window | as `task` |
| `act` | the same steps in Act mode, the control | the target comes to the front (skipped on Linux, where Act brings nothing forward) |

`--cases voice` is asked for by name, on macOS only. It says the sentence to cloud voice with **Streaming** on, where one
Gemini Live session hears and acts. It needs `GEMINI_API_KEY`, the local speech models and the bridge's `gpt-live` or
`local-words` extra. The agent may use the two test windows only ([`locked_bridge.py`](locked_bridge.py)).

On Linux the driver may use the real mouse and keyboard for any input, so the bridge must ask before every input step:
all are answered Skip and the form must stay empty. `driver` is skipped there. Before each case the script types one letter
into the front window, as a person using it has. Without it, Edge came to the front for 0.2 to 0.3 s on a Windows machine
that nobody had touched.

A takeover question is answered Skip, any other Allow. With `--brain live` the bridge runs in Private mode with the test
browser only, and the page's text and pictures go to the model's provider. INVALID means that a precondition failed, for
example that a window was never seen in front before the task. `runs.jsonl` has the evidence, `*.steps.json` the driver's
answers. `.github/workflows/background-mode.yml` runs the scripted cases on Linux. The Windows app has no Python bridge:
its own check on a real desktop is `.github/workflows/windows-desktop.yml`.

## The edge ring on Linux (manual)

`python3 qa/live/linux_ring_check.py` checks, on a Linux (X11) desktop where the edge ring shows (a task running,
or the app in demo mode, `VAYUN_FAKE=1`), that the ring takes no click and that the screen stream may lie
under it:

- there are four `Vayun ring` windows, all mapped;
- each one's input shape, and its top level's (the window manager's frame), is empty, 0 rectangles. tao's own
  click-through leaves 1 by 1 px; the stream helper lets a strip over the streamed window only with an empty one;
- each strip is at most 32 px thick (the helper's limit);
- the pointer, moved by XTest to each strip's middle and put back after, lands in another window, not the strip.
  `--no-pointer` leaves the pointer alone.

It prints PASS or FAIL per check; exit 0 all pass, 1 one fails, 2 no ring or no X display. It reads the X server
only (libX11, libXext, libXtst) and sends no click. Not run in CI: it needs the app's ring on a desktop. Its
verdict rules are in `selftest.py`.

## The tasks

| Task | Reset before each run | Input | Success (decided by the suite, not by the agent) | Metrics |
| --- | --- | --- | --- | --- |
| calc | Calculator quit and reopened, then cleared; its display must read 0 | "Compute 12 times 7 in Calculator. Press AC first to clear it." through the bridge (mode `act`, questions answered as `--confirm` says) | after the run, Calculator's display, read from its accessibility tree through the same driver, is exactly 84 | wall time, cloud calls and each call's duration, output tokens |
| form | the suite's form page (`form_page.py`) served fresh in a new Chrome `--app` window; its state must be `{}` | "In the form in the Google Chrome window, type the name Ada, pick Banana, light the star, then submit the form." | the page server's state equals `{name: Ada, fruit: Banana, starred: true, submitted: true}` | as calc |
| click (fast agent only) | a fresh benchmark window from `agent/benchmarks/click/` | `vayun run click` | the page's own result JSON | hits/min, mean reaction ms, accuracy % |

Each calc/form config runs in one bridge process: run 0 is cold, runs 1..N warm. Medians use warm, valid runs.
A run succeeds only if the app reaches the goal and the agent ends with `done`; ending `failed`, `stopped` or at
the timeout is a failure even when the app looks right. Events of another run (a late `stopped`) are ignored.
`run.py` refuses task or agent names it does not know, and an `--out` that already holds results.
A run in which the bridge reports `paused` (it saw mouse or keyboard input) is stopped and counted as invalid,
not as a failure. Model calls go through `rec_proxy.py`, a local recording proxy to api.anthropic.com that logs
timing and token usage, never request bodies or headers.

## With a local model

`bridge_task.py` alone needs no cloud key: it takes the provider and the model from the environment. Start Ollama with
the model first ([setup](../../docs/models.md#run-the-agent-on-a-local-model)). These two commands repeat the Calculator and
form runs in that section. They click and type; `--private-app` keeps the agent to the one app, and `--browser` opens
the form away from your own Chrome windows.

```sh
export VAYUN_PROVIDER=ollama VAYUN_MODEL=qwen3.5:9b VAYUN_AGENT=jiuwen VAYUN_LOCATE=off COMPUTER_USE_POINTER=0
bridge/.venv/bin/python qa/live/bridge_task.py --task calc --agent jiuwen --timeout 240 --private-app Calculator --out /tmp/local-calc
bridge/.venv/bin/python qa/live/bridge_task.py --task form --agent jiuwen --timeout 130 --private-app "Google Chrome for Testing" \
  --browser "/PATH/TO/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing" --out /tmp/local-form
```

Each run's result is a line in `runs.jsonl` in the `--out` folder. The Dry run in that section went through the bridge
from a script that is not in this repository. To repeat it, choose **Dry run** in the app and ask for Calculator's
buttons.

## Output

`qa/live/results/<UTC stamp>/` (git-ignored): `meta.json` (preflight, commit binding, options, skipped parts),
`summary.md` / `summary.json`, `proxy.jsonl` (one line per model call), `tasks/` (`runs.jsonl`, events per run,
Calculator trees before/after), and `qally-runs/`: one QAlly run record (`qally.run/1`) per run with evidence
hashes. If a QAlly checkout is at `~/Projects/qally` (or `QALLY_HOME`), the summary schema-checks those records.

## Linux safety checks

In the `linux-remote-start` job, a private Xvfb and session bus keep the test input away from a real desktop.
The checks strip API keys and use the local scripted model from `bridge/tests/jiuwen_stand_ins.py`.
The actual bridge, jiuwen, driver and safety checks run against a temporary GTK text field.

- During a model wait, a mouse move and a key press must each pause their own task within one second.
- A step called “Pay the invoice” only types four digits into the test field. It must ask first.
  Refusal must leave the entire input log empty. Approval must type the digits. A neutral control must type without asking.
- Pause and Stop each have to land during a 190-character entry. At most five more characters may arrive,
  the entry must remain incomplete, and its length must then stay fixed. Only a pause from the requested
  command counts. Input takeover or a pause already queued before the command fails the test.
- A separate run uses the built app in demo mode. A single Escape must leave the MCP task working for over a
  second. Two quick presses must stop it within 1.5 seconds.

The `linux-remote-start` CI artifact includes the startup log, the Escape app and check logs, and per-case
bridge stderr under `safety-x11/`. It excludes the GTK input files. Logs from completed steps survive later failures.

With the Linux dependencies from `.github/workflows/tests.yml`, run `scripts/setup-agent.sh` and build the app
as in that job. Run each command from the repository root.

```sh
xvfb-run -a -s "-screen 0 1920x1080x24" dbus-run-session -- sh -ec \
  'openbox & sleep 1; bridge/.venv/bin/python qa/live/safety_x11.py'
xvfb-run -a -s "-screen 0 1920x1080x24" dbus-run-session -- sh -ec \
  'openbox & sleep 1; bridge/.venv/bin/python qa/linux-remote-start/check.py --check-escape --app src-tauri/target/debug/vayun'
```
