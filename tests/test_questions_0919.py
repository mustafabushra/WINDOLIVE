"""One open question at a time: what to write, and were these words meant for
the app. The person's next words are read by the code, not by a model."""

import asyncio

import pytest

from test_fast_flow import play
from test_link_0919 import _serve, voice
from windolive import fast
from windolive.live.agent import Heard
from windolive.server.fast_session import MEANT, TEXT


@pytest.mark.parametrize(
    "text, what",
    [
        ("مرحباً، هذا اختبار", ("text", "مرحباً، هذا اختبار")),
        ("لا تنسى الموعد", ("text", "لا تنسى الموعد")),
        ("No problem at all", ("text", "No problem at all")),
        ("شكرا", ("text", "شكرا")),
        ("اكتب: افتح كروم", ("text", "افتح كروم")),
        ("اكتب مرحبا", ("text", "مرحبا")),
        ("لا", ("nothing", "")),
        ("ولا شي", ("nothing", "")),
        ("وقف", ("nothing", "")),
        ("never mind", ("nothing", "")),
        ("لحظة", ("wait", "")),
        ("one moment please", ("wait", "")),
        ("اكتب", ("again", "")),
        ("اكتب في الوورد مرحبا", ("new", "")),
    ],
)
def test_what_the_words_after_the_question_are(text, what):
    assert fast.told_to_write(text) == what


def asked_what_to_write(pc):
    up = pc.s.open_question
    return up is not None and up.waits == TEXT


def test_the_next_words_are_the_text_word_for_word(monkeypatch):
    async def script(pc):
        await pc.ask("اكتب")
        assert asked_what_to_write(pc) and "وش أكتب" in pc.said[-1]
        await pc.ask("مرحباً، هذا اختبار")
        assert pc.s.tasks.recent(1)[0].title == "اكتب: «مرحباً، هذا اختبار»"
        assert pc.s.open_question is None

    built = play(monkeypatch, script, planner='done "ok"\n')
    assert len(built) >= 1 and "اكتب: «مرحباً، هذا اختبار»" in str(built[0])


@pytest.mark.parametrize(
    "words",
    ["مرحبا", "ذكرني بعد ساعة أسكر الباب", "افتح الباب وبعدين سكر النافذة", "اجتماع الساعة 5, thanks"],
)
def test_the_whole_request_goes_to_the_planner_with_the_words_as_text(monkeypatch, words):
    async def script(pc):
        await pc.ask("اكتب في المفكرة")
        assert asked_what_to_write(pc)
        lines = await pc.ask(words)
        assert lines == ['open "Notepad"', f'type "{words}"'], pc.said

    built = play(monkeypatch, script, planner=f'open "Notepad"\ntype "{words}"\ndone "ok"\n')
    assert f"اكتب في المفكرة: «{words}»" in str(built[0])


def test_the_planner_that_would_make_up_a_text_ends_in_the_same_question(monkeypatch):
    async def script(pc):
        s = pc.s
        monkeypatch.setattr(s, "_near_question", lambda *a: None)
        await pc.ask("اكتب في المفكرة")
        assert asked_what_to_write(pc)

    play(monkeypatch, script, planner='open "Notepad"\ntype "السلام عليكم"\ndone "ok"\n')


def test_a_known_command_runs_instead_and_ends_the_question(monkeypatch):
    async def script(pc):
        await pc.ask("اكتب")
        assert await pc.ask("افتح التنزيلات") == ['open "Downloads"']
        assert pc.s.open_question is None

    play(monkeypatch, script)


@pytest.mark.parametrize("no", ["لا", "خلاص", "وقف"])
def test_a_no_writes_nothing(monkeypatch, no):
    async def script(pc):
        await pc.ask("اكتب")
        assert await pc.ask(no) == []
        assert pc.s.open_question is None and "ما كتبت" in pc.said[-1]

    play(monkeypatch, script)


