"""From the 0.9.7 live test on a real PC: what did not work is named, a step
that worked is not run again, a link is opened and never "sent", and the
voice model hears that a stopped job was not done."""

import asyncio

import pytest

from windolive.fast import choices, speak
from windolive.live.base import LiveEvent

from test_fast_flow import play
from test_live import local_session
from test_numbers import button, ready


@pytest.mark.parametrize(
    "line, error, ar, en",
    [
        ('open "https://www.youtube.com"', "open_failed", "فتح «youtube.com»", "open “youtube.com”"),
        ('open "Chrome profile Work"', "open_not_found", "فتح «Chrome»", "open “Chrome”"),
        ('open "Desktop new folder تجربة"', "folder_exists", "إنشاء مجلد «تجربة»", "make the folder “تجربة”"),
        ('window close "Notepad"', "window_unchanged", "إغلاق «Notepad»", "close “Notepad”"),
        ("window minimize", "window_not_found", "تصغير النافذة", "minimize the window"),
        ("press volumedown", "x", "خفض الصوت", "turn the volume down"),
        ('type "my secret"', "x", "كتابة النص", "type the text"),
        ("click 5 5", "taskbar_click", "الضغط على الشاشة", "click on the screen"),
        ("numbers show", "x", "ترقيم الأزرار", "number the buttons"),
    ],
)
def test_a_step_is_named_in_plain_words(line, error, ar, en):
    said = speak.failed(line, error, "", True)
    assert ar in said and "secret" not in said and error not in said
    assert en in speak.failed(line, error, "", False)


def test_the_part_that_failed_and_what_worked_before_it(monkeypatch):
    async def script(pc):
        assert await pc.ask("وطي الصوت وبعدها سكر كروم") == ["press volumedown"] * 5 + ['window close "Chrome"']
        assert pc.problems == [
            "ما تم إغلاق «Chrome»: النافذة ما تغيّرت، يمكن تسألك عن شي مثل حفظ الملف. اللي قبلها تم: خفض الصوت."
        ]

    play(monkeypatch, script, {'window close "Chrome"': "window_unchanged: x"})


def test_five_commands_in_one_sentence_run_once_each_in_order(monkeypatch):
    async def script(pc):
        ready(pc, button("Save", 10))
        lines = await pc.ask("ارفع الصوت وخذ لقطة شاشة وافتح التنزيلات ثم صغرها ووريني الأرقام")
        once = [line for i, line in enumerate(lines) if i == 0 or line != lines[i - 1]]
        assert once == ["press volumeup", "press cmd+printscreen", 'open "Downloads"', 'window minimize "Downloads"']
        assert lines.count("press cmd+printscreen") == 1
        assert pc.asked_ax[-1] is True and pc.problems == []

    play(monkeypatch, script)


def test_undo_over_the_users_files_asks_first_and_a_no_is_final(monkeypatch):
    async def script(pc):
        pc.approve = False
        assert await pc.ask("تراجع") == ["press control+z"]
        assert "ملف" in pc.confirms[-1]["question"]
        assert "ما وافقت عليه" in pc.problems[-1]
        pc.approve = True
        assert await pc.ask("تراجع") == ["press control+z", "window undo_files"]

    play(monkeypatch, script, {"press control+z": "files_undo: File Explorer is in front"})


def test_a_new_folder_is_never_deleted_by_an_undo(monkeypatch):
    async def script(pc):
        assert await pc.ask("سوي مجلد جديد على سطح المكتب اسمه تجربة") == ['open "Desktop new folder تجربة"']
        assert await pc.ask("تراجع") == []
        assert "تجربة" in pc.said[-1] and pc.confirms == []

    play(monkeypatch, script)


def test_a_step_that_worked_is_not_run_again_by_the_planner(monkeypatch):
    async def script(pc):
        lines = await pc.ask("رتب لي أشياء الشغل", wait=20)
        assert lines == ["press printscreen", 'open "Paint"']

    built = play(
        monkeypatch,
        script,
        planner=["press printscreen\n", "press printscreen\n", 'open "Paint"\ndone "ok"\n'],
        risk_check="off",
    )
    assert "already ran and worked" in str(built[2])


@pytest.mark.parametrize(
    "planned",
    [
        'press ctrl+t\ntype "https://www.youtube.com/results?search_query=x\\n"\ndone "ok"\n',
        'press ctrl+l\ntype "https://www.youtube.com/results?search_query=x"\npress return\ndone "ok"\n',
    ],
)
def test_a_link_is_opened_without_a_question(monkeypatch, planned):
    async def script(pc):
        lines = await pc.ask("ابي شي حلو اسمعه من المقاطع الهادية", wait=20)
        assert lines[1:] == ['open "https://www.youtube.com/results?search_query=x"']
        assert pc.confirms == []

    play(monkeypatch, script, planner=planned)


