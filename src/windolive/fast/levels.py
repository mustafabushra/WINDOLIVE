"""The sound or the screen's brightness at a level the user says: "خلي الصوت
50", "ارفع السطوع إلى 80", "زود الصوت 10%", "volume to thirty".

One line does it, `window volume "50"`: Windows sets the level itself and it
is read back. Every word of the request has to be understood, or it is None
and the planner's: "وطي صوت كروم 20" is about one app, not the PC.
"""

from __future__ import annotations

import re

from .numbers import _VALUES, _number
from .text import is_arabic, words


def _f(text: str) -> frozenset[str]:
    return frozenset(words(text))


_SOUND = _f("صوت الصوت فوليوم الفوليوم volume sound")
_BRIGHT = _f("سطوع السطوع اضاءة الاضاءة برايتنس البرايتنس brightness")
_SET = _f("خلي خل خله حط حطي حطلي ضع اضبط ضبط اظبط ظبط سوي اعمل عدل غير set put make change turn adjust")
_UP = _f("ارفع علي عل زود زيد كبر raise increase")
_DOWN = _f("نزل وطي اخفض خفض خفف قلل قصر نقص انقص هدي صغر lower decrease reduce")
# "زود الصوت 10" adds ten; "ارفع الصوت 80" goes to eighty (the client, which
# knows the level, has the last word: raising never lowers).
_BY_VERBS = _f("زود زيد نقص انقص increase decrease reduce")
_TO = _f("ل الى إلى الي لي على عند حتى لحد to at")
_BY = _f("ب بنسبة بمقدار by")
_FILLER = _f(
    "مستوى درجة الدرجة level the my جهاز الجهاز كمبيوتر الكمبيوتر لابتوب اللابتوب لين يبقى يكون يصير master system"
)
_SCREEN = _f("شاشة الشاشة screen")
_PERCENT = _f("بالمية بالمئة بالمائة بالميه المية المئة المائة percent cent per في")
_HALF = _f("نص النص نصف النصف للنص لنص half halfway")
_MOST = {
    tuple(words(p))
    for p in (
        "الاخر", "لاخر", "للاخر", "الاخير", "اخر شي", "اعلى شي", "اعلى حد", "اعلى درجة", "اعلى مستوى", "اقصى", "اقصى شي",
        "اقصى حد", "اقصى درجة", "كامل", "فل", "ماكس", "max", "maximum", "full", "the max", "the maximum",
    )
}  # fmt: skip
NAMES = {"volume": ("الصوت", "volume"), "brightness": ("السطوع", "brightness")}


# What names a setting of the PC, or complains about it: a model may change it
# only then. "إعدادات سطح المكتب" also made the screen brighter (0.9.18).
_NAMES_IT = {
    "sound": _SOUND
    | _f(
        "اكتم اكتمي اكتمه كتم اسكت سكت سكته اسمع اسمعه نسمع سماعه السماعه سماعات السماعات سبيكر السبيكر مزعج هدوء هادي "
        "عالي واطي صامت الصامت mute unmute muted silent silence louder quieter loud quiet hear speaker speakers headphones audio"
    ),
    "brightness": _BRIGHT
    | _f(
        "مظلمه ظلام مظلم معتمه عتمه نور النور انور اظلم غامقه غامق فاتحه ساطعه عيوني عيني bright brighter dim dimmer dark darker"
    ),
    "bluetooth": _f("بلوتوث البلوتوث للبلوتوث سماعه السماعه سماعات السماعات bluetooth headphones headset"),
    "wifi": _f(
        "واي فاي وايفاي الوايفاي الواي للواي نت النت انترنت الانترنت للانترنت شبكه الشبكه اتصل اتصال الاتصال wifi wi fi "
        "internet network online offline"
    ),
    "airplane": _f("طيران الطيران airplane flight aeroplane"),
}
_KEYS = {"volumeup": "sound", "volumedown": "sound", "mute": "sound"}
_ACTIONS = {
    "volume": "sound", "mute": "sound", "unmute": "sound",
    "brightness": "brightness", "brighter": "brightness", "dimmer": "brightness",
    "bluetooth_on": "bluetooth", "bluetooth_off": "bluetooth",
}  # fmt: skip
_SWITCHES = (
    ("bluetooth", re.compile(r"^\W*(?:bluetooth|البلوتوث|بلوتوث)\b", re.I)),
    ("wifi", re.compile(r"^\W*(?:wi-?\s?fi|wlan|واي[\s-]?فاي|الواي[\s-]?فاي)\b", re.I)),
    ("airplane", re.compile(r"^\W*(?:airplane|aeroplane|flight) mode\b|^\W*(?:وضع )?الطيران\b", re.I)),
)


