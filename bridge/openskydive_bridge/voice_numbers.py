"""Cross-check numbers before a spoken request or change reaches the desktop agent."""

import re
import unicodedata

_FIELD = re.compile(r"(?P<account>账号|帐号|账户|帐户|卡号|account|card)|"
                    r"(?P<amount>金额|转账|付款|支付|amount|transfer|pay|[$¥€£])")
_NUMBER = re.compile(r"[负-]?(?:[0-9]{1,3}(?:,[0-9]{3})+|[0-9零〇一幺二两三四五六七八九十百千万]+)"
                     r"(?:[.点][0-9零〇一幺二两三四五六七八九]+)?")
_LARGE_EN = re.compile(r"\b(?:hundred|thousand|million|billion)\b")  # a recognizer may write a number out
_DIGITS = str.maketrans("零〇一幺二两三四五六七八九点负", "0011223456789.-")


def _whole(text: str) -> int:
    for unit, scale in (("万", 10000), ("千", 1000), ("百", 100), ("十", 10)):
        if unit in text:
            left, right = text.split(unit, 1)
            return _whole(left or "1") * scale + _whole(right)
    return int(text or "0")


def _numbers(text: str) -> list[re.Match[str]]:
    return [match for match in _NUMBER.finditer(text)
            if not (match[0] == "一" and text.startswith(("下", "个", "笔", "次"), match.end()))]


def _plain(text: str) -> str:
    return unicodedata.normalize("NFKC", text).casefold()


def _values(text: str) -> list[tuple[str, str]]:
    values = []
    start = 0
    for match in _numbers(text):
        labels = list(_FIELD.finditer(text, start, match.start()))
        kind = labels[-1].lastgroup if labels else ""
        start = match.end()
        if text.startswith(("元", "块", "美元", "欧元", "人民币"), start):
            kind = "amount"
        raw = match[0].translate(_DIGITS).replace(",", "")
        # Digit strings keep all leading zeros. Only unit words need arithmetic.
        if kind != "account":
            if "." in raw:
                raw = raw.rstrip("0").rstrip(".")
            whole = raw.lstrip("-").partition(".")[0]
            if len(whole) <= 16 and not whole.isdigit():  # keep unit parsing bounded
                raw = raw.replace(whole, str(_whole(whole)), 1)
        values.append((kind, raw))
    return values


def _matters(values: list[tuple[str, str]]) -> bool:
    return any(kind or len(value) >= 3 for kind, value in values)


def needs_checking(text: str) -> bool:
    """Whether it has an amount, an account or a long number, which one hearing alone may get wrong."""
    text = _plain(text)
    return _matters(_values(text)) or _LARGE_EN.search(text) is not None


def read_back(text: str) -> str:
    """The question that says the numbers heard in ``text``, in its language; the whole text when none is in figures."""
    numbers = [match[0] for match in _numbers(_plain(text))]
    if re.search(r"[\u3400-\u9fff]", text):
        return f"我听到的是{'、'.join(numbers)}，对吗？"
    return f"I heard {', '.join(numbers) or f'“{text.strip()}”'}. Is that right?"


def heard_once(text: str) -> str:
    """The numbers heard in ``text``, to show; the whole text when none is in figures."""
    numbers = [match[0] for match in _numbers(_plain(text))]
    if re.search(r"[\u3400-\u9fff]", text):
        return f"听到的是{'、'.join(numbers) or text.strip()}"
    return f"Heard: {', '.join(numbers) or text.strip()}"


def numbers_conflict(*texts: str) -> bool:
    """Compare corresponding values in order. Skip missing sources and generic summaries."""
    readings = []
    for text in texts:
        text = _plain(text)
        values = _values(text)
        if values or _FIELD.search(text):
            readings.append(values)
    # Also catch an unlabelled correction like "改成2000". Leave short ordinary counts alone.
    if not any(_matters(values) for values in readings):
        return False
    if len({tuple(value for _, value in values) for values in readings}) > 1:
        return True
    return any(len({kind for kind, _ in column if kind}) > 1 for column in zip(*readings))


