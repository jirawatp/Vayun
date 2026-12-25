"""Offline hints from new accessibility status labels during an MCP plan.

The classifier is a nearest-neighbour model over character trigrams. It understands a
small vocabulary of English and Thai UI messages. Its output is never proof of a step
or a substitute for checking a target. Only synthetic examples are cached.
"""

import re
from functools import cache


# Negative examples help separate status messages from similarly worded labels.
_EXAMPLES = {
    "loading": (
        "loading", "loading data", "loading results", "loading page", "loading content",
        "please wait", "please wait a moment", "working", "processing", "processing request",
        "saving", "saving changes", "submitting", "uploading", "downloading", "updating",
        "syncing", "connecting", "in progress", "loading please wait",
        "กำลังโหลด", "กำลังโหลดข้อมูล", "กำลังดำเนินการ", "กำลังประมวลผล", "กำลังบันทึก",
        "กำลังบันทึกข้อมูล", "กำลังอัปโหลด", "กำลังดาวน์โหลด", "กำลังเชื่อมต่อ", "กำลังส่ง",
        "โปรดรอสักครู่", "กรุณารอสักครู่", "กำลังอัปเดต", "กำลังอัปเดตข้อมูล", "กำลังโหลดเอกสาร",
    ),
    "blocked": (
        "error", "failed", "access denied", "permission denied", "access blocked", "request failed",
        "failed to load", "unable to load", "loading failed", "failed to save", "save failed",
        "unable to save", "changes could not be saved", "not saved", "not ready", "invalid input",
        "something went wrong", "connection lost", "network error", "session expired", "timed out",
        "error saving changes", "failed to save changes", "an error occurred", "could not save",
        "ข้อผิดพลาด", "เกิดข้อผิดพลาด", "ไม่มีสิทธิ์เข้าถึง", "การเข้าถึงถูกปฏิเสธ", "โหลดไม่สำเร็จ",
        "ไม่สามารถโหลดข้อมูลได้", "บันทึกไม่สำเร็จ", "ไม่สามารถบันทึกได้", "ยังไม่พร้อม", "ไม่พร้อม",
        "ดำเนินการไม่สำเร็จ", "การเชื่อมต่อล้มเหลว", "หมดเวลาการเชื่อมต่อ", "บันทึกข้อมูลไม่สำเร็จ",
        "โหลดข้อมูลไม่สำเร็จ", "ข้อมูลไม่ถูกต้อง",
    ),
    "ready": (
        "ready", "saved", "changes saved", "all changes saved", "saved successfully", "complete",
        "completed", "upload complete", "download complete", "loading complete", "done", "success",
        "พร้อม", "พร้อมใช้งาน", "สำเร็จ", "บันทึกสำเร็จ", "บันทึกข้อมูลสำเร็จ", "บันทึกเรียบร้อยแล้ว",
        "ดำเนินการสำเร็จ", "เสร็จสิ้น", "โหลดเสร็จแล้ว", "ประมวลผลเสร็จสิ้น", "บันทึกสำเร็จแล้ว",
    ),
    "unknown": (
        "saved items", "saved files", "save changes", "save", "loading tips", "loading settings",
        "error report", "error message", "last saved", "ready to save", "unsaved changes",
        "วิธีบันทึกข้อมูล", "กำลังโหลดข้อมูลคืออะไร", "ประวัติการบันทึก",
    ),
}

_MAX_TREE = 131_072
_ROLE = re.compile(r"(?:\d+|\[\d+\])\s+(.+)")
_STATUS = re.compile(r"(?:status(?: ?bar)?|progress ?(?:bar|indicator)|alert|static ?text|text|label|notification)\s+(.+)")
_IGNORE = re.compile(
    r"(?:text ?(?:field|box|area)|edit(?:able)?|password|input|combobox|search ?box|log)\b"
    r"|(?:document|list|group|region|pane) (?:history|log|ประวัติ)"
)
_PERCENT = re.compile(r"\s*\d{1,3}\s*%$")
_PARTIAL = re.compile(r"^[ \t]*Tree: *(?:diff|unchanged|unavailable)\b", re.I | re.M)
_NEGATIVE = re.compile(r"\b(?:not|no|never|cannot|error|failed|unable)\b|ไม่|ผิดพลาด|ล้มเหลว")


def _labels(tree: str) -> set[str] | None:
    # Avoid comparing a visible label with a truncated or partial baseline.
    if tree.count("\n") > 1_024 or _PARTIAL.search(tree):
        return None
    labels = set()
    excluded = None
    for row in tree.split("\n"):
        row = row.lstrip("+~")
        stripped = row.lstrip()
        depth = len(row) - len(stripped)
        if excluded is not None and depth > excluded:
            continue
        if not stripped:
            continue
        excluded = None
        match = _ROLE.fullmatch(stripped[:160].lower())
        if not match:
            continue
        field = match[1]
        if _IGNORE.match(field):
            excluded = depth
            continue
        status = _STATUS.fullmatch(field)
        if not status or len(stripped) > 160 or "|" in field:
            continue
        label = " ".join(status[1].split()).rstrip(" .…!")
        if 2 <= len(label) <= 80 and all(c.isalnum() or c in " ,%" or "\u0e00" <= c <= "\u0e7f" for c in label):
            labels.add(label)
    return labels


def _trigrams(label: str) -> set[str]:
    padded = "^" + label + "$"
    return {padded[i:i + 3] for i in range(len(label))}


@cache
def _model():
    return {state: [_trigrams(example) for example in examples] for state, examples in _EXAMPLES.items()}


def _predict(label: str) -> str:
    # Sørensen–Dice similarity to the nearest example per class. The score is
    # a similarity, not a probability. Abstain on distant neighbours or ties.
    features = _trigrams(_PERCENT.sub("", label))
    scores = []
    for state, examples in _model().items():
        score = max(2 * len(features & example) / (len(features) + len(example)) for example in examples)
        scores.append((score, state))
    scores.sort(reverse=True)
    score, state = scores[0]
    if state in ("ready", "loading") and _NEGATIVE.search(label):
        return "unknown"
    threshold = 0.86 if state == "ready" else 0.74
    return state if score >= threshold and score - scores[1][0] >= 0.12 else "unknown"


def classify(before: str, after: str) -> str:
    """A new failure takes precedence over a spinner, and a spinner over a success label."""
    if not isinstance(before, str) or not isinstance(after, str):
        return "unknown"
    if max(len(before), len(after)) > _MAX_TREE or before == after:
        return "unknown"
    previous, current = _labels(before), _labels(after)
    if previous is None or current is None:
        return "unknown"
    new = current - previous
    if len(new) > 24:  # a different screen, not a small status update
        return "unknown"
    hints = {_predict(label) for label in new}
    return next((hint for hint in ("blocked", "loading", "ready") if hint in hints), "unknown")
