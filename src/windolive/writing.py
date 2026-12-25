"""Writing templates: a short request becomes a whole text.

"اكتب لي رسالة إلى صديقي محمد قول له العشاء الساعة 9 مساء" is one sentence
from the person and a complete, polite message from the planner. This module
holds what belongs to the writing itself, for every kind of text:

`kind_of`  which template a request needs, or "" for a request that writes
           nothing;
`guide`    that template: instructions as to an employee (the job, what it
           needs, what to do when something is missing);
`about`    what the person keeps in «ذاكرتي» about their people and style,
           those named in the request first;
`check`    the facts of a message against the person's own words, read by
           code: times, dates, numbers and addresses. A place or a name in
           other words is the model's to check, and the guide tells it to.

Pure string work: no file, no network, no model. Nothing here sends.
"""

from __future__ import annotations

import re
from collections.abc import Iterable
from dataclasses import dataclass

from .fast import figures, numbers
from .fast.mail import ADDRESS
from .fast.text import fold, stem, words

MESSAGE, REPLY, SUMMARY, REPORT, TRANSLATE, REWRITE = "message", "reply", "summary", "report", "translate", "rewrite"
EMAIL, CHAT = "email", "chat"  # where a message goes, when that is known

# A planner line is short; a whole text is not. For these requests only.
MAX_TOKENS = 4000
MAX_ABOUT_CHARS = 2000


def _f(said: str) -> frozenset[str]:
    return frozenset(fold(w) for w in said.split())


# ------------------------------------------------------------------- the kind
_WRITE = _f(
    "اكتب اكتبي اكتبلي اكتبيلي ارسل ارسلي ارسللي ابعث ابعت ابعتلي ابعثلي جهز جهزي جهزلي حضر حضرلي انشئ سوي سو سويلي "
    "اعمل اعملي اعمللي صيغ صغ write send compose draft prepare make create"
)
_ACTS = {
    **dict.fromkeys(_f("ترجم ترجمي ترجملي ترجمها ترجمه translate"), TRANSLATE),
    **dict.fromkeys(_f("لخص لخصي لخصلي لخصها لخصه summarize summarise"), SUMMARY),
    **dict.fromkeys(_f("rephrase rewrite paraphrase reword"), REWRITE),
    **dict.fromkeys(_f("reply respond"), REPLY),
}
_AGAIN = _f("اعد اعيد عيد حسن حسني عدل عدلي غير improve fix")
_WORDING = _f("صياغه الصياغه صياغته صياغتها كتابه كتابته كتابتها wording")
_ANSWER = _f("رد ردي ردلي جاوب جاوبي")
_ON = _f("على علي عليه عليها عليهم له لها")
_CALLS = _f("مكالمه المكالمه اتصال الاتصال مكالمات التلفون الجوال call phone")
_NOUNS = {
    **dict.fromkeys(
        _f(
            "رساله الرساله رسايل ايميل الايميل ايميلا بريد البريد جيميل الجيميل مسج المسج دعوه واتساب الواتساب واتس الواتس "
            "email mail gmail message invitation whatsapp"
        ),
        MESSAGE,
    ),
    **dict.fromkeys(_f("رد الرد reply response"), REPLY),
    **dict.fromkeys(_f("ملخص الملخص تلخيص خلاصه summary"), SUMMARY),
    **dict.fromkeys(_f("ترجمه translation"), TRANSLATE),
    **dict.fromkeys(
        _f("تقرير التقرير مقال مقاله مستند خطاب خطه مقترح عرض موضوع بحث report article essay document proposal letter"),
        REPORT,
    ),
}
# "سوي بحث" is a search on the web, "سوي عرض" may be a slide show.
_ONLY_WRITTEN = _f("بحث عرض خطه موضوع")
_BY_HAND = _f("اكتب اكتبي اكتبلي اكتبيلي write")
# "أرسل الصورة في واتساب" sends a thing that is there; nothing is written.
_THINGS = _f(
    "صوره الصوره صور الصور سكرين لقطه اللقطه ملف الملف ملفات الملفات فيديو الفيديو مجلد المجلد رابط الرابط "
    "picture photo screenshot file folder video link"
)
_REACH = 6  # words between "write" and what is written ("اكتب لي لو سمحت رسالة")


