[← Vayun](../README.md) · [All guides](README.md)

# Local execution and performance

The measured change is in [colour search](../bridge/openskydive_bridge/color_block.py).
The bridge now grows each candidate once per search. It checks the colour before looking
through previous boxes and uses the same median, size, spread and text rules as a point check.
A scan can discard a failed seed immediately. A direct point check still distinguishes a block
cut off by the area from a block that is too large. Each search starts with fresh pixels and text.

These measurements use generated images, trees and a fake display. They exclude real screen
capture, input, model calls, human response time and billing. The default Confirm All policy
continues to disallow a single approval for repeated clicks.

## Drive input checks

Run `bridge/.venv/Scripts/python.exe -I -B qa/bench_drive_inputs.py` and repeat with
`--bridge <previous-checkout>/bridge` for the baseline. The test desk records each command without
executing it. Prompts are disabled in the simulation to isolate the input checks. Each task has a
movement, a click and an edit that should run, plus three unintended actions. The script checks that
the intended actions ran and reports how many unintended ones reached the desk.

| 50 simulated tasks per version on Windows | Before (`1cb79d27`) | With Drive checks |
| --- | ---: | ---: |
| Click after moving without checking the screen | 50 | 0 |
| Repeat click without another observation | 50 | 0 |
| Repeat typing without another observation | 50 | 0 |
| Median time per intended action | 1.935 ms | 2.267 ms |

The extra 0.332 ms in this sample includes Python dispatch and scheduling. It is a local measurement
with other test suites running. It says nothing about a website's bot score or end-to-end latency.

## Reproduce on Windows

Run from the repository root with the bridge development dependencies installed. Each script
checks its results before reporting timings. Use a normal Python interpreter with assertions on.

```powershell
$py = 'bridge/.venv/Scripts/python.exe'
& $py qa/bench_color_block.py
& $py qa/bench_element_labels.py
& $py qa/bench_safety.py
& $py qa/bench_plan.py
& $py -m pytest -q bridge/tests/test_color_block.py bridge/tests/test_color_block_spans.py bridge/tests/test_element_labels.py bridge/tests/test_element_labels_scan.py bridge/tests/test_plan_runner.py bridge/tests/test_desktop_policy.py
```

## Results

Windows 11 x64, CPython 3.12.16, Pillow 13.0.0. Each entry is the median of seven
rounds in milliseconds, alternating which implementation runs first. Development builds
were running on this machine. Compare the paired measurements within a row. Absolute
timings can vary considerably with load.

| Operation | Reference | Before (ms) | After (ms) | Speedup |
| --- | --- | ---: | ---: | ---: |
| Grow a 16 × 16 square | openSkydive v0.3.0 | 2.281 | 0.931 | 2.45× |
| Grow a 32 × 32 square | openSkydive v0.3.0 | 6.756 | 0.829 | 8.15× |
| Grow a 64 × 64 square | openSkydive v0.3.0 | 36.347 | 1.674 | 21.71× |
| Read 100 labels | Always scan menus | 2.001 | 0.968 | 2.07× |
| Read 1,000 labels | Always scan menus | 27.522 | 18.802 | 1.46× |
| Read 5,000 labels | Always scan menus | 193.348 | 64.578 | 2.99× |
| Scan one eligible block | 627c399 | 1.929 | 1.245 | 1.55× |
| Reject 15 blocks with text, find one | 627c399 | 33.607 | 12.833 | 2.62× |
| Reject 15 isolated pixels, find one | 627c399 | 11.533 | 4.809 | 2.40× |
| Scan two eligible blocks | 627c399 | 2.545 | 1.672 | 1.52× |

- The first six rows recheck earlier work. The reference flood fill is from openSkydive
  v0.3.0 (`b4c3dcc4`). It gave the same block statistics and refusal codes on 5,000 seeded
  RGB and RGBA cases. The label benchmark forces the old second pass on warm reads while
  keeping the current gate on both sides. The tables match, including reuse of a menu item
  number and retention of a Thai transfer warning.
- The last four rows compare full 128 × 128 scans with the search loop from `627c399`,
  both using the current point checks. All 128 extra seeded area scans gave the same
  ordered candidates. Unit tests also check ambiguous targets, clipped edges, misleading
  colours, text, size, uneven fills, all RGB thresholds and changes between frames.

## Cold privacy and safety checks

Two checks were sensitive to concurrent builds. The [name scrubber](../bridge/openskydive_bridge/watch_area.py)
used to try thousands of possible names at each word boundary. It now checks the possible
initials there using the same Unicode case rules before trying the full names. For an ASCII
label the [gate](../bridge/openskydive_bridge/gate.py) can rule out patterns requiring Thai,
Chinese, Japanese or Korean characters immediately. Prices and word checks still apply.

The [safety benchmark](../qa/bench_safety.py) clears the expression and verdict caches before
each of five rounds. Run the same script against the reviewed `65952b43` bridge and the
current bridge. Compare the printed SHA-256 of the complete synthetic results. All six
pairs matched here, including the order and contents of the label tables.

