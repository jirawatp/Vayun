"""Acting while the person still speaks: their words so far, and which steps wait until they have finished.

A task can start on the first words of a sentence. Until the sentence ends the agent may do anything it can correct
later. A final step (one the gate would ask about, or a press of Return) waits. This rule only refuses: every call it
lets through is still asked about by the bridge's Authorizer like any other.
"""

import ast
import asyncio
import re
import time
from typing import Mapping, NamedTuple

from .gate import needs_confirmation

LISTEN = "listen"  # the tool that waits for more words (jiuwen_tools.ListenTool)
EARLY_VARIABLE = "VAYUN_EARLY_START"
BRAIN_VARIABLE = "VAYUN_BRAIN"
ONLY_WHOLE = "qwen-omni"  # the brain that starts on whole sentences only: early start was never tried live with it
NEW_WORDS = 5  # this many new words are passed on at once,
PAUSE_S = 0.6  # and fewer once the person has said nothing more for this long
SPEAKING = ("The person is still speaking. Their words so far: \"{words}\". Decide on these words alone, whatever you did "
            "before. If they tell this computer to open or select something that you can see (the last word may be cut off) "
            "and it is not done, do it now, and do not wait for the rest. If they speak to somebody else, tell of the past, "
            "say not to, or name no step yet, call listen.")
FINISHED = ("The person has finished speaking. The whole request: \"{words}\". Do all that it asks for and nothing else, then "
            "answer. If it only says not to do something, or is meant for another person, open and change nothing: answer in "
            "one short sentence.")
NOT_YET = ("Not run: the person is still speaking, and a step that sends, submits, deletes, pays or presses Return "
           "waits until they finish. Do another useful step, or call listen.")
STARTED = ("[STARTED EARLY] The person is still speaking, and you get their words as they come. If they ask you for "
           "something that needs an app or a page, open it now, even though the sentence is cut off: that is all you "
           "need to know for the first step. If their words say not to, tell of the past, or are meant for another "
           "person, do nothing and call listen. Take each later step as soon as its words have come; until then call listen. Answer "
           "only after listen says that they have finished.\n\n")
NUMBER_NOT_YET = ("Not run: the person is still speaking, and a number they are saying may go on. Enter no digits until they "
                  "finish. Do another useful step, or call listen.")
_ENTERS = re.compile(r"(?:^|; *)(?:(?:type|press|enter|click|tap|key|input|calculate|add|键入|输入|按)[^;]*?)?\d", re.I)
_DIGIT = re.compile(r"\d")
_DIGIT_BUTTON = re.compile(r"^(?:\w+ )?\d$", re.M)
PLANNED_BEFORE = ("Not run: it was planned before the person's newest words, which listen just gave you. Decide again with "
                  "them.")
_KEYS = ("press_key", "perform_action")
_TYPES = (*_KEYS, "type_text", "paste")
_CJK = re.compile(r"[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]")
_RETURN = re.compile(r"(?:^|[+_\- ])(?:return|enter)$|^AXConfirm$", re.I)


def early_start(env: Mapping[str, str]) -> bool:
    """Whether a spoken task starts on its first words; only when the variable says 1."""
    return (env.get(EARLY_VARIABLE) or "").strip() == "1" and (env.get(BRAIN_VARIABLE) or "").strip().lower() != ONLY_WHOLE


def is_final(title: str, code: str, label: str) -> bool:
    """Whether this step waits for the end of the sentence. Return counts: in many apps it sends what was typed.
    ``label``: what the app shows on the controls that the code names."""
    typed = _typed(code)
    return needs_confirmation(title, code, label=label) or typed is None or any(_sends(call) for call in typed)


def enters_number(title: str, code: str, label: str) -> bool:
    """Whether this step enters digits: by its title, by the keypad's button that it clicks, or by the text it types."""
    typed = _typed(code) or []
    return any((_ENTERS.search(title), _DIGIT_BUTTON.search(label), *(_DIGIT.search(text) for call in typed for text in call.texts)))


class _Typing(NamedTuple):
    method: str
    texts: list[str]  # what the call may type


def _typed(code: str) -> list[_Typing] | None:
    """The calls that type or press keys; None when the code hides one or cannot be read."""
    try:
        nodes = list(ast.walk(ast.parse(code)))
    except SyntaxError:
        return None
    calls = [node for node in nodes if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)]
    if _hidden_typing(nodes, calls):
        return None
    everywhere = [str(node.value) for node in nodes if isinstance(node, ast.Constant)]
    return [_Typing(call.func.attr, _texts(call, everywhere)) for call in calls if call.func.attr in _TYPES]


def _given(call: ast.Call) -> list[ast.expr]:
    return [*call.args, *(keyword.value for keyword in call.keywords)]


