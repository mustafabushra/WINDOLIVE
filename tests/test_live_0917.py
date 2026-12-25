"""What went wrong on his PC with 0.9.17 (24 December 2026), one test each."""

import pytest
from test_fast_flow import play

from windolive.commands import parse_line
from windolive.fast import speak
from windolive.server.job import OK, Job

TEXT = "سعر تذكرة تبوك أربع مية وثلاثة ريال"
SEEN = {"via": "paste", "typed": "seen"}


def task(pc):
    return pc.s.tasks.recent(1)[0]


def typed(pc):
    return [x for x in pc.lines if x.startswith("type")]


# ------------------------------------------ "done" only from what is known


@pytest.mark.parametrize(
    "said, planner",
    [
        # [1908]: a window came forward, and the model said that it was saved.
        ("احفظ التقرير اللي في الوورد", 'window front "Word"\ndone "تم الحفظ بنجاح"\n'),
        # Two jobs, one of them done.
        ("افتح الحاسبة الغريبة واكتب لي فيها شي", 'open "Calculator"\ndone "تم"\n'),
        # A save asked for, and only a program opened.
        ("احفظ لي الملف هذا في المكان المعتاد", 'open "Word"\ndone "انحفظ"\n'),
    ],
)
def test_the_models_word_alone_is_not_a_result(monkeypatch, said, planner):
    async def script(pc):
        await pc.ask(said, wait=20)
        assert task(pc).id in pc.s.unseen
        assert "ما قدرت أتأكد" in pc.s.tasks.notes(task(pc).id)[-1]

    play(monkeypatch, script, planner=planner, decider="local")


def test_a_request_nobody_could_check_is_not_learned(monkeypatch):
    async def script(pc):
        seen = []
        monkeypatch.setattr(type(pc.s.fast_phrases()), "learn", lambda *a: seen.append(a))
        pc.observed['open "Word"'] = {"open": "app", "via": "open-starting"}
        await pc.ask("جهز لي برنامج الكتابة حق التقارير", wait=20)
        assert pc.s.unseen and not seen

    play(monkeypatch, script, planner='open "Word"\ndone "ok"\n', decider="local")


def test_a_wait_is_not_a_step(monkeypatch):
    """[853]: a wait, then "the page was refreshed"."""

    async def script(pc):
        await pc.ask("جهز لي خانة الحجز في الموقع", wait=20)
        assert task(pc).id in pc.s.unseen
        assert "NOTHING was done" in pc.s.tasks.notes(task(pc).id)[-1]

    play(monkeypatch, script, planner='wait 100\ndone "تم تحديث الصفحة"\n', decider="local")


def test_an_answer_read_from_the_screen_is_not_called_steps(monkeypatch):
    async def script(pc):
        await pc.ask("وش سعر التذكرة اللي قدامي؟", wait=20)
        note = pc.s.tasks.notes(task(pc).id)[-1]
        assert note.startswith("403 ريال") and "NOTHING was done" in note

    play(monkeypatch, script, planner='done "403 ريال"\n', decider="local")


def test_what_the_pc_checked_is_a_result(monkeypatch):
    async def script(pc):
        await pc.ask("جهز لي برنامج الجداول", wait=20)
        assert pc.s.unseen == set()

    play(monkeypatch, script, planner='open "Excel"\ndone "opened Excel"\n', decider="local")


def test_a_hosted_check_that_saw_the_screen_is_still_believed(monkeypatch):
    async def script(pc):
        await pc.ask("جهز لي خانة الحجز في الموقع", wait=20)
        assert pc.s.unseen == set()

    # Since 0.9.19 a run without one step on the PC is never "done", whoever
    # judged the screen (test_live_0918.py), so this one takes a step.
    play(monkeypatch, script, planner='open "Excel"\nwait 100\ndone "ok"\n')  # the scripted decider judges the screen


def test_the_record_shows_a_result_only_by_a_checked_last_step():
    def job(*steps):
        j = Job(1, "x")
        for line, proof in steps:
            j.add(parse_line(line, width=100, height=100), OK, proof=proof)
        return j

    assert not job().shown_done()
    assert job(('open "Word"', "seen")).shown_done()
    assert not job(('open "Word"', "unseen")).shown_done()  # still starting
    assert not job(('open "Word"', "seen"), ("press return", "unseen")).shown_done()
    assert job(("press return", "unseen"), ('type "x"', "seen")).shown_done()
    assert not job(('open "Word"', "seen")).shown_done(parts=2)
    assert not job(('type "x"', "seen")).shown_done(saves=True)
    assert job(('window save_as "Documents/x"', "seen")).shown_done(saves=True)
    owed = job(('open "Word"', "seen"))
    owed.owed = ("save_as", "it did not run")
    assert not owed.shown_done()


# ------------------------------------------------------ written only once


def test_text_that_was_read_back_is_not_looked_at_and_written_again(monkeypatch):
    async def script(pc):
        pc.observed[f'type "{TEXT}"'] = SEEN
        await pc.ask("دون لي سعر التذكرة في الورقة", wait=20)
        assert len(typed(pc)) == 1
        assert pc.s.unseen == set()

    play(monkeypatch, script, planner=f'type "{TEXT}"\ndone "ok"\n', decider="local")


def test_text_nobody_could_read_is_not_written_a_second_time(monkeypatch):
    async def script(pc):
        await pc.ask("دون لي سعر التذكرة في الورقة", wait=20)
        assert len(typed(pc)) == 1
        assert pc.s.unseen  # and nobody calls it written

    built = play(
        monkeypatch,
        script,
        planner=[f'type "{TEXT}"\ndone "ok"\n', f'click 50 50\ntype "{TEXT}"\ndone "ok"\n', 'done "ok"\n'],
        decider="local",
    )
    assert "written already in this request" in str(built[2])


@pytest.mark.parametrize(
    "first, then",
    [
        ({"typed": "differs"}, ""),  # it came out wrong
        ({"typed": "unread"}, "press ctrl+a\n"),  # selected first: it is replaced
        ({"typed": "seen"}, 'open "WordPad"\n'),  # another place
    ],
)
def test_text_is_written_again_where_that_is_right(monkeypatch, first, then):
    async def script(pc):
        pc.observed[f'type "{TEXT}"'] = dict(first, via="paste")
        await pc.ask("دون لي سعر التذكرة في الورقة", wait=20)
        assert len(typed(pc)) == 2

    play(
        monkeypatch,
        script,
        planner=[f'type "{TEXT}"\n', f'{then}type "{TEXT}"\n', 'done "ok"\n'],
        decider="local",
    )


# ----------------------------------------- never "blocked to keep you safe"


def test_the_same_step_over_and_over_is_not_called_a_safety_block(monkeypatch):
    async def script(pc):
        pc.observed['open "Word"'] = {"open": "app", "via": "open-starting"}
        await pc.ask("جهز لي برنامج الكتابة حق التقارير", wait=20)
        assert pc.lines.count('open "Word"') == 1
        assert "سلامة" not in " ".join(pc.problems)
        assert "كررت نفس الخطوة" in pc.problems[-1]

    built = play(monkeypatch, script, planner='open "Word"\n', decider="local")
    assert 'window front "Word"' in str(built[2])


def test_a_reason_nobody_gave_is_not_safety():
    assert "سلامة" not in speak.why("", "", True)
    assert "safe" not in speak.why("", "", False)
    assert "سلامة" in speak.why("", "blocked: a dangerous command", True)
