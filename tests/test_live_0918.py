"""What went wrong on his PC with 0.9.18 (25 December 2026), one test each."""

import asyncio
import json
from datetime import datetime
from types import SimpleNamespace

import pytest
from brain_host import as_brain_host
from test_fast_flow import play
from test_numbers import button, ready

from windolive import fast
from windolive.brain.loop import SAVES
from windolive.clock import spoken_time
from windolive.commands import parse_line
from windolive.decide.local import LocalDecider
from windolive.fast import figures
from windolive.safety.gate import SafetyGate, Verdict
from windolive.server import broker
from windolive.server.broker import Broker
from windolive.server.dispatch import found_file
from windolive.server.job import FAILED, OK, Job

# -------------------------------------------- the text that nobody gave


@pytest.mark.parametrize(
    "said",
    [
        "اكتب",
        "اكتب في المفكرة",
        "اكتب لي في الوورد",
        "افتح المفكرة واكتب",
        "افتح المفكرة واكتب فيها",
        "افتح المفكرة، اكتب فيها",
        "اكتب في ملف جديد",
        "اكتب في المفكرة واحفظ الملف",
        "اكتب هنا",
        "open notepad and write",
        "write in notepad",
    ],
)
def test_a_request_to_write_that_does_not_say_what(said):
    assert fast.lacks_object(said) == "write"


@pytest.mark.parametrize(
    "said",
    [
        "اكتب مرحبا",
        "اكتب في المفكرة مرحبا",
        "اكتب في المفكرة، مرحبا",
        "اكتب في المفكرة: مرحبا",
        "افتح المفكرة واكتب فيها مرحبا",
        "اكتب المفكرة",
        "اكتب في الوورد تقرير عن البحر",
        "اكتب لي فيها شي",
        "انسخ السعر واكتبه",
        "انسخ السعر واكتب في المفكرة",
        "ابحث عن سعر التذكرة واكتب في المفكرة",
        "اكتب «في المفكرة»",
        "افتح المفكرة",
        "سو بحث",
    ],
)
def test_a_request_that_says_what_or_where_it_comes_from(said):
    assert fast.lacks_object(said) is None


@pytest.mark.parametrize(
    "said, orders",
    [
        ("غير اسم الملف إلى تجربة واضغط حفظ", True),
        ("اضغط زر الحفظ", True),
        ("اضغط على الحفظ", True),
        ("احفظ الملف", True),
        ("اكتب مرحبا واحفظه.", True),
        ("press save", True),
        ("اختر عدم الحفظ", False),
        ("اضغط عدم حفظ", False),
        ("سكر المفكرة ولا تحفظ", False),
        ("سكرها بدون حفظ", False),
        ("وين محفظة الصور", False),
        ("don't save", False),
    ],
)
def test_every_order_to_save_is_known_as_one(said, orders):
    assert bool(SAVES.search(said)) is orders


def task(pc):
    return pc.s.tasks.recent(1)[0]


def note(pc):
    return pc.s.tasks.notes(task(pc).id)[-1]


def test_nothing_starts_before_the_text_is_said(monkeypatch):
    """[finding 3] It wrote a greeting of its own and said "تمت الكتابة"."""

    async def script(pc):
        assert await pc.ask("اكتب في المفكرة") == []
        assert pc.said == ["وش أكتب لك؟"]

    play(monkeypatch, script, planner='open "Notepad"\ntype "السلام عليكم"\ndone "تمت الكتابة"\n', decider="local")


def test_the_planner_never_makes_up_the_text(monkeypatch):
    """The planner got the request after all: the code asks, once."""

    async def script(pc):
        pc.s.note_question("افتح كروم", "أي بروفايل؟")
        pc.observed['type "السلام عليكم"'] = {"via": "paste", "typed": "seen"}
        ran = await pc.ask("اكتب في المفكرة", wait=20)
        assert not [x for x in ran if x.startswith("type")]
        assert pc.said == ["وش أكتب لك؟"]
        assert pc.s.jobs.get(task(pc).id).outcome == "asked"
        assert pc.s.open_question[1:4] == ("اكتب في المفكرة", "وش أكتب لك؟", "text")

    play(monkeypatch, script, planner='type "السلام عليكم"\ndone "تمت الكتابة"\n', decider="local")


def test_the_text_may_stand_in_the_request_before_the_question(monkeypatch):
    async def script(pc):
        pc.s.note_question("اكتب مرحبا", "وين أكتبها؟")
        pc.observed['type "مرحبا"'] = {"via": "paste", "typed": "seen"}
        assert 'type "مرحبا"' in await pc.ask("اكتب في المفكرة", wait=20)

    play(monkeypatch, script, planner='type "مرحبا"\ndone "تم"\n', decider="local")


# ------------------------------------------------ a setting nobody spoke of