def _bare(word: str) -> str:
    """Without a glued "and": "وترجم" is "ترجم"."""
    return word[1:] if len(word) > 3 and word.startswith("و") else word


def kind_of(request: str) -> str:
    """The template `request` needs: the first thing it asks to have written."""
    f = words(request)
    bare = [_bare(w) for w in f]
    for i, w in enumerate(bare):
        after = bare[i + 1 : i + 1 + _REACH]
        if w in _ACTS:
            return _ACTS[w]
        if w in _AGAIN and set(after[:3]) & _WORDING:
            return REWRITE
        if w in _ANSWER and set(after[:2]) & _ON and not set(after) & _CALLS:
            return REPLY
        if w not in _WRITE:
            continue
        for noun in after:
            if noun in _THINGS:
                break
            if (kind := _NOUNS.get(noun)) and not (noun in _ONLY_WRITTEN and w not in _BY_HAND):
                return kind
    return ""


_A_TEXT = _f(
    "ملخص الملخص الملف الصفحه المقال المستند التقرير المرفق المفتوح المفتوحه الشاشه الجدول النص هذا هذي "
    "this file page article document report attachment open screen table text summary"
)


def uses_a_text(request: str) -> bool:
    """Does the message take its facts from something that is there already
    ("اكتب له ملخص الملف")? Then they are not in the request."""
    return kind_of(request) not in ("", MESSAGE) or bool({_bare(w) for w in words(request)} & _A_TEXT)


_EMAIL_WORDS = _f("ايميل ايميلا الايميل بريد البريد جيميل الجيميل اوتلوك email mail gmail outlook")
_CHAT_WORDS = _f(
    "واتساب الواتساب واتس الواتس تليجرام التليجرام تلجرام تيليجرام مسنجر ماسنجر سناب انستقرام انستجرام تويتر تيمز سلاك "
    "ديسكورد لينكدان sms whatsapp telegram messenger instagram snapchat teams slack discord linkedin signal"
)


def where(request: str) -> str:
    """EMAIL or CHAT when the request names where the message goes, else ""."""
    f = {x for w in words(request) for x in (w, stem(_bare(w)))}
    if f & _CHAT_WORDS:
        return CHAT
    return EMAIL if f & _EMAIL_WORDS or ADDRESS.search(request) else ""


