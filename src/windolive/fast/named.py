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
from .files import _BAD, CALLED, _COPY, _FILE, _MOVE, _PASTE, _PLAYS, _THIS, _f, _place, _without_pronoun
from .matcher import Words, _second_job, without_open_mark
from .text import fold, stem

FOLDER = _f("مجلد المجلد فولدر الفولدر folder")
_INTO = _f("الى الي ل لي to into onto")  # these can only say where it goes
_AT = _f("في ب داخل جوا جوه على علي عند in inside on")
_FROM = _f("من from")
_THAT = _f("اللي الي الموجود الموجوده موجود that which")
_MINE = _f("the my a لي")
# "ملف الوورد", "ملف pdf": what kind it is, not its name.
_KIND = _f("الوورد وورد الورد word اكسل الاكسل excel بوربوينت البوربوينت powerpoint pdf النص نصي txt")
_SEVERAL = _f("ملفات الملفات ملفاتي صور الصور files photos pictures")
_NEW = _f("جديد جديده new")
_NAMELESS = _FILE | _THIS | _KIND | _NEW | FOLDER | _f("كل جميع all الاخير الاخيره last آخر")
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
    return without_open_mark(w.text[w.spans[i][0] : end].strip(" .،,؟?!"))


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
    nouns = FOLDER | (_f("ملف الملف") if loose else set())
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
        if i < j and f[i] in CALLED:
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
    # "مجلد الصور داخل ون درايف": the one there, not the user's own Pictures.
    name = (root != "Files" and _known(["مجلد", *f[i:j]])) or _name(w, i, j)
    return f"{root}/{name}" if name else ""


def places(w: Words) -> list[str]:
    """Every folder the request names as a place ("على سطح المكتب", "في مجلد
    الرحلة"), as the lines write it."""
    f, out = w.folded, []
    for i in range(len(f)):
        glued = len(f[i]) > 3 and f[i][0] in "بل"
        if not (f[i] in _AT | _INTO or glued):
            continue
        for j in range(min(len(f), i + 6), i, -1):
            if found := folder(w, i, j):
                out.append(found)
                break
    return list(dict.fromkeys(out))


def inside(written: str, said: list[str]) -> bool:
    """Is the folder a line writes one of those, or in one of them?"""
    path = written.strip().lower()
    return any(same_folder(p, written) or path.startswith(p.lower() + "/") for p in said)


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
    while i < j - 1 and f[i] in (_FILE | _KIND | CALLED if i == start else _KIND | CALLED):
        i += 1
    if all(x in _FILE | _THIS | _KIND for x in f[i:j]):
        # "هذا الملف" is the selected one; "مجلد الصور" may be Pictures.
        if at or not any(x in _THIS or x.startswith("ال") for x in f[i:j]) or f[i - 1] in FOLDER:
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


_RENAMES = _f("غير غيري غيرلي بدل بدلي عدل عدلي تغيير change")
_RENAME = _f("rename")
_ITS_NAME = _f("اسم name")
_NAMES_AGAIN = _f("سم سمي سمه تسميه التسميه")
# Things with a name that are no files: their name is a setting.
_NO_FILE = _f(
    "الجهاز جهازي الكمبيوتر كمبيوتري اللابتوب لابتوبي البروفايل بروفايلي الحساب حسابي المستخدم الشبكه شبكتي البلوتوث "
    "الواي القروب المجموعه القناه الجروب computer pc laptop profile account user network bluetooth wifi group channel"
)


def renames(w: Words) -> str:
    """ "غيّر اسم التقرير إلى التقرير النهائي" as `window rename_file` takes it:
    "Files/التقرير > التقرير النهائي", or the new name alone for the file that
    is selected. "" when it is not that, or could be read in two ways."""
    f = w.folded
    if not 4 <= len(f) <= MAX_WORDS or any(x in catalog.NEGATIONS for x in f) or set(f) & _NO_FILE:
        return ""
    i = 1
    while i < len(f) and f[i] in _MINE:
        i += 1
    if f[0] in _RENAMES and i < len(f) and f[i] in _ITS_NAME:
        i += 1
    elif f[0] in _f("اعد عيد اعاده") and i < len(f) and f[i] in _NAMES_AGAIN:
        i += 1
    elif f[0] not in _RENAME:
        return ""
    while i < len(f) and f[i] in _f("of the"):
        i += 1
    into = [k for k in range(i + 1, len(f)) if f[k] in _f("الى الي ل to into") and f[k - 1] not in _THAT]
    if len(into) != 1 or not (new := _name(w, into[0] + 1, len(f))) or ">" in new or "/" in new:
        return ""
    j = into[0]
    if (what := _source(w, i, j)) is None:
        # "the name of" says that it is a file, whatever its kind.
        if not (name := _name(w, i, j)):
            return ""
        what = ("", name)
    at, name = what
    return f"{at or 'Files'}/{name} > {new}" if name else new


