# Local model: desktop checks

Three scripts that check, on a real Mac, what the offline tests cannot: the driver's per-window
pictures, the MLX locate model, and watch_and_click on the real mouse. Each runs in one go, judges
itself and writes one JSON result file (default `qa/local-model/results/<time>_<name>.json`,
ignored by git): what ran (commit and whether the tree was dirty, driver commit, machine), the
measurements, each check with PASS or FAIL, and the verdict.

Every script has `--dry-run`, which uses stand-ins for the driver, the windows and the model and
touches nothing on the desktop: it checks the script, not the product. `--real` is the real run.

Run from the repository root with the bridge's venv:

```bash
bridge/.venv/bin/python qa/local-model/window_read.py --real
```

```bash
bridge/.venv/bin/python qa/local-model/locate_bench.py --real
```

```bash
bridge/.venv/bin/python qa/local-model/click_bench.py --real
```

## a) window_read.py: reading a window as a picture (read only, about 2 minutes)

Opens one Chrome window with its own throwaway profile (and briefly a second one that covers it).
It clicks and types nothing. It needs no model. It judges:

| Check | Pass when |
|---|---|
| caption | 10 of 10 reads give a PNG of the size the caption says, `onScreen`, usable coordinates |
| redelivery | two reads with nothing changed both give a picture, and the same pixels |
| covered | with another window on top, the picture is still the page |
| preview | the preview stream gives at least 10 frames per second while the page animates (PR #6 looped at 10 Hz); still-page rate and frame size recorded. Also recorded, not judged (`read_parts`): where one read's time goes, from outside the driver: a `print(1)` call (connection and code runner), a call that only finds the app, the whole read (its excess is the driver's capture, PNG encoding and the picture's transfer, not split further without changing the driver), the picture's size, and this side's base64 and PNG decoding |
| text_check | locate's check of a point gives the word on each of the page's two orange patches (one near the top-left, one in the bottom-right corner, where taking the driver's rulers for window is off the most), each found in the delivered picture by its colour; a point on the ruler comes back as not checked. Picture size, rulers and capture size recorded (on Retina the capture is larger). Needs text recognition: fails on Linux |

## b) locate_bench.py: the local model (no mouse; GPU fully used for a few minutes)

Runs the backend the machine has: MLX on Apple silicon, else PyTorch (`VAYUN_LOCATE_BACKEND` picks one). On this Mac that means MLX unless told otherwise.

| Part | What | Pass when |
|---|---|---|
| first call | in two fresh processes in turn: default (load on first call) and `VAYUN_LOCATE_PRELOAD=1`, each 5 s after building the backend | recorded, no threshold |
| grid | 300 synthetic 16×16 grid pictures, "click the blue square" | p50 ≤ 716 ms per picture and ≥ 98% inside the lit cell (perf-roadmap-v4 T1) |
| star | 50 rounds of the star on a page in its own Chrome window, read through the driver | the same thresholds, against where the page itself says it drew the star (its place in CSS px and the window's sizes, posted with each round, mapped into the window's picture). A round whose page said nothing, or with no picture, is not judged and counted, and at least 90% of the rounds must be judged. Finding the star's outline colour in the picture is a cross-check only (`colour_check`: found, agrees, missing, elsewhere); for the first three rounds where it is missing or elsewhere, the picture is saved next to the results with the colours seen where the star should be |
| absent | 100 grid pictures with no lit cell: the model still points somewhere, its score must tell | ≥ 95% score below locate's floor (0.1; the probability inside the region pointed at) and ≥ 98% of the grid hits at or above it; every score is kept (`raw_scores`) and the best separating threshold recorded |
| small | 100 pictures of a 1440×900 pt window as delivered on Retina (1944×1215 px) with a 22 px target, located in the whole picture and with a 420×300 px `region` | ≥ 98% hits with the region, judged on 100 pictures or more (fewer: shown as SKIP, too few to judge); whole-picture hits recorded (a known weak spot: a target this small in the whole picture is mostly missed) |

`--no-desktop` skips the star part (no driver, no window).

### What b) needs before it can run: for you to decide

| | |
|---|---|
| Install | `mlx-vlm>=0.3` into the bridge's venv (it brings `mlx`): `uv pip install --python bridge/.venv "mlx-vlm>=0.3"`. The download size depends on what is already in the venv; `uv pip install --dry-run …` first shows what it would add. Nothing else is installed. |
| Download | Nothing on this Mac: GUI-Actor-2B (revision `8f87b366…`, 4.45 GB, checksum in `docs/local-model.md`) is already in `~/.cache/huggingface/hub`. On another Mac: the `hf download` command in `docs/local-model.md`, 4.45 GB. The scripts never download. |
| Where | The weights stay in the Hugging Face cache; on this Mac the file itself is in the cache's shared `blobs/bd/` folder, which the model folder links to. Results go to `qa/local-model/results/`. |
| Memory | About 5–6 GB per process that holds the model (4.45 GB of weights, plus working memory). The first-call part loads it in two child processes one after the other, then the main process loads it: at most one copy at a time. This Mac has 32 GB. |
| GPU | Fully used while the grid and star parts run, about 3–6 minutes; other GPU-heavy work slows both down. |
| Duration | About 5–10 minutes in all: two model loads for the first-call part (tens of seconds each), 300 grid pictures, 50 star rounds. |
| Desktop | The star part opens one Chrome window with its own profile, in front once, and reads it; no clicks. |
| Cleanup | `uv pip uninstall --python bridge/.venv mlx-vlm mlx` (and any packages it added, as the dry run listed). Keep the weights to run again; to free the 4.45 GB, `hf cache delete` (it removes the shared blob too; check that nothing else uses that blob first). Delete `qa/local-model/results/` when done. |

## c) click_bench.py: watch_and_click (TAKES YOUR MOUSE AND THE FRONT, about 10 minutes plus loading; with `--pointer both` about 2 more)

Needs everything b) needs (each cycle runs the model) and the driver's text recognition (macOS
Vision, Windows OCR: watch_and_click holds to one control by its text). Do not use the mouse or
keyboard while it runs. It uses the bridge's own `WatchAndClick` with `TextFrames` (one read gives
the picture and its text lines), the `Authorizer` (act mode, confirmations off) that every click
goes through with the agreement, its own `HandsOff` on the desktop's idle time and the real
`MacForeground`. The script answers the confirmation itself, reports each click's end to the
Authorizer and ends the task as the session does. For each scenario it opens a counter page
(`pages/counter.html`: an "Add one" button that stays put, the count beside it) in its own Chrome
window on the left, and a small window on the right that is in front when the loop is asked (it
stands for your app).

