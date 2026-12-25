"""Match a request to one built-in fast command, or to none.

The rule is "never the wrong thing": a request runs fast only when it can
mean one command and nothing else. Anything else returns None and the
planner (the model that looks at the screen) takes it, exactly as before.

How a request is read (all on this computer, in microseconds):

1. Fold the spelling (text.py) and drop politeness and wake words
   ("لو سمحت", "ممكن", "please", "يا ويندولايف").
2. Guards: a question, a negation, a second job ("وابحث", "ثم", "and"),
   a condition or a time ("لو", "بعد", "when") -> None.
3. Fixed actions: every word must be a word of that action's examples (or
   one letter off, for long words), at least one must be an action word
   (not just "افتح" or "show"), and the request must be close to one
   example as a whole (score >= MIN_SCORE). Two actions that fit about
   as well (within MARGIN) -> None: "الصوت" alone could be up, down or mute.
4. Open: an open verb (or nothing) + a known app or site name.
5. Search: a search verb + words, optionally "في يوتيوب" / "on YouTube".

Browser keys (back, reload, new tab...) match only when a browser is the
app input goes to.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field, replace
from functools import lru_cache
from urllib.parse import quote, quote_plus

from . import catalog
from .buttons import PRESS
from .text import fold, is_arabic, near, stem

MIN_SCORE = 0.6
KEYS_SCORE = 0.9  # same action words as an example, said with another verb
MARGIN = 0.2
MAX_WORDS = 12  # a longer request is a task, not one key
MAX_CHARS = 300
MAX_QUERY_CHARS = 120


@dataclass(frozen=True)
class Match:
    """A fast command: what it is, the lines that do it, and why."""

    kind: str  # action | open | search | learned
    id: str  # action id, app label, site label, or the learned phrase
    label: str  # for the user: "رفع الصوت", "فتح يوتيوب"
    lines: tuple[str, ...] = ()
    scroll: int = 0  # notches (instant scroll), when lines is empty
    score: float = 1.0
    key: str = ""  # the request's phrase key (learned.py)
    site_named: bool = True  # search: the request named the website ("في يوتيوب", "google ...")


@dataclass
class Words:
    """A request as aligned word lists: folded (for matching) and as written
    (for a search query)."""

    folded: list[str] = field(default_factory=list)
    written: list[str] = field(default_factory=list)
    spans: list[tuple[int, int]] = field(default_factory=list)  # in `text`
    text: str = ""  # the request without harakat (what spans index)

    def drop(self, keep) -> Words:
        out = Words(text=self.text)
        for f, w, sp in zip(self.folded, self.written, self.spans, strict=True):
            if keep(f):
                out.folded.append(f)
                out.written.append(w)
                out.spans.append(sp)
        return out

    def take(self, start: int, end: int) -> Words:
        return Words(self.folded[start:end], self.written[start:end], self.spans[start:end], self.text)

    def source(self, start: int, end: int) -> str:
        """The request as written from word `start` to word `end` (exclusive),
        with the signs between and right after them ("c++", "weather & news")."""
        if start >= end:
            return ""
        out = []
        for k in range(start, end):
            a, b = self.spans[k]
            if k + 1 < end:
                nxt = self.spans[k + 1][0]
                # The signs between two words stay ("weather & news"); a word
                # dropped between them ("قطط لو سمحت سود") leaves one space.
                out.append(self.text[a:nxt] if not _WORD.search(self.text[b:nxt]) else self.text[a:b] + " ")
            else:
                while b < len(self.text) and not self.text[b].isspace() and self.text[b] not in ".,!?؟،؛:":
                    b += 1  # signs right after the last word ("c++")
                out.append(self.text[a:b])
        return without_open_mark("".join(out).strip())

    def __len__(self) -> int:
        return len(self.folded)


_DIACRITICS = re.compile(r"[\u0610-\u061a\u064b-\u065f\u0670\u06d6-\u06ed\u0640]")
_APOSTROPHE = re.compile(r"(?<=\w)['’](?=\w)")
_PLUS_PLUS = re.compile(r"(?i)\b(notepad|نوت ?باد|مفكر[ةه])\s*\+\+")
_WORD = re.compile(r"[^\W_]+")


# A closing quotation mark, and the one that opens it.
_MARKS = {"»": "«", "”": "“", "’": "‘", '"': '"', "'": "'"}


def without_open_mark(said: str) -> str:
    """`said` without a closing mark whose opening one was left outside: a
    name cut out of "باسم «تجربة»" starts at its first letter. A pair inside
    the name stays ("خطة «العمل»")."""
    while said and (first := _MARKS.get(said[-1])) is not None:
        body = said[:-1]
        paired = body.count(first) % 2 if first == said[-1] else body.count(first) > body.count(said[-1])
        if paired:
            break
        said = body.rstrip()
    return said


def split(text: str) -> Words:
    import unicodedata

    clean = _APOSTROPHE.sub("", _DIACRITICS.sub("", unicodedata.normalize("NFKC", text)))
    clean = _PLUS_PLUS.sub(r"\1plus", clean)  # another program than Notepad
    out = Words(text=clean)
    for m in _WORD.finditer(clean):
        out.written.append(m.group())
        out.folded.append(fold(m.group()))
        out.spans.append(m.span())
    return out


@lru_cache(maxsize=1)
def _polite_phrases() -> tuple[tuple[str, ...], ...]:
    phrases = {tuple(split(p).folded) for p in catalog.POLITE_PHRASES}
    return tuple(sorted(phrases, key=len, reverse=True))


@lru_cache(maxsize=1)
def _again_phrases() -> tuple[tuple[str, ...], ...]:
    return tuple(tuple(split(p).folded) for p in catalog.AGAIN_PHRASES)


def _drop_phrases(w: Words, phrases) -> Words:
    out = Words(text=w.text)
    i = 0
    while i < len(w):
        for p in phrases:
            if tuple(w.folded[i : i + len(p)]) == p:
                i += len(p)
                break
        else:
            out.folded.append(w.folded[i])
            out.written.append(w.written[i])
            out.spans.append(w.spans[i])
            i += 1
    return out


_DO = frozenset(("قم", "قومي", "قوم", "قوموا", "تقوم"))
_NOUNS = {
    fold(noun): verb
    for verb, nouns in {
        "افتح": "فتح",
        "سكر": "اغلاق اقفال غلق قفل تسكير",
        "صغر": "تصغير",
        "كبر": "تكبير",
        "ارفع": "رفع زيادة",
        "وطي": "خفض تخفيض",
        "شغل": "تشغيل",
        "وقف": "ايقاف",
        "اضبط": "ضبط تعديل",
        "اكتم": "كتم",
        "اظهر": "اظهار عرض",
        "اخفي": "اخفاء",
        "ابحث": "البحث بحث",
        "خذ": "اخذ التقاط",
        "رتب": "ترتيب فرز",
        "انشئ": "انشاء",
        "سجل": "تسجيل",
        "انقل": "نقل",
        "انسخ": "نسخ",
        "احفظ": "حفظ",
    }.items()
    for noun in nouns.split()
}


def _plain_verbs(w: Words) -> Words:
    """ "قم بإغلاق المفكرة" is "سكر المفكرة", and "افتتح" is "افتح": the way
    a voice model writes a request down."""
    out = Words(text=w.text)
    i = 0
    while i < len(w):
        word, written, span = w.folded[i], w.written[i], w.spans[i]
        if word in _DO and i + 1 < len(w):
            noun = w.folded[i + 1]
            verb = _NOUNS.get(noun) or (_NOUNS.get(noun[1:]) if noun.startswith("ب") else None)
            if verb:
                word, written, span = fold(verb), verb, w.spans[i + 1]
                i += 1
        elif word in ("افتتح", "افتتحي", "افتتحلي"):
            word = written = "افتح"
        out.folded.append(word)
        out.written.append(written)
        out.spans.append(span)
        i += 1
    return out


def clean(text: str) -> Words:
    """The request without politeness and wake words."""
    w = _plain_verbs(_drop_phrases(split(text), _polite_phrases()))
    w = w.drop(lambda f: f not in catalog.POLITE_WORDS)
    for again in _again_phrases():
        n = len(w) - len(again)
        if n >= 2 and tuple(w.folded[n:]) == again:
            return Words(w.folded[:n], w.written[:n], w.spans[:n], w.text)
    return w


def _second_job(word: str) -> bool:
    """ "وافتح", "وابحث", "وارسله", "وقل": a second job joined with و."""
    if word[:1] == "و" and word[1:] in catalog.TELL:
        return True
    if len(word) < 4 or not word.startswith("و"):
        return False
    rest = word[1:]
    return any(rest.startswith(s) for s in catalog.ACTION_STEMS)


_ASKS = frozenset(map(fold, ("ممكن", "تقدر", "تقدري", "بتقدر", "فيك", "فيكي", "يمكنك")))


def _polite_question(raw: str) -> bool:
    """ "ممكن تفتح التنزيلات؟", "can you open Downloads?": speech is written
    with a question mark, and it is a request all the same. The rest must
    still be one exact command, so a real question stays one."""
    body = raw.strip()
    words = split(body).folded
    while words and words[0] in catalog.POLITE_WORDS | {fold("الحين"), fold("طيب")} and words[0] not in _ASKS:
        words = words[1:]  # "الحين ممكن تسجل الشاشة؟"
    first = words[:2]
    asks = bool(first) and (first[0] in _ASKS or first in (["can", "you"], ["could", "you"], ["would", "you"]))
    return asks and not any(q in body.rstrip("?؟ ") for q in "?؟")


def guarded(raw: str, w: Words) -> str | None:
    """Why this request is not one fast command, or None when it may be."""
    if ("?" in raw or "؟" in raw) and not _polite_question(raw):
        return "question"
    if not w.folded:
        return "empty"
    if len(w) > MAX_WORDS:
        return "long"
    for i, f in enumerate(w.folded):
        if f == "after" and w.folded[i + 1 : i + 2] == ["effects"]:
            continue  # Adobe After Effects
        if i and w.folded[i - 1] in ("اللي", "الي") and f in ("بعدها", "بعده", "بعد"):
            continue  # "الاغنية اللي بعدها": the next one, not a second job
        if f in catalog.QUESTIONS:
            return "question"
        if f in catalog.NEGATIONS:
            return "negation"
        if f in catalog.SEQUENCE:
            return "sequence"
        if _second_job(f):
            return "two jobs"
    return None


def key_of(text: str) -> str:
    """The phrase key of a request: its words, folded, without politeness
    and articles. Two spellings of one request share a key ("افتح
    اليوتيوب لو سمحت" and "إفتح يوتيوب")."""
    return " ".join(stem(f) for f in clean(text).folded)


# ------------------------------------------------------------ fixed actions


def _forms(word: str) -> set[str]:
    """Spoken forms of one example word: feminine and plural imperative
    ("افتحي", "افتحو"), "for me" glued on ("افتحلي"), and the "you do it"
    form after ممكن/تقدر ("تفتح", "ترفع")."""
    out = {word}
    if is_arabic(word) and len(word) >= 3:
        out |= {word + "ي", word + "و", word + "وا", word + "لي", word + "يلي", word + "ه", word + "ها"}
        if word.startswith("ا") and len(word) >= 4:
            out |= {"ت" + word[1:], "ي" + word[1:], word[1:]}
        elif not word.startswith(("ا", "ت")):
            out.add("ت" + word)
    return out


# Little words that never change which action it is: "روح ع سطح المكتب",
# "go to the desktop".
# Not "على": it folds to "علي", which is also "raise" (علّي الصوت).
_LINKS = frozenset({"ع", "ل", "الى", "الي", "to", "the", "a", "an", "my", "of"})

# Words that only say "do it" or "the": an action needs one word of its own.
_GENERIC = frozenset(
    {
        "افتح",
        "شغل",
        "روح",
        "ودني",
        "خذني",
        "اعرض",
        "ورني",
        "وريني",
        "فرجيني",
        "ورجيني",
        "شوف",
        "اشوف",
        "طلعلي",
        "خلي",
        "سوي",
        "سو",
        "اعمل",
        "خذ",
        "خد",
        "اخذ",
        "حط",
        "هذا",
        "هذي",
        "كل",
        "شوي",
        "شويه",
        "اللي",
        "قبل",
        "open",
        "show",
        "go",
        "to",
        "take",
        "me",
        "the",
        "a",
        "an",
        "it",
        "this",
        "make",
        "turn",
        "my",
    }
)


_GENERIC_FORMS = frozenset().union(*(_forms(stem(fold(g))) for g in _GENERIC))


@dataclass(frozen=True)
class _Prepared:
    action: catalog.Action
    examples: tuple[tuple[str, ...], ...]  # stemmed words of each example
    vocab: frozenset[str]  # every form of every example word
    keys: frozenset[str]  # vocab words that are not generic


def _example_words(text: str) -> tuple[str, ...]:
    return tuple(stem(f) for f in clean(text).folded if f not in _LINKS)


@lru_cache(maxsize=1)
def _prepared() -> tuple[tuple[_Prepared, ...], frozenset[str]]:
    out = []
    every = set()
    for a in catalog.ACTIONS:
        examples = tuple(_example_words(e) for e in a.examples)
        base = {w for e in examples for w in e}
        vocab = set().union(*(_forms(w) for w in base))
        keys = {f for w in base - _GENERIC_FORMS for f in _forms(w)} - _GENERIC_FORMS
        out.append(_Prepared(a, examples, frozenset(vocab), frozenset(keys)))
        every |= vocab
    return tuple(out), frozenset(every)


def _same(word: str, example_word: str, known: frozenset[str]) -> bool:
    if word in _forms(example_word):
        return True
    # One letter off only for a word no command knows as written: "ارجع"
    # is a word of its own (back), never a misspelt "ارفع" (volume up).
    return word not in known and near(word, example_word)


def _in_vocab(word: str, p: _Prepared, known: frozenset[str]) -> bool:
    if word in p.vocab or word in _GENERIC_FORMS:
        return True
    return word not in known and any(near(word, v) for v in p.vocab if len(v) >= 5)


def _score(words: tuple[str, ...], example: tuple[str, ...], known: frozenset[str]) -> float:
    """Words of the request and of the example that pair up, over the
    longer of the two: 1.0 is the example itself."""
    left = list(example)
    hits = 0
    for w in words:
        for i, e in enumerate(left):
            if _same(w, e, known):
                hits += 1
                del left[i]
                break
    return hits / max(len(words), len(example))


def _same_keys(words: tuple[str, ...], p: _Prepared, known: frozenset[str]) -> bool:
    """The request's own words (not "افتح", "show", "the") are exactly the
    own words of one example: "بدي شوف الديسكتوب" is "الديسكتوب" said with
    another verb. "ارفع" alone is not "ارفع الصوت": the sound is missing."""
    if p.action.verbs_matter:
        return False
    mine = [w for w in words if w not in _GENERIC_FORMS and (w in p.keys or w not in p.vocab)]
    said_verb = any(w in _GENERIC_FORMS for w in words)
    if not mine:
        return False
    for e in p.examples:
        theirs = tuple(x for x in e if x not in _GENERIC_FORMS)
        if len(theirs) < len(e) and not said_verb:
            continue  # "شوف سطح المكتب" needs a verb in the request too
        if len(theirs) == len(mine) and _score(tuple(mine), theirs, known) == 1.0:
            return True
    return False


def match_action(words: tuple[str, ...], app_is_browser: bool) -> tuple[Match | None, str]:
    prepared, known = _prepared()
    scored = []
    for p in prepared:
        if not all(_in_vocab(w, p, known) for w in words):
            continue
        if not any(w in p.keys or (w not in known and any(near(w, k) for k in p.keys if len(k) >= 5)) for w in words):
            continue
        best = max(_score(words, e, known) for e in p.examples)
        if best < KEYS_SCORE and _same_keys(words, p, known):
            best = KEYS_SCORE
        scored.append((best, p.action))
    if not scored:
        return None, "no action"
    scored.sort(key=lambda s: -s[0])
    best, action = scored[0]
    if best < MIN_SCORE:
        return None, f"weak ({action.id} {best:.2f})"
    if len(scored) > 1 and best - scored[1][0] < MARGIN:
        return None, f"ambiguous ({action.id} {best:.2f}, {scored[1][1].id} {scored[1][0]:.2f})"
    if action.browser_only and not app_is_browser:
        return None, f"{action.id} needs a browser in front"
    return Match("action", action.id, action.label, action.lines, action.scroll, round(best, 3)), "ok"


# Said on top of a command without changing it: "أظهر سطح المكتب كامل".
_WHOLE = frozenset(fold(w) for w in "كامل كامله كله كلها بالكامل تماما completely whole entire".split())
NEAR_WORDS = 5  # a longer request says more than one short command


def nearest(text: str, app_is_browser: bool) -> catalog.Action | None:
    """The one built-in command a short request may mean although it is not
    said clearly enough to run: for a question ("do you mean ...?"), never to
    be run without a yes. Every word but one has to belong to the command,
    with at least two of its own; None when two commands are as near."""
    words = tuple(w for w in _example_words(text) if w not in _WHOLE)
    if PRESS & set(clean(text).folded[:1]):
        return None  # a button on the screen, by its name
    if guarded(text, clean(text)) or not 2 <= len(words) <= NEAR_WORDS:
        return None
    prepared, known = _prepared()
    scored = []
    for p in prepared:
        if p.action.browser_only and not app_is_browser:
            continue
        mine = [w for w in words if _in_vocab(w, p, known)]
        own = {w for w in mine if w in p.keys}
        if len(mine) < len(words) - 1 or len(own) < 2 or words[0] not in mine:
            continue  # a first word it does not know is another job ("رتب سطح المكتب")
        scored.append((max(_score(words, e, known) for e in p.examples), len(own), p.action))
    scored.sort(key=lambda s: (-s[0], -s[1]))
    if not scored or scored[0][0] < 0.5 or len(scored) > 1 and scored[1][:2] == scored[0][:2]:
        return None
    return scored[0][2]


# ------------------------------------------------------------------- open


def _name_key(text: str) -> str:
    return " ".join(stem(f) for f in split(text).folded)


def _bare(words: list[str]) -> list[str]:
    """A name without "the", "my", "app", "برنامج": the words that name it."""
    words = [w for w in words if w not in catalog.KIND_WORDS]
    words = ["مجلد" if stem(w) == "فولدر" else w for w in words]
    while words and words[0] in catalog.OPEN_LINKS:
        words = words[1:]
    if len(words) > 1 and stem(words[0]) == "متصفح" and stem(words[-1]) in ("كروم", "ايدج", "فايرفوكس"):
        words = words[1:]  # "متصفح كروم", "متصفح جوجل كروم"
    return words


@lru_cache(maxsize=1)
def _app_names() -> dict[str, catalog.App]:
    out: dict[str, catalog.App] = {}
    for app in catalog.APPS:
        for n in app.names:
            out.setdefault(" ".join(stem(w) for w in _bare(split(n).folded)), app)
    return out


# Names that are also everyday words: only after an open verb, never alone
# ("شاهد" is "watch", "ورد" is "rose", "زوم" could be zoom in).
_NOT_ALONE = frozenset(
    _name_key(n) for n in ("شاهد", "نون", "ورد", "زوم", "فيس", "ماين", "اكس", "سناب", "التلي", "ايبك")
)
# English names that may be said alone; others need "open".
_ENGLISH_ALONE = frozenset(
    (
        "youtube",
        "tiktok",
        "instagram",
        "facebook",
        "whatsapp",
        "netflix",
        "spotify",
        "discord",
        "telegram",
        "chatgpt",
        "gmail",
        "snapchat",
    )
)


def find_app(name_words: list[str]) -> catalog.App | None:
    words = _bare(name_words)
    if not words or len(words) > 4:
        return None
    key = " ".join(stem(w) for w in words)
    names = _app_names()
    if key in names:
        return names[key]
    if len(key) >= 5:
        close = {id(a): a for n, a in names.items() if len(n) >= 5 and near(key, n)}
        if len(close) == 1:
            return next(iter(close.values()))
    return None


def match_open(w: Words) -> tuple[Match | None, str]:
    folded = list(w.folded)
    verb = folded[0] in catalog.OPEN_VERBS
    if verb:
        rest = folded[1:]
        written = w.written[1:]
        # "go to", "take me to", "switch to", "bring up", "روح على"
        while rest and rest[0] in catalog.OPEN_LINKS:
            rest, written = rest[1:], written[1:]
    else:
        rest, written = folded, w.written
    app = find_app(rest)
    if app is not None:
        key = " ".join(stem(r) for r in rest if r not in catalog.KIND_WORDS)
        if not verb and (key in _NOT_ALONE or (not is_arabic(key) and key not in _ENGLISH_ALONE)):
            return None, "a name that needs an open verb"
        return Match("open", app.label, "فتح " + app.label, app.lines), "ok"
    if (
        verb
        and is_arabic(folded[0])  # English "open X" is instant.py's, with its own checks
        and rest
        and all(not is_arabic(r) and r not in _prepared()[1] for r in rest)
        and len(rest) <= 3
    ):
        # An English app name after any open verb ("افتح Spotify", "شغل VLC"):
        # the client opens it only when it finds that app, else says so.
        name = " ".join(written)
        if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 .+&'-]{0,40}", name) and name.lower() not in (
            "it",
            "this",
            "that",
            "tab",
            "window",
        ):
            return Match("open", name, "فتح " + name, (f'open "{name}"',)), "ok"
    return None, "no app"


