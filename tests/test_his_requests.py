"""His own requests, as he said them, with every version.

Each line here is a request the owner made on his own laptop and marked "ما
فهمني", or one a live test found wrong (project notes: live-test-0.9.7 to
0.9.10). A bug fixed once cannot come back unnoticed: the request, and the
command lines the brain must hand to the app for it, without any model.
`None`: it must NOT run as a direct command (the model plans it, with the
words as they were said).
"""

import asyncio

import pytest
from test_fast_flow import play

DIRECT = [
    # 0.9.10, marked by him.
    ("اعلي السطوع", ["window brighter"]),
    ("نقصي السطوع إلى 10%", ['window brightness "10"']),
    ("افتح تطبيق ويندو لايف", ["window settings"]),
    ("افتح لوحة التحكم", ['open "Control Panel"']),
    ("افتح البحث", ["press cmd+s"]),
    ("بحث ويندوز", ["press cmd+s"]),
    ("خانة البحث", ["press cmd+s"]),
    ("شغل البلوتوث", ["window bluetooth_on"]),
    ("قفل تطبيق ChatGPT", ['window close "ChatGPT"']),
    ("افتح المفكرة المفتوحة حالياً", ['window front "Notepad"']),
    ("ممكن تخفي أيقونات سطح المكتب؟", ["window hide_icons"]),
    ("إظهار أيقونات سطح المكتب", ["window show_icons"]),
    ("الآن أظهر أيقونات", ["window show_icons"]),
    # 0.9.7 to 0.9.9 live tests.
    ("افتح التنزيلات", ['open "Downloads"']),
    ("افتح الاوتلوك", ['open "Outlook"']),
    ("ابحث في ايدج عن الطقس", ['open "Edge search الطقس"']),
    ("افتح مايكروسوفت ستور وابحث عن واتساب", ['open "Microsoft Store search واتساب"']),
    ("خلي الصوت 30", ['window volume "30"']),
    ("نزلي السطوع", ["window dimmer"]),
    ("سجل الشاشة", ["window record_start"]),
    ("قفل برنامج الرسام", ['window close "Paint"']),
    ("افتح المفكرة واكتبي مرحبا", ['open "Notepad"', "press control+n", 'type "مرحبا"']),
    # 0.9.11, from his "آخر المشاكل" page and his words on the call.
    ("اظهر سطح المكتب", ["window desktop"]),
    ("افتح لي النوافذ المنبثقة كلها", ["press win+tab"]),
    ("اخفي شاشة ابدأ", ['window close "Start"']),
    ("قفل قائمة ابدأ", ['window close "Start"']),
    ("تسجيل الشاشة.", ["window record_start"]),
    ("سجل الشاشة بأداة القصاصة.", ["window record_start"]),
    ("افتح لي الإيميل.", ['open "https://mail.google.com"']),
    ("افتحي كروم", ['open "Chrome profile ?"']),
    (
        "اكتب رسالة الى sami@example.com وقل فيها نتقابل بكرة",
        [
            'open "https://mail.google.com/mail/?view=cm&fs=1&to=sami%40example.com'
            '&body=%D9%86%D8%AA%D9%82%D8%A7%D8%A8%D9%84%20%D8%A8%D9%83%D8%B1%D8%A9"'
        ],
    ),
    # 0.9.12, from the live test on his laptop.
    ("احذف مجلد التجربة", ['window delete_files "Files/التجربة"']),
    ("احذف مجلد التجربة من سطح المكتب", ['window delete_files "Desktop/التجربة"']),
    (
        "اكتب جيميل جديد عنوانه تجربة ونص مرحبا",
        [
            'open "https://mail.google.com/mail/?view=cm&fs=1'
            '&su=%D8%AA%D8%AC%D8%B1%D8%A8%D8%A9&body=%D9%85%D8%B1%D8%AD%D8%A8%D8%A7"'
        ],
    ),
    ("أغلق البلوتوث", ["window bluetooth_off"]),
    ("أنشئ مجلد جديد اسمه التجربة", ['open "Desktop new folder التجربة"']),
    ("أظهر نافذة متصفح إيدج", ['window front "Edge"']),
    ("وريني تسجيل الشاشة", ['open "last recording"']),
    ("وش تتذكر عني", ["window memory"]),
    # 0.9.13, his own test (invented names).
    ("سوي مجلد فاضي اسمه رحلة", ['open "Desktop new folder رحلة"']),
    ("افتح مفكرة جديدة واكتب مرحبا يا عالم", ['open "Notepad"', "press control+n", 'type "مرحبا يا عالم"']),
    # 0.9.16: "again" at the end went to the model, which ran it twice.
    ("أظهر الأيقونات من جديد", ["window show_icons"]),
    ("اخف الأيقونات مرة ثانية", ["window hide_icons"]),
    # 0.9.16: the folder of the recordings, not the video.
    ("افتح المجلد الذي تم حفظ تسجيل الشاشة فيه", ['open "recordings folder"']),
    ("افتح المجلد الذي يحتوي على تسجيلات الشاشة", ['open "recordings folder"']),
]

