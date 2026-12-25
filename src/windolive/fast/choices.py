"""One real choice, asked once, answered in the user's own words.

The client refuses a line that fits several things and names them:
`choose_profile: Google Chrome: Work | Personal`, `choose_app: A | B`,
`choose_window: A | B`. The session asks the user which one, keeps the lines
that were left, and reads the next request as the answer when it is one:
"الثاني", "العمل", "the first one", "2". Said with "دايما" or "always", a
profile is remembered and never asked about again.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

from ..commands import parse_line, quote
from . import catalog
from .files import browser_search
from .matcher import clean, split
from .text import fold, is_arabic, near, stem

ANSWER_S = 120.0  # an answer this long after the question is a new request
SAID_NAMES = 4  # a longer list is not read out to its end
CODES = ("choose_app", "choose_profile", "choose_window")


def _f(words: str) -> frozenset[str]:
    return frozenset(fold(w) for w in words.split())


@dataclass(frozen=True)
class Choice:
    kind: str  # app | profile | window
    options: tuple[str, ...]
    line: str  # the line the client refused
    rest: tuple[str, ...]  # the lines after it
    browser: str = ""  # profile: the browser the client named
    text: str = ""  # the request that led here
    t: float = 0.0
    # Asked in the middle of a model's job: `rest` is not known, so after the
    # answer ran the request itself says whether anything is left.
    open_ended: bool = False


def parse(error: str, line: str, rest=(), text: str = "", t: float = 0.0) -> Choice | None:
    """The choice in a client's error, or None when it is another error."""
    code, _, tail = str(error).partition(":")
    code = code.strip()
    if code not in CODES:
        return None
    browser = ""
    if code == "choose_profile":
        browser, sep, names = tail.partition(": ")
        browser, tail = (browser.strip(), names) if sep else ("", tail)
    options = tuple(o.strip() for o in tail.split(" | ") if o.strip())
    if len(options) < 2:
        return None
    return Choice(code.removeprefix("choose_"), options, line, tuple(rest), browser, text, t)


def spoken(option: str) -> str:
    """A name as it is said: a profile can be named with a whole web address,
    which nobody wants read out."""
    short = re.split(r"https?://|www\.", option)[0].strip(" -|") or re.sub(r"^https?://(www\.)?", "", option)
    return short if len(short) <= 30 else short[:29].rstrip() + "…"


def question(c: Choice) -> str:
    """What the user is asked, in the language they used."""
    arabic = any(is_arabic(w) for w in split(c.text).written)
    # Eight profile names take a voice 17 seconds to read: the first ones are
    # said, and an answer may still be any of them (`answer`).
    said = c.options if len(c.options) <= SAID_NAMES + 1 else c.options[:SAID_NAMES]
    names = ("، " if arabic else ", ").join(f"{i}) {spoken(o)}" for i, o in enumerate(said, 1))
    if left := len(c.options) - len(said):
        names += f"، و{left} غيرها. قل الاسم أو الرقم." if arabic else f", and {left} more. Say the name or number."
    if arabic:
        what = {
            "profile": f"أي بروفايل تبغى في {c.browser or 'المتصفح'}؟",
            "app": "فيه أكثر من برنامج بهذا الاسم. أي واحد تبغى؟",
            "window": "فيه أكثر من نافذة. أي وحدة تقصد؟",
        }[c.kind]
    else:
        what = {
            "profile": f"Which {c.browser or 'browser'} profile do you want?",
            "app": "Several apps fit. Which one do you want?",
            "window": "Several windows fit. Which one do you mean?",
        }[c.kind]
    return f"{what} {names}"