def _exact_open(w: Words) -> Match | None:
    """An open verb and a catalogue name exactly as written there."""
    if len(w) < 2 or w.folded[0] not in catalog.OPEN_VERBS:
        return None
    app = _app_names().get(" ".join(stem(x) for x in _bare(w.folded[1:])))
    return Match("open", app.label, "فتح " + app.label, app.lines) if app else None


# ----------------------------------------------------------------- search


@lru_cache(maxsize=1)
def _site_names() -> list[tuple[tuple[str, ...], catalog.Site]]:
    out = []
    for site in catalog.SITES:
        for n in site.names:
            out.append((tuple(stem(f) for f in split(n).folded), site))
    return sorted(out, key=lambda x: -len(x[0]))


def _site_at(folded: list[str], i: int) -> tuple[catalog.Site | None, int]:
    """A site named at folded[i:] (after an optional "في"/"on"): the site
    and the number of words it takes."""
    j = i
    if j < len(folded) and folded[j] in catalog.SITE_LINKS:
        j += 1
    stems = [stem(f) for f in folded[j:]]
    for words, site in _site_names():
        if tuple(stems[: len(words)]) == words:
            return site, j + len(words) - i
    return None, 0


NAMES_PROFILE = "a search that names the browser profile or tool to use"
_SEARCH_WITH = frozenset(fold(x) for x in "بروفايل البروفايل profile باستخدام using حساب بحساب account".split())
_SEARCH_THEN = frozenset(
    fold(x)
    for x in (
        "شوف شوفي شوفلي قارن قارني اختر اختار اختاري قل قول قولي قلي عطني اعطني اعطيني احجز احجزي اشتر اشتري"
        " لخص لخصي افتح افتحي ادخل اضغط اقرا اقرأ رتب جب جيب هات ارسل"
        " see check compare pick choose tell give book buy summarize open click read find send"
    ).split()
)


