"""Recognise explicit notices in the text a Drive step already returned.

Screen text is untrusted. Match a whole prompt or accessibility label, never take
instructions from it and never copy it into the pause reason. Pictures stay opaque.
"""

import re
from collections.abc import Iterator, Mapping
from dataclasses import dataclass
from typing import Literal


@dataclass(frozen=True)
class Notice:
    kind: Literal["verification", "rate_limit"]
    retry_after: int | None = None


_VERIFY = re.compile(
    r"(?:please )?(?:verify|confirm) (?:that )?you(?: are|'re) (?:a human|human|not a robot)"
    r"(?: to continue| by completing the action below|\. captcha)?"
    r"|are you (?:a )?human\?"
    r"|(?:please )?(?:complete|solve) (?:the |a )?(?:captcha|security check)(?: to continue)?"
    r"|(?:captcha(?: verification)?|human verification) required|robot check|i(?: am|'m) not a robot"
    r"|(?:กรุณา|โปรด)?(?:ยืนยัน|ตรวจสอบ)ว่าคุณ(?:เป็นมนุษย์|ไม่ใช่(?:หุ่นยนต์|บอท|บอต|โปรแกรมอัตโนมัติ))"
    r"(?: *เพื่อดำเนินการต่อ)?"
    r"|ฉันไม่ใช่(?:หุ่นยนต์|โปรแกรมอัตโนมัติ)|(?:กรุณา|โปรด)ทำ captcha(?: ให้เสร็จสมบูรณ์)?"
)
_LIMIT = re.compile(
    r"(?:(?:http(?:/[0-9.]+)?|error) 429(?::? too many requests)?|(?:429:? )?too many requests|rate limit exceeded)"
    r"(?:[. ]+(?:please )?(?:try again|retry) later)?"
    r"|(?:(?:มี|(?:คุณ(?:ได้)?)?ส่ง)?คำขอมากเกินไป|เกินขีดจำกัดอัตราคำขอ)"
    r"(?: *(?:กรุณา|โปรด)?ลอง(?:ใหม่(?:อีกครั้ง)?|อีกครั้ง)(?:ในภายหลัง|ภายหลัง)?)?"
)
_SECONDS = re.compile(r"retry-after: *([0-9]{1,8})")
# Every supported notice contains at least one hint. A bare 429 is also an ordinary element number.
_HINTS = ("human", "robot", "captcha", "security", "http ", "http/", "error ", "requests",
          "rate limit", "คุณ", "ฉัน", "คำขอ")

# Driver labels may be numbered, changed (+/~), or grouped on one line with " | ".
# Restrict roles so a link to an article or the contents of an edit box do not match.
_ROW = re.compile(
    r"^(?:\[[0-9]+\]|[0-9]+) (?:\[ \] )?"
    r"(?:check ?box|button|heading|static ?text|text|alert|dialog|label)(?: \[ \])? "
)
_GROUP = re.compile(r"^elements \[(?:check ?box|heading|text|button)\]: ")


def _labels(text: str) -> Iterator[str]:
    for line in text.splitlines():
        line = line.lstrip().removeprefix("+").removeprefix("~").lstrip()
        if not line or line.startswith("-"):
            continue
        group = _GROUP.match(line)
        if group:
            line = line[group.end():]
        for part in line.split(" | "):
            if len(part) > 384:
                yield ""  # also separates a preceding notice from unrelated Retry-After text
                continue
            part = " ".join(part.split()).replace("’", "'").replace("\u200b", "")
            if group:
                part = re.sub(r"^[0-9]+ ", "", part)
            yield _ROW.sub("", part)


def inspect_notice(content: object) -> Notice | None:
    """Return the first notice. Trust no delay except explicit delta seconds alongside a rate limit."""
    if not isinstance(content, (tuple, list)):
        return None
    for block in content:
        if not isinstance(block, Mapping) or block.get("type") != "text":
            continue
        text = block.get("text")
        if not isinstance(text, str):
            continue
        text = text.lower()
        first = min((at for word in _HINTS if (at := text.find(word)) >= 0), default=-1)
        if first == -1:
            continue
        # Skip the ordinary rows before the first candidate, keeping the entire matching row.
        labels = _labels(text[text.rfind("\n", 0, first) + 1:])
        for label in labels:
            if _VERIFY.fullmatch(label.rstrip(".!")):
                return Notice("verification")
            message, marker, value = label.partition("retry-after:")
            if _LIMIT.fullmatch(message.rstrip(" .!")):
                # Look no further than the next label of this same result block.
                delay = _SECONDS.fullmatch(marker + value if marker else next(labels, ""))
                return Notice("rate_limit", int(delay[1]) if delay else None)
    return None
