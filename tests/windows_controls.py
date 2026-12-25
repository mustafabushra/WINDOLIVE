"""Real Windows controls on the runner's desktop, for test_same_place.py: a
window with themed buttons and a text box, and pictures of them at rest,
under the pointer, pressed, with the focus and with the text cursor."""

import ctypes
import time
from ctypes import wintypes

import mss

from windolive.picture import Picture

user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.CreateWindowExW.restype = wintypes.HWND
user32.CreateWindowExW.argtypes = [
    wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
    ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID,
]  # fmt: skip
user32.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.SendMessageW.restype = ctypes.c_ssize_t
user32.SetFocus.argtypes = [wintypes.HWND]
user32.DestroyWindow.argtypes = [wintypes.HWND]
user32.SetForegroundWindow.argtypes = [wintypes.HWND]

WS_POPUP, WS_CHILD, WS_VISIBLE, WS_BORDER = 0x80000000, 0x40000000, 0x10000000, 0x00800000
WS_EX_TOPMOST = 0x8
WM_SETFONT, BM_SETSTATE = 0x30, 0xF3
LEFT, TOP, WIDTH, HEIGHT = 200, 150, 420, 200
SAVE, DELETE, BOX, BLANK = (90, 45), (260, 45), (110, 115), (350, 170)


def pump(seconds):
    msg = wintypes.MSG()
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        while user32.PeekMessageW(ctypes.byref(msg), None, 0, 0, 1):
            user32.TranslateMessage(ctypes.byref(msg))
            user32.DispatchMessageW(ctypes.byref(msg))
        time.sleep(0.01)


def grab() -> Picture:
    with mss.MSS() as sct:
        shot = sct.grab({"left": LEFT, "top": TOP, "width": WIDTH, "height": HEIGHT})
        return Picture.from_bgrx(shot.bgra, (shot.width, shot.height))


def window(first, second, text):
    font = ctypes.WinDLL("gdi32").GetStockObject(17)  # DEFAULT_GUI_FONT
    top = user32.CreateWindowExW(
        WS_EX_TOPMOST,
        "#32770",
        "Windolive test",
        WS_POPUP | WS_VISIBLE,
        LEFT,
        TOP,
        WIDTH,
        HEIGHT,
        None,
        None,
        None,
        None,
    )
    assert top, ctypes.get_last_error()
    kids = [
        user32.CreateWindowExW(0, cls, words, WS_CHILD | WS_VISIBLE | more, x, y, w, 30, top, None, None, None)
        for cls, words, more, x, y, w in (
            ("BUTTON", first, 0, 20, 30, 140),
            ("BUTTON", second, 0, 190, 30, 140),
            ("EDIT", text, WS_BORDER, 20, 100, 300),
        )
    ]
    for kid in kids:
        user32.SendMessageW(kid, WM_SETFONT, font, 1)
    user32.SetForegroundWindow(top)
    return top, kids


def shots():
    comctl = ctypes.WinDLL("comctl32")
    comctl.InitCommonControls()
    away = (LEFT + WIDTH + 60, TOP + HEIGHT + 60)
    seen = {}

    def take(name, pointer=away, wait=0.6):
        user32.SetCursorPos(*pointer)
        pump(wait)
        seen[name] = grab()

    top, (save, _, box) = window("Save", "Delete", "")
    user32.SetFocus(top)
    take("rest")
    take("hover", (LEFT + SAVE[0], TOP + SAVE[1]))
    user32.SendMessageW(save, BM_SETSTATE, 1, 0)
    take("pressed")
    user32.SendMessageW(save, BM_SETSTATE, 0, 0)
    user32.SetFocus(save)
    take("focus")
    user32.SetFocus(box)
    # The cursor stands at the left edge of the empty box; both of its beats.
    for i in range(6):
        take(f"cursor{i}", wait=0.27)
    user32.DestroyWindow(top)
    pump(0.2)
    top, _ = window("Remove", "Save", "one two three")
    user32.SetFocus(top)
    take("other")
    user32.DestroyWindow(top)
    pump(0.3)
    seen["gone"] = grab()

    def cases(seen):
        rest = seen["rest"]
        for name in ("hover", "pressed", "focus"):
            yield f"button {name}", True, rest, seen[name], SAVE
        for i in range(6):
            yield f"text cursor {i}", True, rest, seen[f"cursor{i}"], (24, 115)
        yield "another button", False, rest, seen["other"], SAVE
        yield "another button, the second", False, rest, seen["other"], DELETE
        yield "window gone, on a button", False, rest, seen["gone"], SAVE

    return seen, cases
