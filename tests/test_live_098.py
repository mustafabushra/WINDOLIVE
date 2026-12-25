"""From the 0.9.8 live test on a real PC: a picture that was taken is sent and
not taken again, a file is moved and not dragged, the button pressed is the
one asked for, a recording is not stopped by a second press, and one request
is one question."""

import asyncio

import pytest

from windolive.commands import parse_line
from windolive.decide.local import LocalDecider
from windolive.elements import parse_table
from windolive.fast import buttons, choices, files, speak, undo
from windolive.fast.matcher import clean
from windolive.safety.gate import SafetyGate
from windolive.safety.plain import question

from brain_host import as_brain_host
from test_elements import payload
from test_fast_flow import play
from test_numbers import button, ready


def folded(text):
    return clean(text).folded


@pytest.mark.parametrize(
    "text, sends",
    [
        ("أرسل التصوير لكلود", True),
        ("ارسل الصورة في الواتساب", True),
        ("ابعت السكرين شوت لكلود", True),
        ("send the screenshot to Claude", True),
        ("صور الشاشة وأرسلها لأحمد", False),
        ("خذ لقطة شاشة", False),
        ("أرسل رسالة لأحمد", False),
    ],
)
def test_sending_a_picture_is_not_taking_one(text, sends):
    assert files.sends_picture(folded(text)) is sends


@pytest.mark.parametrize(
    "text, name, wrong",
    [
        ("اضغط على زر الإرسال", "Talk to Claude", True),
        ("اضغط على زر الإرسال", "Send message", False),
        ("press the send button", "Voice mode", True),
        ("أرسل الرسالة", "Talk to Claude", True),
        ("أرسل الرسالة", "New chat", False),  # on the way to it
        ("كلم كلود بالصوت", "Talk to Claude", False),
        ("اضغط على التصميم", "Design", False),
        ("اضغط على زر الإرسال", "", False),
    ],
)
def test_the_button_that_was_asked_for(text, name, wrong):
    assert buttons.wrong(folded(text), [name]) is wrong


def test_a_second_screenshot_is_not_the_answer_to_send_it(monkeypatch):
    async def script(pc):
        assert await pc.ask("صور الشاشة") == ["press cmd+printscreen"]
        lines = await pc.ask("أرسل التصوير لكلود", wait=20)
        assert lines == ['open "Claude"', "press ctrl+v"]
        assert pc.confirms == [], "opening and pasting send nothing"

    built = play(
        monkeypatch,
        script,
        planner=[
            'press win+printscreen\ndone "sent"\n',
            'open "Claude"\npress ctrl+v\ndone "ok"\n',
            'done "the picture shows in the box"\n',
        ],
        decider="local",
    )
    assert "Do not take another" in str(built[0])
    assert "taken already, not a new one" in str(built[1])


def test_a_file_is_never_dragged(monkeypatch):
    async def script(pc):
        lines = await pc.ask("ضع ملف التقرير اللي قدامي في التنزيلات", wait=20)
        assert lines == ['window move_files "Downloads"']

    built = play(
        monkeypatch, script, planner=['drag 5 5 90 90\ndone "moved"\n', 'window move_files "Downloads"\ndone "ok"\n']
    )
    assert "window move_files" in str(built[1][-1])


def test_a_recording_is_not_switched_by_its_shortcut(monkeypatch):
    async def script(pc):
        assert await pc.ask("سوي لي مقطع من اللي على الشاشة", wait=20) == ["window record_start"]

    play(monkeypatch, script, planner=["press win+alt+r\n", 'window record_start\ndone "ok"\n'])


def test_the_wrong_button_is_not_pressed(monkeypatch):
    async def script(pc):
        ready(pc, button("Talk to Claude", 10), button("Send", 60))
        lines = await pc.ask("اضغط على زر الإرسال", wait=20)
        assert lines == ["press #2"]
        assert len(pc.confirms) == 1

    built = play(monkeypatch, script, planner=['press #1\ndone "sent"\n', "press #2\n", 'done "ok"\n'])
    assert "That one is #2" in str(built[1])


def test_emptying_the_bin_is_one_question_and_a_no_is_final(monkeypatch):
    async def script(pc):
        assert await pc.ask("فرغ سلة المحذوفات") == ["window empty_bin"]
        assert len(pc.confirms) == 1
        assert "سلة المحذوفات" in pc.confirms[0]["question"] and "ما يرجع" in pc.confirms[0]["question"]
        pc.approve = False
        pc.later()
        assert await pc.ask("فرغ السلة") == []
        assert "ما وافقت عليه" in pc.problems[-1]

    play(monkeypatch, script)


def test_no_file_selected_says_what_to_do(monkeypatch):
    async def script(pc):
        await pc.ask("ضع الملف على سطح المكتب")
        assert "ما فيه ملف محدد" in pc.problems[-1]

    play(monkeypatch, script, {'window move_files "Desktop"': "files_none: x"})


FIELD = dict(n=1, role="field", title="Write your prompt to Claude", x=4, y=14, w=60, h=8)
SEND = dict(n=2, role="button", title="Send", x=4, y=34, w=60, h=8)
SECRET = dict(n=3, role="field", title="Password", x=4, y=54, w=60, h=8)


@pytest.mark.parametrize(
    "line, asks",
    [
        ('open "WhatsApp"', False),
        ('open "Recycle Bin"', False),
        ("press win+printscreen", False),
        ("press ctrl+v", False),
        ('type #1 "أنا اللي أرسلتها لك"', False),
        # What sends, deletes or signs in asks as before.
        ('type #1 "أنا اللي أرسلتها لك\\n"', True),
        ('type #3 "x"', True),
        ("press #2", True),
        ("press return", True),
        ("press delete", True),
        ("click 50 50", True),
        ("window empty_bin", True),
    ],
)
def test_only_the_step_that_does_it_asks(monkeypatch, line, asks):
    as_brain_host(monkeypatch, "windows")
    table = parse_table(payload(FIELD, SEND, SECRET))
    cmd = parse_line(line, width=1000, height=1000, elements=table)
    gate = SafetyGate(LocalDecider(), platform="windows", ask_unknown_focus=False)
    v = asyncio.run(gate.assess(cmd, None, "Task: أرسل التصوير لكلود واحذف القديم"))
    assert v.action == ("confirm" if asks else "allow"), v


def test_a_profile_named_with_a_web_address_is_said_short():
    long = "work me.comhttps://www.example.com/some_page"
    c = choices.parse(
        f"choose_profile: Google Chrome: Person 1 | {long} | IT", 'open "Chrome profile ?"', text="افتح كروم"
    )
    said = choices.question(c)
    assert "http" not in said and "2) work me.com" in said
    assert choices.answer(c, "2") == long and choices.answer(c, "work me.com") == long


def test_undo_and_words_for_the_new_lines():
    assert undo.reverse(['window move_files "Desktop"']) == ("window undo_files",)
    assert undo.reverse(["window empty_bin"]) is None
    assert undo.reverse(['window copy_files "Desktop"']) is None
    assert undo.reverse(["window record_start"]) == ("window record_stop",)
    assert "Desktop" in speak.step('window move_files "Desktop"', True)
    assert "التسجيل" in speak.failed("window record_start", "recording_unseen: x", "", True)
    assert "سلة المحذوفات" in question(parse_line("window empty_bin"), request="فرغ السلة")
