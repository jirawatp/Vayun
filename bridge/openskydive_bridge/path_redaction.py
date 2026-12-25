"""Scrub local paths and usernames without importing the desktop or image-processing stack."""

import re
import unicodedata
from pathlib import Path
from typing import Iterable

# A user's own folder, on any machine. The name is everything up to the next slash (commas, apostrophes, brackets
# and spaces too); with no slash after it, up to a bracket, a semicolon, a double quote or the line's end (spaces,
# commas and apostrophes too: "Ann Smith", "smith, john", "o'brien"), less closing punctuation and spaces. The rest
# of the sentence may go with it, never a part of the name. Wherever it starts: after a flag ("-L/home/x"), a colon
# or a URL's "//" too. On a UNC share "\\host\...\Users\<name>" goes whole, the host and any share before "Users"
# with it ("\\host\c$\Users\...", "\\?\UNC\host\Users\..."), and a sentence's words before "Users" may go too.
# "\Users\" with no drive counts where a path starts (after a space, a quote, a bracket or "=") and after a drive
# letter the match before took: a name that runs on into a second "C:\Users\..." on the line leaves that one's
# "\Users\<name>", which is then left out as well.
USER_FOLDER = re.compile(r"(?i)(?:\\\\[^\\/\s]+(?:[\\/][^\\/\n;()\"]+)*?[\\/]Users|\b[a-z]:[\\/]Users"
                         r"""|(?:(?<=[a-z]:)|(?<![^\s"'(\[=]))\\Users|/Users|/home)[\\/]"""
                         r"""(?:(?P<folder>[^\\/\n]+)(?=[\\/])|[^\\/\n;()"]*[^\\/\s;()"\]',.:!?])""")

# A user's home written "~name/", wherever it is ("host:~ann/x", "-I~ann/include"): the name is left out of that
# path, and not taken out anywhere else, since "~half/full" and "~ms/frame" are written the same way. Not "~/",
# "~2 GB" or "~200/s". The name is bounded and holds no "~", so a long run of tildes is still read once.
_TILDE_HOME = re.compile(r"~[^\W\d_][\w.-]{0,63}(?=[\\/])")
# Scripts written with no spaces between words, or with words glued to the name (Thai, Korean particles): there a
# name shows again inside a run of other characters.
_NO_SPACE_CHARS = ("\u0e00-\u0e7f\u1100-\u11ff\u3040-\u30ff\u3130-\u318f\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af"
                   "\uf900-\ufaff\uff66-\uff9f\U00020000-\U0003ffff")
_NO_SPACES = re.compile(f"[{_NO_SPACE_CHARS}]")
# A letter or digit of a script written with spaces: what makes a name part of a longer word ("ann" in "annual",
# not in "是ann的").
_SPACED_LETTER = f"[^\\W_{_NO_SPACE_CHARS}]"
# ASCII as typed full width ("ａｎｎ"), looked for only in a text that has some.
_FULL_WIDTH = {code: code + 0xFEE0 for code in range(0x21, 0x7F)}
_HAS_FULL_WIDTH = re.compile("[\uff01-\uff5e]")


def home_names(home: str, text: str) -> list[str]:
    """This machine's user name, to leave out of ``text``. A home in a user's folder ("/Users/ann",
    "C:\\Users\\ann\\AppData\\Roaming", "/home/ann/.local") always gives that folder's name. One anywhere else
    ("/var/lib/ann", "D:\\Profiles\\ann") gives its last folder, and only when that home is in the text: the last folder of a service's home is often a
    word ("/srv/agent", "/root", "/var/lib/vayun"), left alone when nothing in the text points at it."""
    home = unicodedata.normalize("NFC", home.strip().rstrip("\\/"))
    users = USER_FOLDER.match(home + "/")
    if users:  # "/Users/ann/Library/Containers/x/Data" is ann's
        return [users.group("folder")] if users.group("folder") else []
    parts = [part for part in re.split(r"[\\/]", home) if part]
    if not parts or re.fullmatch(r"[A-Za-z]:", parts[-1]):
        return []
    # The whole home, either slash, not part of a longer path ("/data" is not in "/database" or "/srv/data"), but
    # after macOS's "/private" or a flag ("-L/var/lib/ann/lib").
    whole = r"[\\/]".join(map(re.escape, re.split(r"[\\/]", home)))
    found = re.search(rf"(?i)(?:(?<![\w.-])|(?<=/private)|(?<=-[a-z])){whole}(?![\w.-])",
                      unicodedata.normalize("NFC", text))
    return [parts[-1]] if found else []