# ------------------------------------------------------------------ the guide
_RULES = """You are the user's secretary for this request: they say it in a few words, you write the whole text.
- Write it complete and ready to use. Polite, clear and natural, in the language they asked for, else the language they speak. Spoken dialect becomes simple correct Arabic, unless their notes or the request ask for another style.
- Their last word counts. "9 in the morning ... no, 9 in the evening" means 9 in the evening, and the first one is not mentioned anywhere.
- Use only facts from the request, the user's notes and what you read on the screen. Never make up a name, number, date, time, place, price or reason. A day stays as they said it ("tomorrow"), without a date you worked out. When they gave an hour without morning or evening, write it without.
- Something small is missing (a signature, a reason): write without it, never a placeholder like [name], and say in one short sentence what is missing. Only when the text cannot be written at all without it: ask one question with say, and stop.
- Before you write the line, compare names, places, times and numbers with the request once more.
- Never send, submit or press Send: the user reads it and does that. Say that it is ready, never that it was sent."""
_KIND = {
    MESSAGE: "The job: a message or an email. It has a greeting with the person's name (and how they relate to the user, when that is known), what the user wants to tell them in full sentences, and a closing. A topic they name is written out in full, in paragraphs.",
    REPLY: "The job: an answer to a message. Read the open message first, all of it; if none is open, open the one they mean. Answer what it asks with what the user said, with a greeting and a closing. If it asks something the user did not say, do not answer that for them: tell them.",
    SUMMARY: "The job: a summary of a text that is there. Read all of it first (scroll to its end) and use nothing else. The main point first, then the rest in short points, with its names, dates and numbers exactly as written. If you could not read all of it, say which part you read. Nothing is open or named: ask which text.",
    REPORT: "The job: a report or a longer document. A title, a short opening, sections with their own headings, and a closing. What the user did not give you is general knowledge: keep it general, without figures or sources you cannot show.",
    TRANSLATE: "The job: a translation. Read the whole text first. Keep its meaning, tone, paragraphs, names and numbers; add and leave out nothing. No language named: Arabic becomes English, and any other language becomes Arabic.",
    REWRITE: "The job: the same text in better words. Read it first. Keep its meaning, names and numbers, and its length unless they ask otherwise. Do not write over the original unless they asked to change it there: put the new text on a new page.",
}
_LONG = """Where it goes: the place they named, else a new page in Notepad (Word when they asked for Word). A short answer about a text (up to three sentences) may be a say instead.
- A long text is written in pieces of at most 900 letters, one type line each, into the document by its number: type #N "..." with \\n for a line break. Every piece after the first begins with \\n\\n, and no piece ends with a line break. Look after each piece, and never write a piece twice."""
_TO_EMAIL = """Where it goes: an email. Write it with one line: email "NAME" "SUBJECT" "BODY", with \\n for a line break and \\n\\n between paragraphs. It opens Gmail's compose page with everything filled in. NAME is the person as the user names them; the app fills in their address itself if the user keeps one, so never ask for it, spell it or look for it. Write "" when nobody was named. The user typed an address: write that instead of the name. Always give a subject of a few words. Then done, saying it is ready for them to read and send."""
_TO_CHAT = """Where it goes: the chat app they named. Open the app by its name, open the chat of exactly that person, and write the message into its box as one paragraph without any line break. Two people fit: ask with say which one, naming both. Leave it in the box."""


def guide(kind: str, place: str = "") -> str:
    """The template for `kind`. `place`: EMAIL, CHAT or "" (not known)."""
    if kind not in _KIND:
        return ""
    if kind == MESSAGE:
        ways = {EMAIL: _TO_EMAIL, CHAT: _TO_CHAT}
        goes = ways.get(place) or f"{_TO_EMAIL}\nIf they named a chat app instead: {_TO_CHAT.partition(': ')[2]}"
    elif kind == REPLY:
        goes = (
            "Where it goes: the reply box of that message. Press Reply first when no box is open. In an email "
            "paragraphs are fine; in a chat app write one paragraph without any line break. Leave it in the box."
        )
    else:
        goes = _LONG
        if place:
            goes += "\n- They want it in a message. " + (_TO_EMAIL if place == EMAIL else _TO_CHAT)
    return "\n".join((_RULES, _KIND[kind], goes))


# --------------------------------------------------------- the person's notes
def about(request: str, notes: Iterable[str]) -> str:
    """The person's own notes for a writing request, or "". A note that names
    somebody of the request comes first, so it is never the one that is cut.
    An address in a note stays on this PC."""
    said = {stem(_bare(w)).removeprefix("ل") for w in words(request)} - {""}
    said |= {stem(_bare(w)) for w in words(request)}

    def names(note: str) -> int:
        return -len({stem(w) for w in words(note) if len(w) > 2} & said)

    kept, size = [], 0
    for note in sorted((ADDRESS.sub("", n).strip() for n in notes), key=names):
        if note and size + len(note) <= MAX_ABOUT_CHARS:
            kept.append(f"- {note}")
            size += len(note)
    if not kept:
        return ""
    return (
        "What the user keeps about their people and their style (their own words; use what fits this text, and never "
        "put anything else of it into the text):\n" + "\n".join(kept)
    )


# ------------------------------------------------------------------ the check
TIME, DATE, NUMBER, WHO = "time", "date", "number", "address"


@dataclass(frozen=True)
class Wrong:
    """Something in a draft that the person did not say. `said`: what they
    said in its place, when that is known."""

    kind: str
    written: str
    said: str = ""


