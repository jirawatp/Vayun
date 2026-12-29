"""One Windows Background Drive worker. Time only the global click refusal path.

A library test with the native engine receives one cold and 30 warm global
clicks. No approval, desktop, model or MCP client. Timings include the host's
pipe handling.
"""

from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from qa.bench_private_drive import Scenario, run

BACKGROUND = Scenario(
    trace="background_drive_global_click",
    test="native_agent::background_bench::background_drive_benchmark",
    marker="VAYUN_BENCH_BACKGROUND_DRIVE",
    ready=b"VAYUN_BACKGROUND_READY",
    event=b"VAYUN_BACKGROUND_EVENT ",
    closed=b"VAYUN_BACKGROUND_CLOSED",
    note="Windows background reads require one named app. This route cannot send input.",
    title="Click",
    code="computer.click(at=(10,20))",
    name="Background",
)


if __name__ == "__main__":
    run(BACKGROUND, __doc__)
