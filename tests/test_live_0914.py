"""What the owner's test of 0.9.14 on a laptop showed (24 Dec 2026): each
finding as the request that was said, with invented names."""

from __future__ import annotations

import pytest
from test_fast_flow import play

from windolive import fast


def lines(text: str) -> tuple[str, ...] | None:
    plan, _ = fast.plan(text, platform="windows", phrases=None, front_app=None, last=None)
    return plan.lines if plan else None


@pytest.mark.parametrize(
    "said, line",
    [
        # Windows calls a folder nobody named "مجلد جديد": it is a name.
        ("احذف مجلد جديد", 'window delete_files "Files/مجلد جديد"'),
        ("امسح مجلد جديد من سطح المكتب", 'window delete_files "Desktop/مجلد جديد"'),
        ("افتح مجلد مجلد جديد", 'open "Files/مجلد جديد"'),
        ("افتح مجلد جديد", 'open "Files/مجلد جديد"'),
    ],
)
def test_the_folder_windows_named_itself_is_asked_for_by_that_name(said, line):
    assert lines(said) == (line,)


def test_only_the_name_that_was_said_is_deleted_and_only_once(monkeypatch):
    """The job that deleted a folder nobody named: the model repeated the
    delete that had worked, then wrote one for another folder, and the user's
    yes to the question let it through."""
    first = 'window delete_files "Desktop/الرحلة"'
    other = 'window delete_files "Desktop/البرنامج الجديد"'

    async def script(pc):
        ran = await pc.ask("ابغاك تشوف لي مجلد الرحلة اللي سويته امس وتحذفه لاني ما ابغاه خلاص", wait=20)
        assert ran == [first], ran
        assert len(pc.confirms) == 1, pc.confirms

    built = play(
        monkeypatch, script, planner=[f"{first}\n", f"{first}\n", f"{other}\n", 'done "تم"\n'], decider="local"
    )
    told = str(built)
    assert "is already in the Recycle Bin" in told
    assert 'the user did not say \\"البرنامج الجديد\\"' in told or 'the user did not say "البرنامج الجديد"' in told


def test_a_name_with_its_ending_or_article_is_the_name_that_was_said(monkeypatch):
    line = 'window delete_files "Desktop/التقرير.docx"'

    async def script(pc):
        ran = await pc.ask("لو سمحت شوف ملف تقرير اللي على سطح المكتب واحذفه لي ما عاد احتاجه", wait=20)
        assert ran == [line], ran

    play(monkeypatch, script, planner=[f"{line}\n", 'done "تم"\n'], decider="local")


# --- the voice model answered a command itself ----------------------------------------
def _voice(events, *, running=False):
    """Feed the voice agent these events; returns (delegated texts, notes it was sent)."""
    import asyncio
    from unittest.mock import AsyncMock

    from windolive.config import Config
    from windolive.live.agent import LiveAgent
    from windolive.live.fake import FakeLiveBackend
    from windolive.server.session import Session

    async def run():
        s = Session(Config(provider="fake:scripted", decider="local", grounder=""), ws=AsyncMock())
        s.platform = "windows"
        agent = LiveAgent(s, FakeLiveBackend(), None, None)
        sent, notes = [], []
        real = agent.tool_task

        async def task(op="status", text=""):
            if op == "delegate":
                sent.append(text)
                return {"ok": True, "task_id": 1, "state": "done", "note": "the recording stopped"}
            return await real(op, text)

        async def note(text):
            notes.append(text)

        agent.tool_task = task
        agent.backend.send_text = note
        if running:
            s.current = 7
        try:
            for ev in events:
                if callable(ev):
                    await ev(agent)
                else:
                    await agent._on_event(ev)
        finally:
            s.current = None
            await s.close()
        return sent, notes

    return asyncio.run(run())


def test_a_command_the_voice_answered_itself_is_run_anyway():
    from windolive.live.base import LiveEvent

    sent, notes = _voice(
        [
            LiveEvent("transcript_in", text="وقف تسجيل الشاشة", final=True),
            LiveEvent("transcript_out", text="ما عندي ميزة لتسجيل الشاشة"),
            LiveEvent("turn_complete"),
            LiveEvent("turn_complete"),  # the note's own turn runs nothing twice
        ]
    )
    assert sent == ["وقف تسجيل الشاشة"]
    assert len(notes) == 1 and "the recording stopped" in notes[0]


