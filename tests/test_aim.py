"""A click by coordinates that says what it is for (`click 640 300 "Send"`) is
held against the list of controls before the safety gate judges it."""

import asyncio

import pytest

from windolive.commands import Command, LineParser, Rejected, parse_line
from windolive.elements import parse_table
from windolive.providers.fake import FakeProvider

from test_elements import SEARCH, SEND, client, payload
from test_server import frame, send, until

W, H = 1000, 600  # reach: 40 px
TALK = dict(n=1, role="button", title="Talk", x=100, y=100, w=60, h=30)
SENDS = dict(n=2, role="button", title="Send", x=170, y=100, w=60, h=30)
MIDDLE = (200, 115)


def table(*els, **kw):
    return parse_table(payload(*els, size=(W, H)) | kw)


def parsed(line, **kw):
    return parse_line(line, width=W, height=H, named=True, **kw)


def test_a_click_may_say_what_it_is_for_and_the_name_stays_off_the_wire():
    for line, raw in {
        'click 640 300 "Send"': "click 640 300 left",
        'click 640 300 right "Send"': "click 640 300 right",
        'click 640 300 x2 "Send"': "click 640 300 left x2",
        'double 640 300 "Send"': "double 640 300",
    }.items():
        p = parsed(line)
        assert (p.name, p.raw, p.as_written) == ("Send", raw, line)
        assert "Send" not in str(p.args)
        assert parse_line(p.raw).args == p.args  # what the client reads is the same click


def test_a_click_without_a_name_is_what_it_always_was():
    p = parsed("click 640 300")
    assert (p.name, p.raw, p.source) == ("", "click 640 300", None)


def test_only_a_planner_may_name_a_click():
    assert isinstance(parse_line('click 640 300 "Send"', width=W, height=H), Rejected)


@pytest.mark.parametrize("name", ["", "x" * 500])
def test_a_name_that_is_no_use_does_not_cost_the_click(name):
    p = parsed(f'click 640 300 "{name}"')
    assert isinstance(p, Command) and p.name == "" and p.raw == "click 640 300 left"


@pytest.mark.parametrize("line", ["click 640 300 Send", 'click 640 300 "Send', 'click 640 "Send"'])
def test_what_is_no_click_is_still_refused(line):
    assert isinstance(parsed(line), Rejected)


def test_a_name_survives_the_grid():
    p = LineParser(width=2000, height=1000, space="norm1000", named=True).feed('click 500 500 "إرسال"\n')[0]
    assert (p.args["x"], p.args["y"], p.name) == (1000, 500, "إرسال")
    assert p.raw == "click 1000 500 left" and p.as_written == 'click 500 500 "إرسال"'


def test_a_click_that_just_misses_goes_to_the_middle_of_its_control():
    t = table(SENDS)
    assert t.aim(235, 140, "Send") == MIDDLE
    assert t.aim(235, 140, "send…") == MIDDLE
    assert t.aim(200, 180, "Send") is None, "too far to have been meant"


def test_a_click_already_on_its_control_is_left_alone():
    assert table(TALK, SENDS).aim(172, 101, "Send") is None


@pytest.mark.parametrize("shown, said", [("إرسال", "ارسال"), ("الرسالة", "الرساله"), ("Save As...", "save as")])
def test_names_match_however_they_are_spelled(shown, said):
    assert table(SENDS | {"title": shown}).aim(235, 140, said) == MIDDLE


def test_part_of_a_name_is_another_name():
    assert table(SENDS | {"title": "Send later"}).aim(235, 140, "Send") is None


def test_two_of_that_name_near_by_are_never_guessed_between():
    assert table(SENDS, SENDS | {"n": 3, "y": 150}).aim(200, 140, "Send") is None


def test_a_list_that_was_cut_short_settles_nothing():
    """The row under the last one listed has a Send of its own."""
    assert table(SENDS, truncated=True).aim(200, 140, "Send") is None


def test_a_disabled_control_and_a_plain_text_are_no_target():
    assert table(SENDS | {"enabled": False}).aim(235, 140, "Send") is None
    for role in ("text", "image", "AXStaticText"):
        assert table(SENDS | {"role": role}).aim(235, 140, "Send") is None


def test_behind_an_open_dialog_nothing_is_meant():
    dialog = dict(n=9, role="button", title="Cancel", x=600, y=400, w=60, h=30, layer="dialog")
    assert table(dialog, SENDS).aim(235, 140, "Send") is None
    assert table(dialog, SENDS).aim(590, 395, "Cancel") == (630, 415)


def test_a_click_on_another_control_does_not_run():
    why = table(TALK, SENDS).aim(150, 115, "Send")
    assert 'button "Talk"' in why and "#2 in the list" in why


def test_the_row_around_a_control_is_not_another_control():
    row = dict(n=5, role="row", title="Ahmad", x=0, y=90, w=900, h=50)
    assert table(row, SENDS).aim(240, 115, "Send") == MIDDLE


def test_a_control_covered_in_its_middle_is_left_to_the_model():
    over = dict(n=7, role="button", title="More", x=190, y=105, w=20, h=20)
    assert table(SENDS, over).aim(235, 140, "Send") is None


def planned(monkeypatch, *replies):
    planner = FakeProvider(script=list(replies))
    monkeypatch.setattr("windolive.server.session.get_provider", lambda *_: planner)
    return planner


def test_the_client_gets_the_corrected_click_and_no_name(monkeypatch):
    planner = planned(monkeypatch, 'click 88 28 "Search"\n', 'done "searched"\n')

    async def run():
        async with client(decider="fake") as (ws, s):
            await send(ws, "ax.elements", **payload(SEARCH))
            await asyncio.sleep(0.05)
            await send(ws, "input.text.append", text="press search")
            c = (await until(ws, "computer.commands"))["cmds"][0]
            assert c["line"] == "click 105 18 left"
            await ws.send(frame(18, "red"))
            await send(ws, "computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=True)])
            await until(ws, "computer.commands")
            assert 'click X Y "Send"' in planner.calls[0]["messages"][0].content

    asyncio.run(run())


def test_a_click_corrected_onto_send_asks_first(monkeypatch):
    """The gate judges the control the click really presses, not the empty place it was written for."""
    planned(monkeypatch, 'click 36 78 "Send"\n', 'done "ok"\n')

    async def run():
        async with client() as (ws, s):
            await send(ws, "ax.elements", **payload(SEND))
            await asyncio.sleep(0.05)
            await send(ws, "input.text.append", text="look at this page")
            q = await until(ws, "confirm.request")  # asserts no computer.commands went out first
            assert "click 19 68" in q["summary"]

    asyncio.run(run())


def test_a_click_on_the_wrong_control_is_told_to_the_model(monkeypatch):
    talk = SEARCH | dict(n=8, title="Talk", id="talk", x=36, y=60)
    planner = planned(monkeypatch, 'click 37 68 "Send"\n', 'done "ok"\n')

    async def run():
        async with client(decider="fake") as (ws, s):
            await send(ws, "ax.elements", **payload(SEND, talk))
            await asyncio.sleep(0.05)
            await send(ws, "input.text.append", text="look at this page")
            c = (await until(ws, "computer.commands"))["cmds"][0]
            assert c["line"].startswith("done")
            told = planner.calls[1]["messages"][1].content
            assert 'click 37 68 "Send"' in told and "#3 in the list" in told

    asyncio.run(run())