# Never a direct command: a negation, a question about the screen, a job
# that needs eyes. The model gets the words as they were said.
PLANNED = [
    "لا تفتح كروم، افتح فايرفوكس",
    "اكتب مصطفى بالقلم في برنامج الرسام",
    "أكمل رسم الشجرة في برنامج الرسام بشكل أوضح",
    "اختر عدم الحفظ لقفل برنامج الرسام",
    # 0.9.11: these were looked up as the name of a program, or a search was
    # run that named his own browser profile and a second job.
    "افتح كنترول آر",
    "افتح نافذة التشغيل",
    "ارسل لي رسالة.",
    "ابحث عن تذاكر سفر للرياض باستخدام بروفايل كروم الخاص بـ Sample Name",
    "ابحث عن تذاكر سفر من جدة إلى الدمام وشوف أرخص تذكرة.",
    "رجع الكروم اللي كنت فاتحه قبل شوية وقفل قائمة ابدأ.",
    # 0.9.12: Win+Tab shows windows, not tabs; with no browser in front the
    # tab list has no meaning, so the model sees the screen first.
    "وريني التبويبات كلها",
    "احذف الملف وفرغ السلة",
    "اكتب ايميل لسامي وقل له كلام حلو من عندك",
    # 0.9.16: "again" after one word is not that word's command ("start
    # over" is not the Start menu).
    "ابدأ من جديد",
    # His choice on the card: "do a search" with nothing named looks at the
    # screen first; only "open the search" opens the search of Windows.
    "سو بحث",
    "سوي بحث",
    "اعمل بحث",
    # 0.9.16: the profile to use is not words to search for, with the browser
    # named first too.
    "افتح كروم وابحث عن تذكرة طيران من جدة إلى تبوك باستخدام بروفايل كروم الخاص ب سامي",
]


@pytest.mark.parametrize(("said", "lines"), DIRECT, ids=[s for s, _ in DIRECT])
def test_his_request_runs_directly_and_exactly(monkeypatch, said, lines):
    async def script(pc):
        assert await pc.ask(said) == lines
        assert not pc.problems

    play(monkeypatch, script)


@pytest.mark.parametrize("said", PLANNED, ids=PLANNED)
def test_his_request_is_left_to_the_planner(monkeypatch, said):
    async def script(pc):
        ran = await pc.ask(said, wait=20)
        assert ran == [], ran

    play(monkeypatch, script, planner='done "ok"\n', decider="local")


def test_the_timed_request_runs_its_second_half_later(monkeypatch):
    """«شغل البلوتوث، وخليه شغال لمدة دقيقتين، ثم قفله»: on now, off on a
    timer; 0.9.10 turned it off three seconds later and said two minutes."""

    async def script(pc):
        assert await pc.ask("شغل البلوتوث، وخليه شغال لمدة دقيقتين، ثم قفله") == ["window bluetooth_on"]
        (timer, plan, _), *_ = pc.s._later
        assert plan.lines == ("window bluetooth_off",)
        left = timer.when() - asyncio.get_running_loop().time()
        assert 115 <= left <= 120, left

    play(monkeypatch, script)


