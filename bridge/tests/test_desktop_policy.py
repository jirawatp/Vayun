"""Vayun safety defaults. No desktop, model or private data."""
import pytest

from openskydive_bridge.authorizer import Agreement
from openskydive_bridge.gate import needs_confirmation
from openskydive_bridge.run_log import folder
from .test_risky_elsewhere import asks, CLICK_5
from .test_watch_click import authorizer_for, CLICK


@pytest.mark.parametrize("caption", [
    "ส่ง", "ส่งข้อความ", "ยืนยันการสั่งซื้อ", "กดปุ่มชำระเงิน", "ลบบัญชี", "โอนเงิน",
    "โพสต์", "ซื้อเลย", "จ่ายบิล", "ยืนยัน", "เผยแพร่", "เพิ่มบริการ (+฿99)", "เพิ่ม 20 บาท", "THB 500",
])
def test_risky_thai_button_with_neutral_model_title(caption):
    assert asks(f"Tree: full\n5 button {caption}\n", 5, title="Next")


@pytest.mark.parametrize("caption", ["ดูรายละเอียด", "ผลลัพธ์", "บันทึกฉบับร่าง", "ย้อนกลับ", "เลือกสี", "เครื่องคิดเลข"])
def test_navigation_does_not_trigger_risk_only_mode(caption):
    assert not asks(f"Tree: full\n5 button {caption}\n", 5, title="Next")


@pytest.mark.parametrize("title", ["ใส่รหัสผ่าน", "กรอกรหัส OTP", "กดส่งอีเมล", "ยืนยันโอนเงิน", "ลบไฟล์"])
def test_sensitive_thai_title(title):
    assert needs_confirmation(title, CLICK_5)


def test_timing_logs_are_opt_in(tmp_path):
    assert folder({}) is None
    assert folder({"OPENSKYDIVE_RUN_LOGS": "   "}) is None
    assert folder({"OPENSKYDIVE_RUN_LOGS": str(tmp_path)}) == tmp_path


async def test_per_step_approval_disallows_repeat_at_probe_and_at_dispatch():
    authorize, _, questions = authorizer_for(confirm_all=True)
    token = Agreement("Wizard", (0, 0, 1000, 1000), 3, float("inf"), lambda: 0, window=0)
    for kwargs in (dict(probe=True), dict(always_ask=True, repeat=token), dict(repeat=token)):
        reason = await authorize("Next", CLICK, **kwargs)
        assert reason and "individual" in reason
    assert questions == []
    assert await authorize("Next", "app.element(5).click()") is None
    assert len(questions) == 1
