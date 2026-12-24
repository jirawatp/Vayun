"""Acting while the person still speaks: what may run early, and how the rest of the sentence arrives."""

import asyncio

import pytest

from openskydive_bridge.early_speech import FINISHED, PAUSE_S, SPEAKING, SpokenSoFar, early_start, enters_number, is_final
from openskydive_bridge.live_voice import enough_to_start


def run(coro):
    return asyncio.run(asyncio.wait_for(coro, 5))


@pytest.mark.parametrize(("title", "code"), [
    ("Open Calculator", 'app = computer.app("Calculator")\nobs = app.read(view="tree", full=True)\nprint(obs.text[:2000])'),
    ("List the apps", "print(computer.list_apps())"),
    ("Scroll down", "computer.app(3).scroll('down')"),
    ("Select Berlin", "computer.app(3).element(9).click()"),
    ("Type the sum", 'computer.app("Calculator").type_text("129312+1231")'),
    ("Press equals", 'computer.app("Calculator").press_key("=")'),
    ("打开火车时刻", "computer.app(3).click(4)"),
    ("Write the title", 'computer.app(3).type_text("Return the book, then enter 5")'),
    ("Type the sum", 'app = computer.app("Calculator")\ntext = "129312+1231"\napp.type_text(text)'),
    ("Next field", 'computer.app(3).press_key("Tab")'),
    ("Press the digits", 'app = computer.app(3)\nfor digit in "129":\n    app.press_key(digit)'),
])
def test_any_step_that_can_be_corrected_runs_while_the_person_speaks(title, code):
    assert not is_final(title, code, "")


@pytest.mark.parametrize(("title", "code"), [
    ("Submit the form", "computer.app(3).click(9)"),
    ("Send the mail", "computer.app(3).click(9)"),
    ("Delete the draft", "computer.app(3).click(9)"),
    ("Pay now", "computer.app(3).click(9)"),
    ("删除草稿", "computer.app(3).click(9)"),
    ("Write the message", 'computer.app(3).press_key("Return")'),
    ("Write the message", "computer.app(3).press_key('cmd+Enter')"),
    ("Write the message", 'computer.app(3).type_text("hello\\n")'),
    ("Write the message", 'computer.app(3).press_key("KP_Enter")'),
    ("Write the message", 'computer.app(3).type_text("hi :) there\\n")'),
    ("Write the message", 'computer.app(3).type_text("""hi\nthere""")'),
    ("Write the message", 'computer.app(3).type_text("hi\\r")'),
    ("Write the message", 'key = "Return"\ncomputer.app(3).press_key(key)'),
    ("Write the message", 'computer.app(3).element(4).perform_action("AXConfirm")'),
    ("Write the message", 'press = computer.app(3).press_key\npress("Return")'),
    ("Write the message", 'getattr(computer.app(3), "press_key")("Return")'),
    ("Write the message", 'computer.app(3).type_text("hi" + chr(10))'),
    ("Write the message", 'computer.app(3).type_text(f"hi{chr(10)}")'),
    ("Write the message", 'computer.app(3).paste("hello\\n")'),
    ("Write the message", "computer.app(3).type_text("),  # code that cannot be read
])
def test_a_final_step_waits_until_the_person_has_finished(title, code):
    assert is_final(title, code, "")


@pytest.mark.parametrize(("text", "is_enough"), [
    ("Open", False), ("Open Calculator", False), ("Open Calculator and", True), ("I need to", True),
    ("wait a moment", False), ("stop", False), ("", False), ("uh uh uh", False),
    ("打开", False), ("打开计算器", True), ("停一下", False), ("嗯嗯嗯嗯", False),
    ("wait wait wait", False), ("打开 Calculator", True), ("打 Calculator", False),
])
def test_a_task_starts_early_only_on_words_that_are_no_command_and_no_filler(text, is_enough):
    assert enough_to_start(text) is is_enough


