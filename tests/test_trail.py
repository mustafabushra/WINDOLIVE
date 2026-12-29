"""What the planner reads about its own earlier turns. It sees one screenshot
a turn and none of its replies, so the record has to stand on its own."""

import asyncio

from windolive.brain.loop import TRAIL_CHARS, TurnStart
from windolive.elements import parse_table
from windolive.providers.fake import FakeProvider
from windolive.server.job import Job

from test_brain import _live, _screen_moves_after_each_action, make
from test_elements import FIELD, SEARCH, client, payload
from test_live_0918 import BOOK, long_brain, looks, page, play
from test_server import frame, send, until


def told(provider, turn):
    return provider.calls[turn - 1]["messages"][1].content


def test_the_first_turn_has_nothing_behind_it():
    brain, provider, _, _ = _live('done "ok"\n')
    asyncio.run(brain.run("look"))
    assert "Confirmed commands: none" in told(provider, 1)


def test_each_turn_says_whether_the_screen_answered():
    brain, provider, _, _ = _live(["click 10 10\n", "click 20 20\n", 'done "ok"\n'])
    asyncio.run(brain.run("open it"))
    assert "turn 1: click 10 10 (ok) -> nothing changed on the screen" in told(provider, 2)

    brain, provider, _, _ = _live(["click 10 10\n", "click 20 20\n", 'done "ok"\n'])
    _screen_moves_after_each_action(brain)
    asyncio.run(brain.run("open it"))
    text = told(provider, 3)
    first, second = "turn 1: click 10 10 (ok) -> the screen", "turn 2: click 20 20 (ok) -> the screen changed"
    assert text.index(first) < text.index(second), "the oldest first"


def test_a_dry_run_says_nothing_about_a_screen_that_never_changes():
    brain, provider, _, _ = make(["click 10 10\n", 'done "ok"\n'], dry_run=True)
    asyncio.run(brain.run("open it"))
    assert "turn 1: click 10 10 (ok" in told(provider, 2) and "->" not in told(provider, 2)


def test_a_number_keeps_its_control_when_the_list_has_changed(monkeypatch):
    """#2 is Search in the first turn and Cancel in the second."""
    planner = FakeProvider(script=["press #2\n", "press #2\n", 'done "ok"\n'])
    monkeypatch.setattr("windolive.server.session.get_provider", lambda *_: planner)

    async def run():
        async with client(decider="fake") as (ws, s):
            await send(ws, "ax.elements", **payload(FIELD, SEARCH))
            await asyncio.sleep(0.05)
            await send(ws, "input.text.append", text="press search")
            for seq, name in ((18, "Cancel"), (19, "Close")):
                c = (await until(ws, "computer.commands"))["cmds"][0]
                await ws.send(frame(seq, "red" if seq == 18 else "blue"))
                await send(ws, "ax.elements", **payload(FIELD, SEARCH | {"title": name}, table=f"t{seq}", seq=seq))
                await send(ws, "computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=True)])
            await until(ws, "computer.commands")
            text = told(planner, 3)
            assert 'turn 1: press #2 (ok) [button "Search"]' in text
            assert 'turn 2: press #2 (ok) [button "Cancel"]' in text

    asyncio.run(run())


def trail_of(*turns, before=()):
    brain, _, _, _ = _live("")
    brain.confirmed = list(before)
    for n, lines in enumerate(turns, 1):
        brain.table = parse_table(payload(SEARCH))
        brain._begins(n)
        brain._begins(n)  # planned again after a model blip: the same turn
        brain.confirmed += lines
    return brain._trail()


def test_what_ran_before_the_planner_is_not_lost():
    assert trail_of(["press tab (ok)"], before=['open "Chrome" (ok)'])[0] == 'before: open "Chrome" (ok)'


def test_the_newest_turn_is_whole_and_older_long_texts_are_cut():
    long = f'type "{"a" * 500}" (ok)'
    old, new = trail_of([long], [long])
    assert long in new and long not in old and len(old) < TRAIL_CHARS + 60


def test_a_long_run_keeps_its_newest_turns_and_says_that_more_was_there():
    out = trail_of(*[[f"click {n} 1 (ok)", "press tab (ok)"] for n in range(1, 31)])
    assert out[0] == "(earlier turns left out)" and out[1].startswith("turn 16:") and out[-1].startswith("turn 30:")


def test_a_turn_with_no_lines_takes_no_room():
    assert [t[:7] for t in trail_of(["press tab (ok)"], [], ["press tab (ok)"])] == ["turn 1:", "turn 3:"]


def test_a_run_starts_with_nothing_behind_it():
    brain, _, _, _ = _live("")
    assert brain._begun == [TurnStart(0, 0, None, None)] and brain._trail() == []


def test_two_turns_with_nothing_new_are_told_to_the_model_once(monkeypatch):
    async def script(pc):
        b = long_brain(pc)
        same = page(("من", ""))
        notes = []
        for _ in range(5):
            b.feedback = []
            looks(b, same)
            notes.append([f for f in b.feedback if "nothing new" in f])
        assert [len(n) for n in notes] == [0, 0, 1, 0, 0]
        b.job = Job(2, BOOK)
        looks(b, same)
        assert b.job.still == 0

    play(monkeypatch, script, planner="done")
