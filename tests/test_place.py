"""Where a request works, and one yes for "clear it and write" (0.9.17 live
test: an old Notepad tab written into, one request asked about three times)."""

import pytest
from test_fast_flow import play

from windolive.commands import parse_line
from windolive.fast import place
from windolive.safety.gate import Verdict
from windolive.server.dispatch import LIST_FIELD


@pytest.mark.parametrize(
    "said, new",
    [
        ("اكتب السلام عليكم", True),
        ("اكتب في المفكرة سعر التذكرة", True),
        ("افتح الوورد واكتب تقرير عن تبوك", True),
        ("افتح المفكرة واكتب فيها مرحبا", True),
        ("افتح ملف جديد واكتب شكرا", True),
        ("write hello", True),
        ("اكتب امسح الغبار", True),  # what he wants written is no order
        ("كمل واكتب شكرا", False),
        ("اكتب تحتها شكرا", False),
        ("اكتب شكرا هنا", False),
        ("اكتب فيها مرحبا", False),
        ("امسح الكلام واكتب مرحبا", False),
        ("افتح ملف التقرير واكتب شكرا", False),
        ("add a line and write bye", False),
        ("سكر المفكرة", False),
    ],
)
def test_write_is_a_new_page_and_a_follow_up_stays(said, new):
    assert place.new_page(said) is new


@pytest.mark.parametrize(
    "app, yes",
    [("Notepad", True), ("Microsoft Word", True), ("WordPad", True), ("WhatsApp", False), ("1Password", False), (None, False)],
)  # fmt: skip
def test_what_a_program_for_writing_is(app, yes):
    assert place.writer(app) is yes


@pytest.mark.parametrize(
    "said, yes",
    [
        ("امسح الكلام واكتب مرحبا", True),
        ("امسحه واكتب مرحبا", True),
        ("clear it and write hello", True),
        ("اكتب امسح الغبار", False),
        ("امسح الملف واكتب مرحبا", False),
        ("امسح الكلام", False),
    ],
)
def test_what_clear_and_write_is(said, yes):
    assert place.clears_and_writes(said) is yes


def lines(pc, *verbs):
    return [x for x in pc.lines if x.startswith(verbs)]


def test_a_model_that_writes_into_the_old_page_is_sent_to_a_new_one(monkeypatch):
    async def script(pc):
        pc.writing = True
        pc.observed['type "السلام عليكم"'] = {"typed": "seen"}
        await pc.ask("اكتب السلام عليكم على صفحة المفكرة", wait=20)
        assert lines(pc, "type", "press") == ["press ctrl+n", 'type "السلام عليكم"']

    replies = [
        'window front "Notepad"\ntype "السلام عليكم"\ndone "تم"\n',
        'press ctrl+n\ntype "السلام عليكم"\ndone "تم"\n',
    ]
    play(monkeypatch, script, planner=replies, decider="local")


def test_a_follow_up_is_written_where_he_is(monkeypatch):
    async def script(pc):
        pc.writing = True
        pc.observed['type "شكرا"'] = {"typed": "seen"}
        await pc.ask("كمل واكتب بعدها شكرا", wait=20)
        assert lines(pc, "type", "press") == ['type "شكرا"']

    play(monkeypatch, script, planner='window front "Notepad"\ntype "شكرا"\ndone "تم"\n', decider="local")


CLEAR = 'window front "Notepad"\npress ctrl+a\npress forwarddelete\ntype "مرحبا"\ndone "تم"\n'


def test_clear_it_and_write_is_one_question(monkeypatch):
    async def script(pc):
        pc.writing = True
        pc.observed['type "مرحبا"'] = {"typed": "seen"}
        await pc.ask("امسح الكلام المكتوب واكتب مرحبا", wait=20)
        assert lines(pc, "type", "press") == ["press ctrl+a", "press forwarddelete", 'type "مرحبا"']
        assert [c["question"] for c in pc.confirms] == [
            "أسوي طلبك كله: «امسح الكلام المكتوب واكتب مرحبا»؟ اللي مكتوب الحين بينمسح."
        ]

    play(monkeypatch, script, planner=CLEAR, decider="local")


def test_a_no_to_the_whole_request_ends_it(monkeypatch):
    async def script(pc):
        pc.writing, pc.approve = True, False
        await pc.ask("امسح الكلام المكتوب واكتب مرحبا", wait=20)
        assert len(pc.confirms) == 1 and not lines(pc, "type", "press forward")

    play(monkeypatch, script, planner=CLEAR, decider="local")


def test_the_yes_covers_only_the_text_he_means(monkeypatch):
    """A file, a window, or a program that is not for writing still asks."""

    async def script(pc):
        s = pc.s
        t = s.tasks.add("امسح الكلام واكتب مرحبا", activate=True)
        s.current = t.id
        gate = s.brain().gate

        def verdict(line, why="deletes: forwarddelete"):
            return gate.ordered_verdict(parse_line(line, width=800, height=600), Verdict("confirm", why)).action

        s.writing = True
        assert verdict("press forwarddelete") == "confirm"  # nobody said yes yet
        s.said_yes.add((t.id, "clear it and write"))
        assert verdict("press forwarddelete") == "allow"
        assert verdict('window delete_files "Desktop/x"') == "confirm"
        assert verdict("press shift+forwarddelete") == "confirm"
        assert verdict("press return") == "confirm"
        assert verdict("click 10 10") == "confirm"
        s.writing = False
        assert verdict("press forwarddelete") == "confirm"
        s.writing, s.current = True, s.tasks.add("امسح الكلام واكتب شي ثاني", activate=True).id
        assert verdict("press forwarddelete") == "confirm"  # another request

    play(monkeypatch, script, planner='done "x"\n', decider="local")


def test_return_in_the_same_list_box_is_asked_once_per_request(monkeypatch):
    async def script(pc):
        s = pc.s
        s.current = s.tasks.add("احجز لي رحلة", activate=True).id
        gate = s.brain().gate
        enter = parse_line("press return", width=800, height=600)

        def asks(name):
            v = Verdict("confirm", f'{LIST_FIELD} "{name}", where Return may send')
            return gate.ordered_verdict(enter, v).action == "confirm"

        assert asks("Destination")
        s.said_yes.add((s.current, f'{LIST_FIELD} "Destination", where Return may send'))
        assert not asks("Destination") and asks("Origin")

    play(monkeypatch, script, planner='done "x"\n', decider="local")


@pytest.mark.parametrize("writing, asked", [(True, 0), (False, 1)])
def test_a_line_break_on_a_page_sends_nothing(monkeypatch, writing, asked):
    async def script(pc):
        pc.writing = writing
        await pc.ask("كمل واكتب السعر والتاريخ", wait=20)
        assert len(pc.confirms) == asked

    write = 'window front "X"\ntype "السعر\\nالتاريخ"\ndone "تم"\n'
    play(monkeypatch, script, planner=[write, 'done "تم"\n'], decider="local")


@pytest.mark.parametrize(
    "said, opened",
    [("اختر الرحلة الأولى", 0), ("ابحث عن رحلات تبوك في قوقل", 1)],
)
def test_a_step_on_the_page_does_not_open_another_one(monkeypatch, said, opened):
    async def script(pc):
        pc.s.state["frontmost_app"] = "Google Chrome"
        await pc.ask(said, wait=20)
        assert len(lines(pc, "open")) == opened

    first = 'open "https://www.google.com/search?q=flights"\ndone "تم"\n'
    play(monkeypatch, script, planner=[first, 'done "تم"\n'], decider="local")
