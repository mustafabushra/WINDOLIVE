"""A program that is slow to answer (0.9.18 on a real laptop: the window in
front held the whole app for up to 84 seconds, and the voice then said that
Windows had not carried the command out).

The client now says which of two things happened: the line was never given to
the program (`app_busy`), or it was given and has not been answered
(`app_slow`). Only the first may simply be written again."""

from __future__ import annotations

from test_fast_flow import play

BUSY = "app_busy: not started"
SLOW = "app_slow: sent, no answer yet"


def test_a_line_that_never_began_is_written_again(monkeypatch):
    async def script(pc):
        await pc.ask("اضغط على الزر الأزرق", wait=20)
        assert pc.lines[:2] == ["click 10 10", "click 12 12"]

    built = play(
        monkeypatch,
        script,
        {"click 10 10": BUSY},
        planner=["click 10 10\n", "click 12 12\n", 'done "pressed"\n'],
    )
    told = str(built[1])
    assert "nothing was sent to it" in told and "may still happen" not in told


def test_a_line_without_an_answer_is_looked_at_first(monkeypatch):
    async def script(pc):
        await pc.ask("اضغط على الزر الأزرق", wait=20)
        assert pc.lines.count("click 10 10") == 1

    built = play(
        monkeypatch,
        script,
        {"click 10 10": SLOW},
        planner=["click 10 10\n", 'done "pressed"\n'],
    )
    told = str(built[1])
    assert "it may still happen" in told and "nothing was sent" not in told


def test_a_direct_command_says_which_of_the_two_it_was(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات")
        assert "ما بدأت فيها" in pc.problems[-1]
        await pc.ask("افتح المستندات")
        assert "ما رد لسه" in pc.problems[-1] and "ما بدأت" not in pc.problems[-1]
        assert not [p for p in pc.problems if "app_" in p], "never the client's own word"

    play(monkeypatch, script, {'open "Downloads"': BUSY, 'open "Documents"': SLOW})