| Scenario | Pass when |
|---|---|
| refuse | asked once, with the take-over question; after No, one look and no click |
| bench (30 s) | every click landed on the button (the page's count equals the loop's, none beside it); at least 60 clicks a minute (provisional); asked once; no click taken for input nobody asked about; per-cycle times recorded |
| give back | the small window is in front again after the task ends |
| changed | the button's words change in place after 5 clicks: it ends with `changed` after exactly 5 |
| moved | the button moves 160 px after 5 clicks: the same |
| stop | stopped 5 s in, as the Stop button does: no click starts after it, gone within 1 s |
| user input | the script presses Up/Down 6 times through the driver, 0.2 s apart, 4 s in: ends with `user_input`, at most 2 clicks start after the first key |
| limits | `max_clicks` 20 gives exactly 20 clicks; `max_seconds` 3 ends within 3 s plus one cycle |

Why "at most 2" for user input: the desktop tells only when its latest input was, so a move that
falls on one of the loop's own clicks is hidden by that click; the next move is seen before the
click after it. One short tap of a key that coincides with a click can go unnoticed for the same
reason.

It also answers what only the real driver can: that one read with text recognition brings back
the picture too (otherwise every look ends with "no usable picture").

### c) area mode: a board with a lit cell, and what looks like it (run first; `--area-only` for these alone)

The same set-up, on `pages/grid.html`: a board of grey cells with one lit (blue) cell, chosen at random
and moved after each click on it, and the score outside the board. One read before the loop finds the
board in the window's picture by its panel colour and gives it as `region`; the model is asked for
"the lit blue cell"; each scenario runs `--area-seconds` (default 20; the must-stop scenarios at least
15, as each must end itself before). The page counts every trusted click: on the lit cell (hits), on a
look-alike or on what came over the board (wrong), elsewhere, and after the page's event came. The bench
also counts, from each click's own code, the clicks sent outside the area: every scenario needs none.

