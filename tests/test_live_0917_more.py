"""The rest of the 0.9.17 live test, and the points added to the approved
structure: a question instead of a guess, numbers from the page's text, the
calculator, a page nobody can read, and a voice that promises and sends
nothing."""

import json
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest
from fast_dialects import SHOULD_NOT
from test_fast_flow import play
from test_voice_path import answers, live, says

from windolive import fast
from windolive.fast import catalog, figures, speak
from windolive.live.base import LiveEvent
from windolive.server.broker import claimed


@pytest.mark.parametrize(
    "said, line",
    [
        ("تكبير الشاشة", "window maximize"),
        ("تكبير النافذة", "window maximize"),
        ("شاشة كاملة", "press f11"),
    ],
)
def test_make_it_bigger_is_the_window_and_only_full_screen_is_f11(said, line):
    plan, why = fast.plan(said, platform="windows", front_app="Chrome")
    assert plan is not None and line in plan.lines, why


# ------------------------------------------------------- "do you mean ...?"
def test_a_near_command_is_asked_about_done_after_a_yes_and_then_known(monkeypatch):
    async def script(pc):
        assert await pc.ask("أظهر سطح المكتب كامل") == []
        assert pc.said == ["تقصد «إظهار سطح المكتب»؟"]
        assert await pc.ask("نعم") == ["window desktop"]
        pc.later()
        assert await pc.ask("أظهر سطح المكتب كامل") == ["window desktop"]  # no question any more

    play(monkeypatch, script)


def test_a_no_does_nothing_and_teaches_nothing(monkeypatch):
    async def script(pc):
        await pc.ask("أظهر سطح المكتب كامل")
        assert await pc.ask("لا") == []
        assert "ما سويت شي" in pc.said[-1]
        assert pc.s.fast_phrases().items()["taught"] == []

    play(monkeypatch, script)


def test_a_confirmed_phrase_that_failed_is_not_kept(monkeypatch):
    async def script(pc):
        await pc.ask("أظهر سطح المكتب كامل")
        await pc.ask("نعم")
        assert pc.s.fast_phrases().items()["taught"] == []

    play(monkeypatch, script, errors={"window desktop": "window_unchanged"})


def test_another_request_instead_of_an_answer_is_a_new_request(monkeypatch):
    async def script(pc):
        await pc.ask("أظهر سطح المكتب كامل")
        assert await pc.ask("افتح التنزيلات") == ['open "Downloads"']
        assert pc.s.open_question is None

    play(monkeypatch, script)


def test_what_belongs_to_the_planner_is_not_asked_about():
    asked = [t for t in SHOULD_NOT if fast.nearest(t, False)]
    assert len(asked) <= 3, asked


def test_every_command_can_be_kept_by_its_example():
    for a in catalog.ACTIONS:
        plan, why = fast.plan(a.said(True), platform="windows", front_app="Chrome")
        assert plan is not None and (plan.lines, plan.scroll) == (a.lines, a.scroll), (a.id, a.said(True), why)


