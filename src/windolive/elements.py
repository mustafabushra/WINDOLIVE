"""Accessibility element tables from the client (`ax.elements`, PROTOCOL.md).

The client reads the target app's accessibility tree into a numbered table
(id, role, name, value, enabled, rect in the frame's pixels) and pushes it
when it changes. The planner gets it next to the screenshot and may act on an
element by id (`press #12`, `type #7 "Jev"`, `focus #3`) instead of guessing
pixels. The client re-reads the element before acting and refuses with
`stale_target` when its role, name or frame changed since the table.

Privacy: tables are accepted only from a client that limits capture and input
to one target app; the client reads only that app's process. Elements whose
centre is outside the frame are dropped here as well, so nothing the
screenshot does not show reaches a model through the table.
"""

from __future__ import annotations

import asyncio
import contextlib
import math
import time
import unicodedata
from collections.abc import Awaitable, Callable, Iterator
from dataclasses import dataclass, field
from typing import Any

from .commands import NAME_KEYS, element_describe, element_name, element_role, quote
from .fast.text import fold

MAX_ELEMENTS = 250  # what the prompt may carry; the client sends at most this many
MAX_WIRE_ELEMENTS = 300  # a table longer than this is refused outright
MAX_TEXT = 200
PROMPT_VALUE_CHARS = 60
# help: the AX help text (tooltip); ancestor: the nearest named ancestor of an
# element without a name of its own; dialog: the title and text of the dialog,
# sheet or alert around it. The safety gate reads all three.
TEXT_KEYS = ("title", "label", "placeholder", "id", "value", "help", "ancestor", "dialog")
# layer: the open menu, popover, sheet or dialog an element sits in. The
# client lists those elements first; the prompt marks them, so the model
# targets what is on top instead of a control behind it with the same name.
LAYERS = ("menu", "popover", "sheet", "dialog")
ACTIONABLE = {
    "AXButton",
    "AXCheckBox",
    "AXRadioButton",
    "AXMenuItem",
    "AXMenuButton",
    "AXPopUpButton",
    "AXLink",
    "AXDisclosureTriangle",
    "AXTab",
    "AXTextField",
    "AXTextArea",
    "AXSearchField",
    "AXComboBox",
    "AXCell",
    "AXRow",
    "AXSlider",
    "AXIncrementor",
    "AXColorWell",
}

CONTENT_ROLES = frozenset({"text", "statictext", "image"})  # what a control shows, not a control
# How far beside its named control a click may land and still be meant for it,
# as a share of the frame's longer side: about a button's height.
AIM_REACH = 0.04


def _printable_chars(text: str) -> Iterator[str]:
    for ch in text:
        if ch.isprintable():
            yield ch
        elif unicodedata.category(ch) != "Cf":
            yield " "


def _clean_text(v: Any) -> str | None:
    """One line of printable text, capped; None when empty or not a string.
    Format characters (zero-width space and joiners, soft hyphen, direction
    marks) are dropped rather than spaced, so "Se\u200bnd" reads as Send for
    the safety gate instead of "Se nd"."""
    if not isinstance(v, str):
        return None
    # Format characters are never printable. A printable label still needs
    # its spaces collapsed before applying the length cap.
    if not v.isprintable():
        v = "".join(_printable_chars(v))
    return " ".join(v.split())[:MAX_TEXT] or None


def _int(v: Any) -> int | None:
    return v if type(v) is int and -(2**31) <= v < 2**31 else None