def test_a_moment_keeps_the_question_open(monkeypatch):
    async def script(pc):
        await pc.ask("اكتب")
        pc.s.open_question = pc.s.open_question._replace(t=pc.s.open_question.t - 25)
        assert await pc.ask("لحظة") == []
        assert asked_what_to_write(pc) and pc.s.clock.now() - pc.s.open_question.t < 5
        assert pc.s.open_question.request == "اكتب"

    play(monkeypatch, script)


def test_too_late_an_answer_is_a_new_request(monkeypatch):
    async def script(pc):
        await pc.ask("اكتب")
        pc.s.open_question = pc.s.open_question._replace(t=pc.s.open_question.t - 31)
        await pc.ask("مرحبا هذا اختبار")
        assert pc.s.tasks.recent(1)[0].title == "مرحبا هذا اختبار"

    play(monkeypatch, script, planner='done "ok"\n')


def test_the_time_counts_from_the_end_of_the_spoken_question(monkeypatch):
    async def script(pc):
        s = pc.s
        await pc.ask("اكتب")
        s.open_question = s.open_question._replace(t=s.open_question.t - 20)
        s.question_moves(1)
        assert s.clock.now() - s.open_question.t < 5
        s.open_question = s.open_question._replace(t=s.open_question.t - 20)
        s.question_moves(1)  # another reply of the voice does not make it longer
        assert s.clock.now() - s.open_question.t > 15
        s.question_moves(2)
        assert s.clock.now() - s.open_question.t < 5
        s.open_question = s.open_question._replace(t=s.open_question.t - 31, step=0)
        s.question_moves(1)
        assert s.clock.now() - s.open_question.t > 30  # over is over

    play(monkeypatch, script)


def test_a_stop_ends_the_question(monkeypatch):
    async def script(pc):
        await pc.ask("اكتب")
        await pc.s.stop(why="the user said stop")
        assert pc.s.open_question is None

    play(monkeypatch, script)


# ------------------------------------------------------------ meant for the app?

SIDE_TALK = "أوصل المحادثة المباشرة"


@pytest.mark.parametrize(
    "text, sign",
    [
        (SIDE_TALK, False),
        ("نحل مشكلة تقطيع الصوت في الإعدادات", False),
        ("أحمد جاي بكرة", False),
        ("I was talking about the sound", False),
        ("أبغى أحجز طيارة لجدة", True),
        ("شوف لي سعر الايفون", True),
        ("لخص هذي الصفحة", True),
        ("سو لي جدول مبيعات", True),
        ("ممكن تحجز لي فندق", True),
        ("أبغاك ترد على سامي", True),
        ("وش الطقس اليوم", True),
        ("find me a cheap flight", True),
        ("busca un vuelo barato", True),  # the code does not read it, so it does not judge it
    ],
)
def test_signs_of_a_request(text, sign):
    assert fast.asks_for_something(text) is sign


async def hears(pc, text, linked=None):
    out = await pc.s.ask(text, heard=True, linked=linked)
    if "task_id" in out:
        reader = asyncio.ensure_future(_serve(pc))
        await asyncio.wait_for(asyncio.shield(pc.s.job), 5)
        reader.cancel()
        await asyncio.gather(reader, return_exceptions=True)
    return out


def test_side_talk_is_asked_about_and_nothing_starts(monkeypatch):
    async def script(pc):
        out = await hears(pc, SIDE_TALK)
        assert out["task_id"] in pc.s.asked
        assert pc.s.open_question.waits == MEANT and "تقصدني" in pc.s.open_question.question
        await hears(pc, "لا")
        assert pc.s.open_question is None

    assert play(monkeypatch, script, planner='done "ok"\n') == []


def test_a_yes_starts_what_was_heard(monkeypatch):
    async def script(pc):
        await hears(pc, SIDE_TALK)
        await pc.ask("نعم")
        assert pc.s.tasks.recent(1)[0].title == SIDE_TALK

    assert play(monkeypatch, script, planner='done "ok"\n')


def test_one_unknown_word_is_asked_about_by_name(monkeypatch):
    async def script(pc):
        await hears(pc, "الفاتورة")
        assert pc.s.open_question.question == "سمعت: «الفاتورة». وش تبغى فيه؟"

    assert play(monkeypatch, script, planner='done "ok"\n') == []