_SMALL = {word: n for n, word in enumerate(
    "ONE TWO THREE FOUR FIVE SIX SEVEN EIGHT NINE TEN ELEVEN TWELVE THIRTEEN FOURTEEN FIFTEEN SIXTEEN SEVENTEEN EIGHTEEN "
    "NINETEEN".split(), 1)}
_TENS = {word: n * 10 for n, word in enumerate("TWENTY THIRTY FORTY FIFTY SIXTY SEVENTY EIGHTY NINETY".split(), 2)}
_SCALES = ("HUNDRED", "THOUSAND", "MILLION")
_ANY = "|".join((*_SMALL, *_TENS, *_SCALES, "BILLION", "ZERO", "OH", "POINT"))
_ORDINAL = r"FIRST|SECOND|THIRD|FIFTH|EIGHTH|NINTH|TWELFTH|[A-Z]+TIETH|(?:FOUR|SIX|SEVEN|TEN|ELEVEN|[A-Z]+TEEN|HUNDRED)TH"
_RUN = re.compile(rf"\b(?:{_ANY})(?: (?:{_ANY}))*\b")
_ENDS_OPEN = re.compile(rf" (?:{_ORDINAL})\b")
_AND_MORE = re.compile(rf" AND (?:{_ANY})\b")
_BELOW_100 = rf"(?:(?:{'|'.join(_TENS)})(?: (?:{'|'.join(list(_SMALL)[:9])}))?|{'|'.join(_SMALL)})"
_BELOW_1000 = rf"(?:(?:{'|'.join(_SMALL)}) HUNDRED(?: {_BELOW_100})?|{_BELOW_100})"
_SPOKEN = re.compile(rf"(?:(?P<millions>{_BELOW_1000}) MILLION\b ?)?(?:(?P<thousands>{_BELOW_1000}) THOUSAND\b ?)?"
                     rf"(?P<rest>{_BELOW_1000})?")


def _below_1000(words: str | None) -> int:
    total = 0
    for word in (words or "").split():
        total = total * 100 if word == "HUNDRED" else total + _SMALL.get(word, 0) + _TENS.get(word, 0)
    return total


_NUMBER_LAST = re.compile(rf"\b(?:{_ANY})(?: AND)?(?=$|\")")


def ends_on_a_number(text: str) -> bool:
    """Whether the recognizer's words, here or inside quotes, stop at a number that may still go on."""
    return _NUMBER_LAST.search(text) is not None


def in_digits(text: str, more_to_come: bool = False) -> str:
    """The recognizer's numbers (all capitals) of a hundred or more in digits. What may be no number, or two, stays in
    words, and so does the last one while ``more_to_come``."""
    def digits(run: re.Match) -> str:
        after = text[run.end():]
        number = _SPOKEN.fullmatch(run[0])
        open_end = run[0].endswith(_SCALES) and _AND_MORE.match(after)
        coming = more_to_come and not after.startswith(" ")
        if number is None or not any(w in run[0] for w in _SCALES) or open_end or coming \
                or _ENDS_OPEN.match(after) or text[:run.start()].endswith(tuple(f"{w} AND " for w in _SCALES)):
            return run[0]
        return str(_below_1000(number["millions"]) * 1_000_000 + _below_1000(number["thousands"]) * 1000
                   + _below_1000(number["rest"]))
    return _RUN.sub(digits, text)


# ---- comparing what two recognizers wrote ----
_UNITS = {word: n for n, word in enumerate(
    "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen "
    "eighteen nineteen".split())} | {word: n * 10 for n, word in enumerate(
        "twenty thirty forty fifty sixty seventy eighty ninety".split(), 2)}
_SCALE_OF = {"hundred": 100, "thousand": 1000, "million": 1_000_000}
_NAME = "|".join([*_UNITS, *_SCALE_OF])
_SPELLED = re.compile(rf"\b(?:a (?=hundred|thousand|million))?(?:{_NAME})(?:(?:[\s-]+|\s+and\s+)(?:{_NAME}))*\b")
_HAN_NUMBER = re.compile(r"[零〇一幺二两三四五六七八九十百千万]{1,16}")
_SIGNS = {"+": " plus ", "=": " equals ", "×": " times ", "÷": " divided by ", "%": " percent ", "&": " and "}