@pytest.mark.parametrize(
    "line",
    ['window brightness "+10"', "window mute", "press volumeup", 'window volume "50"', "window bluetooth_off"],
)
def test_a_setting_the_request_does_not_name_stays_as_it_is(monkeypatch, line):
    """[31] "إعدادات سطح المكتب" also made the screen brighter."""

    async def script(pc):
        ran = await pc.ask("جهز لي إعدادات سطح المكتب حقتي", wait=20)
        assert line not in ran and task(pc).id in pc.s.unseen

    play(monkeypatch, script, planner=[f'{line}\ndone "تم"\n', 'done "تم"\n'], decider="local")


@pytest.mark.parametrize(
    "said, line",
    [
        ("الشاشة مظلمة مرة ما أشوف زين", 'window brightness "+20"'),
        ("ما أسمع شي من الفيديو هذا", 'window volume "+20"'),
        ("خلي الجهاز صامت لين يخلص الاجتماع", "window mute"),
        ("السماعة ما تشتغل معي شوفها", "window bluetooth_on"),
    ],
)
def test_a_complaint_about_a_setting_names_it(monkeypatch, said, line):
    async def script(pc):
        assert line in await pc.ask(said, wait=20)

    play(monkeypatch, script, planner=f'{line}\ndone "تم"\n', decider="local")


def test_what_names_a_setting():
    from windolive.fast import levels

    assert levels.names(["وطيه", "شوي"], "sound")
    assert not levels.names(["ارفع", "الملف", "على", "الدرايف", "حق", "الشغل"], "sound")
    assert levels.changes(switch="Wi-Fi") == "wifi" and levels.changes(switch="Wide view") is None
    assert levels.changes(action="close") is None and levels.changes(keys=["control", "s"]) is None


# -------------------------------------------------------- the place he said


def test_what_is_made_goes_where_he_said(monkeypatch):
    async def script(pc):
        ran = await pc.ask("سو لي مجلد يناسب صور السفر على سطح المكتب", wait=20)
        assert ran == ['open "Desktop new folder السفر"']

    play(
        monkeypatch,
        script,
        planner=['open "Documents new folder السفر"\n', 'open "Desktop new folder السفر"\ndone "تم"\n'],
        decider="local",
    )


def test_no_place_said_is_left_to_the_planner(monkeypatch):
    async def script(pc):
        assert 'open "Documents new folder السفر"' in await pc.ask("سو لي مجلد يناسب صور السفر حقتي", wait=20)

    play(monkeypatch, script, planner='open "Documents new folder السفر"\ndone "تم"\n', decider="local")


# --------------------------------------------- "done" only for what he asked


def test_a_press_is_not_the_whole_request(monkeypatch):
    from windolive.fast import buttons, clean

    assert buttons.only_a_press(clean("اضغط على موافق").folded)
    assert not buttons.only_a_press(clean("حدد أحدث لقطة").folded)


def test_a_tick_in_the_apps_own_list_is_nothing_done(monkeypatch):
    """[32], and also when a hosted model judged the screen."""

    async def script(pc):
        await pc.ask("كمل الموضوع حق أمس", wait=20)
        assert task(pc).id in pc.s.unseen
        assert note(pc).startswith("ما سويت شي على الجهاز لهذا الطلب.")

    for decider in ("local", "fake"):
        play(monkeypatch, script, planner='done "تم تنفيذ المهمة"\n', decider=decider)


def test_a_question_still_gets_its_answer(monkeypatch):
    async def script(pc):
        await pc.ask("وش سعر التذكرة اللي قدامي؟", wait=20)
        assert note(pc).startswith("403 ريال")

    play(monkeypatch, script, planner='done "403 ريال"\n', decider="local")


def test_a_text_windolive_worded_is_told_back(monkeypatch):
    poem = "البحر أزرق والموج عالي"

    async def script(pc):
        pc.observed[f'type "{poem}"'] = {"via": "paste", "typed": "seen"}
        await pc.ask("اكتب قصيدة قصيرة عن الطبيعة", wait=20)
        assert f"كتبت: «{poem}»" in note(pc)

    play(monkeypatch, script, planner=f'press ctrl+n\ntype "{poem}"\ndone "تم"\n', decider="local")


# --------------------------------------------------- what the record backs


class Clock:
    t = 1000.0

    def __call__(self):
        return self.t


def test_an_older_close_does_not_back_a_new_claim():
    """[17] "قفلتها", about a request that failed, minutes after another close."""
    door = Broker(clock := Clock())

    def ended(said, state, *did):
        r = door.add(said, broker.VOICE)
        door.run(r, r.n)
        door.end(r, state)
        r.did = frozenset(did)

    ended("اقفل كروم", broker.DONE, "close")
    clock.t += 200
    spoke = clock.t
    assert door.backs("close", spoke)  # nothing new was asked: he may speak of that one
    ended("اقفل نافذة الطقس", broker.FAILED)
    assert not door.backs("close", spoke)
    ended("اقفل نافذة الطقس الثانية", broker.DONE, "close")
    assert door.backs("close", spoke)


