"""From the second day of 0.9.8 on a real PC: a step nobody saw is not
"done successfully", the voice does not say so before the job has ended, and
jobs that took the model many steps are one line."""

import asyncio
from unittest.mock import AsyncMock

import pytest

from windolive import fast
from windolive.brain.loop import nobody_saw
from windolive.commands import Rejected, parse_line
from windolive.config import Config
from windolive.decide.local import LocalDecider
from windolive.elements import parse_table
from windolive.fast import files, speak, undo
from windolive.fast.matcher import clean
from windolive.live.agent import UNSEEN_NOTE, LiveAgent, LiveEvent
from windolive.safety.gate import SafetyGate
from windolive.server.session import Session

from brain_host import as_brain_host
from test_elements import payload
from test_fast_flow import play
from test_live import FakeLiveBackend


def folded(text):
    return clean(text).folded


# ------------------------------------------------------------ honest "done"


@pytest.mark.parametrize(
    "line, unseen",
    [
        ("press ctrl+r", True),
        ("press win+d", True),
        ("click 5 5", True),
        ('type "x"', True),
        ("press win", False),
        ("press volumeup", False),
        ("press win+printscreen", False),
        ('open "Word"', False),  # the client checks these itself
        ("window hide_icons", False),
    ],
)
def test_what_nobody_sees_unless_they_look(line, unseen):
    assert nobody_saw(parse_line(line, width=100, height=100)) is unseen


def test_a_shortcut_is_looked_at_and_still_not_called_done_on_the_models_word(monkeypatch):
    """Until 0.9.17 the second look of the model was enough. The approved rule
    since 0.9.18: no proof, so the person hears that it could not be checked."""

    async def script(pc):
        assert await pc.ask("سوي الشي الغريب في البرنامج", wait=20) == ["press ctrl+r", "press f9"]
        assert pc.s.unseen == {pc.s.tasks.recent(1)[0].id}

    built = play(
        monkeypatch,
        script,
        planner=['press ctrl+r\ndone "ok"\n', "press f9\nwait 100\n", 'done "the list is there"\n'],
        decider="local",
    )
    assert "Find on it the thing that proves" in str(built[1])


def test_a_model_that_never_looks_is_not_believed(monkeypatch):
    async def script(pc):
        await pc.ask("سوي الشي الغريب في البرنامج", wait=20)
        assert pc.s.unseen == {pc.s.tasks.recent(1)[0].id}

    play(
        monkeypatch,
        script,
        planner=['press ctrl+r\ndone "ok"\n', 'press f9\ndone "ok"\n'],
        decider="local",
    )


# ------------------------------------------------- the voice waits for the end


def live(go):
    async def run():
        s = Session(Config(provider="fake:scripted", decider="local", grounder=""), ws=AsyncMock())
        agent = LiveAgent(s, FakeLiveBackend(), None, None)
        agent.speak = True
        media = s.emit_media = AsyncMock()
        try:
            await go(s, agent, lambda: media.await_count)
        finally:
            await agent.close()

    asyncio.run(run())


VOICE = LiveEvent("audio_out", audio=b"\x01\x02" * 8)


def test_the_voice_speaks_once_while_a_job_runs():
    async def go(s, agent, heard):
        agent.working_on = 7
        await agent._on_event(VOICE)  # "on it"
        await agent._on_event(LiveEvent("turn_complete"))
        assert heard() == 1
        await agent._on_event(VOICE)  # "done!", and it is not
        await agent._on_event(LiveEvent("transcript_out", text="تم بنجاح"))
        assert heard() == 1 and agent.agent_text == ""
        await agent._on_event(LiveEvent("turn_complete"))
        # The user says something: it is answered, once.
        await agent._on_event(LiveEvent("activity", active=True))
        await agent._on_event(LiveEvent("activity", active=False))
        await agent._on_event(VOICE)
        assert heard() == 2
        await agent._on_event(LiveEvent("turn_complete"))
        await agent._on_event(VOICE)
        assert heard() == 2

    live(go)


