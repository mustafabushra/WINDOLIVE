"""A fixed command in any wording or language: the model names the command,
the code decides whether it runs, is asked about, or is not that command."""

import asyncio

import pytest

from test_fast_flow import play
from windolive import fast
from windolive.commands import Command, LineParser, parse_line
from windolive.fast import catalog
from windolive.live.agent import LINK_PROMPT, SMART_TOOLS, TOOLS, LiveAgent
from windolive.live.memory import Memory

SPANISH = "muéstrame el escritorio"  # a wording the catalogue does not have
ODD = "ابغى الشاشة فاضية قدامي"


async def voice(pc, text, command=None, sure=True, wait=True):
    """A request as the voice sends it: the lines it ran."""
    start, linked = len(pc.lines), (command, sure) if command else None
    task = asyncio.ensure_future(pc.s.ask(text, linked=linked))
    out = await task
    if wait and "task_id" in out:
        reader = asyncio.ensure_future(_serve(pc))
        await asyncio.wait_for(asyncio.shield(pc.s.job), 5)
        reader.cancel()
        await asyncio.gather(reader, return_exceptions=True)
    return pc.lines[start:], out


async def _serve(pc):
    import json

    from test_instant import ack, send

    while True:
        event = json.loads(await pc.ws.recv())
        if event["type"] == "computer.commands":
            for c in event["data"]["cmds"]:
                pc.lines.append(c["line"])
                await ack(pc.ws, c, ok=True)
        elif event["type"] == "ax.query":
            await send(pc.ws, "ax.result", query_id=event["data"]["query_id"], elements=[])
        elif event["type"] == "say":
            pc.said.append(event["data"]["text"])


# ------------------------------------------------------------ what comes of a link


@pytest.mark.parametrize(
    "text, command, sure, id, how",
    [
        (SPANISH, "desktop", True, "desktop", fast.RUN),
        (ODD, "desktop", True, "desktop", fast.RUN),
        (SPANISH, "desktop", False, "desktop", fast.ASK),
        ("المكتب", "desktop", True, "desktop", fast.ASK),  # one word is never enough
        ("لا توريني سطح المكتب", "desktop", True, "desktop", fast.ASK),
        ("كيف اطلع لسطح المكتب؟", "desktop", True, "desktop", fast.ASK),
        (SPANISH, "make_coffee", True, None, None),
        (SPANISH, "", True, None, None),
        ("افتح لي آخر لقطة شاشة", "screenshot", True, None, None),  # one that exists
        ("open the latest screenshot", "screenshot", True, None, None),
        ("abre otra pestaña", "new_tab", True, None, None),  # no browser in front
        ("سكر نافذة البلندر", "close_window", True, None, None),  # it has a name
    ],
)
def test_the_code_decides_what_comes_of_a_link(text, command, sure, id, how):
    action, got = fast.link(text, command, sure)
    assert (action.id if action else None) == id
    assert got == how if id else isinstance(got, str) and got


def test_a_browser_command_needs_a_browser_in_front():
    action, how = fast.link("abre otra pestaña", "new_tab", True, app_is_browser=True)
    assert action.id == "new_tab" and how == fast.RUN


def test_several_jobs_are_never_one_command():
    action, how = fast.link("خذ لقطة شاشة وبعدين افتح المفكرة", "screenshot", True)
    assert action.id == "screenshot" and how == fast.PART


def test_the_menu_has_each_command_once_with_examples():
    lines = catalog.menu().splitlines()
    assert [l.partition(":")[0] for l in lines] == [a.id for a in catalog.ACTIONS]
    assert all(l.partition(": ")[2] for l in lines)
    assert not any(l.startswith("scroll_") for l in catalog.menu(scrolls=False).splitlines())


# ------------------------------------------------------------ the voice


def test_the_voice_links_a_wording_the_catalogue_does_not_have(monkeypatch):
    async def script(pc):
        lines, _ = await voice(pc, SPANISH, "desktop")
        assert lines == ["window desktop"]
        assert not pc.s.fast_phrases().meaning(fast.key_of(SPANISH))
        # The model's word taught nothing: without a link it is unknown again.
        assert fast.match(SPANISH, platform="windows", phrases=pc.s.fast_phrases())[0] is None

    play(monkeypatch, script)


def test_the_same_command_in_other_words_is_not_run_twice(monkeypatch):
    async def script(pc):
        await voice(pc, SPANISH, "desktop")
        lines, out = await voice(pc, ODD, "desktop")
        assert lines == [] and out.get("again")

    play(monkeypatch, script)


