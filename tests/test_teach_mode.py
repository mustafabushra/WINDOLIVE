"""Teaching: a lesson said in words, a job shown once, and what is never
claimed. All of it from the 0.9.9 live test, where "learned" was said about
lessons that nobody had saved."""

import asyncio
from types import SimpleNamespace

import pytest

from brain_host import as_brain_host
from test_fast_flow import play
from windolive import fast
from windolive.commands import parse_line
from windolive.fast import teach, ways
from windolive.live.agent import LiveAgent
from windolive.live.memory import Memory
from windolive.safety.gate import POWER_REASON, SafetyGate, power_name

LESSON = "شوف الآن لما أقول لك افتح الأوتلوك تروح على سطح المكتب وتكتب أوتلوك"


@pytest.mark.parametrize(
    "said, phrase, means",
    [
        (LESSON, "افتح الأوتلوك", "تروح على سطح المكتب وتكتب أوتلوك"),
        ("طيب اسمع، إذا قلت الشغل افتح التنزيلات", "الشغل", "افتح التنزيلات"),
        ("بعلمك شي: إذا قلت الشغل افتح التنزيلات", "الشغل", "افتح التنزيلات"),
        ("ok look, when I say work, open downloads", "work", "open downloads"),
    ],
)
def test_a_lesson_is_heard_with_the_words_before_it(said, phrase, means):
    assert teach.parse(said) == (phrase, means)


@pytest.mark.parametrize(
    "said, name",
    [
        ("وضع التعليم", ""),
        ("شغل وضع التعليم", ""),
        ("راقبني", ""),
        ("بعلمك شي", ""),
        ("teach mode", ""),
        ("بعلمك كيف أفتح التقرير", "أفتح التقرير"),
        ("شوفني وأنا أسوي تقرير الإعلانات", "أسوي تقرير الإعلانات"),
        ("watch me do the weekly report", "the weekly report"),
        ("افتح التعليم", None),
        ("شوف الفيديو", None),
        ("افتح موقع التعليم", None),
        ("سكر كروم", None),
        (LESSON, None),
    ],
)
def test_asking_for_teach_mode(said, name):
    assert teach.watch(said) == name


def test_teach_mode_is_one_line_for_the_app(monkeypatch):
    async def script(pc):
        assert await pc.ask("وضع التعليم") == ["window teach"]
        assert await pc.ask("بعلمك كيف أسوي التقرير") == ['window teach "أسوي التقرير"']

    play(monkeypatch, script)


def test_my_lessons_opens_the_page(monkeypatch):
    async def script(pc):
        for said in ("افتح دروسي", "وريني دروسي", "دروسي", "show me my lessons"):
            assert await pc.ask(said) == ["window lessons"], said
        assert await pc.ask("وش تعلمت مني؟") == []

    play(monkeypatch, script)
    for other in ("افتح دروس الرياضيات", "دروسي في اليوتيوب", "open lessons", "ابحث عن دروسي"):
        assert not teach.opens_page(other), other


def test_a_lesson_never_makes_a_fast_command_slow(monkeypatch):
    async def script(pc):
        assert await pc.ask(LESSON) == []
        assert "تعلمت" not in pc.said[-1] and "احفظها" in pc.said[-1]
        assert await pc.ask("افتح الأوتلوك") == ['open "Outlook"']
        assert await pc.ask(LESSON) == []
        await pc.ask("احفظها")
        assert pc.said[-1].startswith("تعلمت: «افتح الأوتلوك»")
        assert pc.s.fast_phrases().meaning(fast.key_of("افتح الأوتلوك")) == "تروح على سطح المكتب وتكتب أوتلوك"

    play(monkeypatch, script)


def test_a_lesson_that_is_kept_says_so_and_works(monkeypatch):
    async def script(pc):
        await pc.ask("طيب إذا قلت الشغل افتح التنزيلات")
        assert pc.said[-1].startswith("تعلمت:")
        assert await pc.ask("الشغل") == ['open "Downloads"']

    play(monkeypatch, script)


