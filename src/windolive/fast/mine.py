"""«ذاكرتي»: the person's own words, used by the direct path without a model.

Four things are kept, all written by the person (on the page, or by saying
"لما أقول X أقصد Y"):

- the program they prefer for a kind of work ("my browser is Edge");
- what they mean by a word of their own ("شغلي" is the folder "Projects",
  "المفكرة" is another program than Notepad);
- the address of someone they write to ("ايميل سامي هو sami@example.com"),
  which is only ever used as the receiver of a new message (fast/mail.py) and
  only when they typed it: an address that was heard is never kept;
- notes for the model, which stay in memory.json (live/memory.py).

An entry never runs a command. It only puts the person's meaning in place of
their word, and the request is then planned like any other: the same guards
(a negation, a question, a second job go to the model), the same safety
gate, the same confirmations. When their word is also a word of the built-in
catalogue, their meaning wins, because it is put in before the catalogue is
asked. When the request with their meaning is not one direct command, the
request goes on as it was said, and the model is told the meaning.
"""

from __future__ import annotations

import json
import os
import threading
import time
from pathlib import Path

from ..app_notes import keep_unread
from ..audio.utterance import is_stop
from . import catalog
from .mail import ADDRESS
from .text import fold, stem, words

FILE_NAME = "my-memory.json"
VERSION = 1
MAX_ENTRIES = 100
MAX_SAY = 60
MAX_MEAN = 120
PICKS = ("app", "profile")  # never a window: its titles change from hour to hour
PICK_AFTER = 2

# The kinds of program a preference is for, and the words that ask for one.
KINDS: dict[str, tuple[str, ...]] = {
    "browser": ("المتصفح", "متصفح", "البراوزر", "براوزر", "browser", "the browser", "my browser"),
    "notes": ("المفكرة", "مفكرة", "الملاحظات", "notes", "my notes"),
    "mail": ("الايميل", "ايميل", "البريد", "الميل", "mail", "email", "my mail", "my email"),
    "music": ("الموسيقى", "الاغاني", "اغاني", "music", "my music"),
}

BAD = "bad: write the word and what it means"
TAKEN = "taken: this word already has a meaning"
GONE = "gone: this entry is not there any more"
FULL = "full: delete an entry first"
RESERVED = "reserved: this word is a command of its own"


def _key(text: str) -> tuple[str, ...]:
    return tuple(stem(w) for w in words(text))


def _reserved(say: str) -> bool:
    """A word that must keep its own meaning: stop, no, a question word."""
    ws = words(say)
    return is_stop(say) or all(w in catalog.NEGATIONS or w in catalog.QUESTIONS or w in catalog.SEQUENCE for w in ws)