def _texts(call: ast.Call, everywhere: list[str]) -> list[str]:
    given = _given(call)
    if all(isinstance(value, ast.Constant) for value in given):
        return [value.value for value in given if isinstance(value.value, str)]
    return everywhere  # a value the call does not spell out may be any of the code's


def _sends(call: _Typing) -> bool:
    if call.method in _KEYS:
        return any(_RETURN.search(text.strip()) for text in call.texts)
    return any(end in text for text in call.texts for end in "\n\r")


def _hidden_typing(nodes: list[ast.AST], calls: list[ast.Call]) -> bool:
    """Whether a typing method is reached or given its text in a way the code does not show."""
    direct = {id(call.func) for call in calls}
    reached = any(isinstance(node, ast.Attribute) and node.attr in _TYPES and id(node) not in direct for node in nodes)
    named = any(isinstance(node, ast.Constant) and node.value in _TYPES for node in nodes)
    return reached or named or any(_computes(call) for call in calls)


def _computes(call: ast.Call) -> bool:
    return call.func.attr in _TYPES and any(isinstance(part, ast.Call) for value in _given(call) for part in ast.walk(value))


def _plain(text: str) -> str:
    return " ".join(text.casefold().split())


def _length(text: str) -> int:
    """Words, with each Chinese, Japanese or Korean character counted as one."""
    return len(_CJK.findall(text)) + len(_CJK.sub(" ", text).split())


# What takes back, limits or changes what was said just before it, in the recognizer's two languages.
_TAKES_BACK = re.compile(r"\b(?:no|nope|nah|not|\w+n't|dont|cant|wont|oops|ignore|or|nein|nicht|sondern|non|pas|wait|hold|actually|instead|rather|sorry|scratch|cancel|stop|never|nevermind|"
                         r"forget|correction|change|mean|meant|make|keep|except|but|only|just|leave|without|skip|unless)\b"
                         r"|[不别錯错改换換停等没沒]|除了|算了|取消|还是|還是", re.I)
_WORDS = re.compile(rf"{_CJK.pattern}|[^\W_]+(?:'[^\W_]+)*")


def _words(text: str) -> list[str]:
    """The words alone, each Chinese, Japanese or Korean character as one."""
    return _WORDS.findall(text.casefold().replace("\u2019", "'"))


class SpokenSoFar:
    """One sentence that started a task: words are added until ``finish`` closes it."""

    def __init__(self, words: str) -> None:
        self.words = words
        self.open = True
        self.ended: str | None = None  # all of it, once the person has finished: the next instruction brings it
        self._told = _plain(words)
        self._heard_at = time.monotonic()
        self._changed, self._over = asyncio.Event(), asyncio.Event()
        self._listeners = 0
        self.listened = False  # the model's last reply has asked for words: what it planned after that is out of date
        self._first = True  # nobody has listened yet: a pause after the first words alone is worth a decision too

    def hear(self, words: str) -> None:
        if self.open and _plain(words) != _plain(self.words):
            self.words, self._heard_at = words, time.monotonic()
            self._changed.set()

    def finish(self, words: str) -> bool:
        """The whole sentence; whether a listener takes it. If none does, the caller has to pass it on."""
        self.words, self.open = words, False
        self._changed.set()
        self._over.set()
        return self._listeners > 0

    async def over(self) -> str:
        """The whole sentence, once the person has finished it."""
        await self._over.wait()
        return self.words

    def only_adds(self, words: str) -> bool:
        """Whether the whole sentence goes on from the words the agent was told and takes none of them back. Not when it
        was heard differently: another language, for one, whose words for "no" are not known here."""
        told, whole = _words(self._told), _words(words)
        if not told or len(whole) < len(told):
            return False
        same = whole[:len(told) - 1] == told[:-1] and whole[len(told) - 1].startswith(told[-1])
        rest = whole[len(told) - (whole[len(told) - 1] != told[-1]):]  # with the last word told when it was cut off: "do", "don't"
        return same and not any(_TAKES_BACK.search(between.join(rest)) for between in (" ", ""))  # "" for Chinese words

    def _wait_s(self) -> float | None:
        """How much longer the listener waits for more words; None: until some come."""
        words = _plain(self.words)
        if words == self._told and not self._first:
            return None
        if _length(words) - _length(self._told) >= NEW_WORDS:
            return 0.0
        return max(0.0, self._heard_at + PAUSE_S - time.monotonic())

    async def more(self) -> str:
        """Waits for a few words the agent has not been told, a pause after fewer, or the end of the sentence."""
        self._listeners += 1
        try:
            while self.open and (wait := self._wait_s()) != 0.0:
                self._changed.clear()
                try:
                    await asyncio.wait_for(self._changed.wait(), wait)
                except TimeoutError:
                    break
        finally:
            self._listeners -= 1
        self.listened = True
        self._told, self._first = _plain(self.words), False
        return (SPEAKING if self.open else FINISHED).format(words=self.words)
