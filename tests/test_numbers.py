"""Numbers on the buttons of the app in front, and picking one by saying it."""

import pytest
from test_fast_flow import play

from windolive.fast import numbers


def button(name, x, **more):
    return {"role": "button", "title": name, "x": x, "y": 20, "w": 40, "h": 20} | more


def ready(pc, *screen):
    pc.s.capabilities = [*pc.s.capabilities, "ax.query"]
    f = pc.s.ring.newest()
    pc.frame = [f.width, f.height]
    pc.screen = list(screen)


@pytest.mark.parametrize(
    "text",
    ["ورني الأرقام", "وريني الارقام لو سمحت", "رقّم الأزرار", "حط أرقام على الأزرار", "ابي ارقام على الشاشة",
     "اظهر الأرقام", "show numbers", "show me the numbers on the screen", "number the buttons"],
)  # fmt: skip
def test_asking_for_the_numbers(text):
    assert numbers.asked(text)


@pytest.mark.parametrize(
    "text",
    ["وريني أرقام المبيعات", "ورني رقم أحمد", "حط ارقام في الجدول", "افتح الأرقام", "ارقام", "show numbers app",
     "اكتب الأرقام", "how many numbers", "show the phone numbers"],
)  # fmt: skip
def test_other_numbers_are_not_these(text):
    assert not numbers.asked(text)


@pytest.mark.parametrize(
    "text,n",
    [("5", 5), ("٥", 5), ("اضغط 5", 5), ("رقم خمسة", 5), ("اضغط على رقم خمسة وعشرين", 25), ("اتناشر", 12),
     ("مية وخمسة وثلاثين", 135), ("111", 111), ("الزر رقم ثلاثة", 3), ("click twenty five", 25), ("number 12", 12),
     ("one hundred", 100), ("خمسة ستة", None), ("افتح 5", None), ("اضغط 5 مرات", None), ("press f5", None),
     ("ارفع الصوت 5", None), ("5555", None), ("", None), ("اضغط", None)],
)  # fmt: skip
def test_the_number_said(text, n):
    assert numbers.chosen(text) == n


def test_say_the_number_and_that_button_is_pressed(monkeypatch):
    async def script(pc):
        ready(pc, button("Sort", 10), button("View", 60), button("Share", 110))
        assert await pc.ask("ورني الأرقام") == []
        assert pc.asked_ax == [True] and pc.said[-1] == "قل رقم الزر اللي تبيه."
        assert await pc.ask("اضغط اثنين") == ["press #2"]
        assert not pc.problems and not pc.confirms
        # Used once: a number later is not about buttons that may be gone.
        assert pc.s.numbered is None

    play(monkeypatch, script)


def test_the_button_is_found_again_when_its_number_changed(monkeypatch):
    async def script(pc):
        ready(pc, button("Sort", 10), button("View", 60))
        await pc.ask("show numbers")
        pc.screen = [button("Ad", 5), button("Sort", 10), button("View", 60)]
        assert await pc.ask("2") == ["press #3"], "View, whatever its number is now"
        assert not pc.problems

    play(monkeypatch, script)


def test_a_button_that_is_gone_is_never_replaced_by_another(monkeypatch):
    async def script(pc):
        ready(pc, button("Sort", 10), button("View", 60))
        await pc.ask("ورني الأرقام")
        pc.screen = [button("Sort", 10), button("Delete", 60)]
        assert await pc.ask("2") == []
        assert "الشاشة تغيّرت" in pc.problems[-1]

    play(monkeypatch, script)


def test_a_number_that_is_not_there_and_no_buttons_at_all(monkeypatch):
    async def script(pc):
        ready(pc, button("Sort", 10))
        await pc.ask("ورني الأرقام")
        assert await pc.ask("9") == []
        assert pc.said[-1] == "ما فيه رقم 9 على الشاشة."
        assert await pc.ask("1") == ["press #1"], "a slip does not end the picking"
        pc.screen = None
        assert await pc.ask("ورني الأرقام") == []
        assert "ما لقيت" in pc.said[-1]

    play(monkeypatch, script)


def test_a_dangerous_button_still_asks_first(monkeypatch):
    async def script(pc):
        ready(pc, button("Sort", 10), button("Send", 60))
        pc.approve = False
        await pc.ask("ورني الأرقام")
        assert await pc.ask("2") == []
        assert len(pc.confirms) == 1

    play(monkeypatch, script)


def test_hiding_them(monkeypatch):
    async def script(pc):
        ready(pc, button("Sort", 10))
        await pc.ask("ورني الأرقام")
        assert await pc.ask("شيل الأرقام") == []
        assert pc.asked_ax == [True, False] and pc.s.numbered is None

    play(monkeypatch, script)


def test_where_do_i_click_is_shown_and_not_done(monkeypatch):
    marks = ['point #1 "هنا"', "circle 30 20 10", "arrow 5 5 30 20", "highlight 10 10 30 20"]

    async def script(pc):
        ready(pc, button("Sort", 10))
        assert await pc.ask("وين أضغط عشان أرتب الملفات؟") == marks
        assert not pc.problems and not pc.confirms

    built = play(monkeypatch, script, planner="\n".join([*marks, 'done "وريتك"', ""]))
    assert "circle X Y R" in str(built[0])


def test_a_slow_window_is_said_to_be_slow_not_empty(monkeypatch):
    """The program in front did not answer its reader: never "no buttons"."""

    async def script(pc):
        ready(pc, button("Sort", 10), button("View", 60))
        await pc.ask("ورني الأرقام")
        pc.slow = True
        assert await pc.ask("1") == []
        assert "بطيء" in pc.problems[-1]
        assert await pc.ask("ورني الأرقام") == []
        assert "بطيء" in pc.said[-1] and "ما لقيت" not in pc.said[-1]
        pc.slow = False
        await pc.ask("ورني الأرقام")
        assert await pc.ask("1") == ["press #1"]
        assert all(0 < ms < 5000 for ms in pc.waits), "the client is told how long the brain waits"

    play(monkeypatch, script)
