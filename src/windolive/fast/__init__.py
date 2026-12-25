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

import re

from ..audio.utterance import is_stop
from ..commands import MAX_LINK_CHARS
from ..platforms import resolve_platform
from . import (
    buttons,
    catalog,
    choices,
    figures,
    files,
    later,
    levels,
    mail,
    mine,
    named,
    numbers,
    own,
    place,
    speak,
    teach,
    undo,
    ways,
)
from . import matcher
from . import plan as _plan
from .learned import Phrases, steady_lines
from .matcher import Match, clean, key_of, warm
from .matcher import match as match_builtin
from .matcher import guarded as _guarded
from .matcher import nearest
from .plan import finishes
from .plan import JOB_VERBS as _JOBS
from .plan import ASK, NO_NUMBERS, NUMBERS, PART, RUN, Plan, Target, again, jobs, link
from .text import fold, is_arabic, words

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


def sends_picture(text: str) -> bool:
    """Is `text` about sending the picture that was just taken?"""
    return files.sends_picture(clean(text).folded)


def _web_search_here(app: str | None) -> bool:
    if app is None:
        return True  # nothing reported in front
    name = app.strip().lower().removesuffix(".exe").strip()
    return not name or name in _SHELL or _is_browser(app)


LATEST = named.LATEST

__all__ = [
    "ASK", "LATEST", "Match", "NO_NUMBERS", "NUMBERS", "PART", "RUN", "Phrases", "Plan", "Target", "again", "attempt", "buttons", "choices", "figures", "files", "finishes", "is_correction", "is_yes_or_no", "jobs", "key_of", "later", "levels", "link", "mine", "own", "match", "named", "nearest", "numbers", "plan",
    "sends_picture", "speak", "steady_lines", "teach", "undo", "ways",
]  # fmt: skip


def plan(
    text: str,
    *,
    platform: str | None,
    phrases: Phrases | None = None,
    front_app: str | None = None,
    last: Target | None = None,
    people: mail.People | None = None,
    draft: tuple[str, str] | None = None,
    recording: bool | None = None,
) -> tuple[Plan | None, str]:
    """The fast lines for `text`: one command, a window by name, a follow-up
    about `last`, or several commands in one sentence. (None, why): the
    planner. `people` and `draft`: whom the person writes to, and the message
    opened a moment ago without a receiver (fast/mail.py). `recording`: what
    the client said about its screen recording (None: it never said)."""
    try:
        if resolve_platform(platform) != "windows":
            return None, "not Windows"
    except ValueError:
        return None, "unknown platform"
    if not isinstance(text, str) or not text.strip() or "\n" in text.strip():
        return None, "not one line"
    # A message's text is as long as the person made it (0.9.13: one of 330
    # letters went to the model, which then lost its subject and its text).
    if len(text) > 300 and (len(text) > MAX_LINK_CHARS or mail.new(text, people) is None):
        return None, "not one line"
    if phrases is not None and phrases.blocked(key_of(text)):
        return None, "the user corrected this phrase before"
    find = lambda t: match(t, platform="windows", phrases=phrases, front_app=front_app)  # noqa: E731
    found, why = _plan.plan(text, find, last, people, draft)
    if found is None and recording is True and files.ends_recording(clean(text).folded):
        # The device's state decides, not the wording: a recording runs, and
        # these words can only mean its end.
        return Plan(("window record_stop",), "إيقاف تسجيل الشاشة", id="record_stop", key=key_of(text)), "ok"
    return found, why


def opens_and_searches_only(text: str, *, platform: str | None) -> bool:
    """Is the request nothing but "open the browser" and one search, whatever
    profile it names? Then one `open "<browser> profile <name> search <words>"`
    line is all of it: once that line ran, nothing is left for a model.

    0.9.16 on a laptop: the profile was asked and the search opened, then the
    model got one more turn and opened the same search a second time."""
    if any(q in text for q in '"“”«»'):
        return False
    searches = 0
    for piece in _plan.parts(matcher.split(text).text):
        w = clean(piece)
        if w.folded and w.folded[0] in catalog.SEARCH_VERBS:
            # A search on the web: not one in the user's files, and not one
            # with a job on its results.
            found, why = matcher.match_search(w)
            if found is None and why != matcher.NAMES_PROFILE:
                return False
            searches += 1
            continue
        hit = plan(piece, platform=platform)[0]
        opened = _plan._open_text(hit.lines[0]) if hit is not None and len(hit.lines) == 1 else ""
        if " profile " not in f"{opened} " or " search " in opened:
            return False  # another job, or a program that is not a browser
    return searches == 1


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
    if front_app is not None:
        app_is_browser = app_is_browser or _is_browser(front_app)
    hit, why = match_builtin(text, app_is_browser=app_is_browser, web_search=_web_search_here(front_app))
    # What this app knows comes before what it learned on its own.
    if hit is None and phrases is not None and key and (learned := phrases.lookup(key)):
        return Match("learned", key, text.strip()[:80], learned, key=key), "ok"
    return hit, why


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


