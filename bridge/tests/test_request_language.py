"""What the request's script says about its language, in the preamble: a model told only "the same language as the
request below" wrote the titles and answer of English requests in Chinese (Windows report 12-22, finding 3)."""

import pytest

from openskydive_bridge.preamble import mode_preamble, with_preamble
from openskydive_bridge.request_language import LATIN, language_of


@pytest.mark.parametrize("text, language", [
    ("在 Google Chrome 里打开的工单收件箱中，把所有未读工单勾选上，然后点“归档”。", "Chinese"),
    ("打开记事本，写上明天下午三点开会", "Chinese"),
    ("メモ帳を開いて、明日の会議と書いて", "Japanese"),
    ("메모장을 열고 내일 회의라고 써 줘", "Korean"),
    ("打开 Chrome", "Chinese"),  # a Chinese request naming an app keeps its language
    ("ช่วยสรุปข้อความในหน้าต่างนี้ให้หน่อย", "Thai"),
    ("เปิดเครื่องคิดเลขแล้วคำนวณ 12 × 7", "Thai"),
    ("เปิด Notepad", "Thai"),
    ("ช่วยเปิด Google Chrome ให้หน่อย", "Thai"),
    ("Open Notepad and write: tomorrow meeting at 3 p.m.", LATIN),
    ("Open Notepad now", LATIN),
    ("Ouvre le Bloc-notes et écris : réunion demain à 15 h.", LATIN),  # accents are Latin letters too
    ("Abre el Bloc de notas y escribe reunion manana", LATIN),
    ("Öffne den Editor und schreib: Besprechung morgen", LATIN),
])
def test_a_request_s_script_is_read_from_its_own_text(text, language):
    assert language_of(text) == language


@pytest.mark.parametrize("text", ["Открой блокнот", "افتح المفكرة", "Open блокнот", "", "12 * 7"])
def test_a_script_it_does_not_know_says_nothing(text):
    assert language_of(text) is None


@pytest.mark.parametrize("text", [
    # Review of #292 (12-22): a few CJK characters in a request in another language named that language.
    "Open the file 报告.docx and email it to Mara",
    "Type 你好 into Notepad",
    "Rename the folder to 東京",
    "Reply to 김민수 in Mail",
    # Kana beside Han, and not the larger part: Chinese quoting Japanese, or a brand name.
    "把「こんにちは」翻译成中文",
    "打开优の良品网站",
    # Delta review of #292 (12-22): an English request with longer CJK content to type or name.
    "Open Notepad and write: 明天下午三点开会",
    "Type 明天下午三点开会 into Notepad",
    "Send 报告 to 张伟 and 李娜 via 微信",
    "Translate 我今天很高兴 to English",
    "Rename the folder to 東京都渋谷区",
    "Reply to 김민수 with 감사합니다 내일 뵙겠습니다",
    "Write こんにちは、ありがとうございます in Notes",
    # Three Latin words beside CJK cannot be told from text alone: the safe side names nothing.
    "在 Google Chrome 里打开 report.docx，然后发给 Mara",
])
def test_a_mix_of_scripts_names_no_language(text):
    assert language_of(text) is None


@pytest.mark.parametrize("text", [
    "Type สวัสดีครับ", "Write กรุณาเปิดหน้าต่างใหม่", "Type เปิดเครื่องคิดเลข into Notepad",
    "Open รายงานประจำเดือน.pdf", "รายงานประจำเดือน.xlsx", "เอกสาร/รายงานประจำเดือน",
    "เลขที่_รายงานสรุป", "๑๒๓๔", "฿๑๐๐", "ตกลง", "ครับ", "ได้", "ต่อ", "เปิด", "ๆๆๆๆๆๆๆ",
    "ช่วยแปล 你好 เป็นภาษาไทย", "ช่วยเปิด Chrome and send mail", "ช่วยสรุปข้อความ please",
    "ช่วยเปิด Visual Studio Code", "ช่วยเปิด Chrome แล้วไปที่ Excel", "เปิดไฟล์ отчёт",
    "ช่วยพิมพ์ Hello World", "รายงานประจำเดือน.เอกสาร", "ช่วยแปลเป็นภาษาไทย Please",
])
def test_thai_fragments_filenames_and_mixed_instructions_are_ambiguous(text):
    assert language_of(text) is None