def test_a_step_that_worked_under_another_name_was_done():
    job = Job(1, "x")

    def step(line, state):
        job.add(parse_line(line, width=100, height=100), state)

    step('window close "طقس الرياض"', FAILED)
    step('open "Excel"', FAILED)
    step("click 5 5", FAILED)
    step('window close "طقس الرياض - Google Chrome"', OK)
    step('open "Word"', OK)
    step("click 7 7", OK)
    assert [c.raw for c in job.never_done()] == ['open "Excel"']


def test_a_named_file_is_opened_by_its_name_before_any_click(monkeypatch):
    """[35] A blind double click, before the open line that worked."""

    async def script(pc):
        ran = await pc.ask("سكر المفكرة وافتح ملاحظة 1 واقرأ لي اللي فيها", wait=20)
        assert 'open "ملاحظة 1"' in ran and not [x for x in ran if x.startswith("double")]

    play(monkeypatch, script, planner=["double 50 50\n", 'open "ملاحظة 1"\ndone "تم"\n'], decider="local")


@pytest.mark.parametrize(
    "part, name",
    [
        ("افتح ملاحظة 1 واقرأ لي اللي فيها", "Files/ملاحظة 1"),
        ("افتح مجلد الرحلة", "Files/الرحلة"),
        ("افتح تقرير المبيعات", "Files/تقرير المبيعات"),
        ("افتح ملاحظة", ""),
        ("افتح القائمة الجانبية", ""),
        ("سكر ملاحظة 1", ""),
    ],
)
def test_which_file_a_part_of_a_request_opens(part, name):
    from windolive.fast import clean, named

    assert named.one_to_open(clean(part)) == name


# ------------------------------------------- the window that was picked

ASKED = "choose_window: طقس الرياض - Google Chrome | طقس جدة - Google Chrome"


@pytest.mark.parametrize("answer", ["أغلق نافذة طقس الرياض", "سكر طقس الرياض", "قفلها، الأولى", "طقس الرياض", "الأولى"])
def test_the_verb_said_again_still_answers_which_window(monkeypatch, answer):
    async def script(pc):
        assert await pc.ask("أغلق كروم") == ['window close "Chrome"']
        assert await pc.ask(answer) == ['window close "طقس الرياض - Google Chrome"']
        assert pc.confirms == []

    play(monkeypatch, script, errors={'window close "Chrome"': ASKED})


def test_another_verb_is_no_answer_to_which_window():
    c = fast.choices.parse(ASKED, 'window close "Chrome"', text="أغلق كروم")
    assert fast.choices.answer(c, "كبر نافذة طقس الرياض") is None
    assert not fast.choices.wants_all(c, "كبرها كلها")
    assert not fast.choices.wants_all(c, "أغلق كل البرامج")
    for said in ("أغلقها كلها", "كلها", "سكرهم كلهم", "اقفل كل النوافذ", "close them all", "both", "الثنتين"):
        assert fast.choices.wants_all(c, said), said


def test_close_them_all_is_one_question_with_their_names(monkeypatch):
    async def script(pc):
        await pc.ask("أغلق كروم")
        assert await pc.ask("أغلقها كلها") == [
            'window close "طقس الرياض - Google Chrome"',
            'window close "طقس جدة - Google Chrome"',
        ]
        assert len(pc.confirms) == 1
        q = pc.confirms[0]["question"]
        assert "طقس الرياض" in q and "طقس جدة" in q and "(2)" in q

    play(monkeypatch, script, errors={'window close "Chrome"': ASKED})


@pytest.mark.parametrize("said", ["أغلق مستكشف الملفات", "سكر المستكشف", "close file explorer"])
def test_file_explorer_is_closed_by_what_it_is(said):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is not None and plan.lines == ('window close "File Explorer"',)


def test_a_folder_window_closes_without_a_question():
    from types import SimpleNamespace

    from windolive.server.dispatch import WireGate

    gate = WireGate.__new__(WireGate)
    opened = [
        {"app": "File Explorer", "title": "ملاحظات", "minimized": False},
        {"app": "Notepad", "title": "تقرير", "minimized": False},
        {"app": "File Explorer", "title": "تقرير", "minimized": False},
    ]
    gate.s = SimpleNamespace(planning=SimpleNamespace(elements=SimpleNamespace(open=opened)))
    assert gate._folder_window(parse_line('window close "ملاحظات"'))
    assert not gate._folder_window(parse_line('window close "تقرير"')), "a program has the same name"
    assert not gate._folder_window(parse_line('window close "Word"'))
    assert not gate._folder_window(parse_line("window close"))


# ----------------------------------------------- a new name for a file


@pytest.mark.parametrize(
    "said, line",
    [
        ("غيّر اسم التقرير إلى التقرير النهائي", "Files/التقرير > التقرير النهائي"),
        ("غير اسم ملف الميزانية اللي على سطح المكتب إلى ميزانية 2", "Desktop/الميزانية > ميزانية 2"),
        ("غير اسم مجلد الرحلة إلى رحلة الصيف", "Files/الرحلة > رحلة الصيف"),
        ("أعد تسمية ملف التقرير إلى النهائي", "Files/التقرير > النهائي"),
        ("غير اسم هذا الملف إلى عقد", "عقد"),
        ("rename the file Report to Final report", "Files/Report > Final report"),
        ("change the name of Report to Final", "Files/Report > Final"),
    ],
)
def test_a_file_gets_a_new_name_in_one_step(said, line):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is not None and plan.lines == (f'window rename_file "{line}"',)
    assert getattr(parse_line(plan.lines[0]), "verb", "") == "window"