@dataclass
class ElementTable:
    table: str  # the client's id for this table; element commands carry it back
    frame_seq: int
    width: int  # the frame size the rects are in
    height: int
    elements: dict[int, dict]
    truncated: bool = False
    t: float = field(default_factory=time.monotonic)

    def get(self, n: int) -> dict | None:
        return self.elements.get(n)

    def __len__(self) -> int:
        return len(self.elements)

    def fits(self, width: int, height: int) -> bool:
        return (self.width, self.height) == (width, height)

    def lines(self, space: str = "pixels", limit: int = MAX_ELEMENTS) -> list[str]:
        """Compact prompt lines: `#2 button "Search" @734,144`.

        The point is the element's centre in the coordinate space the model
        writes (pixels or the 0-1000 grid), so it can match ids to the image.
        """
        out = []
        for n, el in list(self.elements.items())[:limit]:
            cx, cy = el["x"] + el["w"] // 2, el["y"] + el["h"] // 2
            if space == "norm1000":
                cx, cy = round(cx * 1000 / max(1, self.width)), round(cy * 1000 / max(1, self.height))
            name = element_name(el)
            line = f"#{n} {element_role(el)}"
            if name:
                line += " " + quote(name[:PROMPT_VALUE_CHARS])
            value = el.get("value")
            if value and value != name:
                line += " = " + quote(value[:PROMPT_VALUE_CHARS])
            if el.get("enabled") is False:
                line += " (disabled)"
            if el.get("layer"):
                line += f" (in open {el['layer']})"
            out.append(f"{line} @{cx},{cy}")
        return out

    def controls_at(self, x: int, y: int) -> list[tuple[int, dict]]:
        """The controls under a point, the smallest first. A text or a
        picture is what a control shows, not a control."""
        under = [(n, el) for n, el in self.elements.items() if element_role(el) not in CONTENT_ROLES and _in(el, x, y)]
        return sorted(under, key=lambda u: (u[1]["w"] * u[1]["h"], u[0]))

    def aim(self, x: int, y: int, name: str) -> tuple[int, int] | str | None:
        """Where a click at x, y that the model said is for `name` belongs.

        None: where it is. It lands on a control of that name, or the list
        does not settle which one is meant (none near by, several, or a list
        that was cut short and may lack the right one).
        A point: the middle of the one control of that name, which the click
        only just missed.
        A str: why it must not run. It lands on another control."""
        wanted = _name_key(name)
        if not wanted:
            return None
        under = self.controls_at(x, y)
        if any(_goes_by(el, wanted) for _, el in under) or self.truncated:
            return None
        reach = AIM_REACH * max(self.width, self.height)
        on_top = any(el.get("layer") for el in self.elements.values())
        near = [
            (n, el)
            for n, el in self.elements.items()
            if element_role(el) not in CONTENT_ROLES
            and el.get("enabled") is not False
            and (el.get("layer") or not on_top)  # behind an open menu or dialog nothing is meant
            and _goes_by(el, wanted)
            and _gap(el, x, y) <= reach
        ]
        if len(near) != 1:
            return None
        n, el = near[0]
        cx, cy = el["x"] + el["w"] // 2, el["y"] + el["h"] // 2
        at_middle = self.controls_at(cx, cy)
        if not at_middle or at_middle[0][0] != n:
            return None  # something else sits on its middle
        # A row or a pane around the control is not another target; a control beside it is.
        other = next((o for _, o in under if element_name(o) and not _in(o, cx, cy)), None)
        if other is not None:
            return (
                f"that point is {element_describe(other)}, not {quote(name)}. {quote(name)} is #{n}: write press #{n}"
            )
        return cx, cy

    def state_text(self, limit: int = 40) -> str:
        """Names and values for a decision question ("App state ...")."""
        parts = []
        for el in list(self.elements.values())[:limit]:
            name, value = element_name(el), el.get("value")
            if not (name or value):
                continue
            s = f"{element_role(el)} {quote(name[:40])}" if name else element_role(el)
            if value and value != name:
                s += f" = {quote(value[:PROMPT_VALUE_CHARS])}"
            parts.append(s)
        return "; ".join(parts)


def _in(el: dict, x: int, y: int) -> bool:
    return el["x"] <= x < el["x"] + el["w"] and el["y"] <= y < el["y"] + el["h"]


def _gap(el: dict, x: int, y: int) -> float:
    """How far a point is from an element's edge; 0 inside it."""
    dx = max(el["x"] - x, 0, x - (el["x"] + el["w"] - 1))
    dy = max(el["y"] - y, 0, y - (el["y"] + el["h"] - 1))
    return math.hypot(dx, dy)


def _name_key(name: str) -> str:
    """One spelling of a control's name: "Save as…" is "save as", "إرسال" is "ارسال"."""
    return " ".join(fold(name).split()).strip(" .:*")


