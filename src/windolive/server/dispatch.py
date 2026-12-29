"""Per-run bridge from the streaming planner to an acknowledging client."""

import asyncio
import base64
import math
import os
import re
import time
import uuid
from dataclasses import replace
from datetime import datetime
from urllib.parse import unquote
from contextlib import suppress

import numpy as np

from .. import draw, writing
from ..act.quartz import DryRunBackend
from ..act.executor import Executor, ExecResult
from ..brain.loop import DIFFERS, SAVES, SEEN, STOPPED_BEFORE_SEND, UNSEEN, Brain
from ..brain.prompt import SWITCH_KEYS
from ..clock import ActionTiming, spoken_time
from ..config import STILL_TURNS
from ..commands import (
    FILE_ACTIONS,
    COORD_VERBS,
    ELEMENT_REF_VERBS,
    GUIDE_VERBS,
    MENU_VERBS,
    MUTATING,
    Command,
    Rejected,
    client_line,
    command_element,
    describe_command,
    element_describe,
    element_name,
    element_names,
    parse_line,
    quote,
)
from ..elements import OPEN_CHARS, _clean_text
from ..fast import ask_what, buttons, choices, figures, files, lacks_object, levels, mail, named, place, speak, undo
from ..fast.catalog import menu as fixed_commands
from ..fast.matcher import clean, split
from ..fast.matcher import match as match_fast
from ..fast.plan import ASK, closes_a_window, closes_as_said, finishes, jobs, longer_name, named_browser, parts
from ..fast.speak import REPEATED
from ..fast.text import fold, is_arabic, stem
from ..instant import is_browser
from ..picture import Picture
from ..platforms import resolve_platform
from ..act.keys import normalize_key
from ..decide.local import risky
from ..safety import plain
from ..safety.gate import MODIFIER_KEYS, SafetyGate, Verdict, _unside, has_line_break, presses_return, window_closes
from ..tasks.routines import Recording
from .job import DENIED, FAILED, OK, REFUSED, SKIPPED, Job
from .queue_session import log


