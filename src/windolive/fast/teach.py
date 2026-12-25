"""Teaching by saying it: "إذا قلت الشغل افتح التنزيلات", "when I say work
open Chrome". The phrase is kept with what it means, in the user's words, and
from then on saying it is saying that. What it means runs like any request:
a fast command, or the planner; the safety gate sees the real words.
"""

from __future__ import annotations

import re

from . import catalog
from .plan import JOB_VERBS, _pronoun
from .text import fold

MAX_PHRASE_WORDS = 6
MAX_MEANING = 300

# "شوف الآن لما أقول لك ...", "طيب اسمع، إذا قلت ...": how a lesson begins.
_LEAD = re.compile(
    r"^\s*(?:(?:شوف|شوفي|شف|اسمع|اسمعي|طيب|تمام|اوكي|أوكي|الحين|الآن|الان|هلا|هلأ|دحين|بعلمك|أعلمك|اعلمك|خليني أعلمك|"
    r"خليني اعلمك|ركز|انتبه|خلاص|يا?|شي|شيء|معي|معاي|ok|okay|now|look|listen|so|hey|let me teach you)\s*[:،,.]?\s+)+",
    re.I,
)
_START = re.compile(
    r"^\s*(?:(?:تعل[ّ]?م|احفظ|تذكر|learn|remember)\s*[:،,]?\s*(?:إن[ّ]?ه?|ان|that)?\s*)?"
    r"(?:و?(?:إذا|اذا|لما|لمن|لو|كل ?ما|عندما)\s+(?:ا?قلت|أ?قول|اقول|أقول)(?:\s*لك)?|when(?:ever)?\s+i\s+say|if\s+i\s+say)\s*[:،,]?\s*",
    re.I,
)
_QUOTED = re.compile(r"^[\"'“”«»‘’](.+?)[\"'“”«»‘’]\s*[:،,]?\s*(.+)$", re.S)
_MEANS = re.compile(
    r"\s*[:،,]?\s+(?:يعني|معناها|معناه|قصدي|اقصد|أقصد|ابغاك|أبغاك|ابيك|أبيك|ابغى|then|it\s+means|i\s+mean|you\s+should|do)\s+",
    re.I,
)
_DROP = re.compile(
    r"^(?:يعني|معناها|معناه|قصدي|اقصد|أقصد|ابغاك|أبغاك|ابيك|أبيك|then|means|it\s+means|i\s+mean|you\s+should)\s+", re.I
)
_VERB = JOB_VERBS | frozenset(fold(w) for w in catalog.ACTION_STEMS)


def _is_verb(word: str) -> bool:
    f = fold(word).strip("،,:.")
    if f in _VERB or _pronoun(f) in _VERB:
        return True
    # "تفتح", "ابغاك تسكر": the you-form of an action.
    return len(f) >= 4 and f[0] == "ت" and (f[1:] in _VERB or "ا" + f[1:] in _VERB)


def parse(text: str) -> tuple[str, str] | None:
    """(phrase, meaning) when `text` teaches one, else None."""
    if not isinstance(text, str) or len(text) > 500 or "\n" in text.strip() or "?" in text or "؟" in text:
        return None
    text = _LEAD.sub("", text)
    m = _START.match(text)
    if not m:
        return None
    rest = text[m.end() :].strip()
    if q := _QUOTED.match(rest):
        phrase, meaning = q[1], q[2]
    elif (cut := _MEANS.search(rest)) and cut.start() > 0:
        phrase, meaning = rest[: cut.start()], rest[cut.end() :]
    elif len(cut2 := re.split(r"\s*[،,:]\s*", rest, maxsplit=1)) == 2:
        phrase, meaning = cut2
    else:
        # "إذا قلت الشغل افتح التنزيلات": the meaning starts at its verb,
        # never at the first word (that one is the phrase).
        words = rest.split()
        at = next((i for i, w in enumerate(words) if i and _is_verb(w)), None)
        if at is None:
            return None
        phrase, meaning = " ".join(words[:at]), " ".join(words[at:])
    phrase = phrase.strip(" \"'“”«»،,:.")
    meaning = _DROP.sub("", meaning.strip()).strip(" \"'“”«»،,:.")
    if not phrase or not meaning or len(phrase.split()) > MAX_PHRASE_WORDS or len(meaning) > MAX_MEANING:
        return None
    return phrase, meaning


def looks(text: str) -> bool:
    """Does `text` begin as a lesson ("when I say ...")? One that `parse` does
    not read was not saved, and nobody may say it was."""
    return isinstance(text, str) and bool(_START.match(_LEAD.sub("", text)))