@pytest.mark.parametrize(
    "said",
    [
        "غير اسم الجهاز إلى مكتبي",
        "غير اسم التقرير إلى النهائي ولخصه",
        "غير اسم التقرير",
        "لا تغير اسم التقرير إلى النهائي",
        "غير الخلفية إلى صورة البحر",
        "غير اسم من إلى إلى من",
    ],
)
def test_what_is_no_rename_is_left_to_the_model(said):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is None or not plan.lines[0].startswith("window rename_file")


def test_a_rename_asks_nothing_and_is_taken_back(monkeypatch):
    async def script(pc):
        assert await pc.ask("غيّر اسم التقرير إلى التقرير النهائي") == [
            'window rename_file "Files/التقرير > التقرير النهائي"'
        ]
        assert await pc.ask("تراجع") == ["window rename_back"]
        assert pc.confirms == [] and pc.problems == []

    play(monkeypatch, script)


def test_a_name_that_is_taken_is_said(monkeypatch):
    line = 'window rename_file "Files/التقرير > النهائي"'

    async def script(pc):
        await pc.ask("غيّر اسم التقرير إلى النهائي")
        assert "ما استبدلته" in " ".join(pc.problems + pc.said)

    play(monkeypatch, script, errors={line: "files_taken: there is something named النهائي there already"})


def test_a_rename_that_worked_is_not_sent_twice(monkeypatch):
    async def script(pc):
        ran = await pc.ask("رتب لي الملفات وغير اسم التقرير", wait=20)
        assert ran.count('window rename_file "Desktop/التقرير > النهائي"') == 1

    planner = ['window rename_file "Desktop/التقرير > النهائي"\n'] * 2 + ['done "ok"\n']
    play(monkeypatch, script, planner=planner)


# ------------------------------------------ closed by name, never by hand


@pytest.mark.parametrize("hand", ["press alt+f4", "press #1"])
def test_a_window_is_never_closed_by_a_cross_or_a_key(monkeypatch, hand):
    async def script(pc):
        ready(pc, button("Close", 5))
        ran = await pc.ask("شوف النوافذ المفتوحة وأغلق نافذة طقس الرياض", wait=20)
        assert ran == ['window close "طقس الرياض - Google Chrome"']

    planner = [hand + "\n", 'window close "طقس الرياض - Google Chrome"\n', 'done "ok"\n']
    built = play(monkeypatch, script, planner=planner)
    assert "another window" in str(built[1])


def test_the_cross_of_something_inside_a_window_is_pressed(monkeypatch):
    async def script(pc):
        ready(pc, button("Close", 5))
        assert await pc.ask("شوف الصفحة وأغلق الإعلان اللي طالع", wait=20) == ["press #1"]

    play(monkeypatch, script, planner=["press #1\n", 'done "ok"\n'])


def test_the_model_closes_a_folder_without_a_question_and_a_program_with_one(monkeypatch):
    async def script(pc):
        ready(pc)
        pc.open = [
            {"app": "File Explorer", "title": "ملاحظات", "minimized": False},
            {"app": "Notepad", "title": "عقد", "minimized": False},
        ]
        await pc.ask("رتب لي سطح المكتب من النوافذ الزايدة", wait=20)
        assert pc.lines[:2] == ['window close "ملاحظات"', 'window close "عقد"']
        assert len(pc.confirms) == 1 and "عقد" in pc.confirms[0]["question"]

    play(monkeypatch, script, planner=['window close "ملاحظات"\n', 'window close "عقد"\n', 'done "ok"\n'])


def test_file_explorer_that_opened_is_proof(monkeypatch):
    from windolive.brain.loop import SEEN, UNSEEN, proof
    from windolive.server.dispatch import ExecResult

    cmd = parse_line("press win+e")
    assert proof(cmd, ExecResult(cmd, window_came=True)) == SEEN
    assert proof(cmd, ExecResult(cmd)) == UNSEEN


# ------------------------------------- the latest file, and the screenshot

SHOT = "Pictures/Screenshots/Screenshot (12).png"
LOOKS = 'window latest_file "Files/screenshot"'


def at(*when):
    return datetime(*when).timestamp()