def test_the_result_of_the_job_is_always_heard():
    async def go(s, agent, heard):
        t = s.tasks.add("x")
        s.unseen.add(t.id)
        agent.working_on, agent.hush = t.id, True
        agent.backend.send_text = AsyncMock()
        s.job = None
        await agent._watch_delegate(t.id)
        assert UNSEEN_NOTE in agent.backend.send_text.await_args.args[0]
        await agent._on_event(VOICE)
        assert heard() == 1 and agent.working_on is None

    live(go)


# ---------------------------------------------------------------- new lines


def test_the_new_lines_are_read():
    assert parse_line('window save_as "Desktop/خطة"').args == {"action": "save_as", "text": "Desktop/خطة"}
    for bad in ("window save_as", 'window save_as "Desktop"', 'window save_as "/x"'):
        assert isinstance(parse_line(bad), Rejected), bad
    assert parse_line("task done #12").args == {"op": "done", "id": 12}


@pytest.mark.parametrize(
    "text",
    [
        "احفظ رقم أحمد باسم أحمد في الجوال",
        "شيل ايقونة كروم من سطح المكتب",
        "نزل واتساب من متجر مايكروسوفت",
        "حدث كروم",
        "احفظ المستند باسم خطة",  # where?
        "احفظ المستند على سطح المكتب باسم a/b",
    ],
)
def test_what_is_not_surely_one_of_them_is_left_to_the_model(monkeypatch, text):
    as_brain_host(monkeypatch, "windows")
    assert fast.plan(text, platform="windows")[0] is None


def test_icons_go_and_come_back_as_it(monkeypatch):
    async def script(pc):
        assert await pc.ask("اخفي أيقونات سطح المكتب") == ["window hide_icons"]
        assert await pc.ask("أظهرها") == ["window show_icons"]
        assert await pc.ask("قم بإخفائها") == ["window hide_icons"]
        assert await pc.ask("تراجع") == ["window show_icons"]

    play(monkeypatch, script)


def test_the_screen_goes_down_after_it_went_up(monkeypatch):
    async def script(pc):
        assert await pc.ask("علي الشاشة") == ["window brighter"]
        assert await pc.ask("نزل الشاشة شوي") == ["window dimmer"]

    play(monkeypatch, script)


def test_words_for_what_did_not_work():
    assert speak.step('window save_as "Desktop/خطة"', True) == "حفظ الملف باسم «خطة»"
    assert "أيقونات" in speak.step("window hide_icons", True)
    assert undo.reverse(['window save_as "Desktop/x"']) is None  # it would delete the file


# ------------------------------------------------------- not what was asked


@pytest.mark.parametrize(
    "text, web",
    [
        ("افتح جوجل كروم", True),
        ("ابحث عن سعر الذهب", True),
        ("افتح موقع نون", True),
        ("رجع لي الأيقونات", False),
        ("احفظ المستند", False),
        ("افتح آخر إصدار", False),
    ],
)
def test_a_browser_is_for_the_web(text, web):
    assert files.about_the_web(folded(text)) is web


def test_only_the_store_is_the_store():
    assert files.in_store(folded("شوف كلاود في متجر مايكروسوفت"))
    assert files.in_store(folded("افتح المتجر"))
    assert not files.in_store(folded("ابحث عن متجر ملابس"))


def test_an_empty_browser_is_not_opened_for_something_else(monkeypatch):
    async def script(pc):
        assert await pc.ask("سوي الشي الغريب في البرنامج", wait=20) == []

    built = play(monkeypatch, script, planner=['open "Chrome"\n', 'done "x"\n'], decider="local")
    assert "did not ask for a browser" in str(built[1])


# --------------------------------------------------------- text in a document

PAGE = {"n": 1, "role": "document", "title": "Page 1 content", "x": 10, "y": 10, "w": 80, "h": 60}