_ORDINALS = {
    word: i
    for i, words in enumerate(
        (
            "1 واحد اول الاول اولى الاولى اولاني first one",
            "2 اثنين اتنين ثاني الثاني ثانيه الثانيه تاني التاني تانيه التانيه second two",
            "3 ثلاثه تلاته ثالث الثالث ثالثه الثالثه تالت التالت third three",
            "4 اربعه رابع الرابع رابعه الرابعه fourth four",
            "5 خمسه خامس الخامس خامسه fifth five",
            "6 سته سادس السادس sixth six",
            "7 سبعه سابع السابع seventh seven",
            "8 ثمانيه ثامن الثامن eighth eight",
        )
    )
    for word in _f(words)
}
_LAST = _f("اخر الاخير اخير الاخيره last")
_ALWAYS = _f("دايم دايما دائما دوم always everytime forever")
# "no" is English for "none": it is also how a wrong answer starts.
_CANCEL = _f("لا خلاص بطلت كنسل الغي الغ بلاش ولا cancel nevermind no none nothing")
_FILLER = _f(
    "افتح افتحلي ابي ابغى اختار اختر خذ خلي خليه حط استخدم رقم بروفايل البروفايل بروفيل حساب برنامج نافذه "
    "النافذه على علي في ب حق حقي هو هي هذا هذي اسمه open use choose pick the number profile account window app "
    "called named one please واحد وحده الي اللي من كل مره وقت every time this that my من الان وطالع"
)


def is_cancel(text: str) -> bool:
    words = split(text).folded
    return bool(words) and len(words) <= 3 and words[0] in _CANCEL


def wants_always(text: str) -> bool:
    words = split(text).folded
    pairs = list(zip(words, words[1:], strict=False))
    every = {(fold("كل"), fold("مره")), (fold("كل"), fold("وقت")), ("every", "time"), ("each", "time")}
    return any(w in _ALWAYS for w in words) or any(p in every for p in pairs)


_ALL = _f("كلها كلهم كلهن كل الكل جميعها جميعهم جميع الجميع all everything every")
_BOTH = _f("كلتاهما ثنتينهم الثنتين ثنتينها اثنينهم الاثنين both")
_WINDOWS = _f("نافذه النافذه نوافذ النوافذ شباك الشبابيك شبابيك window windows the of them it")


def _without_verb(c: Choice, words: list[str]) -> list[str]:
    """ "أغلق نافذة الطقس" answers "which window shall I close?": its verb
    says again what the question is about. Any other verb is a new request."""
    from .plan import action_of

    line = parse_line(c.line)
    about = line.args.get("action") if c.kind == "window" and getattr(line, "verb", "") == "window" else None
    if not about or len(words) < 2:
        return words
    verb = words[0].removeprefix("و")
    forms = (verb, *(verb.removesuffix(e) for e in ("هم", "ها", "ه")))
    return words[1:] if any(action_of(v) == about for v in forms) else words


def wants_all(c: Choice, text: str) -> bool:
    """ "أغلقها كلها", to "which window shall I close?"."""
    line = parse_line(c.line)
    if c.kind != "window" or getattr(line, "verb", "") != "window" or line.args.get("action") != "close":
        return False
    if len(text) > 120 or "?" in text or "؟" in text:
        return False
    words = _without_verb(c, clean(text).folded)
    every = _ALL | _BOTH if len(c.options) == 2 else _ALL
    return bool(set(words) & every) and set(words) <= every | _WINDOWS | _FILLER