@pytest.mark.parametrize(
    ("said", "lines"),
    [
        ("افتح آخر صورة", ['window latest_file "Files/image"', 'open "<latest>"']),
        ("حدد آخر لقطة", [LOOKS, 'window select_file "<latest>"']),
        ("حدد الصورة الأخيرة", ['window latest_file "Files/image"', 'window select_file "<latest>"']),
        ("افتح آخر ملف نزلته", ['window latest_file "Downloads/file"', 'open "<latest>"']),
        ("افتح آخر ملف pdf في التنزيلات", ['window latest_file "Downloads/pdf"', 'open "<latest>"']),
        ("انقل آخر لقطة إلى سطح المكتب", [LOOKS, 'window move_files "<latest> > Desktop"']),
        (
            "انسخ آخر صورة من التنزيلات إلى مجلد الرحلة",
            ['window latest_file "Downloads/image"', 'window copy_files "<latest> > Files/الرحلة"'],
        ),
        ("وش آخر صورة وتاريخها؟", ['window latest_file "Files/image"']),
        ("what is the latest screenshot?", [LOOKS]),
        (
            "خذ لقطة شاشة واحفظها على سطح المكتب",
            ["press cmd+printscreen", LOOKS, 'window move_files "<latest> > Desktop"'],
        ),
        ("خذ لقطة شاشة", ["press cmd+printscreen"]),
        ("افتح آخر تسجيل", ['open "last recording"']),
        ("افتح مجلد Screenshots", ['open "Screenshots"']),
        ("افتح مجلد الصور داخل ون درايف", ['open "OneDrive/Pictures"']),
    ],
)
def test_the_latest_file_is_windows_to_say(said, lines):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is not None and list(plan.lines) == lines


@pytest.mark.parametrize(
    "said",
    [
        "افتح آخر 3 صور",
        "افتح آخر صورة للرحلة",
        "افتح آخر موقع",
        "وش آخر الأخبار؟",
        "لا تفتح آخر صورة",
        "كيف أحدد آخر صورة؟",
    ],
)
def test_what_is_not_the_latest_file(said):
    plan, _ = fast.plan(said, platform="windows")
    assert plan is None or not any("latest_file" in x for x in plan.lines)


def test_the_latest_screenshot_is_selected_and_named(monkeypatch):
    async def script(pc):
        now = datetime.now().replace(hour=9, minute=15)
        pc.found[LOOKS] = (SHOT, now.timestamp())
        assert await pc.ask("حدد آخر لقطة") == [LOOKS, f'window select_file "{SHOT}"']
        assert "آخر لقطة: Screenshot (12)، اليوم 9:15 صباحاً." in pc.said
        assert pc.confirms == [] and pc.problems == []

    play(monkeypatch, script)


def test_asking_for_it_opens_nothing(monkeypatch):
    async def script(pc):
        pc.found[LOOKS] = (SHOT, at(2025, 3, 8, 21, 5))
        assert await pc.ask("وش آخر لقطة ومتى؟") == [LOOKS]
        assert "آخر لقطة: Screenshot (12)، 8 مارس 2025، 9:05 مساءً." in pc.said

    play(monkeypatch, script)


def test_a_delete_of_the_latest_asks_by_its_real_name(monkeypatch):
    async def script(pc):
        pc.found[LOOKS] = (SHOT, at(2026, 12, 25, 9, 15))
        assert await pc.ask("احذف آخر لقطة") == [LOOKS, f'window delete_files "{SHOT}"']
        assert len(pc.confirms) == 1 and "Screenshot (12)" in str(pc.confirms[0])

    play(monkeypatch, script)