_DELETE = _f("احذف احذفي احذفلي حذف تحذف delete")
# "امسح", "شيل", "remove" are said of many things (text, icons, a window):
# a file only when the word "file" or "folder" is there.
_DELETE_A_FILE = _f("امسح امسحي امسحلي شيل شيلي ارم ارمي remove erase trash")
# "This one", which only the screen can tell: the selection, and nothing named.
_POINTS = _f("هذا هذه هاذا هذي هاذي ذا دا دي ده this these selected selection المحدد المحدده المحددين المختار المختاره")
DELETE_WORDS, FILE_WORDS, THIS_WORDS = _DELETE | _DELETE_A_FILE, _FILE - _POINTS, _POINTS
_NO_FILES = _f("الايقونات ايقونات الايقونه ايقونه icons icon الكلام النص الكلمه السطر text word line")
_FOR_GOOD = _f("نهائيا نهائي للابد تماما بالكامل permanently forever completely")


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
    if set(f) & _NO_FILES or (f[0] in _DELETE_A_FILE and not (i < j and f[i] in FOLDER | _A_FILE)):
        return ""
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
    if f[i] in FOLDER or f[-1] == "folder":
        place = folder(w, i, len(f))
        return place if "/" in place else ""
    if f[i] not in _A_FILE:
        return ""
    if f[i].isascii() and not (i + 1 < len(f) and f[i + 1] in CALLED):
        return ""  # "open file explorer"
    if (what := _source(w, i, len(f))) is None or not what[1]:
        return ""
    return f"{what[0] or 'Files'}/{what[1]}"


# ------------------------------------------------------------ the latest one

LATEST = "<latest>"  # in a line: the file that `window latest_file` found just before
_LATEST = _f("اخر احدث اجدد last latest newest")
_LATEST_AFTER = _f("الاخير الاخيره")
_LATEST_KINDS = {
    "screenshot": _f("لقطه اللقطه لقطات شاشه الشاشه للشاشه سكرين شوت سكرينشوت screenshot screen shot"),
    "image": _f("صوره الصوره photo picture image"),
    "video": _f("فيديو الفيديو مقطع المقطع video clip"),
    "audio": _f("اغنيه الاغنيه صوتي الصوتي song audio"),
    "pdf": _f("pdf بي دي اف"),
    "word": _f("وورد الوورد ورد الورد word"),
    "excel": _f("اكسل الاكسل excel"),
    "document": _f("مستند المستند وثيقه الوثيقه document"),
    "file": _f("ملف الملف file"),
}
_KINDS_AR = {
    "screenshot": "لقطة", "image": "صورة", "video": "فيديو", "audio": "ملف صوتي", "pdf": "ملف PDF",
    "word": "ملف وورد", "excel": "ملف إكسل", "document": "مستند", "file": "ملف",
}  # fmt: skip
_TOOK = _f("اخذتها اخذته خذيتها صورتها صورته سويتها سويته حفظتها حفظته عندي i took saved made have")
_LOADED = _f("نزلتها نزلته نزلت حملتها حملته حملت downloaded")
_SELECTS = _f("حدد حددي حددلي اختر اختار اختاري select highlight")
_ASKS = _f("وش ايش شو ايه وشو ما متي what whats when")
_ABOUT_IT = _f(
    "هي هو كانت كان اسمها اسمه واسمها واسمه وتاريخها وتاريخه تاريخها تاريخ وقتها وقته ووقتها ووقته ومتي متي "
    "is was s its name and date time the"
)


def _the_latest(w: Words, i: int, j: int, about: frozenset = frozenset()) -> str:
    """ "FOLDER/KIND" of "آخر صورة في التنزيلات" (the words i..j), as `window
    latest_file` takes it, else "". Every word has to fit: "آخر 3 صور" and
    "آخر صورة للرحلة" are something else."""
    f, at = w.folded, ""
    for k in range(i + 1, j):
        if (f[k] in _AT | _FROM or f[k][:1] == "ب") and (at := folder(w, k + (f[k] in _FROM), j)):
            j = k
            break
    said = [x for x in f[i:j] if x not in _MINE | _THAT | about]
    if not said or not (said[0] in _LATEST or said[-1] in _LATEST_AFTER):
        return ""
    loaded = bool(set(said) & _LOADED)
    said = [x for x in said if x not in _LATEST | _LATEST_AFTER | _TOOK | _LOADED]
    kinds = [k for k, names in _LATEST_KINDS.items() if set(said) & names]
    if not said or not all(any(x in names for names in _LATEST_KINDS.values()) for x in said):
        return ""
    if len(kinds) == 2 and kinds[1] in ("file", "document"):
        kinds.pop()  # "آخر ملف وورد"
    if kinds == ["screenshot", "image"]:
        kinds.pop()  # "صورة الشاشة"
    if len(kinds) != 1:
        return ""
    if kinds == ["file"] and not at and not loaded:
        return ""  # "افتح آخر ملف": the last one made, or the last one worked on?
    return f"{at or ('Downloads' if loaded else 'Files')}/{kinds[0]}"