def test_stop_and_undo_are_never_queued_or_planned(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات")
        assert pc.s.plain_done, "a direct command that ran is answered with a word, not a sentence"
        assert await pc.ask("تراجع") == ['window minimize "Downloads"']

    play(monkeypatch, script)


# ----------------------------------------------------- 0.9.11, on his laptop


def test_a_long_arabic_search_is_one_line_that_runs(monkeypatch):
    """«ابحث عن تذاكر سفر ...»: the link was over the 200 characters a line
    could hold, and the whole job failed as "invalid command batch"."""

    async def script(pc):
        (line,) = await pc.ask("ابحث عن تذاكر سفر رخيصة من جدة إلى الدمام يوم الخميس")
        assert line.startswith('open "https://') and len(line) > 200, line
        assert not pc.problems

    play(monkeypatch, script)


@pytest.mark.parametrize(
    ("said", "seconds"),
    [
        ("تسجيل الشاشة لمدة دقيقة.", 60),
        ("سجل الشاشة بأداة القصاصة لمدة نص دقيقة.", 30),
        ("سجل الشاشة بأداة القصاصة لمدة نصف دقيقة وحدد الشاشة كاملة.", 30),
    ],
)
def test_a_recording_for_a_time_starts_and_ends_by_itself(said, seconds):
    """The model started the recorder and told him to stop it himself."""
    from windolive import fast

    plan, why = fast.plan(said, platform="windows")
    assert plan is not None, why
    assert plan.lines[0] == "window record_start" and plan.lines[-1] == "window record_stop"
    assert sum(int(x.split()[1]) for x in plan.lines[1:-1]) == seconds * 1000


def test_a_message_is_written_in_gmail_and_never_sent(monkeypatch):
    """«ادخل على الجيميل واكتب رسالة إلى ...»: the model pressed a numbered
    button that had moved, then opened another browser profile."""
    from urllib.parse import parse_qs, urlsplit

    from windolive.commands import parse_line
    from windolive.fast import speak

    said = (
        "ادخل على الجيميل واكتب رسالة إلى البريد sami@example.com ومحتواها وافقنا على المشروع ويلا كمل، المشروع جديد."
    )

    async def script(pc):
        (line,) = await pc.ask(said)
        link = parse_line(line).args["text"]
        q = parse_qs(urlsplit(link).query)
        assert link.startswith("https://mail.google.com/mail/?view=cm") and q["to"] == ["sami@example.com"]
        assert q["body"] == ["وافقنا على المشروع ويلا كمل، المشروع جديد."]
        # What he wrote is never repeated in a step's words.
        assert speak.step(line, True) == "فتح رسالة جديدة"
        assert not pc.problems

    play(monkeypatch, script)


@pytest.mark.parametrize(
    "said",
    [
        "ارسل رسالة الى sami@example.com و omar@example.com",  # two people
        "ارسل رسالة الى sami@example.com بكرة الصبح",  # a time: not the text
        "احذف رسالة sami@example.com",
        "ارسل رسالة لسامي وقل له نتقابل بكرة",  # a name: who it is, is never guessed
    ],
)
def test_a_message_that_is_not_plainly_one_address_is_not_written_directly(said):
    from windolive.fast import mail

    assert mail.compose(said) is None


def test_an_address_is_not_a_preferred_mail_program():
    """His memory held "my mail is <an address>", and "افتح لي الإيميل" then
    looked for a program with that name."""
    from windolive.fast import mine

    m = mine.Mine(None)
    assert mine.told("ايميلي هو sami@example.com") is None
    m._entries.append({"kind": "prefer", "what": "mail", "mean": "sami@example.com", "uses": 0, "last": 0})
    assert m.apply("افتح لي الإيميل") == ("افتح لي الإيميل", [])
    assert m.add({"kind": "prefer", "what": "browser", "mean": "Edge"}) == ""
    assert m.apply("افتح المتصفح")[0] == "افتح Edge"


def test_the_desktop_is_not_switched_back_by_the_model(monkeypatch):
    """He asked for the desktop, it showed, and seconds later the windows
    came back: the model pressed Win+D, which is a switch, a second and a
    third time."""

    async def script(pc):
        ran = await pc.ask("خلني اطالع خلفيه الجهاز شوي", wait=20)
        assert ran == ["window desktop"], ran

    built = play(monkeypatch, script, planner=["press win+d\n", 'window desktop\ndone "تم"\n'], decider="local")
    assert "window desktop" in str(built[1][-1])


def test_an_english_answer_to_an_arabic_request_is_asked_for_in_arabic_once(monkeypatch):
    async def script(pc):
        await pc.ask("وش اسم البرنامج اللي قدامي بالضبط", wait=20)
        said = " ".join(pc.said)
        assert "Please stop" not in said and "اسمه المفكرة" in said, pc.said

    built = play(
        monkeypatch,
        script,
        planner=[
            'say "Please stop the recording after half a minute."\n',
            'say "اسمه المفكرة"\ndone "قلت له الاسم"\n',
        ],
        decider="local",
    )
    assert "in Arabic" in str(built[1][-1])


def test_a_job_that_worked_the_same_way_twice_runs_directly_the_third_time(tmp_path):
    """A request the model planned into checked lines (open, window) is kept
    after the second identical success, never after one: a weak model's plan
    can end "done" and be wrong."""
    from windolive.fast import learned

    p = learned.Phrases(tmp_path / learned.FILE_NAME)
    said, key = "جهز لي مكان الشغل", "جهز مكان شغل"
    lines = ['open "Notepad"', 'window left "Notepad"', 'done "ok"']
    assert not p.learn(key, said, lines) and p.lookup(key) is None
    # Another way the next time: counted from the start again.
    assert not p.learn(key, said, ['open "Paint"'])
    assert not p.learn(key, said, lines) and p.lookup(key) is None
    assert p.learn(key, said, lines)
    assert p.lookup(key) == ('open "Notepad"', 'window left "Notepad"')
    # Read back from the file as it was kept.
    assert learned.Phrases(tmp_path / learned.FILE_NAME).lookup(key) == p.lookup(key)
    # "No, not that": gone, and not learned back while it is blocked.
    p.block(key)
    assert p.lookup(key) is None and not p.learn(key, said, lines)


@pytest.mark.parametrize(
    "lines",
    [
        ["click 10 10"],
        ['type "hello"'],
        ["press cmd+d"],
        ['window close "Notepad"'],
        ['open "https://example.com/search?q=one+time+words"'],
        ['open "Chrome profile ?"'],
    ],
)
def test_what_is_never_kept_as_a_recipe(tmp_path, lines):
    from windolive.fast import learned

    p = learned.Phrases(tmp_path / learned.FILE_NAME)
    for _ in range(3):
        assert not p.learn("سوي شي غريب", "سوي الشي الغريب", lines)
    assert p.lookup("سوي شي غريب") is None
    for said in ("لا تفتح المفكرة", "ليش المفكرة مفتوحة؟"):
        assert learned.recipe(said, ['open "Notepad"']) is None