def test_open_with_nothing_to_open_is_asked_once_and_the_answer_completes_it(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح") == []
        assert pc.said == ["وش أفتح لك؟"]
        assert await pc.ask("التنزيلات") == ['open "Downloads"']

    play(monkeypatch, script)


@pytest.mark.parametrize(
    "said, lacks",
    [("افتح", "open"), ("اكتب", "write"), ("سو بحث", None), ("ابحث", None), ("أرسل", None), ("افتح كروم", None)],
)
def test_only_open_and_write_alone_are_unclear(said, lacks):
    assert fast.lacks_object(said) == lacks


# ------------------------------------------------- numbers from the page text
def test_numbers_are_compared_as_values():
    known = figures.numbers("السعر 1,250.00 ر.س، الإقلاع 07:45")
    assert figures.unread("السعر ١٢٥٠ والإقلاع 7:45", known) == []
    assert figures.unread("السعر 1520", known) == ["1520"]


PAGE = [
    dict(role="document", title="رحلات", x=0, y=100, w=900, h=600),
    dict(role="text", title="السعر 1,250 ريال", page="رحلات", x=10, y=120, w=200, h=20),
]


def on_page(pc, app="Google Chrome", screen=PAGE):
    pc.s.state["frontmost_app"] = app
    table = SimpleNamespace(elements={i: dict(e) for i, e in enumerate(screen, 1)})
    return table


def brain_on(pc, said, app="Google Chrome", screen=PAGE):
    table = on_page(pc, app, screen)
    b = pc.s.brain(planning=True)
    b._planned, b.task = True, said
    b.elements = SimpleNamespace(latest=table)
    return b, table


def line(text):
    from windolive.commands import parse_line

    return parse_line(text)


def test_a_number_that_no_page_holds_is_read_again_once(monkeypatch):
    async def script(pc):
        b, table = brain_on(pc, "كم سعر التذكرة")
        await b._looked(table)
        assert b._better_way(line('say "السعر 1250 ريال"')) is None
        assert "1520" in b._better_way(line('say "السعر 1520 ريال"'))
        assert b._better_way(line('say "السعر 1520 ريال"')) is None  # said once, never a loop

    play(monkeypatch, script, planner="done")


def test_the_price_is_checked_where_it_is_written_down_too(monkeypatch):
    async def script(pc):
        b, table = brain_on(pc, "اكتب سعر التذكرة في المفكرة")
        await b._looked(table)
        pc.s.state["frontmost_app"] = "Notepad"
        assert "1520" in b._other_numbers(line('type "السعر 1520"'))

    play(monkeypatch, script, planner="done")


def test_without_a_page_no_number_is_questioned(monkeypatch):
    async def script(pc):
        b, _ = brain_on(pc, "كم 25 ضرب 4", app="Notepad")
        assert b._other_numbers(line('say "الناتج 100"')) is None

    play(monkeypatch, script, planner="done")


# ------------------------------------------------------ a page nobody can read
def test_a_page_with_no_text_is_worked_from_the_screen_and_said_once(monkeypatch):
    async def script(pc):
        told = []

        async def emit(kind, **d):
            told.append((kind, d.get("text")))

        b, table = brain_on(pc, "احجز لي رحلة", screen=[dict(role="button", title="Back", x=0, y=0, w=9, h=9)])
        monkeypatch.setattr(pc.s, "emit", emit)
        await b._looked(table)
        assert told == [], "it may still be loading"
        await b._looked(table)
        await b._looked(table)
        assert [k for k, _ in told] == ["say"] and "الشاشة" in told[0][1]
        assert sum("screenshot" in f for f in b.feedback) == 1

    play(monkeypatch, script, planner="done")


# ---------------------------------------------------------------- calculator
def test_a_list_number_is_not_a_calculator_digit(monkeypatch):
    async def script(pc):
        keys = [dict(role="button", title="Memory add", x=0, y=0, w=9, h=9)]
        b, _ = brain_on(pc, "احسب 25 ضرب 4", app="Calculator", screen=keys)
        press = SimpleNamespace(verb="el_press", args={"el": keys[0], "n": 1}, raw="press #1", as_written="press #1")
        assert "type" in b._better_way(press)
        assert b._better_way(press) is None or "type" not in b._better_way(press)

    play(monkeypatch, script, planner="done")


# ---------------------------------------------------------- words for errors
def test_windows_own_open_error_is_said_in_words():
    said = speak.failed('open "WhatsApp"', "open: Windows could not open it (code 31)", "", True)
    assert "ويندوز ما قدر يفتحه" in said and "31" not in said


@pytest.mark.parametrize(
    "said, kind",
    [
        ("أجهزه لك", "busy"),
        ("أنا جالس أبحث لك", "busy"),
        ("I'm searching for it", "busy"),
        ("لحظة", None),
        ("أهلا، كيف أقدر أساعدك؟", None),
        ("تم الحفظ", "save"),
    ],
)
def test_a_promise_is_a_claim_too(said, kind):
    assert claimed(said) == kind


def test_the_planner_knows_the_users_clock(monkeypatch):
    async def script(pc):
        await pc.ask("احجز لي موعد مع الدكتور بكرة")

    built = play(monkeypatch, script, planner='done "تم"')
    assert "The user's clock now:" in json.dumps(built, default=str)


# ------------------------------------------ a job that was heard and not sent
def nudged(said, answer):
    out = []

    async def go(agent, sent):
        agent.smart = True
        agent._until_quiet = AsyncMock()
        await says(agent, said)
        await answers(agent, answer)
        await agent._on_event(LiveEvent("turn_complete"))
        assert sent == [], "the code never runs such words by itself"
        out.extend(c.args[0] for c in agent.backend.send_text.await_args_list if said in c.args[0])

    live(go)
    return len(out)


def test_a_job_the_voice_only_talked_about_is_handed_back_to_it_once():
    assert nudged("اكتب تقرير عن السوق في الوورد", "أهلا") == 1


@pytest.mark.parametrize(
    "said, answer",
    [
        ("كيف حالك اليوم", "بخير"),
        ("افتح ملف المشروع", "أي مشروع تقصد؟"),
        ("لا تفتح ملف المشروع", "تمام"),
    ],
)
def test_talk_and_an_open_question_are_left_alone(said, answer):
    assert nudged(said, answer) == 0
