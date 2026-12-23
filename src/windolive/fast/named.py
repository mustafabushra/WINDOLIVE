"""Files and folders by the names the user gave them.

* "انقل ملف الميزانية من سطح المكتب إلى مجلد الرحلة" ->
  `window move_files "Desktop/الميزانية > Files/الرحلة"`
* "انسخ هذا الملف لمجلد الشغل اللي على سطح المكتب" ->
  `window copy_files "Desktop/الشغل"` (the files selected in front)
* "افتح مجلد الرحلة", "open the folder Work" -> `open "Files/Work"`

`Files/NAME` is a folder or file of that name wherever it is among the user's
own folders; the client finds it, and asks when several have the name.

A name may hold any word ("لا تنسى", "من وإلى"), so what is a name is told
from where it stands: between the words that say where from and where to. A
name with another command in it is not taken: that request is the planner's.
"""

from __future__ import annotations

import re

from . import catalog
from .files import _BAD, _COPY, _FILE, _MOVE, _PASTE, _THIS, _f, _place, _without_pronoun
from .matcher import Words, _second_job
from .text import fold, stem

_FOLDER = _f("مجلد المجلد فولدر الفولدر folder")
_INTO = _f("الى الي ل لي to into onto")  # these can only say where it goes
_AT = _f("في ب داخل جوا جوه على علي عند in inside on")
_FROM = _f("من from")
_THAT = _f("اللي الي الموجود الموجوده موجود that which")
_MINE = _f("the my a لي")
_CALLED = _f("اسمه اسمها باسم بعنوان called named")
# "ملف الوورد", "ملف pdf": what kind it is, not its name.
_KIND = _f("الوورد وورد الورد word اكسل الاكسل excel بوربوينت البوربوينت powerpoint pdf النص نصي txt")
_SEVERAL = _f("ملفات الملفات ملفاتي صور الصور files photos pictures")
_NEW = _f("جديد جديده new")
_NAMELESS = _FILE | _THIS | _KIND | _NEW | _FOLDER | _f("كل جميع all الاخير الاخيره last آخر")
MAX_WORDS = 25
MAX_NAME = 80


def _name(w: Words, i: int, j: int) -> str:
    """The name the words i..j are, "" when they are none, or hold more than
    a name."""
    if not i < j or all(x in _NAMELESS for x in w.folded[i:j]):
        return ""
    if any(x in catalog.SEQUENCE | _THAT or _second_job(x) for x in w.folded[i:j]):
        return ""
    if any(x.startswith("و") and not x.startswith("وال") and len(x) >= 4 for x in w.folded[i + 1 : j]):
        return ""  # "التقرير ولخصه": a second job, in a verb nobody listed
    name = _written(w, i, j)
    return name if name and len(name) <= MAX_NAME and not _BAD.search(name) else ""


def _written(w: Words, i: int, j: int) -> str:
    """The words i..j just as they were said, politeness in them included:
    "مرحبا يا صديقي"."""
    end = w.spans[j - 1][1]
    while end < len(w.text) and not w.text[end].isspace():
        end += 1  # the signs after the last word
    return w.text[w.spans[i][0] : end].strip(" .،,؟?!")


def _known(f: list[str]) -> str:
    """One of the six folders every user has."""
    if f and f[-1] in _f("الخارجي الرئيسي نفسه"):  # "سطح المكتب الخارجي": not the one inside a folder
        f = f[:-1]
    return _place(f)


def folder(w: Words, i: int, j: int, loose: bool = False) -> str:
    """The folder the words i..j name, as the lines write it, else "".
    `loose`: where only a folder can be meant (the place a file is saved in),
    "ملف التجربة" is one too, as many people call a folder."""
    f = w.folded
    nouns = _FOLDER | (_f("ملف الملف") if loose else set())
    if place := _known(list(f[i:j])):
        return place
    while i < j and f[i] in _INTO | _AT | _MINE:
        i += 1
    if i >= j:
        return ""
    if place := _known(list(f[i:j])):
        return place
    if f[i] in nouns or (f[i][:1] in "بل" and f[i][1:].removeprefix("ل") in nouns):
        i += 1
        if i < j and f[i] in _CALLED:
            i += 1
        if place := _known(list(f[i:j])):
            return place
    elif f[j - 1] == "folder":  # "the Work folder"
        j -= 1
    else:
        return ""  # "to Ahmed" is no folder
    root = "Files"
    for k in range(i + 1, j):
        # "مجلد الرحلة اللي على سطح المكتب", "the folder Trip on the desktop"
        if f[k] not in _THAT | _AT:
            continue
        if place := _known(list(f[k + 1 if f[k] in _THAT else k : j])):
            root, j = place, k
            break
    if any(x in _INTO | _FROM for x in f[i:j]):
        return ""
    name = _name(w, i, j)
    return f"{root}/{name}" if name else ""


