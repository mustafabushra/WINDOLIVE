"""A new message, written and never sent.

"ادخل على الجيميل واكتب رسالة إلى sami@example.com ومحتواها نتقابل بكرة" and
"اكتب جيميل جديد عنوانه تجربة ونصه مرحبا" open Gmail's compose page with the
address, the subject and the text filled in. The person reads it and presses
Send themselves: Windolive never sends.

On 0.9.11 the first went to the model, which pressed a numbered button that
had moved (`stale_target`). On 0.9.12 the second did: the model pressed
Compose twice, wrote the subject into "To" and the text into the subject,
pressed Enter and said the message was sent.

Who a name is, is never guessed. An address is filled in only when the person
wrote it themselves: typed in this request, or kept under the name in
«ذاكرتي» (fast/mine.py). On 0.9.13 the voice model made an address up from
hearing a name, and it went into "To". An address that was only heard is now
left out, the message opens without it, and the person is told to write it.
"The same address" is the last one that was filled in. A text that has to be
made up first ("... عن خطوات المشروع") is the planner's, and so is one that
says what to tell somebody ("قول له إن الاجتماع تأجل"): it is worded as a whole
message (writing.py). "ونصه", "ومحتواها" and "واكتب فيها" are the text itself.
"""

from __future__ import annotations

import re
import unicodedata
from dataclasses import dataclass
from typing import Protocol
from urllib.parse import quote

from ..commands import MAX_LINK_CHARS
from ..open_links import GMAIL_COMPOSE
from .text import fold, is_arabic

_EDGES = ' .،,؟?!:؛"«»'
ADDRESS = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+")
_ADDRESS = ADDRESS


class People(Protocol):
    """What the person wrote about whom they write to (fast/mine.py)."""

    def address_of(self, name: str) -> str | None: ...

    def last_to(self) -> str: ...

    def trusts(self, address: str) -> bool: ...


@dataclass(frozen=True)
class New:
    """A new message to open. `left_out`: an address in the request that the
    person did not write (it was heard), so it is not filled in. `unknown`:
    a name nothing is kept for; SAME when it was "the same address" and no
    address was filled in before."""

    link: str
    address: str = ""
    name: str = ""
    left_out: str = ""
    unknown: str = ""
    subject: str = ""
    body: str = ""


SAME = "\x00same"


def _f(said: str) -> frozenset[str]:
    return frozenset(fold(w) for w in said.split())


_GMAIL = _f("جيميل الجيميل gmail")
_WRITE = _f("اكتب اكتبي واكتب واكتبي ارسل ارسلي وارسل ابعث وابعث ابعت وابعت جهز وجهز سوي انشئ write send compose")
_MESSAGE = _f("رساله الرساله ايميل الايميل ايميلا بريد البريد message email mail")
_OTHER = _f(
    "ادخل ادخلي افتح افتحي روح روحي على علي ع في من و الى الي ل لي جديده جديد لو سمحت ممكن "
    "open go to in on the a an new and please"
)
_TO = _f("الى الي ل to")
MAX_NAME_WORDS = 4  # "إلى سامي الأحمد sami@example.com": the name is not used, the address is
# What opens the subject, and what opens the text. A marker of two words
# ("اكتب فيها") is written with its space.
_SUBJECT = _f("عنوانه عنوانها بعنوان العنوان موضوعه موضوعها بموضوع الموضوع subject titled")
_BODY = _f("محتواها محتواه المحتوي نصها نصه النص نص فيها saying body")
_BODY_2 = {(fold(a), fold(b)) for a in "اكتب اكتبي قل قول قولي".split() for b in "فيها فيه".split()} | {
    (fold(a), fold(b)) for a in "اكتب اكتبي".split() for b in "له لها".split()
}
_BODY_2 |= {("that", "says"), ("and", "say"), ("with", "text")}
# "قول له إنه ...": what to tell them, for the planner to word.
_TELL = {(fold(a), fold(b)) for a in "قل قول قولي".split() for b in "له لها".split()}
# What to do with the message, said right after the name: never a part of it
# ("اكتب ايميل لمديري اطلب اجازة يومين").
_BRIEF = _f(
    "اطلب اطلبي اعتذر اعتذري اشكر اشكري اشكره اشكرها اخبره اخبرها خبره خبرها بلغه بلغها ابلغه ابلغها ذكره ذكرها اساله "
    "اسالها اسال اعزمه اعزمها اعزم ادعوه ادعوها هنيه هنيها بارك استاذن استاذنه وضح اشرح asking telling thanking"
)
# The text has to be thought up: not these words themselves.
_MADE_UP = _f(
    "عن حول بخصوص عندك كلام قائمه قصيده قصه مقال ملخص تلخيص اقتراح افتراضي افتراضيه about list poem story summary"
)
_FILL = _f("هو هي is")
# A second job after the text ("... وبعدين أرسلها"): the planner's, and the
# send is asked about there.
_THEN = _f("وبعدين بعدين ثم وارسلها وارسله ارسلها ارسله وابعثها وابعتها then")
_SEND_LAST = _f("وارسل ارسل وابعث send")  # as the last word: "... ونصه مرحبا وارسل"
_SAME = _f("نفس same")
_SAME_WHAT = _MESSAGE | _f("العنوان عنوان الشخص المستلم address person recipient one")
MAX_SAME_WORDS = 8  # "نفس البريد اللي ارسلنا له المره الماضيه"
COMPOSE = GMAIL_COMPOSE