@pytest.mark.parametrize(
    "line, change, platform, asks",
    [
        ('type #1 "سطر أول\\nسطر ثاني"', {}, "windows", False),
        ('type #1 "سطر أول\\nسطر ثاني\\n"', {}, "windows", True),  # a last Return
        ('type #1 "سطر أول\\nسطر ثاني"', {"role": "field"}, "windows", True),
        ('type #1 "سطر أول\\nسطر ثاني"', {"title": "Chat message"}, "windows", True),
        ('type #1 "سطر أول\\nسطر ثاني"', {"title": "Terminal"}, "windows", True),
        ('type #1 "سطر أول\\nسطر ثاني"', {}, "linux", True),
        ('type "سطر أول\\nسطر ثاني"', {}, "windows", True),
        ("press return", {}, "windows", True),
    ],
)
def test_lines_written_into_a_document_do_not_ask(monkeypatch, line, change, platform, asks):
    as_brain_host(monkeypatch, platform)
    table = parse_table(payload({**PAGE, **change}))
    cmd = parse_line(line, width=1000, height=1000, elements=table)
    gate = SafetyGate(LocalDecider(), platform=platform, ask_unknown_focus=False)
    gate.typed_line = "x" if line == "press return" else ""
    v = asyncio.run(gate.assess(cmd, None, "Task: اكتب نص في وورد"))
    assert (v.action == "confirm") is asks, v


def test_a_dangerous_text_is_still_refused(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    table = parse_table(payload(PAGE))
    cmd = parse_line('type #1 "a\\nformat c: /y"', width=1000, height=1000, elements=table)
    v = asyncio.run(SafetyGate(LocalDecider(), platform="windows").assess(cmd, None, "Task: x"))
    assert v.action == "deny", v


# ------------------------------- a pressed control that the screen answered


def _press_then_done(monkeypatch, screen_changes):
    import test_fast_flow as flow
    from test_instant import frame, send
    from test_numbers import button, ready

    real_ack = flow.ack

    async def ack(ws, c, **kw):
        await real_ack(ws, c, **kw)
        if screen_changes and c["line"] == "press #1":
            await ws.send(frame(seq=40, color="red", ts=9.0))  # the dialog is gone
            await send(ws, "media.frame.meta", seq=40, display=7)

    monkeypatch.setattr(flow, "ack", ack)
    ran = []

    async def script(pc):
        ready(pc, button("Don't save", 10))
        ran.extend(await pc.ask("اختر عدم الحفظ", wait=20))

    built = play(
        monkeypatch,
        script,
        planner=['press #1\ndone "chose not to save"\n', 'open "Paint"\n', 'done "ok"\n'],
        decider="local",
    )
    return ran, built


def test_a_pressed_button_the_screen_answered_needs_no_second_look(monkeypatch):
    """0.9.10, his marked request: after "Don't save" closed the program, the
    extra look let the weaker model open the program again."""
    ran, built = _press_then_done(monkeypatch, screen_changes=True)
    assert ran == ["press #1"], ran
    assert len(built) == 1, "one model turn: nothing was asked again"


def test_a_pressed_button_with_no_answer_on_screen_is_still_looked_at(monkeypatch):
    ran, built = _press_then_done(monkeypatch, screen_changes=False)
    assert len(built) >= 2 and "Find on it the thing that proves" in str(built[1])


# ------------------------------------------ the open windows, told to the model


def test_the_model_is_told_which_windows_are_open(monkeypatch):
    import test_fast_flow as flow
    from test_numbers import button, ready

    real_send = flow.send

    async def send(ws, kind, **data):
        if kind == "ax.result":
            data["open"] = [
                {"app": "Notepad", "title": "notes.txt"},
                {"app": "Chrome", "title": "x" * 300, "minimized": True},
                {"app": "", "title": "nameless"},
                "junk",
            ]
        await real_send(ws, kind, **data)

    monkeypatch.setattr(flow, "send", send)

    async def script(pc):
        ready(pc, button("Save", 10))
        await pc.ask("سوي الشي الغريب في البرنامج", wait=20)

    built = play(monkeypatch, script, planner='done "nothing to do"\n', decider="local")
    told = str(built[0])
    assert "Windows open now" in told and "Notepad: notes.txt" in told and "(minimized)" in told
    assert "x" * 49 not in told and "nameless" not in told


def test_open_windows_are_cut_to_size_and_junk_is_dropped():
    from windolive.elements import OPEN_MOST, open_text, open_windows

    assert open_windows(None) == [] and open_text([]) == ""
    many = open_windows([{"app": f"App{i}", "title": "t"} for i in range(40)])
    assert len(many) == OPEN_MOST
    assert open_windows([{"app": 5}, {"title": "no app"}, {"app": "  "}]) == []
    one = open_windows([{"app": "Paint", "title": "Paint"}])
    assert "Paint: Paint" not in open_text(one)  # a title that only repeats the name is not said twice
