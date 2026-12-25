"""What was done, and whether it can be taken back (fast/undo.py `Op`).

Each direct command is recorded when it runs with the lines that take it
back, or the reason there are none. "تراجع" never promises more than that.
"""

from test_fast_flow import play

from windolive.fast import undo


def test_each_operation_knows_if_and_how_it_is_taken_back():
    cases = [
        (["window mute"], ("window unmute",), None),
        (['window minimize "Chrome"'], ('window front "Chrome"',), None),
        (['open "Word"'], ('window minimize "Word"',), None),
        (['window volume "30"'], ('window volume "back"',), None),
        (["window bluetooth_on"], ("window bluetooth_off",), None),
        (["window empty_bin"], None, undo.GONE),
        (['open "Desktop new folder Trip"'], None, undo.MADE),
        (["window record_stop"], None, undo.MADE),
        (['open "Edge search weather"'], None, undo.SHOWN),
        (["press ctrl+b"], None, undo.APPS),
        (['type "hello"'], None, undo.APPS),
    ]
    for lines, back, why in cases:
        o = undo.op(1.0, "x", lines)
        assert (o.back, o.why, o.can) == (back, why, back is not None), lines


def test_undo_goes_back_more_than_one_step_in_order(monkeypatch):
    async def script(pc):
        await pc.ask("اكتم الصوت")
        await pc.ask("صغر كروم")
        await pc.ask("افتح الوورد")
        assert [o.words for o in pc.s.fast_ops] == ["اكتم الصوت", "صغر كروم", "افتح الوورد"]
        assert await pc.ask("تراجع") == ['window minimize "Word"']
        assert await pc.ask("تراجع") == ['window front "Chrome"']
        assert await pc.ask("تراجع") == ["window unmute"]
        assert pc.s.fast_ops == []
        assert await pc.ask("تراجع") == ["press control+z"]  # nothing of ours is left
        assert not pc.problems

    play(monkeypatch, script)


def test_a_step_further_back_is_only_right_after_our_own_undo(monkeypatch):
    async def script(pc):
        await pc.ask("اكتم الصوت")
        await pc.ask("صغر كروم")
        assert await pc.ask("تراجع") == ['window front "Chrome"']
        # A minute passes: a bare "تراجع" is the program's own undo again.
        pc.s._undo_t -= 60
        pc.s.fast_ops[-1] = undo.op(pc.s.fast_ops[-1].t - 60, "اكتم الصوت", pc.s.fast_ops[-1].lines)
        assert await pc.ask("تراجع") == ["press control+z"]

    play(monkeypatch, script)


def test_what_cannot_be_taken_back_is_said_and_nothing_is_pressed(monkeypatch):
    async def script(pc):
        await pc.ask("فرغ سلة المحذوفات")
        assert await pc.ask("تراجع") == []
        assert "ما يرجع" in pc.said[-1] and "فرغ سلة المحذوفات" in pc.said[-1]
        await pc.ask("ابحث في ايدج عن الطقس")
        if pc.s.fast_ops and pc.s.fast_ops[-1].why == undo.SHOWN:
            assert await pc.ask("تراجع") == []
            assert "ما فيه شي أرجّعه" in pc.said[-1]

    play(monkeypatch, script)


def test_keys_in_a_program_stay_that_programs_undo(monkeypatch):
    async def script(pc):
        await pc.ask("علي الصوت")
        assert pc.s.fast_ops[-1].why in (undo.APPS, None)
        lines = await pc.ask("تراجع")
        assert lines and "empty_bin" not in str(lines)

    play(monkeypatch, script)


def test_a_planner_job_in_between_ends_the_record(monkeypatch):
    async def script(pc):
        await pc.ask("اكتم الصوت")
        await pc.ask("سوي الشي الغريب في البرنامج", wait=20)
        assert pc.s.fast_ops == []

    play(monkeypatch, script, planner='done "nothing"\n', decider="local")