def target(cmd, frame):
    if cmd.verb in ELEMENT_REF_VERBS:
        el = cmd.args["element"]
        return dict(x=el["x"] + el["w"] // 2, y=el["y"] + el["h"] // 2, display=frame.meta.get("display", 0))
    if cmd.verb not in COORD_VERBS:
        return None
    a = cmd.args
    return dict(
        x=a.get("x", a.get("x1")),
        y=a.get("y", a.get("y1")),
        display=frame.meta.get("display", 0),
    )


CLIPBOARD_NOTICE = "I copied a picture to your clipboard. It replaced what you had copied before."

# Windows Drive types one character per SendInput call with a 15 ms pause
# (keys.rs TYPE_GAP_MS, public #939, #1129): 1,000 characters take about 15 s,
# inside the 30 s the brain waits for a command. A longer line is refused here
# before it gets a command id, and the model is told to split it.
WINDOWS_DRIVE_TYPE_CHARS = 1_000


def type_too_long(cmd: Command, mode: str, platform: str | None) -> str | None:
    """The refusal for a Windows Drive `type` line over
    WINDOWS_DRIVE_TYPE_CHARS characters, else None."""
    if cmd.verb != "type" or mode != "drive" or resolve_platform(platform) != "windows":
        return None
    n = len(cmd.args.get("text", ""))
    if n <= WINDOWS_DRIVE_TYPE_CHARS:
        return None
    return (
        f"type of {n} characters refused: Windows Drive types at most {WINDOWS_DRIVE_TYPE_CHARS} "
        f"characters in one type line. Nothing was typed. Split the text into type lines of at most "
        f"{WINDOWS_DRIVE_TYPE_CHARS} characters each."
    )


def crop_png(frame, a):
    """`copy X Y W H`: that region of `frame` as a base64 PNG with its size,
    clipped to the frame, or None when nothing of it is inside."""
    try:
        img = Picture.from_jpeg(frame.jpeg)
        box = (max(0, a["x"]), max(0, a["y"]), min(img.width, a["x"] + a["w"]), min(img.height, a["y"] + a["h"]))
        if box[2] - box[0] < 2 or box[3] - box[1] < 2:
            return None
        crop = img.crop(box)
        png = crop.png()
    except Exception:
        return None
    return dict(png=base64.b64encode(png).decode("ascii"), width=crop.width, height=crop.height)


# Coordinate lines that post no input and read the turn's own frame (the
# brain crops inspect's zoom from it before the client runs the line): a
# screen that changed since cannot make them act on the wrong thing.
READS_ITS_FRAME = frozenset({"inspect"})


# A click on something the client's list of controls does not know is checked
# by the picture round its point. A picture is never the same twice: the
# pointer tints what it rests on, a text cursor blinks, JPEG shifts a shade.
# None of that is another target. What tells one from another is its drawing:
# the letters, lines and icons that stand out from the ground they are on.
# Measured on Windows pictures (tests/test_same_place.py prints the values).
REACH_X, REACH_Y = 32, 12  # pixels each way round the point: a word's worth
TINT = 64  # the ground may turn this much lighter or darker (pressed: 51)
STANDS_OUT = 48  # a pixel this far from the ground is part of the drawing
KEPT = 0.5  # the part of the drawing that has to be there both times
FRAME_WIDTH = 3  # a control's own frame is a straight line, no thicker than this
CURSOR_WIDTH = 4  # a change no wider than this is a text cursor
SPECKS = 0.01  # the part of the place that JPEG alone may change

FRESH_S = 1.5  # a picture this young needs no second look
AFTER_ANSWER_S = 3.0  # the client sends about a picture a second: time for its question to leave the screen


def _lines(p: np.ndarray, faint: int) -> np.ndarray:
    """Where a thin line runs straight across half the place or more: a
    control's frame, never a letter. By rows; transpose for the other way."""
    off = np.zeros(p.shape[:2], bool)
    height, width = off.shape
    across = np.ones((height, width), bool)
    for side in (-1, 1):
        # Another color within the frame's width, whichever row shows it: a
        # letter just inside can have the frame's own shade in one of them.
        far = np.zeros((height, width), bool)
        for step in range(1, FRAME_WIDTH + 1):
            beside = np.arange(height) + side * step
            inside = (beside >= 0) & (beside < height)
            far[inside] |= np.abs(p[inside] - p[beside[inside]]).max(axis=2) > faint
        far[~inside] = True  # past the edge of the place nothing is known
        across &= far
    run = width // 2
    for y in np.flatnonzero(across.sum(axis=1) >= run):
        edges = np.flatnonzero(np.diff(np.concatenate(([0], across[y].view(np.int8), [0]))))
        for start, end in zip(edges[::2], edges[1::2], strict=True):
            if end - start >= run:
                off[y, start:end] = True
    return off


def _blurred(lines: np.ndarray) -> np.ndarray:
    """Scaling down and JPEG spread a line's color into the rows beside it."""
    wide = lines.copy()
    for step in range(1, FRAME_WIDTH):
        wide[step:] |= lines[:-step]
        wide[:-step] |= lines[step:]
    return wide


def _frame(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    """The lines of a control's frame that stand in both pictures. The pointer
    and the focus give them another color, and they are the same round every
    button: they tell nothing. A line in only one of the two still counts."""

    def both(a, b):
        # At rest, and scaled down, a frame can be all but gone: seen in one
        # picture, a trace of it at the same spot in the other is enough.
        (a_clear, a_trace), (b_clear, b_trace) = (
            [_blurred(_lines(p, faint)) for faint in (STANDS_OUT // 3, STANDS_OUT // 6)] for p in (a, b)
        )
        return a_clear & b_trace | a_trace & b_clear

    return both(a, b) | both(a.transpose(1, 0, 2), b.transpose(1, 0, 2)).T


def difference_at(a: Picture, b: Picture, box: tuple[int, int, int, int] | None = None) -> tuple[float, float]:
    """How `b` differs from `a` inside `box`, or as a whole: (the shade its
    ground moved by, the part of the two drawings that both have, 1 when only
    a text cursor came or went)."""
    if a.size != b.size or not a.pixels.size:
        return 255.0, 0.0
    # Near the edge of the screen the place is the part that is on it.
    left, top, right, bottom = box or (0, 0, a.width, a.height)
    left, top, right, bottom = max(0, left), max(0, top), min(a.width, right), min(a.height, bottom)
    if left >= right or top >= bottom:
        return 255.0, 0.0
    # A frame can stand on the very edge of the place: it is looked for in a
    # little more than the place.
    x, y = max(0, left - FRAME_WIDTH), max(0, top - FRAME_WIDTH)
    wide = (x, y, min(a.width, right + FRAME_WIDTH), min(a.height, bottom + FRAME_WIDTH))
    frame = _frame(*(p.crop(wide).pixels.astype(np.float32) for p in (a, b)))
    frame = frame[top - y : bottom - y, left - x : right - x]
    a, b = (p.crop((left, top, right, bottom)) for p in (a, b))
    # Each pixel as its distance from the ground it is on.
    shown = [p.pixels.astype(np.float32) for p in (a, b)]
    grounds = [np.median(p, axis=(0, 1)) for p in shown]
    was, now = (p - ground for p, ground in zip(shown, grounds, strict=True))
    tint = float(np.abs(grounds[1] - grounds[0]).max())
    then, still = (np.abs(p).max(axis=2) > STANDS_OUT for p in (was, now))
    same_color = np.abs(shown[1] - shown[0]).max(axis=2) <= STANDS_OUT
    # The window round a control keeps its color when the control turns: it
    # only seems to stand out from the new ground.
    drawn = (then & still | (then | still) & ~same_color) & ~frame
    changed = drawn & ~same_color & (np.abs(now - was).max(axis=2) > STANDS_OUT)
    columns = np.flatnonzero(changed.any(axis=0))
    if changed.mean() <= SPECKS or columns[-1] - columns[0] < CURSOR_WIDTH:
        return tint, 1.0
    return tint, 1.0 - float(changed.sum() / drawn.sum())


def same_place(a: Picture, b: Picture, box: tuple[int, int, int, int] | None = None) -> bool:
    tint, kept = difference_at(a, b, box)
    return tint <= TINT and kept >= KEPT


def changed_at(cmd, frame, latest) -> bool:
    """Is something else now where this line would act?"""
    point = target(cmd, frame)
    if not point or latest is frame:
        return False
    if (frame.width, frame.height) != (latest.width, latest.height):
        return True
    # A picture arrives before the note that says which display it shows.
    # Until then its display is a guess, and the picture itself decides.
    told = frame.meta.get("meta_received") and latest.meta.get("meta_received")
    if told and frame.meta.get("display") != latest.meta.get("display"):
        return True
    if frame.jpeg == latest.jpeg:
        return False
    x, y = point["x"], point["y"]
    u, v = cmd.args.get("x2", x), cmd.args.get("y2", y)
    box = (min(x, u) - REACH_X, min(y, v) - REACH_Y, max(x, u) + REACH_X + 1, max(y, v) + REACH_Y + 1)
    return not same_place(Picture.from_jpeg(frame.jpeg), Picture.from_jpeg(latest.jpeg), box)


def needs_a_look(cmd, frame, now, answered=None) -> bool:
    """Must the target be looked at again before this line goes out? Yes when
    its picture is old, or was taken before our own question closed."""
    if cmd.verb in ELEMENT_REF_VERBS:
        return False  # the client re-reads the element itself before acting
    if cmd.verb in READS_ITS_FRAME:
        return False  # posts no input; its zoom comes from the turn's own frame (public #938)
    if target(cmd, frame) is None:
        return False
    return now - frame.t > FRESH_S or answered is not None and answered > frame.t


def stale(cmd, frame, latest, now):
    return needs_a_look(cmd, frame, now) and changed_at(cmd, frame, latest)


def _reported_name(name: str) -> str:
    """A client's held-key name as the gate names it: mouse_left -> mouse,
    ctrl -> control, alt -> option, win -> cmd, rightctrl -> control. A name
    normalize_key does not know stays as sent, lowercased."""
    k = name.strip().lower()
    if k.startswith("mouse"):
        return "mouse"
    return _unside(normalize_key(k, spellings=False) or k)


# A question that comes from the words of the request, not from what the line does.
BY_WORDS = "risk "
CLEARS_TEXT = re.compile(r'menuitem "(?:delete|حذف|مسح)(?:\s.*)?"', re.IGNORECASE)
# What one yes covers for the rest of its request (Session.said_yes).
REWRITE = "clear it and write"
TOGETHER = "close them all"
LIST_FIELD = "the focused element is combobox"
FIELD_ROLES = frozenset({"field", "combobox"})

CONFIRM_S = 60  # how long a question waits for its answer; then it is a no


CLICKS = frozenset({"click", "double"})
# What a click is aimed at. A page, a terminal or a text is a surface: finding
# it again says nothing about what stands at the point.
CLICKED_ROLES = frozenset(
    {"button", "link", "tab", "menuitem", "cell", "row", "checkbox", "radio", "field", "combobox"}
)


class WireGate(SafetyGate):
    def __init__(self, session, decider):
        self.s = session
        cfg = session.cfg
        live = session.mode != "dry-run"
        super().__init__(
            decider,
            live=live,
            confirm=self.ask,
            threshold=cfg.risk_threshold,
            timeout_s=cfg.risk_timeout_s,
            # risk_check = "off" only applies to dry runs. In background and
            # drive mode, sends, deletes, purchases, payments and credentials
            # are always risk-checked, whatever the config file says; they ask
            # first unless the user turned confirmations off in the app.
            mode=cfg.risk_check if not live else "mutating",
            confirmations=getattr(session, "confirmations", True),
            platform=getattr(session, "platform", None),
            fast_path=cfg.risk_fast_path,
            ask_unknown_focus=getattr(cfg, "ask_unknown_focus", True),
        )

        self.unanswered = False  # the last question ran out of time
        # The lines a fast command runs: the request itself said them.
        self.asked_for: frozenset[str] = frozenset()
        # Windows that are closed after one question naming them all.
        self.together: tuple[str, ...] = ()
        self.held = session.held
        self.line = session.typed_line

    def reported_held(self) -> set[str]:
        """Keys the client says are down (client.state `held`), named as the
        gate names them (mouse_left is the mouse). The Windows and Linux
        clients send ctrl, alt and win, the gate's rules say control, option
        and cmd, so each name goes through normalize_key and loses its side
        (rightctrl is control). A report the gate cannot read counts as every
        modifier held."""
        names = self.s.state.get("held") or []
        if not isinstance(names, list) or not all(isinstance(k, str) for k in names):
            return set(MODIFIER_KEYS)
        return {_reported_name(k) for k in names}

    # The gate's own held set holds only keys it approved; the client
    # reports what is really down. After a desync (a reconnect with cmd
    # still down, the set cleared on Paused or Listening) either can miss a
    # key, so a key either one holds counts: `press delete` under a reported
    # cmd asks like `press cmd+delete`.
    def held_keys(self, held=()):
        return super().held_keys(set(held) | self.reported_held())

    def mouse_held(self, held=()):
        return super().mouse_held(set(held) | self.reported_held())

    def question(self, cmd, verdict):
        """What the line does, for the person who has to say yes or no."""
        s = self.s
        frame = s.ring.newest()
        task = s.tasks.get(s.current) if s.current is not None else None
        if task is not None and self._rewrites(cmd, verdict):
            return plain.rewrite_question(task.title)
        if task is not None and cmd.raw in self.together:
            return plain.close_all_question([parse_line(x).args["text"] for x in self.together], task.title)
        return plain.question(
            cmd,
            verdict.reason,
            verdict.target,
            app=s.target_app or "",
            request=task.title if task is not None else "",
            typed=(self.line.last or self.typed_line) if presses_return(cmd) else "",
            size=(frame.width, frame.height) if frame is not None else None,
        )

    async def ask(self, cmd, verdict):
        s = self.s
        key = uuid.uuid4().hex
        await s.label("Waiting for you")
        # A floor on the target names what the line lands on: `press space
        # (button "Delete selected")`, `press #2 (button "OK" in dialog ...)`.
        target = (
            verdict.reason.removeprefix("target is ")
            if verdict.reason.startswith("target is ")
            else (verdict.reason if verdict.reason.startswith("the focused element") else "")
        )
        what = f"{cmd.raw} ({target})" if target else describe_command(cmd)
        asked = self.question(cmd, verdict)
        # Why, for the app's log: the rule or the score, never the names or
        # the text in it.
        why = re.sub(r'"[^"]*"?', '"..."', verdict.reason)[:120]
        log(f"consent: asked for {cmd.verb} ({why})")
        with s.waiting_for_user(), s.consent_open(asked):
            approved = await s.request(
                key,
                "confirm.request",
                CONFIRM_S,
                confirm_id=key,
                cmd_id=s.cmd_id,
                summary=what + (" (held: " + ", ".join(sorted(self.held)) + ")" if self.held else ""),
                countdown_s=CONFIRM_S,
                question=asked,
            )
        self.unanswered = approved is None
        if self.unanswered:
            s.question_closed_t = s.clock.now()
        await s.label("Working")
        if approved is True and s.current is not None:
            if self._rewrites(cmd, verdict):
                s.said_yes.add((s.current, REWRITE))
            elif cmd.raw in self.together:
                s.said_yes.add((s.current, TOGETHER))
            elif verdict.reason.startswith(LIST_FIELD):
                s.said_yes.add((s.current, verdict.reason))
        return approved is True

    def _rewrites(self, cmd, v) -> bool:
        """Is this line a step of "clear it and write ..." inside the text he
        means? His yes covers the whole request (his words: once), and nothing
        outside that text: a file, a window or a Send button still asks."""
        s = self.s
        task = s.tasks.get(s.current) if s.current is not None else None
        if task is None or not place.clears_and_writes(task.title):
            return False
        page = s.writing is True
        el = command_element(cmd)
        role = str(el.get("role") or "") if el else ""
        if page and v.reason.startswith(BY_WORDS) and self._stays_on_the_page(cmd, v.target):
            # Only the word "clear" in the request made it ask (0.9.18: a
            # click into the text, then a second question for the delete).
            return True
        if cmd.verb in ("el_press", "el_focus"):
            return role in FIELD_ROLES or role == "document" and s.writing is not False
        if cmd.verb in ("type", "el_type"):
            text = cmd.args["text"]
            if self.text_rules(text) is not None:
                return False  # a command, whatever box it is typed in
            if cmd.verb == "el_type":
                return role in FIELD_ROLES or role == "document"
            return page or self._in_a_field() and not has_line_break(text)
        if cmd.verb == "press":
            keys = set(cmd.args["keys"])
            if keys not in ({"control", "a"}, {"delete"}, {"forwarddelete"}):
                return False
            return page or self._in_a_field()
        return False

    @staticmethod
    def _stays_on_the_page(cmd, target: str) -> bool:
        """A click or a key inside the writing program in front, on nothing
        that sends, pays or deletes by its name; its menu's own "Delete"
        clears the text that is selected."""
        if cmd.verb == "press":
            return not presses_return(cmd)
        return cmd.verb in ("click", "double", "drag", "el_press", "el_focus") and (
            not risky(target) or bool(CLEARS_TEXT.fullmatch(target))
        )

    def _harmless_sum(self, cmd, v) -> bool:
        """A key or a sum that goes into the Calculator: it sends, pays and
        deletes nothing, whatever word the request has in it."""
        if not v.reason.startswith(BY_WORDS) or not CALCULATOR.search(str(self.s.state.get("frontmost_app") or "")):
            return False
        if cmd.verb == "press":
            return len(cmd.args["keys"]) == 1 and not self.held_keys()
        return cmd.verb in ("type", "el_type") and figures.keys_of(cmd.args["text"]) is not None

    def _in_a_field(self) -> bool:
        """The last thing this request put the keys into is a text box."""
        for step in reversed(self.s.jobs.of(self.s.current).worked()):
            line = step.cmd
            if line.verb in ("el_press", "el_focus", "el_type"):
                return str((command_element(line) or {}).get("role") or "") in FIELD_ROLES
            if (
                line.verb == "type"
                or line.verb == "press"
                and set(line.args["keys"])
                in (
                    {"control", "a"},
                    {"delete"},
                    {"forwarddelete"},
                )
            ):
                continue
            return False
        return False

    def _ordered_verdict(self, cmd, v):
        v = super()._ordered_verdict(cmd, v)
        if v.action == "confirm" and self._harmless_sum(cmd, v):
            return Verdict("allow", "a sum in the Calculator", v.risk, v.decision_ms, v.backend)
        if v.action == "confirm" and window_closes(cmd) and cmd.raw in self.together:
            if (self.s.current, TOGETHER) not in self.s.said_yes:
                return v  # the first of them: the question names them all
            return Verdict("allow", "the user said yes to closing them all", v.risk, v.decision_ms, v.backend)
        if v.action == "confirm" and window_closes(cmd) and self._folder_window(cmd):
            return Verdict("allow", "closing a folder's window loses nothing", v.risk, v.decision_ms, v.backend)
        if v.action == "confirm" and window_closes(cmd) and (cmd.raw in self.asked_for or self._told_to_close(cmd)):
            # "Close Chrome" is the yes. The window is asked to close as its X
            # does (never killed), so an app with unsaved work still asks.
            return Verdict("allow", "the user asked to close it", v.risk, v.decision_ms, v.backend)
        if v.action == "confirm" and (yes := {why for task, why in self.s.said_yes if task == self.s.current}):
            if v.reason.startswith(LIST_FIELD) and v.reason in yes:
                # Return again in the same list box of the same request (three
                # questions for one booking field, 0.9.17).
                return Verdict("allow", "the user said yes to this field", v.risk, v.decision_ms, v.backend)
            if REWRITE in yes and self._rewrites(cmd, v):
                return Verdict("allow", "the user said yes to the whole request", v.risk, v.decision_ms, v.backend)
        return v

    def _folder_window(self, cmd) -> bool:
        """Is it a File Explorer window, by the client's own list of the open
        windows? The name alone cannot tell: a program may have the same."""
        name = " ".join(str(cmd.args.get("text") or "").split()).casefold()[:OPEN_CHARS]
        table = getattr(getattr(self.s, "planning", None), "elements", None)
        named = [w for w in getattr(table, "open", ()) if name and w["title"].casefold() == name]
        return bool(named) and all(w["app"] == "File Explorer" for w in named)

    def _told_to_close(self, cmd) -> bool:
        """The model writes it, but the request itself says "close Edge"."""
        key = getattr(self.s, "current", None)
        task = self.s.tasks.get(key) if key else None
        return task is not None and closes_as_said(task.title, str(cmd.args.get("text") or ""))

    async def finalize(self, cmd, v):
        v = self.ordered_verdict(cmd, v)
        s = self.s
        await s.emit(
            "computer.safety.finished",
            cmd_id=s.cmd_id,
            outcome="block" if v.action == "deny" else v.action,
            risk=v.risk,
            reason=v.reason,
        )
        self.unanswered = False
        v = await super().finalize(cmd, v)
        if v.action == "deny" and self.unanswered:
            # Not a no, and not a broken connection: the agent says so.
            v.reason = v.reason.replace(
                "(not confirmed)", f"(not confirmed: nobody answered the question on screen in {CONFIRM_S} s)"
            )
        return v


class DryRunOnly(ValueError):
    """A scripted (fake:) planner asked to act outside dry-run."""

    MESSAGE = (
        "The Demo model is scripted and runs in dry-run only. "
        "Switch to Dry-run, or pick a real model for Background or Drive."
    )

    def __init__(self, message: str = MESSAGE):
        super().__init__(message)


# How the apps name each keyed vendor (Settings > Models).
VENDOR_NAMES = {
    "openrouter": "OpenRouter",
    "openai": "OpenAI",
    "anthropic": "Anthropic",
    "gemini": "Gemini",
    "deepseek": "DeepSeek",
    "vercel": "Vercel AI Gateway",
    "typesafe": "Typesafe",
}


class MissingKey(ValueError):
    """The chosen model needs an API key that is not set (code `missing_key`).

    The message leads with "No key for <provider>." so it survives the Mac
    overlay's 40 characters."""

    def __init__(self, vendor: str, env: str, platform: str | None = None):
        """`platform`: the client's, from session.create (the Mac app sends none)."""
        self.vendor, self.env = vendor, env
        name = VENDOR_NAMES.get(vendor, vendor)
        if os.environ.get("WINDOLIVE_APP_KEYS") is not None:
            # Windolive.app started this brain (cli.APP_KEYS_ENV) and strips
            # inherited keys from it: a variable would never reach it.
            super().__init__(f"No key for {name}. Paste it in Settings > Models.")
        elif platform == "windows":
            # The Windows client has no settings screen. The brain keeps the
            # user's environment, and setx keeps the key for every later start.
            super().__init__(f"No key for {name}. Run setx {env} <your key> in a terminal, then start Windolive again.")
        elif platform == "linux":
            super().__init__(
                f"No key for {name}. Run export {env}=<your key>, then start Windolive from that terminal."
            )
        else:
            super().__init__(f"No key for {name}. Add it in Settings > Models, or export {env}=<your key>.")


SCRIPTED_VENDORS = {"fake"}


def scripted(spec: str | None) -> bool:
    """True for providers that replay a fixed script instead of looking at the screen."""
    return (spec or "").partition(":")[0].strip().lower() in SCRIPTED_VENDORS


class WireSink(Executor):
    def __init__(self, session, scripted=False):
        super().__init__(DryRunBackend(), session.clock)
        self.s = session
        # Set when a scripted planner drives this sink: its lines never leave dry-run.
        self.scripted = scripted
        self.clipboard_said = False
        # The brain's stop check (SessionBrain sets it): asked again after the
        # last await before a line is posted.
        self.stopping = lambda: False
        self.releasing = lambda: False
        self.letting_go = lambda: False
        # The numbered control under a click, when the turn's list knows one
        # (SessionBrain sets it).
        self.control_at = lambda cmd, frame: None

    async def _still_there(self, cmd, frame, answered) -> bool:
        """The place this line acts on shows what the model saw there. After
        a question the picture must be younger than its window's closing."""
        s = self.s
        if answered is None or answered <= frame.t:
            return not stale(cmd, frame, s.ring.newest(), s.clock.now())
        until, seen = time.monotonic() + AFTER_ANSWER_S, frame.seq
        while (left := until - time.monotonic()) > 0:
            f = await s.ring.wait_for(lambda f, after=seen: f.seq > after and f.t > answered, left)
            if f is None:
                break
            if not changed_at(cmd, frame, f):
                return True
            seen = f.seq
        return False

    async def execute(self, cmd, frame):
        s = self.s
        if self.scripted and not s.scripted_ok(s.mode):
            return ExecResult(cmd, error="dry_run_only")
        if s.mode == "guide" and cmd.verb not in GUIDE_VERBS:
            # The brain refuses these first; this holds even if a caller skips it.
            return ExecResult(cmd, error="guide_mode: Guide never acts")
        if cmd.verb == "say":
            await s.emit("say", text=cmd.args["text"])
        if cmd.verb == "task":
            await s.publish_tasks()
        if s.local:
            s.sent_cmd_id = s.cmd_id  # runs here, in the brain: not withdrawn
            res = await super().execute(cmd, frame)
            if cmd.verb == "scroll" and res.error is None:
                s.last_scroll = (s.clock.now(), cmd.args["dx"], cmd.args["dy"])
            return res
        s.validate_mode(s.mode)
        control = None
        # A held button is let go where it went down, whatever is there now.
        answered = None if self.letting_go() else s.question_closed_t
        if needs_a_look(cmd, frame, s.clock.now(), answered):
            if "element.point" in s.capabilities:
                control = self.control_at(cmd, frame)
            if control is None and not await self._still_there(cmd, frame, answered):
                return ExecResult(cmd, error="stale_target")
        if cmd.verb == "inspect":
            await s.emit("ink.draw", shape="rect", params=cmd.args, color="#4285ff", ttl_ms=1200)
        item = dict(
            cmd_id=s.cmd_id,
            line=client_line(cmd),
            seq=frame.seq,
            frame_seq=frame.seq,
            mode=s.mode,
        )
        if point := target(cmd, frame):
            item["target"] = point
        if cmd.verb == "copy":
            # The picture is cut from the frame the model looked at, so it is
            # exactly what it asked for and nothing the client did not send.
            image = crop_png(frame, cmd.args)
            if image is None:
                return ExecResult(cmd, error="bad_command: nothing to copy in that region")
            item["image"] = image
        if cmd.verb in ELEMENT_REF_VERBS:
            if cmd.args.get("table") is None:
                return ExecResult(cmd, error="no element table")
            # The client resolves #N in this table and re-reads the element.
            item["element"] = dict(table=cmd.args["table"], n=cmd.args["el"])
            if cmd.args.get("ax_only"):
                # The line took the gate's fast path: no click or keys at the
                # element's centre if AX focus fails (ax_focus_failed).
                item["ax_only"] = True
        elif control is not None:
            # The client looks this control up again and clicks only if the
            # point is still on it.
            item["element"] = control
        decided = s.clock.now()
        await s.label("Working")
        if self.stopping():
            # A stop or interrupt landed while the label went out: post nothing.
            return ExecResult(cmd, error=STOPPED_BEFORE_SEND)
        if cmd.verb != "release" and not self.releasing() and s.frame_hold(frame) is not None:
            # A hold can arrive during the gate, confirmation or label. Even
            # after recovery this line still belongs to its pre-hold frame.
            return ExecResult(cmd, error=s.held_message())
        s.sent_cmd_id = s.cmd_id
        reply = await s.request(s.cmd_id, "computer.commands", 30, cmds=[item])
        if not reply or reply.get("ok") is not True:
            return ExecResult(cmd, error=(reply or {}).get("error") or "no acknowledgement")
        if cmd.verb in MUTATING:
            acked = s.clock.now()
            s.note_first_action(cmd.verb, acked, reply.get("observed"))
            s.acted.append((acked, cmd.verb, cmd.raw))
            s.action_times.append(
                dict(
                    line=cmd.raw,
                    frame_t=frame.t,
                    decided_t=decided,
                    posted_t=client_to_session(reply.get("at"), s.ring.newest()),
                    acked_t=acked,
                )
            )
        if cmd.verb == "copy" and s.mode != "dry-run" and not self.clipboard_said:
            # The picture replaced whatever the user had copied: say so, once per task.
            self.clipboard_said = True
            await s.emit("say", text=CLIPBOARD_NOTICE)
        if cmd.verb == "scroll":  # "again" / "a little more" repeat it (instant.py)
            s.last_scroll = (s.clock.now(), cmd.args["dx"], cmd.args["dy"])
        at = reply.get("at")
        client_t = (
            float(at) if isinstance(at, (int, float)) and not isinstance(at, bool) and math.isfinite(at) else None
        )
        result = ExecResult(cmd, posted_t=s.clock.now(), posted_client_t=client_t)
        observed = reply.get("observed")
        if cmd.verb == "open" and isinstance(observed, dict) and observed.get("open") in OPEN_KINDS:
            result.opened_kind = observed["open"]
        if cmd.verb == "open" and isinstance(observed, dict) and observed.get("via") == "open-starting":
            result.opened_starting = True
        if (
            cmd.verb in ("type", "el_type")
            and isinstance(observed, dict)
            and observed.get("typed") in ("seen", "differs", "unread")
        ):
            result.typed = observed["typed"]
            # How the text came out, never the text: without it a half-written
            # line could not be explained from the log (0.9.17).
            log(f"typed text ({len(cmd.args['text'])} characters) read back: {result.typed}")
        if cmd.verb == "press" and isinstance(observed, dict) and observed.get("via") == "explorer-open":
            result.window_came = True
        if cmd.verb == "window" and cmd.args.get("action") == "latest_file":
            result.found = found_file(reply.get("device"))
        if cmd.verb == "press" and isinstance(observed, dict) and isinstance(observed.get("copied"), bool):
            result.copied = observed["copied"]
        if cmd.verb == "open" and s.mode == "drive" and isinstance(observed, dict):
            display = observed.get("opened_app")
            if isinstance(display, str) and display.isprintable() and len(display) <= 256:
                result.opened_app = display
        return result


def found_file(device) -> tuple[str, float] | None:
    """The file a client says it found (protocol: Device.found)."""
    found = device.get("found") if isinstance(device, dict) else None
    name, at = (found.get("name"), found.get("at")) if isinstance(found, dict) else (None, None)
    if not isinstance(name, str) or not name.isprintable() or '"' in name or "/" not in name:
        return None
    return (name, float(at)) if isinstance(at, (int, float)) and math.isfinite(at) else None


# Client refusals the planner can work around. Nothing was posted for any of
# them, so another turn is safe. A safety denial, a failed post or anything
# unknown still stops the task, and so does every refusal in Drive mode, where
# the real pointer and keyboard are in play.
# What a client's `observed.open` may say an `open` opened (docs/PROTOCOL.md).
# The user means the PC's own power, not a window or an app.
POWER_WORDS = frozenset(
    fold(w)
    for w in "طفي اطفي طفيه اطفئ اطفاء ايقاف التشغيل تشغيل السكون سكون نوم نومه اسبات الخروج خروج "
    "shutdown shut restart reboot sleep hibernate sign logout log off quick".split()
)
OPEN_KINDS = frozenset({"app", "folder", "url", "draft"})

RECOVERY_HINTS = {
    "no_target_app": 'no app is receiving input yet. Write open "App name" for the app you need, or click '
    "inside one of its windows first; system-wide shortcuts such as Spotlight do not work here.",
    "open_not_found": "no app or folder has that name on this computer. Use the exact app name, or do the job "
    "in an app that is already open.",
    "off_target_app": "this session is limited to one app, so another app or a folder cannot be opened. Do the "
    "task inside the shared app, or tell the user with say what you need them to share.",
    "element_disabled": "that element is disabled right now. Look at the screenshot for what must happen first.",
    "off_target_element": "that element is not in the app you are working in. Use the elements listed this turn.",
    "background_focus": "focusing that element would bring its app to the front, which Background mode never "
    "does. Click it by its position, or type into it with type #N; if it really needs focus, say so with say "
    "and ask the user to switch to Drive mode.",
}
# The client looked for an app, a window or a browser profile and did not act:
# several fit, or none. Nothing was posted, so these are safe in every mode.
CHOICE_ERRORS = ("choose_app", "choose_profile", "choose_window")
NOT_FOUND_ERRORS = ("open_not_found", "window_not_found", "window_unchanged")
RECOVERY_HINTS |= {
    "choose_app": "several apps fit. Unless the task already says which, ask the user with say, naming these "
    "choices, and write nothing else. Otherwise write open again with the exact name.",
    "choose_profile": "the browser has several profiles. Unless the task already says which, ask the user with "
    'say, naming these profiles, and write nothing else. Otherwise write open "Chrome profile NAME" with the '
    "exact name.",
    "choose_window": "several windows fit. Unless the task already says which, ask the user with say, naming "
    "them, and write nothing else. Otherwise write the window line again with the exact title.",
    "window_not_found": "no open window has that name. Look at the screenshot: it may be closed already, or "
    "have another name.",
    "window_unchanged": "the window did not change. Look at the screenshot for a question it may be asking, "
    "such as whether to save, and ask the user before answering that.",
}
RECOVERY_HINTS |= {
    "brightness": "this screen's brightness cannot be changed from Windows (an external screen). Tell the user to "
    "use the buttons on the screen itself.",
    "brightness_same": "Windows took the new brightness but the screen still says the old one. Say that it did not "
    "change this time. Never say that this screen does not support it.",
    "brightness_short": "the brightness changed but stopped short of the level asked for. Say so.",
    "volume": "Windows found no sound output it can set, or the output did not take the level. Tell the user so.",
    "taskbar_click": 'taskbar icons are never clicked: they look alike. Write open "Name" for an app, '
    'window volume "50" for the sound, press win+a for quick settings, win+n for notifications.',
    "open_not_front": "the program that was opened has not shown its window, so the keys were not sent to "
    "another window. Look at the screenshot: when its window is there, write the line again; if it is not, "
    "tell the user with say.",
    "files_undo": "File Explorer is in front, and undo there may take back an old move or delete. Only if the "
    "user asked to undo a change to their files, write window undo_files.",
    "files_no_latest": "Windows looked, and there is no file of that kind there. Tell the user so with say.",
    "app_refused": "the app is on this computer, but Windows refused every way to open it. Tell the user so with say. "
    "Do not open its website, the Store or another app instead.",
    "onedrive_off": "no OneDrive account is set up on this computer. Tell the user so with say, and do not open "
    "OneDrive's sign-in window.",
    "shot_none": "the keys were pressed and Windows saved no new picture. Tell the user that the screenshot was NOT "
    "saved. Do not press them again.",
    "files_missing": "nothing in that folder has that name, and nothing was moved. Look at the folder for its exact "
    "name, or ask the user. Never move another one.",
    "files_kept": "that is one of the user's own main folders (Desktop, Documents...), which is never deleted. "
    "Tell the user so.",
    "files_choose": "several things there have that name. Write the line again with the whole name and its ending.",
    "files_taken": "something there has that new name already, and nothing was renamed or replaced. Tell the user with "
    "say, and ask for another name.",
    "files_named": "it has that name already, so nothing was renamed. Tell the user so.",
    "files_none": "no file is selected in the folder in front. If an earlier request already moved it, open the "
    "folder it went to and look there. Press the file once (press #N) so it is selected, then "
    "write the same line again.",
    "files_look": "File Explorer did not say what is selected. Look at the screen and write the same line once more; "
    "if it fails again, tell the user so. Never drag the file instead.",
    "files_same": "it was in the folder named here before this, and nothing was moved. If that is where the user wants "
    "it, tell them it is there already. If they named another folder, write the line again with that one.",
    "files_folder": "none of the user's folders has that name. Look for its exact name, or ask the user which folder. "
    "Never put the file somewhere else instead.",
    "files_failed": "Windows did not move it: it may be open in a program, large or protected. Look at the folder "
    "before you say anything about it, and never drag it instead.",
    "files_place": "that is no folder's name. Write one of the user's folders: Desktop, Downloads, Documents, Pictures, "
    'Music, Videos, one inside them ("Desktop/NAME"), or "Files/NAME" for a folder of that name wherever it is.',
    "radio_none": "this PC has no Bluetooth that Windows can switch. Tell the user so.",
    "radio": "Windows did not switch Bluetooth. Tell the user so.",
    "bin": "Windows did not empty the Recycle Bin. Tell the user so.",
    "recording_unseen": "the recording shortcut was pressed once and is not pressed again: a second press takes it "
    "back. Look for the recording box on the screen and say what you see. Windows records an app, not the desktop.",
    "recording_pick": "Windows' recorder is open and waits for the user: say with say that they mark the part of the "
    "screen to record and press Start, then stop. Press nothing yourself.",
    "icons": "Windows did not change the desktop icons. Tell the user so.",
    "save_app": "this program's Save as is not known. Bring the document to the front if it is not, else save it "
    "through the program's own menu, one step at a time, looking after each.",
    "save_exists": "a file with that name is there already and was not replaced. Tell the user with say, and ask for "
    "another name.",
    "save_folder": "a folder there has that very name, and nothing was saved. Ask the user with say what the file "
    "shall be called, and write nothing else.",
    "save_not": "the document is still open and was NOT saved; the Save as window was closed again. Tell the user "
    "exactly that with say. Never say it was saved.",
    "save_unseen": "the program did not open its Save as window. Look at the screen for what is in the way.",
    "save_asks": "the file is not on the disk yet. Look at the screen: the program may be asking something, and the "
    "user answers that. Never say it was saved.",
    "field_no_text": "this field does not take text that way. Press it once, press ctrl+a if it has other text, then "
    "write a plain type line.",
    "type_not_taken": "the program in front answers but did not take the text, or the rest of it: no place to write "
    "in was ready. Look at the new screenshot. If no page or box is open for the text, open or press it first. Then "
    "write only what is not there yet.",
    "recording_none": "nothing is being recorded now, so nothing was stopped. Tell the user so.",
    "recording_other": "Windows' Snipping Tool is open, and only its own Stop button ends its recording. Tell the user "
    "so. Never say that it was stopped.",
    "recording_failed": "the recording did not work and there is no video. Tell the user so.",
    "folder_exists": "something with that name is there already. Tell the user with say, and ask for another name.",
    "folder_name": "Windows takes no folder with that name. Tell the user with say, and ask for another name.",
    "app_busy": "the program in front is slow and did not answer, so nothing was sent to it. Look at the new "
    "screenshot, then write the line again or do it another way.",
}
# Refused by the client before anything was posted: safe in every mode too.
NOT_POSTED_ERRORS = (
    "taskbar_click", "open_not_front", "brightness", "brightness_same", "brightness_short", "volume", "files_undo", "folder_exists", "folder_name",
    "files_no_latest", "app_refused", "onedrive_off", "shot_none", "files_missing", "files_choose", "files_kept", "files_none", "files_look", "files_same", "files_taken", "files_named", "files_failed", "files_place", "radio", "radio_none", "bin", "recording_unseen", "recording_none",
    "recording_pick", "recording_other", "recording_failed", "files_folder", "icons", "save_app", "save_exists", "save_folder", "save_not", "save_unseen", "save_asks", "field_no_text",
    "app_busy", "type_not_taken",
)  # fmt: skip
ADDRESS_KEYS = frozenset(map(frozenset, (("control", "l"), ("control", "t"), ("option", "d"))))
# Words that ask for the same text more than once.
TWICE = frozenset(
    fold(w) for w in "مرتين ثلاث مرات كرر كررها كرره كمان ثاني ثانيه again twice times repeat copies".split()
)
ONE_LINE_H = 90  # pixels: a taller box is a message or a note, not a field with one value
ADDRESS_BAR = re.compile(r"address and search|شريط العن|العناوين", re.IGNORECASE)  # a press selects all of it
GOING_ROUND = 2  # turns in a row with nothing new, when the model is told (config.STILL_TURNS ends the job)
GOING_ROUND_NOTE = (
    "The last two turns brought nothing new. Read the confirmed commands above: do not go through the same steps again. "
    "Take another way, wait if something is still loading, or say what stops you."
)
CLOSE_NAMES = re.compile(r"\s*(?:close|[إا]غلاق|[أا]غلق|×|✕)(?:\s|$)", re.IGNORECASE)
CALCULATOR = re.compile(r"calculator|حاسبة", re.IGNORECASE)
# The Calculator's own names for its display and for the keys of a sum: the
# same in every language of Windows.
DISPLAY_IDS = frozenset({"CalculatorResults", "CalculatorAlwaysOnTopResults"})
SUM_KEY_IDS = re.compile(r"(?:num\d|plus|minus|multiply|divide|equal|decimalSeparator)Button", re.IGNORECASE)
CLEAR_KEY_IDS = re.compile(r"clear(?:Entry)?Button|backSpaceButton", re.IGNORECASE)
CLEARS_DISPLAY = ({"escape"}, {"delete"}, {"forwarddelete"})
READ_WAITS_S = (0.15, 0.3, 0.6)  # the display changes a moment after the last key
SWITCH_ROLES = frozenset({"button", "checkbox", "menuitem"})
NEW_PAGE_NAMES = re.compile(r"\b(?:blank|new)\b|فارغ|جديد", re.IGNORECASE)
MAX_AGAIN = 4  # copies of a step that already worked before the task stops
MAX_RECOVERIES = 2  # refusals in a row before the task stops
FOCUS_REPORT_LAG_S = 1.2  # a client.state this long after a focus move reflects it


def _cmd_serial(cmd_id) -> int:
    """c_000000000012 -> 12; 0 for anything else (no command run yet)."""
    if isinstance(cmd_id, str) and cmd_id.startswith("c_") and cmd_id[2:].isdigit() and len(cmd_id) <= 24:
        return int(cmd_id[2:])
    return 0


def recoverable(error, mode):
    """The planner hint for a client refusal it may recover from, else None."""
    if not isinstance(error, str):
        return None
    code = error.split(":")[0].strip()
    if error.startswith("bad_command: element takes no text"):
        code = "field_no_text"  # nothing was done; the keyboard may still write there
    if mode not in ("background", "dry-run") and code not in (CHOICE_ERRORS + NOT_FOUND_ERRORS + NOT_POSTED_ERRORS):
        return None
    return RECOVERY_HINTS.get(code)


def client_reason(error: str) -> str:
    """A refusal for the planner: its code, and for a lookup the names the
    client found (app, window and profile names: untrusted text, one line)."""
    code = error.split(":")[0].strip()
    if code not in CHOICE_ERRORS + NOT_FOUND_ERRORS and not code.startswith("files_"):
        return code
    return " ".join("".join(c if c.isprintable() else " " for c in error).split())[:500]


def client_to_session(at, frame):
    """A client-clock time on the session clock, offset by the newest frame
    (its client timestamp vs when it reached the brain; on loopback the
    upload time, a few ms, is the error). None without both."""
    client_ts = frame.meta.get("client_ts") if frame is not None else None
    if not isinstance(at, (int, float)) or not isinstance(client_ts, (int, float)):
        return None
    return at + (frame.t - client_ts)


class SessionBrain(Brain):
    recording: Recording | None = None
    # The last line that was refused: (line, the client's error, the gate's reason).
    refused: tuple | None = None
    _recoveries = 0
    stops_on_refused_line = False  # _dispatch below stops or recovers on each line

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        # What happened for the request is in its record (server/job.py); a
        # brain that belongs to no task writes into one of its own.
        self._by = 0
        self._did_from = 0  # the record's steps before this one were looked at already
        self.job = Job()
        self._again = self._again_seen = 0
        self._told_language = False
        self._told_type_into = False
        self._told_keys = False
        self._changes = self._noted = 0  # what `_note_progress` has counted already
        self._noted_once = False
        self._read = None  # the last sum whose result was read, never twice
        self._blank_looks = 0  # turns in a row on a page that gives no text
        self._told_numbers = False
        self._told_facts = False
        self._planned = False  # a model writes the lines
        # (earlier request, Windolive's question) this request may be the
        # answer to: names in them were put before the user too.
        self.answers = ("", "")
        self.meanings = ""  # what the user's own words in this request stand for («ذاكرتي»), or a lesson's next step
        self._told_open = False
        self._box: dict | None = None  # the text box the last line put the keyboard into
        self._address = ""  # "bar": the browser's address bar was just asked for; "open": its link opened
        if isinstance(self.executor, WireSink):
            self.executor.stopping = self._stopping
            self.executor.releasing = lambda: self._releasing
            self.executor.letting_go = lambda: self._releasing or self._moving_back
            self.executor.control_at = self._control_at

    def _control_at(self, cmd, frame) -> dict | None:
        """The control a click lands on, as the client can find it again: one
        of this turn's list, with a name. Anything else is known only by its
        picture."""
        table = self.table
        if cmd.verb not in CLICKS or table is None or not table.fits(frame.width, frame.height):
            return None
        under = table.controls_at(cmd.args["x"], cmd.args["y"])
        if not under:
            return None
        n, el = under[0]
        if el.get("role") not in CLICKED_ROLES:
            return None
        if not any(str(el.get(k) or "").strip() for k in ("title", "label", "placeholder", "id")):
            return None
        return dict(table=table.table, n=n)

    @property
    def job(self) -> Job:
        return self._job

    @job.setter
    def job(self, job: Job) -> None:
        """This brain works on that request from here on."""
        self._job, self._by, self._did_from = job, job.joined(), len(job.steps)

    @property
    def refusals(self) -> list[Command]:
        """The lines of this brain that were turned down and never made up for."""
        return self.job.never_done(self._by)

    @property
    def _did(self) -> list[Command]:
        """What this brain ran since the last look, and it worked."""
        return [
            s.cmd for s in self.job.worked(self._by, self._did_from) if s.cmd.verb in MUTATING and s.cmd.verb != "note"
        ]

    def _record(self, cmd, timing) -> None:
        """One line of the request and what became of it."""
        error, extra = timing.extra.get("error"), timing.extra
        if extra.get("repeat_skipped") or extra.get("skipped"):
            self.job.add(cmd, SKIPPED, by=self._by)
        elif error:
            self.job.add(cmd, FAILED, str(error), by=self._by)
        elif extra.get("verdict") == "deny":
            _, _, reason = (self.confirmed[-1] if self.confirmed else "").rpartition(" (denied: ")
            self.job.add(cmd, DENIED, reason.removesuffix(")"), by=self._by)
        else:
            sent = self.last_result is not None and self.last_result[0] is cmd
            self.job.add(cmd, OK, proof=self.last_result[2] if sent else "", by=self._by)

    @staticmethod
    def _content(text: str) -> set[str]:
        """The words and numbers of `text` that say something, in any of the
        forms they are said in ("للدمام", "الدمام")."""
        out = {n for n in figures.numbers(text)}
        for w in re.findall(r"[^\W\d_]+", text):
            w = fold(w)
            for lead in ("و", "لل", "بال", "ال", "ل", "ب"):
                if w.startswith(lead) and len(w) - len(lead) >= 3:
                    w = w[len(lead) :]
            if len(w) >= 3:
                out.add(w)
        return out

    def _note_progress(self, table) -> None:
        """What the last turn brought, read from Windows' own list of the
        controls and from the record; never from what the model says."""
        job = self.job
        moved = (changes := getattr(self.ring, "changes", 0)) > self._changes
        self._changes = changes
        did = [s for s in job.worked(self._by, self._noted) if s.cmd.verb in MUTATING]
        self._noted = len(job.steps)
        app = self.frontmost_app() or ""
        web = is_browser(app)
        brought, names = {f"app:{app}"}, set()
        elements = list(table.elements.values()) if table is not None else []
        said = self._content(" ".join((self.task, *self.answers)))
        job.empty = []
        for el in elements:
            name = " ".join(str(el.get("title") or el.get("label") or el.get("placeholder") or "").split())[:60]
            if el.get("page"):
                brought.add("page:" + str(el["page"]))
            if el.get("role") not in FIELD_ROLES:
                names.add(re.sub(r"\d+", "#", f"{el.get('role')}:{name}"))  # a clock or a counter is no news
                continue
            value = str(el.get("value") or "").strip()
            if value and self._content(value) & said:
                # A field counts when it holds what the user said; written
                # wrong, or written again, it is no step forward.
                job.filled[name or "?"] = value[:60]
                brought.add(f"field:{name}={fold(value)}")
            elif not value and name and el.get("enabled") is not False and (el.get("page") or not web):
                job.empty.append(name)
        for step in did:
            line = step.cmd
            if line.verb in ("type", "el_type"):
                if not web and step.proof == SEEN:
                    brought.add("wrote:" + line.args["text"])
            elif step.proof == SEEN or moved and not (elements and line.verb == "scroll"):
                el = command_element(line)
                on = f"{el.get('role')}:{el.get('title') or el.get('label')}" if el else line.raw
                brought.add(f"did:{line.verb}:{on}")
            elif moved and (job.page_unread or getattr(self.elements, "unread", False)):
                brought.add(f"moved:{changes}")
        if self._noted_once or job.seen:
            # A step skipped because it ran already is counted by its own guard
            # (MAX_AGAIN), which says that very step was repeated.
            skipped, self._again_seen = self._again > self._again_seen, self._again
            job.note_progress(brought, names, counts=not (self._cut_in or skipped))
            if job.still == GOING_ROUND and self._long_job():
                self.feedback.append(GOING_ROUND_NOTE)
        else:
            job.seen |= brought | names
        self._noted_once = True

    def _long_job(self) -> bool:
        return self.cfg.goes_on and self._planned and self.on_windows()

    def _stands_still(self):
        return self._long_job() and self.job.still >= STILL_TURNS

    def _pauses(self, why):
        if not self._long_job():
            return None
        self.job.paused = "still" if why == "still" else "long"
        ar = any(is_arabic(w) for w in self.task.split())
        return speak.paused(self.job.paused, list(self.job.filled.values())[-4:], self.job.empty[:4], ar)

    async def _looked(self, table) -> None:
        if self._planned and self.on_windows():
            self._note_progress(table)
        if not (self._planned and table is not None and self.on_windows() and is_browser(self.frontmost_app())):
            return
        inside = [e for e in table.elements.values() if e.get("page") or e.get("role") == "document"]
        for el in inside:
            for text in el.values():
                if isinstance(text, str):
                    self.job.read |= figures.numbers(text)
        if inside or self.job.page_unread or not table.elements:
            self._blank_looks = 0
            return
        self._blank_looks += 1
        if self._blank_looks < 2:
            self.feedback.append(
                "The page in front gives no text yet: it may still be loading. Wait and look once more."
            )
            return
        # Neither the extension nor Windows gives the page's text.
        self.job.page_unread = True
        self.feedback.append(
            "The page in front gives no text and no controls. Work from the screenshot: press with coordinates, and use "
            "inspect before you repeat a number."
        )
        log("page: no text could be read; working from the screen")
        if any(is_arabic(w) for w in self.task.split()):
            await self.executor.s.emit("say", text="ما قدرت أقرأ نص الصفحة، فأشتغل من اللي أشوفه على الشاشة.")
        else:
            await self.executor.s.emit("say", text="I could not read the page's text, so I work from what I see on it.")

    def frontmost_app(self):
        """The client's last report (client.state); None in Private mode when
        another app is in front, or before the first report."""
        name = self.executor.s.state.get("frontmost_app")
        return name if isinstance(name, str) else None

    def notes_app(self):
        """The target app when the session has one (input goes only there),
        else the app the client reports in front."""
        return self.executor.s.target_app or self.frontmost_app()

    def clicks_keep_app(self):
        """Keys go to the target's process whatever a click hits: Background
        mode with a target app, or Private capture (Drive posts keys to the
        target's pid there). In Drive with Screen capture, or without a
        target, keys follow the app in front or the app last pointed at, and a
        click on a covered part of a window moves them."""
        s = self.executor.s
        return bool(s.target_app) and (s.mode == "background" or bool(s.private_capture))

    async def front_bundle(self):
        """The bundle id the client reports for the app input goes to
        (client.state `frontmost_bundle`: in Private mode the target's, only
        while it is in front). Trusted only from a report whose focus was read
        after the last command this session sent finished (`after_cmd` is that
        command): an older one may name Notes while a scroll since sent keys
        to Slack (a move or scroll does not mark focus as moved). No report
        that fresh: None, and Return asks."""
        s = self.executor.s
        bundle = s.state.get("frontmost_bundle")
        if not isinstance(bundle, str) or len(bundle) > 255 or self.client_focus() is None:
            return None
        focus = s.state.get("ax_focus")
        if not isinstance(focus, dict) or _cmd_serial(focus.get("after_cmd")) != s.serial:
            return None
        return bundle

    def _note_focus_moved(self):
        # Kept on the session, not this brain: each task (and each Insert)
        # gets a new brain, and the client's report may predate any of them.
        super()._note_focus_moved()
        s = self.executor.s
        s.focus_moved_t = self._focus_moved_t
        s.focus_moved_serial = s.serial

    def client_focus(self):
        """The focused element of the target app (the frontmost app without
        one) from the client's last client.state `ax_focus`: {role, title,
        context?}, where context is the title and text of the dialog around
        it. Untrusted app text, read only by the safety gate.

        None when the report may predate the last line that moved focus.
        `after_cmd` names the last command the client had run when it started
        reading focus; a focus-moving line with a later id makes the report
        stale however recently it arrived (a slow read reports old focus).
        A report without `after_cmd` counts only before any line moved focus.
        Also, a report counts only once it arrived FOCUS_REPORT_LAG_S after
        that line ran."""
        s = self.executor.s
        if getattr(s, "state_t", 0.0) < getattr(s, "focus_moved_t", 0.0) + FOCUS_REPORT_LAG_S:
            return None
        f = s.state.get("ax_focus")
        if not isinstance(f, dict):
            return None
        after = _cmd_serial(f.get("after_cmd"))
        if after < getattr(s, "focus_moved_serial", 0) or after > s.serial:
            # Older than the last focus move, or naming a command this
            # session never sent (c_999999999999): not a report to trust.
            return None
        role, title, context = (_clean_text(f.get(k)) for k in ("role", "title", "context"))
        if not role:
            return None
        el = {"role": role[:64]}
        if title:
            el["title"] = title
        if context:
            el["dialog"] = context
        return el

    async def _dispatch(self, cmd, timing, frame, assessment=None, plan=None):
        if cmd.verb == "point" or self.refuses(cmd):
            # Not sent to the client: the pointer lane returns lines, and each
            # one comes back through this method (cmd id, gate, client ack).
            # Guide mode refuses acting lines before they get a command id.
            return await Brain._dispatch(self, cmd, timing, frame, assessment, plan)
        s = self.executor.s
        letter = None
        if cmd.verb == "email":
            page, letter, why = self.email_page(cmd)
            if page is None:
                self._turn_down(cmd, timing, assessment, why)
                return
            # From here on it is an ordinary `open`: the gate and the client
            # see the link, the model only ever its own line.
            if assessment:
                assessment.cancel()
            cmd, assessment, plan = page, None, None
        elif self._planned and self.on_windows():
            if (link := self.typed_link(cmd)) is not None:
                # A web address: Windows opens it itself, in the user's
                # browser, and nothing is sent to anybody.
                if assessment:
                    assessment.cancel()
                cmd, assessment, plan = link, None, None
                self._address = "open"
            elif self._address == "open" and cmd.verb == "press" and cmd.args["keys"] == ["return"]:
                self._address = ""
                self._skip(cmd, timing, assessment, "the link is open already")
                return
            elif cmd.verb in MUTATING:
                keys = frozenset(cmd.args["keys"]) if cmd.verb == "press" else frozenset()
                if keys in ADDRESS_KEYS:
                    self._address = "bar"
                elif cmd.verb == "type":
                    # A line break typed on such a page is a new line too: it
                    # was asked about as something that sends (0.9.17).
                    self.gate.writer_page = has_line_break(cmd.args["text"]) and s.writing is True
                    if self.gate.writer_page and assessment is not None:
                        assessment.cancel()
                        assessment = plan = None
                else:
                    # Return in the address bar goes to a page or searches: it
                    # sends nothing. Known only while a browser is in front.
                    bar = self._address == "bar" and keys == {"return"}
                    self.gate.address_line = bar and is_browser(self.frontmost_app())
                    # Return on the page of a writing program is a new line
                    # (0.9.16, his choice): the client's last result says
                    # whether one is in front, and nothing else is trusted.
                    self.gate.writer_page = "return" in keys and keys <= {"return", "shift"} and s.writing is True
                    if (bar and self.gate.address_line or self.gate.writer_page) and assessment is not None:
                        assessment.cancel()
                        assessment = plan = None
                    self._address = ""
            if self._ran_already(cmd, timing, assessment) or self._not_that_way(cmd, timing, assessment):
                return
        if (self.interrupted.is_set() or self.killswitch.stopped) and not self._releasing:
            self._not_run(cmd)
            if assessment:
                assessment.cancel()
            return
        if self.refuses_draw(cmd, timing, assessment):
            return  # over a limit or not drawable on this client: no command id, the run goes on
        if self.skips_past_stroke_limit(cmd, timing, assessment):
            return  # past this turn's mouse-drawing limit: no command id, the run goes on next turn
        if self.refuses_long_type(cmd, timing, assessment):
            return  # too long for Windows Drive: no command id, the model splits it next turn
        if not s.local:
            self.executor.held.keys = list(s.state.get("held", []))
        s.serial += 1
        s.cmd_id = f"c_{s.serial:012d}"
        # Where the line will act, so the overlay can fly there while the gate
        # decides (feedback only: nothing is posted before the gate allows it,
        # and a denied or stopped line never reaches the client).
        preview = target(cmd, frame) if cmd.verb in MUTATING and cmd.verb != "copy" and s.mode != "guide" else None
        cmd_id = s.cmd_id
        if preview:
            await s.emit("computer.safety.started", cmd_id=cmd_id, target=preview, frame_seq=frame.seq)
        else:
            await s.emit("computer.safety.started", cmd_id=cmd_id)
        try:
            await super()._dispatch(cmd, timing, frame, assessment, plan)
        finally:
            self.gate.address_line = False
            self.gate.writer_page = False
            if preview and s.sent_cmd_id != cmd_id:
                # It showed where it would act but never went out (blocked,
                # declined, stale target, repeat guard, stopped): the client
                # takes the overlay back instead of leaving it on that target.
                with suppress(Exception):
                    await s.emit("computer.safety.finished", cmd_id=cmd_id, withdrawn=True)
        timing.extra["cmd_id"] = s.cmd_id
        self._record(cmd, timing)
        await self.report(timing)
        if timing.extra.get("repeat_skipped") or timing.extra.get("skipped"):
            # The repeat guard skipped it, or a stop landed while it was gated
            # and it was never sent: the stop or interrupt already in force
            # decides what happens next.
            return
        error = timing.extra.get("error")
        if letter is not None and not error and timing.extra.get("verdict") != "deny":
            self.job.mail, self.job.mail_told = letter, False
        if error and (cmd.verb in draw.ALL_DRAW_VERBS or cmd.verb in READS_ITS_FRAME):
            # A drawing the client could not show (over a password field, too
            # many on screen, drawing paused), or an inspect the client failed:
            # the model gets the feedback line, nothing was acted on, the run
            # goes on. Interrupting here dropped the turn's `done` (public #938).
            return
        if error or timing.extra.get("verdict") == "deny":
            _, _, reason = (self.confirmed[-1] if self.confirmed else "").rpartition(" (denied: ")
            self.refused = (cmd, str(error or ""), "" if error else reason)
            if (action := self._settles(cmd)) and not str(error).startswith("files_same"):
                self.job.owed = (action, f"{cmd.raw} did not run ({client_reason(str(error or 'not allowed'))})")
            self._done_summary = None
            # A previous click may have succeeded. Its screen cannot verify the refused step.
            self._refused_turn = True
            self.interrupt("command rejected")
            if error == "stale_target":
                log(f"not sent: the screen changed at the target ({cmd.verb})")
                self.feedback.append(
                    f"{cmd.raw} was not sent: the screen changed at the target. Look at the new screenshot, and "
                    "write the line again only if it is still right."
                )
                if not await s.ring.wait_for(lambda f: f.seq > frame.seq, 5):
                    self.killswitch.trigger("no fresh frame")
            elif str(error).startswith("app_slow") and self._recoveries < MAX_RECOVERIES:
                self._recoveries += 1
                self.feedback.append(
                    f"{cmd.raw} was given to the program, which has not answered yet: it may still happen. Look at the "
                    "new screenshot first, and write the line again only if it clearly did nothing."
                )
            elif (hint := recoverable(error, s.mode)) and self._recoveries < MAX_RECOVERIES:
                if str(error).split(":")[0].strip() in CHOICE_ERRORS:
                    self.job.choices = (
                        cmd.verb,
                        *(x.strip() for x in str(error).rpartition(":")[2].split("|") if x.strip()),
                    )
                    choice = choices.parse(error, cmd.raw, (), text=self.task, t=s.clock.now())
                    if choice is not None and self._planned and self.on_windows() and not self._says_which(choice):
                        # One way to ask, for a direct command and for a
                        # model's line alike: the session puts the question,
                        # and the answer runs this line with the name picked.
                        self.job.asking = replace(choice, open_ended=True)
                # The client refused the line and posted nothing: tell the
                # planner why and let it try another way on the next turn.
                self._recoveries += 1
                self.feedback.append(f"{cmd.raw} did not run ({client_reason(error)}): {hint}")
            else:
                self.killswitch.trigger("command failed or denied")
        elif cmd.verb == "note":
            await s.publish_tasks()
        elif cmd.verb in MUTATING:
            self.job.just_ran = self._once(cmd)
            self._box = self._box_pressed(cmd, frame)
            if cmd.verb == "press" and "printscreen" in cmd.args["keys"]:
                s.last_picture = (s.clock.now(),)
            if (found := self.last_result[1].found) is not None:
                self.job.found = found
                when = spoken_time(datetime.fromtimestamp(found[1]), False)
                self.feedback.append(
                    f'Windows looked: the newest one is "{found[0]}", from {when}. That is the file the user means. '
                    "Write that exact name in the next line, and look for no other."
                )
            self._recoveries = 0
            if self.job.owed is not None and self._makes_up_for(cmd, self.job.owed[0]):
                self.job.owed = None
            if self.recording is not None and timing.extra.get("verdict") in ("allow", "confirm"):
                hit = None
                if cmd.verb in COORD_VERBS:
                    x, y = ("x1", "y1") if cmd.verb == "drag" else ("x", "y")
                    hit = self._hit(cmd.args[x], cmd.args[y])
                self.recording.acknowledge(cmd, hit)

    @staticmethod
    def _settles(cmd) -> str:
        """The action of a line whose result is what a task is about: when it
        fails, nothing else on the screen shows that."""
        action = cmd.args.get("action") if cmd.verb == "window" else ""
        return (
            action
            if action in (*FILE_ACTIONS, "rename_file", "delete_files", "save_as", "record_start", "record_stop")
            else ""
        )

    def _makes_up_for(self, cmd, action) -> bool:
        """May this line, which worked, have done what the refused one did not?"""
        if self._settles(cmd):
            return self._settles(cmd) == action
        if action in FILE_ACTIONS:
            return cmd.verb == "press" and {"control", "v"} <= set(cmd.args["keys"])
        return action == "save_as" and cmd.verb in ("press", "el_press", "click")

    def _owes(self):
        return self.job.owed[1] if self.job.owed is not None and self.on_windows() else None

    def _shown_done(self):
        """From the request's record, never from what the model says."""
        return self.job.shown_done(parts=len(jobs(self.task)), saves=bool(SAVES.search(self.task)))

    def _says_which(self, choice) -> bool:
        """Does the request name exactly one of the choices, whole?"""
        said = set(clean(self.task).folded)
        named = [o for o in choice.options if (w := {fold(x) for x in re.findall(r"\w+", o)}) and w <= said]
        return len(named) == 1

    def menu(self):
        return fixed_commands(scrolls=False) if self._planned and self.on_windows() and not self.cfg.guide else ""

    def read_as(self, parsed):
        """`command ID` and `suggest ID` (commands.MENU_VERBS): the model
        proposes, `Session.linked` decides. After a question nothing of the
        reply runs."""
        out = []
        for p in parsed:
            if self.job.near is not None:
                break
            if isinstance(p, Command) and p.verb in MENU_VERBS:
                out.extend(self._linked(p))
            else:
                out.append(p)
        return out

    def _linked(self, p) -> list:
        action, how = self.executor.s.linked(self.task, p.args["id"], p.verb == "command")
        if action is None or action.scroll:
            why = how if action is None else "write a scroll line for it"
            return [Rejected(raw=p.raw, reason=f"{why}. Do what the user asked in the usual way", index=p.index)]
        if how == ASK or p.verb == "suggest":
            self.job.near = action
            return []
        self.job.linked.update(action.lines)
        return [parse_line(line, index=p.index) for line in action.lines]

    def _press_is_all(self):
        return not self.on_windows() or buttons.only_a_press(clean(self.task).folded) and not jobs(self.task)

    def _did_nothing(self):
        return self.on_windows() and self._planned and not self.job.acted()

    def _asks(self):
        if self.job.missing:
            return ask_what(self.job.missing, any(is_arabic(w) for w in self.task.split()))
        if self.job.asking is not None:
            return choices.question(self.job.asking)
        return self.executor.s.near_words(self.task, self.job.near) if self.job.near is not None else None

    def _finished_by(self):
        did, self._did_from = self._did, len(self.job.steps)
        if (
            not did
            or did[-1].verb != "window"
            or self.job.owed is not None
            or not self._planned
            or not self.on_windows()
        ):
            return None
        if not finishes(self.task, did[-1].args["action"]):
            return None
        ar = any(is_arabic(w) for w in self.task.split())
        return f"{'تم' if ar else 'Done:'} {speak.step(did[-1], ar)}"

    def on_windows(self) -> bool:
        """The user's own PC, not a session bound to one app."""
        check = getattr(self.executor.s, "fast_windows", None)
        return bool(check and check())

    @staticmethod
    def _once(cmd) -> str:
        """The line, when running it a second time right after it worked can
        only be a slip: a second screenshot, the same thing opened again."""
        if cmd.verb == "open" or cmd.verb == "press" and "printscreen" in cmd.args["keys"]:
            return cmd.raw
        return ""

    def _ran_already(self, cmd, timing, assessment) -> bool:
        """A weaker model took the same screenshot three times and never got
        to the other parts of the request. The second copy does not run, and
        the model is told to go on with the next part."""
        line = self._once(cmd)
        if not line or line != self.job.just_ran or self._stopping():
            return False
        self._again += 1
        self._skip(cmd, timing, assessment, "it already ran and worked")
        ran = self.job.worked()[-1]
        if ran.cmd.raw == cmd.raw and ran.proof == UNSEEN and "://" not in cmd.raw:
            # 0.9.17: Word was still starting behind Notepad, and the model
            # opened it five times more.
            self.feedback.append(
                f"{cmd.raw} already ran: it is still starting, or its window is behind another one. It was not opened "
                f"again. Write window front {quote(cmd.args['text'])} to bring it forward, or wait 2000 and look."
            )
        else:
            self.feedback.append(
                f"{cmd.raw} already ran and worked, so it was not run again. Go on with the next part of the task, "
                "or write done if nothing is left."
            )
        if self._again > MAX_AGAIN:
            self.refused = (cmd, "", REPEATED)
            self.killswitch.trigger(REPEATED)
        return True

    def _heard_address(self, text: str) -> str | None:
        """A mail address in `text` that no written source holds: not typed
        by the user in this session, not kept in «ذاكرتي», not on the screen."""
        found = mail.ADDRESS.findall(unquote(text))
        if not found:
            return None
        s = self.executor.s
        people = s.mail_people() if hasattr(s, "mail_people") else None
        if people is None:
            return None
        table = self.elements.latest if self.elements is not None else None
        seen = (
            " ".join(str(v) for e in table.elements.values() for v in e.values()).lower() if table is not None else ""
        )
        return next((a for a in found if not people.trusts(a) and a.lower() not in seen), None)

    def _against_the_record(self, cmd) -> str | None:
        """The general rules for a model's line, read from the request's own
        record and words, whatever the request is. None: the line may go on.

        1. A file action that Windows did and checked is not sent a second
           time in the same request: what it named is gone or moved, and a
           second time can only fail or reach something else of that name.
           A new request has a new record, so asking again is never stopped.
        2. A delete goes only to a name the user said (or that Windolive
           put before them in its question): never to one the model chose.
        3. A text that was written is not written a second time beside itself.
        4. A text that nobody gave is not made up: the user is asked for it.
        5. A setting of the PC that the request does not name stays as it is.
        6. What is made, saved or moved goes to the place the request names.
        """
        if (why := self._other_setting(cmd) or self._other_folder(cmd)) is not None:
            return why
        if cmd.verb in ("type", "el_type"):
            if self._text_is_missing():
                self.job.missing = "write"
                return "the user did not say what to write, and is asked for it now"
            return self._written_already(cmd)
        if cmd.verb != "window":
            return None
        action, text = cmd.args.get("action"), str(cmd.args.get("text") or "")
        named_files = action in ("delete_files", "rename_file") or action in FILE_ACTIONS and " > " in text
        if (named_files or action == "empty_bin") and any(
            s.state == OK and s.cmd.raw == cmd.raw for s in self.job.steps
        ):
            return (
                "Windows did exactly this already in this request, and checked it. It is not done twice: go on with "
                "what is left of the request, or write done if nothing is left"
            )
        if action == "delete_files" and not (self.job.found and text == self.job.found[0]):
            name = re.sub(r"\.\w{1,5}$", "", text.rpartition("/")[2].strip())
            heard = " ".join((self.task, *self.answers))
            said = {stem(w) for w in (*split(heard).folded, *clean(heard).folded)}
            if not (words := {stem(fold(w)) for w in re.findall(r"\w+", name)}) or not words <= said:
                return (
                    f'nobody named "{name}": the user did not say it. A delete goes only to a name they said, never '
                    "to one you picked. If what they mean has another name on this PC, ask them with say, naming "
                    "it, and write nothing else"
                )
        return None

    @staticmethod
    def _picks_a_file(cmd) -> bool:
        """A line that works on one file: by its name, or by a double click."""
        text = str(cmd.args.get("text") or "")
        if cmd.verb == "open":
            return "/" in text and "://" not in text and " new folder " not in text
        action = cmd.args.get("action") if cmd.verb == "window" else ""
        return (
            cmd.verb == "double"
            or action in ("select_file", "delete_files", "rename_file")
            or (action in FILE_ACTIONS and " > " in text)
        )

    def _text_is_missing(self) -> bool:
        """ "اكتب في المفكرة", and no words to write: 0.9.18 wrote a greeting
        of its own and called it done. The question before may hold them
        ("اكتب مرحبا" ... "وين أكتبه؟" ... "اكتبه في المفكرة")."""
        if lacks_object(self.task) != "write":
            return False
        before = self.answers[0]
        return not (before and place.asks_to_write(before) and lacks_object(before) is None)

    def _heard(self) -> list[str]:
        """The words this request rests on: its own, those of the question it
        answers, and what the user's own words in it stand for."""
        return clean(" ".join((self.task, *self.answers, self.meanings))).folded

    def _other_setting(self, cmd) -> str | None:
        what = None
        if cmd.verb == "window":
            what = levels.changes(action=str(cmd.args.get("action") or ""))
        elif cmd.verb == "press":
            what = levels.changes(keys=cmd.args["keys"])
        elif cmd.verb == "el_press" and (el := command_element(cmd)) and el.get("role") in SWITCH_ROLES:
            # A row of the Settings app's own list only shows its page.
            what = next((w for n in element_names(el) if (w := levels.changes(switch=n))), None)
        if what is None or cmd.raw in self.job.linked or levels.names(self._heard(), what):
            return None
        return (
            f"it changes the PC's {what}, and the user did not speak of that. Leave the settings nobody asked about "
            "as they are, and go on with what was asked"
        )

    def _other_folder(self, cmd) -> str | None:
        """A new folder or a saved file, put where the user did not say."""
        text = str(cmd.args.get("text") or "")
        if cmd.verb == "open" and undo.NEW_FOLDER in text:
            where = text.partition(undo.NEW_FOLDER)[0]
        elif cmd.verb == "window" and cmd.args.get("action") == "save_as" and "/" in text:
            where = text.rpartition("/")[0]
        else:
            return None
        said = named.places(clean(self.task))
        if not said or named.inside(where, said):
            return None
        return f'the user said where it goes: "{said[-1]}". Write that folder in the line, not "{where}"'

    def _closes_by_hand(self, cmd) -> str | None:
        """0.9.18: "close the window about X" was a press on a cross, which
        closed another window. Windows closes the one that is named, and looks
        that this one is gone."""
        if cmd.verb == "press":
            by_hand = set(cmd.args["keys"]) == {"option", "f4"}
        else:
            el = command_element(cmd) if cmd.verb == "el_press" else None
            by_hand = bool(el) and any(CLOSE_NAMES.match(n) for n in element_names(el))
        if not by_hand or not closes_a_window(self.task):
            return None
        return (
            'a cross or a key closes whatever is there, which may be another window. Write window close "NAME" with '
            "that window's title as the list of open windows names it"
        )

    def _opens_by_name(self, cmd) -> str | None:
        """A named file is opened by its name, which Windows finds, before
        anything is clicked by its looks. Said once: what the user means may
        be inside the window in front."""
        if cmd.verb not in ("click", "double") or self._told_open or is_browser(self.frontmost_app()):
            return None
        if any(s.cmd.verb == "open" for s in self.job.steps):
            return None
        name = next((n for part in parts(self.task) if (n := named.one_to_open(clean(part)))), "")
        if not name:
            return None
        self._told_open = True
        return (
            f"the user named what to open. Write open {quote(name)}: Windows finds it by its name, wherever it is. Only "
            "if that fails, or it is something inside the window in front, click it"
        )

    def _written_already(self, cmd) -> str | None:
        """0.9.17: asked to look at what it had written, a weak model wrote
        all of it again, twice in one evening. A few words may well go into
        two boxes, and text that came out wrong or was selected or cleared
        first is written anew."""
        text = " ".join(cmd.args["text"].split())
        if len(text.split()) < 3 or set(clean(self.task).folded) & TWICE:
            return None
        for step in reversed(self.job.worked()):
            line = step.cmd
            if line.verb in ("type", "el_type") and " ".join(line.args["text"].split()) == text:
                if step.proof == DIFFERS:
                    return None
                return (
                    "exactly this text was written already in this request"
                    + (" and read back" if step.proof == SEEN else "")
                    + ", and a second time puts it there twice. Look at the screenshot: it is there: go on, or write "
                    "done. It is wrong: press ctrl+a and type the right text in the same reply"
                )
            if line.verb == "open" or line.verb == "window" and step.action != "front":
                return None  # another place since
            if line.verb == "press" and (keys := set(line.args["keys"])):
                if keys == {"control", "a"} or keys & {"delete", "forwarddelete"} or keys == {"control", "z"}:
                    return None
        return None

    def _box_pressed(self, cmd, frame) -> dict | None:
        """The text box this line puts the keyboard into, as this turn's list
        shows it; None when it is no box or nobody can tell."""
        el = command_element(cmd)
        if el is None and (at := self._control_at(cmd, frame)) is not None:
            el = self.table.get(at["n"])
        return el if el is not None and el.get("role") in FIELD_ROLES else None

    def _beside_other_text(self, cmd) -> str | None:
        """0.9.19: "change the destination to Tabuk" wrote تبوك beside the جدة
        that stood in the box, ten times over. Text goes in where the box has
        text already only when the user asks to add to it. Only a box of one
        line or two: a page, a message or a note is written on."""
        if cmd.verb not in ("type", "el_type"):
            return None
        el = self._box if cmd.verb == "type" else command_element(cmd)
        if el is None or el.get("role") not in FIELD_ROLES or el["h"] > ONE_LINE_H:
            return None
        names = {fold(str(el.get(k) or "")) for k in ("title", "label", "placeholder")}
        has, text = str(el.get("value") or "").strip(), cmd.args["text"].strip()
        if not has or fold(has) in names or ADDRESS_BAR.search(element_name(el)) or place.goes_on(self.task):
            return None
        if fold(has) == fold(text):
            return "the box holds exactly this text already. Go on with the next step"
        focus = "" if cmd.verb == "type" else f"press #{cmd.args['el']}, then "
        return (
            f"the box has other text in it, {quote(has[:60])}, and this would be written beside it. In the same reply "
            f"write {focus}press ctrl+a, then type the text: it takes the old one's place"
        )

    def _in_calculator(self) -> bool:
        return bool(CALCULATOR.search(self.frontmost_app() or ""))

    def _sum_by_hand(self, cmd) -> str | None:
        """A sum goes into the Calculator once, whole, as typed keys. 0.9.17:
        "press #5" for the digit 5 pressed the memory key that had number 5 in
        the list. 0.9.18: 12*7= was typed, then pressed again key by key over
        the right answer."""
        if not self._in_calculator():
            return None
        asked = figures.asked_sum(self.task)
        if asked is None and len(figures.numbers(self.task)) < 2:
            return None
        write = f'type "{asked[0]}="' if asked else 'type "25*4=" (with the user\'s numbers)'
        by_key = (
            "a number after # is a place in the list, never the digit on the key. Write the whole sum in one line "
            f"instead: {write}, then read the result"
        )
        if cmd.verb in ("el_press", "click", "double"):
            el = command_element(cmd) or (self._hit(cmd.args["x"], cmd.args["y"]) if "x" in cmd.args else None) or {}
            key = str(el.get("id") or "")
            if SUM_KEY_IDS.fullmatch(key):
                return by_key
            if cmd.verb != "el_press" or CLEAR_KEY_IDS.fullmatch(key) or self._told_keys:
                return None
            self._told_keys = True  # a key whose job nobody knows: said once
            return by_key
        if (
            cmd.verb == "press"
            and asked
            and len(cmd.args["keys"]) == 1
            and re.fullmatch(r"[\d+*/.-]", cmd.args["keys"][0])
        ):
            return f"write the whole sum in one line: {write}"
        if cmd.verb not in ("type", "el_type"):
            return None
        text = cmd.args["text"].strip()
        keys = figures.keys_of(text)
        if asked and re.fullmatch(r"[\d\s.,+*/=×÷−-]+", text) and (keys != asked[0] or not text.endswith("=")):
            return f"the user's sum is {asked[0]}. Write it whole, in one line: {write}"
        if keys and self._on_display(keys):
            return (
                f"{keys}= is in the Calculator already, and a second time would change the result. Read what it shows "
                "and tell the user"
            )
        return None

    def _on_display(self, keys: str) -> bool:
        """Is this sum the last thing written, and nothing cleared it since?"""
        for step in reversed(self.job.worked()):
            line = step.cmd
            if line.verb in ("type", "el_type"):
                return figures.keys_of(line.args["text"]) == keys
            if line.verb == "press" and set(line.args["keys"]) in CLEARS_DISPLAY:
                return False
            if line.verb == "el_press" and CLEAR_KEY_IDS.fullmatch(str((command_element(line) or {}).get("id") or "")):
                return False
        return False

    async def _read_result(self) -> str | None:
        """A sum was written into the Calculator: the code reads the display
        and works the sum out itself. The same number ends a request that was
        only the sum; any other number is never told as the answer."""
        step = next((s for s in reversed(self.job.worked()) if s.cmd.verb in MUTATING), None)
        if step is None or step is self._read or step.cmd.verb not in ("type", "el_type") or not self._in_calculator():
            return None
        if not self.on_windows() or (keys := figures.keys_of(step.cmd.args["text"])) is None:
            return None
        again, self._read = self._read is not None, step
        asked = figures.asked_sum(self.task)
        right = figures.worked_out(asked[0] if asked else keys)
        self.job.sum, self.job.display = keys, ""
        shows = None
        for wait in READ_WAITS_S if right is not None else ():
            await asyncio.sleep(wait)
            if (shows := await self._display()) is not None and figures.same(shows, right):
                break
        if shows is None:
            log("calculator: the display could not be read")
            self.feedback.append(
                f"{keys}= is written, and the Calculator's display could not be read as text. Do not write it again: "
                "tell the user what the screenshot shows."
            )
            return None
        self.job.display = figures.plain(shows)
        if figures.same(shows, right):
            log("calculator: the display and the worked-out result are the same")
            self._read = self.job.proved(step)
            if asked and asked[1]:
                ar = any(is_arabic(w) for w in self.task.split())
                return f"الجواب {self.job.display}" if ar else f"The answer is {self.job.display}"
            self.feedback.append(
                f"The Calculator shows {self.job.display}, and that is right. Leave the Calculator as it is and go on "
                "with the rest of the task."
            )
            return None
        log("calculator: the display and the worked-out result differ")
        if not again:
            self._done_summary = None  # one more try, from an empty display
        self.feedback.append(
            f"The Calculator shows {self.job.display}, but {asked[0] if asked else keys} is {figures.plain(right)}. "
            + (
                "It was written twice: do not write it again, and tell the user with say that the result could not be "
                "confirmed."
                if again
                else f'Something was there before it. Write press escape, then type "{asked[0] if asked else keys}=".'
            )
        )
        return None

    async def _display(self):
        """The number on the Calculator's display, from Windows' own text."""
        ask = getattr(self.executor.s, "ax_reply", None)
        reply = await ask(1.2) if ask is not None else None
        for el in (reply or {}).get("elements") or ():
            if isinstance(el, dict) and el.get("id") in DISPLAY_IDS:
                return figures.shown(str(el.get("title") or ""))
        return None

    def _wrong_result(self):
        """A sum whose answer the code did not find on the display."""
        if not self.job.sum:
            return False
        last = next(
            (s for s in reversed(self.job.worked()) if figures.keys_of(str(s.cmd.args.get("text") or ""))), None
        )
        return last is None or last.proof != SEEN

    def _better_way(self, cmd) -> str | None:
        """Why this line is surely not what the user asked for, and what is;
        None for every other line."""
        words = clean(self.task).folded
        if cmd.verb == "say" and not self._told_language:
            # 0.9.11: a weak model answered an Arabic request in English, and
            # the voice read it out. Asked once; a second English line is kept
            # (an answer in the wrong language is better than none). Never a
            # `done`: asking for that again is one more turn in which a weak
            # model acts again (tests/test_live_0910.py).
            text = str(cmd.args.get("text") or "")
            if is_arabic(self.task) and not is_arabic(text) and len(re.findall(r"[A-Za-z]{2,}", text)) >= 4:
                self._told_language = True
                return "the user speaks Arabic. Write the same line again with its words in Arabic"
        if (why := self._other_numbers(cmd) or self._opens_by_name(cmd) or self._closes_by_hand(cmd)) is not None:
            return why
        if (why := self._sum_by_hand(cmd) or self._beside_other_text(cmd)) is not None:
            return why
        if (
            cmd.verb == "window"
            and cmd.args.get("action") == "maximize"
            or cmd.verb == "press"
            and cmd.args["keys"] == ["f11"]
        ) and files.about_a_video(words):
            return files.VIDEO_SCREEN
        if (
            self.job.writing == writing.MESSAGE
            and cmd.verb in ("type", "el_type")
            and len(cmd.args["text"].split()) >= 4  # a message, not a name looked for
            and (why := self._other_facts(cmd.args["text"])) is not None
        ):
            return why
        if cmd.verb == "press":
            keys = set(cmd.args["keys"])
            if keys == {"cmd", "x"} and not POWER_WORDS & set(words):
                return (
                    "a letter in that menu can shut the PC down or put it to sleep, and the user did not ask for that. "
                    "Do it another way; if it is not clear what the user wants, ask with say"
                )
            if (switch := SWITCH_KEYS.get(frozenset(keys))) is not None:
                # 0.9.11: the desktop was shown, then a second win+d two turns
                # later brought every window back. The prompt names the same
                # switches with the same words (brain/prompt.py).
                return switch[1]
            if keys & {"forwarddelete", "delete"} and (said := set(words)) & named.DELETE_WORDS:
                # 0.9.12: "delete the folder Trip" became a Delete key on
                # whatever was selected, four times, each with the user's yes.
                if named.deletes(clean(self.task)) or (said & named.FILE_WORDS and not said & named.THIS_WORDS):
                    return (
                        "a key deletes whatever is selected now, which may not be what the user named. Write window "
                        'delete_files "Desktop/NAME" with the name they said ("Files/NAME" when they did not say '
                        "where it is): Windows finds it, asks the user once, and checks that it is gone"
                    )
                if "shift" in keys and "forwarddelete" in keys and said & named.FILE_WORDS:
                    return (
                        "shift+delete destroys the file for good. Write press delete: it goes to the Recycle Bin, "
                        "where the user can still get it back"
                    )
            if keys == {"cmd", "shift", "r"}:
                return (
                    "that only opens a tool where the user has to mark an area and press Start. Write window "
                    "record_start: it records the whole screen by itself, and window record_stop ends it"
                )
            if "printscreen" in keys and self.executor.s.has_picture() and files.sends_picture(words):
                return (
                    "the user wants the picture that was taken already, not a new one. It is on the clipboard: open the "
                    "app it goes to, press its message box, then press ctrl+v and look that the picture is there"
                )
        if (choices := self.job.choices) and cmd.verb == choices[0] and (name := str(cmd.args.get("text") or "")):
            # 0.9.12: three profiles fit the name, the client said so twice,
            # and the model then opened "(Default)" by itself.
            said = set(words)
            picked = next((c for c in choices[1:] if fold(c) in fold(name)), None)
            if picked is None or not {fold(x) for x in re.findall(r"\w+", picked)} <= said:
                return (
                    "several fit and the user did not say which, so the choice is theirs, never yours. Ask them with "
                    "say, naming the choices as they were given, and write nothing else"
                )
        if cmd.verb in ("open", "type") and (heard := self._heard_address(str(cmd.args.get("text") or ""))):
            # 0.9.13: the voice model spelled an address out of a name it
            # heard, and it was filled in as the receiver.
            return (
                f"nobody wrote the address {heard}: it is not in what the user typed, not in their memory and not on "
                "the screen, so it may be misheard or made up. Never fill it in. Open the message without a receiver "
                "and tell the user with say to type the address themselves"
            )
        if cmd.verb == "open":
            name = str(cmd.args["text"])
            if (whole := longer_name(words, name)) is not None:
                return f'the user said {whole}, which is another program than {name}. Write the line with "{whole}"'
            if files.in_store(words) and "store" not in name.lower():
                return (
                    'the user asked for it in the Microsoft Store. Write open "Microsoft Store search NAME" with the '
                    "app's name: it opens the Store on that search"
                )
            if re.match(r"https?://", name) and (browser := named_browser(words)):
                return (
                    f"a plain link opens in the default browser, and the user said {browser}. Write "
                    f'open "{browser} search WORDS" to look something up, or open "{browser} link https://..." for a page'
                )
            if files.is_browser(name) and not files.about_the_web(words):
                return (
                    "the user did not ask for a browser, and an empty one shows nothing. For a web page write open "
                    '"https://..."; for a setting or an app, open it by its own name; else ask the user with say'
                )
        if (why := self._another_place(cmd)) is not None:
            return why
        if (
            cmd.verb == "type"
            and "\n" in cmd.args["text"].strip()
            and not self._told_type_into
            and self.elements is not None
            and (table := self.elements.latest) is not None
            and (pages := [n for n, e in table.elements.items() if e.get("role") == "document"])
        ):
            self._told_type_into = True
            return (
                f"text of several lines is written into its document or field by number, all at once: type #{pages[0]} "
                '"..." if that is the one. Only if it is refused, write the plain type line'
            )
        if cmd.verb == "window" and (whole := longer_name(words, str(cmd.args.get("text") or ""))) is not None:
            return f'the user said {whole}, which is another program. Write the line with "{whole}"'
        if cmd.verb == "window" and cmd.args.get("action") in FILE_ACTIONS:
            if (put := named.moves(clean(self.task))) is not None:
                what, _, to = put[1].rpartition(" > ")
                line = str(cmd.args["text"])
                if what and " > " not in line:
                    # Whatever is selected may be something else.
                    return (
                        f'the user named what to move. Write window {put[0]} "{put[1]}", with its exact '
                        "name as you see it there: that one is moved, and nothing else"
                    )
                if not named.same_folder(to, line.rpartition(" > ")[2]):
                    # Moved to where it was already, and called done (0.9.9).
                    return f'the user said where it goes: "{to}". Write that folder in the line'
        if self.job.found is None and named.about_latest(clean(self.task)) and self._picks_a_file(cmd):
            return (
                "which file is the newest is Windows' to say, not yours to read off the screen. Write window "
                'latest_file "FOLDER/KIND" first ("Files/screenshot", "Downloads/pdf", "Pictures/image"; kinds: file, '
                "image, screenshot, video, audio, document, pdf, word, excel): its answer is the exact name to use"
            )
        if cmd.verb == "drag" and files.moves_files(words) and not {"اسحب", "drag"} & set(words):
            return (
                "a drag drops a file wherever it lands. Select the file with one press, then write window move_files "
                '"Desktop" or window copy_files "Desktop" (Downloads, Documents, Pictures, Music and Videos too)'
            )
        el = command_element(cmd) if cmd.verb == "el_press" else None
        if (radio := files.bluetooth(words)) is not None and cmd.verb in ("el_press", "click", "double"):
            # A switch pressed again goes back: it went on, off and on (0.9.9).
            return f"a second press of a switch turns it back. Write window {radio[0]}: it reads what it is first"
        if cmd.verb == "window" and cmd.args.get("action") == "volume" and str(cmd.args["text"]) == "0":
            if (m := match_fast(self.task)[0]) is not None and m.lines == ("window mute",):
                return "the user asked to mute, and at zero the old level is lost. Write window mute"
        if el and el.get("role") == "button" and buttons.wrong(words, element_names(el)):
            table = self.elements.latest if self.elements is not None else None
            names = {n: element_names(e) for n, e in table.elements.items()} if table is not None else {}
            n = buttons.right(words, names)
            return f"it is {element_describe(el)}, not the button the user asked for" + (
                f". That one is #{n}"
                if n is not None
                else ". No such button is listed: a Send button often shows only once something is written, and in a "
                "message box with text press return sends it"
            )
        return None

    def _other_numbers(self, cmd) -> str | None:
        """A number that is said or written down after a page was read, and
        that no page of this request holds. Said once: a model that worked it
        out itself (a sum, a difference) writes its line again."""
        if cmd.verb not in ("say", "done", "answer", "type", "el_type") or self._told_numbers or not self.job.read:
            return None
        known = self.job.read | figures.numbers(" ".join((self.task, *self.answers)))
        if not (wrong := figures.unread(str(cmd.args.get("text") or ""), known)):
            return None
        self._told_numbers = True
        return (
            f"{', '.join(wrong[:4])}: no page you read has that number in its text. Copy numbers, prices, dates and "
            "times exactly from the list's text, never from the picture. If you worked it out from them yourself, "
            "write the line again"
        )

    def _another_place(self, cmd) -> str | None:
        """The place of work (fast/place.py), said once per request: a model
        that has a reason for the other one writes its line again."""
        if self.job.placed:
            return None
        front = self.frontmost_app()
        if cmd.verb in ("type", "el_type"):
            el = command_element(cmd)
            if el is not None and el.get("role") != "document":
                return None  # a box: the name of a file, a search
            if not (place.writer(front) if front else self.executor.s.writing is True) or not place.new_page(self.task):
                return None
            if any(self._new_page(step.cmd) or step.cmd.verb in ("type", "el_type") for step in self.job.worked()):
                return None
            self.job.placed = True
            return (
                "the user asked to write, so it goes on a new page, never into what is open already. Write press ctrl+n "
                "first, then the same line again"
            )
        if cmd.verb == "open" and is_browser(front) and place.on_this_page(self.task):
            name = str(cmd.args["text"])
            if re.match(r"https?://", name) or files.is_browser(name) or files.browser_search(name):
                self.job.placed = True
                return (
                    "the user goes on with the page that is open in front, and this opens another one. Do it on that "
                    "page. Only if it cannot be done there, write the line again"
                )
        return None

    @staticmethod
    def _new_page(cmd) -> bool:
        if cmd.verb == "press":
            return set(cmd.args["keys"]) == {"control", "n"}
        el = command_element(cmd) if cmd.verb == "el_press" else None
        return el is not None and bool(NEW_PAGE_NAMES.search(" ".join(element_names(el))))

    def _not_that_way(self, cmd, timing, assessment) -> bool:
        """A line that would do something else than what was asked does not
        run; the model is told why and the rest of its turn is dropped."""
        if self._stopping() or (why := self._against_the_record(cmd) or self._better_way(cmd)) is None:
            return False
        self._turn_down(cmd, timing, assessment, why)
        return True

    def _turn_down(self, cmd, timing, assessment, why) -> None:
        self._skip(cmd, timing, assessment, "not what was asked")
        self.feedback.append(f"{cmd.raw} was not run: {why}.")
        self._done_summary = None
        self._refused_turn = True
        self.interrupt("command rejected")
        self._again += 1
        if self._again > MAX_AGAIN:
            self.refused = (cmd, "", REPEATED)
            self.killswitch.trigger(REPEATED)

    # ------------------------------------------------------ a message (writing.py)
    def email_page(self, cmd):
        """`email "NAME" "SUBJECT" "BODY"` as the one line that opens it:
        (the open line, the message, "") or (None, None, why not). The text
        is checked against the person's words, and the address is filled in
        here, on this PC: the model never sees it in its own lines."""
        if not (self._planned and self.on_windows()):
            return None, None, "email lines are for a planned task on a Windows PC"
        s = self.executor.s
        name, subject, body = (cmd.args[k] for k in ("name", "subject", "body"))
        if (up := self.job.mail) is not None and (up.subject, up.body) == (subject, body):
            return None, None, "that message is open already. Write done, or go on with what is left of the task"
        if (why := self._other_facts(f"{subject}\n{body}")) is not None:
            return None, None, why
        people = s.mail_people()
        written = mail.ADDRESS.search(name)
        address = left_out = unknown = ""
        if written is not None:
            address, name = written.group(), " ".join(mail.ADDRESS.sub(" ", name).split(" ")).strip(" <>()")
            if self._heard_address(address):
                address, left_out = "", address
        elif name:
            # Only for a person the user named: the address of somebody else
            # is worse than none.
            address = mail.kept(people, name) if self._named_by_the_user(name) else ""
            unknown = "" if address else name
        page = mail.link(address, subject, body)
        if page is None:
            room = mail.fits(address, subject, body)
            return (
                None,
                None,
                f"the text is too long for one line. Write the email line again with whole paragraphs from its start, "
                f"{max(room - 20, 0)} letters at most, and no closing. When the message is open, write the rest at the "
                "end of its text in pieces: press ctrl+end in the message, then one type #N line for each piece",
            )
        line = parse_line(f"open {quote(page)}")
        if not isinstance(line, Command):
            return None, None, "the message cannot be opened as it is written: use plain text"
        letter = mail.New(page, address, name, left_out, unknown, subject, body)
        return replace(line, index=cmd.index, source=cmd.as_written), letter, ""

    def _named_by_the_user(self, name: str) -> bool:
        said = {stem(w).removeprefix("ل") for w in clean(self._persons_words()).folded}
        said |= {stem(w) for w in clean(self._persons_words()).folded}
        return any(stem(fold(w)) in said for w in name.split())

    def _persons_words(self) -> str:
        """The person's own words: the request this one answers, then this."""
        return " ".join(x for x in (self.answers[0], self.task) if x)

    def _other_facts(self, text: str) -> str | None:
        """A time, date, number or address in a message that the person did
        not say (writing.py `check`). The model corrects it once; what still
        differs is written, and the person is told what to look at."""
        wrong = [
            w
            for w in writing.check(self._persons_words(), text, self.job.read)
            if (w.kind != writing.WHO or self._heard_address(w.written))
            # The facts of a text on the screen are not in the request: there
            # only what contradicts it counts.
            and (w.said or w.kind == writing.WHO or not writing.uses_a_text(self._persons_words()))
        ]
        if wrong and not self._told_facts:
            self._told_facts = True
            return writing.again(wrong)
        self.job.look = writing.look(wrong, is_arabic(self.task))
        return None

    def _skip(self, cmd, timing, assessment, why) -> None:
        """Not sent to the client, and nobody is asked about it."""
        if assessment is not None:
            assessment.cancel()
        self._not_run(cmd)
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"] = "deny"
        timing.extra["skipped"] = True
        self.job.add(cmd, REFUSED, why, by=self._by)
        self.confirmed.append(f"{cmd.raw} (skipped: {why})")
        self._finish_timing(timing)

    def typed_link(self, cmd):
        """`type "https://..."` with its Return, or typed into the address
        bar just asked for, as `open "https://..."`; else None."""
        if cmd.verb != "type":
            return None
        text = cmd.args["text"]
        if not re.fullmatch(r"https?://[^\s\"<>]+[\r\n]*", text) or not (text[-1] in "\r\n" or self._address == "bar"):
            return None
        link = parse_line(f"open {quote(text.strip())}")
        return link if isinstance(link, Command) else None

    def refuses_long_type(self, cmd, timing, assessment) -> bool:
        """A Windows Drive `type` line over WINDOWS_DRIVE_TYPE_CHARS is refused
        before it gets a command id or reaches the gate. The rest of the turn
        is skipped (a Return after it must not submit half a text) and the
        model is told to split the line; refused too often in a row, the task
        stops, as for a client refusal."""
        s = self.executor.s
        why = type_too_long(cmd, s.mode, s.platform)
        if why is None:
            return False
        self._not_run(cmd)
        if assessment is not None:
            assessment.cancel()
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"] = "deny"
        timing.extra["type_too_long"] = True
        self.confirmed.append(f"type ({len(cmd.args['text'])} characters) (refused: too long for Windows Drive)")
        self.print(f"  REFUSED type of {len(cmd.args['text'])} characters: over {WINDOWS_DRIVE_TYPE_CHARS}")
        self._log("type_too_long", chars=len(cmd.args["text"]))
        self._finish_timing(timing)
        self._done_summary = None
        self._refused_turn = True
        self.interrupt("command rejected")
        if self._recoveries < MAX_RECOVERIES:
            self._recoveries += 1
            self.feedback.append(why)
        else:
            self.killswitch.trigger("command failed or denied")
        return True

    async def report(self, timing):
        cmd_id = timing.extra.get("cmd_id")
        if cmd_id is None:
            # Refused in the brain before it got a command id (a system
            # shortcut in Background mode, guide mode, a drawing past its
            # limit): the client never ran it, so there is nothing to time.
            # Outside dry-run such a line still gets an app-response watcher,
            # and report_updates used to crash the task here (public #1226).
            return
        c = timing.clocks()
        await self.executor.s.emit(
            "clock.report",
            cmd_id=cmd_id,
            obs=c["observation"],
            net=c["transport"],
            inf=c["inference"],
            line=c["line"],
            disp=c["dispatch"],
            app=c["app_response"],
            fb=c["feedback"],
        )

    async def report_updates(self):
        """Re-send clocks that gained app response or feedback since."""
        for t in self.timings:
            if t.app_response_t is not None and t.extra.get("reported") != (
                t.app_response_t,
                t.feedback_t,
            ):
                await self.report(t)
                t.extra["reported"] = (t.app_response_t, t.feedback_t)

    async def _turn(self, turn):
        result = await super()._turn(turn)
        await self.report_updates()
        return result

    async def run(self, task):
        self._planned = True
        result = await super().run(task)
        await self.report_updates()
        return result

    async def raw(self, lines):
        frame = self.ring.newest()
        if not frame or not lines:
            raise ValueError("need a frame and at least one command")
        # The table read for this frame, as a planner turn waits for it
        # (BrainLoop._turn): the client sends it just after the frame.
        table = await self.elements.wait_for(frame.seq, frame.width, frame.height) if self.elements else None
        commands = [parse_line(line, width=frame.width, height=frame.height, elements=table) for line in lines]
        if any(not isinstance(c, Command) or "\n" in line or "\r" in line for c, line in zip(commands, lines)):
            raise ValueError("invalid command batch")
        self.task = "Direct commands"
        # Keys an earlier act holds down turn these lines into chords, as in a turn.
        self._planned_held = set(self.gate.held)
        with self.acting():
            try:
                for i, cmd in enumerate(commands, 1):
                    if self.elements:
                        # The gate names what a pixel click lands on from this
                        # table (`_plan`, then the name and dialog floors). A
                        # direct command has no task words for the offline
                        # decider to score, so without it a click on Send ran
                        # as an ordinary click (public #1573). Each line reads
                        # the table for the newest frame: an earlier line of
                        # the batch may have opened a dialog.
                        newest = self.ring.newest() or frame
                        self.table = await self.elements.wait_for(newest.seq, frame.width, frame.height)
                    t = self.clock.now()
                    await self._dispatch(cmd, ActionTiming(1, i, cmd.raw, frame.t, t, t, t, t), frame)
                    last = self.timings[-1].extra
                    if self.interrupted.is_set() or last["verdict"] == "deny" and not last.get("soft"):
                        break
            finally:
                # MCP act, Live act and Insert end here, and the caller then goes
                # back to Listening: never leave the mouse button down.
                await self._let_go_bounded("direct commands ended")
        return self.confirmed

    async def _release_after_stalled_move(self):
        """The move back stalled: send `release mouse` without waiting for
        its acknowledgement. The client runs lines in order, so the button
        goes up after the move, where it went down."""
        s = self.executor.s
        frame = self.ring.newest()
        if s.local or frame is None:
            return
        s.serial += 1
        s.cmd_id = f"c_{s.serial:012d}"
        item = dict(cmd_id=s.cmd_id, line="release mouse", seq=frame.seq, frame_seq=frame.seq, mode=s.mode)
        await s.emit("computer.commands", cmds=[item])
