# Windows status check and Handoff benchmarks

## OpenAI Decisions

Both runs used an isolated desktop and one native MCP client with the same
OpenAI Decisions provider, saved decision credential and `gpt-6-luna`.
The [fixed test window](../decision-target/main.rs) changed from Ready to
Saved on a timer. The only plan step was `wait`. The MCP client checked
foreground ownership, private prompts, the OCR labels and a visual marker.
Only the new short status label was eligible for the model. The PNG stayed
local. The two launches were over nine minutes apart. Each client started
at least 31 seconds after its GUI launch. No test generated a click or key.

| Measurement | [Before](status-before.json) | [After](status-after.json) |
| --- | ---: | ---: |
| Status request limit | 1.5 s | 5 s |
| Result | decision_unavailable | ready |
| Verified steps | 0 | 1 |
| Clicks or focus losses | 0 | 0 |
| Desktop ready | 2,888.801 ms | 29,507.713 ms |
| MCP startup to idle check | 712.627 ms | 1,617.472 ms |
| Complete plan | did not complete | 4,864.433 ms |

The new release's first desktop start was much slower in this sample.
The measurements include Windows startup and the isolated WebView profile.
They are not pure API times. The post-change plan includes an intentional
2.6-second wait, permission checks, OCR, the HTTPS request and a fresh
verification read. Do not infer the cause of the earlier generic error
from one pair. There was no automatic retry. The previous clickable test
also had an inconclusive hint. These runs changed both the classification
instructions and the cold-request budget, not the postcondition.
Only Decisions receives the longer timeout. Other status providers retain
the 1.5-second cap. The overall plan deadline and requirement to observe
the fresh result are unchanged.

Two regression tests for the request and MCP budgets failed before and
passed after the change. Run `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib decisions_status_budget -- --test-threads=1` for those checks.