def _spelled(match: re.Match) -> str:
    """An English number in digits; words that make no one number ("five five", "one two") stay apart, in order."""
    said, total, group, last = [], 0, 0, 0
    begun = False
    for word in re.findall(r"[a-z]+", match[0]):
        if word in _SCALE_OF:
            scale = _SCALE_OF[word]
            if scale == 100:
                group = (group or 1) * 100
            else:
                total, group = total + (group or 1) * scale, 0
            last, begun = scale, True
        elif word in _UNITS:
            value = _UNITS[word]
            fits = not begun or last >= 100 or (20 <= last < 100 and 0 < value < 10)
            if not fits:
                said.append(total + group)
                total = group = 0
            group, last, begun = group + value, value or 1, True
    return " ".join(str(n) for n in [*said, total + group])


def to_compare(text: str) -> str:
    """``text`` with its numbers in digits and its signs in words, for comparing only: one transcriber writes "1 to 30"
    or "5 + 3" where the voice model quotes "one to thirty" or "five plus three" (Windows test, 2026-12-22)."""
    text = unicodedata.normalize("NFKC", text).casefold()
    for sign, word in _SIGNS.items():
        text = text.replace(sign, word)
    text = _HAN_NUMBER.sub(lambda m: str(_whole(m[0].translate(_DIGITS))) if re.search("[十百千万]", m[0])
                           else m[0].translate(_DIGITS), text)
    return _SPELLED.sub(_spelled, text)


def quote_differs(quote: str, transcript: str) -> bool:
    """Whether a quote has a number that the transcript does not have there: "12.50" quoted from "1250"."""
    said, whole = ([value for _, value in _values(_plain(to_compare(text)))] for text in (quote, transcript))
    return not any(whole[i:i + len(said)] == said for i in range(len(whole) + 1))


# ---- the yes to a number read back ----
_YES = ("go ahead", "do it", "yes", "allow", "allow it", "approve", "confirm")
_YES_TOO = ("yeah", "yep", "ok", "okay", "sure", "fine", "alright", "all right")  # beside a yes, never alone
_YES_ZH = ("没问题", "可以", "确定", "允许", "同意", "确认", "批准", "確認", "確定", "允許")
_YES_TOO_ZH = ("好", "行", "是", "对", "對")
_BESIDE = {"please", "it", "that", "just", "then"}
_HAN = re.compile(r"[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]")


def is_yes(words: str) -> bool:
    """Whether the whole sentence is a clear yes to a number that was read back. Read here from the user's words and not
    left to the voice model, which does not know that a number is being asked about: a question, a digit, a no or any
    other word makes it no yes."""
    text = _plain(words).replace("\u2019", "'").strip()
    if any(q in text for q in "?¿؟") or re.search(r"[吗呢么嘛][\W_]*$", text) or any(ch.isdigit() for ch in text):
        return False
    han = "".join(_HAN.findall(text))
    if han:
        if re.search(r"[^\W\d_]", _HAN.sub(" ", text)):
            return False  # mixed languages
        return _only(re.sub("[啊呀的哦噢]", "", han), _YES_ZH, _YES_TOO_ZH, "")
    # Never drop an unrecognized denial when extracting the English words.
    if any(not ch.isascii() and ch.isalnum() for ch in text):
        return False
    return _only(" ".join(w for w in re.findall(r"[a-z']+", text) if w not in _BESIDE), _YES, _YES_TOO, " ")


def _only(text: str, yes: tuple[str, ...], beside: tuple[str, ...], sep: str) -> bool:
    def left(of: tuple[str, ...]) -> str:
        rest = sep + text + sep
        for word in sorted(of, key=len, reverse=True):
            rest = rest.replace(sep + word + sep, sep)
        return rest.strip()
    return bool(text) and not left(yes + beside) and bool(left(beside))
