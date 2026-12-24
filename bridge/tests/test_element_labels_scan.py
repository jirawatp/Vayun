"""The ordinary window path reads its labels once. Menus still update across partial reads."""

import pytest

from openskydive_bridge import element_labels


def test_ordinary_tree_is_parsed_once_and_labels_are_updated(monkeypatch):
    labels = element_labels.ElementLabels()
    original = element_labels._tree_labels
    reads = []

    def record(tree):
        reads.append(tree)
        return original(tree)

    monkeypatch.setattr(element_labels, "_tree_labels", record)
    first = 'Window 0: "Inbox"\nTree: full\n\tElements [button]: 8 Open | 9 Close'
    next_read = "Tree: diff\n~\t8 button Refresh"
    labels.saw(first)
    labels.saw(next_read)
    assert labels.of("app.element(8)").splitlines() == ["button Refresh", "button Open"]
    assert not labels.in_menu("app.element(8)")
    assert reads == [first, next_read]


@pytest.mark.parametrize("kind", ["Popup", "Menu"])
@pytest.mark.parametrize("separator", ["\n", "\r", "\r\n", "\u2028"])
def test_menu_is_seen_across_line_endings_and_persists_until_that_id_is_reused(kind, separator):
    labels = element_labels.ElementLabels()
    labels.saw(separator.join(["Tree: full", "2 button Open", f'{kind} for window=3: ""', "8 menu item Copy"]))
    assert labels.in_menu("app.element(8)")
    labels.saw("Tree: diff\n~2 button Close")
    assert labels.in_menu("app.element(8)")
    labels.saw("Tree: full\n8 button Another")
    assert not labels.in_menu("app.element(8)")


def test_a_heading_in_the_middle_of_a_line_does_not_make_a_menu():
    labels = element_labels.ElementLabels()
    labels.saw("Tree: full\n3 text Popup for window=7:\n4 menu item View")
    assert not labels.in_menu("app.element(4)")
