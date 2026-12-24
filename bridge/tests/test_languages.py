""""My language" in Settings, as the bridge reads it and names it to each model. Measured 2026-12-22 with recorded
speech: GPT Realtime's transcription wrote "click it" in Cyrillic, Japanese or Korean 4 times in 36 and "继续" as
"繼續" every time; with the language described in its prompt, 0 times."""

import json

import pytest

from openskydive_bridge import live_gemini, live_openai_realtime, live_qwen, protocol  # noqa: F401
from openskydive_bridge.languages import LANGUAGES, TAGS, language
from openskydive_bridge.live_brain import request_of
from openskydive_bridge.preamble import mode_preamble, request_in, with_preamble


def line(**fields):
    return json.dumps({"dir": "command", **fields})


@pytest.mark.parametrize("kind, fields", [
    ("start", {"task": "t1", "text": "Export", "mode": "act"}),
    ("follow_up", {"task": "t1", "text": "继续"}),
    ("set_live_voice", {"on": True, "voice_provider": "openai"}),
])
def test_a_line_carries_a_language_only_as_a_short_tag(kind, fields):
    assert protocol.parse_command(line(type=kind, **fields, language="zh-CN")).fields["language"] == "zh-CN"
    for broken in (7, "", None, ["en"], "x" * 17):
        assert protocol.parse_command(line(type=kind, **fields, language=broken)) is None


def test_a_tag_this_bridge_does_not_know_is_automatic():
    assert language("tlh") is None and language(None) is None and language(7) is None
    assert language("zh-CN").name == "Simplified Chinese"
    assert set(TAGS) == {"en", "th", "zh-CN", "ja", "ko", "es", "fr", "de"}


def test_thai_uses_the_thailand_locale_and_preserves_the_request():
    picked = language("th")
    assert picked.name == "Thai" and picked.bcp47 == "th-TH"
    task = "สรุปขั้นตอนการเปิดเครื่องคิดเลข"
    text = with_preamble("guide", task, language=picked.name)
    assert request_in("guide", text) == task and "Thai" in request_of(text)


@pytest.mark.parametrize("tag", TAGS)
def test_each_ear_is_told_the_language_where_its_api_takes_a_hint(tag):
    picked = LANGUAGES[tag]
    openai = live_openai_realtime.transcription(picked)
    assert openai["prompt"] == picked.prompt and "language" not in openai  # a code made it translate
    assert openai["model"] == live_openai_realtime.TRANSCRIBE_MODEL
    setup = live_gemini.setup_message("gemini-4-live", "rules", (), picked)["setup"]
    assert setup["inputAudioTranscription"] == {"languageCodes": [picked.bcp47]}


def test_qwen_is_not_told_the_language():
    """Its Omni session does not document the hint, and told "en" it turned Chinese speech into English words."""
    assert not hasattr(live_qwen.QwenLive({}), "language")


def test_on_automatic_each_ear_is_set_up_as_before():
    assert live_openai_realtime.transcription(None) == {"model": live_openai_realtime.TRANSCRIBE_MODEL}
    assert live_gemini.setup_message("gemini-4-live", "rules", ())["setup"]["inputAudioTranscription"] == {}


def test_chinese_is_described_in_simplified_characters_and_nothing_is_ordered():
    picked = LANGUAGES["zh-CN"]
    assert picked.bcp47 == "cmn-Hans-CN"
    assert "说话人" in picked.prompt and "写" not in picked.prompt


@pytest.mark.parametrize("mode", ["act", "dry", "guide"])
@pytest.mark.parametrize("name", [None, *(picked.name for picked in LANGUAGES.values())])
def test_the_request_is_found_after_the_preamble_whatever_language_it_names(mode, name):
    text = with_preamble(mode, "Compute 12 times 7\n\nin Calculator", language=name)
    assert request_in(mode, text) == "Compute 12 times 7\n\nin Calculator"
    assert request_of(text).endswith("Compute 12 times 7\n\nin Calculator")
    assert "write every title and reply" not in request_of(text)
    assert name is None or name in request_of(text)


def test_a_picked_language_is_named_as_the_user_s_and_replaces_the_same_language_rule():
    named = mode_preamble("act", user_language="German")
    assert named.endswith("The user's language is German: write every title and reply in German, "
                          "even where the request or your other instructions use another language.")
    assert "same language as the request" not in named
    assert request_in("act", "Export this report") is None


@pytest.mark.parametrize("mode", ["act", "dry", "guide"])
def test_the_language_named_is_read_back_from_either_named_rule(mode):
    from openskydive_bridge.preamble import language_named

    assert language_named(mode, with_preamble(mode, "Open it", language="Simplified Chinese")) == "Simplified Chinese"
    assert language_named(mode, mode_preamble(mode, "Korean") + "\n\nOpen it") == "Korean"
    assert language_named(mode, with_preamble(mode, "Open it")) is None


def test_the_live_brain_is_told_the_picked_language_too():
    """The Qwen live brain takes the request without the agent's preamble: the language must not go with it."""
    from openskydive_bridge.live_brain import LANGUAGE_IS

    text = request_of(with_preamble("act", "Open Notepad", language="English"))
    assert text == LANGUAGE_IS.format(language="English") + "\n\nOpen Notepad"
    assert request_of(with_preamble("act", "Open Notepad")) == "Open Notepad"


def test_what_a_scope_says_before_the_instructions_stays_with_a_picked_language():
    from openskydive_bridge.live_brain import request_of

    text = request_of("Only Notes is shared.\n\n" + with_preamble("act", "Open it", language="English"))
    assert text.startswith("Only Notes is shared.\n\n") and text.endswith("\n\nOpen it") and "English" in text