def test_a_lesson_nobody_understood_is_not_claimed(monkeypatch):
    async def script(pc):
        assert await pc.ask("لما أقول لك الشغل") == []
        assert pc.said[-1].startswith("ما حفظت شي")

    assert play(monkeypatch, script, planner='done "تم تسجيل التعليمات"\n') == []


def test_the_voice_cannot_keep_a_lesson_as_a_note(tmp_path):
    memory = Memory(tmp_path / "memory.json")
    memory.remember("يحب كروم")
    memory.remember(LESSON)  # by an older version
    assert memory.about_the_user() == ["يحب كروم"]
    assert "أوتلوك" not in memory.prompt_block()
    me = SimpleNamespace(memory=memory, s=None)
    out = asyncio.run(LiveAgent.tool_remember(me, LESSON.replace("شوف الآن ", "")))
    assert out["ok"] is False and "NOT saved" in out["error"]
    assert len(memory.load()["facts"]) == 2


# ---------------------------------------------------------- a job shown once
def el(role, title, x=10, y=20, **kw):
    return dict(role=role, title=title, x=x, y=y, w=30, h=20, enabled=True, **kw)


STEPS = ['open "Reports"', 'click @"Search edit"', 'type "ads"', 'click @"Export button"']


def shown(monkeypatch, tmp_path, script, screen, name="تقرير الإعلانات", steps=STEPS, **kw):
    Memory.in_data_dir(tmp_path).learn(name, list(steps), shown=True)

    async def go(pc):
        f = pc.s.ring.newest()
        pc.s.capabilities = [*pc.s.capabilities, "ax.query"]
        pc.frame, pc.screen = [f.width, f.height], screen
        await script(pc)

    return play(monkeypatch, go, memory=True, data_dir=str(tmp_path), **kw)


def test_a_shown_job_is_done_by_its_name_without_a_model(monkeypatch, tmp_path):
    async def script(pc):
        for said in ("سوّ تقرير الإعلانات", "تقرير الإعلانات"):
            assert await pc.ask(said) == ['open "Reports"', "press #2", 'type "ads"', "press #1"]
            assert not pc.problems

    screen = [el("button", "Export", x=70), el("textfield", "Search")]
    assert shown(monkeypatch, tmp_path, script, screen, planner='done "x"\n') == []


def test_a_job_named_with_a_whole_teaching_sentence_is_asked_for_by_its_phrase(monkeypatch, tmp_path):
    """0.9.10 on his PC: the job was named "لما أقول X، Y". Saying X went to
    the model, which pressed something else and called it done."""

    async def script(pc):
        for said in ("وضع الدراسة", "شغل وضع الدراسة", "سوّ وضع الدراسة"):
            assert await pc.ask(said) == ['open "Reports"', "press #2", 'type "ads"', "press #1"], said
        assert not pc.problems

    screen = [el("button", "Export", x=70), el("textfield", "Search")]
    name = "لما أقول وضع الدراسة، افتح التقارير وابحث عن الإعلانات"
    assert shown(monkeypatch, tmp_path, script, screen, name=name, planner='done "x"\n') == []
    assert ways.named("وضع القراءة", [dict(name=name, steps=STEPS, shown=True)]) is None


def test_a_step_that_is_not_there_goes_to_the_planner_with_the_rest(monkeypatch, tmp_path):
    monkeypatch.setattr("windolive.server.fast_session.FIND_S", 0.1)

    async def script(pc):
        assert await pc.ask("سوّ تقرير الإعلانات") == ['open "Reports"', "press #1", 'type "ads"']

    built = shown(monkeypatch, tmp_path, script, [el("textfield", "Search")], planner='done "x"\n')
    assert "Export button" in str(built[0]) and "Steps the user showed" in str(built[0])


