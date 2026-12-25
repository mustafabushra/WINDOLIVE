"""A click whose picture is old, or older than the answer to our question, is
checked before it goes out (finding 29 of the 0.9.18 test: a click he had
approved was thrown away). What the pointer, the focus and a text cursor do to
a control is not another target; another window or button is."""

import asyncio
import sys

import pytest

import pictures
from brain_host import as_brain_host
from test_background_recovery import planner
from test_elements import SEARCH, payload
from test_server import ack, client, send, until

from windolive.picture import Picture
from windolive.server.dispatch import REACH_X, REACH_Y, difference_at, same_place

W, H = 128, 96


def button_picture(face=(225, 225, 225), text=(0, 0, 0), stripe=3, border=None):
    """A button at 40..90 x 30..54 with something like letters on it."""
    p = pictures.plain((W, H), "white")
    if border:
        pictures.paint(p, (39, 29, 91, 55), border)
    pictures.paint(p, (40, 30, 90, 54), face)
    for x in range(46, 84, stripe * 2):
        pictures.paint(p, (x, 37, x + stripe - 1, 47), text)
    return p


def place(x=65, y=42):
    return (x - REACH_X, y - REACH_Y, x + REACH_X + 1, y + REACH_Y + 1)


def same(a, b, x=65, y=42):
    return same_place(a, b, place(x, y))


def through_jpeg(p, quality=75):
    return Picture.from_jpeg(p.jpeg(quality))


def test_a_shade_a_tint_and_a_text_cursor_are_the_same_place():
    was = through_jpeg(button_picture())
    one_shade = through_jpeg(button_picture(face=(224, 225, 225)))
    hover = through_jpeg(button_picture(face=(229, 241, 251), border=(0, 120, 215)))
    assert same(was, one_shade)
    assert same(was, hover)
    field = pictures.plain((W, H), "white")
    cursor = pictures.plain((W, H), "white")
    pictures.paint(cursor, (64, 30, 66, 54), "black")
    assert same(through_jpeg(field), through_jpeg(cursor))


THEMED = {  # face and frame of a Windows button, as the pointer turns them
    "rest": ((225, 225, 225), (173, 173, 173)),
    "hover": ((229, 241, 251), (0, 120, 215)),
    "pressed": ((204, 228, 247), (0, 84, 153)),
    "dark accent": ((180, 180, 180), (60, 60, 60)),
}


def framed_button(state="rest", stripe=3, high=22, frame=True):
    """A button wider than the looked-at place with its frame inside it, as on
    a screen that reaches the brain scaled down."""
    face, line = THEMED[state]
    p = pictures.plain((W, H), (240, 240, 240))
    top = 42 - high // 2
    if frame:
        pictures.paint(p, (10, top, 120, top + high), line)
    pictures.paint(p, (11, top + 1, 119, top + high - 1), face)
    for x in range(52, 78, stripe * 2):
        pictures.paint(p, (x, 38, x + stripe - 1, 46), (0, 0, 0))
    return p


@pytest.mark.parametrize("state", ["hover", "pressed", "dark accent"])
@pytest.mark.parametrize("high", [16, 20, 22])
def test_a_frame_that_changes_color_is_the_same_button(state, high):
    was, now = (through_jpeg(framed_button(s, high=high)) for s in ("rest", state))
    assert same(was, now), difference_at(was, now, place())
    other = through_jpeg(framed_button(state, stripe=5, high=high))
    assert not same(was, other), difference_at(was, other, place())


def test_a_frame_in_only_one_picture_still_counts():
    was = through_jpeg(framed_button("hover"))
    now = through_jpeg(framed_button("hover", frame=False))
    assert difference_at(was, now, place())[1] < 1


def test_another_window_or_button_is_another_place():
    was = through_jpeg(button_picture())
    assert not same(was, through_jpeg(pictures.plain((W, H), "white")))
    assert not same(was, through_jpeg(button_picture(face=(32, 32, 32), text=(255, 255, 255))))
    assert not same(was, through_jpeg(button_picture(stripe=5)))
    # Nothing but color to tell them by: a dark window over a light one.
    light, dark = pictures.plain((W, H), "white"), pictures.plain((W, H), (40, 40, 40))
    assert not same(light, dark)