@dataclass(frozen=True)
class _Time:
    minute: int  # of the day; of the half day when `half` is unknown
    half: bool
    text: str
    upto: bool = False  # the end of "from ... to ..."

    @property
    def clock(self) -> int:
        return self.minute % 720


_TOKEN = re.compile(r"\d+(?::[0-5]\d)?|[^\W\d_]+|[^\w\s]")
_DOTTED = re.compile(r"\b([ap])\.\s?m\b\.?")
_AT = _f("الساعه ساعه at @")
_AM = _f("صباحا الصباح الصبح صبح صباح فجرا الفجر ص am morning")
_PM = _f("مساء المساء المسا مسا عصرا العصر المغرب مغرب م pm evening afternoon")
_NOON = _f("ظهرا الظهر ظهر noon")
_NIGHT = _f("ليلا الليل بالليل ليل night tonight")
_HALVES = _AM | _PM | _NOON | _NIGHT
# Between an hour and its half: "9 في المساء", "9 بكرة مساء", "9 لا مساء".
_LINK = _f("في ب من in the at this لا no sorry اقصد قصدي عفوا اسف mean i بكره بكرا غدا اليوم tomorrow today ،  , -")
_UPTO = _f("الى الي لين حتى حتي ل لحد to until till -")
_PARTS = {
    "نص": 30, "نصف": 30, "النصف": 30, "ربع": 15, "الربع": 15, "ربعا": 15, "ثلث": 20, "الثلث": 20, "ثلثا": 20, "تلت": 20,
    "خمس": 5, "عشر": 10,
}  # fmt: skip
# "الساعة التاسعة": the hour as written Arabic says it.
_HOURS = {
    fold(name): i
    for i, name in enumerate(
        "الواحدة الثانية الثالثة الرابعة الخامسة السادسة السابعة الثامنة التاسعة العاشرة الحادية".split(), 1
    )
}
_TEENTH = _f("عشره عشر")  # "الثانية عشرة"
_LESS = _f("الا")
_DAYS = {
    name: i
    for i, names in enumerate(
        (
            "السبت saturday", "الاحد sunday", "الاثنين الاتنين monday", "الثلاثاء الثلاثا التلات tuesday",
            "الاربعاء الاربعا wednesday", "الخميس thursday", "الجمعه friday",
        )
    )
    for name in _f(names)
}  # fmt: skip
_MONTHS = {
    name: i
    for i, names in enumerate(
        (
            "يناير january", "فبراير february", "مارس march", "ابريل april", "مايو may", "يونيو june", "يوليو july",
            "اغسطس august", "سبتمبر september", "اكتوبر october", "نوفمبر november", "ديسمبر december",
        ),
        1,
    )
    for name in _f(names)
}  # fmt: skip
_LISTED = re.compile(r"(?m)^\s*\d{1,2}\s*[.)\-]\s+")
# Number words that are ordinary words as well ("one of us", "ست" a lady).
_PLAIN = _f("ست عشر الاول")


def _halved(hour: int, word: str) -> int:
    """`hour` of a half day (0-11) with the word for its half, as 0-23."""
    if word in _AM:
        return hour
    if word in _NOON:
        return hour if hour in (10, 11) else hour + 12
    if word in _NIGHT:
        return hour if hour < 5 else hour + 12  # "1 in the night" is after midnight
    return hour + 12