_MEANT = re.compile(
    r"^\s*(?:(?:لا+ء?|لأ|غلط|خط[أا]|no|nope|wrong)[\s،,.!]*){1,3}(?:انا\s+|أنا\s+)?"
    r"(?:قصدي|أقصد|اقصد|أعني|اعني|i\s+meant|i\s+mean)\s+(?:اني\s+|إني\s+)?(\S.*)$",
    re.IGNORECASE,
)


def meant(text: str) -> str | None:
    """ "لا، قصدي افتح التنزيلات" -> "افتح التنزيلات": what the person says
    they meant by the request before; None for any other sentence."""
    m = _MEANT.match(text[:300]) if isinstance(text, str) else None
    return m.group(1).strip(" .،!") or None if m else None


_YES_NO = frozenset(
    fold(w)
    for w in "نعم ايوه ايوا ايه اي أجل اجل موافق اوكي اوك تمام اكيد لا لأ yes yeah yep ok okay sure approve no nope".split()
)
_NO = frozenset(fold(w) for w in "لا لأ no nope".split())
_WITH_IT = frozenset(fold(w) for w in "اضغط اضغطي سوي سويها يلا على زر press click it go ahead please".split())


def is_yes_or_no(text: str) -> bool:
    """Is `text` nothing but a yes or a no ("نعم", "ايوه موافق", "اضغط نعم")? «إيه؟» with its question mark is "what?"."""
    w = words(text[:80]) if isinstance(text, str) else []
    if "ايه" in w and re.search("[?؟]", text):
        return False
    return 0 < len(w) <= 4 and any(x in _YES_NO for x in w) and all(x in _YES_NO or x in _WITH_IT for x in w)


def is_yes(text: str) -> bool:
    return is_yes_or_no(text) and not _NO & set(words(text[:80]))


def after_yes(text: str) -> str | None:
    """ "أيوه، اضغط F" -> "اضغط F": what is said after a yes in the same
    breath, "" for a yes alone; None when `text` does not begin with one."""
    if not isinstance(text, str):
        return None
    if is_yes(text):
        return ""
    said = text.split()
    n = 0
    while n < len(said) and fold(said[n].strip(" .،,!:")) in _YES_NO - _NO:
        n += 1
    return " ".join(said[n:]) if n else None


_WRITE = frozenset(fold(w) for w in "اكتب اكتبي اكتبلي write type".split())
_OPEN = frozenset(fold(w) for w in "افتح افتحي افتحلي open".split())


_NOTHING = frozenset(
    fold(w)
    for w in "لا لأ خلاص بطلت كنسل الغي الغ بلاش ولا شي شيء حاجه شكرا الحين no nope cancel nothing nevermind never "
    "mind thanks".split()
)
_NOTHING_FIRST = _NOTHING - frozenset(fold(w) for w in "شي شيء حاجه شكرا الحين mind thanks".split())
_MOMENT = frozenset(
    fold(w)
    for w in "لحظه لحظة دقيقه دقيقة ثانيه ثانية ثواني شوي شويه استنى استنا انتظر اصبر wait moment minute second sec "
    "hold".split()
)
_MOMENT_WITH = frozenset(
    fold(w) for w in "بس طيب خليني خلني افكر علي عليه وحده واحده a one just please on let me think give".split()
)
_PLACE = frozenset(fold(w) for w in "في فى ب على داخل لي له لها لهم in into on inside to me for".split())


def told_to_write(text: str) -> tuple[str, str]:
    """What the words after "what shall I write?" are:

    ("nothing", "")   "لا", "خلاص", "ولا شي": nothing is written
    ("wait", "")      "لحظة", "one moment": they are still thinking
    ("again", "")     "اكتب": the question once more
    ("new", "")       "اكتب في الوورد ...": a whole request of its own
    ("text", words)   anything else, word for word; "اكتب: ..." without its verb"""
    folded = words(text)
    if not folded or is_stop(text) or (folded[0] in _NOTHING_FIRST and set(folded) <= _NOTHING):
        return "nothing", ""
    if set(folded) & _MOMENT and set(folded) <= _MOMENT | _MOMENT_WITH:
        return "wait", ""
    first = clean(text)
    if first.folded and first.folded[0] in _WRITE:
        head, colon, rest = text.partition(":")
        if colon and len(clean(head)) == 1 and rest.strip():
            return "text", rest.strip()
        if len(first) == 1:
            return "again", ""
        after = first.folded[1]
        if after in _PLACE or after.startswith("بال"):
            return "new", ""
        # The words after the verb, as they were said.
        said = text.split()
        at = next((i for i, x in enumerate(said) if fold(x.strip(" :،,.")) in _WRITE), None)
        if at is not None and at + 1 < len(said):
            return "text", " ".join(said[at + 1 :])
    return "text", text.strip()