def names_profile(said) -> bool:
    """Do the words to search for name the profile or tool to search with?"""
    return any(x.removeprefix("ال") in _SEARCH_WITH or x in _SEARCH_WITH for x in said)


def match_search(w: Words) -> tuple[Match | None, str]:
    folded = list(w.folded)
    if not folded or folded[0] not in catalog.SEARCH_VERBS:
        return None, "no search verb"
    i = 1
    if folded[0] == "look":
        if len(folded) < 2 or folded[1] != "up":
            return None, "no search verb"
        i = 2
    site, n = _site_at(folded, i)
    if site is None and i < len(folded) and folded[i] in catalog.SITE_LINKS - catalog.SEARCH_LINKS:
        return None, "search in a place that is not a website"  # "ابحث في الملفات عن ..."
    i += n
    while i < len(folded) and folded[i] in catalog.SEARCH_LINKS:
        i += 1
    end = len(folded)
    if site is None:
        # "ابحث عن قطط في يوتيوب": the site at the end.
        for k in range(max(i + 1, end - 3), end):
            s, m = _site_at(folded, k)
            if s is not None and k + m == end:
                site, end = s, k
                break
    query = w.source(i, end)
    if not query:
        return None, "nothing to search for"
    if any(stem(f) in catalog.LOCAL_WORDS for f in folded[i:end]):
        return None, "a search in the user's own files or mail"
    if len(query) > MAX_QUERY_CHARS:
        return None, "query too long"
    said = folded[i:end]
    # "... باستخدام بروفايل كروم الخاص بسامي": where to search is part of the
    # request, and a search engine is not told it as words to look for.
    if names_profile(said):
        return None, NAMES_PROFILE
    # "... وشوف أرخص تذكرة": the second half needs the page read (0.9.11
    # searched for the whole sentence and called it done).
    for k, x in enumerate(said[1:], 1):
        then = x[1:] if x.startswith("و") and len(x) > 2 else (x if said[k - 1] in ("و", "and", "then") else "")
        if then and (then in _SEARCH_THEN or stem(then) in _SEARCH_THEN):
            return None, "a search and then a job on its results"
    named = site is not None
    site = site or catalog.DEFAULT_SITE
    q = quote(query, safe="") if site.url.endswith("/") else quote_plus(query)
    found = Match("search", site.label, f"بحث {site.label}: {query}", (f'open "{site.url}{q}"',))
    return (found if named else replace(found, site_named=False)), "ok"