@pytest.mark.parametrize("x, y", [(0, 0), (4, 6), (W - 1, H - 1), (W - 5, 6), (65, 0), (0, 42)])
def test_a_place_at_the_edge_of_the_screen_is_compared_too(x, y):
    # Letters across the whole screen: something to tell it by at every edge.
    screens = []
    for stripe in (3, 3, 5):
        p = pictures.plain((W, H), (240, 240, 240))
        for left in range(0, W, stripe * 2):
            pictures.paint(p, (left, 0, left + stripe - 1, 10), (0, 0, 0))
            pictures.paint(p, (left, 37, left + stripe - 1, 47), (0, 0, 0))
            pictures.paint(p, (left, H - 10, left + stripe - 1, H), (0, 0, 0))
        screens.append(through_jpeg(p))
    was, now, other = screens
    assert same(was, now, x, y)
    assert not same(was, other, x, y), difference_at(was, other, place(x, y))


def test_a_place_off_the_screen_is_another_place():
    p = pictures.plain((W, H), "white")
    assert difference_at(p, p, (W, 0, W + 5, 5)) == (255.0, 0.0)


def test_a_picture_of_another_size_is_another_place():
    assert difference_at(pictures.plain((17, 17)), pictures.plain((17, 9))) == (255.0, 0.0)


# Letters of one-pixel strokes, as small text is drawn: x, y, right, bottom.
STROKES = ((0, -4, 1, 4), (4, -4, 5, 4), (0, -4, 5, -3), (0, 0, 5, 1), (0, 3, 5, 4))


def scaled_button(state, word, scale, high, top):
    """A button of a 4K screen as the brain gets it, and where its middle is."""
    face, line = THEMED[state]
    p = pictures.plain((420, 200), (240, 240, 240))
    pictures.paint(p, (20, top, 160, top + high), line)
    pictures.paint(p, (21, top + 1, 159, top + high - 1), face)
    middle = top + high // 2
    for i, letter in enumerate(word):
        x = 90 - len(word) * 3 + i * 6
        for bit, (left, up, right, down) in enumerate(STROKES):
            if ord(letter) >> bit & 1:
                pictures.paint(p, (x + left, middle + up, x + right, middle + down), (0, 0, 0))
    size = (round(p.width * scale), round(p.height * scale))
    return through_jpeg(p.resize(size)), place(round(90 * scale), round(middle * scale))


@pytest.mark.parametrize("state", ["rest", "hover", "pressed", "dark accent"])
@pytest.mark.parametrize("scale", [0.9, 0.8, 0.75, 0.67])
def test_a_scaled_down_button_is_told_by_its_words(state, scale):
    # Scaling spreads the frame over two rows and all but wipes it out at
    # rest. Wherever the button's edges fall, only the words tell.
    for high in (22, 24, 26, 28, 30, 32):
        for top in (28, 29, 30, 31):
            was, box = scaled_button("rest", "Save", scale, high, top)
            now, _ = scaled_button(state, "Save", scale, high, top)
            other, _ = scaled_button(state, "Remove", scale, high, top)
            assert same_place(was, now, box), (high, top, difference_at(was, now, box))
            assert not same_place(was, other, box), (high, top, difference_at(was, other, box))


def screen(seq, picture):
    from windolive.server.session import HEADER

    return HEADER.pack(1, 0.5, seq) + picture.jpeg(75)