def is_compose(link: str) -> bool:
    """A link `compose` made: its text is the person's, as typed text is."""
    return link.lower().startswith(("mailto:", COMPOSE))


def _field(text: str, *, lines: bool = False) -> str:
    """`text` for one field of the link: no control or invisible character,
    and line breaks only where `lines` allows them."""
    text = text.replace("\r\n", "\n").replace("\r", "\n").strip()
    if not lines:
        text = " ".join(text.split())
    text = text.replace("\t", " ")
    return "".join(c for c in text if c == "\n" or c.isprintable())


def _joined(address: str, subject: str, body: str, raw: bool) -> str:
    # Letters of other alphabets may stay as they are: six times shorter
    # than their escapes, and the browser writes the escapes itself.
    keep = lambda c: raw and ord(c) > 127 and unicodedata.category(c)[0] in "LMN"  # noqa: E731
    write = lambda v: "".join(c if keep(c) else quote(c, safe="") for c in v)  # noqa: E731
    pairs = (("to", address), ("su", subject), ("body", body))
    return COMPOSE + "".join(f"&{key}={write(value)}" for key, value in pairs if value)


def link(address: str, subject: str, body: str) -> str | None:
    """Gmail's compose page with these fields filled in: the one place that
    builds it. None when it is too long to open (Windows counts bytes)."""
    fields = _field(address), _field(subject), _field(body, lines=True)
    return next((x for raw in (False, True) if len((x := _joined(*fields, raw)).encode()) <= MAX_LINK_CHARS), None)


def fits(address: str, subject: str, body: str) -> int:
    """How many characters of `body` such a link can hold."""
    low, high = 0, len(body)
    while low < high:
        mid = (low + high + 1) // 2
        low, high = (mid, high) if link(address, subject, body[:mid]) is not None else (low, mid - 1)
    return low


def _marker(f: list[str], i: int) -> tuple[str, int] | None:
    """("subject" | "body", how many words) of the marker at word i."""
    word = f[i].removeprefix("و") if len(f[i]) > 2 else f[i]
    if i + 1 < len(f) and ((word, f[i + 1]) in _BODY_2 or (f[i], f[i + 1]) in _BODY_2):
        return "body", 2
    if word in _SUBJECT:
        return "subject", 1
    if word in _BODY:
        return "body", 1
    return None


def _tells(f: list[str], i: int) -> bool:
    return i + 1 < len(f) and (f[i].removeprefix("و"), f[i + 1]) in _TELL


# "صديقي محمد" is kept as "محمد" as well.
_RELATION = _f(
    "صديقي صديقتي صاحبي صاحبتي اخوي اخي اختي زميلي زميلتي مديري مديرتي ابوي امي عمي خالي استاذي دكتوري الاستاذ استاذ "
    "الدكتور دكتور المهندس مهندس my friend brother sister boss manager colleague mr mrs ms dr"
)


def kept(people: People | None, name: str) -> str:
    """The address kept for `name`, also without the relation said with it."""
    if people is None or not name:
        return ""
    if found := people.address_of(name):
        return found
    words = name.split()
    while len(words) > 1 and fold(words[0]) in _RELATION:
        words = words[1:]
        if found := people.address_of(" ".join(words)):
            return found
    return ""


_NOTE = _f("رساله الرساله message")  # a message that may go by any app
# Words that begin with "ل" and name nobody.
_NOBODY = _f("لا لو لكن لان لانه لانها لما ليش لازم لسا لسه لين ليه لي لنا لك له لها لهم لحد لحظه لاحقا للعمل للشغل")
_ENDS = _MADE_UP | _BRIEF | _f("ان انه انها اني فيها محتواها نصها موضوعها saying that and about تقول يقول")