def test_the_listener_gets_five_new_words_at_once_and_then_the_whole_sentence():
    async def go():
        speech = SpokenSoFar("Open Calculator and")
        waiting = asyncio.create_task(speech.more())
        for words in ("Open Calculator and calculate", "Open Calculator and calculate one"):
            speech.hear(words)
            await asyncio.sleep(0.02)
        early = waiting.done()
        speech.hear("Open Calculator and calculate one hundred plus two")
        first = await asyncio.wait_for(waiting, 0.1)
        last = asyncio.create_task(speech.more())
        await asyncio.sleep(0)
        taken = speech.finish("Open Calculator, and calculate 100.")
        return early, first, await last, taken, speech.open

    early, first, last, taken, still_open = run(go())
    assert not early
    assert first == SPEAKING.format(words="Open Calculator and calculate one hundred plus two")
    assert last == FINISHED.format(words="Open Calculator, and calculate 100.")
    assert taken and not still_open


def test_one_new_word_is_given_once_the_person_pauses():
    async def go():
        speech = SpokenSoFar("Open Calculator and")
        waiting = asyncio.create_task(speech.more())
        speech.hear("Open Calculator and add")
        await asyncio.sleep(PAUSE_S / 2)
        early = waiting.done()
        return early, await asyncio.wait_for(waiting, PAUSE_S)

    early, said = run(go())
    assert not early and "and add" in said


def test_a_word_from_before_the_pause_is_given_at_once():
    async def go():
        speech = SpokenSoFar("Open Calculator and")
        speech.hear("Open Calculator and add")
        await asyncio.sleep(PAUSE_S + 0.05)
        return await asyncio.wait_for(speech.more(), 0.1)

    assert "and add" in run(go())


def test_chinese_is_counted_in_characters():
    async def go():
        speech = SpokenSoFar("打开计算器")
        waiting = asyncio.create_task(speech.more())
        speech.hear("打开计算器然后计算一")
        return await asyncio.wait_for(waiting, 0.1)

    assert "然后计算" in run(go())


def test_the_same_words_again_do_not_wake_the_listener():
    async def go():
        speech = SpokenSoFar("Open Calculator and")
        await speech.more()  # the pause after the first words
        waiting = asyncio.create_task(speech.more())
        speech.hear("Open Calculator and")
        speech.hear("  open calculator AND ")
        await asyncio.sleep(PAUSE_S + 0.05)
        done = waiting.done()
        waiting.cancel()
        return done

    assert run(go()) is False


def test_a_sentence_finished_with_nobody_listening_is_left_to_the_steering_queue():
    async def go():
        speech = SpokenSoFar("Open Calculator and")
        return speech.finish("Open Calculator, and add 5."), speech.open

    assert run(go()) == (False, False)


def test_nothing_is_heard_after_the_end():
    async def go():
        speech = SpokenSoFar("a b c")
        speech.finish("a b c d")
        speech.hear("something else entirely")
        return speech.words

    assert run(go()) == "a b c d"


async def test_a_pause_after_the_first_words_alone_is_worth_a_decision_once():
    speech = SpokenSoFar("OPEN CALCULATOR AND")
    began = asyncio.get_running_loop().time()
    assert await asyncio.wait_for(speech.more(), PAUSE_S + 0.5) == SPEAKING.format(words="OPEN CALCULATOR AND")
    assert asyncio.get_running_loop().time() - began >= PAUSE_S - 0.05
    waiting = asyncio.create_task(speech.more())
    await asyncio.sleep(PAUSE_S + 0.1)
    assert not waiting.done()  # told once: now it takes new words
    speech.finish("OPEN CALCULATOR AND DICTIONARY")
    assert await waiting == FINISHED.format(words="OPEN CALCULATOR AND DICTIONARY")


