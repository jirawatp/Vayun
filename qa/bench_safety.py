"""Time cold privacy and safety checks on generated data. Run on both revisions and compare signatures."""

import hashlib
import json
import re
import sys
from pathlib import Path
from statistics import median
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
from openskydive_bridge import element_labels, gate
from openskydive_bridge.local_status import without_paths
from openskydive_bridge.watch_area import _no_paths


def measure(name, run):
    samples = []
    signatures = set()
    for _ in range(5):
        re.purge()
        element_labels._verdicts.clear()
        gate._risky_label_word.cache_clear()
        start = perf_counter()
        output = run()
        samples.append(1000 * (perf_counter() - start))
        raw = json.dumps(output, ensure_ascii=False, sort_keys=True).encode()
        signatures.add(hashlib.sha256(raw).hexdigest())
    assert len(signatures) == 1
    print(f"{name:25} {median(samples):8.2f} ms  {signatures.pop()}")
    return output


def labels(tree):
    table = element_labels.ElementLabels()
    table.saw(tree)
    return [list(entries.items()) for entries in (table._words, table._risky, table._menu)]


def main():
    print("Median of five cold runs, SHA-256 of the complete synthetic output")
    names = " ".join(f"/home/u{n:04d}x{chr(97 + n % 26)}/f 张{n % 50}三" for n in range(3000))
    repeated = names + " U0042XQ อีกครั้งu0042xqครับ"
    for scrub in (without_paths, _no_paths):
        for title, text in (("paths", names), ("reappearing", repeated)):
            output = measure(f"{scrub.__name__} {title}", lambda: scrub(text, "/nobody"))
            assert "u0042x" not in output.lower()
    tree = "Tree: full\n" + "".join(f"\t{n} button Key {n} " + "x" * 300 + "\n" for n in range(6000))
    ordinary, risky, menu = measure("6,000 ASCII labels", lambda: labels(tree))
    assert len(ordinary) == element_labels.MAX_ELEMENTS and not risky and not menu
    actions = ("View", "Send", "ยืนยัน", "โอนเงิน", "支付", "削除", "THB 40", "Details")
    mixed = "Tree: full\n" + "".join(f"{n} button {actions[n % len(actions)]}\n" for n in range(6000))
    _, risky, _ = measure("6,000 mixed labels", lambda: labels(mixed))
    assert len(risky) == 4500


if __name__ == "__main__":
    main()
