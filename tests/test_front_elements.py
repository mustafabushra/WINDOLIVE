"""The planner reads the controls of the app in front when the whole screen is
shared, and acts on them by number instead of guessing pixels."""

from __future__ import annotations

import asyncio
import functools

import pytest

from windolive.commands import Command, parse_line
from windolive.elements import FrontElements
from windolive.safety.gate import SafetyGate


def run(test):
    @functools.wraps(test)
    def sync(*args, **kwargs):
        asyncio.run(test(*args, **kwargs))

    return sync


SORT = {"n": 1, "role": "button", "title": "Sort", "x": 40, "y": 20, "w": 40, "h": 20}


def answers(*replies):
    asked = []

    async def ask(timeout):
        asked.append(timeout)
        return replies[min(len(asked), len(replies)) - 1]

    return ask, asked


@run
async def test_one_question_for_each_frame_and_the_table_names_what_a_line_presses():
    ask, asked = answers({"query_id": "q", "table": "t4", "frame": [200, 100], "elements": [SORT]})
    els = FrontElements(ask)
    table = await els.wait_for(7, 200, 100)
    assert table.lines() == ['#1 button "Sort" @60,30']
    assert await els.wait_for(7, 200, 100) is table
    assert len(asked) == 1, "the same frame is not read twice"
    cmd = parse_line("press #1", width=200, height=100, elements=table)
    assert isinstance(cmd, Command) and cmd.args["table"] == "t4"
    await els.wait_for(8, 200, 100)
    assert len(asked) == 2


@run
async def test_an_app_that_does_not_answer_leaves_the_picture_and_stops_costing_time():
    first = {"query_id": "q", "table": "t1", "frame": [200, 100], "elements": [SORT]}
    ask, asked = answers(first, None)
    els = FrontElements(ask)
    assert await els.wait_for(1, 200, 100)
    for seq in range(2, 9):
        assert await els.wait_for(seq, 200, 100) is None, "an old table is never planned on"
    assert len(asked) == 1 + FrontElements.GIVE_UP_AFTER


@pytest.mark.parametrize(
    "reply",
    [
        {"query_id": "q", "elements": []},  # nothing in front
        {"query_id": "q", "frame": [200, 100], "elements": [SORT]},  # a client that names no table
        {"query_id": "q", "table": "t1", "frame": [0, 0], "elements": [SORT]},
        {"query_id": "q", "table": "t1", "frame": [200, 100], "elements": ["x"]},
        {"query_id": "q", "table": "t1", "frame": [400, 200], "elements": [SORT]},  # another frame size
    ],
)
@run
async def test_a_reply_that_does_not_fit_the_picture_is_not_used(reply):
    ask, _ = answers(reply)
    assert await FrontElements(ask).wait_for(1, 200, 100) is None


@pytest.mark.parametrize("el", [{"role": "button"}, {"role": "document", "title": "WhatsApp"}, {"role": "image"}])
@run
async def test_a_click_on_something_with_no_name_still_asks_in_a_send_task(el):
    click = parse_line("click 10 10", width=100, height=100)
    send = await SafetyGate(None).assess(click, None, "User task: ارسل رسالة لاحمد في واتساب", "", [el])
    assert send.action == "confirm"
    browse = await SafetyGate(None).assess(click, None, "User task: افتح الملف", "", [el])
    assert browse.action == "allow"


@run
async def test_a_named_harmless_control_does_not_ask_even_in_a_send_task():
    click = parse_line("click 10 10", width=100, height=100)
    row = {"role": "row", "title": "Ahmed"}
    v = await SafetyGate(None).assess(click, None, "User task: ارسل رسالة لاحمد في واتساب", "", [row])
    assert v.action == "allow"


def test_only_a_planner_with_the_whole_screen_asks_for_the_app_in_front():
    from windolive.config import Config
    from windolive.server.session import Session

    s = Session(Config(provider="fake", decider="fake"))
    s.local = False
    s.capabilities = {"ax.query"}
    assert isinstance(s.planner_elements(True), FrontElements)
    assert s.planner_elements(False) is None, "a fast command never waits for a table"
    s.capabilities = set()
    assert s.planner_elements(True) is None
    s.target_app = "FixtureApp"
    assert s.planner_elements(True) is s.elements


def test_the_desktop_is_taken_back_by_bringing_the_windows_back():
    from windolive.fast import undo

    assert undo.reverse(("window desktop",)) == ("window restore_all",)


@run
async def test_a_program_that_was_too_slow_is_not_a_program_without_controls():
    """A window that does not answer its reader: the planner is told that there
    is no list, and asks again for the next picture. It is not counted as a
    client that never answers."""
    slow = {"query_id": "q", "elements": [], "unread": True}
    good = {"query_id": "q", "table": "t2", "frame": [200, 100], "elements": [SORT]}
    ask, asked = answers(slow, slow, slow, slow, good)
    els = FrontElements(ask)
    for seq in range(1, 5):
        assert await els.wait_for(seq, 200, 100) is None
        assert els.unread
    assert await els.wait_for(5, 200, 100)
    assert not els.unread and len(asked) == 5
