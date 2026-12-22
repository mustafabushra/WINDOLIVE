"""Fast commands: the jobs most people ask for, run at once without a model.

"ورّيني سطح المكتب", "ارفع الصوت", "افتح اليوتيوب", "ابحث عن ... في
يوتيوب", "take a screenshot": recognized on this computer from a built-in
catalogue of everyday phrasings in Arabic dialects and English (catalog.py,
matcher.py), or from phrases this user taught it by using it (learned.py).

A match becomes ordinary command lines that the session runs like instant
commands (instant.py): through the safety gate, the mode (preview or real
control) and the client's own checks, under a short time limit. Anything
that is not clearly one command (a question, a negation, two jobs, an
unknown app, a phrase two commands fit) goes to the planner as before.

Windows only: the catalogue's keys are Windows shortcuts.
"""

from __future__ import annotations

from ..platforms import resolve_platform
from . import choices, numbers, speak, teach, undo
from . import plan as _plan
from .learned import Phrases, steady_lines
from .matcher import Match, key_of, warm
from .matcher import match as match_builtin
from .plan import NO_NUMBERS, NUMBERS, Plan, Target, jobs
from .text import fold, words

warm()

# The Windows shell in front (the desktop, the taskbar, Start): a search with
# no website named is a web search there. In any other app it may mean that
# app's own search, so it goes to the planner.
_SHELL = frozenset(
    {
        "explorer",
        "file explorer",
        "windows explorer",
        "progman",
        "desktop",
        "searchhost",
        "searchapp",
        "startmenuexperiencehost",
        "shellexperiencehost",
        "windolive",
        "windolive-app",
    }
)


def _web_search_here(app: str | None) -> bool:
    if app is None:
        return True  # nothing reported in front
    name = app.strip().lower().removesuffix(".exe").strip()
    return not name or name in _SHELL or _is_browser(app)


__all__ = [
    "Match", "NO_NUMBERS", "NUMBERS", "Phrases", "Plan", "Target", "attempt", "choices", "is_correction", "jobs", "key_of", "match", "numbers", "plan",
    "speak", "steady_lines", "teach", "undo",
]  # fmt: skip


def plan(
    text: str,
    *,
    platform: str | None,
    phrases: Phrases | None = None,
    front_app: str | None = None,
    last: Target | None = None,
) -> tuple[Plan | None, str]:
    """The fast lines for `text`: one command, a window by name, a follow-up
    about `last`, or several commands in one sentence. (None, why): the
    planner."""
    try:
        if resolve_platform(platform) != "windows":
            return None, "not Windows"
    except ValueError:
        return None, "unknown platform"
    if not isinstance(text, str) or not text.strip() or len(text) > 300 or "\n" in text.strip():
        return None, "not one line"
    if phrases is not None and phrases.blocked(key_of(text)):
        return None, "the user corrected this phrase before"
    return _plan.plan(text, lambda t: match(t, platform="windows", phrases=phrases, front_app=front_app), last)


def attempt(text: str, *, platform: str | None, phrases: Phrases | None = None) -> Plan | None:
    """`text` as a program or window the catalogue does not know, for the
    client to look up by name; None when it is not that."""
    try:
        if resolve_platform(platform) != "windows":
            return None
    except ValueError:
        return None
    if not isinstance(text, str) or len(text) > 120 or "\n" in text.strip():
        return None
    if phrases is not None and phrases.blocked(key_of(text)):
        return None
    return _plan.attempt(text)


def match(
    text: str,
    *,
    platform: str | None,
    app_is_browser: bool = False,
    phrases: Phrases | None = None,
    front_app: str | None = None,
) -> tuple[Match | None, str]:
    """The fast command for `text`, or (None, why) for the planner.
    front_app: the app input goes to (None: unknown); browser keys need a
    browser there, and a search that names no website needs a browser, the
    desktop, or nothing reported."""
    try:
        if resolve_platform(platform) != "windows":
            return None, "not Windows"
    except ValueError:
        return None, "unknown platform"
    key = key_of(text) if isinstance(text, str) and len(text) <= 300 else ""
    if phrases is not None and key:
        if phrases.blocked(key):
            return None, "the user corrected this phrase before"
        learned = phrases.lookup(key)
        if learned:
            return Match("learned", key, text.strip()[:80], learned, key=key), "ok"
    if front_app is not None:
        app_is_browser = app_is_browser or _is_browser(front_app)
    return match_builtin(text, app_is_browser=app_is_browser, web_search=_web_search_here(front_app))


def _is_browser(app: str) -> bool:
    from ..instant import is_browser

    return is_browser(app)


# The first words of a correction right after a fast command.
_CORRECTIONS = (
    ("لا",),
    ("لاء",),
    ("لأ",),
    ("غلط",),
    ("خطا",),
    ("خطأ",),
    ("مو", "هذا"),
    ("مو", "هذي"),
    ("مب", "هذا"),
    ("مش", "ده"),
    ("مش", "هذا"),
    ("مش", "هيك"),
    ("مو", "كذا"),
    ("مش", "كده"),
    ("مو", "صح"),
    ("مش", "صح"),
    ("ما", "قلت", "كذا"),
    ("ما", "طلبت", "هذا"),
    ("no",),
    ("nope",),
    ("wrong",),
    ("not", "that"),
    ("that", "s", "wrong"),
    ("thats", "wrong"),
    ("that", "was", "wrong"),
    ("i", "didn", "t"),
    ("i", "didnt"),
)
_CORRECTIONS_FOLDED = tuple(tuple(fold(w) for w in c) for c in _CORRECTIONS)


def is_correction(text: str) -> bool:
    """True when `text` starts by saying the last command was wrong."""
    if not isinstance(text, str):
        return False
    w = words(text[:200])
    return any(tuple(w[: len(c)]) == c for c in _CORRECTIONS_FOLDED)
