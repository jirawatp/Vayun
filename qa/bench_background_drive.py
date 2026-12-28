"""One Windows Background Drive worker. Compare only the global click refusal path.

The reference uses the checkout's Python command parser, Session, Driver, gate
and Windows stdin polling. Rust uses a library test with the native engine.
Both receive one cold and 30 warm rejections of a global click. No approval,
desktop, model or MCP client. Timings include each host's pipe handling.
"""

from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from qa.bench_private_drive import Scenario, run

BACKGROUND = Scenario(
    script=__file__,
    trace="background_drive_global_click",
    test="native_agent::background_bench::background_drive_benchmark",
    marker="VAYUN_BENCH_BACKGROUND_DRIVE",
    ready=b"VAYUN_BACKGROUND_READY",
    event=b"VAYUN_BACKGROUND_EVENT ",
    closed=b"VAYUN_BACKGROUND_CLOSED",
    args=("--confirm-all",),
    reference_note=("Windows background input is on. Use App or Element only. "
                    "If the control cannot accept directed input, stop and tell the user."),
    rust_note="Windows background reads require one named app. This route cannot send input.",
    title="Click",
    code="computer.click(at=(10,20))",
    background=True,
)


if __name__ == "__main__":
    run(BACKGROUND, __doc__)
