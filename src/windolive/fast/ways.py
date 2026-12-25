"""Jobs the user showed once ("Teach a job"), done again when asked for by
name, without a model: each click is found by its name in the window in
front, read anew before every step. What is not found is the planner's, told
what was done and what is left. Every step goes through the safety gate.
"""

from __future__ import annotations

import re

from ..commands import element_name
from .matcher import clean, key_of
from .text import words

# "سوّ تقرير الإعلانات": the job is called by its name alone.
_DO = frozenset(
    words(
        "سو سوي اسوي تسوي اعمل اعملي تعمل نفذ نفذي طبق شغل ابدا كرر مهمة المهمة طريقة الطريقة درس الدرس "
        "do run start perform repeat job task the my"
    )
)
_TARGET = re.compile(r'^(click|double|scroll) @"((?:[^"\\]|\\.)*)"(.*)$')
MAX_KIND_WORDS = 3
_CONTINUE = frozenset({"كمل", "كملي", "اكمل", "تابع", "استمر", "خلصت", "كتبتها", "continue", "done", "resume"})


def _key(text: str) -> str:
    w = [x for x in clean(text).folded if x not in _DO]
    return key_of(" ".join(w)) if w else ""


def named(text: str, ways: list[dict]) -> dict | None:
    """The shown job `text` asks for by its name, and nothing more."""
    key = key_of(text)
    mine = [w for w in ways if w.get("shown")]
    for w in reversed(mine):
        if key and key == key_of(w["name"]):
            return w
    short = _key(text)
    for w in reversed(mine):
        if short and short == _key(w["name"]):
            return w
    # The job was named with a whole teaching sentence ("لما أقول وضع التركيز،
    # خفّض السطوع وافتح المستندات"): it is asked for by the phrase in it
    # (0.9.10: saying the phrase went to the model, which did something else).
    from . import teach

    for w in reversed(mine):
        said = teach.parse(w["name"])
        if said and ((key and key == key_of(said[0])) or (short and short == _key(said[0]))):
            return w
    return None


def goes_on(text: str) -> bool:
    w = clean(text).folded
    return 0 < len(w) <= 2 and w[0] in _CONTINUE


def target(step: str) -> tuple[str, str, str] | None:
    """(verb, what it acts on, the rest) of `click @"Save button"`."""
    m = _TARGET.match(step)
    return (m[1], re.sub(r"\\(.)", r"\1", m[2]), m[3].strip()) if m else None


def _plain(text: str) -> str:
    return " ".join(text.split()).casefold()


def find(what: str, table) -> int | None:
    """The one control `what` ("Save button") names. A step is saved with the
    control's name and its kind in the PC's language; the name decides. None
    when nothing has that name, or several do."""
    want = _plain(what)
    best: list[int] = []
    most = 0
    for n, el in table.elements.items():
        name = _plain(element_name(el)[:400])[:60].strip()
        if not name or el.get("enabled") is False:
            continue
        rest = want[len(name) :]
        if not want.startswith(name) or (rest and (rest[0] != " " or len(rest.split()) > MAX_KIND_WORDS)):
            continue
        if len(name) > most:
            best, most = [n], len(name)
        elif len(name) == most:
            best.append(n)
    return best[0] if len(best) == 1 else None