def _source(w: Words, i: int, j: int) -> tuple[str, str] | None:
    """(folder or "", name or "") of the thing to move; "" is what is
    selected. None: it cannot be told."""
    f = w.folded
    typed = i < j and f[i] in _FILE
    at = ""
    for k in range(j - 1, i, -1):
        if f[k] in _FROM or (f[k] in _AT and f[k - 1] in _THAT):
            if at := folder(w, k + (f[k] in _FROM), j):
                j = k - (f[k] in _AT)
                break
    start = i
    while i < j - 1 and f[i] in (_FILE | _KIND | _CALLED if i == start else _KIND | _CALLED):
        i += 1
    if all(x in _FILE | _THIS | _KIND for x in f[i:j]):
        # "هذا الملف" is the selected one; "مجلد الصور" may be Pictures.
        if at or not any(x in _THIS or x.startswith("ال") for x in f[i:j]) or f[i - 1] in _FOLDER:
            return None
        return "", ""
    name = _name(w, i, j)
    if not name or not (typed or at):
        return None  # "move Chrome to the left" is about a window
    if not at and f[i - 1] in _SEVERAL:
        return None  # "صور المعرض": which ones, and from where?
    return at, name


def moves(w: Words) -> tuple[str, str] | None:
    """("move_files" | "copy_files", what the line says), or None."""
    f = w.folded
    if not 3 <= len(f) <= MAX_WORDS:
        return None
    verb = f[0] if f[0] in _MOVE | _COPY else _without_pronoun(f[0])
    if verb not in _MOVE | _COPY:
        return None
    i = 1
    while i < len(f) and f[i] in _MINE:
        i += 1
    action = "copy_files" if verb in _COPY else "move_files"
    for j in range(i + (verb == f[0]), len(f)):
        into = f[j] in _INTO or (f[j][:1] == "ل" and len(f[j]) > 3)
        word = f[j].removeprefix("و")
        paste = word != f[j] and (word in _PASTE or _without_pronoun(word) in _PASTE)
        if not (into or paste or f[j] in _AT) or f[j - 1] in _THAT:
            continue
        to = folder(w, j + paste, len(f))
        if not to:
            continue
        if any(x in catalog.NEGATIONS for x in f[j:]):
            return None  # "إلى مجلد الرحلة لا الشغل"
        if not (into or paste) and (since := [k for k in range(i, j) if f[k] in _FROM]):
            if not _known(list(f[since[-1] + 1 : j])):
                return None  # "انقله من مجلد كذا في سطح المكتب": which one is where it goes?
        what = _source(w, i, j) if verb == f[0] else ("", "")
        if what is None:
            return None
        at, name = what
        if at and at == to:
            return None
        return action, f"{at or 'Files'}/{name} > {to}" if name else to
    return None


_DELETE = _f("احذف احذفي احذفلي حذف تحذف delete")
# "امسح", "شيل", "remove" are said of many things (text, icons, a window):
# a file only when the word "file" or "folder" is there.
_DELETE_A_FILE = _f("امسح امسحي امسحلي شيل شيلي ارم ارمي remove erase trash")
# "This one", which only the screen can tell: the selection, and nothing named.
_POINTS = _f("هذا هذه هاذا هذي هاذي ذا دا دي ده this these selected selection المحدد المحدده المحددين المختار المختاره")
DELETE_WORDS, FILE_WORDS, THIS_WORDS = _DELETE | _DELETE_A_FILE, _FILE - _POINTS, _POINTS
_NO_FILES = _f("الايقونات ايقونات الايقونه ايقونه icons icon الكلام النص الكلمه السطر text word line")
_FOR_GOOD = _f("نهائيا نهائي للابد تماما بالكامل permanently forever completely")


def _new_folder(w: Words, i: int, j: int) -> str:
    """Windows calls a folder nobody named "New folder" ("مجلد جديد"), and
    people ask for it by that name: "احذف مجلد جديد", "افتح مجلد مجلد جديد"
    (0.9.14: neither was understood, the model took over, and after the right
    folder it deleted another one). Where it is may follow: "... من سطح
    المكتب". "Files/مجلد جديد", or "" when the words are not that."""
    f, at = w.folded, ""
    for k in range(i + 2, j):
        if f[k] in _FROM | _AT:
            if not (at := folder(w, k + 1, j)):
                return ""
            j = k
            break
    if j - i == 3 and f[i] in _FOLDER:
        i += 1  # "مجلد مجلد جديد": the folder whose name is "مجلد جديد"
    if j - i == 2 and f[i] in _FOLDER and f[i + 1] in _NEW:
        return f"{at or 'Files'}/{_written(w, i, j)}"
    return ""


