"""Wordings the 0.9.18 laptop test tripped over, read by the code alone: a
name after "باسمه" or between marks, "... وقل لي", which end of a list comes
first, and "the current folder". No model, key or real input."""

import pytest

from test_fast_flow import play

from windolive import fast
from windolive.commands import parse_line
from windolive.safety.gate import window_closes
from windolive.server.broker import fingerprint

IN_FRONT = "folder in front"


def lines(text):
    plan, _ = fast.plan(text, platform="windows")
    return plan and plan.lines


@pytest.mark.parametrize(
    "text, line",
    [
        ("أنشئ مجلد جديد في التنزيلات باسمه تجربة", 'open "Downloads new folder تجربة"'),
        ("أنشئ مجلد جديد في التنزيلات باسمها تجربة", 'open "Downloads new folder تجربة"'),
        ("أنشئ مجلد باسم «تجربة» في التنزيلات", 'open "Downloads new folder تجربة"'),
        ("احفظ الملف على سطح المكتب باسمه تجربة", 'window save_as "Desktop/تجربة"'),
        ("احفظ الملف على سطح المكتب باسم «تجربة»", 'window save_as "Desktop/تجربة"'),
    ],
)
def test_the_name_is_what_was_called_without_its_marks(text, line):
    assert lines(text) == (line,)


@pytest.mark.parametrize("marks", ["«{}»", '"{}"', "“{}”"])
def test_a_folder_named_between_marks_is_that_folder(marks):
    bare = lines("افتح مجلد تجربة")
    assert bare and lines(f"افتح مجلد {marks.format('تجربة')}") == bare


@pytest.mark.parametrize("text, kept", [("ابحث عن c++", "c%2B%2B"), ("ابحث عن rock 'n' roll", "rock")])
def test_marks_that_belong_to_the_words_stay(text, kept):
    assert kept in lines(text)[0]


def test_a_mark_inside_a_name_stays():
    assert "خطة «العمل»" in lines("افتح مجلد خطة «العمل»")[0]


@pytest.mark.parametrize(
    "text",
    ["افتح مجلد الصور وقل لي وش فيه", "افتح كروم وقل لي وش مفتوح", "افتح كروم وقلي النتيجة"],
)
def test_and_tell_me_is_a_second_job_never_part_of_the_name(text):
    assert lines(text) is None


@pytest.mark.parametrize("text", ["افتح مجلد وصفات", "افتح مجلد وثائق العمل"])
def test_a_name_that_starts_with_waw_is_still_a_name(text):
    assert lines(text) is not None


@pytest.mark.parametrize(
    "text, line",
    [
        ("رتب المجلد حسب التاريخ الأحدث فوق", "window sort_date"),
        ("رتب المجلد حسب التاريخ من الأحدث إلى الأقدم", "window sort_date"),
        ("رتب الملفات حسب الحجم الأكبر أول", "window sort_size"),
        ("sort by date newest first", "window sort_date"),
        ("رتب المجلد حسب التاريخ", "window sort_date"),
        ("رتب المجلد حسب الاسم", "window sort_name"),
    ],
)
def test_the_direction_windows_sorts_in_is_direct(text, line):
    assert lines(text) == (line,)


@pytest.mark.parametrize(
    "text",
    [
        "رتب المجلد حسب التاريخ من الأقدم إلى الأحدث",
        "رتب المجلد حسب التاريخ الأقدم فوق",
        "رتب الملفات حسب الحجم الأصغر أول",
        "رتب المجلد حسب الاسم الأحدث فوق",
        "sort by date oldest first",
    ],
)
def test_the_other_direction_is_never_sorted_the_wrong_way(text):
    assert lines(text) is None


@pytest.mark.parametrize(
    "text, action",
    [
        ("أغلق المجلد", "close"),
        ("قفل المجلد", "close"),
        ("أغلق المجلد الحالي", "close"),
        ("سكر هذا المجلد", "close"),
        ("صغر المجلد", "minimize"),
        ("كبر المجلد الحالي", "maximize"),
        ("close the current folder", "close"),
    ],
)
def test_the_current_folder_is_the_folder_window_in_front(text, action):
    plan, _ = fast.plan(text, platform="windows")
    assert plan.lines == (f'window {action} "{IN_FRONT}"',)
    assert plan.tries  # no folder in front: the planner looks, nothing was closed


@pytest.mark.parametrize("text", ["أغلق النافذة الحالية", "سكر البرنامج الحالي", "close the current window"])
def test_the_current_window_is_the_one_in_front(text):
    assert lines(text) == lines("أغلق النافذة") == ("window close",)


def test_a_folder_with_a_name_is_still_that_folder():
    assert lines("أغلق مجلد التنزيلات") == ('window close "Downloads"',)


def test_closing_the_folder_in_front_asks_nothing_and_is_another_one_each_time():
    line = f'window close "{IN_FRONT}"'
    assert window_closes(parse_line(line)) is None  # as for "Downloads": nothing is lost
    assert fingerprint((line,)) == ()
    assert fast.speak.step(line, True) == "إغلاق المجلد"
    assert fast.speak.step(line, False) == "close the folder"


def test_with_no_folder_in_front_the_planner_takes_over(monkeypatch):
    line = f'window close "{IN_FRONT}"'

    async def script(pc):
        assert await pc.ask("أغلق المجلد الحالي") == [line]
        assert pc.confirms == [] and pc.problems == []

    refused = {line: "window_not_found: the window in front is not a folder"}
    assert play(monkeypatch, script, refused, planner='say "ما فيه مجلد مفتوح قدامك"\ndone')


def test_with_a_folder_in_front_no_model_is_asked(monkeypatch):
    async def script(pc):
        assert await pc.ask("أغلق المجلد الحالي") == [f'window close "{IN_FRONT}"']
        assert pc.confirms == [] and pc.problems == []

    assert play(monkeypatch, script, planner="done") == []


def test_the_folder_in_front_is_taken_back_like_the_window_in_front():
    # Its name means another window once it is closed or minimized.
    for action in ("close", "minimize", "maximize"):
        assert fast.undo.reverse((f'window {action} "{IN_FRONT}"',)) == fast.undo.reverse((f"window {action}",))
