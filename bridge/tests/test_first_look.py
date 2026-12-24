"""The bridge's first look: the window a task is about, read before the first model call and given with the request
(first_look.py), so the model does not spend its first call on a read it would make anyway."""

import json
from types import SimpleNamespace

import pytest

from openskydive_bridge.first_look import choose_app, look_code, running_apps
from openskydive_bridge.preamble import with_preamble
from openskydive_bridge.restart import with_apps


def act(text):
    """A request as the session sends it in Act mode: the preamble names the request's language (#292)."""
    return with_preamble("act", text, text)

LISTING = "'Google Chrome for Testing' 1 window(s)\n'xdg-desktop-portal-gtk' 0 window(s)"


def test_the_listing_is_read_back_as_names_and_window_counts():
    assert running_apps(LISTING) == [("Google Chrome for Testing", 1, ()), ("xdg-desktop-portal-gtk", 0, ())]
    assert running_apps("'it\\'s' 2 window(s)\nnot a line\n'(more apps not shown)") == [("it's", 2, ())]


def test_the_listing_gives_each_app_s_other_names():
    listing = "'计算器' 1 window(s), also 'Calculator'\n'备忘录' 0 window(s), also 'Notes', 'Notes Helper'"
    assert running_apps(listing) == [("计算器", 1, ("Calculator",)), ("备忘录", 0, ("Notes", "Notes Helper"))]


def test_an_app_is_named_by_any_of_its_names_and_read_by_the_one_it_is_listed_under():
    apps = [("计算器", 1, ("Calculator",)), ("备忘录", 1, ("Notes",))]
    assert choose_app(apps, "Open Calculator and add 2") == "计算器"
    assert choose_app(apps, "在计算器里算 2+2") == "计算器"
    assert choose_app(apps, "Copy from Notes into 计算器") is None  # two apps named


def test_only_the_one_app_the_request_names_is_looked_at():
    apps = [("Calculator", 1), ("Google Chrome", 2), ("Notes", 1), ("Mail", 0)]
    assert choose_app(apps, "In Notes, add a line") == "Notes"
    assert choose_app(apps, "在Notes里加一行") == "Notes"  # no space next to Chinese
    assert choose_app(apps, "Open the notebook") is None  # a word inside another word names nothing
    assert choose_app(apps, "Write my notes in the mail") is None  # named as the name is written, not as a word
    assert choose_app(apps, "Copy from Notes into Calculator") is None  # two named: the model chooses
    assert choose_app(apps, "Reply in Mail") is None  # no window to read
    assert choose_app([("Mail", 1)], "打开计算器") is None  # the only window, but not what the request is about


def test_each_look_is_its_own_call():
    from openskydive_bridge.first_look import exchange

    (one, reply), (two, _) = exchange("c", "t", "x"), exchange("c", "t", "x")
    assert one["id"] != two["id"] and reply["tool_call_id"] == one["id"]
    assert one["id"].isalnum() and len(one["id"]) == 9  # the strictest providers' id rule (nine letters or digits)


def test_the_longest_name_a_request_names_is_the_app_it_means():
    apps = [("Google Chrome", 1), ("Google Chrome for Testing", 1)]
    assert choose_app(apps, "In the form in the Google Chrome for Testing window") == "Google Chrome for Testing"


def test_the_start_of_an_app_s_name_names_it_when_no_other_app_shares_it():
    apps = [("Google Chrome for Testing", 1), ("Safari浏览器", 1), ("计算器", 1), ("Microsoft Word", 1)]
    assert choose_app(apps, "In the form in the Google Chrome window, type Ada") == "Google Chrome for Testing"
    assert choose_app(apps, "用 Safari 打开 example.com") == "Safari浏览器"
    assert choose_app(apps, "Open Chrome") is None  # not the start of the name
    assert choose_app(apps, "Testing the form") is None
    assert choose_app(apps + [("Microsoft Edge", 1)], "In Microsoft, open the file") is None  # two apps start so
    assert choose_app(apps + [("Microsoft Edge", 1)], "In Microsoft Word, add a line") == "Microsoft Word"
    # The app whose whole name is said wins over one that only starts with it.
    assert choose_app([("Google Chrome", 1), ("Google Chrome for Testing", 1)], "In Google Chrome, reload") == "Google Chrome"


def test_vayun_itself_is_never_looked_at():
    assert choose_app([("Vayun", 1), ("Vayun Duplex", 1)], "show Vayun and Vayun Duplex") is None


