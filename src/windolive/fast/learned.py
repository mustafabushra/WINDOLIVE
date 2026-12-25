"""Phrases this user taught Windolive by using it.

When the planner does a job that worked, and the job was one line that opens
or arranges the very thing the request names (`means_it`), the request is
kept with that line: next time the same request (in any spelling:
matcher.key_of) runs at once, without the planner. Nothing else is learned: a
shortcut that was accepted says nothing about what it did, and in the 0.9.9
live test the app had kept 14 of its own mistakes that way ("show the desktop
icons" as win+d). The built-in commands come first, always.

When the user corrects a fast command right after it ran ("لا، غلط",
"no, not that"), that request is blocked for an hour: it goes to the planner,
and any line learned for it is dropped. An hour, not longer: on 0.9.11 the
owner's file held "show the desktop", "turn on Bluetooth" and nine more for a
week, each sent to a slow model because he had reported a problem with it.

Two more things the user says once: `taught`, a phrase and the words it
stands for (teach.py), and `prefs`, the browser profile to open without
asking (choices.py).

One small JSON file in the data folder (~/.windolive/fast-phrases.json),
kept only while Memory is on; readable and editable by hand, and a broken
file is read as empty. Learned lines are ordinary command lines: they run
through the safety gate and the session's mode like any other line.
"""

from __future__ import annotations

import json
import os
import tempfile
import threading
import time
from pathlib import Path

from ..app_notes import _while_shared, keep_unread
from ..commands import Rejected, parse_line
from ..open_links import link_error

FILE_NAME = "fast-phrases.json"
# 2: what older versions learned or blocked on their own is not read. What the
# user taught, and their browser profiles, are kept.
# 3: what versions 1 and 2 blocked is not read (the "it got me wrong" button
# blocked what it reported, for a week).
VERSION = 3
BLOCKED_S = 3600.0
MAX_WORDS = 6  # a longer request says more than one line does
MAX_LEARNED = 200
MAX_BLOCKED = 200
MAX_LINES = 3
MAX_KEY_CHARS = 120
MAX_LINE_CHARS = 300
MAX_TAUGHT = 200
MAX_PREFS = 20

# A learned job replays without looking at the screen, so only lines that
# do the same thing wherever the pointer is and whatever is on screen:
# opening an app, folder or link, and shortcuts with a modifier (or the
# volume keys). Never a click, typed text, a bare Enter or arrow key (they
# act on whatever happens to be focused), and never an element (#3).
_STEADY_KEYS = {"cmd", "control", "option", "rightcmd", "rightcontrol", "rightoption"}
_MEDIA_KEYS = {"volumeup", "volumedown", "mute"}
# Lines that do not act; they do not stop a job from being learned.
_QUIET_VERBS = {"say", "done", "note", "wait", "task", "inspect"}


def steady_lines(lines: list[str]) -> tuple[str, ...] | None:
    """The acting lines of a job when every one of them can be replayed
    blind (see above); None when any cannot, or there are none or too many."""
    kept: list[str] = []
    for line in lines:
        if not isinstance(line, str) or len(line) > MAX_LINE_CHARS:
            return None
        p = parse_line(line)
        if p is None:
            continue
        if isinstance(p, Rejected):
            return None
        verb = p.verb
        if verb in _QUIET_VERBS:
            continue
        if verb == "open":
            text = p.args.get("text", "")
            if not isinstance(text, str) or not text.strip() or link_error(text):
                return None
        elif verb == "window":
            # Never a close: that one is asked about every time.
            if p.args.get("action") == "close":
                return None
        elif verb == "press":
            keys = set(p.args.get("keys") or ())
            if not keys or not (keys & _STEADY_KEYS or keys <= _MEDIA_KEYS):
                return None
        else:
            return None
        kept.append(line.strip())
    if not kept or len(kept) > MAX_LINES:
        return None
    return tuple(kept)


def means_it(text: str, lines) -> tuple[str, ...] | None:
    """The one line that does all of `text`, or None: it must open or arrange
    a thing the request names, with the request's own verb."""
    from . import catalog
    from .files import _THIS
    from .matcher import clean, guarded
    from .plan import _NEW, _VERBS, longer_name, names_it

    steady = steady_lines(list(lines))
    if steady is None or len(steady) != 1:
        return None
    w = clean(text)
    f = w.folded
    if not 2 <= len(f) <= MAX_WORDS or guarded(text, w) or set(f) & (_THIS | _NEW):
        return None
    p = parse_line(steady[0])
    if p.verb == "open":
        name = str(p.args["text"])
        if f[0] not in catalog.OPEN_VERBS or " search " in name or " new folder " in name or name.endswith("?"):
            return None
    elif p.verb == "window":
        name = str(p.args.get("text") or "")
        if not name or _VERBS.get(f[0]) != p.args["action"]:
            return None
    else:
        return None
    return steady if names_it(f[1:], name) and longer_name(f[1:], name) is None else None