def answer(c: Choice, text: str) -> str | None:
    """The option `text` picks: one of `c.options`, or the name as said when
    it may be one written in another alphabet ("مصطفى" for "mustafa"), which
    the client matches by sound. None: this is not an answer."""
    if len(text) > 120 or "\n" in text.strip() or "?" in text or "؟" in text:
        return None
    w = clean(text)
    words = _without_verb(c, [f for f in w.folded if f not in _ALWAYS])
    if not words or len(words) > 7:
        return None
    if [f for f in words if f != "اي"] in (["واحد"], ["وحده"]) and "اي" in words or words in (["any"], ["any", "one"]):
        return c.options[0]  # "أي واحد": whichever
    # A name first: "Profile 2" may be an option of its own.
    said = " ".join(words)
    folded = [" ".join(split(o).folded) for o in c.options]
    exact = [i for i, o in enumerate(folded) if o == said]
    if not exact:
        short = [" ".join(split(spoken(o)).folded) for o in c.options]
        exact = [i for i, o in enumerate(short) if o == said]
    if len(exact) == 1:
        return c.options[exact[0]]
    ordinals = {_ORDINALS[f] for f in words if f in _ORDINALS and f != "one"}
    if len(words) == 1 and words[0] == "one":
        ordinals = {0}
    last = any(f in _LAST for f in words)
    core = [f for f in words if f not in _FILLER and f not in _ORDINALS and f not in _LAST]
    if not core and (last or len(ordinals) == 1):
        i = len(c.options) - 1 if last else ordinals.pop()
        return c.options[i] if i < len(c.options) else None
    if not core:
        return None
    # Every word said is a word of exactly one option.
    fits = [
        i
        for i, o in enumerate(folded)
        if all(any(stem(x) == stem(y) or near(stem(x), stem(y)) for y in o.split()) for x in core)
    ]
    if len(fits) == 1:
        return c.options[fits[0]]
    if fits or len(core) > 3:
        return None
    from .plan import JOB_VERBS, NOT_APPS

    first = w.folded[0]
    if first in JOB_VERBS and first not in _FILLER or any(f in catalog.SEARCH_VERBS for f in core):
        return None  # a new request
    if any(stem(f) in NOT_APPS or f in catalog.NEGATIONS or f in catalog.QUESTIONS for f in core):
        return None
    latin = any(not is_arabic(ch) and ch.isalpha() for o in c.options for ch in o)
    if not (latin and any(is_arabic(f) for f in core)) and c.kind != "profile":
        return None
    keep = set(core)
    return " ".join(x for x, f in zip(w.written, w.folded, strict=True) if f in keep)


def asked_about(c: Choice) -> str:
    """The name the question is about: the program that was asked for, or
    the browser whose profile it is. "" for a window."""
    p = parse_line(c.line)
    if c.kind == "window" or p is None or getattr(p, "verb", "") != "open":
        return ""
    text = str(p.args["text"])
    if c.kind == "profile":
        found = browser_search(text)
        return c.browser or (found[0] if found else text).partition(" profile ")[0]
    return text


def line_for(c: Choice, option: str) -> str:
    """The refused line again, with the option named exactly."""
    p = parse_line(c.line)
    if c.kind == "profile":
        text = str(p.args["text"])
        found = browser_search(text)
        browser = c.browser or (found[0] if found else text).partition(" profile ")[0]
        tail = f" search {found[1]}" if found else ""
        return f"open {quote(f'{browser} profile {option}{tail}')}"
    if c.kind == "window" and p is not None and getattr(p, "verb", "") == "window":
        return f"window {p.args['action']} {quote(option)}"
    return f"open {quote(option)}"


def browser_key(line: str) -> str | None:
    """`open "Chrome profile ?"` -> "chrome": the browser a saved profile is
    for; None for any other line."""
    p = parse_line(line)
    if p is None or getattr(p, "verb", "") != "open":
        return None
    name, sep, rest = str(p.args["text"]).rpartition(" profile ")
    return re.sub(r"^(google|microsoft)\s+", "", name.strip().lower()) if sep and rest.strip() == "?" else None


def with_saved(lines, prefs: dict[str, str]) -> tuple[str, ...]:
    """The lines with the user's saved profile where a line would ask."""
    out = []
    for line in lines:
        p = parse_line(line)
        found = browser_search(str(p.args["text"])) if getattr(p, "verb", "") == "open" else None
        if found and " profile " not in found[0] and (saved := prefs.get(found[0].lower())):
            out.append(f"open {quote(f'{found[0]} profile {saved} search {found[1]}')}")
            continue
        key = browser_key(line)
        saved = prefs.get(key) if key else None
        if saved:
            browser = parse_line(line).args["text"].removesuffix(" profile ?")
            line = f"open {quote(f'{browser} profile {saved}')}"
        out.append(line)
    return tuple(out)


_ASK_AGAIN = _f("اسالني اسال اسالنى ask")


def is_ask_again(text: str) -> bool:
    """ "اسألني عن البروفايل كل مرة", "ask me which profile": forget the saved one."""
    words = split(text).folded
    return (
        1 < len(words) <= 9
        and any(w in _ASK_AGAIN for w in words[:3])
        and any(stem(w) in ("بروفايل", "بروفيل", "profile", "profiles") for w in words)
    )