def receiver(text: str) -> str:
    """The person a message is for, when the request says "message" and names
    neither a mail nor any other place it goes by; else "". The caller has
    seen that no app is named (writing.py `where`)."""
    said = [w for w in text.split() if w.strip(_EDGES)]
    raw = [w.strip(_EDGES) for w in said]
    f = [fold(w) for w in raw]
    if set(f) & _THEN:
        return ""
    verb = next((i for i, x in enumerate(f) if x in _WRITE or x.startswith("اكتبل")), None)
    noun = next((i for i, x in enumerate(f) if x in _NOTE), None)
    if verb is None or noun is None or noun < verb or noun - verb > 5:
        return ""
    known = _WRITE | _MESSAGE | _OTHER | _GMAIL
    name: list[str] = []
    end = len(f)
    for i in range(verb + 1, min(len(f), noun + 6)):
        if _marker(f, i) or _tells(f, i) or f[i] in _ENDS:
            return ""  # the text began and nobody was named
        if f[i] in _TO and f[i] != "ل" and i + 1 < len(f):
            name, end = [], i + 1
            break
        lead = next((p for p in ("لل", "ل") if f[i].startswith(p) and len(f[i]) > len(p) + 1), "")
        if lead and f[i] not in known | _NOBODY and is_arabic(f[i]):
            name, end = [("ال" if lead == "لل" else "") + raw[i][len(lead) :]], i + 1
            break
    else:
        return ""
    for i in range(end, len(f)):
        if _marker(f, i) or _tells(f, i) or f[i] in _ENDS or f[i] in _NOTE or f[i].removeprefix("و") in _BRIEF:
            break
        if f[i] in _PLACE or len(name) == MAX_NAME_WORDS:
            return ""  # "لمحمد على ...": where it goes, or no plain name
        name.append(raw[i])
        if said[i][-1] in "،,.:؛":
            break  # "إلى سامي، ..."
    return " ".join(name)


_PLACE = _f("في على علي ب عبر من مع in on by via through with from")


def compose(text: str) -> tuple[str, str, bool] | None:
    """(link, address or "", in Gmail) for a request to write a message, with
    every written address taken as the person's own. None for anything else."""
    got = new(text)
    return None if got is None or got.unknown else (got.link, got.address, True)


def _name(head: list[str], raw: list[str]) -> tuple[int, str] | None:
    """(where the words about the receiver begin, the name) for "... إلى سامي
    الأحمد" and "... لسامي" at the end of `head`; None when no name is there."""
    known = _GMAIL | _WRITE | _MESSAGE | _OTHER
    to = max((i for i, x in enumerate(head) if x in _TO), default=None)
    if to is not None and 0 < len(head) - to - 1 <= MAX_NAME_WORDS:
        words = raw[to + 1 : len(head)]
        if not set(head[to + 1 :]) & known:
            return to, " ".join(words)
    # "لسامي": the "to" is written onto the name.
    at = next((i for i, x in enumerate(head) if x not in known), None)
    if at is not None and len(head) - at <= MAX_NAME_WORDS and not set(head[at:]) & known:
        first = raw[at]
        for lead in ("لل", "ل"):
            if first.startswith(lead) and len(first) > len(lead) + 1 and head[at] not in _NOBODY:
                rest = ("ال" if lead == "لل" else "") + first[len(lead) :]
                return at, " ".join([rest, *raw[at + 1 : len(head)]])
    return None