# "وضع التعليم", "بعلمك كيف أسوي التقرير", "watch me do the report": the user
# will do the job while the app watches.
_WATCH = re.compile(
    r"^(?:(?:شغل|شغلي|افتح|افتحي|ابدا|فعل|ادخل|روح|start|open|turn on|enter)\s+(?:على |في |the )?)?"
    r"(?:(?:وضع|نمط|مود)\s+(?:ال)?(?:تعليم|تعلم|تدريب)|(?:teach|teaching|learning)\s+mode)"
    r"(?:\s+(?:على|حق|ل|لـ|for)?\s*(?P<a>.+))?$"
    r"|^(?:(?:ابي|ابغى|ابغا|بدي|عايز|حاب|اريد|خليني)\s+)?(?:بعلمك|اعلمك|حعلمك|هعلمك|راح اعلمك|راقبني|شوفني|تعلم مني|"
    r"let me show you|let me teach you|watch me|i will teach you|i ll teach you)"
    r"(?:\s+(?:كيف|طريقه|على|اني|وانا|انا|مهمه|شلون|ازاي|how to|how i|do|how))*(?:\s+(?P<b>.+))?$"
)
MAX_NAME = 60

# "وش تعلمت مني؟", "وش علمتك؟", "what did you learn?"
_ASKS = re.compile(
    r"^(?:(?:وش|ايش|شو|ايه|شنو|ما)\s+(?:اللي |الي |هي |هو )?(?:ال)?(?:تعلمت|تعلمتي|تعلمته|تعلمتيه|علمتك|علمتك اياه|اوامر اللي علمتك|"
    r"اشياء اللي علمتك|اشياء اللي تعلمتها)(?:\s+(?:مني|عني|اليوم|الى الان|لين الحين|الحين|اياه))*"
    r"|(?:وريني|ورني|اعرض)\s+(?:لي )?(?:وش|ايش|اللي|الي|ايه)\s+(?:تعلمت\w*|علمتك\w*)(?:\s+مني)?"
    r"|what (?:did you learn|have you learned|did i teach you)(?: from me)?)$"
)
# "انسى أمر الشغل", "انسى اللي علمتك عن الشغل", "forget the phrase work"
_FORGETS = re.compile(
    r"^(?:انسى|انسي|انس|احذف|امسح|شيل|forget|delete)\s+(?:(?:ال)?(?:امر|جمله|عباره|كلمه|درس)|(?:اللي|الي|ما) (?:تعلمته|تعلمتيه|تعلمت|علمتك|"
    r"علمتك اياه)(?: (?:عن|على|في))?|(?:the )?(?:phrase|lesson|command)|what i taught you(?: about)?)(?:\s+(?P<what>.+))?$"
)


_PAGE = re.compile(
    r"^(?:(?:افتح|افتحي|ورني|وريني|اعرض|اعرضي|اظهر|شوف|ابي|ابغي|ابغا|عايز|بدي|وين|فين) (?:لي )?)?"
    r"(?:صفحه )?(?:دروسي|الدروس (?:اللي|الي) علمتك(?: اياها)?)$|"
    r"^(?:(?:open|show|show me|see) )?(?:my lessons|the lessons i taught you)$"
)


def opens_page(text: str) -> bool:
    """ "وريني دروسي": the app's page of what the user taught."""
    return isinstance(text, str) and len(text) <= 80 and bool(_PAGE.match(_bare(text)))


def _bare(text: str) -> str:
    return " ".join(fold(re.sub(r"[\"'“”«»،,.!؟?:]", " ", str(text))).split())


def asks_what(text: str) -> bool:
    return bool(_ASKS.match(_bare(text)))


def forgets(text: str) -> str | None:
    """The phrase to forget ("" when none was said), else None."""
    m = _FORGETS.match(_bare(text))
    return None if m is None else (m["what"] or "").strip()


def watch(text: str) -> str | None:
    """The job's name ("" when none was said) when `text` asks for teach mode."""
    if not isinstance(text, str) or len(text) > 160 or "\n" in text.strip() or looks(text):
        return None
    said = " ".join(text.replace('"', " ").split()).strip(" .،,!؟?")
    folded = fold(re.sub(r"[،,.!؟?:]", " ", said))
    folded = " ".join(folded.split())
    m = _WATCH.match(folded)
    if not m:
        return None
    name = (m["a"] or m["b"] or "").split()
    if not name:
        return ""
    # The name as it was said, not as it was folded.
    kept = " ".join(said.split()[-len(name) :]) if len(said.split()) >= len(name) else " ".join(name)
    return "" if fold(kept) in ("شي", "شيء", "حاجه", "something") else kept[:MAX_NAME]