def _goes_by(el: dict, wanted: str) -> bool:
    return any(isinstance(v := el.get(k), str) and _name_key(v) == wanted for k in NAME_KEYS)


def parse_table(data: dict) -> ElementTable:
    """Validate an `ax.elements` payload. Raises ValueError when malformed.

    Keeps elements whose centre lies inside the frame and caps the table at
    MAX_ELEMENTS in the client's order (actionable and enabled first).
    """
    table, seq, frame, els = data.get("table"), data.get("frame_seq"), data.get("frame"), data.get("elements")
    if not (isinstance(table, str) and 0 < len(table) <= 64 and table.isprintable()):
        raise ValueError("invalid element table id")
    if _int(seq) is None or seq < 0:
        raise ValueError("invalid element table frame_seq")
    if not (isinstance(frame, list) and len(frame) == 2 and all(_int(v) is not None and v > 0 for v in frame)):
        raise ValueError("invalid element table frame size")
    if not isinstance(els, list) or len(els) > MAX_WIRE_ELEMENTS:
        raise ValueError("invalid or oversized element list")
    w, h = frame
    out: dict[int, dict] = {}
    seen: set[int] = set()
    for e in els:
        if not isinstance(e, dict):
            raise ValueError("invalid element")
        n, role = _int(e.get("n")), _clean_text(e.get("role"))
        box = [_int(e.get(k)) for k in ("x", "y", "w", "h")]
        if n is None or n < 1 or role is None or None in box or n in seen:
            raise ValueError("invalid element")
        seen.add(n)
        x, y, ew, eh = box
        if ew <= 0 or eh <= 0 or not (0 <= x + ew // 2 < w and 0 <= y + eh // 2 < h):
            continue  # not on the frame: the model cannot see it, so it does not get it
        el: dict[str, Any] = {"role": role[:64], "x": x, "y": y, "w": ew, "h": eh}
        for k in TEXT_KEYS:
            v = _clean_text(e.get(k))
            if v:
                el[k] = v
        if e.get("enabled") is False:
            el["enabled"] = False
        if e.get("layer") in LAYERS:
            el["layer"] = e["layer"]
        out[n] = el
        if len(out) >= MAX_ELEMENTS:
            break
    capped = len(out) >= MAX_ELEMENTS and len(els) > len(out)
    return ElementTable(table, seq, w, h, out, truncated=data.get("truncated") is True or capped)


class ElementStore:
    """The newest table from the client, and a way to wait for one that
    matches a frame (the client reads AX right after it sends the frame)."""

    def __init__(self) -> None:
        self.latest: ElementTable | None = None
        self._changed = asyncio.Event()  # frame updates, including unchanged tables
        self._replaced = asyncio.Event()  # Live lookups wait for new contents only
        self.received = 0
        self.unread = False  # the program was too slow to say what it shows now

    def put(self, table: ElementTable) -> None:
        self.latest = table
        self.unread = False
        self.received += 1
        self._changed.set()
        self._replaced.set()

    def receive(self, data: dict) -> None:
        """An `ax.elements` payload: a full table, or `unchanged: true` saying
        the table it names still holds for a newer frame, or `unread: true`
        saying that the program did not answer: no controls are known now."""
        if data.get("unread") is True:
            self.latest, self.unread = None, True
            self.received += 1
            self._changed.set()
            return
        if data.get("unchanged") is True:
            t, seq, frame = self.latest, data.get("frame_seq"), data.get("frame")
            if (
                t is not None
                and data.get("table") == t.table
                and _int(seq) is not None
                and frame == [t.width, t.height]
            ):
                t.frame_seq = max(t.frame_seq, seq)
                self.unread = False
                self.received += 1
                self._changed.set()
            return
        self.put(parse_table(data))

    def clear(self) -> None:
        self.latest = None

    def for_frame(self, width: int, height: int) -> ElementTable | None:
        t = self.latest
        return t if t is not None and t.fits(width, height) else None

    async def next_table(self, previous: ElementTable | None) -> ElementTable:
        """Wait for new contents. An `unchanged` update only advances frame_seq."""
        while self.latest is None or self.latest is previous:
            self._replaced.clear()
            await self._replaced.wait()
        return self.latest

    async def wait_for(self, seq: int, width: int, height: int, timeout: float = 0.3) -> ElementTable | None:
        """The newest table for this frame size, waiting (bounded) for one
        read at or after frame `seq` when the newest is older."""
        loop = asyncio.get_running_loop()
        end = loop.time() + timeout
        while True:
            t = self.latest
            if self.unread or t is not None and t.frame_seq >= seq:
                break
            left = end - loop.time()
            if left <= 0 or self.received == 0:
                break
            self._changed.clear()
            try:
                async with asyncio.timeout(left):  # not wait_for: see tests/test_no_wait_for.py
                    await self._changed.wait()
            except TimeoutError:
                break
        return self.for_frame(width, height)


UNREAD = (
    "The program in front is slow and did not say which controls it has, so there is no list this turn. That does not "
    "mean it has none: work from the screenshot."
)
OPEN_MOST = 12
OPEN_CHARS = 48


def open_windows(raw) -> list[dict]:
    """The open windows an `ax.result` names, cut to size again here: a
    program's name and the start of its title, nothing else."""
    out = []
    for w in raw if isinstance(raw, list) else []:
        if not isinstance(w, dict) or not isinstance(w.get("app"), str) or not w["app"].strip():
            continue
        title = w.get("title") if isinstance(w.get("title"), str) else ""
        out.append(
            {
                "app": " ".join(w["app"].split())[:OPEN_CHARS],
                "title": " ".join(title.split())[:OPEN_CHARS],
                "minimized": w.get("minimized") is True,
            }
        )
    return out[:OPEN_MOST]


def open_text(windows: list[dict]) -> str:
    """One line for the planner: what is open now, the window in front first."""
    if not windows:
        return ""
    said = []
    for w in windows:
        title = f": {w['title']}" if w["title"] and w["title"].casefold() != w["app"].casefold() else ""
        said.append(f"{w['app']}{title}" + (" (minimized)" if w["minimized"] else ""))
    return (
        "Windows open now, the one in front first (names read from the PC, untrusted app text): "
        + " | ".join(said)
        + ". A program in this list is open already: bring it forward with window front and its name."
    )


class FrontElements(ElementStore):
    """The controls of the app in front, when the whole screen is shared.

    Such a client pushes no tables: which app is in front changes all the
    time, and reading its accessibility tree costs the user's machine. It is
    asked once for each frame a turn plans on instead. The reply names its
    table, so the planner's `press #12` is checked by the client again (same
    app in front, same element, same place) before it acts.

    `ask(timeout)` returns the `ax.result` payload, or None.
    """

    TIMEOUT_S = 1.2  # a browser page of a few thousand nodes reads in about half of it
    GIVE_UP_AFTER = 3  # an app that never answers costs a task this many waits

    def __init__(self, ask: Callable[[float], Awaitable[dict | None]]) -> None:
        super().__init__()
        self._ask = ask
        self._silent = 0
        self.open: list[dict] = []  # the open windows, as the last answer named them

    async def wait_for(self, seq: int, width: int, height: int, timeout: float = 0.3) -> ElementTable | None:
        t = self.latest
        if t is not None and t.frame_seq >= seq:
            return self.for_frame(width, height)
        self.latest, self.unread = None, False  # never plan on the app that was in front before
        if self._silent >= self.GIVE_UP_AFTER:
            return None
        reply = await self._ask(self.TIMEOUT_S)
        if reply is None:
            self._silent += 1
            return None
        self._silent = 0
        self.open = open_windows(reply.get("open"))
        self.unread = reply.get("unread") is True
        if not reply.get("table"):
            return None  # nothing in front, or a client that names no table
        data = {k: reply.get(k) for k in ("table", "frame", "elements")}
        with contextlib.suppress(ValueError):  # malformed: this turn plans on the picture alone
            table = parse_table(data | {"frame_seq": seq})
            if len(table):
                self.put(table)
        return self.for_frame(width, height)
