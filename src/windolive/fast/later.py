"""A command with a time in it: "شغل البلوتوث وخليه دقيقتين ثم قفله", "اكتم
الصوت لمدة خمس دقايق", "سكر كروم بعد عشر دقايق".

Nothing here waits. The request is cut into what is done now and what is done
when the time has passed; the session keeps a timer for the second half. A
model asked to do this pressed on, waited one second, pressed off and said it
would switch off in two minutes (0.9.10): time is not something it can plan.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

from .numbers import _number
from .text import fold

MIN_S = 5
MAX_S = 12 * 3600

_UNITS = {
    **dict.fromkeys(("ثانيه", "ثواني", "ثوان", "second", "seconds", "sec", "secs"), 1),
    **dict.fromkeys(("دقيقه", "دقايق", "دقائق", "دقائق", "minute", "minutes", "min", "mins"), 60),
    **dict.fromkeys(("ساعه", "ساعات", "hour", "hours"), 3600),
}
_DUAL = {"ثانيتين": 2, "دقيقتين": 120, "ساعتين": 7200}
_PART = {"نص": 0.5, "نصف": 0.5, "ربع": 0.25, "half": 0.5, "quarter": 0.25}
_UNIT = "|".join(sorted(map(re.escape, _UNITS), key=len, reverse=True))
_TIME = rf"(?P<time>(?:{'|'.join(_DUAL)})|(?:[\w]+ ){{0,3}}?(?:{_UNIT})(?: و(?:نص|نصف|ربع))?|(?:an?|a half|half an?) (?:{_UNIT}))"
_THEN = r"(?:[،,;؛.]\s*|\s+)(?:ثم|وبعدين|بعدين|وبعدها|بعدها|وبعد كذا|وبعد كذه|and then|then|و)\s*"
_KEEP = (
    r"(?:[،,;؛.]\s*|\s+)و?(?:خليه|خليها|خله|خلها|اتركه|اتركها|يبقي|يظل|يكون|keep it|leave it)"
    r"(?: (?:شغال|شغاله|مفتوح|مفتوحه|كذا|كذه|كده|on|open|running|like that))?"
)
_FOR = r"\s+(?:لمده|مده|ل|for)\s*"
_SHAPES = tuple(
    re.compile(p)
    for p in (
        rf"^(?P<now>.+?){_KEEP}(?:{_FOR}|\s+){_TIME}{_THEN}(?P<then>.+)$",
        rf"^(?P<now>.+?){_FOR}{_TIME}{_THEN}(?P<then>.+)$",
        rf"^(?P<now>.+?){_KEEP}(?:{_FOR}|\s+){_TIME}$",
        rf"^(?P<now>.+?){_FOR}{_TIME}$",
        rf"^(?P<then>.+?)\s+(?:بعد|after|in)\s+{_TIME}$",
        rf"^(?:بعد|after|in)\s+{_TIME}[،,]?\s+(?P<then>.+)$",
    )
)
# "ثم قفله", "وبعدين رجعه": the first half, taken back.
_BACK = frozenset(
    "قفله قفلها اقفله اقفلها طفيه طفيها اطفيه اطفيها سكره سكرها رجعه رجعها ارجعه ارجعها شغله شغلها افتحه افتحها "
    "وقفه وقفها الغيه الغيها".split()
) | {"turn it off", "switch it off", "turn it back", "put it back", "undo it", "turn it on", "turn it back on"}


@dataclass(frozen=True)
class Timed:
    now: str  # done at once; "" when the whole request is for later
    seconds: int
    then: str  # done when the time has passed; "" = the first half, taken back
    said: str  # the time as the person said it


def seconds(said: str) -> int | None:
    """ "دقيقتين" -> 120, "خمس دقايق" -> 300, "ساعه ونص" -> 5400."""
    tokens = said.split()
    if not tokens:
        return None
    if tokens[0] in _DUAL and len(tokens) == 1:
        return _DUAL[tokens[0]] if MIN_S <= _DUAL[tokens[0]] <= MAX_S else None
    extra = 0.0
    if len(tokens) >= 2 and tokens[-1][:1] == "و" and tokens[-1][1:] in _PART:
        extra = _PART[tokens.pop()[1:]]
    unit = _UNITS.get(tokens[-1])
    if unit is None:
        return None
    count = tokens[:-1]
    if not count or count in (["a"], ["an"]):
        n = 1.0
    elif count in (["half", "an"], ["half", "a"], ["a", "half"]) or (len(count) == 1 and count[0] in _PART):
        n = _PART.get(count[-1], 0.5) if len(count) == 1 else 0.5
    elif len(count) == 1 and count[0].isdigit():
        n = float(count[0])
    elif (value := _number(count)) is not None:
        n = float(value)
    else:
        return None
    total = round((n + extra) * unit)
    return total if MIN_S <= total <= MAX_S else None


def split(text: str) -> Timed | None:
    """The two halves of a request with a time in it, None when it has none
    (or the time is not one that can be read for sure)."""
    if not isinstance(text, str) or not 6 <= len(text) <= 160 or any(c in text for c in '?؟"“”«»'):
        return None
    said = " ".join(fold(text).replace("٫", ".").split()).strip(" .،,!")
    for shape in _SHAPES:
        m = shape.match(said)
        if m is None:
            continue
        time = m.group("time").strip()
        # The lazy count may have taken words of the command: keep only the
        # longest tail that reads as a time.
        words = time.split()
        for at in range(len(words)):
            if (n := seconds(" ".join(words[at:]))) is not None:
                lead = " ".join(words[:at])
                parts = m.groupdict()
                now = (parts.get("now") or "").strip(" ،,")
                then = (parts.get("then") or "").strip(" ،,.")
                if lead:
                    if "now" in parts and parts.get("now") is not None and m.start("time") > m.start("now"):
                        now = f"{now} {lead}".strip() if not _keeps(m) else now
                    else:
                        then = f"{then} {lead}".strip()
                if then in _BACK or (not then and now):
                    then = ""
                if not now and not then:
                    return None
                return Timed(now, n, then, " ".join(words[at:]))
    return None


def _keeps(m: re.Match) -> bool:
    return bool(re.search(_KEEP, m.string[: m.start("time")]))


# What "for two minutes" ends with, where taking the command back is plain.
_OPPOSITE = {
    "window bluetooth_on": "window bluetooth_off",
    "window bluetooth_off": "window bluetooth_on",
    "window mute": "window unmute",
    "window unmute": "window mute",
    "window hide_icons": "window show_icons",
    "window show_icons": "window hide_icons",
}


def opposite(lines) -> tuple[str, ...] | None:
    """The lines that end what `lines` began, None when nothing does."""
    lines = tuple(lines)
    if len(lines) == 1 and lines[0] in _OPPOSITE:
        return (_OPPOSITE[lines[0]],)
    return None


def spoken(n: int, arabic: bool) -> str:
    """The time, to say back: "دقيقتين", "5 دقايق", "ساعة ونص"."""
    if not arabic:
        for size, one in ((3600, "hour"), (60, "minute"), (1, "second")):
            if n >= size and n % size == 0:
                k = n // size
                return f"{k} {one}{'' if k == 1 else 's'}"
        return f"{n // 60} min {n % 60} s"
    for size, one, two, many in (
        (3600, "ساعة", "ساعتين", "ساعات"),
        (60, "دقيقة", "دقيقتين", "دقايق"),
        (1, "ثانية", "ثانيتين", "ثواني"),
    ):
        if n >= size and n % size == 0:
            k = n // size
            return one if k == 1 else two if k == 2 else f"{k} {many if k <= 10 else one}"
    return f"{n // 60} دقيقة و{n % 60} ثانية"
