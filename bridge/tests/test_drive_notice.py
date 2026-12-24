"""Only synthetic desktop results. No interaction with a verification service."""

import pytest

from openskydive_bridge.drive_notice import Notice, inspect_notice


def block(text):
    return {"type": "text", "text": text}


@pytest.mark.parametrize("screen", [
    "Please verify you are human. CAPTCHA",
    "Verify that you are human by completing the action below.",
    "Please verify you're not a robot to continue",
    "Are you human?",
    "Please complete the CAPTCHA to continue.",
    "CAPTCHA verification required",
    "Robot Check",
    "App: Browser\nTree: full\n   14 heading Verify you are a human\n15 button Continue",
    "Tree: changes\n+\t105 [ ] check box I’m not a robot",
    "Elements [checkbox]: 9 Other | 10 I'm not a robot",
    "Tree: full\n  23 text กรุณายืนยันว่าคุณเป็นมนุษย์",
    "โปรดยืนยันว่าคุณไม่ใช่หุ่นยนต์",
    "ฉันไม่ใช่โปรแกรมอัตโนมัติ",
    "ยืนยันว่า\u200bคุณไม่ใช่บอต",
    "กรุณาทำ CAPTCHA ให้เสร็จสมบูรณ์",
    "โปรดยืนยันว่าคุณเป็นมนุษย์เพื่อดำเนินการต่อ",
])
def test_active_request_for_human_verification(screen):
    assert inspect_notice((block("App: Browser"), block(screen))) == Notice("verification")


@pytest.mark.parametrize("screen, seconds", [
    ("HTTP 429 Too Many Requests. Retry later.", None),
    ("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 42", 42),
    ("App: Browser\nTree: full\n27 heading 429 Too Many Requests\n28 text Retry-After: 90", 90),
    ("429 Too Many Requests. Retry-After: 120", 120),
    ("Too many requests. Please try again later.", None),
    ("Rate limit exceeded", None),
    ("Error 429: Too Many Requests", None),
    ("HTTP 429: Too Many Requests. Please retry later.", None),
    ("HTTP 429\nretry-after: 0", 0),
    ("มีคำขอมากเกินไป กรุณาลองใหม่อีกครั้งในภายหลัง", None),
    ("คุณส่งคำขอมากเกินไป", None),
    ("เกินขีดจำกัดอัตราคำขอ", None),
    ("คุณได้ส่งคำขอมากเกินไป โปรดลองอีกครั้งภายหลัง", None),
])
def test_rate_limit_only_extracts_explicit_delay_seconds(screen, seconds):
    assert inspect_notice([block(screen)]) == Notice("rate_limit", seconds)


@pytest.mark.parametrize("value", ["-1", "0.5", "0x21", "10 minutes", "Wed, 31 Dec 2031 12:00:00 GMT", "9" * 6000])
def test_an_unusable_delay_is_not_guessed_and_keeps_the_notice(value):
    assert inspect_notice([block("429 Too Many Requests\nRetry-After: " + value)]) == Notice("rate_limit")


@pytest.mark.parametrize("screen", [
    "What is a CAPTCHA?\nHow to verify you are human in a browser.",
    "CAPTCHA", "reCAPTCHA", "Turnstile", "CAPTCHA completed", "Human verification successful",
    "Tree: full\n3 [x] checkbox I'm not a robot", "- 5 text Please verify you are human",
    "Tree: full\n429 button Continue\n430 link Too many requests",
    "HTTP 429 Too Many Requests is a status code.", "Retry-After: 90", "429", "429 orders",
    "Please try again later.", "Article: Rate limit exceeded", "คำแนะนำเมื่อมีคำขอมากเกินไป",
    "กรุณายืนยันการชำระเงิน", "ฉันไม่ใช่หุ่นยนต์เป็นตัวอย่างข้อความ", "วิธีทำ CAPTCHA ให้เสร็จสมบูรณ์",
])
def test_mentions_completed_prompts_and_old_elements_are_not_active_requests(screen):
    assert inspect_notice([block(screen)]) is None


def test_only_text_from_well_formed_text_blocks_is_considered():
    text = "Verify you are human"
    assert inspect_notice([None, text, {}, block(1), {"type": "image", "text": text, "data": text}]) is None
    assert inspect_notice(None) is None


def test_an_unrelated_window_cannot_supply_the_delay_and_nothing_is_echoed():
    assert inspect_notice([block("429 Too Many Requests"), block("Retry-After: 45")]) == Notice("rate_limit")
    assert inspect_notice([block("429 Too Many Requests\nApp: Notes\nRetry-After: 45")]) == Notice("rate_limit")
    result = inspect_notice([block("App: Notes\nCustomer report\nPlease verify you are human")])
    assert result == Notice("verification") and "Customer report" not in repr(result)


def test_a_prompt_at_the_end_of_a_large_tree_is_still_seen():
    tree = "".join(f"{i} text Select item {i}\n" for i in range(10_000))
    assert inspect_notice([block(tree)]) is None
    assert inspect_notice([block(tree + "10001 text Verify you are human")]) == Notice("verification")
