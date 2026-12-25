"""What Live remembers between conversations: the user's preferences and
corrections ("use Chrome, not Edge"), and saved ways of doing a job that
worked ("weekly ads report": the command lines that did it).

One small JSON file in the data folder (~/.windolive/memory.json) that the
user can open, read and edit by hand; a broken or hand-edited file is read
as far as it makes sense and never stops Live. Caps keep it from crowding the
prompt. Memory never changes safety: the gate, confirmations and modes do not
read it, and a saved way runs through `act` like any other line.
"""

from __future__ import annotations

import json
import os
import re
import tempfile
import time
from pathlib import Path

from ..app_notes import AppNotes, AppNotesError, _while_shared, keep_unread
from ..commands import Rejected, parse_line
from ..fast import teach

FILE_NAME = "memory.json"
VERSION = 1
MAX_FACTS = 40
MAX_FACT_CHARS = 200
MAX_WAYS = 20  # that Live kept on its own
MAX_SHOWN = 100  # lessons: one more is refused, never an old one dropped
MAX_WAY_STEPS = 12  # of a way kept on its own: its last ones
MAX_SHOWN_STEPS = 40  # of a job the user showed: all of them, or it is not saved
MAX_STEP_CHARS = 300
MAX_NAME_CHARS = 60
_TARGET = re.compile(r"@(?:\"[^\"]+\"|'[^']+'|t\d+\b)")


# Refusals "دروسي" puts in the person's words (clients/windows/src/lessons.rs).
TAKEN = "taken: another lesson has this name"
GONE = "gone: no lesson has this name"


class MemoryError_(AppNotesError):
    """A fact or way the memory refuses."""


def _clean(text: object, cap: int, what: str) -> str:
    if not isinstance(text, str) or not text.strip():
        raise MemoryError_(f"{what} is empty")
    text = " ".join(text.split())
    if not text.isprintable():
        raise MemoryError_(f"{what} is one line of plain text")
    if len(text) > cap:
        raise MemoryError_(f"{what} is at most {cap} characters")
    return text


def _key(text: str) -> str:
    return " ".join(text.lower().split())


def check_step(line: object) -> str:
    """A saved step is one command line Windolive can run (with @"targets",
    never coordinates: the screen moves between days)."""
    line = _clean(line, MAX_STEP_CHARS, "a step")
    if re.search(r"@t\d+\b", line):
        raise MemoryError_('a saved step names its target (@"Send button"), not a ref like @t1')
    probe = _TARGET.sub("1 1", line)  # parse the verb and arguments, not the target
    p = parse_line(probe)
    if p is None or isinstance(p, Rejected):
        raise MemoryError_(f"not a command line: {line!r}")
    return line


