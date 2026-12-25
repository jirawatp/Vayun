"""MCP Drive input checks. The commands are parsed, never executed."""

import pytest

from openskydive_bridge.drive_input import DriveInput, is_observation, may_drive_input, observation_target


CLICK = "computer.app('Notes').element(4).click()"
TYPE = "computer.app('Notes').element(5).type_text('draft')"


@pytest.mark.parametrize("code, expected", [
    ("computer.read()", ""),
    ("computer.app('NOTES').read()", "notes"),
    ("computer.app('บันทึก').read()", "บันทึก"),
    ('computer.app("Note\'s").read()', "note's"),
    ("computer.app('').read()", None),
    ("computer.app('   ').read()", None),
    ("computer.app(name).read()", None),
    ("computer.app(3).read()", None),
    ("computer.app('Notes', other=True).read()", None),
    ("computer.app('Notes').read(view='image')", None),
    ("computer.app('Notes').read(view='tree', full=True)", "notes"),
    ("computer.app('Notes').read(full=True)", "notes"),
    ("computer.app('Notes').read(full=False)", None),
    ("computer.app('Notes').read(view='tree', full=False)", None),
    ("computer.app('Notes').read(view='tree', full=True, other=True)", None),
    ("computer.app(name).read(view='tree', full=True)", None),
    ("computer.app('Notes').read(view='tree', full=True); " + CLICK, None),
    ("app.read()", None),
    ("computer.list_apps()", None),
    ("print('computer.read()')", None),
    ("computer.read(); " + CLICK, None),
    ("computer.app('Notes').read() or False", None),
    ("computer.read(", None),
])
def test_only_a_standalone_observation_identifies_a_fresh_screen(code, expected):
    assert observation_target(code) == expected
    assert is_observation(code) is (expected is not None)


@pytest.mark.parametrize("code", [
    CLICK, TYPE, "computer.move(100, 20)", "gesture.move_to((1, 2))",
    "computer.app('Editor').paste('draft')", "computer.press_key('enter')",
    "computer.hotkey('ctrl', 'a')", "computer.drag((1, 1), (5, 5))",
    "app.scroll('down', at=(1, 1))", "box.focus()", "box.perform_action('press')",
    "box.type('ไทย')", "box.double_click()", "box.right_click()",
    "app = computer.app('Notes')\napp.element(1).click()",
])
def test_repeat_uses_parsed_code_and_only_dispatch_consumes_it(code):
    guard = DriveInput()
    assert guard.refusal(code) is None
    assert guard.refusal(code) is None
    guard.dispatched(code)
    same = code.replace("'", '"').replace("(", "( ") + "  # same action"
    assert "observe" in guard.refusal(same).lower()
    assert guard.refusal("computer.read()") is None
    assert guard.refusal(same) is not None
    guard.observed()
    assert guard.refusal(same) is None


def test_input_identity_is_per_task_and_does_not_store_the_typed_text():
    guard = DriveInput()
    guard.dispatched(TYPE)
    assert guard.refusal(TYPE.replace("draft", "updated")) is None
    assert guard.refusal(TYPE.replace("element(5)", "element(6)")) is None
    assert guard.refusal(TYPE, individual=True) is None
    assert DriveInput().refusal(TYPE) is None
    guard.dispatched(CLICK)
    assert guard.refusal(TYPE) is not None
    assert "draft" not in repr(vars(guard)) + guard.refusal(TYPE)


def test_an_unrelated_app_cannot_clear_known_input_or_its_uncertain_result():
    guard = DriveInput()
    guard.dispatched(CLICK)
    guard.uncertain()
    guard.observed("mail")
    assert guard.refusal(CLICK, individual=True)
    guard.observed("notes")
    assert guard.refusal(CLICK) is None
    mail = TYPE.replace("Notes", "Mail")
    guard.dispatched(mail)
    guard.dispatched(CLICK)
    guard.observed("mail")
    assert guard.refusal(CLICK)
    assert guard.refusal(mail) is None
    assert "notes" not in repr(vars(guard)).casefold()
    guard.observed()
    assert guard.refusal(CLICK) is None


def test_a_read_of_any_app_can_clear_an_unknown_target():
    guard = DriveInput()
    guard.dispatched("box.click()")
    guard.observed("notes")
    assert guard.refusal("box.click()") is None