def test_words_that_are_no_command_and_words_already_sent_run_nothing():
    from windolive.live.base import LiveEvent

    async def tool(agent):
        agent.last_tool_t = agent.s.clock.now()  # the voice model sent the task itself

    sent, _ = _voice(
        [
            LiveEvent("transcript_in", text="كيف حالك اليوم", final=True),
            LiveEvent("turn_complete"),
            LiveEvent("transcript_in", text="وقف تسجيل الشاشة", final=True),
            tool,
            LiveEvent("turn_complete"),
        ]
    )
    assert sent == []


def test_stop_the_recording_is_not_a_stop_with_nothing_running():
    import asyncio  # noqa: F401
    from windolive.live.base import LiveEvent

    async def stop(agent):
        agent.result = await agent.tool_task("stop")
        agent.last_tool_t = agent.s.clock.now()

    sent, _ = _voice([LiveEvent("transcript_in", text="وقف التسجيل", final=True), stop])
    assert sent == ["وقف التسجيل"]


# --- a second window nobody named ------------------------------------------------------
def test_after_the_named_window_is_closed_no_other_window_is(monkeypatch):
    first = 'window close "الملقن العائم"'

    async def script(pc):
        ran = await pc.ask("لو سمحت قفل لي نافذة الملقن العائم اللي فاتحها", wait=20)
        assert ran == [first], ran

    built = play(monkeypatch, script, planner=[f"{first}\n", 'window close "Sample"\n', 'done "تم"\n'], decider="local")
    assert "close no other" in str(built)


def test_two_windows_that_were_both_named_are_both_closed(monkeypatch):
    lines = ['window close "الملقن العائم"', 'window close "Notepad"']

    async def script(pc):
        ran = await pc.ask("لو سمحت قفل لي نافذة الملقن العائم وبعدها قفل المفكرة كمان", wait=20)
        assert ran == lines, ran

    play(monkeypatch, script, planner=[f"{lines[0]}\n", f"{lines[1]}\n", 'done "تم"\n'], decider="local")


# --- back from the Recycle Bin ----------------------------------------------------------
@pytest.mark.parametrize(
    "said,line",
    [
        ("استرجع مجلد جديد من سلة المحذوفات", 'window undelete "مجلد جديد"'),
        ("رجع لي ملف التقرير من السلة", 'window undelete "التقرير"'),
        ("restore Trip from the recycle bin", 'window undelete "Trip"'),
    ],
)
def test_a_thing_comes_back_from_the_recycle_bin_by_its_name(said, line):
    assert lines(said) == (line,)


@pytest.mark.parametrize("said", ["رجع الملف من سلة المحذوفات", "استرجع هذا من السلة", "رجع النوافذ"])
def test_nothing_is_restored_without_a_name(said):
    assert not any("undelete" in x for x in lines(said) or ())


def test_restoring_is_never_a_question_and_reads_in_arabic():
    from windolive.commands import Rejected, parse_line
    from windolive.fast import speak

    assert isinstance(parse_line("window undelete"), Rejected)
    assert speak.step('window undelete "الرحلة"', True) == "استرجاع «الرحلة» من سلة المحذوفات"


# --- names as they were said --------------------------------------------------------------
def test_whose_window_and_when_are_not_part_of_a_name():
    import sys

    import windolive.fast  # noqa: F401

    attempt = sys.modules["windolive.fast.plan"].attempt
    assert attempt("كبر الشاشة حقت الملقن العائم").lines == ('window maximize "الملقن العائم"',)
    assert attempt("افتح السبورة حالياً").lines == ('open "السبورة"',)


@pytest.mark.parametrize("said", ["اخرج إلى سطح المكتب", "صغر النوافذ ونظف الشاشة", "نظف الشاشة"])
def test_the_desktop_is_shown_without_the_model(said):
    assert lines(said) == ("window desktop",)


# --- saving ---------------------------------------------------------------------------------
def test_a_path_is_never_typed_into_save_as_by_hand(monkeypatch):
    line = 'window save_as "Desktop/الرحلة/التقرير"'

    async def script(pc):
        ran = await pc.ask("أنشئ مستند وورد جديد واكتب فيه سامي واحفظه في مجلد الرحلة اللي على سطح المكتب", wait=20)
        assert ran == ['open "Word"', line], ran

    built = play(monkeypatch, script, planner=['open "Word"\npress f12\n', f"{line}\n", 'done "تم"\n'], decider="local")
    assert "a path typed by hand" in str(built)