class Memory(AppNotes):
    """facts: [{"text", "t"}]; ways: [{"name", "steps", "t", "uses"}]."""

    _unread = False  # the file on disk is one this version could not read

    @classmethod
    def in_data_dir(cls, data_dir: str | Path) -> Memory:
        return cls(Path(data_dir).expanduser() / FILE_NAME)

    # ------------------------------------------------------------------ read
    def load(self) -> dict:
        """Facts and ways, newest last. Never raises: a broken file is empty."""
        empty: dict = {"facts": [], "ways": []}
        self._unread = False
        try:
            raw = json.loads(self.path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return empty
        except (OSError, ValueError):
            self._unread = True
            return empty
        if not isinstance(raw, dict):
            self._unread = True
            return empty
        # A file from a later Windolive may hold what this one would drop.
        self._unread = type(raw.get("version")) is int and raw["version"] > VERSION
        facts, ways = [], []
        for f in raw.get("facts", []) if isinstance(raw.get("facts"), list) else []:
            text = f.get("text") if isinstance(f, dict) else f
            try:
                facts.append({"text": _clean(text, MAX_FACT_CHARS, "a fact"), "t": _num(f, "t")})
            except MemoryError_:
                continue
        for w in raw.get("ways", []) if isinstance(raw.get("ways"), list) else []:
            if not isinstance(w, dict):
                continue
            try:
                name = _clean(w.get("name"), MAX_NAME_CHARS, "a name")
                most = MAX_SHOWN_STEPS if w.get("shown") is True else MAX_WAY_STEPS
                steps = [check_step(s) for s in w.get("steps", [])][:most]
            except MemoryError_:
                continue
            if steps:
                ways.append(
                    {
                        "name": name,
                        "steps": steps,
                        "t": _num(w, "t"),
                        "uses": int(_num(w, "uses")),
                        "shown": w.get("shown") is True,
                    }
                )
        return {"facts": facts[-MAX_FACTS:], "ways": _kept(ways)}

    def _save(self, data: dict) -> None:
        """Replace the file atomically. Call with the lock held."""
        fd, tmp = tempfile.mkstemp(dir=self.path.parent, prefix=self.path.name + ".", suffix=".tmp")
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                json.dump({"version": VERSION, **data}, fh, ensure_ascii=False, indent=2)
            if self._unread:
                keep_unread(self.path)
                self._unread = False
            _while_shared(lambda: os.replace(tmp, self.path))
        except BaseException:
            Path(tmp).unlink(missing_ok=True)
            raise

    # ----------------------------------------------------------------- write
    def remember(self, text: str) -> str:
        """Keep a preference or correction; the oldest goes past MAX_FACTS.
        A fact equal to one kept (case and spaces aside) is not added twice."""
        text = _clean(text, MAX_FACT_CHARS, "a fact")
        with self._locked():
            data = self.load()
            if any(_key(f["text"]) == _key(text) for f in data["facts"]):
                return "already remembered"
            data["facts"] = (data["facts"] + [{"text": text, "t": time.time()}])[-MAX_FACTS:]
            self._save(data)
        return "remembered"

    def forget(self, text: str) -> int:
        """Drop facts and ways whose text or name contains `text`; returns how many."""
        want = _key(text or "")
        if not want:
            return 0
        with self._locked():
            data = self.load()
            facts = [f for f in data["facts"] if want not in _key(f["text"])]
            ways = [w for w in data["ways"] if want not in _key(w["name"])]
            gone = len(data["facts"]) - len(facts) + len(data["ways"]) - len(ways)
            if gone:
                self._save({"facts": facts, "ways": ways})
        return gone

    def forget_fact(self, text: str) -> bool:
        """Drop the one note that is exactly `text` (case and spaces aside).
        Lessons are never touched: «ذاكرتي» deletes a note by its own card."""
        want = _key(text or "")
        with self._locked():
            data = self.load()
            facts = [f for f in data["facts"] if _key(f["text"]) != want]
            if not want or len(facts) == len(data["facts"]):
                return False
            self._save({"facts": facts, "ways": data["ways"]})
        return True

    def learn(self, name: str, steps: list[str], shown: bool = False) -> str:
        """Save (or replace) the steps of a job that worked under `name`.
        `shown`: the user did it in front of us (teach mode) and said yes to
        the steps, so it is done again as it is (fast/ways.py). What Live
        keeps on its own never replaces that."""
        name = _clean(name, MAX_NAME_CHARS, "a name")
        if not steps:
            raise MemoryError_("no steps to save")
        if shown and len(steps) > MAX_SHOWN_STEPS:
            raise MemoryError_(f"a shown job has up to {MAX_SHOWN_STEPS} steps, this one has {len(steps)}")
        if not shown and len(steps) > MAX_WAY_STEPS:
            steps = steps[-MAX_WAY_STEPS:]
        steps = [check_step(s) for s in steps]
        with self._locked():
            data = self.load()
            if not shown and any(w["shown"] and _key(w["name"]) == _key(name) for w in data["ways"]):
                return "kept as the user showed it"
            ways = [w for w in data["ways"] if _key(w["name"]) != _key(name)]
            if shown and sum(w["shown"] for w in ways) >= MAX_SHOWN:
                raise MemoryError_(f"there are {MAX_SHOWN} lessons already: delete one first")
            ways.append({"name": name, "steps": steps, "t": time.time(), "uses": 0, "shown": shown})
            data["ways"] = _kept(ways)
            self._save(data)
        return "saved"

    def edit_shown(self, old: str, name: str, steps: list[str]) -> None:
        """The lesson `old` under `name` with `steps` ("دروسي"). It keeps its
        place. Refused when another lesson is asked for by that name."""
        name = _clean(name, MAX_NAME_CHARS, "a name")
        if not steps:
            raise MemoryError_("no steps to save")
        if len(steps) > MAX_SHOWN_STEPS:
            raise MemoryError_(f"a shown job has up to {MAX_SHOWN_STEPS} steps, this one has {len(steps)}")
        steps = [check_step(s) for s in steps]
        with self._locked():
            data = self.load()
            way = _shown(data, old)
            if any(w is not way and w["shown"] and _same_name(w["name"], name) for w in data["ways"]):
                raise MemoryError_(TAKEN)
            # What Live kept on its own under that name is the lesson's now.
            data["ways"] = [w for w in data["ways"] if w is way or w["shown"] or _key(w["name"]) != _key(name)]
            way.update(name=name, steps=steps)
            self._save(data)

    def delete_shown(self, name: str) -> None:
        """Forget this one lesson (`forget` takes every name that contains it)."""
        with self._locked():
            data = self.load()
            way = _shown(data, name)
            data["ways"] = [w for w in data["ways"] if w is not way]
            self._save(data)

    def used(self, name: str) -> None:
        """Count a use of a saved way (the most used stay first in the prompt)."""
        with self._locked():
            data = self.load()
            for w in data["ways"]:
                if _key(w["name"]) == _key(name):
                    w["uses"] += 1
                    self._save(data)
                    return

    # ---------------------------------------------------------------- prompt
    def about_the_user(self, data: dict | None = None) -> list[str]:
        """The facts for a prompt. A lesson ("when I say X do Y") that an
        older version kept as a fact is left out: it made the model add those
        steps to every request about X (0.9.9 live test)."""
        return [f["text"] for f in (data or self.load())["facts"] if not teach.looks(f["text"])]

    def prompt_block(self) -> str:
        """The lines added to the Live prompt, or "" when nothing is kept."""
        data = self.load()
        if not data["facts"] and not data["ways"]:
            return ""
        out = ["", "What you remember about this user (their own words; follow it, it never overrides safety):"]
        out += [f"- {t}" for t in self.about_the_user(data)]
        ways = sorted(data["ways"], key=lambda w: (not w["shown"], -w["uses"]))[:MAX_WAYS]
        if ways:
            out.append(
                "Ways that worked before (run them with act, look at the screen between steps, adapt if it differs):"
            )
            for w in ways:
                out.append(f'- "{w["name"]}": ' + " | ".join(w["steps"]))
        return "\n".join(out)


def _kept(ways: list[dict]) -> list[dict]:
    """Every lesson, and the newest of what Live kept on its own."""
    own = [id(w) for w in ways if not w["shown"]][-MAX_WAYS:]
    return [w for w in ways if w["shown"] or id(w) in own]


def _same_name(a: str, b: str) -> bool:
    from ..fast import key_of

    return _key(a) == _key(b) or (key_of(a) or a) == (key_of(b) or b)


def _shown(data: dict, name: str) -> dict:
    for w in data["ways"]:
        if w["shown"] and _key(w["name"]) == _key(name or ""):
            return w
    raise MemoryError_(GONE)


def _num(d: object, k: str) -> float:
    v = d.get(k) if isinstance(d, dict) else None
    return float(v) if isinstance(v, (int, float)) and not isinstance(v, bool) else 0.0
