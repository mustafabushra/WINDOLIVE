"""0.9.16 on his laptop: what the fixes of 0.9.17 hold, end to end."""

import pytest
from test_fast_flow import play


@pytest.mark.parametrize(("writing", "asked"), [(True, 0), (False, 1), (None, 1)])
def test_the_client_says_a_writing_program_is_in_front_and_only_then_return_is_not_asked(monkeypatch, writing, asked):
    """The whole way: the client's result says what is in front (yes or no,
    never a name), and the Return after typed text asks unless it said yes."""

    async def script(pc):
        pc.writing = writing
        ran = await pc.ask("اكتب سطر جديد في الملاحظة اللي قدامي وانزل سطر", wait=20)
        assert ran == ['type "سطر"', "press return"], ran
        assert len(pc.confirms) == asked, pc.confirms

    play(monkeypatch, script, planner=['type "سطر"\npress return\n', 'done "written"\n'], decider="local")