def test_the_users_password_is_the_users(monkeypatch, tmp_path):
    steps = ['open "Bank"', 'click @"Password edit"', 'say "Type your password here, then say continue"', "press tab"]

    async def script(pc):
        assert await pc.ask("افتح حسابي") == ['open "Bank"', "press #1"]
        assert "كلمة السر" in pc.said[-1]
        assert await pc.ask("كمل") == ["press tab"]

    shown(monkeypatch, tmp_path, script, [el("textfield", "Password")], name="افتح حسابي", steps=steps)


def test_sending_in_a_shown_job_still_asks(monkeypatch, tmp_path):
    async def script(pc):
        pc.approve = False
        assert await pc.ask("سوّ تقرير الإعلانات") == []
        assert len(pc.confirms) == 1

    shown(monkeypatch, tmp_path, script, [el("button", "Send")], steps=['click @"Send button"', 'open "Reports"'])


def test_what_live_keeps_on_its_own_is_not_done_blindly(tmp_path):
    m = Memory(tmp_path / "memory.json")
    m.learn("تقرير الإعلانات", ['open "A"', 'open "B"'])
    assert ways.named("تقرير الإعلانات", m.load()["ways"]) is None
    m.learn("تقرير الإعلانات", ['open "A"'], shown=True)
    m.learn("تقرير الإعلانات", ['open "B"'])
    assert ways.named("سوي تقرير الإعلانات", m.load()["ways"])["steps"] == ['open "A"']
    assert ways.named("سوي تقرير", m.load()["ways"]) is None


def test_the_control_is_the_one_with_that_name():
    def table(*names):
        return SimpleNamespace(elements={i: el("button", n) for i, n in enumerate(names, 1)})

    assert ways.find("Save button", table("Save as", "Save")) == 2
    assert ways.find("Save as زر", table("Save as", "Save")) == 1
    assert ways.find("Save button", table("Save", "Save")) is None
    assert ways.find("Save button", table("Sav", "Export")) is None


# ------------------------------------------------------- the PC's own power
def test_a_guess_never_puts_the_pc_to_sleep(monkeypatch):
    """ "قفل لي ساعتين وارجع" became Win+X, U, S with no question."""

    async def script(pc):
        assert await pc.ask("قفل لي ساعتين وارجع") == []
        assert not pc.confirms

    built = play(monkeypatch, script, planner=["press win+x\npress u\npress s\n", 'say "وش تقصد؟"\ndone "سألت"\n'])
    assert "was not run" in str(built[1])


def test_sleep_by_the_menu_asks_once_and_no_means_no(monkeypatch):
    async def script(pc):
        pc.approve = False
        assert await pc.ask("نوّم الجهاز وحطه في وضع السكون") == ["press win+x"]
        assert len(pc.confirms) == 1 and "ينوّمه" in pc.confirms[0]["question"]

    play(monkeypatch, script, planner="press win+x\npress u\npress s\n")


@pytest.mark.parametrize("confirmations", [True, False])
def test_power_asks_whatever_the_settings(monkeypatch, confirmations):
    as_brain_host(monkeypatch, "windows")

    async def go():
        asked = []

        async def yes(cmd, v):
            asked.append((cmd.raw, v.reason))
            return True

        g = SafetyGate(None, platform="windows", live=True, confirm=yes, confirmations=confirmations, mode="off")
        for line in ("press win+x", "press down", "press u", "press s", "press a"):
            assert (await g.check(parse_line(line))).action == "allow"
        assert asked == [("press u", POWER_REASON)]
        asked.clear()
        for line in ("press win+x", "press escape", "press u"):
            await g.check(parse_line(line))
        assert asked == []

    asyncio.run(go())


@pytest.mark.parametrize(
    "name",
    ["Sleep", "Shut down", "Restart", "Update and restart", "Sign out", "إيقاف التشغيل", "إعادة التشغيل", "سكون"],
)
def test_power_buttons_by_name(name):
    assert power_name(name)


@pytest.mark.parametrize("name", ["Sleep music", "Restart video", "Open", "تشغيل", "الخروج من ملء الشاشة"])
def test_other_buttons_are_not_power(name):
    assert not power_name(name)