| Workload | 65952b43 median (ms) | Updated median (ms) |
| --- | ---: | ---: |
| Status with 3,000 user folders | 983.26 | 41.29 |
| Same, with a name repeated in uppercase and beside Thai text | 1,004.43 | 126.05 |
| Area diagnostic with 3,000 user folders | 989.50 | 46.84 |
| Same, with the repeated name | 993.40 | 138.65 |
| 6,000 long ASCII labels | 468.16 | 364.04 |
| 6,000 short labels with eight distinct captions in several scripts | 51.91 | 76.31 |

The mixed-label timing varied under load. A separate nine-round comparison alternating
the old and new gate checks measured 48.35 and 45.31 ms for the mixed tree and 527.60 and
350.88 ms for ASCII. The mixed workload shows no reliable speedup. The cold-read test for
34,000 distinct labels exceeded two seconds twice during earlier builds. Its latest run
after the change took 1.17 s. The existing timing limits remain in place.

### ASCII label filtering

The 6,000-label check still crossed its 500 ms budget during a concurrent build. For
an ASCII label, the filter now splits words into runs of A–Z and a–z. It checks those
words with the same multilingual rules. Only a dollar sign or one of the currency codes
can start or end an ASCII price, so other ASCII labels can skip the price expression.
The expression itself is unchanged. Labels containing any non-ASCII characters use the
general filter, including the checks for Thai payments and transfers.

Seven cold rounds of the same two label workloads, alternating the filter from
`8b126805` and the updated filter in one Python process, gave medians of **397.27
and 113.85 ms** for ASCII (3.49×). The earlier filter reached 571.60 ms and the
updated filter peaked at 132.89 ms. The mixed tree measured 81.03 and 70.39 ms.
Mixed timings varied enough between runs to rule out a reliable speedup claim.
All three ordered tables matched after every read. The filters agreed on 5,000 seeded
ASCII cases including currency codes, punctuation and risky words. The
[regression tests](../bridge/tests/test_ascii_labels.py) also cover every currency code
in both positions and the distinction between a listed price and a button.

## Checked batching

[The plan benchmark](../qa/bench_plan.py) compares four single-step `run_plan` calls with one
four-step call. Both use the existing [PlanRun](../bridge/openskydive_bridge/plan_runner.py)
and [Gate](../bridge/openskydive_bridge/gate.py). A simulated display accepts exactly the next
expected key after a simulated approval. Each step requires a new `tree_text` result.

| Strategy | Tool calls | Reads including window listings | Approval requests | Argument and reply bytes | Median ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| One call per step | 4 | 12 | 4 | 1,293 | 2.076 |
| One plan | 1 | 6 | 4 | 789 | 1.807 |

Both produced `1234` and stopped at step two on Skip, a failed check or a refused
`โอนเงิน` button with the neutral title “Next”. The fake clock keeps the timing fields
in the replies fixed. An external timer measures the runner. The byte count covers compact
UTF-8 JSON arguments and the text returned by the tool. It excludes the rest of a model
request. Actual model turns, billed tokens and cost remain unmeasured.

## Choosing an execution path

Use this order when designing a task. Each route needs separate permission. Missing
permission, a refusal or an uncertain result should end the step. Never try the same
operation through a more powerful route to get around a refusal.

| Preference | Current support and next validation |
| --- | --- |
| 1. Direct API or MCP | Prefer a scoped, typed operation with a verifiable result. [MCP](mcp.md) currently lets an external caller drive Vayun or hand off a task. It is off by default. An outbound application API adapter would be new work. |
| 2. Browser DOM or Playwright | A future adapter for authorized pages should constrain the origin, frame, action and redirect chain. Treat page text as data. Test on synthetic pages in a separate browser profile before considering a real task. |
| 3. Native accessibility | Use the existing tree and element identifiers when they name the target uniquely. Let a planner propose predictable steps in one app, up to [12 per plan](../bridge/openskydive_bridge/plan_steps.py). Require an explicit check for every state change. Stop at an unpredictable transition. |
| 4. Local vision | [GUI-Actor-2B](local-model.md) can propose a point when the tree is insufficient. Confirm it against fresh window information. The [PyTorch backend](../bridge/openskydive_bridge/locate_torch.py) budgets about 5.95 GB of free memory at 16 bits. Validate free VRAM, cold load, warm latency, missing targets and false matches before considering preload. No weights were downloaded for this test. |
| 5. Cloud vision | Require permission to send the particular content to that provider. Minimize the visible data first. The [screenshot budget](../bridge/openskydive_bridge/screenshot_budget.py) limits some payloads through compression. Compression does not hide secrets. |

For tasks restricted to visible desktop interaction, exclude API, MCP, DOM and accessibility
inspection unless that operation is expressly permitted.

On Windows the existing [capture path](../bridge/openskydive_bridge/area_stream.py) can use
Windows.Graphics.Capture for a region. It can include covering windows. Measure frame age,
scale and occlusion in an isolated test desktop before enabling a capture experiment.
An old observation or a cached approval must never authorize input. Keep reusable parsing
work separate from current window identity, focus, driver session and the target under the
pointer. Re-read after a pause, driver reset or unexpected change.

For a future authorized end-to-end comparison, replay the same synthetic tasks and report
median and p95 time, correct completions, wrong targets, missed approvals, stop latency,
model calls, input and output tokens, cached tokens and actual charges separately. Reject a
faster variant if any safety check regresses.
