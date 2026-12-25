""" "تراجع" right after a fast command takes that command back.

Only what can be put back exactly, and never in a way that loses anything:
an app that was opened is minimized, not closed. Everything else (typing, a
sort, a web page) returns None, and "تراجع" stays what it is: Ctrl+Z in the
app in front.
"""

from __future__ import annotations

from dataclasses import dataclass

from ..commands import FOLDER_IN_FRONT, LEVEL_ACTIONS, parse_line, quote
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
        if name == FOLDER_IN_FRONT:
            name = ""  # it names no window: another one is in front by now
        if action == "desktop":
            return "window restore_all"
        if action == "move_files":
            return "window undo_files"  # asked about first (safety/gate.py)
        if action == "rename_file":
            return "window rename_back"  # the client knows what it was called
        if action in ("hide_icons", "show_icons"):
            return "window show_icons" if action == "hide_icons" else "window hide_icons"
        if action == "record_start":
            return "window record_stop"
        if action in LEVEL_ACTIONS:
            return f'window {action} "back"'  # the client knows where it was
        if action in ("bluetooth_on", "bluetooth_off"):
            return "window bluetooth_off" if action == "bluetooth_on" else "window bluetooth_on"
        if action in ("mute", "unmute"):
            return "window unmute" if action == "mute" else "window mute"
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
        return f"window minimize {quote(text.partition(' profile ')[0].rpartition('/')[2])}"
    return None


# Why a line of ours cannot be taken back, by what the user is told.
GONE = "gone"  # deleted for good
BIN = "bin"  # in the Recycle Bin: the user brings it back from there
MADE = "made"  # it made or saved something; taking it back would delete it
SHOWN = "shown"  # it only opened or showed something
APPS = "apps"  # keys or text in a program: only that program can undo them


def why_not(lines) -> str | None:
    """Why `lines` cannot be taken back; None when `reverse` can."""
    if reverse(lines) is not None:
        return None
    worst = SHOWN
    for line in lines:
        p = parse_line(line)
        verb = getattr(p, "verb", "")
        if verb == "window" and p.args["action"] == "empty_bin":
            return GONE
        if verb == "window" and p.args["action"] == "delete_files":
            return BIN
        if verb == "open" and NEW_FOLDER in str(p.args["text"]):
            worst = MADE
        elif verb == "window" and p.args["action"] in ("record_stop", "save_as", "copy_files"):
            worst = MADE
        elif verb in ("press", "type", "el_press", "el_type", "click", "double", "drag") and worst == SHOWN:
            worst = APPS
    return worst


@dataclass(frozen=True)
class Op:
    """One thing a direct command did, with whether it can be taken back
    and how: decided when it ran, never promised later."""

    t: float
    words: str
    lines: tuple[str, ...]
    back: tuple[str, ...] | None
    why: str | None  # GONE, BIN, MADE, SHOWN, APPS when `back` is None

    @property
    def can(self) -> bool:
        return self.back is not None


def op(t: float, words: str, lines) -> Op:
    lines = tuple(lines)
    return Op(t, words, lines, reverse(lines), why_not(lines))


def cannot(o: Op, arabic: bool) -> str:
    """What to say for an operation that cannot be taken back."""
    what = " ".join(o.words.split())[:80]
    ar = {
        GONE: f"آخر شي سويته «{what}»، وهذا ما يرجع: اللي انحذف راح.",
        BIN: f"آخر شي سويته «{what}». اللي حذفته في سلة المحذوفات: افتحها ورجّعه منها.",
        MADE: f"آخر شي سويته «{what}». التراجع عنه يعني أحذف اللي انحفظ، وأنا ما أحذف من عندي، فاحذفه أنت لو ما تبيه.",
        SHOWN: f"آخر شي سويته «{what}»، وما فيه شي أرجّعه: هو بس فتح أو عرض. سكّره لو ما تبيه.",
    }
    en = {
        GONE: f"The last thing I did was “{what}”, and that cannot be taken back: what was deleted is gone.",
        BIN: f"The last thing I did was “{what}”. What I deleted is in the Recycle Bin: open it and restore it "
        "from there.",
        MADE: f"The last thing I did was “{what}”. Taking it back means deleting what was saved, and I do not "
        "delete on my own, so delete it yourself if you do not want it.",
        SHOWN: f"The last thing I did was “{what}”, and there is nothing to take back: it only opened or showed "
        "something. Close it if you do not want it.",
    }
    return (ar if arabic else en)[o.why or SHOWN]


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
