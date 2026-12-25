"""From the 0.9.9 live test: a true word about the brightness, a search in the
browser that was named, windows by their place, and no stop nobody asked for."""

import asyncio
from unittest.mock import AsyncMock

import pytest

from windolive import fast
from windolive.commands import parse_line
from windolive.fast import choices, speak
from windolive.fast.files import browser_search
from windolive.fast.matcher import clean
from windolive.fast.plan import closes_as_said, longer_name, named_browser

from test_fast_flow import play
from test_live_0910 import live


def folded(text):
    return clean(text).folded


# --------------------------------------------------------------- brightness


@pytest.mark.parametrize(
    "error", ["brightness_same: from 60, asked for 10, the screen says 60", "brightness_short: ..."]
)
def test_a_screen_that_did_not_move_is_not_called_unsupported(monkeypatch, error):
    async def script(pc):
        await pc.ask("نقصي السطوع إلى 10%")
        assert "ما تخلي ويندوز" not in pc.problems[-1] and "السطوع" in pc.problems[-1]

    play(monkeypatch, script, errors={'window brightness "10"': error})
    assert speak.why(error, "", True) != speak.why("brightness: no", "", True)


# ---------------------------------------------------- a browser said by name


def test_a_search_keeps_its_words_when_the_profile_is_asked_for(monkeypatch):
    line = 'open "Edge search الطقس في الرياض"'
    refused = "choose_profile: Microsoft Edge: Work | Home"

    async def script(pc):
        assert await pc.ask("ابحث في إيدج عن الطقس في الرياض") == [line]
        assert "Work" in pc.said[-1]
        assert await pc.ask("الثاني") == ['open "Microsoft Edge profile Home search الطقس في الرياض"']

    play(monkeypatch, script, errors={line: refused})


def test_a_saved_profile_is_used_for_a_search():
    lines = ('open "Edge search cats"', 'open "Downloads"')
    assert choices.with_saved(lines, {"edge": "Work"}) == ('open "Edge profile Work search cats"', lines[1])
    assert choices.with_saved(lines, {"chrome": "Work"}) == lines


def test_only_a_browser_is_searched_that_way():
    assert browser_search("Edge search a search") == ("Edge", "a search")
    assert browser_search("Chrome profile Work search x") == ("Chrome profile Work", "x")
    assert browser_search("Downloads search CV") is None
    assert speak.step('open "Edge search الطقس"', True) == "البحث عن «الطقس»"


def test_a_plain_link_does_not_go_to_another_browser(monkeypatch):
    async def script(pc):
        lines = await pc.ask("شوف لي في إيدج وش آخر الأخبار وقارن بينها", wait=20)
        assert lines == ['open "Edge link https://example.com"']

    built = play(
        monkeypatch,
        script,
        planner=['open "https://example.com"\ndone "ok"\n', 'open "Edge link https://example.com"\n', 'done "ok"\n'],
        decider="local",
    )
    assert "the user said Edge" in str(built[1])
    assert named_browser(folded("انقل من كروم إلى إيدج")) == ""


# ------------------------------------------------------------------ closing


def test_the_model_closes_what_the_user_said_without_a_question(monkeypatch):
    async def script(pc):
        lines = await pc.ask("سكر إيدج وبعدين شوف وش الباقي على الشاشة", wait=20)
        assert lines == ['window close "Edge"'] and not pc.confirms
        await pc.ask("شوف وش الباقي على الشاشة ورتبه", wait=20)
        assert len(pc.confirms) == 1, "nobody said to close Word"

    play(
        monkeypatch,
        script,
        planner=['window close "Edge"\n', 'done "ok"\n', 'window close "Word"\n', 'done "ok"\n'],
        decider="local",
    )


@pytest.mark.parametrize(
    "text, name, said",
    [
        ("قفلي متصفح إيدج", "Edge", True),
        ("سكر متصفح إيدج", "Microsoft Edge", True),
        ("سكر إيدج وافتح الوورد", "edge", True),
        ("لا تسكر إيدج", "Edge", False),
        ("هل أسكر إيدج؟", "Edge", False),
        ("سكر كروم", "Edge", False),
        ("لو كروم مفتوح سكره", "Chrome", False),
        ("سكر كروم", "", False),
    ],
)
def test_closing_as_said(text, name, said):
    assert closes_as_said(text, name) is said


# ----------------------------------------------------------------- windows


def test_claude_code_is_not_claude(monkeypatch):
    assert longer_name(folded("ارجع لكلاود كود"), "Claude") == "Claude Code"
    assert longer_name(folded("افتح كلاود"), "Claude") is None
    assert longer_name(folded("افتح كلاود كود"), "Claude Code") is None

    async def script(pc):
        assert await pc.ask("شوف وش صار في كلاود كود ولخصه", wait=20) == ['open "Claude Code"']

    play(monkeypatch, script, planner=['open "Claude"\n', 'open "Claude Code"\n', 'done "ok"\n'], decider="local")


@pytest.mark.parametrize("text", ["افتح نافذة ثانية", "سكر النافذة الثانية"])
def test_another_window_is_not_the_second_one(text):
    assert fast.plan(text, platform="windows")[0] is None and fast.attempt(text, platform="windows") is None


