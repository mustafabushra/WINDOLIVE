"""Windolive's own pages, asked for by name: "افتح ويندو لايف", "وريني
ذاكرتي", "وش آخر المشاكل". The app is not a program it finds on the PC: its
own name opens its own window, never a folder or a program that sounds alike
(0.9.10 opened a folder called "لايف")."""

from __future__ import annotations

import re

from .text import fold

# The name as people say and as speech recognition writes it.
_NAME = r"(?:ويندو ?لايف|وندو ?لايف|ويندوز لايف|ويندولايف|windo ?live|window ?live|windows live|windolive)"
_ASK = r"(?:(?:افتح|افتحي|ورني|وريني|اعرض|اعرضي|اظهر|اظهري|شوف|ابي|ابغي|ابغا|عايز|بدي|وين|فين|روح|open|show|show me|see|go to) (?:لي |على |علي |ل|the |my )?)"
_APP = r"(?:(?:تطبيق|برنامج|نافذه|صفحه|شاشه|app|the app|window|page) )?"
_YOURS = r"(?: (?:حقتك|حقك|تبعك|بتاعتك|بتاعك|تبعتك|حق " + _NAME + r"|" + _NAME + r"))"
_PAGES = (
    (
        "memory",
        re.compile(
            rf"^{_ASK}?{_APP}(?:ذاكرتي|الذاكره|ذاكرتك|ذاكره {_NAME}|my memory|your memory|memory)$|"
            # 0.9.12: asked aloud, one fact was read out and no page opened.
            r"^(?:وش|ايش|ايه|شو|ماذا) (?:اللي |الي )?(?:تتذكر|تتذكره|تذكر|تعرف|تعرفه|حافظ|حافظه) (?:عني|مني)$|"
            r"^what do you (?:remember|know) about me$"
        ),
    ),
    (
        "problems",
        re.compile(
            rf"^{_ASK}?{_APP}(?:اخر )?(?:المشاكل|مشاكل {_NAME}|الاعطال|سجل الاعطال|سجل المشاكل|"
            r"(?:the )?(?:latest |last )?problems|(?:the )?fault log)$|"
            r"^(?:وش|ايش|ايه|شو) (?:اخر )?(?:المشاكل|الاعطال)$|^what went wrong$"
        ),
    ),
    (
        "settings",
        re.compile(
            rf"^{_ASK}{_APP}{_NAME}$|"
            rf"^{_ASK}?{_APP}(?:اعدادات|الاعدادات|اعداداتك|settings|the settings|your settings){_YOURS}$|"
            rf"^{_ASK}{_APP}(?:اعداداتك|your settings)$"
        ),
    ),
)
LABELS = {
    "settings": ("فتح إعدادات Windolive", "open Windolive's settings"),
    "memory": ("فتح ذاكرتي", "open My memory"),
    "problems": ("فتح آخر المشاكل", "open Latest problems"),
}


def _bare(text: str) -> str:
    return " ".join(fold(re.sub(r"[\"'“”«»،,.!؟?:]", " ", str(text))).split())


def page(text: str) -> str | None:
    """The page of the app this request opens: "settings", "memory" or
    "problems"; None when it asks for anything else."""
    if not isinstance(text, str) or len(text) > 80:
        return None
    said = _bare(text)
    return next((name for name, ask in _PAGES if ask.match(said)), None)


_NOW = r"(?: (?:الحين|الان|دحين|هلا|هلق|دلوقتي|عندك|عندي|لو سمحت|بالضبط|now|right now|please|exactly))*"
_TELL = r"(?:(?:طيب|ممكن|لو سمحت|hey|please|can you) )*(?:(?:قل لي|قولي|قول لي|عطني|اعطني|علمني|ابي اعرف|tell me|give me|show me) )?"
_CLOCK = {
    "time": re.compile(
        rf"^{_TELL}(?:(?:كم|وش|ايش|شو|ما|ما هي|قديش) (?:صارت )?(?:الساعه|الوقت){_NOW}|(?:الساعه|الوقت){_NOW} كم{_NOW}|"
        rf"(?:الساعه|الوقت) (?:الحين|الان|دحين|هلا|دلوقتي)|what time is it{_NOW}|what time it is{_NOW}|"
        rf"what(?: is|s) the (?:current )?time{_NOW}|the (?:current )?time{_NOW}|time now)$"
    ),
    "date": re.compile(
        rf"^{_TELL}(?:(?:كم|وش|ايش|شو|ما|ما هو) (?:هو )?(?:التاريخ|تاريخ)(?: اليوم)?{_NOW}|(?:التاريخ|تاريخ) اليوم(?: كم)?|"
        rf"(?:اليوم|النهارده) (?:كم|وش|ايش|ايه|اي يوم)(?: في الشهر)?|(?:وش|ايش|شو|اي) (?:يوم )?(?:اليوم|النهارده|يوم){_NOW}|"
        rf"what(?: is|s) (?:the |today s )?(?:date|day)(?: is it)?(?: today)?{_NOW}|what day is it(?: today)?{_NOW}|"
        rf"(?:the |today s )date(?: today)?)$"
    ),
}
_AND = re.compile(r" (?:and |و ?)(?=(?:ال)?(?:تاريخ|ساعه|وقت|the |time|date))")


def asks_clock(text: str) -> str | None:
    """ "time", "date" or "both" when all that is asked is the time or the
    date here and now: this computer's clock has the answer. None for a time
    in another place, of a meeting, or for a reminder."""
    if not isinstance(text, str) or len(text) > 80:
        return None
    said = _bare(text.replace("'", " ").replace("’", " ")).replace("what s ", "whats ")
    about = lambda t: next((k for k, ask in _CLOCK.items() if ask.match(t)), None)  # noqa: E731
    if one := about(said):
        return one
    first, both, second = (*_AND.split(said, maxsplit=1), "", "")[:3] if _AND.search(said) else (said, "", "")
    second = both or second
    if not second:
        return None
    other = "date" if "تاريخ" in second or "date" in second else "time"
    whole = second in (
        "التاريخ",
        "تاريخ اليوم",
        "التاريخ اليوم",
        "الساعه",
        "الوقت",
        "the date",
        "the time",
        "date",
        "time",
    )
    return "both" if whole and about(first) not in (None, other) else None