@pytest.mark.parametrize(("title", "code", "enters"), [
    ("Type 1; Type 6; Type 2", "app.element(18).click()", True), ("1; 2; Add", "app.element(18).click()", True),
    ("Enter the amount", 'app.element(3).type_text("129")', True), ("键入1", "app.element(18).click()", True),
    ("Open Newsletters 3", "app.element(34).click()", False), ("Open Calculator", 'computer.app("Calculator")', False),
    ("Type the name", 'app.element(3).type_text("Nora")', False),
    ("Type it", 'n = "129"\napp.type_text(n)', True), ("Type it", 'app.type_text(\n    "129")', True),
    ("Type it", 'app.paste("129")', True),
    ("Press a key", 'app.press_key("7")', True), ("Press keys", 'for key in "12":\n    app.press_key(key)', True),
    ("Go down", 'app.press_key("Down")', False),
    ("Open Mail", 'computer.app("1Mail").element(3).click()', False)])
def test_which_steps_enter_a_number(title, code, enters):
    assert enters_number(title, code, "") is enters


@pytest.mark.parametrize(("env", "on"), [
    ({}, False), ({"VAYUN_EARLY_START": ""}, False), ({"VAYUN_EARLY_START": "0"}, False),
    ({"VAYUN_EARLY_START": "1"}, True), ({"VAYUN_EARLY_START": " 1 "}, True),
    ({"VAYUN_EARLY_START": "1", "VAYUN_BRAIN": "qwen-omni"}, False)])  # that brain has no listen tool
def test_when_a_task_may_start_early(env, on):
    assert early_start(env) is on


async def test_a_listener_that_has_its_words_takes_no_more():
    speech = SpokenSoFar("Open Calculator and")
    await speech.more()
    assert speech.finish("Open Calculator, and add 5.") is False


@pytest.mark.parametrize(("told", "whole", "adds"), [
    ("IN THE MAIL WINDOW", "In the mail window, open the Newsletters label, then archive all the newsletters.", True),
    ("OPEN CALCULATOR AND CALCULATE", "Open Calculator, and calculate 129312 plus 1231, no, 1232.", False),
    ("OPEN CALCULATOR", "Open Calculator, no, Dictionary.", False),
    ("DON'T OPEN", "Don't open Calculator.", True),
    ("ARCHIVE THE NEWSLETTERS", "Archive the newsletters except Garden Notes", False),
    ("打开计算器", "打开计算器，不，打开词典", False), ("打开计算器", "打开计算器，算了", False),
    ("打开计算器", "打开计算器，算一加一", True), ("OPEN CALC", "Open Calculator and Notes.", True),
    ("OPEN NEWSLETTERS", "Open Newsletters, don\u2019t.", False), ("OPEN MAIL", "Open Mail, hold on, the inbox.", False),
    ("OPEN MAIL", "Open Mail, I meant Notes.", False), ("OPEN MAIL", "Open Mail, make that Notes.", False),
    ("OPEN MAIL", "Open Mail, oh forget it.", False), ("OPEN MAIL BUT", "Open Mail, no, Notes.", False),
    ("OFF NADIR MAIL", "Öffne die Mail, nein, den Kalender.", False), ("OPEN THE MALE", "Open the mail and read it.", False),
    ("", "Open Mail.", False), ("OPEN MAIL AND NOTES", "Open Mail", False),
    ("OPEN MAIL AND DO", "Open Mail and don't send it", False), ("I CAN", "I can't", False),
    ("OPEN MAIL", "Open Mail, oops.", False), ("OPEN MAIL", "Open Mail, ignore that.", False),
    ("OPEN MAIL", "Open Mail or Calendar.", False), ("ÖFFNE DIE MAIL", "Öffne die Mail, nein, den Kalender.", False),
    ("打开邮件", "打开邮件，没有", False), ("OPEN MAIL", "Open Mail and print the recent document I want.", True),
    ("OPEN MAIL", "Open Mail, it isn't that.", False), ("OPEN MAIL", "Open Mail, dont.", False),
])
def test_the_rest_of_a_sentence_only_adds_unless_it_takes_something_back(told, whole, adds):
    assert SpokenSoFar(told).only_adds(whole) is adds