def new(text: str, people: People | None = None) -> New | None:
    """The message a request asks for: to one address or one kept name, with
    a subject, with a text, or several of them. None for anything else.
    Without `people` every written address is the person's own and no name
    is known."""
    found = _ADDRESS.findall(text)
    folded = [fold(w.strip(_EDGES)) for w in text.split() if w.strip(_EDGES)]
    if len(found) > 1 or set(folded) & _THEN or (folded and folded[-1] in _SEND_LAST and len(folded) > 3):
        return None
    address = found[0] if found else ""
    said = [w for w in text.split() if w.strip(_EDGES)]  # as it was said: the text keeps its marks
    raw = [w.strip(_EDGES) for w in said]
    f = [w if w == address else fold(w) for w in raw]
    at = f.index(address) if address in f else None
    if address and at is None:
        return None  # the address is glued to other letters
    first = next((i for i in range(len(f)) if i != at and _marker(f, i)), len(f))
    text_at = next((i for i in range(len(f)) if (m := _marker(f, i)) and m[0] == "body"), len(f))
    if any(_tells(f, i) for i in range(text_at)):
        return None  # to be worded: the planner's
    head = f[: min(first, at if at is not None else first)]
    if at is not None and at > first:
        return None  # "... نصها كذا وأرسلها إلى ...": the planner's
    name = unknown = ""
    if at is not None:
        # "إلى سامي الأحمد sami@example.com": a few words of a name before it.
        to = max((i for i, x in enumerate(head) if x in _TO), default=None)
        if to is not None and 0 < len(head) - to - 1 <= MAX_NAME_WORDS:
            name = " ".join(raw[to + 1 : len(head)])
            head = head[: to + 1]
    elif (same := next((i for i, x in enumerate(head) if x in _SAME), None)) is not None:
        # "نفس البريد اللي أرسلنا له": the last address that was filled in.
        if not (same + 1 < len(head) and head[same + 1] in _SAME_WHAT and len(head) - same <= MAX_SAME_WORDS):
            return None
        head = head[:same]
        address = people.last_to() if people is not None else ""
        unknown = "" if address else SAME
    elif (who := _name(head, raw)) is not None:
        if {w for x in head[who[0] :] for w in (x, x.removeprefix("و"))} & (_MADE_UP | _BRIEF):
            return None
        head, name = head[: who[0]], who[1]
        address = kept(people, name)
        unknown = "" if address else name
    if not head or not set(head) <= _GMAIL | _WRITE | _MESSAGE | _OTHER:
        return None
    if not set(head) & _WRITE or not set(head) & (_MESSAGE | _GMAIL):
        return None
    fields = {"subject": "", "body": ""}
    i = (at + 1) if at is not None else first
    if i < len(f) and _marker(f, i) is None:
        return None  # words after the address that are not the message: the planner's
    while i < len(f):
        kind, n = _marker(f, i)
        i += n
        while i < len(f) and f[i] in _FILL:
            i += 1
        # The subject ends where the text begins; the text runs to the end,
        # or to a "وعنوانها" after it.
        end = next(
            (
                k
                for k in range(i + 1, len(f))
                if (m := _marker(f, k)) and m[0] != kind and (kind == "subject" or f[k].startswith("و"))
            ),
            len(f),
        )
        if fields[kind] or end == i:
            return None
        if kind == "body" and set(f[i:end]) & _MADE_UP:
            return None
        fields[kind] = " ".join(said[i:end]).strip(' "«»' if kind == "body" else _EDGES)
        i = end
    left_out = ""
    if at is not None and people is not None and not people.trusts(address):
        address, left_out = "", address  # heard, not written: never filled in
    if not (address or fields["subject"] or fields["body"] or left_out or unknown):
        return None  # a plain "new email" is the catalogue's
    page = link(address, fields["subject"], fields["body"])
    if page is None:
        return None
    return New(page, address, name, left_out, unknown, fields["subject"], fields["body"])


def with_draft(got: New, subject: str, body: str) -> New:
    """`got`, which names only whom it is for, with the subject and the text
    of the message that was opened just before it without a receiver."""
    page = link(got.address, subject, body)
    if page is None:
        return got
    return New(page, got.address, got.name, got.left_out, got.unknown, subject, body)


def told(got: New, arabic: bool) -> str:
    """What the person has to hear about the receiver, or "" (nothing was
    left out)."""
    if got.left_out:
        return (
            f"فتحت الرسالة بدون مستلم. العنوان «{got.left_out}» سمعته وما شفته مكتوب، فما كتبته. "
            "اكتبه بيدك في خانة المستلم، أو احفظه في ذاكرتي باسم صاحبه."
            if arabic
            else f"The message is open without a receiver. I only heard “{got.left_out}” and never saw it written, "
            "so I did not fill it in. Type it into To yourself, or keep it in My memory under the person's name."
        )
    if got.unknown == SAME:
        return (
            "فتحت الرسالة بدون مستلم: ما عندي عنوان سابق مكتوب. اكتبه بيدك في خانة المستلم."
            if arabic
            else "The message is open without a receiver: I have no earlier written address. Type it into To yourself."
        )
    if got.unknown:
        return (
            f"فتحت الرسالة بدون مستلم: ما عندي عنوان «{got.unknown}». اكتبه بيدك في خانة المستلم، "
            f"أو اكتب لي مرة: ايميل {got.unknown} هو، وبعده العنوان."
            if arabic
            else f"The message is open without a receiver: I have no address for “{got.unknown}”. Type it into To "
            f"yourself, or type to me once: {got.unknown}'s email is, then the address."
        )
    return ""
