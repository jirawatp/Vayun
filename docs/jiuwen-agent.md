[← Vayun](../README.md) · [All guides](README.md)

# The agent (v2, the jiuwen agent)

The Windows app has no Python and does not run the agent described on this page. It uses a
[native Rust planner](rust-migration.md#phase-1-progress-on-windows). A [local visual Handoff](rust-migration.md#local-visual-handoff-on-windows)
can propose a checked plan after reading a foreground image. Vayun asks
for each action and verification locally. For background tasks, see the
[separate Drive and bar controls](rust-migration.md#directed-background-input-on-windows).

The compatibility worker uses the jiuwen agent (v2), assembled on openJiuwen's `DeepAgent` with the
computer-use driver's tools. Nothing needs to be set for it. The agent Vayun used before it (v1, the
classic agent) is still there as an option: see [The classic agent (v1)](#the-classic-agent-v1).

It has two tools:

- `computer_use`, which runs a few lines of code against the driver: read an app's tree or picture, click,
  type, press keys;
- `run_plan`, which carries out several steps in one app in one model call: clicks, typing, keys,
  scrolls and waits, each by an element of the app's tree. Each step can carry a check, such as a text that
  must be in the tree afterwards. The plan stops at the first check that fails, at a dialog or sheet that
  opens, or when you pause, stop or change the instruction. A step the plan counts as risky (one the gate
  would ask about, a shortcut not known to be harmless, keys it cannot read, typing into whatever has the focus)
  is asked about first. In a dry run and in Guide mode each step is shown in turn and none runs.

With the local model installed it has two more, `locate` and `watch_and_click` (below).

A new instruction while a task runs (a follow-up typed or said in the bar) is read at the agent's next model call,
in the same run: the step in progress ends first (at most 15 s for a step that sends input), the steps the model
had planned after it do not run, and a plan stops at its next step.

The agent trims earlier screenshots and text before the first model call of each instruction. This usually
preserves the cached prompt during that instruction. On the qa/demo tasks (139 runs, Haiku 5.5), the
conversation grew by about 2,400 tokens per model call (median, at most 5,400). One instruction makes at most 40
model calls, so it ends at about 110,000 to 230,000 tokens: inside the 1,000,000-token window of Haiku 5.5 and
Sonnet 5.5, but a model with a window of 128,000 tokens or so can reach it.

If the model refuses the conversation as too long, the agent shortens window text and screenshots the model has
already read, then makes the same call again, and shortens further if it is refused again. Results the model has
not read yet are cut last, and what each step of a plan did is kept. The refused call ran no desktop action, so
none is repeated. When nothing is left to shorten the task fails, and the app says to start a new task or choose
a model with a larger window. The shorter conversation costs the prompt cache for that call, and the agent does
not summarise, so it may read a window again. It knows a refusal by its words, those of the common providers. A
model server that cuts a long conversation without an error gets no such retry: give a local server a context
length large enough for the task. The same holds for a refusal sent as a rate limit, a key or a credit error.

How it compares with v1 on the same tasks, on macOS, Windows and Linux: [Benchmarks](benchmarks.md#results-at-a-glance).

## Desktop screenshots and HTTP 413

Both agents keep every screenshot until the endpoint returns HTTP 413. Once the encoded tool screenshots
exceed 768 KiB, the agent tries JPEG on that capture and subsequent ones. Appending another screen leaves
the earlier pictures unchanged for prompt caching. JPEG keeps pixel dimensions but can reduce fine detail.
The original tool results stay intact.

If the endpoint rejects a request with HTTP 413 before any output, the agent keeps only the latest
capture and targets 192 KiB for its images. It retries the model call once if this saves space.
The desktop action runs only once. Later requests in that conversation use the smaller format.

These targets cover screenshots only. A detailed capture, tool descriptions or lengthy text can still
exceed the endpoint's limit. If the error persists, start a new task or check the endpoint's request size limit.

## The classic agent (v1)

The following describes the compatibility release. In the isolated
Windows Rust development package, [Classic on the bar](rust-migration.md#private-visual-tasks-and-classic-on-windows)
supports a smaller local profile. It asks for a fresh task after a change
and does not run Python.

v1 is the agent computer-use ships, `ComputerUseAgent`, which Vayun ran until v2 replaced it. It has
`computer_use` alone (no `run_plan`, `locate` or `watch_and_click`), the same model settings, keys, modes, Private
mode and checks, and no run log. A new instruction stops the task and starts it again with that instruction. It
trims earlier screenshots and text before every model call, so its conversation grows more slowly (about 1,500
tokens a model call on the qa/demo tasks); openJiuwen's summariser, which comes with it, is built to summarise once
when the provider refuses the conversation as too long and then try again (that path was not measured here).

**When to use it**: to compare v2 with what came before, or to go back to it if v2 does worse on a task of yours
(please [report it](https://github.com/jirawatp/Vayun/issues/new?template=bug.yml), naming the agent).
On the tasks measured so far v2 succeeded about as often in total, with fewer model calls, and was clearly
faster on the inbox task and, with the local model, on the click test ([Benchmarks](benchmarks.md#results-at-a-glance)).

**How to switch**: set `VAYUN_AGENT=classic`. The bridge reads it when it starts. An app opened from the
Dock, the Start menu or a launcher does not see a variable set in a shell profile:

- macOS: `launchctl setenv VAYUN_AGENT classic`, then quit and open Vayun
  (`launchctl unsetenv VAYUN_AGENT` to go back; it lasts until you log out);
- Windows: Settings → System → About → Advanced system settings → Environment Variables, a user variable
  `VAYUN_AGENT` with the value `classic`, then quit and open Vayun;
- Linux: a line `VAYUN_AGENT=classic` in a file in `~/.config/environment.d/`, then log out and in;
- from a checkout: `VAYUN_AGENT=classic scripts/start.sh`.

Unset, `jiuwen` or `default` runs v2. Any other value runs no agent: each task fails at once and the app shows why,
naming the variable and its values, so a misspelling never runs an agent you did not pick.

## What leaves your computer, and the run log

What it sends to the model provider: your task, and the screenshots and accessibility text of the app it works in
(as v1 did). `run_plan`'s answer to the model holds the app's accessibility
text after the plan and, when a check fails, up to three short lines of what the app shows instead, with
keys held in the bridge's environment replaced.

It can keep a run log on this computer, one JSONL file per run, kept 7 days (at most 2000). That is off unless
`VAYUN_RUN_LOGS` names a folder for it when Vayun starts. The log holds timings,
step kinds, the model's id, token counts and generation ids, not your task, window titles, trees or code; typed text only by its length. From a
checkout, `uv run scripts/run-times.py` prints where the latest runs spent their time (preparing, the
model, the driver and each plan step), per run and as medians. The native Windows build writes the same kind of
file; [what differs](rust-migration.md#timing-logs-on-windows).

The agent lists the running apps once before a task's first step, and again when an app quit or restarted
since it was last read, so a read finds the app's new process. The list is not sent to the model.

## The local model: `locate` (off by default)

**What it does today.** The local model is used for one thing: repeated clicking (`watch_and_click`), such as the
click test in [Benchmarks](benchmarks.md#blue-square-click-benchmark). In everyday tasks it is offered but not
used: in every qa/demo run so far (macOS, Windows, Linux), the cloud model never called `locate` or
`watch_and_click` and worked from screenshots and the app's tree, so loading the local model did not change those
tasks. Making everyday tasks use it is planned for a later version. No installer includes its files (about
4.5 GB), and the Windows and Linux installers do not include PyTorch, which only it needs.

The agent can also find a described target ("the third star") in an app's window with a vision model
that runs on this computer, GUI-Actor-2B, and click it there. It is off by default: Vayun does not ship
the model or its runtime, and the bridge never downloads anything. It turns on when all three are there:

1. **The v2 agent**: the default (not `VAYUN_AGENT=classic`).
2. **A backend** in the bridge's environment, after `scripts/start.sh` has set it up once. On Apple silicon:

   ```bash
   uv pip install --python bridge/.venv -e "bridge[local-mlx]"
   ```

   On Linux or Windows with an NVIDIA card it is PyTorch instead (`bridge[local-torch]`, after the CUDA build of
   `torch` and `torchvision`): see [docs/local-model.md](local-model.md#1-install-a-backend-into-the-bridges-environment-in-a-checkout).
   For the installed Linux app, PyTorch goes into the app's own runtime instead: see
   [With the installed app](local-model.md#with-the-installed-app).
   About 780 MB.
3. **The model's files**, about 4.5 GB, at the pinned revision, into the Hugging Face cache
   (`~/.cache/huggingface/hub`):

   ```bash
   bridge/.venv/bin/hf download microsoft/GUI-Actor-2B-Qwen2-VL "model.safetensors" "config.json" "generation_config.json" "preprocessor_config.json" "chat_template.json" "tokenizer.json" "tokenizer_config.json" "vocab.json" "merges.txt" "added_tokens.json" "special_tokens_map.json" --revision 8f87b366d004425a9823502553e2097c71116ece
   ```

   The bridge checks each file's SHA-256 before it loads the model; to check the large one by hand, see
   [docs/local-model.md](local-model.md#3-what-the-bridge-checks).

It needs about 5 GB of memory while loaded (Apple silicon, or an NVIDIA card; a CPU only when you ask for it).
A call takes about 1 s. To see whether it is on, and why not:

```bash
cd bridge && .venv/bin/python -c "import os; from openskydive_bridge.locate_model import choose, Unavailable; b = choose(os.environ); print('locate is not offered: ' + b.reason if isinstance(b, Unavailable) else 'locate is offered')"
```

The bridge's log says the same line when the agent starts. `VAYUN_LOCATE=off` turns it off again;
`VAYUN_LOCATE_PRELOAD=1` loads the model when the first task starts instead of at the first call. Settings,
what `locate` answers and its known limits: [docs/local-model.md](local-model.md). Licences: the model's
weights are MIT, built on Qwen2-VL-2B-Instruct (Apache 2.0); the code adapted from GUI-Actor is MIT (see
[Acknowledgements](../README.md#acknowledgements)).

## Repeated clicking: `watch_and_click` (off by default)

With `locate` on, the agent can also click the same kind of target again and again with the real
mouse, using the same model and files (nothing more to download). There is no switch of its own: it is
offered with `locate` on macOS and Windows (the driver's text recognition), where the desktop's idle time
can be read, and on Linux under X11 with the `local-ocr` extra (RapidOCR) and the screen stream; not with
`VAYUN_LOCATE_DEVICE=cpu`. `VAYUN_LOCATE=off` turns it off too. The bridge's log says when it is not
offered, and why ([where it is offered](local-model.md#where-it-is-offered)).

- **Control mode**: one control in one place (a counter's button, a Next button that stays put). Before each
  click it checks that the control is still the same: place, text, the text beside it, the window's text,
  its look. It stops when any of them changes.
- **Area mode** (`region`): a target with no text that shows somewhere new each time (a game's lit cell),
  inside an area of the window you agree to. Also needs the app in front and the pointer to be readable,
  and this app's overlay to show the question's picture.

It asks you every time it starts, even with confirmations off (the area mode with a picture of the area).
Default limits 30 s and 600 clicks, at most 120 s and 1000.

**To stop it**: in the area mode, press **Esc** once or move the mouse (the pill says so; while it clicks,
the bar lets clicks through and cannot be clicked). In the control mode, Esc Esc, Stop, or using the mouse or
keyboard. Both stop when another app comes to the front, at their limits, and with a pause, a stop or a new
instruction.

**Guaranteed**, whatever the model answers, because the bridge checks each click itself: every click lands
inside the control or the area you agreed to, in that window; it is asked every time it starts; in the area
mode nothing is clicked until the overlay has said it stepped aside and holds Esc, and at most one click is
sent after your input begins (with the exceptions in the docs). **Best effort**: whether what it clicks is
the thing you mean. Details, the known limits (among them: the pointer tolerance is not yet measured on the
desktop, and on Windows only the area mode has run, on one machine):
[docs/local-model.md](local-model.md#watch_and_click-repeated-clicking-off-by-default).