_GO_AHEAD = frozenset(fold(w) for w in "يلا يالله طيب اوكي اوك ok okay alright".split())


def says_nothing(text: str) -> bool:
    """ "يلا", "طيب", "ok": words that ask for nothing by themselves."""
    said = words(text[:80]) if isinstance(text, str) else []
    return 0 < len(said) <= 4 and set(said) <= _GO_AHEAD


_ENGLISH = frozenset(
    "the a an is are was were be i i'm it it's you your my we he she they this that these those and or but of to in on "
    "at for with from about what when where who which how why do does did can could will would should have has had not "
    "there here let's please".split()
)


# What people say before the job itself: an answer ("لا، ..."), or that it was
# asked already ("أنا قلت لك ...").
_BEFORE_IT = _YES_NO | frozenset(fold(w) for w in "خلاص يعني انا انت قلت قلتلك لك تقدر تقدري بس اول i said".split())


def _names_a_job(text: str) -> bool:
    """Is the first word that says something in `text` a job's verb, in any
    of its spoken forms: told ("احفظ", "احفظي"), with its object on it
    ("احفظها"), or asked for ("ممكن تحفظها")?"""
    said = clean(text).folded
    while said and said[0] in _BEFORE_IT:
        said = said[1:]
    if not said:
        return False
    first = said[0]
    told = {first, "ا" + first[1:], first[1:]} if first.startswith("ت") and len(first) >= 3 else {first}
    on_it = {bare for verb in told if (bare := _plan._pronoun(verb))}
    if len(clean(text)) < 2:
        told = on_it  # one word is a request only with its object on it: "احفظها", not "احفظ"
    told |= on_it
    told |= {verb[:-1] for verb in told if verb.endswith("ي") and len(verb) >= 4}
    return bool(told & (_JOBS | _JOBS_BY_MODEL | _plan.files.SAVE_VERBS | _plan.catalog.TELL))


def asks_for_something(text: str) -> bool:
    """Is there any sign of a request in `text`: a job's verb, or a question?
    Words of a language the code does not read count as a request, since
    nothing can be said about them."""
    if not isinstance(text, str) or not text.strip():
        return False
    if _names_a_job(text) or _guarded(text, clean(text)) in ("question", "two jobs"):
        return True
    return not any(is_arabic(w) for w in text.split()) and not _ENGLISH & set(text.lower().split())


def lacks_object(text: str) -> str | None:
    """ "open" for a request that is that one word, "write" for one that asks
    to write and does not say what ("اكتب في المفكرة"): nobody can know it.
    Other bare verbs ("send", "delete", "search") may mean what is on the
    screen, so the planner looks at it first."""
    w = clean(text).folded
    if len(w) == 1 and w[0] in _OPEN:
        return "open"
    return "write" if place.lacks_text(text) else None


def ask_what(verb: str, ar: bool) -> str:
    """The question for what `lacks_object` found missing."""
    if verb == "open":
        return "وش أفتح لك؟" if ar else "What shall I open?"
    return "وش أكتب لك؟" if ar else "What shall I write?"


# Jobs with no direct command, so no verb of the catalogue.
_JOBS_BY_MODEL = _WRITE | frozenset(
    fold(w)
    for w in "احجز احجزلي ارسل ارسلي ابعث احسب ترجم لخص املا اضغط احذف امسح قارن رد سو سوو جهز حول اشتر اشتري عدل "
    "تخطى تخط تجاوز انزل كنسل الغ الغي اعد وقع عبي عبئ شيك تاكد تحقق صمم ارسم انشئ ابني كمل نظم رتب حط ضيف اضف ازل بدل غير صحح دقق راجع اقرا اشرح حمل ثبت "
    "شارك اطبع استخرج اختر اختار انقر ادفع ادخل عطني اعطني هات جيب علمني ساعدني نفذ جرب خطط "
    "book send calculate translate summarize fill press click delete compare reply make create find check edit change "
    "add remove fix read explain buy order sign convert download install update upload share schedule plan draft design "
    "build help tell give get choose select rename turn set enter submit pay switch start run draw move put sort "
    "organize clean list count test skip".split()
)


def sounds_like_a_job(text: str) -> bool:
    """Does `text` start by telling the PC to do something ("افتح ...",
    "اكتب ..."), with what to do it to? No question, no "do not"."""
    w = clean(text)
    return len(w) >= 2 and w.folded[0] in _JOBS | _JOBS_BY_MODEL and _guarded(text, w) not in ("question", "negation")


def is_correction(text: str) -> bool:
    """True when `text` starts by saying the last command was wrong."""
    if not isinstance(text, str):
        return False
    w = words(text[:200])
    return any(tuple(w[: len(c)]) == c for c in _CORRECTIONS_FOLDED)