def _times(text: str) -> tuple[list[_Time], str]:
    """(the times of folded `text` in order, `text` without them)."""
    tokens = [(m.group(), m.start(), m.end()) for m in _TOKEN.finditer(text)]
    out: list[_Time] = []
    rest = list(text)
    i = 0
    while i < len(tokens):
        word, start, _ = tokens[i]
        k, named = i, word in _AT
        if named:
            k += 1
        hour_word = tokens[k][0] if k < len(tokens) else ""
        digits, _, minutes = hour_word.partition(":")
        hour = int(digits) if digits.isdigit() and len(digits) <= 2 else None
        if hour is None and hour_word:  # without "at" it needs its half or "ونص" below
            hour = _HOURS.get(hour_word) or numbers._number([hour_word])
        if hour is None or hour > 24 or (not digits.isdigit() and hour > 12):
            i += 1
            continue
        minute, part = int(minutes or 0), False
        end = k + 1
        if hour_word in _HOURS and end < len(tokens) and tokens[end][0] in _TEENTH:
            hour, end = (12 if hour == 2 else 11), end + 1
        following = [t[0] for t in tokens[end : end + 2]]
        if not minutes and following and following[0].startswith("و") and following[0][1:] in _PARTS:
            minute, end, part = _PARTS[following[0][1:]], end + 1, True
        elif not minutes and len(following) == 2 and following[0] in _LESS and following[1] in _PARTS:
            minute, end, part = -_PARTS[following[1]], end + 2, True
        # The last word for the half counts: "9 صباحا لا مساء".
        half, at, steps = "", end, 0
        while at < len(tokens) and steps < 3:
            w = tokens[at][0]
            if w in _HALVES and (len(w) > 1 or at == end):
                half, end, steps = w, at + 1, 0
            elif w in _LINK:
                steps += 1
            else:
                break
            at += 1
        if not half and i and tokens[i - 1][0] in _HALVES - _f("ص م"):
            half = tokens[i - 1][0]  # "بكرة الصبح الساعة 9"
        if not (named or minutes or part or half):
            i += 1
            continue
        upto = i > 0 and tokens[i - 1][0] in _UPTO
        if half and hour <= 12:
            total = _halved(hour % 12, half) * 60 + minute
        else:
            total = hour * 60 + minute
        sure = bool(half) or hour > 12 or hour == 0
        shown = text[start : tokens[end - 1][2]]
        now = _Time(total % 1440 if sure else total % 720, sure, shown, upto)
        if upto and half and i >= 2 and tokens[i - 2][0].isdigit() and int(tokens[i - 2][0]) <= 12:
            # "من 9 إلى 11 صباحا": the half is said once for both.
            first = int(tokens[i - 2][0])
            out.append(_Time(_halved(first % 12, half) * 60, True, tokens[i - 2][0]))
        out.append(now)
        rest[start : tokens[end - 1][2]] = " " * (tokens[end - 1][2] - start)
        i = end
    return out, "".join(rest)


def _last_word(times: list[_Time]) -> tuple[list[_Time], dict[int, _Time]]:
    """(the times that count, the time that took the place of a dropped one):
    the same hour said again with the other half replaces the first."""
    kept: list[_Time] = []
    instead: dict[int, _Time] = {}
    for t in times:
        if t.half and not t.upto:
            for old in [k for k in kept if k.half and k.clock == t.clock and k.minute != t.minute]:
                kept.remove(old)
                instead[old.minute] = t
            instead.pop(t.minute, None)
        kept.append(t)
    return kept, instead


def _plain(text: str) -> str:
    return _DOTTED.sub(r"\1m", fold(ADDRESS.sub(" ", text)))


def _named(text: str, table: dict[str, int]) -> dict[int, str]:
    out = {}
    for w in _TOKEN.findall(text):
        at = table.get(w, table.get(_bare(w)))
        if at is None and len(w) > 4 and w[0] in "بل":
            at = table.get(w[1:], table.get("ال" + w[2:]) if w.startswith("لل") else None)
        if at is not None:
            out.setdefault(at, w)
    return out