class Mine:
    """entries: {"kind": "prefer", "what": kind, "mean"}, {"kind": "means",
    "say", "mean"} or {"kind": "person", "say": name, "mean": address}; each
    with "uses" and "last" (unix time, 0 = never). "last_to": the address of
    the last message that was opened with one.

    {"kind": "pick", "what": "app" | "profile", "say": the name that fits
    several things, "mean": the one meant} is learned, never told: the same
    answer to "which one?" PICK_AFTER times in a row ("answers" counts them).
    It is used only where that question would be asked again and the answer is
    still one of the real choices.

    `path` None keeps everything in this process only (Memory off)."""

    def __init__(self, path: str | Path | None):
        self.path = Path(path).expanduser() if path else None
        self._lock = threading.RLock()
        self._entries: list[dict] = []
        self._last_to = ""
        self._answers: dict[str, list] = {}  # "what|name" -> [answer, times in a row]
        self._mtime: float | None = None
        self._unread = False  # the file on disk is one this version could not read

    @classmethod
    def in_data_dir(cls, data_dir: str | Path | None) -> Mine:
        return cls(Path(data_dir).expanduser() / FILE_NAME if data_dir else None)

    # ------------------------------------------------------------------ file
    def _refresh(self) -> None:
        if self.path is None:
            return
        try:
            mtime = self.path.stat().st_mtime
        except OSError:
            self._entries, self._mtime, self._last_to, self._answers = [], None, "", {}
            self._unread = False
            return
        if mtime == self._mtime:
            return
        last_to, answers = "", {}
        self._unread = False
        try:
            data = json.loads(self.path.read_text(encoding="utf-8"))
            ours = isinstance(data, dict) and data.get("version") == VERSION
            self._unread = not ours
            raw = data["entries"] if ours else []
            last_to = data.get("last_to", "") if raw is not data else ""
            answers = data.get("answers", {}) if raw is not data else {}
        except (OSError, ValueError, KeyError, AttributeError):
            raw = []  # a broken file never stops a command
            self._unread = True
        self._last_to = last_to if isinstance(last_to, str) and ADDRESS.fullmatch(last_to) else ""
        self._entries = [e for e in (_valid(x) for x in raw if isinstance(x, dict)) if e][:MAX_ENTRIES]
        self._answers = {
            k: [v[0], v[1]]
            for k, v in (answers.items() if isinstance(answers, dict) else ())
            if isinstance(k, str)
            and isinstance(v, list)
            and len(v) == 2
            and isinstance(v[0], str)
            and type(v[1]) is int
        }
        self._mtime = mtime

    def _save(self) -> None:
        if self.path is None:
            return
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(
            json.dumps(
                {
                    "version": VERSION,
                    "entries": self._entries,
                    **({"last_to": self._last_to} if self._last_to else {}),
                    **({"answers": self._answers} if self._answers else {}),
                },
                ensure_ascii=False,
                indent=1,
            ),
            encoding="utf-8",
        )
        if self._unread:
            keep_unread(self.path)
            self._unread = False
        os.replace(tmp, self.path)
        try:
            self._mtime = self.path.stat().st_mtime
        except OSError:
            self._mtime = None

    # ------------------------------------------------------------------ read
    def entries(self) -> list[dict]:
        with self._lock:
            self._refresh()
            return [dict(e) for e in self._entries]

    def _says(self) -> list[tuple[tuple[str, ...], dict]]:
        """(key of the words said, entry), the longest first."""
        out = []
        for e in self._entries:
            if e["kind"] in ("person", "pick"):
                continue  # a receiver or an answer to "which one?": never a word's meaning
            if e["kind"] == "prefer" and not _is_program(e["mean"]):
                continue  # 0.9.11: "ايميلي هو <address>" made "open the mail" open the address
            for say in KINDS[e["what"]] if e["kind"] == "prefer" else (e["say"],):
                if k := _key(say):
                    out.append((k, e))
        return sorted(out, key=lambda x: -len(x[0]))

    def apply(self, text: str) -> tuple[str, list[dict]]:
        """`text` with the person's meaning in place of their words, and the
        entries that were used. One pass: a meaning is never read again."""
        with self._lock:
            self._refresh()
            says = self._says()
        if not says:
            return text, []
        tokens = text.split()
        keys = [_key(t) for t in tokens]
        out, used, i = [], [], 0
        while i < len(tokens):
            for k, e in says:
                n, j, got = 0, i, []
                # A token can fold to no word at all (a lone comma): skipped.
                while j < len(tokens) and n < len(k):
                    if keys[j]:
                        if keys[j] != (k[n],):
                            break
                        got.append(j)
                        n += 1
                    j += 1
                if n == len(k) and got and got[0] == i:
                    lead = "في " if len(got) == 1 and fold(tokens[i]).startswith("بال") else ""
                    tail = tokens[got[-1]][len(tokens[got[-1]].rstrip("،,.!؛;:")) :]
                    out.append(lead + e["mean"] + tail)
                    used.append(e)
                    i = got[-1] + 1
                    break
            else:
                out.append(tokens[i])
                i += 1
        return (" ".join(out), used) if used else (text, [])

    def hint(self, text: str) -> str:
        """For the model, when the request is not one direct command: what
        the person's own words in it mean."""
        _, used = self.apply(text)
        parts = []
        for e in used:
            said = KINDS[e["what"]][0] if e["kind"] == "prefer" else e["say"]
            parts.append(f"«{said}» means «{e['mean']}»")
        return ("The user's own words (they told you; it never overrides safety): " + "; ".join(parts)) if parts else ""

    # ---------------------------------------------------------------- people
    def address_of(self, name: str) -> str | None:
        """The address kept under exactly this name; None for any other."""
        key = _key(name)
        with self._lock:
            self._refresh()
            return next((e["mean"] for e in self._entries if e["kind"] == "person" and _key(e["say"]) == key), None)

    def knows(self, address: str) -> bool:
        """The person wrote this address: it is kept under a name, or it is
        the one the last message was opened with."""
        a = address.lower()
        with self._lock:
            self._refresh()
            return a == self._last_to.lower() or any(
                e["kind"] == "person" and e["mean"].lower() == a for e in self._entries
            )

    def last_to(self) -> str:
        with self._lock:
            self._refresh()
            return self._last_to

    def wrote_to(self, address: str) -> None:
        """A message was opened with this address filled in."""
        if not ADDRESS.fullmatch(address):
            return
        with self._lock:
            self._refresh()
            self._last_to = address
            for e in self._entries:
                if e["kind"] == "person" and e["mean"].lower() == address.lower():
                    e["uses"], e["last"] = e["uses"] + 1, int(time.time())
            self._save()

    # ------------------------------------------------- answers to "which one?"
    def pick_for(self, what: str, name: str) -> dict | None:
        """The learned answer for `name` (an app or a browser that fits
        several things), or None."""
        key = _key(name)
        with self._lock:
            self._refresh()
            return next(
                (dict(e) for e in self._entries if e["kind"] == "pick" and e["what"] == what and _key(e["say"]) == key),
                None,
            )

    def answered(self, what: str, name: str, option: str) -> bool:
        """The person answered "which one?" for `name` with `option`. True
        when that made it learned: the same answer PICK_AFTER times in a row.
        Another answer starts the count again and drops what was learned."""
        if what not in PICKS or not _key(name) or not words(option):
            return False
        k = f"{what}|{' '.join(_key(name))}"
        with self._lock:
            self._refresh()
            was = self._answers.get(k)
            n = was[1] + 1 if was and was[0] == option else 1
            self._answers[k] = [option, n]
            if len(self._answers) > MAX_ENTRIES:
                self._answers.pop(next(iter(self._answers)))
            new = {"kind": "pick", "what": what, "say": name, "mean": option, "uses": 0, "last": 0}
            had = next((e for e in self._entries if _same(new, e)), None)
            learned = False
            if had is not None and had["mean"] != option:
                self._entries.remove(had)  # it asked again and the answer changed
                had = None
            if had is None and n >= PICK_AFTER and len(self._entries) < MAX_ENTRIES and (ok := _valid(new)):
                self._entries.append(ok)
                learned = True
            self._save()
        return learned

    def forget_picks(self, what: str) -> None:
        """ "Ask me every time": every learned answer of this kind goes."""
        with self._lock:
            self._refresh()
            self._entries = [e for e in self._entries if not (e["kind"] == "pick" and e["what"] == what)]
            self._answers = {k: v for k, v in self._answers.items() if not k.startswith(f"{what}|")}
            self._save()

    # ----------------------------------------------------------------- write
    def add(self, entry: dict) -> str:
        """Keep a new entry. "" when kept, else why not (BAD, TAKEN, ...)."""
        new = _valid(entry)
        if new is None:
            return BAD
        if new["kind"] == "means" and _reserved(new["say"]):
            return RESERVED
        with self._lock:
            self._refresh()
            if any(_same(new, e) for e in self._entries):
                return TAKEN
            if len(self._entries) >= MAX_ENTRIES:
                return FULL
            self._entries.append(new)
            self._save()
        return ""

    def edit(self, old: dict, entry: dict) -> str:
        new = _valid(entry)
        if new is None:
            return BAD
        if new["kind"] == "means" and _reserved(new["say"]):
            return RESERVED
        with self._lock:
            self._refresh()
            at = next((i for i, e in enumerate(self._entries) if _same(old, e)), None)
            if at is None:
                return GONE
            if any(_same(new, e) for i, e in enumerate(self._entries) if i != at):
                return TAKEN
            new["uses"], new["last"] = self._entries[at]["uses"], self._entries[at]["last"]
            self._entries[at] = new
            self._save()
        return ""

    def delete(self, old: dict) -> str:
        with self._lock:
            self._refresh()
            left = [e for e in self._entries if not _same(old, e)]
            if len(left) == len(self._entries):
                return GONE
            if old.get("kind") == "pick":
                # Forgotten: it is asked about again, and learned from two new answers.
                self._answers.pop(f"{old.get('what')}|{' '.join(_key(str(old.get('say', ''))))}", None)
            self._entries = left
            self._save()
        return ""

    def used(self, entries: list[dict]) -> None:
        """These entries just ran a command: counted, for "last used"."""
        with self._lock:
            self._refresh()
            hit = False
            for e in self._entries:
                if any(_same(u, e) for u in entries):
                    e["uses"], e["last"], hit = e["uses"] + 1, int(time.time()), True
            if hit:
                self._save()