@pytest.mark.parametrize("mode", ["act", "dry", "guide"])
def test_automatic_thai_ignores_app_notes_and_respects_an_explicit_choice(mode):
    from openskydive_bridge.live_brain import request_of
    from openskydive_bridge.preamble import language_named

    request = "ช่วยเปิดโปรแกรมจดบันทึก"
    text = "Notes for Notepad: Date first.\n\n" + request
    automatic = with_preamble(mode, text, request=request)
    assert language_named(mode, automatic) == "Thai"
    assert "Thai" in request_of(automatic) and request_of(automatic).endswith(text)
    explicit = with_preamble(mode, text, request=request, language="English")
    assert language_named(mode, explicit) == "English"
    assert "Thai" not in request_of(explicit) and request_of(explicit).endswith(text)


def test_the_katakana_middle_dot_and_long_mark_are_not_kana():
    """・ (U+30FB) and ー (U+30FC) appear in Chinese too, as in a translated name."""
    assert language_of("打开 乔治・马丁 的邮件") == "Chinese"
    assert language_of("打开 乔治ー马丁 的邮件") == "Chinese"


@pytest.mark.parametrize("text", ["OK", "Chrome", "report.docx", "https://example.com/reports/q3?id=7", "Go on",
                                  "Notepad", "Visual Studio Code", "Microsoft Word Online"])
def test_a_word_or_two_a_file_name_or_an_address_names_nothing(text):
    """A short follow-up such as "OK" in a Chinese task must not tell the model the task is not Chinese."""
    assert language_of(text) is None


def test_a_latin_request_is_told_it_is_not_chinese_japanese_or_korean():
    text = with_preamble("act", "Open Notepad and write: tomorrow meeting at 3 p.m.")
    before, _, request = text.rpartition("\n\n")
    assert request == "Open Notepad and write: tomorrow meeting at 3 p.m."
    assert before.endswith("The request below is not written in Chinese, Japanese or Korean. Write every title and "
                           "reply in the same language as the request below, even where your other instructions use "
                           "another language.")
    assert "English" not in before.rpartition("Korean.")[2]  # no language is guessed from the letters


def test_a_chinese_request_is_told_to_answer_in_chinese():
    assert "written in Chinese: write every title and reply in Chinese" in with_preamble("act", "打开记事本，写上明天开会")


def test_the_language_is_the_request_s_not_its_notes():
    """The app's notes go with the request and may be in another script: the script is read from the request."""
    text = with_preamble("act", "Notes for Notepad: 用中文写日期\n\nOpen Notepad and write the date",
                         request="Open Notepad and write the date")
    assert "not written in Chinese, Japanese or Korean" in text and "written in Chinese:" not in text


@pytest.mark.parametrize("mode", ["act", "dry", "guide"])
def test_a_request_in_a_script_it_does_not_know_keeps_the_same_language_rule(mode):
    text = with_preamble(mode, "Открой блокнот")
    assert text == mode_preamble(mode) + "\n\nОткрой блокнот"
    assert "same language as the request" in text


@pytest.mark.parametrize("mode", ["act", "dry", "guide"])
@pytest.mark.parametrize("request_text", ["Compute 12 times 7 in Calculator.", "打开记事本，写上明天开会", "Открой блокнот"])
def test_the_live_brain_still_takes_the_preamble_off_whatever_it_says(mode, request_text):
    from openskydive_bridge.live_brain import request_of
    assert request_of(with_preamble(mode, request_text)).endswith(request_text)
    assert "write every title and reply" not in request_of(with_preamble(mode, request_text))