# "افتح يوتيوب وابحث عن قطط" / "open YouTube and search cats": one search.
def _compound(w: Words) -> Words | None:
    f = w.folded
    if len(f) < 4 or f[0] not in catalog.OPEN_VERBS:
        return None
    site, n = _site_at(f, 1)
    if site is None:
        return None
    j = 1 + n
    if j < len(f) and f[j] in ("و", "and"):
        j += 1
        verb = f[j] if j < len(f) else ""
    else:
        verb = f[j][1:] if j < len(f) and f[j].startswith("و") else ""
    if verb not in catalog.SEARCH_VERBS:
        return None
    # The search verb, the query, then "في <site>" so match_search reads it.
    out = w.take(j + 1, len(w))
    out.folded.insert(0, verb)
    out.written.insert(0, verb)
    out.spans.insert(0, (0, 0))  # never part of a query: the query starts after the verb
    tail = split("في " + site.names[0])
    end = len(out.text) + 1
    out.text += " " + tail.text
    out.folded += tail.folded
    out.written += tail.written
    out.spans += [(x + end, y + end) for x, y in tail.spans]
    return out


# ------------------------------------------------------------------- main


def match(text: str, *, app_is_browser: bool = False, web_search: bool = True) -> tuple[Match | None, str]:
    """The fast command `text` asks for, and why; (None, reason) sends it to
    the planner. web_search False: a search that names no website ("ابحث
    عن ...") goes to the planner, because the app in front (Spotify, Outlook,
    a game) may be where the user means to search."""
    if not isinstance(text, str) or not text.strip() or len(text) > MAX_CHARS or "\n" in text.strip():
        return None, "not one line"
    if any(q in text for q in '"“”«»'):
        return None, "quoted text"  # words to type or send: the planner's job
    w = clean(text)
    if (c := _compound(w)) is not None and guarded(text, c) is None:
        m, why = match_search(c)
        return _keyed(m, text), why
    if why := guarded(text, w):
        return None, why
    stems = tuple(stem(f) for f in w.folded if f not in _LINKS)
    m, why = match_action(stems, app_is_browser)
    if (m is None or m.score < 1.0) and (exact := _exact_open(w)) is not None:
        return _keyed(exact, text), "ok"  # "افتح paint" is Paint, never a misspelt "print"
    if m is not None or why.startswith("ambiguous"):
        return _keyed(m, text), why  # two commands fit: never pick one
    m, why_open = match_open(w)
    if m is not None:
        return _keyed(m, text), why_open
    m, why_search = match_search(w)
    if m is not None and not web_search and not m.site_named:
        return None, "a search with no website named, while an app is in front"
    if m is not None:
        return _keyed(m, text), why_search
    return None, why if why != "no action" else why_open


def _keyed(m: Match | None, text: str) -> Match | None:
    if m is None:
        return None
    return replace(m, key=key_of(text))


def warm() -> None:
    """Build the catalogue tables now (at import), so the first request is
    as fast as the rest: tens of ms on a slow PC, before any screen frame."""
    _polite_phrases()
    _prepared()
    _app_names()
    _site_names()