def without_user_folders(text: str, names: Iterable[str] = ()) -> str:
    """``text`` with each user's folder made ``~``, and the user's name left out wherever else it shows in the text:
    a folder further along ("...\\Ann Smith\\OneDrive - Ann Smith\\..."), another path, a word of it on its own,
    its words run together ("AnnSmith"), typed full width, glued to Chinese, Japanese, Korean or Thai ("是ann的"). The
    name comes from ``names`` and from every user folder with a slash after it, in a URL or not: better a few words
    of a sentence left out too than a name let through. Text and names are compared composed (NFC)."""
    text = unicodedata.normalize("NFC", text)
    found = [unicodedata.normalize("NFC", name) for name in names if name]

    def cut(match: re.Match[str]) -> str:
        if match.group("folder"):
            found.append(match.group("folder"))
        return "~"

    text = _TILDE_HOME.sub("~", USER_FOLDER.sub(cut, text))
    words = set()
    for name in found:
        runs = re.findall(r"[^\W\d_]+", name)
        words.update((name.strip(), *(run for run in runs if len(run) > 1), "".join(runs) if len(runs) > 1 else ""))
    words.discard("")
    words |= {unicodedata.normalize("NFKC", word) for word in words}  # "Ａｎｎ" in a folder, "Ann" in the text
    if _HAS_FULL_WIDTH.search(text):  # and the other way round
        words |= {word.translate(_FULL_WIDTH) for word in words if word.isascii()}
    if not words:
        return text
    # Whole words only, and a one-letter name never as a drive letter: "c" leaves "C:\..." to the path rules. One
    # look before every word, not one per name, so a text with many names stays quick. In Chinese or Japanese a name
    # goes anywhere: no spaces mark the words there; a name in a script with spaces is a word of its own next to them.
    spaced = sorted((word for word in words if not _NO_SPACES.search(word)), key=len, reverse=True)
    unspaced = sorted((word for word in words if _NO_SPACES.search(word)), key=len, reverse=True)
    if spaced:
        # A diagnostic can list thousands of users. Test their possible initials once at
        # each boundary, with the same Unicode case rules as the complete names.
        initials = re.escape("".join(sorted({word[0] for word in spaced})))
        start = rf"(?i)(?<!{_SPACED_LETTER})(?=[{initials}])"
        if re.search(start, text):
            either = "|".join(re.escape(word) + (r"(?!:[\\/])" if len(word) == 1 else "") for word in spaced)
            text = re.sub(rf"{start}(?:{either})(?!{_SPACED_LETTER})", "~", text)
    if unspaced:
        text = re.sub("(?i)" + "|".join(map(re.escape, unspaced)), "~", text)
    return text


# Characters that end a path in a sentence; a folder in the middle of one may hold spaces.
_END = r"\s;,()'\""
_STOP = r";,()'\"\n"
# Other folders, kept to their last part: Windows (either slash), a UNC share, POSIX (not a URL's //, not ~).
_WINDOWS = re.compile(rf"\b[A-Za-z]:[\\/](?:[^\\/{_STOP}]+[\\/])*([^\\/{_END}]*)")
_UNC = re.compile(rf"\\\\[^\\{_END}]+\\(?:[^\\{_STOP}]+\\)*([^\\{_END}]*)")
_POSIX = re.compile(rf"(?<![\w.:/~\\])/(?:[^/{_STOP}]+/)+([^/{_END}]*)")


def without_paths(text: str, home: str | None = None) -> str:
    """``text`` with no user's folder in it: a home folder (this machine's ``home`` or any ``/Users/…``,
    ``/home/…``, ``C:\\Users\\…``) becomes ``~``, and any other absolute path its last part after ``…/``. A part
    of a URL that looks like one is changed too: a URL made harder to read, never a name let through."""
    home = home if home is not None else str(Path.home())
    # This machine's user name (``home_names``): left out wherever else it shows too.
    mine = home_names(home, text)
    if len(home) > 1:
        for form in {home, home.replace("\\", "/")}:
            text = re.sub(re.escape(form) + r"(?=[\\/]|\b|$)", "~", text, flags=re.IGNORECASE)
    text = without_user_folders(text, mine)
    text = _UNC.sub(lambda found: "…\\" + found.group(1), text)
    text = _WINDOWS.sub(lambda found: "…\\" + found.group(1), text)
    return _POSIX.sub(lambda found: "…/" + found.group(1), text)