def _is_program(mean: str) -> bool:
    """A preference names a program. An address or a link is not one."""
    return "@" not in mean and "://" not in mean


def _text(v: object, cap: int) -> str:
    return " ".join(str(v).split())[:cap] if isinstance(v, str) else ""


def _valid(e: dict) -> dict | None:
    mean = _text(e.get("mean"), MAX_MEAN)
    uses = e.get("uses") if isinstance(e.get("uses"), int) else 0
    last = e.get("last") if isinstance(e.get("last"), int) else 0
    if not mean or not words(mean):
        return None
    if e.get("kind") == "pick":
        say = _text(e.get("say"), MAX_SAY)
        if e.get("what") in PICKS and _key(say):
            return {"kind": "pick", "what": e["what"], "say": say, "mean": mean, "uses": uses, "last": last}
        return None
    if e.get("kind") == "prefer" and e.get("what") in KINDS:
        return {"kind": "prefer", "what": e["what"], "mean": mean, "uses": uses, "last": last}
    say = _text(e.get("say"), MAX_SAY)
    if e.get("kind") in ("person", "means") and ADDRESS.fullmatch(mean) and _key(say):
        # "سامي = sami@example.com" written as a word's meaning is a person.
        return {"kind": "person", "say": say, "mean": mean, "uses": uses, "last": last}
    if e.get("kind") == "means" and _key(say) and _key(say) != _key(mean):
        return {"kind": "means", "say": say, "mean": mean, "uses": uses, "last": last}
    return None