def test_typed_words_are_never_asked_about(monkeypatch):
    async def script(pc):
        await pc.ask(SIDE_TALK)
        assert pc.s.open_question is None

    assert play(monkeypatch, script, planner='done "ok"\n')


def test_a_linked_command_is_a_sign(monkeypatch):
    async def script(pc):
        lines, _ = await voice(pc, "الشاشة الفاضية قدامي", "desktop")
        assert lines == ["window desktop"]

    play(monkeypatch, script)


@pytest.mark.parametrize("text", ["يلا", "طيب", "يلا طيب", "ok"])
def test_yalla_alone_starts_nothing(monkeypatch, text):
    async def script(pc):
        assert (await hears(pc, text)) == {"nothing": True}
        assert pc.s.current is None

    assert play(monkeypatch, script, planner='done "ok"\n') == []


# ------------------------------------------------------------ whose words were sent


def test_words_that_come_after_their_tool_call_were_sent():
    h = Heard()
    h.send()  # the tool call overtakes the words it was made for
    h.piece("سكر", False)
    h.piece("سكر النافذة", True)
    h.answer()
    assert not h.waits()


def test_words_before_the_tool_call_were_sent_and_words_after_the_turn_were_not():
    h = Heard()
    h.piece("سكر النافذة", False)
    h.send()
    h.piece("سكر النافذة", True)
    h.answer()
    assert not h.waits()
    h.piece("كبر النافذة", True)
    h.answer()
    assert h.waits()


def test_words_over_a_cut_reply_are_a_new_turn():
    h = Heard()
    h.piece("سكر النافذة", True)
    h.send()
    h.cut()
    h.piece("كبر النافذة", True)
    h.answer()
    assert h.waits()


def test_google_words_are_whole_when_the_reply_ends():
    from windolive.live.gemini import GeminiLiveBackend

    def heard(text):
        return {"serverContent": {"inputTranscription": {"text": text}}}

    done = {"serverContent": {"turnComplete": True}}

    async def finals(*messages):
        class Session:
            left = list(messages)

            async def recv_message(self):
                from windolive.providers.base import ProviderError

                if not self.left:
                    raise ProviderError("end")
                return self.left.pop(0)

        b = GeminiLiveBackend.__new__(GeminiLiveBackend)
        b.session = Session()
        out = [e async for e in b.events()]
        return [(e.text, e.late) for e in out if e.kind == "transcript_in" and e.final]

    go = lambda *m: asyncio.run(finals(*m))  # noqa: E731
    assert go(heard("سكر "), heard("النافذة"), done, done) == [("سكر النافذة", True)]
    # The end of a reply that was cut off says nothing about the new words.
    cut = {"serverContent": {"interrupted": True}}
    assert go(cut, heard("سكر "), done, heard("الصوت"), done) == [("سكر الصوت", True)]
    # A provider that says so itself is believed, once.
    told = {"serverContent": {"inputTranscription": {"text": "x", "finished": True}}}
    assert go(told, done) == [("x", False)]


def test_eeh_is_a_yes_and_with_a_question_mark_it_is_what():
    assert fast.is_yes("إيه") and fast.is_yes("ايه نعم")
    assert not fast.is_yes("إيه؟") and not fast.is_yes_or_no("ايه?") and not fast.is_yes("ايه ده")


@pytest.mark.parametrize("spoken", [True, False])
def test_stop_after_shall_i_go_on_is_a_no(monkeypatch, spoken):
    from windolive.server import session

    monkeypatch.setattr(session, "LONG_TURNS", 3)

    async def script(pc):
        await pc.ask("رتب لي الصفحات كلها", wait=60)
        assert pc.said[-1].endswith("أكمل؟")
        ran = list(pc.lines)
        if spoken:
            await pc.s.stop(why="the user said stop")
        else:
            await pc.ask("وقف")
            assert "وقفت هنا" in pc.said[-1]
        assert pc.lines == ran, "nothing more runs"
        assert pc.s.paused_job is None and pc.s.open_question is None, "a later yes goes on with nothing"

    play(monkeypatch, script, planner=[f'window front "صفحة {i}"\n' for i in range(9)], decider="local")


