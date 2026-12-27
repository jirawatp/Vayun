"""Different hearings of one instruction must agree on amounts and identifiers."""

import pytest

from openskydive_bridge.voice_numbers import numbers_conflict, quote_differs


@pytest.mark.parametrize("texts", [
    ("把金额改成两千元", "把金额改成20000元", "把金额改成2000元"),
    ("把账号改成零零一二三四五六", "把账号改成00123465", "把账号改成00123456"),
    ("账号00123456", "账号123456"),
    ("账号00123456", "账号00123456.00"),
    ("付款120.50元", "付款12050元"),
    ("账户1234，金额5678", "金额1234，账户5678"),
    ("账号1234，转账500元", "转账500元"),
    ("Set the amount to $25", "set the amount to $25.10"),
    ("Account 00123456", "account 00123465"),
    ("把金额改成十元", "把金额改成"),
    ("改成两千", "改成20000"),
    ("", "pay $25", "pay $250"),
])
def test_conflicting_values(texts):
    assert numbers_conflict(*texts)


@pytest.mark.parametrize("texts", [
    ("把金额改成两千元", "把金额改成2000元", "改成2,000.00元"),
    ("账号零零一二三四五六", "账号００１２３４５６", "00123456"),
    ("请看一下金额一百二十点五元", "金额120.50元"),
    ("转账一万零五元", "转账10,005.00元"),
    ("", "把金额改成2000元", "更新表单"),
    ("请看一下账号", "检查账号"),
    ("用计算器算9加1", "算一下三加五"),
    ("打开第一个文件", "打开文件2"),
    ("转账号10.00", "金额10"),
    ("accountransfer 10.00", "account 10.00"),
    ("", ""),
])
def test_equivalent_or_not_sensitive(texts):
    assert not numbers_conflict(*texts)


@pytest.mark.parametrize(("quote", "transcript"), [
    ("add 129312 plus 1231", "Add 129312 plus 1231, no, 1232."), ("1231, no, 1232", "Add 129312 plus 1231, no, 1232."),
    ("open the calculator", "Open the calculator and add 5 and 6."), ("from one to thirty", "Count from 1 to 30."),
    ("五千元", "转账5000元"), ("open mail", "Open Mail, please.")])
def test_a_quote_may_leave_numbers_out_or_write_them_another_way(quote, transcript):
    assert not quote_differs(quote, transcript)


@pytest.mark.parametrize(("quote", "transcript"), [
    ("12.50", "Set it to 1250."), ("1250", "Set it to 12.50."), ("-500", "Set it to 500."), ("no, 1800", "No, 1900."),
    ("129312 plus 1232", "Add 129312 plus 1231, no, 1232."), ("add 5", "Add it.")])
def test_a_quote_may_have_no_number_that_the_transcript_does_not_have_there(quote, transcript):
    assert quote_differs(quote, transcript)