def test_return_after_typing_elsewhere_still_asks(monkeypatch):
    async def script(pc):
        pc.approve = False
        await pc.ask("رد على صاحبي بكلمة حلوة", wait=20)
        assert len(pc.confirms) == 1

    play(monkeypatch, script, planner='type "https://x.example hello\\n"\ndone "ok"\n')


def test_a_planner_step_that_is_refused_is_named(monkeypatch):
    async def script(pc):
        await pc.ask("سوي لي شي غريب في الجهاز", wait=20)
        assert pc.problems[-1].startswith("ما تم الضغط على الشاشة: ")

    play(monkeypatch, script, {"click 9 9": "post_failed"}, planner='click 9 9\ndone "ok"\n')


def test_a_long_list_of_profiles_is_not_read_to_its_end():
    names = [f"P{i}" for i in range(1, 9)]
    c = choices.parse(
        "choose_profile: Google Chrome: " + " | ".join(names), 'open "Chrome profile ?"', text="افتح كروم"
    )
    q = choices.question(c)
    assert "4) P4" in q and "P5" not in q and "و4 غيرها" in q
    assert choices.answer(c, "رقم 7") == "P7" and choices.answer(c, "P8") == "P8"


def voice(script):
    async def run():
        s, _ = local_session()
        await s.live_start()
        ran = []

        async def start(text, **_):
            ran.append(text)
            t = s.tasks.add(text)

            async def job():
                s.tasks.done(t.id)

            s.quick_task = t.id
            s.job = asyncio.create_task(job())
            return s.describe(t)

        s.start = start
        try:
            await script(s, s.live, ran)
        finally:
            await s.live_stop()

    asyncio.run(run())


def test_one_spoken_request_runs_once_however_often_the_model_sends_it():
    async def script(s, a, ran):
        await a._on_event(LiveEvent("activity", active=True))
        first = await a.tool_task("delegate", "صغّرها")
        second = await a.tool_task("delegate", " صغّرها ")
        assert ran == ["صغّرها"] and second["task_id"] == first["task_id"] and "ONCE" in second["note"]
        # Said again by the user: heard speaking since, so it runs.
        a.last_delegate = (a.last_delegate[0], s.clock.now() - 5, a.last_delegate[2])
        await a._on_event(LiveEvent("activity", active=True))
        await a.tool_task("delegate", "صغّرها")
        assert len(ran) == 2
        await a.tool_task("delegate", "كبّرها")
        assert len(ran) == 3

    voice(script)


def test_without_speech_events_the_same_words_run_again_after_ten_seconds():
    async def script(s, a, ran):
        await a.tool_task("delegate", "ارفع الصوت")
        await a.tool_task("delegate", "ارفع الصوت")
        assert len(ran) == 1
        a.last_delegate = (a.last_delegate[0], s.clock.now() - 11, a.last_delegate[2])
        await a.tool_task("delegate", "ارفع الصوت")
        await a.tool_task("wrong")
        await a.tool_task("delegate", "ارفع الصوت")
        assert len(ran) == 3

    voice(script)


def test_the_voice_never_calls_a_stopped_job_done():
    async def script(s, a, ran):
        t = s.tasks.add("سكر المفكرة")
        s.stopped.add(t.id)
        s.tasks.note("ما تم إغلاق «Notepad»: ما وافقت عليه.", t.id)
        s.job = asyncio.create_task(asyncio.sleep(0))
        sent = []

        async def send_text(text):
            sent.append(text)

        a.backend.send_text = send_text
        await a._watch_delegate(t.id)
        assert "did NOT finish" in sent[0] and "ما وافقت عليه" in sent[0]
        out = await a.tool_task("stop")
        assert "Nothing was running" in out["note"]

    voice(script)


def test_text_for_a_program_whose_window_did_not_come_is_not_typed_elsewhere(monkeypatch):
    """0.9.16 on a laptop: Notepad took longer to show than the wait, and the
    text went to the window that was still in front. The client now holds the
    keys back and says so (`open_not_front`); nothing after it runs."""

    async def script(pc):
        lines = await pc.ask("افتح المفكرة واكتب مرحبا")
        assert lines[0] == 'open "Notepad"' and not any(line.startswith("type") for line in lines[2:])
        assert len(pc.problems) == 1 and "ما ظهرت نافذته" in pc.problems[0] and "open_not_front" not in pc.problems[0]

    play(
        monkeypatch, script, {"press control+n": "open_not_front: the program that was opened has not shown its window"}
    )
