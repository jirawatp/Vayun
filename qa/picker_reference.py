"""Checkout Python name filter for the synthetic Private picker benchmark only."""
import json, sys
from time import perf_counter_ns
sys.path.insert(0, sys.argv[1])
from openskydive_bridge.running_apps import running_names

data = sys.stdin.buffer.readline()
for count in (1, 31):
    times = []
    for _ in range(count):
        start = perf_counter_ns()
        apps = json.loads(data)["applications"]
        answer = running_names({"display_name": a["displayName"], "is_running": a["isRunning"]} for a in apps)
        times.append(perf_counter_ns() - start)
    print("PICKER_RESULT " + json.dumps(dict(times=times, names=answer)), flush=True)
    assert input().strip() == "next"