def test_no_file_of_that_kind_is_said_and_nothing_else_runs(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح آخر لقطة") == [LOOKS]
        assert "ما فيه ملف من هذا النوع" in " ".join(pc.said + pc.problems)

    play(monkeypatch, script, errors={LOOKS: "files_no_latest: no image in Screenshots"})


def test_a_client_that_does_not_name_the_file_gets_no_second_line(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح آخر لقطة") == [LOOKS]

    play(monkeypatch, script)


def test_a_screenshot_goes_where_the_user_said(monkeypatch):
    async def script(pc):
        pc.found[LOOKS] = (SHOT, at(2026, 12, 25, 9, 15))
        ran = await pc.ask("خذ لقطة واحفظها على سطح المكتب")
        assert ran == ["press cmd+printscreen", LOOKS, f'window move_files "{SHOT} > Desktop"']
        assert pc.problems == []

    play(monkeypatch, script)


def test_a_screenshot_that_windows_did_not_save_is_no_done(monkeypatch):
    async def script(pc):
        assert await pc.ask("خذ لقطة واحفظها على سطح المكتب") == ["press cmd+printscreen"]
        assert "ما انحفظت" in " ".join(pc.said + pc.problems)

    play(monkeypatch, script, errors={"press cmd+printscreen": "shot_none: Windows saved no new picture"})


def test_onedrive_that_is_not_set_up_is_said(monkeypatch):
    async def script(pc):
        await pc.ask("افتح ون درايف")
        assert "ون درايف مو مفعّل" in " ".join(pc.said + pc.problems)

    play(monkeypatch, script, errors={'open "OneDrive"': "onedrive_off: no OneDrive account is set up"})


def test_the_model_does_not_pick_the_latest_by_eye(monkeypatch):
    async def script(pc):
        pc.found[LOOKS] = (SHOT, at(2026, 12, 25, 9, 15))
        ran = await pc.ask("افتح آخر لقطة وقل لي وش مكتوب فيها", wait=20)
        assert ran == [LOOKS, f'open "{SHOT}"']

    planner = ['open "Pictures/Screenshots/Screenshot (21).png"\n', LOOKS + "\n", f'open "{SHOT}"\n', 'done "ok"\n']
    built = play(monkeypatch, script, planner=planner)
    assert "not yours to read off the screen" in str(built[1]) and SHOT in str(built[2])


def test_looking_a_file_up_is_not_the_job():
    job = Job()
    job.add(parse_line(LOOKS), OK, proof="seen")
    assert not job.acted() and not job.shown_done()


def test_a_name_from_the_client_cannot_hold_a_second_line():
    assert found_file({"found": {"name": 'Desktop/a"\nopen "x', "at": 1.0}}) is None
    assert found_file({"found": {"name": "a.png", "at": 1.0}}) is None
    assert found_file({"found": {"name": "Desktop/a.png", "at": None}}) is None
    assert found_file({"found": {"name": "Desktop/a.png", "at": 1}}) == ("Desktop/a.png", 1.0)


@pytest.mark.parametrize(
    ("when", "ar", "en"),
    [
        ((2026, 12, 25, 13, 2, 56), "1:02 ظهراً", "1:02 PM"),
        ((2026, 12, 25, 0, 5), "12:05 صباحاً", "12:05 AM"),
        ((2026, 12, 25, 16, 0), "4:00 عصراً", "4:00 PM"),
        ((2026, 12, 24, 21, 15), "أمس 9:15 مساءً", "yesterday 9:15 PM"),
        ((2026, 12, 22, 9, 0), "الثلاثاء 22 ديسمبر، 9:00 صباحاً", "Tuesday 22 December, 9:00 AM"),
        ((2025, 12, 29, 12, 0), "29 ديسمبر 2025، 12:00 ظهراً", "29 December 2025, 12:00 PM"),
    ],
)
def test_a_time_is_written_as_it_is_said(when, ar, en):
    now = datetime(2026, 12, 25, 18, 0)
    assert spoken_time(datetime(*when), True, now) == ar
    assert spoken_time(datetime(*when), False, now) == en


# ------------------------------------------------ saved under a name


def test_a_folder_of_the_same_name_asks_for_another_name(monkeypatch):
    line = 'window save_as "Desktop/تجربة"'

    async def script(pc):
        assert await pc.ask("احفظ المستند على سطح المكتب باسم تجربة") == [line]
        assert "فيه مجلد بنفس الاسم" in " ".join(pc.said)
        assert pc.s.question_hint() is not None

    play(monkeypatch, script, errors={line: "save_folder: a folder with that name is there"})


def test_a_document_that_was_not_saved_is_said_to_be_open(monkeypatch):
    line = 'window save_as "Desktop/تجربة"'

    async def script(pc):
        await pc.ask("احفظ المستند على سطح المكتب باسم تجربة")
        assert "ما انحفظ" in " ".join(pc.said + pc.problems)

    play(monkeypatch, script, errors={line: "save_not: the window did not save it"})


# ------------------------------------------------------ consent by the button
def key(title, id="", role="button", **more):
    return dict(role=role, title=title, x=0, y=0, w=9, h=9, **({"id": id} if id else {}), **more)


@pytest.mark.parametrize(
    "el, asks",
    [
        (key("مسح", "clearButton"), False),
        (key("سبعة", "num7Button"), False),
        (key("Clear"), False),
        (key("حذف"), True),
        (key("Send"), True),
        (key("ادفع الآن"), True),
        (key("OK"), True),  # what it agrees to is not on it
        (key("", "button_7"), True),  # an id is no name
        (key("Notes", role="document"), True),
    ],
)
def test_a_button_is_judged_by_its_own_name(monkeypatch, el, asks):
    as_brain_host(monkeypatch, "windows")
    gate = SafetyGate(platform="windows", decider=LocalDecider(), mode="mutating")
    v = asyncio.run(
        gate.assess(parse_line("click 5 5"), None, "Task: امسح الحاسبة واكتب 12 ضرب 7", "", [el]),
    )
    assert (v.action == "confirm") is asks, v.reason


def test_clear_and_write_is_one_question_also_when_the_first_step_is_a_click(monkeypatch):
    async def script(pc):
        pc.writing = True
        pc.observed['type "صباح الخير"'] = {"typed": "seen"}
        await pc.ask("امسح الكلام اللي في المفكرة واكتب صباح الخير", wait=20)
        assert 'type "صباح الخير"' in pc.lines
        assert len(pc.confirms) == 1 and "صباح الخير" in pc.confirms[0]["question"]

    clear = 'window front "Notepad"\nclick 60 60\npress ctrl+home\npress ctrl+a\npress forwarddelete\ntype "صباح الخير"\ndone "تم"\n'
    play(monkeypatch, script, planner=clear, decider="local")


def test_that_yes_covers_no_send_and_no_file(monkeypatch):
    async def script(pc):
        s = pc.s
        s.current = s.tasks.add("امسح الكلام واكتب مرحبا", activate=True).id
        s.writing = True
        s.said_yes.add((s.current, "clear it and write"))
        gate = s.brain().gate

        def asks(line, reason="risk 1.00 >= 0.6", target=""):
            v = Verdict("confirm", reason)
            v.target = target
            return gate.ordered_verdict(parse_line(line, width=800, height=600), v).action == "confirm"

        assert not asks("click 10 10") and not asks("click 10 10", target='menuitem "Delete"')
        assert asks("click 10 10", target='button "Send"')
        assert asks('window delete_files "Desktop/x"') and asks("press return")
        assert asks("click 10 10", reason='target is button "Delete" in dialog "Delete the file?"')

    play(monkeypatch, script, planner='done "x"\n', decider="local")


# ---------------------------------------------------------------- calculator
def last_job(pc):
    return list(pc.s.jobs._by_id.values())[-1]


def calculator(shows):
    return [key(f"العرض هو {shows}", "CalculatorResults", role="text"), key("سبعة", "num7Button")]


SUM = "امسح الآلة الحاسبة واكتب 12 ضرب 7 يساوي"


def test_a_sum_is_written_once_read_and_compared(monkeypatch):
    async def script(pc):
        pc.screen, pc.frame = calculator("84"), [800, 600]
        pc.s.state["frontmost_app"] = "الحاسبة"
        await pc.ask(SUM, wait=20)
        assert pc.lines == ["press escape", 'type "12*7="'], "it ends at the right answer"
        assert pc.confirms == []
        job = last_job(pc)
        assert (job.outcome, job.summary) == ("done", "الجواب 84")

    again = ['press escape\ntype "12*7="\n', 'press #2\npress #2\ndone "الجواب 24"\n']
    play(monkeypatch, script, planner=again, decider="local")


def test_another_number_on_the_display_is_never_the_answer(monkeypatch):
    async def script(pc):
        pc.screen, pc.frame = calculator("24"), [800, 600]
        pc.s.state["frontmost_app"] = "Calculator"
        await pc.ask("احسب 12 ضرب 7", wait=20)
        assert pc.lines.count('type "12*7="') <= 2
        job = last_job(pc)
        assert job.outcome != "done", job

    replies = ['type "12*7="\n', 'press escape\ntype "12*7="\n', 'done "الجواب 24"\n', 'done "الجواب 24"\n']
    play(monkeypatch, script, planner=replies, decider="local")


def test_a_display_nobody_can_read_is_said_to_be_unchecked(monkeypatch):
    async def script(pc):
        pc.s.state["frontmost_app"] = "Calculator"
        await pc.ask("احسب 12 ضرب 7", wait=20)
        assert pc.lines[:1] == ['type "12*7="'] and len([x for x in pc.lines if "12*7" in x]) == 1
        assert last_job(pc).outcome == "unchecked"

    play(monkeypatch, script, planner=['type "12*7="\n', 'done "الجواب 84"\n'], decider="local")


def test_the_sum_is_the_one_he_said(monkeypatch):
    async def script(pc):
        b = pc.s.brain(planning=True)
        b.task = SUM
        pc.s.state["frontmost_app"] = "Calculator"
        assert "12*7=" in b._better_way(parse_line('type "12*2="'))
        assert "12*7=" in b._better_way(parse_line('type "12"'))
        assert "12*7=" in b._better_way(parse_line("press 7"))
        assert b._better_way(parse_line('type "12*7="')) is None
        assert b._better_way(parse_line("press escape")) is None

    play(monkeypatch, script, planner="done")


@pytest.mark.parametrize(
    "said, keys, whole, comes_to",
    [
        ("احسب 12 ضرب 7", "12*7", True, "84"),
        ("افتح الآلة الحاسبة واحسب خمسة زائد ثلاثة", "5+3", True, "8"),
        ("احسب خمسة وعشرين تقسيم على 5", "25/5", True, "5"),
        ("100 على 4 واكتب الناتج في المفكرة", "100/4", False, "25"),
        ("what is 2 + 3 * 4", "2+3*4", True, "14"),
        ("احسب ١٢٫٥ × ٢", "12.5*2", True, "25"),
        ("احسب 5 ناقص 12", "5-12", True, "-7"),
    ],
)
def test_a_sum_is_read_from_the_request(said, keys, whole, comes_to):
    assert figures.asked_sum(said) == (keys, whole)
    assert figures.plain(figures.worked_out(keys)) == comes_to


@pytest.mark.parametrize("said", ["احجز رحلة 5 يناير", "احسب 12 في 7 و 5 زائد 3", "افتح الحاسبة"])
def test_what_is_no_single_sum(said):
    assert figures.asked_sum(said) is None


@pytest.mark.parametrize(
    "text, n",
    [("Display is 1,234.5", 1234.5), ("العرض هو \u200e-7", -7), ("Cannot divide by zero", None), ("1.2E+15", None)],
)
def test_the_display_is_read_as_a_number(text, n):
    assert figures.shown(text) == n


# ---------------------------------------------------------------- long jobs
BOOK = "احجز لي رحلة من الرياض للدمام يوم الخميس"


def page(*fields, extra=()):
    els = [key("موقع الرحلات", role="document")]
    els += [key(name, role="field", page="موقع الرحلات", **({"value": v} if v else {})) for name, v in fields]
    return els + [key(x, page="موقع الرحلات") for x in extra]


def long_brain(pc, said=BOOK):
    pc.s.state["frontmost_app"] = "Google Chrome"
    b = pc.s.brain(planning=True)
    b._planned, b.task, b.job = True, said, Job(1, said)
    return b


def looks(b, els):
    b._note_progress(SimpleNamespace(elements=dict(enumerate(els, 1))) if els is not None else None)
    return b.job.still


def test_a_field_counts_only_with_what_he_said_in_it(monkeypatch):
    async def script(pc):
        b = long_brain(pc)
        assert looks(b, page(("من", ""), ("إلى", ""))) == 0
        assert looks(b, page(("من", "الرياض (RUH)"), ("إلى", ""))) == 0
        assert b.job.filled == {"من": "الرياض (RUH)"} and b.job.empty == ["إلى"]
        assert looks(b, page(("من", "الرياض (RUH)"), ("إلى", "الظهران"))) == 1, "not the city he said"
        assert looks(b, page(("من", "الرياض (RUH)"), ("إلى", ""))) == 2, "the same field again"
        assert looks(b, page(("من", "الرياض (RUH)"), ("إلى", "الدمام (DMM)"))) == 0

    play(monkeypatch, script, planner="done")


def test_a_turn_he_interrupted_is_not_counted(monkeypatch):
    async def script(pc):
        b = long_brain(pc)
        looks(b, page(("من", "")))
        b._cut_in = True
        assert [looks(b, page(("من", ""))) for _ in range(5)] == [0] * 5
        b._cut_in = False
        assert looks(b, page(("من", ""))) == 1
        assert looks(b, page(("من", ""), extra=("بحث", "الخميس", "ذهاب فقط"))) == 0, "another list came up"

    play(monkeypatch, script, planner="done")


def flying(turns):
    """A page that brings something new on each of `turns` turns."""
    return [f'window front "صفحة {i}"\n' for i in range(turns)]


def test_a_job_goes_on_past_ten_turns_while_it_gets_somewhere(monkeypatch):
    async def script(pc):
        await pc.ask("رتب لي الصفحات كلها", wait=60)
        assert len([x for x in pc.lines if x.startswith("window front")]) == 14
        assert not any("أكمل؟" in x for x in pc.said)

    play(monkeypatch, script, planner=flying(14) + ['done "تم"\n'], decider="local")


def test_four_turns_with_nothing_new_stop_it_and_go_on_picks_it_up(monkeypatch):
    async def script(pc):
        await pc.ask(BOOK, wait=60)
        assert len(pc.said) == 1 and pc.said[0].startswith("وقفت"), pc.said
        first = last_job(pc)
        assert first.outcome == "asked"
        # The app's next typed request is a new session: the question goes with it.
        short = pc.s.hand_over()
        pc.s.paused_job = None
        pc.s.take_over(short)
        await pc.ask("كمل", wait=60)
        assert last_job(pc) is first, "one record, one job"
        assert pc.lines[-1].startswith("window front") or "window front" in " ".join(pc.lines)

    still = [f"wait {n}\n" for n in (101, 102, 103, 104, 105, 106)]
    built = play(monkeypatch, script, planner=[*still[:5], 'window front "الدفع"\ndone "تم"\n'], decider="local")
    assert any("already under way" in json.dumps(m, default=str) for m in built)


def test_after_its_time_it_asks_and_a_yes_goes_on(monkeypatch):
    from windolive.server import session

    monkeypatch.setattr(session, "LONG_TURNS", 3)

    async def script(pc):
        await pc.ask("رتب لي الصفحات كلها", wait=60)
        assert pc.said and pc.said[-1].endswith("أكمل؟")
        assert await pc.ask("نعم", wait=60) == [
            'window front "صفحة 3"',
            'window front "صفحة 4"',
            'window front "صفحة 5"',
        ]
        await pc.ask("لا", wait=60)
        assert "وقفت هنا" in pc.said[-1]

    play(monkeypatch, script, planner=flying(9), decider="local")


def test_limits_he_set_himself_are_kept(monkeypatch):
    async def script(pc):
        assert not pc.s.long_jobs()
        assert pc.s.brain(planning=True).cfg.max_turns == 5

    play(monkeypatch, script, planner="done", max_turns=5)


# --------------------------------------------------- an app Windows refuses
def test_a_refused_app_is_said_as_it_is_and_nothing_opens_instead(monkeypatch):
    refused = 'app_refused: "WhatsApp" is on this computer, but Windows could not open it (code 31)'

    async def script(pc):
        assert await pc.ask("افتح واتساب") == ['open "WhatsApp"']
        told = " ".join(pc.said + pc.problems)
        assert "موجود على جهازك" in told and "31" not in told

    play(monkeypatch, script, errors={'open "WhatsApp"': refused})