# --------------------------------------------------------------------- stop


def test_a_changed_request_replaces_the_job_in_one_step():
    async def go(s, agent, heard):
        s.current, s.stop, s.job = 3, AsyncMock(), None
        s.start = AsyncMock(return_value={"task_id": 4, "state": "active"})
        s.quick_task = None
        assert (await agent.tool_task("change", "افتح المتجر"))["ok"]
        assert "replaced" in s.stop.await_args.kwargs["why"] and s.stop.await_args.kwargs["notify"] is False
        assert s.start.await_args.args == ("افتح المتجر",)
        s.current = None
        s.stop.reset_mock()
        await agent.tool_task("change", "افتح التنزيلات")
        s.stop.assert_not_awaited()
        assert not (await agent.tool_task("change", " "))["ok"]

    live(go)


def test_a_stopped_job_says_who_stopped_it(monkeypatch, capsys):
    async def go(s, agent, heard):
        s.job = asyncio.create_task(asyncio.sleep(30))
        await agent.tool_task("stop")
        assert s.job.cancelled()
        await agent.tool_task("stop")  # nothing runs: nothing to log

    live(go)
    out = capsys.readouterr()
    assert (out.out + out.err).count("the voice assistant called stop") == 1


@pytest.mark.parametrize(
    "said, line",
    [
        (
            "انقل لي مجلد صور المعرض من سطح المكتب إلى مجلد التنزيلات",
            'window move_files "Desktop/صور المعرض > Downloads"',
        ),
        ("انقل مجلد صور المعرض من سطح المكتب إلى التنزيلات", 'window move_files "Desktop/صور المعرض > Downloads"'),
        ("انسخ ملف budget.xlsx من التنزيلات على سطح المكتب", 'window copy_files "Downloads/budget.xlsx > Desktop"'),
        ("move the folder Trip from Desktop to Downloads", 'window move_files "Desktop/Trip > Downloads"'),
    ],
)
def test_a_file_is_moved_by_its_name(said, line):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is not None and plan.lines == (line,)
    assert parse_line(line).verb == "window"


@pytest.mark.parametrize(
    "said",
    [
        "انقل الملف من التنزيلات إلى سطح المكتب",  # which one?
        "انقل صور المعرض إلى التنزيلات",  # from where?
        "انقل مجلد الصور من سطح المكتب إلى الفلاش",
        "انقل مجلد الصور من سطح المكتب إلى سطح المكتب",
    ],
)
def test_a_move_that_is_not_all_said_is_not_guessed(said):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is None or not any(" > " in x for x in plan.lines)


@pytest.mark.parametrize("said", ["وينه؟", "وين راح المجلد", "مش موجود", "ما لقيته", "where is it?"])
def test_where_is_it_after_a_move(said):
    moved = ('window move_files "Desktop/A > Downloads"',)
    assert fast.again(said, None, moved).lines == ("window show_moved",)
    assert fast.again(said, None, ("window minimize",)) is None


def test_a_move_that_was_done_already_is_said_so():
    from windolive.fast import speak

    line = 'window move_files "Desktop/صور المعرض > Downloads"'
    said = speak.failed(line, "files_same: it is there", "", True)
    assert "صور المعرض" in said and "موجود هناك من قبل" in said and "Desktop/" not in said


@pytest.mark.parametrize(
    "said, lines",
    [
        ("شغل البلوتوث", ("window bluetooth_on",)),
        ("طفي البلوتوث", ("window bluetooth_off",)),
        ("turn off bluetooth", ("window bluetooth_off",)),
        (
            "افتح الإعدادات وانتقل إلى البلوتوث وقم بتشغيله",
            ('open "bluetooth settings"', "wait 400", "window bluetooth_on"),
        ),
        ("افتح البلوتوث", ('open "bluetooth settings"',)),
        ("ممكن تكتمي الصوت؟", ("window mute",)),
        ("اكتم الصوت وبعدها رجعه", ("window mute", "wait 60", "wait 2000", "window unmute")),
        ("افتحي مفكرة جديدة", ('open "Notepad"', "wait 400", "press control+n")),
        ("صغري كل النوافذ إلا كروم", ("window desktop", 'window front "Chrome"')),
        ("minimize all windows except chrome", ("window desktop", 'window front "Chrome"')),
    ],
)
def test_the_third_round(said, lines):
    plan, why = fast.plan(said, platform="windows")
    assert plan is not None and plan.lines == lines, why


@pytest.mark.parametrize(
    "said",
    [
        "لا تطفي البلوتوث",
        "طفي البلوتوث بعد ساعة",
        "وصل السماعة بالبلوتوث",
        "طفي الواي فاي",
        "صغر كل النوافذ",
        "احذف كل الصور إلا هذي",
    ],
)
def test_what_stays_the_planners(said):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is None or not any("bluetooth" in x or "front" in x for x in plan.lines)


def test_the_one_that_stays_is_opened_when_it_was_closed():
    plan, _ = fast.plan("صغر كل النوافذ إلا كروم", platform="windows")
    assert plan.fallback and plan.fallback[0].startswith('open "Chrome')