@pytest.mark.parametrize("code", [
    CLICK + "; " + TYPE,
    "computer.move(1, 2)\ncomputer.click(at=(1, 2))",
    "app.paste('text')\napp.press_key('enter')",
    "for item in items:\n    box.type_text(item)",
    "[computer.press_key(k) for k in keys]",
    "while ready:\n    app.scroll('down', at=(1, 1))",
    "hit = app.click\nhit(at=(1, 2))\nhit(at=(3, 4))",
    "def write():\n    app.type_text('one')\nwrite()\nwrite()",
    "def write():\n    app.type_text('one')\nfor _ in range(2):\n    write()",
    "for item in items:\n    for key in keys:\n        box.press_key(key)",
    "def enter():\n    app.press_key('enter')\ndef go():\n    enter()\ngo()\ngo()",
    "def enter():\n    app.press_key('enter')\n    enter()",
])
def test_split_multiple_direct_inputs_before_any_are_sent(code):
    assert "one" in DriveInput().refusal(code, individual=True).lower()


def test_quoted_methods_or_comments_are_not_multiple_inputs():
    guard = DriveInput()
    assert guard.refusal("app.type_text('app.click()') # app.paste()") is None
    assert guard.refusal("for word in words:\n    print(word)\n" + CLICK) is None
    assert guard.refusal("def write():\n    app.type_text('one')\nwrite()") is None


@pytest.mark.parametrize("code", [CLICK, TYPE, "app.move((1, 2))", "box.type('sample')", "app.hotkey('ctrl', 'v')"])
def test_uncertainty_covers_additional_input_names(code):
    assert may_drive_input(code)
    assert not may_drive_input("computer.app('Notes').read()")


def test_a_deep_tree_cannot_raise_when_checking_individual_approval():
    code = "app.type_text(" + "+".join("x" for _ in range(2000)) + ")"
    guard = DriveInput()
    assert guard.refusal(code, individual=True)
    guard.dispatched(code)
    assert guard.refusal(CLICK)


@pytest.mark.parametrize("move", [
    "computer.move(10, 20)", "g.move_to((10, 20))",
    "g.move_and_observe((10, 20))", "app.scroll('down', at=(10, 20))",
])
def test_a_pointer_change_requires_a_new_view_before_clicking(move):
    guard = DriveInput()
    guard.dispatched(move)
    assert guard.refusal("g.release()") is None
    assert guard.refusal("computer.click(at=(10, 20))", individual=True)
    assert guard.refusal("app.click(at=(10, 20))")
    guard.observed()
    assert guard.refusal("computer.click(at=(10, 20))") is None


def test_a_segmented_drag_can_be_released_before_a_fresh_view_for_the_next_press():
    guard = DriveInput()
    drag = ("g = app.begin_drag((20, 30))", "g.move_to((65, 40))", "g.release()")
    for command in drag:
        assert guard.refusal(command) is None
        guard.dispatched(command)
    assert guard.refusal("g = app.begin_drag((31, 40))", individual=True)
    assert guard.refusal("app.drag((20, 30), (65, 40))")
    guard.observed()
    for command in drag:
        assert guard.refusal(command) is None
        guard.dispatched(command)


@pytest.mark.parametrize("focus", [
    CLICK, "box.focus()", "app.open_menu()", "computer.press_key('tab')", "app.hotkey('ctrl', 'l')",
])
def test_focus_change_blocks_typing_into_an_unchecked_receiver(focus):
    guard = DriveInput()
    guard.dispatched(focus)
    assert guard.refusal("computer.type_text('draft')", individual=True)
    assert guard.refusal("computer.paste('draft')")
    assert guard.refusal(TYPE) is None
    guard.observed()
    assert guard.refusal("computer.type_text('draft')") is None


def test_an_uncertain_result_requires_a_fresh_observation_for_any_new_input():
    guard = DriveInput()
    guard.dispatched(CLICK)
    guard.uncertain()
    for code in (CLICK, TYPE, "box.move(1, 1)", "app.paste('x')", "alias()"):
        assert "observe" in guard.refusal(code, individual=True).lower()
    assert guard.refusal("computer.app('Notes').read()") is None
    assert guard.refusal("computer.read()") is None
    assert guard.refusal(CLICK) is not None
    guard.observed()
    assert guard.refusal(CLICK) is None
