"""General rules for a model's lines, read from the request's record (root
fix, phase 4).

0.9.14 on a real laptop: asked to delete one folder, the model deleted it,
wrote the same delete again, and then deleted another folder that nobody
had named. Each earlier fix refused the one line of that day. These rules
hold for every request: a file action that Windows did is not done twice in
one request, and a delete goes only to a name the user said."""

from __future__ import annotations

from test_fast_flow import play

from windolive.server.job import OK, REFUSED

ASKED = "احذف المجلد جديد اللي سويته قبل شوي"  # not a direct command: the model writes the lines
ONE = 'window delete_files "Desktop/جديد"'
OTHER = 'window delete_files "Desktop/البرنامج الجديد"'


def record(pc):
    return pc.s.jobs.get(pc.s.tasks.recent(1)[0].id)


def test_the_laptops_case_one_folder_is_deleted_and_no_other(monkeypatch):
    async def script(pc):
        ran = await pc.ask(ASKED, wait=30)
        assert ran == [ONE], ran
        states = {s.cmd.raw: s.state for s in record(pc).steps}
        assert states[OTHER] == REFUSED, "a name nobody said is never sent to Windows"
        assert [s.state for s in record(pc).steps if s.cmd.raw == ONE] == [OK, REFUSED], "done once"

    built = play(
        monkeypatch, script, planner=[f"{ONE}\n", f"{ONE}\n", f"{OTHER}\n", 'done "deleted"\n'], decider="local"
    )
    assert "It is not done twice" in str(built[2]) and "nobody named" in str(built[3])


def test_asking_for_the_same_delete_again_is_a_new_request_and_runs(monkeypatch):
    """Only a repeat inside one request is stopped: what the user asks for a
    second time is theirs to ask."""

    async def script(pc):
        assert await pc.ask(ASKED, wait=30) == [ONE]
        assert await pc.ask(ASKED, wait=30) == [ONE]

    play(monkeypatch, script, planner=[f"{ONE}\n", 'done "deleted"\n', f"{ONE}\n", 'done "deleted"\n'], decider="local")


def test_a_name_with_its_ending_and_its_article_is_the_name_that_was_said(monkeypatch):
    async def script(pc):
        ran = await pc.ask("امسح لي ملف تقرير المبيعات اللي على سطح المكتب لو تكرمت يا صاحبي", wait=30)
        assert ran == ['window delete_files "Desktop/تقرير المبيعات.docx"'], ran

    play(
        monkeypatch,
        script,
        planner=['window delete_files "Desktop/تقرير المبيعات.docx"\n', 'done "deleted"\n'],
        decider="local",
    )


def test_a_name_windolive_put_before_the_user_may_be_deleted_after_their_answer(monkeypatch):
    """The model asked by name, the user answered: that name was said to
    them. The gate still asks once by name before anything is deleted."""

    async def script(pc):
        assert await pc.ask("احذف الملف اللي نزلته اليوم من النت", wait=30) == []
        assert record(pc).outcome == "asked"
        assert await pc.ask("ايوه هو", wait=30) == ['window delete_files "Downloads/report.pdf"']

    play(
        monkeypatch,
        script,
        planner=[
            'window delete_files "Downloads/report.pdf"\n',
            'say "تقصد الملف report.pdf في التنزيلات؟"\n',
            'window delete_files "Downloads/report.pdf"\n',
            'done "deleted"\n',
        ],
        decider="local",
    )


def test_other_lines_may_repeat_inside_one_request(monkeypatch):
    async def script(pc):
        ran = await pc.ask("اضغط السهم لتحت ثلاث مرات في القائمة المفتوحة قدامي الحين", wait=30)
        assert ran == ["press down", "press down", "press down"], ran

    play(monkeypatch, script, planner=["press down\npress down\npress down\n", 'done "pressed"\n'], decider="local")


def test_the_prompt_and_the_dispatcher_say_the_same_about_switches(monkeypatch):
    """0.9.11: the app's prompt told the model to press win+d, and the
    dispatcher refused that press. One table now feeds both."""
    from windolive.brain.prompt import SWITCH_KEYS, system_prompt

    app = system_prompt(platform="windows", app_client=True)
    assert "press win+d, which shows the desktop" not in app
    for keys, why in SWITCH_KEYS.values():
        assert f"{keys}: {why}" in app
    # Without the app there is no `window desktop` line, and the key stays.
    assert "press win+d, which shows the desktop" in system_prompt(platform="windows")

    async def script(pc):
        assert await pc.ask("ورني وش على سطح المكتب عندي الحين بسرعة لو سمحت", wait=30) == ["window desktop"]

    built = play(monkeypatch, script, planner=["press win+d\n", 'window desktop\ndone "shown"\n'], decider="local")
    assert SWITCH_KEYS[frozenset({"cmd", "d"})][1] in str(built[1])
