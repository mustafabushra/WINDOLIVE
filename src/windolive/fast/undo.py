""" "تراجع" right after a fast command takes that command back.

Only what can be put back exactly, and never in a way that loses anything:
an app that was opened is minimized, not closed. Everything else (typing, a
sort, a web page) returns None, and "تراجع" stays what it is: Ctrl+Z in the
app in front.
"""

from __future__ import annotations

from ..commands import parse_line, quote
from .matcher import key_of

BARE_S = 15.0  # a bare "تراجع" is about our command only this soon after it
SAID_S = 180.0  # "رجع زي ما كان" names it

_BARE = frozenset(map(key_of, ("تراجع", "اتراجع", "undo", "undo it", "الغيها")))
_SAID = frozenset(
    map(
        key_of,
        (
            "تراجع عن اللي سويته", "تراجع عن اخر شي سويته", "تراجع عن اخر امر", "رجع زي ما كان", "رجعها زي ما كانت",
            "رجعه زي ما كان", "رجع كل شي زي ما كان", "رجع اللي سويته", "رجع اللي عملته", "رجعها مثل ما كانت",
            "رجع مثل ما كان", "الغ اخر امر", "الغي اللي سويته", "الغي اللي عملته", "undo that", "undo what you did",
            "undo the last command", "put it back", "put it back how it was", "take that back",
        ),
    )
)  # fmt: skip

NEW_FOLDER = " new folder "  # taking one back would delete it

_WINDOW = {"minimize": "front", "maximize": "restore", "left": "restore", "right": "restore"}
_PRESS = {
    ("volumeup",): "volumedown",
    ("volumedown",): "volumeup",
    ("mute",): "mute",
    ("playpause",): "playpause",
    ("nexttrack",): "prevtrack",
    ("cmd", "d"): "cmd+d",  # show the desktop, and back
}


def asked(text: str, age_s: float) -> bool:
    """Does `text` take back a command that ran `age_s` seconds ago?"""
    key = key_of(text)
    return (key in _BARE and 0 <= age_s <= BARE_S) or (key in _SAID and 0 <= age_s <= SAID_S)


def new_folder(lines) -> str:
    """The name of the folder `lines` made, "" when they made none."""
    for line in lines:
        p = parse_line(line)
        if getattr(p, "verb", "") == "open" and NEW_FOLDER in (text := str(p.args["text"])):
            return text.partition(NEW_FOLDER)[2]
    return ""


def bare(text: str) -> bool:
    """Does `text` ask to take back, whatever ran before?"""
    return key_of(text) in _BARE | _SAID


def _reverse(line: str) -> str | None:
    p = parse_line(line)
    verb = getattr(p, "verb", "")
    if verb == "press":
        back = _PRESS.get(tuple(p.args["keys"]))
        return f"press {back}" if back else None
    if verb == "window":
        name, action = str(p.args["text"]), p.args["action"]
        if action == "desktop":
            return "window restore_all"
        if action in ("brighter", "dimmer"):
            return "window dimmer" if action == "brighter" else "window brighter"
        if action == "close":
            return f"open {quote(name)}" if name else None
        back = _WINDOW.get(action)
        if back is None or (back == "front" and not name):
            return None
        return f"window {back} {quote(name)}" if name else f"window {back}"
    if verb == "open":
        text = str(p.args["text"])
        if ":" in text or " search " in text or NEW_FOLDER in text:
            return None
        return f"window minimize {quote(text.partition(' profile ')[0])}"
    return None


def reverse(lines) -> tuple[str, ...] | None:
    """The lines that take `lines` back, last first; None when one cannot be."""
    out = []
    for line in reversed([x for x in lines if not x.startswith("wait ")]):
        back = _reverse(line)
        if back is None:
            return None
        out.append(back)
    # Moving a window that was opened by the same request: minimizing is enough.
    if any(x.startswith("open ") for x in lines):
        out = [x for x in out if not x.startswith("window restore")]
    return tuple(out) or None