def test_the_look_is_a_whole_tree_read_the_driver_shows_itself():
    assert look_code('Google "Chrome"') == 'app = computer.app("Google \\"Chrome\\"")\napp.read(view="tree", full=True)'
    assert "print" not in look_code("Notes")


@pytest.mark.parametrize("text, app", [("在计算器里算 12 乘 7", "Calculator"), ("计算器：12 乘 7", "Calculator"),
                                       ("In Notes, add a line", "Notes")])
async def test_the_look_names_the_app_from_the_user_s_own_words_in_any_language(text, app):
    """#292's preamble names the request's language and #291 may put a calculation hint first: the look takes the
    user's words from the authorizer (session.py), never from the request's text."""
    toolkit = Toolkit(listing="'Calculator' 1 window(s), also '计算器'\n'Notes' 1 window(s)")
    asked = []
    agent = agent_with(toolkit, [])
    hint = "Calculation hint: 12×7.\n\n"  # anything the session may put before the preamble
    await agent.run(hint + act(text), "c", lambda kind, data: None, authorizing(asked, words=text))
    assert asked == [(f"Read {app}", look_code(app))]


async def test_no_look_without_the_user_s_own_words():
    """A run with no words of the user's (a driven task, or an authorizer that carries none) takes no look."""
    for authorize in (authorizing([]), authorizing([], words="   ")):
        toolkit = Toolkit()
        agent = agent_with(toolkit, [])
        await agent.run(act("In Notes, add a line"), "c", lambda kind, data: None, authorize)
        assert toolkit.calls == [] and agent.given is None


class Toolkit:
    """The default agent's toolkit: what a computer_use call gives back, and the listing the bridge makes."""

    def __init__(self, read="Window 0: \"Form\", App: \"Google Chrome\".\nTree: full\n0 text field Name",
                 listing="'Google Chrome' 1 window(s)\n'Notes' 1 window(s)"):
        self.read, self.listing = read, listing
        self.calls = []
        self.connection = SimpleNamespace(call=self.connection_call)

    async def call(self, name, inputs):
        self.calls.append(inputs)
        return SimpleNamespace(success=True, data={"content": self.read}, error=None)

    async def connection_call(self, name, inputs):
        return SimpleNamespace(isError=False, content=[SimpleNamespace(type="text", text=self.listing)])


def agent_with(toolkit, sent, looks=True):
    from openskydive_bridge.real_agent import RealAgent

    class Agent:
        async def invoke(self, inputs):
            sent.append(inputs["query"])
            agent.read_when_asked = agent.ledger.current({("s", "google chrome")})
            agent.given = agent.took_first_look()  # what the agent's first-look rail gives at its first model call
            return {"output": "done"}

    agent = RealAgent({})
    agent._refresh_apps(toolkit)
    agent._agent = Agent()
    agent._offers_look = looks
    return agent


def authorizing(asked, refuse=None, words=""):
    """The run's authorizer: it asks about each call, and carries the user's own words (``asked_for``, session.py)."""
    async def authorize(title, code):
        asked.append((title, code))
        return refuse

    async def may_look(code):
        return None

    authorize.may_look = may_look
    authorize.asked_for = words
    return authorize


async def run_asked(agent, text, asked, refuse=None):
    """A run of ``text`` as the session starts one: the request with its preamble, the words on the authorizer."""
    return await agent.run(act(text), "c", lambda kind, data: None, authorizing(asked, refuse, text))


async def test_the_app_the_request_names_is_read_first_through_the_model_s_own_checks():
    toolkit, sent, asked = Toolkit(), [], []
    agent = agent_with(toolkit, sent)
    await run_asked(agent, "In the Google Chrome window, fill the form", asked)
    code = look_code("Google Chrome")
    assert asked == [("Read Google Chrome", code)]  # asked as the model's own call would be
    assert toolkit.calls == [{"title": "Read Google Chrome", "code": code}]
    # The request carries no window text: the look is given as the model's own call and its reply.
    assert sent == [with_apps(act("In the Google Chrome window, fill the form"), toolkit.listing)]
    call, reply = agent.given
    assert call["name"] == "computer_use" and json.loads(call["arguments"]) == {"title": "Read Google Chrome", "code": code}
    assert reply == {"tool_call_id": call["id"], "content": toolkit.read}
    assert agent.read_when_asked  # when the model is asked, the look's element numbers are its own, as for its own read
    assert agent.took_first_look() is None  # given once