def approved_click(monkeypatch, after, *, answered_after_s, elements=False):
    """A click is asked about, he says yes `answered_after_s` later, and the
    pictures `after` arrive then. What went to the client, and the notes the
    model got on its next turn."""
    as_brain_host(monkeypatch, "windows")
    seen, sent = [], []
    planner(monkeypatch, [["click 65 42"], ['done "x"']], seen)

    async def ask(self, cmd, frame, context, **kw):
        from windolive.safety.gate import Verdict

        return Verdict("confirm" if cmd.verb == "click" else "allow", "a test asks")

    monkeypatch.setattr("windolive.server.dispatch.WireGate.assess", ask)

    async def run():
        create = {"capabilities": ["element.point"], "target_app": "FixtureApp"} if elements else {}
        async with client("background", platform="windows", **create) as (ws, s):
            s.cfg.provider = "openrouter:test/planner"  # a scripted model never acts
            await ws.send(screen(18, button_picture()))
            if elements:
                here = {**SEARCH, "role": "button", "x": 40, "y": 30, "w": 50, "h": 24}
                await send(ws, "ax.elements", **payload(here, seq=18, size=(W, H)))
            await asyncio.sleep(0.05)
            await send(ws, "input.text.append", text="press it")
            q = await until(ws, "confirm.request")
            for f in s.ring.latest(8):
                f.t -= answered_after_s  # he took his time
            await send(ws, "confirm.reply", confirm_id=q["confirm_id"], approved=True)
            for i, picture in enumerate(after):
                await asyncio.sleep(0.05)
                await ws.send(screen(19 + i, picture))
            for _ in range(2):
                c = (await until(ws, "computer.commands"))["cmds"][0]
                sent.append(c)
                await ack(ws, c)
                if c["line"].startswith("done"):
                    break
            assert not s.stopped

    asyncio.run(run())
    return sent, seen[1][1]


@pytest.mark.parametrize("waited", [0.1, 5, 50])
def test_an_approved_click_runs_when_the_target_is_still_there(monkeypatch, waited):
    hover = button_picture(face=(229, 241, 251), border=(0, 120, 215))
    sent, _ = approved_click(monkeypatch, [hover], answered_after_s=waited)
    assert [c["line"] for c in sent][0] == "click 65 42"


def test_our_own_question_still_fading_out_is_waited_for(monkeypatch):
    fading = pictures.plain((W, H), (90, 90, 90))
    sent, _ = approved_click(monkeypatch, [fading, button_picture()], answered_after_s=5)
    assert [c["line"] for c in sent][0] == "click 65 42"


def test_a_yes_is_not_carried_over_to_another_target(monkeypatch):
    monkeypatch.setattr("windolive.server.dispatch.AFTER_ANSWER_S", 0.4)
    other = button_picture(stripe=5)
    sent, notes = approved_click(monkeypatch, [other], answered_after_s=5)
    assert [c["line"] for c in sent] == ['done "x"']
    assert "click 65 42 was not sent: the screen changed at the target" in notes
    assert "The user interrupted" not in notes  # nobody did


def test_a_click_on_a_known_control_is_left_to_the_client_to_check(monkeypatch):
    # The picture says "changed"; the client finds the control itself.
    sent, _ = approved_click(monkeypatch, [button_picture(stripe=5)], answered_after_s=5, elements=True)
    assert sent[0]["line"] == "click 65 42" and sent[0]["element"] == {"table": "t1", "n": SEARCH["n"]}


def test_a_client_that_cannot_check_gets_no_control_with_a_click(monkeypatch):
    sent, _ = approved_click(monkeypatch, [button_picture()], answered_after_s=5)
    assert "element" not in sent[0]


@pytest.mark.skipif(sys.platform != "win32", reason="real Windows controls")
def test_the_limits_hold_on_real_windows_controls(capsys):
    """Themed buttons and a text box, drawn by Windows and read back from the
    screen as the client does, in every state the pointer and focus bring."""
    from windows_controls import shots

    at_100, names = shots()
    rows, wrong = [], []
    for scale in (1.0, 0.75):  # a 4K screen reaches the brain scaled down
        for name, same, a, b, (x, y) in names(at_100):
            size = (round(a.width * scale), round(a.height * scale))
            p, q = (through_jpeg(f.resize(size) if scale != 1 else f) for f in (a, b))
            u, v = round(x * scale), round(y * scale)
            tint, kept = difference_at(p, q, place(u, v))
            got = same_place(p, q, place(u, v))
            rows.append(f"{scale} {name}: tint {tint:.0f}, kept {kept:.2f}, same {got}")
            if got is not same:
                wrong.append(rows[-1])
    with capsys.disabled():
        print("\n" + "\n".join(rows))
    assert not wrong, wrong
