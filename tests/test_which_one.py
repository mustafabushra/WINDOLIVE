"""One way to ask "which one?" (root fix, phase 3).

0.9.14 on a real laptop: a model's line fitted two windows, the model asked
which, and the answer came back to the model as a new request of two words.
It closed the window that was named and then another one nobody named. A
direct command never did that: its question is put by the code, and the
answer runs the refused line with the name picked. A model's job now goes
the same way."""

from __future__ import annotations

from test_fast_flow import play

from windolive.server.job import FAILED, OK

WINDOWS = "choose_window: الملقن العائم | الملقن الثابت"
APPS = "choose_app: التقارير 2025 | التقارير 2026"


def record(pc):
    return pc.s.jobs.get(pc.s.tasks.recent(1)[0].id)


def test_the_code_asks_and_the_answer_ends_a_job_of_one_step(monkeypatch):
    """The laptop's case: after the answer the named window is closed by the
    code, the request is done, and no model gets another turn."""

    async def script(pc):
        assert await pc.ask("قفل الملقن اللي فوق", wait=20) == ['window close "الملقن"']
        assert pc.said and "الملقن العائم" in pc.said[-1] and "الملقن الثابت" in pc.said[-1]
        assert not [l for l in pc.lines if l.startswith("say")], "the model worded no question"
        first = record(pc)
        assert first.outcome == "asked" and first.steps[-1].state == FAILED
        assert await pc.ask("الملقن العائم", wait=20) == ['window close "الملقن العائم"']
        job = record(pc)
        assert job.said == "قفل الملقن اللي فوق", "the answer belongs to the request it answers"
        assert job.outcome == "done" and [s.state for s in job.steps] == [OK]

    built = play(
        monkeypatch,
        script,
        {'window close "الملقن"': WINDOWS},
        # Whatever the model would write next never runs: it is not asked.
        planner=['window close "الملقن"\n', 'window close "الملقن الثابت"\ndone "closed"\n'],
        decider="local",
    )
    assert len(built) == 1, "one model turn in all: none after the answer"


def test_an_answer_in_the_middle_of_a_job_goes_on_with_the_request_itself(monkeypatch):
    async def script(pc):
        pc.observed['type "مرحبا"'] = {"typed": "seen"}
        assert await pc.ask("افتح التقارير واكتب فيها مرحبا", wait=20) == ['open "التقارير"']
        assert "التقارير 2025" in pc.said[-1] and record(pc).outcome == "asked"
        ran = await pc.ask("الثاني", wait=20)
        assert ran == ['open "التقارير 2026"', 'type "مرحبا"'], ran
        job = record(pc)
        assert job.said == "افتح التقارير واكتب فيها مرحبا" and job.outcome == "done"
        # The planner went on with the request, told what ran: never "الثاني" as a task.

    built = play(
        monkeypatch,
        script,
        {'open "التقارير"': APPS},
        planner=['open "التقارير"\n', 'type "مرحبا"\n', 'done "written"\n'],
        decider="local",
    )
    # The planner went on with the request, told what ran: never "الثاني" as a task.
    asked = str(built[-1])
    assert "Task: افتح التقارير واكتب فيها مرحبا" in asked and "Task: الثاني" not in asked
    assert 'open "التقارير 2026"' in asked and "never repeat it" in asked


def test_a_request_that_names_one_of_them_is_not_asked_about(monkeypatch):
    async def script(pc):
        pc.observed['type "مرحبا"'] = {"typed": "seen"}
        ran = await pc.ask("افتح التقارير 2026 واكتب فيها مرحبا", wait=20)
        assert ran[:2] == ['open "التقارير"', 'open "التقارير 2026"'], ran
        assert pc.s.fast_choice is None and record(pc).outcome == "done"

    play(
        monkeypatch,
        script,
        {'open "التقارير"': APPS},
        planner=['open "التقارير"\n', 'open "التقارير 2026"\n', 'type "مرحبا"\ndone "written"\n'],
        decider="local",
    )