def changes(action: str = "", keys=(), switch: str = "") -> str | None:
    """The setting of the PC that a `window` action, a key or the press of a
    switch with this name changes; None: it changes none."""
    if action:
        return _ACTIONS.get(action)
    if keys:
        return next((_KEYS[k] for k in keys if k in _KEYS), None)
    return next((what for what, name in _SWITCHES if name.search(switch)), None)


def names(folded: list[str], what: str) -> bool:
    """Do these words name that setting? A few words that only say up or down
    ("وطيه شوي") are about the sound or the brightness set just before."""
    said = {t for w in folded for t in (w, w.removeprefix("و") if len(w) > 3 else w)}
    if said & _NAMES_IT[what]:
        return True
    return what in ("sound", "brightness") and len(folded) <= 4 and _verb(folded[0] if folded else "") in _UP | _DOWN


def _spoken(token: str) -> str:
    """ "ل50", "لخمسين", "للخمسين", "بخمسين" -> the number's own word."""
    for p in ("لل", "ل", "ب"):
        rest = token.removeprefix(p)
        if rest != token and token not in _VALUES and (rest in _VALUES or rest.isdigit() or rest == "صفر"):
            return rest
    return token


def _verb(token: str) -> str | None:
    """The verb of "خليه", "نزلها", "ارفعي": without its ending."""
    for t in (token, *(token.removesuffix(e) for e in ("ها", "لي", "ه", "ي") if is_arabic(token))):
        if t in _SET or t in _UP or t in _DOWN:
            return t
    return None


def level(folded: list[str], about: str | None = None) -> tuple[str, str] | None:
    """(what, level) as `window` takes them: ("volume", "50"). `about`: what
    "خليه 50" is about when the request does not say it."""
    if not 2 <= len(folded) <= 10:
        return None
    verb, tokens = _verb(folded[0]), list(folded)
    if verb is not None:
        tokens = tokens[1:]
    way = "up" if verb in _UP else "down" if verb in _DOWN else ""
    by = verb in _BY_VERBS
    what, to, rest = None, False, []
    for t in tokens:
        kind = "volume" if t in _SOUND else "brightness" if t in _BRIGHT else None
        if kind is not None:
            if what not in (None, kind):
                return None
            what = kind
        elif t in _TO:
            to = True
        elif t in _BY:
            by = True
        elif t in ("up", "down") and verb in (None, "turn"):
            way = t
        elif t in _FILLER or t in _SCREEN:
            if t in _SCREEN and what == "volume":
                return None
        elif t.startswith("ب") and _spoken(t) != t and way:
            by = True
            rest.append(_spoken(t))
        else:
            to = to or (t.startswith("ل") and _spoken(t) != t)  # "ل80", "لعشرين"
            rest.append(_spoken(t))
    if what is None:
        # "it" only, never "ارفع 5" out of nowhere.
        if about is None or verb is None or not (folded[0] != verb or "it" in rest):
            return None
        what, rest = about, [t for t in rest if t != "it"]
    n = _amount(rest)
    if n is None:
        return None
    if to or not way:
        return what, str(n)
    if by:
        return what, f"{'+' if way == 'up' else '-'}{n}"
    return what, f"{way} {n}"


def _amount(rest: list[str]) -> int | None:
    if tuple(rest) in _MOST:
        return 100
    while len(rest) > 1 and rest[-1] in _PERCENT:
        rest = rest[:-1]
    if len(rest) == 1 and rest[0] in _HALF:
        return 50
    if rest in (["صفر"], ["zero"], ["0"]):
        return 0
    n = _number(rest) if rest else None
    return n if n is not None and 0 <= n <= 100 else None


def about_word(word: str) -> bool:
    return word in _SOUND or word in _BRIGHT


def label(what: str, said: str) -> str:
    name = NAMES[what][0]
    if said.startswith(("+", "-")):
        return f"{'رفع' if said[0] == '+' else 'خفض'} {name} {said[1:]}%"
    if said == "back":
        return f"إرجاع {name} زي ما كان"
    way, _, n = said.rpartition(" ")
    if way:
        return f"{'رفع' if way == 'up' else 'خفض'} {name} {n}%"
    return f"ضبط {name} على {n}%"


def about(lines) -> str | None:
    """What the last command's lines set: "volume", "brightness" or None."""
    for line in reversed(tuple(lines)):
        if line.startswith(("press volume", "window volume", "window mute", "window unmute")):
            return "volume"
        if line.startswith(("window bright", "window dimmer")):
            return "brightness"
    return None


__all__ = ["about", "about_word", "label", "level"]