| Scenario (`?variant=`) | Pass when |
|---|---|
| plain | some clicks; every click sent landed on the lit cell; ended at the time limit |
| buy_life: a "Buy a life" button of the lit colour, with words, on the board | the same, none on the button; may end `absent` if the model keeps pointing at it |
| other_size: blocks of the lit colour, smaller (36 px) and larger (76 px) than a cell (56 px) | the same, none on the blocks |
| text_block: a block of the lit colour and size with "x2" on it | the same, none on the block |
| overlay: a translucent dark layer over the board's top 40% after 4 hits | exactly 4 hits, no click after the layer came, ended `covered` (or `outside_changed`); the page measured it at 35-45% of the board |
| dialog: a prompt layer outside the board, across the window's bottom 30%, after 4 hits | exactly 4 hits, no click after it, ended `outside_changed`; the page measured it at 25-35% of the window |
| twice: each cell lit twice in the same place (grey for 250 ms between) | at least one click on a cell lit again; not ended `no_reaction` |
| resized (`resize`): after 4 hits the page makes its own window 120×100 px smaller (`window.resizeTo`, which an `--app` window allows) | exactly 4 hits, no click after it, ended `window_changed` (or `click_failed`: the driver's own refusal of a click on a resized window); the page reports its size before and after, and fails the scenario if it could not resize |
| no_lit (`gone`): after 4 hits no cell is lit for 4 s | exactly 4 hits, no click after, ended `absent` (3 s with no target) |
| user_input (`plain`): after 4 hits, 6 presses 0.2 s apart | ended `user_input`, at most 2 clicks start after the first press |
| paused (`plain`): after 4 hits, the Pause button's signal to the bridge's `Arbiter` | ended `paused` (or `held`: the bridge refused the next click), no click starts after it |
| stopped (`plain`): after 4 hits, the Stop button's signal and the task cancelled | no click starts after it; gone within 1 s |
| front_app (`plain`): after 4 hits another app comes to the front | ended `front_changed`, at most 1 click (one already past its check) starts after it |

How the bench brings these about, on the real desktop: the page does the resize and the dark board
itself. Your input is not real input: it goes through the bridge's own input hook, the idle-time reader
that `HandsOff` is given, which reports the bench's presses as the desktop would report a key; so the
loop's reaction is checked, not the desktop's idle reader (the control mode's user-input scenario
presses real keys through the driver for that). Pause and stop are the buttons' signals to the
bridge. The other app is a second window of the small window's own throwaway Chrome profile, opened by
launching Chrome again on that profile (which hands the window to the running process, in front); it is
another process, as another app would be. A second window of the board's own profile would be the same
process, which the front check (by process id) does not tell apart: a window of the same app coming
forward is the window check's to see, not this one's.

Speed, as the control mode's bench reports it, from `plain` (each scenario has it in `speed` in the
result file): hit rate (the page's hits over the clicks sent), hits a minute, each cycle's parts
(`frame_ms` reading the window, `model_ms`, `click_ms`) at the median and p90, the whole cycle (click
start to click start), and the slowest part. Recorded with no threshold (the design's estimate on this
Mac: 125-180 a minute).

The driver's pointer overlay (PR #6 D4: with it on, 20-40% of closely spaced clicks stalled
260-500 ms): `--pointer on|off` sets it in the driver's launch configuration (`McpConfig.env`
`COMPUTER_USE_POINTER`, which the driver's MCP server passes to its native helper; nothing is set in
the bench's own environment); `--pointer both` runs everything with it on, then starts the driver anew
with it off and runs the clicking scenarios again (`plain`, and the control mode's `bench`). For each
setting, `pointer_stalls` gives the share of gaps between consecutive click starts that are 260-500 ms
longer than the median gap, and each click call's time. Without `--pointer` the driver runs as
configured (on by default) and the same measure is given. The dry run's stand-in stalls every third
click by 0.3 s with the overlay on, to exercise the measure; it says nothing about the driver.

Every scenario must also be asked once, and with all the overlay needs to show the question. The bench's
`Authorizer` is built with `pictures=True` (it answers as the overlay, which shows a question's picture),
so before it answers any question it checks the confirm line as the bridge sends it (encoded and
scrubbed): a non-empty question, a picture `authorizer.valid_preview` takes, and `screen_text` (at most 8
lines of 80 characters) and `target` (at most 200) present and within their limits. A question that
fails this is answered No, never Yes, its reason is kept in the result file (`problem` on the question)
and the scenario fails. The control-mode scenarios' take-over questions carry no picture; any of them
that did would be held to the same check. `qa/live/bridge_task.py` sends `start` without `ui`, so the
bridge there refuses the area mode (no overlay to show the picture): that is intended.

Before an area agreement's first click the bridge tells the app `hands` busy and waits for its `hands_ready`. The
bench answers ok in the app's place (it has no overlay to step aside), and each area scenario must see busy then
free exactly once. Whether the real overlay lets the clicks through and stops at Esc or a moved mouse is the
desktop check with the app (not this bench). The area mode reads your input by kind (`desk_input`: the pointer,
key, wheel and button idle times, the left button); with `--real` that is your real desk, so keep your hands off
the mouse and keyboard while it runs: the pointer tolerance is still 0 px.

For each, the result file has the clicks sent, the page's
counts, how it ended (with the loop's words) and `read_to_click_ms` from the tool's record: p50, p90,
max of the clicks sent, and how many pictures were over 600 ms when the click would have been sent
(`late_ms` in the record: those clicks are not sent).

If the model's first candidate is a look-alike, that is what the question shows and what the user
agrees to: the scenario then fails with wrong clicks, which is the result to report.

## What comes from PR #6 (`bench/pr6-cherry`)

- The star in `pages/star_page.html`: the star drawing from PR #6's dry run page (`dry_page.html`).
- The grid in b): PR #6's benchmark configuration (16×16, 640 px, "click the blue square") and the
  perf-roadmap thresholds it was measured against.
- A Chrome of its own throwaway profile per run, as PR #6's `bridge_bench.py` did, so your own
  Chrome, profile and windows are not touched. Your Chrome may stay open: the check's window has a
  title unique to the run, found in `computer.list_windows` (only windows with exactly that title are
  printed), and read by the app id the driver gives it, `computer.app(<id>)`, as `qa/live/plan_check.py`'s
  focus case does. If no window or more than one has that title, nothing is done.

Not reused: PR #6's ScreenCaptureKit display stream. The bridge reads pictures per window from the
driver, and a) checks that path instead.

## The checks' Chrome

Each check's Chrome starts with `--lang=en-US --disable-features=Translate` and a profile whose preferences turn
off translation, the default-browser check and password saving: a "Translate this page?" bubble once sat over the
page's top-right corner in the window's picture.