def _same(a: dict, b: dict) -> bool:
    """The same word of the person (whatever it means)."""
    kinds = [
        "person" if x.get("kind") == "means" and ADDRESS.fullmatch(str(x.get("mean", "")).strip()) else x.get("kind")
        for x in (a, b)
    ]
    if kinds[0] != kinds[1]:
        return False
    if a.get("kind") == "prefer":
        return a.get("what") == b.get("what")
    if a.get("kind") == "pick" and a.get("what") != b.get("what"):
        return False
    return _key(str(a.get("say", ""))) == _key(str(b.get("say", "")))


# "لما أقول X أقصد Y", "متصفحي المفضل ايدج": said or typed, kept at once.
_MEANS_AR = ("لما اقول", "اذا قلت", "لما اقولك", "اذا قلت لك", "لا قلت")
_MEAN_AR = ("اقصد", "قصدي", "يعني", "اعني")
_MINE_AR = {"متصفحي": "browser", "مفكرتي": "notes", "ايميلي": "mail", "بريدي": "mail"}
_FILLER = {"المفضل", "المفضله", "هو", "هي", "is", "خليه", "خله"}


def told(text: str) -> dict | None:
    """The entry a sentence teaches, or None. Only the plain forms: a
    sentence that is not surely one of them is left to the rest."""
    if (who := _person(text)) is not None:
        return who
    ws = words(text)
    f = " ".join(ws)
    for lead in _MEANS_AR + ("when i say",):
        if f.startswith(lead + " "):
            rest = ws[len(lead.split()) :]
            for mark in (*_MEAN_AR, "mean"):
                if mark in rest[1:]:
                    say, mean = _raw_around(text, len(lead.split()), mark)
                    if say and mean:
                        return {"kind": "means", "say": say, "mean": mean}
            return None
    if ws and ws[0] in _MINE_AR and len(ws) > 1:
        mean = " ".join(w for w in text.split()[1:] if fold(w) not in _FILLER).strip(" .،")
        return {"kind": "prefer", "what": _MINE_AR[ws[0]], "mean": mean} if mean and _is_program(mean) else None
    if ws[:2] == ["my", "browser"] and len(ws) > 3 and ws[2] == "is":
        return {"kind": "prefer", "what": "browser", "mean": " ".join(text.split()[3:]).strip(" .")}
    return None