async def test_no_look_when_the_request_names_no_app_or_the_agent_cannot_give_one():
    for request, looks in (("fill the form", True), ("In Google Chrome, fill the form", False)):
        toolkit, sent, asked = Toolkit(), [], []
        agent = agent_with(toolkit, sent, looks)
        await run_asked(agent, request, asked)
        assert (asked, toolkit.calls, agent.given) == ([], [], None)


async def test_a_refused_look_gives_nothing_and_a_failed_one_is_given_as_the_failure_it_was():
    toolkit, sent, asked = Toolkit(), [], []
    agent = agent_with(toolkit, sent)
    await run_asked(agent, "In Notes, add a line", asked, "Not run: Private mode shares only Calculator")
    assert asked and toolkit.calls == [] and agent.given is None

    toolkit = Toolkit()

    async def failing(name, inputs):
        toolkit.calls.append(inputs)
        return SimpleNamespace(success=False, data={"content": "ComputerUseError: no window"}, error="no window")

    toolkit.call = failing
    agent = agent_with(toolkit, [])
    await run_asked(agent, "In Notes, add a line", [])
    assert agent.given[1]["content"] == "ComputerUseError: no window"  # with the toolkit's notes, as its own read


async def test_a_look_that_read_nothing_is_not_given():
    toolkit = Toolkit(read="")
    agent = agent_with(toolkit, [])
    await run_asked(agent, "In Notes, add a line", [])
    assert toolkit.calls and agent.given is None  # an empty tool reply is refused by some providers


async def test_the_first_look_rail_puts_the_look_after_the_request_once():
    pytest.importorskip("openjiuwen")
    from openjiuwen.core.foundation.llm.schema.message import UserMessage

    from openskydive_bridge.first_look import exchange
    from openskydive_bridge.jiuwen_rails import FirstLookRail

    class Context:
        def __init__(self):
            self.messages = [UserMessage(content="In Notes, add a line")]

        def get_messages(self):
            return self.messages

        def set_messages(self, messages):
            self.messages = messages

    looks = [exchange(look_code("Notes"), "Read Notes", "Tree: full\n0 text area")]
    rail = FirstLookRail(lambda: looks.pop() if looks else None)
    await rail.before_model_call(SimpleNamespace(context=None))
    assert looks  # nothing to give it to: the look waits for the call that has a request
    ctx = SimpleNamespace(context=Context())
    await rail.before_model_call(ctx)
    await rail.before_model_call(ctx)
    user, call, reply = ctx.context.messages
    assert call.role == "assistant" and call.tool_calls[0].name == "computer_use"
    assert reply.role == "tool" and reply.tool_call_id == call.tool_calls[0].id and reply.content.endswith("text area")


@pytest.mark.parametrize("request_", ["Find the cheapest flight to Paris", "Signal me when the download finishes",
                                      "Numbers in column B look wrong", "Time to tidy up the desktop",
                                      "Done. Signal me later", "Please do this:\nNumbers in column B look wrong",
                                      "To do:\n- Signal me at noon", "Things I need to do today: buy milk",
                                      "Pages 3-5 of the PDF need a summary", "“Find the report,” she said",
                                      "(Find the file first)"])
def test_a_word_that_is_also_an_app_s_name_or_its_first_word_reads_no_app(request_):
    """A capitalised word starting a sentence, a line or a bullet is a word: no window of an app the request did not
    mean is read and sent to the model."""
    apps = [("Find My", 1, ()), ("Signal", 1, ()), ("Numbers", 1, ()), ("Time Machine", 1, ()), ("Things", 1, ()),
            ("Pages", 1, ())]
    assert choose_app(apps, request_) is None


@pytest.mark.parametrize("request_, app", [("Numbers: add a row", "Numbers"), ("Open Signal and reply", "Signal"),
                                           ("Notes, add a line", "Notes"), ("In Find My, where is my phone?", "Find My"),
                                           ("Open Telegram and reply", "Telegram Desktop")])
def test_an_app_named_at_a_sentence_start_or_inside_it_is_still_read(request_, app):
    apps = [("Find My", 1, ()), ("Signal", 1, ()), ("Numbers", 1, ()), ("Notes", 1, ()), ("Telegram Desktop", 1, ())]
    assert choose_app(apps, request_) == app