@pytest.mark.parametrize("answer, ran", [("أيوه", ["window desktop"]), ("لا", [])])
def test_not_sure_asks_and_only_a_yes_runs(monkeypatch, answer, ran):
    async def script(pc):
        lines, out = await voice(pc, "المكتب", "desktop")
        assert lines == []
        q = pc.s.open_question
        assert "تقصد" in q.question and "سطح المكتب" in q.question
        assert (q.request, q.waits, q.about) == ("المكتب", "yes", "desktop")
        assert out["task_id"] in pc.s.asked
        lines, _ = await voice(pc, answer)
        assert lines == ran
        assert pc.s.open_question is None

    play(monkeypatch, script)


def test_after_a_no_the_same_words_are_not_asked_about_again(monkeypatch):
    async def script(pc):
        await voice(pc, "المكتب", "desktop")
        await voice(pc, "لا")
        await asyncio.sleep(0.05)
        assert pc.s.linked("المكتب", "desktop", True)[0] is None

    play(monkeypatch, script)


def test_a_new_request_after_the_question_is_a_new_request(monkeypatch):
    async def script(pc):
        await voice(pc, "المكتب", "desktop")
        lines, _ = await voice(pc, "افتح التنزيلات")
        assert lines == ['open "Downloads"']
        lines, _ = await voice(pc, "المكتب", "desktop")
        assert lines == []

    play(monkeypatch, script)


def test_the_words_the_code_knows_beat_the_models_link(monkeypatch):
    async def script(pc):
        lines, _ = await voice(pc, "افتح التنزيلات", "desktop")
        assert lines == ['open "Downloads"']

    play(monkeypatch, script)


def test_the_voice_tool_passes_the_link_on(tmp_path):
    asked = []

    class S:
        job = None

        class clock:
            now = staticmethod(lambda: 1.0)

        async def ask(self, text, linked=None, **more):
            asked.append(linked)
            return {"say": "x"}

    a = LiveAgent.__new__(LiveAgent)
    a.s, a.smart, a.tasks, a.memory = S(), True, set(), Memory.in_data_dir(tmp_path)

    async def go():
        await a.tool_task("delegate", "one two", command="desktop", sure=True)
        await a.tool_task("delegate", "three four", command="desktop")
        await a.tool_task("delegate", "five six", command="desktop", sure="true")
        await a.tool_task("delegate", "seven eight", command="the user's words")
        await a.tool_task("delegate", "nine ten")

    asyncio.run(go())
    assert asked == [("desktop", True), ("desktop", False), ("desktop", False), None, None]


def test_only_the_voice_that_has_the_list_can_name_a_command():
    of = lambda tools: next(t for t in tools if t.name == "task").parameters["properties"]  # noqa: E731
    assert {"command", "sure"} <= set(of(SMART_TOOLS)) and not {"command", "sure"} & set(of(TOOLS))
    assert "command" in LINK_PROMPT


# ------------------------------------------------------------ the planner


def test_only_a_planner_with_the_list_can_write_these_lines():
    assert parse_line("command desktop") is None
    p = parse_line("command desktop", menu=True)
    assert isinstance(p, Command) and p.args == {"id": "desktop"}
    assert parse_line("command the window to close", menu=True) is None  # prose
    got = LineParser(width=100, height=100, menu=True).feed("suggest desktop\n")
    assert [c.verb for c in got] == ["suggest"]


def test_the_planner_runs_a_command_by_name(monkeypatch):
    async def script(pc):
        assert await pc.ask(SPANISH) == ["window desktop"]
        await asyncio.sleep(0.05)
        assert not pc.s.fast_phrases().meaning(fast.key_of(SPANISH))

    built = play(monkeypatch, script, planner="command desktop\ndone shown\n")
    assert "suggest ID" in built[0][0].content and "desktop:" in built[0][0].content


def test_the_planner_suggests_and_nothing_runs_before_a_yes(monkeypatch):
    async def script(pc):
        assert await pc.ask(SPANISH) == []
        assert len(pc.said) == 1 and "?" in pc.said[0]
        assert await pc.ask("yes") == ["window desktop"]

    built = play(monkeypatch, script, planner="suggest desktop\npress win+d\ndone\n")
    assert len(built) == 1


def test_a_link_the_code_refuses_goes_back_to_the_planner(monkeypatch):
    async def script(pc):
        assert await pc.ask(SPANISH) == ["window desktop"]

    built = play(monkeypatch, script, planner=["command make_coffee\n", "window desktop\ndone\n", "done\n"])
    assert "no command with that id" in str(built[1])


def test_a_linked_setting_is_what_the_user_asked_for(monkeypatch):
    async def script(pc):
        assert await pc.ask("sube el volumen un poco") == ["press volumeup"] * 5

    play(monkeypatch, script, planner="command volume_up\ndone\n")