def deletes(w: Words) -> str:
    """The file or folder "احذف مجلد التجربة نهائياً من سطح المكتب" names, as
    `window delete_files` takes it: "Desktop/التجربة", "Files/التجربة". It goes
    to the Recycle Bin whatever was said, after one question by its name.
    "" for what is selected ("احذف هذا الملف") and for anything that is no
    file: those stay the planner's."""
    f = w.folded
    if not 2 <= len(f) <= MAX_WORDS or f[0] not in DELETE_WORDS or any(x in catalog.NEGATIONS for x in f):
        return ""
    i, j, at = 1, len(f), ""
    while i < j and f[i] in _MINE:
        i += 1
    if set(f) & _NO_FILES or (f[0] in _DELETE_A_FILE and not (i < j and f[i] in _FOLDER | _A_FILE)):
        return ""
    if new := _new_folder(w, i, j):
        return new
    if cut := [k for k in range(i, j) if f[k] in _FOR_GOOD]:
        if cut != list(range(cut[0], cut[-1] + 1)):
            return ""
        if cut[-1] + 1 < j:
            # "... نهائياً من سطح المكتب"
            if f[cut[-1] + 1] not in _FROM or not (at := folder(w, cut[-1] + 2, j)):
                return ""
        j = cut[0]
    if (what := _source(w, i, j)) is None:
        if not at or i >= j or f[i] in _THIS:
            return ""
        what = ("", _name(w, i, j))
    if not what[1] or (at and what[0]):
        return ""
    if (first := fold(what[1].split()[0])).startswith("و") and len(first) >= 4 and not first.startswith("وال"):
        return ""  # "احذف الملف وفرغ السلة": a second job, not a name
    return f"{what[0] or at or 'Files'}/{what[1]}"


_A_FILE = _f("ملف الملف مستند المستند file document")
_RESTORE = _f("استرجع استرجعلي استرجعي رجع رجعلي رجعي ارجع استعد استعيد restore recover")
_BIN = _f("سله السله المحذوفات محذوفات اعاده التدوير the recycle bin trash")


def restores(w: Words) -> str:
    """The thing "استرجع مجلد الرحلة من سلة المحذوفات" names, as `window
    undelete` takes it: its name, as said. "" when the words are not that
    (0.9.14: the model opened the bin and right-clicked by guessing)."""
    f = w.folded
    if not 4 <= len(f) <= 12 or f[0] not in _RESTORE or any(x in catalog.NEGATIONS for x in f):
        return ""
    j = next((k for k in range(2, len(f) - 1) if f[k] in _FROM and all(x in _BIN for x in f[k + 1 :])), 0)
    i = 1
    while i < j and f[i] in _MINE:
        i += 1
    if j - i == 3 and f[i] in _FOLDER and f[i + 1] in _FOLDER:
        i += 1  # "مجلد مجلد جديد"
    if not (j - i == 2 and f[i] in _FOLDER and f[i + 1] in _NEW) and i < j and f[i] in _FOLDER | _A_FILE:
        i += 1
    if not 1 <= j - i <= 5 or f[i] in _THIS or any(x in _FROM | _AT for x in f[i:j]):
        return ""
    if any(x.startswith("و") and len(x) >= 4 and not x.startswith("وال") for x in f[i:j]):
        return ""  # a second job, not a name
    return _written(w, i, j)


def opens(w: Words) -> str:
    """The folder or file "افتح مجلد الرحلة" names, as `open` takes it."""
    f = w.folded
    if not 3 <= len(f) <= 14 or f[0] not in catalog.OPEN_VERBS:
        return ""
    i = 1
    while i < len(f) and f[i] in _MINE | _INTO | _AT:
        i += 1
    if i >= len(f):
        return ""
    if new := _new_folder(w, i, len(f)):
        return new
    if f[i] in _FOLDER or f[-1] == "folder":
        place = folder(w, i, len(f))
        return place if "/" in place else ""
    if f[i] not in _A_FILE:
        return ""
    if f[i].isascii() and not (i + 1 < len(f) and f[i + 1] in _CALLED):
        return ""  # "open file explorer"
    if (what := _source(w, i, len(f))) is None or not what[1]:
        return ""
    return f"{what[0] or 'Files'}/{what[1]}"