# ------------------------------------------- 0.9.19 on the owner's laptop, 25 December

HEARD = "أيوه، نافذة مفكرة جديدة"


@pytest.mark.parametrize(
    "again",
    [HEARD, "نافذة مفكرة جديدة", "نعم، نافذة مفكرة جديدة", "نعم", "أيوه موافق"],
)
def test_the_request_sent_again_after_the_question_is_the_yes(monkeypatch, again):
    async def script(pc):
        await hears(pc, HEARD)
        assert pc.s.open_question.waits == MEANT
        pc.s.question_moves(1)  # the voice has asked it
        await hears(pc, again)
        assert pc.s.open_question is None
        assert pc.s.tasks.recent(1)[0].title == HEARD

    assert len(play(monkeypatch, script, planner='say "هذي هي"\ndone "ok"\n')) == 1


def test_a_copy_sent_before_the_question_was_spoken_is_no_yes(monkeypatch):
    async def script(pc):
        await hears(pc, HEARD)
        await hears(pc, HEARD)
        assert pc.s.open_question.waits == MEANT
        await hears(pc, "لا")
        assert pc.s.open_question is None

    assert play(monkeypatch, script, planner='done "ok"\n') == []


def test_a_yes_with_the_request_in_other_words_runs_those_words(monkeypatch):
    async def script(pc):
        await hears(pc, SIDE_TALK)
        pc.s.question_moves(1)
        await hears(pc, "أيوه، المحادثة الصوتية")
        assert pc.s.tasks.recent(1)[0].title == "المحادثة الصوتية"

    assert len(play(monkeypatch, script, planner='say "هذي هي"\ndone "ok"\n')) == 1


def test_other_side_talk_after_the_question_is_asked_about_itself(monkeypatch):
    async def script(pc):
        await hears(pc, SIDE_TALK)
        pc.s.question_moves(1)
        await hears(pc, "أحمد جاي بكرة")
        assert "أحمد جاي بكرة" in pc.s.open_question.question

    assert play(monkeypatch, script, planner='done "ok"\n') == []


def test_an_answer_to_do_you_mean_is_never_asked_whether_it_was_meant(monkeypatch):
    async def script(pc):
        await voice(pc, "افتح لي واحدة جديدة", "new_window", sure=False)
        assert "تقصد" in pc.s.open_question.question
        await hears(pc, HEARD)
        assert not any("تقصدني" in s for s in pc.said)

    assert len(play(monkeypatch, script, planner='say "هذي هي"\ndone "ok"\n')) == 1


@pytest.mark.parametrize(
    "text",
    [
        "لا، أبغى تفتح مفكرة جديدة باسم جديد عشان نكتب عليها.",
        "طيب ممكن تحفظها في ملف على سطح المكتب؟",
        "أيوه، ممكن تحفظها في ملف على سطح المكتب.",
        "احفظها في ملف على سطح المكتب",
        "احفظها",
        "احفظيها",
        "تخطى الإعلان",
        "أيوه، اضغط F",
        "أنا قلت لك تضغط F11.",
        "انزل لتحت",
        "لا تسكر البرنامج",
    ],
)
def test_clear_requests_from_his_log_are_never_asked_about(text):
    assert fast.asks_for_something(text)


@pytest.mark.parametrize(
    "text",
    [
        "كتبت له أمس الرسالة",
        "نزلت من البيت",
        "تقطيع الصوت مزعج",
        "تسجيل الشاشة كان ممتاز",
        "أنا رايح السوق",
        "تمام الموضوع",
    ],
)
def test_talk_with_a_word_like_a_verb_is_still_talk(text):
    assert not fast.asks_for_something(text)


@pytest.mark.parametrize(
    "text, rest",
    [
        ("نعم", ""),
        ("أيوه، اضغط F", "اضغط F"),
        ("نعم نعم افتح كروم", "افتح كروم"),
        ("لا، افتح", None),
        ("افتح كروم", None),
    ],
)
def test_what_follows_a_yes(text, rest):
    assert fast.after_yes(text) == rest