def check(request: str, draft: str, read: Iterable[str] = ()) -> list[Wrong]:
    """What `draft` states that `request` (the person's own words, the last
    ones last) does not: a time, a date, a number or an address. `read`: the
    numbers of pages that were read for this request, which may be used too."""
    known = {a.lower() for a in ADDRESS.findall(request)}
    out = [Wrong(WHO, a) for a in dict.fromkeys(ADDRESS.findall(draft)) if a.lower() not in known]
    asked, text = _plain(request), _LISTED.sub(" ", _plain(draft))
    said, left = _times(asked)
    counted, instead = _last_word(said)
    # "مساء" alone, as the answer to "morning or evening?".
    halves = [w for w in _TOKEN.findall(left) if w in _HALVES - _f("ص م")]
    times, text = _times(text)
    figures_said = figures.numbers(asked) | {str(n) for n in numbers.said(_TOKEN.findall(asked))} | set(read)
    run = re.sub(r"\D", "", asked)  # a phone number written in other groups

    for t in times:
        hour = t.clock // 60 or 12
        if any(
            c.minute == t.minute if c.half and t.half else c.clock == t.clock for c in counted if c.half or not t.half
        ):
            continue
        near = next((c for c in counted if c.clock == t.clock), None)
        if near and t.half and not near.half and halves:
            if _halved(t.clock // 60, halves[-1]) == t.minute // 60:
                continue
        if t.minute in instead and t.half:
            near = instead[t.minute]
        elif not t.half and str(hour) in figures_said and not t.minute % 60:
            continue
        elif t.half and near is None and {str(hour), str(t.minute // 60)} & set(read):
            continue
        out.append(Wrong(TIME, t.text.strip(), near.text.strip() if near else ""))

    days = _named(asked, _DAYS)
    out += [Wrong(DATE, w) for d, w in _named(text, _DAYS).items() if d not in days]
    months = _named(asked, _MONTHS)
    for m, w in _named(text, _MONTHS).items():
        beside = re.search(rf"\d\s*(?:من\s+|of\s+)?{re.escape(w)}\b|\b{re.escape(w)}\s*\d", text)
        if beside and m not in months and str(m) not in figures_said:
            out.append(Wrong(DATE, w))

    plain = [w for w in _TOKEN.findall(text) if w not in _PLAIN]
    spelled = {str(n) for n in numbers.said(plain) if n >= 3}
    # The parts of a longer number are in the set too: only what is not a
    # part of one that was said counts.
    written = figures.numbers(text)
    for n in sorted(written | spelled):
        if n in figures_said or (len(n) >= 2 and n in run):
            continue
        if n in spelled - written and any(int(k) > int(n) for k in spelled & figures_said):
            continue
        out.append(Wrong(NUMBER, n))
    return [Wrong(w.kind, _spelled(w.written, draft), _spelled(w.said, request)) for w in dict.fromkeys(out)]


def _spelled(part: str, text: str) -> str:
    """`part`, found in the folded text, as `text` itself spells it."""
    said = text.split()
    for n in range(1, len(part.split()) + 2):
        for i in range(len(said) - n + 1):
            if fold(shown := " ".join(said[i : i + n]).strip(' .،,؛;:!?؟()«»"')) == part:
                return shown
    return part


def again(wrong: list[Wrong]) -> str:
    """For the model: what to correct, once."""
    parts = []
    for w in wrong[:5]:
        if w.kind == TIME and w.said:
            parts.append(f"the time “{w.written}”: the user's last word is “{w.said}”")
        else:
            parts.append(f"the {w.kind} “{w.written}”: the user did not say it")
    return (
        "; ".join(parts) + ". Write the whole line again with only what the user said, exactly as they said it last. "
        "Leave out what they did not say"
    )


_LOOK = {
    TIME: ("الوقت", "the time"),
    DATE: ("التاريخ", "the date"),
    NUMBER: ("الرقم", "the number"),
    WHO: ("العنوان", "the address"),
}


def look(wrong: list[Wrong], arabic: bool) -> str:
    """For the person, when the draft still differs after it was corrected
    once: exactly what to look at. "" when nothing differs."""
    if not wrong:
        return ""
    if arabic:
        said = "، و".join(f"{_LOOK[w.kind][0]} «{w.written}»" for w in wrong[:3])
        return f"راجع {said} قبل ما ترسل: ما طابق كلامك."
    said = " and ".join(f"{_LOOK[w.kind][1]} “{w.written}”" for w in wrong[:3])
    return f"Check {said} before you send: it does not match what you said."