def latest(w: Words) -> tuple[str, str, str] | None:
    """(what to do with it, "FOLDER/KIND", where it goes) of "افتح آخر صورة",
    "حدد آخر لقطة", "انقل آخر ملف من التنزيلات إلى سطح المكتب", "وش آخر صورة
    وتاريخها": Windows knows which file is the newest, no model has to look
    for it (0.9.18 selected one that was a year old)."""
    f = w.folded
    if not 2 <= len(f) <= MAX_WORDS or any(x in catalog.NEGATIONS - _ASKS for x in f):
        return None
    verb = next((v for v in (f[0], _without_pronoun(f[0])) if v in _MOVE | _COPY), "")
    if verb == f[0]:
        for j in range(3, len(f)):
            into = f[j] in _INTO | _AT or (f[j][:1] == "ل" and len(f[j]) > 3)
            if into and (to := folder(w, j, len(f))) and (what := _the_latest(w, 1, j)):
                return ("copy_files" if verb in _COPY else "move_files"), what, to
        return None
    if f[0] in _SELECTS:
        do = "select_file"
    elif f[0] in _DELETE | _DELETE_A_FILE:
        do = "delete_files"
    elif f[0] in catalog.OPEN_VERBS or f[0] in _PLAYS:
        do = "open"
    elif f[0] in _ASKS:
        what = _the_latest(w, 1, len(f), _ABOUT_IT)
        return ("", what, "") if what else None
    else:
        return None
    what = _the_latest(w, 1, len(f))
    return (do, what, "") if what else None


def latest_label(what: str, ar: bool) -> str:
    kind = what.rpartition("/")[2]
    return f"آخر {_KINDS_AR.get(kind, 'ملف')}" if ar else f"the latest {kind}"


def about_latest(w: Words) -> bool:
    """Does a longer request speak of a latest file ("افتح آخر صورة وارسلها")?"""
    f = w.folded
    kinds = frozenset().union(*_LATEST_KINDS.values())
    return any(
        (x in _LATEST and f[i + 1] in kinds) or (x in kinds and f[i + 1] in _LATEST_AFTER) for i, x in enumerate(f[:-1])
    )


_TAKES = _f("خذ خذلي خذي خد خود اخذ سوي سو اعمل اعملي صور صورلي صوري التقط take capture make")
_SAVED_AT = re.compile(r"^و?(?:احفظ|حط|خل|ضع|انقل)(?:ها|ه|يها|يه)$")


def screenshot_to(w: Words) -> str:
    """The folder of "خذ لقطة شاشة واحفظها على سطح المكتب", else ""."""
    f = w.folded
    shot = _LATEST_KINDS["screenshot"]
    k = next((k for k in range(2, len(f)) if _SAVED_AT.match(f[k])), None)
    if k is None and "save" in f[2:]:
        k = f.index("save")
    if k is None or f[0] not in _TAKES:
        return ""
    if not set(f[1:k]) & shot or not set(f[1:k]) <= shot | _LATEST_KINDS["image"] | _MINE | _f("and a و ثم"):
        return ""
    i = k + 1 + (k + 1 < len(f) and f[k] == "save" and f[k + 1] == "it")
    return folder(w, i, len(f))


_DOCUMENT = _f(
    "ملاحظه الملاحظه ملاحظات تقرير التقرير مستند المستند صوره الصوره فيديو الفيديو فاتوره الفاتوره عرض العرض جدول الجدول "
    "كتاب الكتاب درس الدرس note report document photo picture video invoice presentation spreadsheet"
)


def one_to_open(w: Words) -> str:
    """The file or folder that a part of a longer request opens by its name
    ("افتح ملاحظة 1 واقرأ اللي فيها"), as `open` takes it, else ""."""
    f = w.folded
    end = next((k for k in range(2, len(f)) if f[k].startswith("و") and not f[k].startswith("وال")), len(f))
    if found := opens(w.take(0, end)):
        return found
    if f and f[0] in catalog.OPEN_VERBS and end >= 3 and f[1] in _DOCUMENT and (name := _name(w, 1, end)):
        return f"Files/{name}"
    return ""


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


__all__ = [
    "deletes",
    "folder",
    "moves",
    "note_text",
    "opens",
    "records_for",
    "renames",
    "same_folder",
    "seconds",
    "written_next",
]