def same_folder(said: str, written: str) -> bool:
    """Is the folder in a line the one the user said? A longer path, or its
    exact name where they said a part of it, is the same one."""
    if "/" not in said:
        return written.strip().lower() == said.lower()
    if "/" not in written:
        return False
    want = {stem(fold(x)) for x in said.rpartition("/")[2].split()}
    return bool(want & {stem(fold(x)) for x in written.replace("/", " ").split()})


_SECONDS = _f("ثانيه ثواني ثوان second seconds sec")
_MINUTES = _f("دقيقه دقايق دقائق minute minutes min")
_FOR = _f("بعد وبعد لمده مده لين for after")
_STOP = _f("وقف وقفي وقفه وقفيه وقفها اوقف اوقفه اوقفي توقف انهي انهيه سكر سكره خلص stop")
_ITS = _f("التسجيل تسجيل الشاشه it recording the التصوير")
_WHOLE = _f("وحدد حدد الشاشه كامله كامل كلها")
MAX_RECORD_S = 600


def seconds(f: list[str]) -> tuple[int, int, int] | None:
    """(how many seconds, where it starts, where it ends) of "وبعد 10
    ثواني", "لمدة دقيقتين"; None when no time is said."""
    from .numbers import _number

    for k, x in enumerate(f):
        if x in _f("دقيقتين ثانيتين"):
            n, start = (120 if x.startswith("دق") else 2), k
        elif x in _MINUTES and k and f[k - 1] in _f("نص نصف half"):
            n, start = 30, k - 1
        elif x in _SECONDS | _MINUTES:
            for start in (k - 2, k - 1):
                if start >= 1 and (said := _number(f[start:k])) is not None:
                    break
            else:
                start, said = k, 1 if x in _f("ثانيه دقيقه minute second") else None
            if said is None:
                return None
            n = said * (60 if x in _MINUTES else 1)
        else:
            continue
        while start and f[start - 1] in _FOR:
            start -= 1
        return n, start, k + 1
    return None


def records_for(f: list[str], records) -> int | None:
    """How long to record in "سجل الشاشة وبعد 10 ثواني وقف التسجيل"."""
    if not 4 <= len(f) <= 14 or (found := seconds(f)) is None:
        return None
    n, start, end = found
    rest = [x for x in f[end:] if x not in _f("و ثم and then")]
    rest = [x.removeprefix("و") if x.removeprefix("و") in _STOP else x for x in rest]
    if rest and set(rest) <= _WHOLE:
        rest = []  # "... وحدد الشاشة كاملة"
    if rest and not (rest[0] in _STOP and set(rest[1:]) <= _ITS):
        return None
    return n if 1 <= n <= MAX_RECORD_S and records(f[:start]) == "record_start" else None


_WRITE = re.compile(r"^و?(?:اكتب|تكتب|write|type)(?:ي|لي|يلي)?$")
_NOTE = _f("مفكره المفكره نوته ملاحظه النوت notepad note")
_IN_IT = _f("فيها فيه لي in it عليها داخلها")


def note_text(w: Words) -> str:
    """The words to write in "افتح المفكرة واكتب فيها ...", else ""."""
    f = w.folded
    k = next((k for k in range(1, min(len(f), 7)) if _WRITE.match(f[k])), None)
    if k is None or f[0] not in catalog.OPEN_VERBS | _f("سوي انشئ اعمل create make"):
        return ""
    if not set(f[1:k]) & _NOTE or not set(f[1:k]) <= _NOTE | _NEW | _MINE | _f("و and then ثم"):
        return ""
    i = k + 1
    while i < len(f) and f[i] in _IN_IT:
        i += 1
    if i >= len(f) or any(x in catalog.SEQUENCE or _second_job(x) for x in f[i:]):
        return ""
    return _said_text(w, i)


def _said_text(w: Words, i: int) -> str:
    f = w.folded
    text = _written(w, i, len(f))
    asks = _f("عن about قصيده قصه مقال رساله poem story essay letter")
    # "write a poem about ...": the words have to be made up first.
    return text if 0 < len(text) <= 200 and '"' not in text and not set(f[i:]) & asks else ""


def written_next(w: Words) -> str:
    """The words of "واكتبي عليها ..." said right after the part that opened
    the notepad, else ""."""
    f = w.folded
    if len(f) < 2 or not _WRITE.match(f[0]):
        return ""
    i = 1
    while i < len(f) and f[i] in _IN_IT:
        i += 1
    if i >= len(f) or any(x in catalog.SEQUENCE or _second_job(x) for x in f[i:]):
        return ""
    return _said_text(w, i)


__all__ = ["deletes", "folder", "moves", "note_text", "opens", "records_for", "same_folder", "seconds", "written_next"]