RECIPE_WORDS = 12
SEEN_S = 30 * 86400.0
MAX_SEEN = 100


def recipe(text: str, lines) -> tuple[str, ...] | None:
    """The lines of a job that may be kept once it worked the same way
    TWICE (`Phrases.learn`): only `open` and `window` lines, which the app
    checks on Windows itself and which name what they act on. Never a key, a
    click or typed text, and never a request with "not" or a question in it.

    One success is not enough: a weak model's plan can end "done" and be
    wrong (0.9.9 kept 14 wrong phrases out of 33 that way). The same request
    planned into the same checked lines on two days is what the person means
    by it."""
    from .matcher import clean, guarded

    steady = steady_lines(list(lines))
    if steady is None:
        return None
    w = clean(text)
    if not 2 <= len(w.folded) <= RECIPE_WORDS or guarded(text, w) in ("question", "negation", "empty"):
        return None
    for line in steady:
        p = parse_line(line)
        if p.verb not in ("open", "window") or str(p.args.get("text") or "").endswith("?"):
            return None
        if p.verb == "open" and str(p.args["text"]).lower().startswith(("http://", "https://", "mailto:")):
            return None  # a link holds words of that one time (a search, a message)
    return steady


class Phrases:
    """learned: key -> {"text", "lines", "t", "uses"}; blocked: key -> t;
    seen: key -> {"lines", "t"}, a job that worked once (`recipe`).

    `path` None keeps everything in this process only (Memory off)."""

    def __init__(self, path: str | Path | None):
        self.path = Path(path).expanduser() if path else None
        self._lock = threading.RLock()
        self._learned: dict[str, dict] = {}
        self._seen: dict[str, dict] = {}
        self._blocked: dict[str, float] = {}
        self._taught: dict[str, dict] = {}
        self._prefs: dict[str, str] = {}
        self._mtime: float | None = None
        self._unread = False  # the file on disk is one this version could not read

    @classmethod
    def in_data_dir(cls, data_dir: str | Path | None) -> Phrases:
        return cls(Path(data_dir).expanduser() / FILE_NAME if data_dir else None)

    # ------------------------------------------------------------------ read
    def _refresh(self) -> None:
        """Re-read the file when it changed on disk (a hand edit, another
        brain). Cheap: one stat per request. Never raises."""
        if self.path is None:
            return
        try:
            mtime = self.path.stat().st_mtime
        except OSError:
            if self._mtime is not None:  # deleted by hand: forget it all
                self._learned, self._blocked, self._mtime = {}, {}, None
                self._taught, self._prefs, self._seen = {}, {}, {}
            return
        if mtime == self._mtime:
            return
        learned: dict[str, dict] = {}
        blocked: dict[str, float] = {}
        seen: dict[str, dict] = {}
        taught: dict[str, dict] = {}
        prefs: dict[str, str] = {}
        try:
            raw = json.loads(self.path.read_text(encoding="utf-8"))
            # Broken, or from a later Windolive: kept before it is written over.
            self._unread = not isinstance(raw, dict) or _num(raw.get("version")) > VERSION
        except (OSError, ValueError):
            raw = {}
            self._unread = True
        if isinstance(raw, dict) and _num(raw.get("version")) < VERSION:
            old = ("learned", "blocked") if _num(raw.get("version")) < 2 else ("blocked",)
            raw = {k: v for k, v in raw.items() if k not in old}
        if isinstance(raw, dict):
            for e in raw.get("learned", []) if isinstance(raw.get("learned"), list) else []:
                if not isinstance(e, dict) or not isinstance(e.get("key"), str):
                    continue
                said = e.get("lines") if isinstance(e.get("lines"), list) else []
                twice = e.get("twice") is True
                lines = (recipe if twice else means_it)(str(e.get("text", "")), said)
                key = e["key"].strip()
                if lines and key and len(key) <= MAX_KEY_CHARS:
                    learned[key] = {
                        "text": str(e.get("text", key))[:300],
                        "lines": list(lines),
                        "t": _num(e.get("t")),
                        "uses": int(_num(e.get("uses"))),
                        **({"twice": True} if twice else {}),
                    }
            for e in raw.get("seen", []) if isinstance(raw.get("seen"), list) else []:
                if isinstance(e, dict) and isinstance(e.get("key"), str) and isinstance(e.get("lines"), list):
                    if len(seen) < MAX_SEEN and steady_lines(e["lines"]) is not None:
                        seen[e["key"].strip()] = {"lines": [str(x) for x in e["lines"]], "t": _num(e.get("t"))}
            for e in raw.get("blocked", []) if isinstance(raw.get("blocked"), list) else []:
                if isinstance(e, dict) and isinstance(e.get("key"), str) and e["key"].strip():
                    blocked[e["key"].strip()] = _num(e.get("t"))
            for e in raw.get("taught", []) if isinstance(raw.get("taught"), list) else []:
                if not isinstance(e, dict) or not all(isinstance(e.get(k), str) for k in ("key", "means")):
                    continue
                key, means = e["key"].strip(), " ".join(e["means"].split())
                if key and means and len(key) <= MAX_KEY_CHARS and len(means) <= MAX_LINE_CHARS:
                    taught[key] = {"text": str(e.get("text", key))[:300], "means": means, "t": _num(e.get("t"))}
            for k, v in raw["profiles"].items() if isinstance(raw.get("profiles"), dict) else ():
                if isinstance(v, str) and v.strip() and v.isprintable() and len(v) <= 80 and len(prefs) < MAX_PREFS:
                    prefs[str(k).strip().lower()[:40]] = v.strip()
        self._learned, self._blocked, self._mtime = learned, blocked, mtime
        self._seen = seen
        self._taught, self._prefs = taught, prefs

    def lookup(self, key: str) -> tuple[str, ...] | None:
        with self._lock:
            self._refresh()
            e = self._learned.get(key)
            return tuple(e["lines"]) if e else None

    def blocked(self, key: str) -> bool:
        with self._lock:
            self._refresh()
            return 0 <= time.time() - self._blocked.get(key, 0.0) < BLOCKED_S

    def items(self) -> dict:
        with self._lock:
            self._refresh()
            return {
                "learned": [{"key": k, **v} for k, v in self._learned.items()],
                "blocked": [{"key": k, "t": t} for k, t in self._blocked.items()],
                "taught": [{"key": k, **v} for k, v in self._taught.items()],
                "profiles": dict(self._prefs),
            }

    def meaning(self, key: str) -> str | None:
        """What a phrase the user taught stands for, in their words."""
        with self._lock:
            self._refresh()
            e = self._taught.get(key)
            return e["means"] if e else None

    def profiles(self) -> dict[str, str]:
        """The browser profile to open without asking, per browser."""
        with self._lock:
            self._refresh()
            return dict(self._prefs)

    # ----------------------------------------------------------------- write
    def learn(self, key: str, text: str, lines: list[str]) -> bool:
        """Keep `lines` for `key` when they are surely what `text` asks for
        (`means_it`), or when this job worked the same way once before
        (`recipe`). False when not kept."""
        if not key or len(key) > MAX_KEY_CHARS:
            return False
        steady, twice = means_it(text, lines), False
        if not steady:
            steady, twice = recipe(text, lines), True
        if not steady:
            return False
        with self._lock:
            self._refresh()
            if 0 <= time.time() - self._blocked.get(key, 0.0) < BLOCKED_S:
                return False
            self._blocked.pop(key, None)
            before = self._seen.pop(key, None)
            if twice and not (before and before["lines"] == list(steady) and 0 <= time.time() - before["t"] < SEEN_S):
                # The first time, or another way than the last time: remembered, not used.
                self._seen[key] = {"lines": list(steady), "t": time.time()}
                while len(self._seen) > MAX_SEEN:
                    del self._seen[next(iter(self._seen))]
                self._save()
                return False
            old = self._learned.pop(key, None)
            self._learned[key] = {
                "text": " ".join(text.split())[:300],
                "lines": list(steady),
                "t": time.time(),
                "uses": old["uses"] if old and old["lines"] == list(steady) else 0,
                **({"twice": True} if twice else {}),
            }
            while len(self._learned) > MAX_LEARNED:  # the oldest go first
                del self._learned[next(iter(self._learned))]
            self._save()
        return True

    def teach(self, key: str, text: str, means: str) -> bool:
        """Keep `means` for the phrase `key`; it replaces what was learned or
        blocked for it: the user said so now."""
        means = " ".join(means.split())
        if not key or len(key) > MAX_KEY_CHARS or not means or len(means) > MAX_LINE_CHARS:
            return False
        with self._lock:
            self._refresh()
            self._learned.pop(key, None)
            self._blocked.pop(key, None)
            self._taught.pop(key, None)
            self._taught[key] = {"text": " ".join(text.split())[:300], "means": means, "t": time.time()}
            while len(self._taught) > MAX_TAUGHT:
                del self._taught[next(iter(self._taught))]
            self._save()
        return True

    def reteach(self, old: str, text: str, means: str) -> str:
        """The phrase `old` the user taught, in new words ("دروسي"): "" when
        saved, else why not."""
        from .matcher import key_of

        was, key = key_of(old), key_of(text)
        with self._lock:
            self._refresh()
            if was not in self._taught:
                return "gone: no lesson has this name"
            if key != was and key in self._taught:
                return "taken: another lesson has this name"
            if key == key_of(means):
                return "same: it means itself"
            if not self.teach(key, text, means):
                return "bad: a phrase and what it means are one short line each"
            if key != was:
                self._taught.pop(was, None)
                self._save()
        return ""

    def unteach(self, text: str) -> bool:
        """Forget this one phrase the user taught."""
        from .matcher import key_of

        with self._lock:
            self._refresh()
            gone = self._taught.pop(key_of(text), None) is not None
            if gone:
                self._save()
        return gone

    def prefer(self, browser: str, profile: str) -> None:
        with self._lock:
            self._refresh()
            self._prefs[browser] = profile
            while len(self._prefs) > MAX_PREFS:
                del self._prefs[next(iter(self._prefs))]
            self._save()

    def ask_profiles(self) -> bool:
        """Ask again which profile; False when none was saved."""
        with self._lock:
            self._refresh()
            had = bool(self._prefs)
            self._prefs = {}
            if had:
                self._save()
        return had

    def used(self, key: str) -> None:
        with self._lock:
            self._refresh()
            if key in self._learned:
                self._learned[key]["uses"] += 1
                self._save()

    def block(self, key: str) -> None:
        """Never run `key` fast again (the user said it was wrong)."""
        if not key:
            return
        with self._lock:
            self._refresh()
            self._learned.pop(key, None)
            self._seen.pop(key, None)
            self._taught.pop(key, None)
            self._blocked.pop(key, None)
            self._blocked[key] = time.time()
            while len(self._blocked) > MAX_BLOCKED:
                del self._blocked[next(iter(self._blocked))]
            self._save()

    def drop(self, text: str) -> list[str]:
        """Forget the one phrase `text` names; its words are returned. When
        several fit, nothing is forgotten and all of them are returned."""
        from .matcher import key_of

        want = key_of(text)
        if not want:
            return []
        with self._lock:
            self._refresh()
            have = {k: v["text"] for d in (self._learned, self._taught) for k, v in d.items()}
            hits = [k for k in have if k == want] or [k for k in have if want in k or want in key_of(have[k])]
            if len(hits) == 1:
                self._learned.pop(hits[0], None)
                self._taught.pop(hits[0], None)
                self._save()
            return [have[k] for k in hits]

    def forget(self, text: str = "") -> int:
        """Drop learned and blocked phrases whose key or text contains `text`
        (all of them when empty); returns how many."""
        from .matcher import key_of

        want = key_of(text) if text.strip() else ""
        with self._lock:
            self._refresh()
            before = len(self._learned) + len(self._blocked) + len(self._taught)
            self._learned = {
                k: v for k, v in self._learned.items() if want and want not in k and want not in key_of(v["text"])
            }
            self._blocked = {k: t for k, t in self._blocked.items() if want and want not in k}
            self._seen = {k: v for k, v in self._seen.items() if want and want not in k}
            self._taught = {k: v for k, v in self._taught.items() if want and want not in k}
            gone = before - len(self._learned) - len(self._blocked) - len(self._taught)
            if not want and self._prefs:
                gone += len(self._prefs)
                self._prefs = {}
            if gone:
                self._save()
        return gone

    def _save(self) -> None:
        """Replace the file atomically (owner-only). Call with the lock held.
        A write that fails (full disk, a locked file) keeps memory as it is."""
        if self.path is None:
            return
        data = {
            "version": VERSION,
            "learned": [{"key": k, **v} for k, v in self._learned.items()],
            "seen": [{"key": k, **v} for k, v in self._seen.items()],
            "blocked": [{"key": k, "t": t} for k, t in self._blocked.items()],
            "taught": [{"key": k, **v} for k, v in self._taught.items()],
            "profiles": self._prefs,
        }
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            fd, tmp = tempfile.mkstemp(dir=self.path.parent, prefix=self.path.name + ".", suffix=".tmp")
            try:
                with os.fdopen(fd, "w", encoding="utf-8") as fh:
                    json.dump(data, fh, ensure_ascii=False, indent=1)
                if self._unread:
                    keep_unread(self.path)
                    self._unread = False
                _while_shared(lambda: os.replace(tmp, self.path))
            except BaseException:
                Path(tmp).unlink(missing_ok=True)
                raise
            self._mtime = self.path.stat().st_mtime
        except OSError:
            pass


def _num(v: object) -> float:
    return float(v) if isinstance(v, (int, float)) and not isinstance(v, bool) else 0.0