def test_words_that_are_no_answer_are_a_new_request(monkeypatch):
    async def script(pc):
        await pc.ask("قفل الملقن اللي فوق", wait=20)
        assert await pc.ask("افتح المفكرة", wait=20) == ['open "Notepad"']
        assert pc.s.fast_choice is None, "asked once"
        assert record(pc).said == "افتح المفكرة"

    play(monkeypatch, script, {'window close "الملقن"': WINDOWS}, planner=['window close "الملقن"\n'], decider="local")


def test_no_is_an_answer_and_nothing_is_closed(monkeypatch):
    async def script(pc):
        await pc.ask("قفل الملقن اللي فوق", wait=20)
        before = len(pc.lines)
        await pc.ask("لا خلاص", wait=20)
        assert pc.lines[before:] == [] and pc.s.fast_choice is None

    play(monkeypatch, script, {'window close "الملقن"': WINDOWS}, planner=['window close "الملقن"\n'], decider="local")


def test_an_answer_given_twice_is_used_in_a_models_job_without_asking(monkeypatch):
    """What the memory says is not asked again, on either path."""

    async def script(pc):
        store = pc.s.fast_mine()
        for _ in range(2):
            store.answered("app", "التقارير", "التقارير 2026")
        assert store.pick_for("app", "التقارير") is not None
        pc.observed['type "مرحبا"'] = {"typed": "seen"}
        ran = await pc.ask("افتح التقارير واكتب فيها مرحبا", wait=20)
        assert ran == ['open "التقارير"', 'open "التقارير 2026"', 'type "مرحبا"'], ran
        assert pc.s.fast_choice is None and record(pc).outcome == "done"
        seen.append(1)

    seen = []
    built = play(
        monkeypatch,
        script,
        {'open "التقارير"': APPS},
        planner=['open "التقارير"\n', 'type "مرحبا"\n', 'done "written"\n'],
        decider="local",
    )
    assert seen and "never repeat it" in str(built[-1]) and "Task: افتح التقارير واكتب فيها مرحبا" in str(built[-1])


PROFILES = "choose_profile: Google Chrome: سامي (Default) | سامي العمل | Kids"


def test_a_search_with_a_profile_is_done_once_the_profile_is_picked(monkeypatch):
    """0.9.16 on a laptop: the profile was asked, the search opened with the
    one picked, and the model got one more turn: it opened the same search a
    second time. "Open the browser and search, with that profile" is one
    line; after it nothing is left, and no model is asked."""
    said = "الآن افتح كروم وابحث عن تذكرة طيران من جدة إلى تبوك باستخدام بروفايل كروم الخاص ب سامي"
    asked = 'open "Chrome profile سامي search تذكرة طيران من جدة إلى تبوك"'

    async def script(pc):
        assert await pc.ask(said, wait=20) == [asked]
        assert record(pc).outcome == "asked" and "سامي العمل" in pc.said[-1]
        picked = 'open "Google Chrome profile سامي (Default) search تذكرة طيران من جدة إلى تبوك"'
        assert await pc.ask("1", wait=20) == [picked]
        job = record(pc)
        assert job.said == said and job.outcome == "done" and [s.state for s in job.steps][-1] == OK

    built = play(
        monkeypatch,
        script,
        {asked: PROFILES},
        planner=[asked + "\n", asked.replace("سامي search", "سامي (Default) search") + '\ndone "searched"\n'],
        decider="local",
    )
    assert len(built) == 1, "one model turn in all: none after the answer"


def test_a_search_with_a_job_on_its_results_goes_on_after_the_profile(monkeypatch):
    """The other side: when the request has more than the search, the model
    goes on with what is left."""
    said = "ابحث عن أرخص رحلة من جدة إلى تبوك باستخدام بروفايل سامي واكتبها في المفكرة"
    asked = 'open "Chrome profile سامي search أرخص رحلة من جدة إلى تبوك"'

    async def script(pc):
        assert await pc.ask(said, wait=20) == [asked]
        ran = await pc.ask("1", wait=20)
        assert ran[0].startswith('open "Google Chrome profile سامي (Default) search') and 'open "Notepad"' in ran, ran

    built = play(
        monkeypatch,
        script,
        {asked: PROFILES},
        planner=[asked + "\n", 'open "Notepad"\ndone "written"\n'],
        decider="local",
    )
    assert len(built) == 2