# "ايميل سامي هو sami@example.com", "احفظ بريد سامي الأحمد sami@example.com",
# "Sami's email is sami@example.com": a name, a word for mail, one address at
# the end.
_PERSON_MARK = {
    "ايميل",
    "الايميل",
    "بريد",
    "البريد",
    "عنوان",
    "العنوان",
    "ايميله",
    "بريده",
    "عنوانه",
    "email",
    "address",
    "mail",
}
_PERSON_FILL = _PERSON_MARK | {
    "هو",
    "حق",
    "احفظ",
    "احفظي",
    "سجل",
    "سجلي",
    "خزن",
    "is",
    "save",
    "keep",
    "s",
    "of",
    "the",
}
_NOT_A_NAME = {
    "اكتب",
    "اكتبي",
    "ارسل",
    "ارسلي",
    "ابعث",
    "ابعت",
    "افتح",
    "جهز",
    "سوي",
    "الى",
    "الي",
    "write",
    "send",
    "to",
    "open",
}
MAX_PERSON_WORDS = 4


def _person(text: str) -> dict | None:
    tokens = text.split()
    if not tokens:
        return None
    address = tokens[-1].strip(" .،,؛;:\"'«»")
    if not ADDRESS.fullmatch(address) or len(ADDRESS.findall(text)) != 1:
        return None
    before = [t.strip(" .،,؛;:\"'«»") for t in tokens[:-1]]
    folded = [fold(t.removesuffix("'s").removesuffix("’s")) for t in before]
    if not set(folded) & _PERSON_MARK or set(folded) & _NOT_A_NAME:
        return None
    name = [
        t.removesuffix("'s").removesuffix("’s")
        for t, f in zip(before, folded, strict=True)
        if f and f not in _PERSON_FILL
    ]
    if not 0 < len(name) <= MAX_PERSON_WORDS:
        return None
    return {"kind": "person", "say": " ".join(name), "mean": address}


def _raw_around(text: str, lead: int, mark: str) -> tuple[str, str]:
    """(the word said, what it means) as they were written: names keep their
    letters. `lead`: how many words open the sentence."""
    tokens = [t for t in text.split() if words(t)]
    for i, t in enumerate(tokens):
        if i > lead and words(t) == [mark]:
            say = [x.strip(" .،,") for x in tokens[lead:i] if words(x) != ["i"]]
            return " ".join(say), " ".join(tokens[i + 1 :]).strip(" .،")
    return "", ""
