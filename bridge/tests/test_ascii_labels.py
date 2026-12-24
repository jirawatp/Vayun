"""ASCII labels must produce the same gate decisions as the general word and price checks."""

import random

import pytest

from openskydive_bridge import gate


@pytest.mark.parametrize("code", ["USD", "EUR", "CNY", "RMB", "JPY", "GBP", "THB"])
def test_an_ascii_price_still_requires_consent_in_either_order(code):
    for price in (f"{code}25", f"{code} 25", f"25.00 {code}"):
        assert gate.risky_element(f"button Add ({price})")
        assert not gate.risky_element(f"row Item {price}")


def test_ascii_filter_matches_the_general_check_with_numbers_and_punctuation():
    rng = random.Random(1637)
    samples = ("Send", "ok", "$5", "US$5", "THB 25", "25.00 EUR", "Submit", "Pagar", "Delete", "Key")
    for _ in range(512):
        label = "".join(chr(rng.randrange(128)) for _ in range(rng.randrange(200)))
        position = rng.randrange(len(label) + 1)
        label = label[:position] + rng.choice(samples) + label[position:]
        expected = bool(gate._PRICE.search(label)) or any(map(gate._risky_label_word, gate._LETTERS.findall(label)))
        assert gate._may_be_risky(label) == expected
