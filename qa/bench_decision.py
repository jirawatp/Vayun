"""Measure the offline Python reference classifier, never a model service or the real desktop.

Small labelled examples below differ from training phrases. The counts describe
this synthetic set alone. Timings include filtering both accessibility trees.
"""

from pathlib import Path
from statistics import median
import sys
from time import perf_counter
import tracemalloc

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
from tests.mcp_reference import decision_model


CASES = {
    "loading": (
        "Loading new results", "Processing your request", "Please wait a while",
        "กำลังบันทึกข้อมูลของคุณ", "โปรดรอซักครู่", "กำลังโหลดผลลัพธ์",
    ),
    "blocked": (
        "Access is denied", "Failed to load data", "Unexpected error occurred",
        "คุณไม่มีสิทธิ์เข้าถึง", "ไม่สามารถบันทึกข้อมูลได้", "การดาวน์โหลดล้มเหลว",
    ),
    "ready": (
        "Upload completed", "Download completed", "Changes saved successfully",
        "บันทึกข้อมูลเรียบร้อยแล้ว", "โหลดเสร็จสิ้น", "ดำเนินการสำเร็จแล้ว",
    ),
    "unknown": (
        "Saved yesterday", "Guide to loading data", "Access denied troubleshooting",
        "วิธีแก้ปัญหาเมื่อบันทึกไม่สำเร็จ", "เรียกดูข้อมูล", "ประวัติการโหลด",
    ),
}


def main():
    before = "Tree: full\n" + "".join(f"{n} button Item {n}\n" for n in range(100))
    after = before + "101 status Processing your request…"
    tracemalloc.start()
    assert decision_model.classify(before, after) == "loading"
    retained, peak = tracemalloc.get_traced_memory()
    tracemalloc.stop()
    print(f"Classifier preparation and first check: {retained / 1024:.1f} KiB retained, {peak / 1024:.1f} KiB peak")
    training = {example for group in decision_model._EXAMPLES.values() for example in group}
    for goal, labels in CASES.items():
        assert all(label.lower() not in training for label in labels)
        guesses = [decision_model.classify(before, before + "101 status " + label) for label in labels]
        hits = guesses.count(goal)
        undecided = guesses.count("unknown") if goal != "unknown" else 0
        print(f"{goal}: {hits} matched, {undecided} abstained, {len(labels) - hits - undecided} mismatched")
    for name, current in (("unchanged", before), ("one status", after),
                          ("24 changes", before + "".join(f"{i+100} text Changed {i}\n" for i in range(24)))):
        samples = []
        for _ in range(7):
            start = perf_counter()
            for _ in range(50):
                decision_model.classify(before, current)
            samples.append((perf_counter() - start) * 1000 / 50)
        print(f"{name}: median {median(samples):.4f} ms per check")


if __name__ == "__main__":
    main()
