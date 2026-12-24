"""The script a request is written in, read from its text alone, so the preamble can say what it knows of the language.

A model told only to answer "in the same language as the request below" answered English requests in Chinese
(Windows report 12-22, finding 3: qwen4-35b-a3b in both Act and Background). Use the script where it is clear.

- Thai for a Thai-led request with enough letters, allowing one short app name after a Thai app cue.
  Short replies, paths and mixed instructions keep the generic language rule.

- Chinese, Japanese or Korean when those characters make most of the request: at least three for every two words in
  the Latin alphabet, and fewer than three such words ("打开 Chrome" is Chinese). An English request with something
  to type or a name in another script ("Type 明天下午三点开会 into Notepad") says nothing: text alone cannot tell
  which language the person wants, and naming the wrong one is worse than naming none. Japanese when kana outnumber
  Han characters, Chinese when there is no kana, Korean when there is Hangul and nothing else of the three; any other
  mix ("把「こんにちは」翻译成中文") says nothing.
- LATIN when every letter is in the Latin alphabet (English, and Spanish or French with or without accents alike), the
  request has at least three words, and not every word starts with a capital: a reply such as "OK", a name such as
  "Visual Studio Code", a file name or an address says nothing, so a short follow-up does not turn a Chinese task
  to another language.
- Anything else (Cyrillic, Arabic, half-width katakana, no letters at all) returns None, and the preamble keeps its
  rule as it was. Japanese with no kana at all reads as Chinese.
"""

import re
import unicodedata

LATIN = "Latin"  # not a language: the request's letters are all in the Latin alphabet
LANGUAGES = ("Chinese", "Japanese", "Korean", "Thai", LATIN)  # every answer language_of gives
_THAI = re.compile(r"[ก-ฮะาำเ-ไ]")  # base letters only, excluding digits, tone marks and repetition signs
_APP = re.compile(r"(?<!\S)[A-Z][A-Za-z]{1,22}(?:[ \t]+[A-Z][A-Za-z]{1,22})?(?!\w)")
_KANA = re.compile(r"[\u3041-\u3096\u30a1-\u30fa]")  # kana letters: not ・ (U+30FB) or ー (U+30FC), used in Chinese
_HANGUL = re.compile(r"[\uac00-\ud7a3\u1100-\u11ff\u3131-\u318e]")
_HAN = re.compile(r"[\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff]")
_LETTER = re.compile(r"[^\W\d_]", re.UNICODE)
_MARKS = {"\u30fc", "\uff70", "\u3005"}  # the long-vowel marks and 々: letters to Unicode, of no script of their own
_LATIN_WORD = re.compile(r"(?:(?![\d_])[\w'’-])+", re.UNICODE)
MIN_LATIN_WORDS = 3  # fewer, and a Latin request may be a name, a file, an address or a reply such as "OK"


def _latin(letter: str) -> bool:
    return unicodedata.name(letter, "").startswith(("LATIN ", "FULLWIDTH LATIN "))


def _capitalised(token: str) -> bool:
    """Whether a word starts with a capital, as every word of a name such as "Visual Studio Code" does."""
    first = next((c for c in token if _latin(c)), "")
    return first.isupper()


def _thai_request(text: str) -> bool:
    """An app name can follow a Thai instruction such as เปิด. An English prefix or a path is ambiguous."""
    text = text.strip()
    if not _THAI.match(text) or re.search(r"[\\/@_]|\.\w", text):
        return False
    app = _APP.search(text)
    if app:
        before = text[:app.start()].rstrip()
        if not before.endswith(("เปิด", "ปิด", "ใน", "บน", "จาก", "ผ่าน", "แอป", "โปรแกรม", "ไปที่")):
            return False
        text = before + text[app.end():]
    if any(c.isalpha() and not ("\u0e01" <= c <= "\u0e4e") for c in text):
        return False
    return len(_THAI.findall(text)) >= 6 or (app is not None and text in ("เปิด", "ปิด"))


def language_of(text: str) -> str | None:
    """A named language or LATIN when the request's script is clear, else None."""
    if not isinstance(text, str):
        return None
    if _THAI.search(text):
        return "Thai" if _thai_request(text) else None
    kana, hangul, han = len(_KANA.findall(text)), len(_HANGUL.findall(text)), len(_HAN.findall(text))
    letters = [letter for letter in _LETTER.findall(text) if letter not in _MARKS]
    latin = [letter for letter in letters if _latin(letter)]
    if len(latin) + kana + hangul + han < len(letters):
        return None  # a letter of another script (Cyrillic, half-width katakana, ...)
    words = [w for w in _LATIN_WORD.findall(re.sub(r"[^\sA-Za-z\u00c0-\u024f\uff21-\uff5a'’-]", " ", text))
             if any(_latin(c) for c in w)]
    cjk = kana + hangul + han
    if cjk:
        if len(words) >= MIN_LATIN_WORDS or 2 * cjk < 3 * len(words):
            return None  # an English request with something to type, or a name, in another script: no telling
        if hangul and not kana and not han:
            return "Korean"
        if kana and not hangul and kana > han:
            return "Japanese"
        if han and not kana and not hangul:
            return "Chinese"
        return None
    tokens = [token for token in text.split() if any(_latin(c) for c in token)]
    if latin and len(tokens) >= MIN_LATIN_WORDS and not all(_capitalised(token) for token in tokens):
        return LATIN
    return None
