"""An unrecognized word must not vanish from a spoken confirmation."""
import pytest

from openskydive_bridge.voice_numbers import is_yes


@pytest.mark.parametrize("words", [
    "yes ไม่", "ไม่ confirm", "yes 아니요", "yes нет", "yes لا", "yes？", "yes؟", "¿yes",
    "yes ไม่อนุญาต", "yes ๑", "yes — ¿por qué?", "yes 取消", "確認 ไม่", "確認؟",
])
def test_mixed_or_questioning_readback_is_not_permission(words):
    assert not is_yes(words)


@pytest.mark.parametrize("words", ["Yes, please!", "OK, go ahead.", "确认", "對，確定。"])
def test_unambiguous_readback_still_works(words):
    assert is_yes(words)
