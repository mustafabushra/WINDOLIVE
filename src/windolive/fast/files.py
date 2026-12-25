"""Files, the Recycle Bin and recording the screen: jobs Windows does itself.

* "ضع الملف على سطح المكتب", "قص الملف وحطه في التنزيلات" ->
  `window move_files "Desktop"`: the files selected in the folder in front.
  Files and folders said by name are in named.py.
* "فرغ سلة المحذوفات" -> `window empty_bin`: one question, from the gate.
* "سجل الشاشة فيديو", "وقف التسجيل" -> `window record_start|record_stop`.
* "اخفي أيقونات سطح المكتب" -> `window hide_icons|show_icons`.
* "احفظ المستند على سطح المكتب باسم تقرير" -> `window save_as "Desktop/تقرير"`.
* "ابحث عن واتساب في متجر مايكروسوفت" -> the Store itself, on that search.
* "أرسل التصوير لكلود": about a picture that was just taken (`sends_picture`).

Every word of a request has to be known here, else it is not matched.
"""

from __future__ import annotations

import re

from .text import fold, stem


def _f(words: str) -> frozenset[str]:
    return frozenset(fold(w) for w in words.split())


_FILE = _f(
    "ملف الملف ملفات الملفات ملفي ملفاتي صوره الصوره صور الصور فيديو الفيديو مجلد المجلد فولدر الفولدر "
    "المحدد المحدده المحددين المختار المختاره file files folder photo photos picture pictures video selected selection"
)
_THIS = _f("هذا هذه هذي هاذي هاي ذي ذا دي ده دا هذول ذول the this these that it them اللي الي حددته حددتها محدد محدده")
_FOLDERS = _f("مجلد المجلد فولدر الفولدر")
_MOVE = _f("انقل انقلي نقل تنقل ضع ضعي تضع حط حطي تحط ودي قص قصي تقص move put cut")
_COPY = _f("انسخ انسخي نسخ تنسخ copy")
_PASTE = _f("ضع ضعي حط حطي الصق لصق انقل ودي paste put move")
_TO = _f("في ب داخل علي على الى الي ل in inside into on to onto")
_AND = _f("و ثم بعدين وبعدين and then")
_PRONOUNS = ("هم", "ها", "ه")

_PLACES = {
    "Desktop": "سطح المكتب|المكتب|الديسكتوب|ديسكتوب|desktop",
    "Downloads": "التنزيلات|تنزيلات|التحميلات|الداونلود|downloads",
    "Documents": "المستندات|مستندات|الوثائق|documents",
    "Pictures": "مجلد الصور|pictures folder",
    "Music": "مجلد الموسيقى|music folder",
    "Videos": "مجلد الفيديو|مجلد الفيديوهات|videos folder",
    "Screenshots": "مجلد لقطات الشاشه|لقطات الشاشه|مجلد اللقطات|سكرين شوتس|screenshots|screenshots folder",
    "OneDrive": "ون درايف|الون درايف|وان درايف|onedrive|one drive",
}
_PLACE = {tuple(fold(w) for w in said.split()): name for name, all_ in _PLACES.items() for said in all_.split("|")}


def _place(words: list[str]) -> str:
    """The folder `words` name, with the "to" before it."""
    words = [w for w in words if w not in _f("the my مجلد" if len(words) > 2 else "the my")]
    if words and words[0] in _TO:
        words = words[1:]
    if not words:
        return ""
    first = words[0]
    forms = [first]
    if first.startswith("لل"):
        forms.append("ال" + first[2:])  # "للتنزيلات"
    elif len(first) > 3 and first[0] in "بل":
        forms.append(first[1:])  # "لسطح المكتب", "بالتنزيلات"
    return next((_PLACE[p] for x in forms if (p := (x, *words[1:])) in _PLACE), "")


def _without_pronoun(word: str) -> str:
    return next((word[: -len(p)] for p in _PRONOUNS if word.endswith(p) and len(word) - len(p) >= 2), "")


def place_files(f: list[str]) -> tuple[str, str] | None:
    """("move_files" | "copy_files", the folder), when every word is about
    putting the selected files into one of the user's folders."""
    if len(f) < 2:
        return None
    if f[0] in _MOVE | _COPY:
        verb, i, about = f[0], 1, False
    elif (verb := _without_pronoun(f[0])) in _MOVE | _COPY:
        i, about = 1, True
    else:
        return None
    while i < len(f) and f[i] in _FILE | _THIS:
        if f[i - 1] in _FOLDERS and f[i] in _FILE:
            return None  # "مجلد الصور" is a folder's name, not what is selected
        about, i = True, i + 1
    if not about:
        return None
    # "قص الملف وحطه على ..."
    if i < len(f) and f[i] in _AND:
        i += 1
    if i < len(f):
        second = f[i].removeprefix("و")
        if second in _PASTE or _without_pronoun(second) in _PASTE:
            i += 1
            while i < len(f) and f[i] in _FILE | _THIS:
                i += 1
    to = _place(f[i:])
    return ("copy_files" if verb in _COPY else "move_files", to) if to else None


_WHERE = _f(
    "تسجيل التسجيل فيديو الفيديو انحفظ محفوظ وين وينه وينها وينهم فين فينه فينها راح راحت راحوا صار ملف الملف مجلد المجلد اللي نقلته نقلتها هو هي where is it"
)
_WHERE_ASKS = _f("وين وينه وينها وينهم فين فينه فينها where")
_GONE = _f(
    "ما مو مش لقيته لقيتها لقيت اشوفه اشوفها شايفه شايفها موجود موجوده طلع طلعت ظهر ظهرت هناك هو هي الملف المجلد it is not "
    "there i can't cant find see"
)
_GONE_SAYS = _f("لقيته لقيتها لقيت اشوفه اشوفها شايفه شايفها موجود موجوده there find see")


def where_is_it(f: list[str], last_lines) -> bool:
    """ "وينه؟", "مش موجود", "ما لقيته" right after files were moved."""
    if not any(
        str(x).startswith(
            ("window move_files", "window copy_files", "window rename_file", "window show_moved", "window record_stop")
        )
        for x in last_lines
    ):
        return False
    said = set(f)
    return 0 < len(f) <= 6 and (
        (said <= _WHERE and bool(said & _WHERE_ASKS))
        or (said <= _GONE and bool(said & _GONE_SAYS) and bool(said & _f("ما مو مش not can't cant")))
    )


LATEST = _f("اخر last latest")
_PLAYS = _f("افتح افتحي افتحلي افتحه افتحها فتح شغل شغلي شغله شغلها وريني ورني وريه open play show")
_OF_IT = _f(
    "تسجيل التسجيل تسجيلي فيديو الفيديو شاشه الشاشه للشاشه مقطع المقطع اللي الي سجلته سجلتها سجلناه لي هو هذا الان الحين "
    "screen recording video the my it i recorded that"
)
_MADE = _f("سجلته سجلتها سجلناه recorded")
_VIDEO_ITSELF = _f("تسجيل التسجيل تسجيلي recording")
_SHOWS = _f("وريني ورني وريه show")


def last_recording(f: list[str], last_lines=()) -> bool:
    """ "افتح آخر تسجيل", "شغل الفيديو اللي سجلته"; and right after a recording
    ended, "افتحه" and "افتح تسجيل الشاشة" as well."""
    if not f or len(f) > 7 or f[0] not in _PLAYS or not set(f[1:]) <= _OF_IT | LATEST:
        return False
    rest = set(f[1:])
    if any(str(x).startswith("window record_stop") for x in last_lines):
        return True
    if f[0] in _SHOWS and rest & _VIDEO_ITSELF:
        return True  # "وريني تسجيل الشاشة": there is only the one that was made
    return bool(rest & _VIDEO_ITSELF and rest & LATEST) or bool(rest & _MADE)


_FOLDER_SAID = _f("مجلد المجلد ملف الملف مكان المكان folder place location")
_RECORDINGS = _f("تسجيل التسجيل تسجيلي تسجيلات التسجيلات تسجيلاتي recording recordings")
_SAVED_IN = _f(
    "الذي التي اللي الي تم حفظ انحفظ ينحفظ تنحفظ محفوظ المحفوظ فيه فيها يحتوي يحتوى على حق حقت حقه "
    "شاشه الشاشه للشاشه the my of where was were is are saved in with that holds screen"
)


def recordings_folder(f: list[str]) -> bool:
    """ "افتح مجلد تسجيلات الشاشة", "افتح المجلد الذي تم حفظ تسجيل الشاشة
    فيه": the folder the screen recordings are in, not the video (0.9.16 on a
    laptop: the words after "المجلد" were looked up as a folder's name, then
    the model played the video twice)."""
    if not f or len(f) > 10 or f[0] not in _PLAYS:
        return False
    rest = set(f[1:])
    return bool(rest & _FOLDER_SAID) and bool(rest & _RECORDINGS) and rest <= _FOLDER_SAID | _RECORDINGS | _SAVED_IN


_EMPTY = _f("فرغ فرغي فرغلي افرغ تفرغ افراغ تفريغ فضي فض تفضي نظف نظفي تنظيف امسح empty clear")
_BIN = _f("مجلدات ملفات محتويات سله السله الزباله المهملات المحذوفات القمامه بن recycle bin trash the my لي هذي هذه")
_BIN_NAMES = _f("سله السله المهملات المحذوفات القمامه bin trash")


def empties_bin(f: list[str]) -> bool:
    if len(f) >= 3 and f[0] in _f("سوي اعمل قم قومي"):  # "قم بإفراغ سلة المهملات"
        f = [f[1].removeprefix("ب"), *f[2:]]
    return 2 <= len(f) <= 5 and f[0] in _EMPTY and set(f[1:]) <= _BIN and bool(set(f[1:]) & _BIN_NAMES)


_RECORD = _f("سجل سجلي سجللي سجلي تسجل تسجلي تسجللي صور صورلي تصور record")
_BEGIN = _f("ابدا ابدي ابدئي تبدا شغل شغلي تشغل start begin")
_END = _f("وقف وقفي توقف اوقف اوقفي ايقاف انهي انه خلص اقفل سكر قفل stop end finish")
_OPEN = _f("افتح افتحي افتحلي فتح تفتح open")
_RECORDING = _f("تسجيل التسجيل بتسجيل recording")
_SCREEN = _f("شاشه الشاشه شاشتي screen")
_VIDEO = _f("فيديو الفيديو video")
_PLAYED = _VIDEO | _f("للفيديو بالفيديو مقطع المقطع clip")
# 0.9.19: "كبر شاشة الفيديو" pressed F11 and made the window bigger, and the
# video stayed as it was.
VIDEO_SCREEN = (
    "the user means the video, and that makes only the window bigger. The player has its own full screen button "
    '("Full screen", "ملء الشاشة"): press it by its number in the list. On YouTube, press f does the same once the '
    "player was pressed"
)


def about_a_video(folded: list[str]) -> bool:
    return bool(set(folded) & _PLAYED)


_EXTRA = _f("لي الان الحين دحين هلا من a the my of now")
# "بأداة القصاصة", "وحدد الشاشة كاملة": Windolive's own recorder takes the
# whole screen, which is what these ask for (the Snipping Tool's recorder
# waits for the person to mark an area and press Start).
_TOOL = _f("باداه اداه بادات القصاصه قصاصه القص وحدد حدد كامله كامل كلها snipping tool with whole full entire")


def records(f: list[str]) -> str | None:
    """ "record_start", "record_stop" or None."""
    if not 2 <= len(f) <= 7:
        return None
    rest = set(f[1:])
    known = _SCREEN | _VIDEO | _RECORDING | _EXTRA
    if f[0] in _END:
        return "record_stop" if rest <= known and rest & _RECORDING else None
    if not rest <= known | _TOOL:
        return None
    if not rest & _SCREEN:
        return None  # a voice, a call: not the screen
    if f[0] in _RECORDING:
        return "record_start"  # "تسجيل الشاشة", said as the name of the job
    if f[0] in _OPEN and rest & _RECORDING:
        return "record_start"  # "افتح تسجيل الشاشة فيديو"
    if f[0] in _RECORD:
        # "صور الشاشة" is a screenshot; with "فيديو" it is a recording.
        return "record_start" if f[0].removeprefix("ت") not in _f("صور صورلي") or rest & _VIDEO else None
    return "record_start" if f[0] in _BEGIN and rest & _RECORDING else None


_ENOUGH = _f("خلاص كفايه كفايه يكفي بس enough done ok okay")
_KIND = _f("لو سمحت تكفى فضلا please")


def ends_recording(f: list[str]) -> bool:
    """Whether `f` asks to end a screen recording THAT IS RUNNING (the client
    said so): a word for ending or "enough" before a word for the recording,
    and nothing else that carries meaning. Only for a recording known to be
    on, where "كفاية تسجيل" can mean one thing; `records` reads the words
    alone and stays strict."""
    if not 2 <= len(f) <= 8 or not set(f) <= _END | _ENOUGH | _RECORDING | _SCREEN | _VIDEO | _EXTRA | _KIND:
        return False
    ends = [i for i, w in enumerate(f) if w in _END | _ENOUGH]
    names = [i for i, w in enumerate(f) if w in _RECORDING]
    return bool(ends and names) and ends[0] < names[0]


_SEND = re.compile(
    r"(?:^|\s)[وف]?(?:ا?رسل|ترسل|ابعث|ابعت|تبعث|تبعت|دز|شارك|ارفق|حط|ضع|الصق|send|share|attach|paste)(?:ها|ه|لي)?(?=\s|$)"
)
_PICTURE = frozenset(
    map(stem, _f("التصوير تصوير اللقطه لقطه لقطة سكرين سكرينشوت سكرينشت الصوره screenshot screen-shot picture image"))
)


def sends_picture(folded: list[str]) -> bool:
    """Is the request to send a picture there is already ("أرسل التصوير
    لكلود"), and not to take one ("صور الشاشة وأرسلها")?"""
    if any(w.removeprefix("و") in _f("صور صورلي خذ خذلي خد التقط take capture") for w in folded):
        return False
    return bool(_SEND.search(" ".join(folded))) and any(stem(w) in _PICTURE for w in folded)


def moves_files(folded: list[str]) -> bool:
    """Is the task about moving or copying a file, whatever else it says?"""
    verbs = {w.removeprefix("و") for w in folded}
    verbs |= {_without_pronoun(w) for w in verbs}
    return bool(verbs & (_MOVE | _COPY)) and any(w in _FILE or w.removeprefix("ال") in _FILE for w in folded)


_HIDE = _f("اخفي اخف خفي تخفي اخفاء باخفاء شيل شل hide")
_SHOW = _f("اظهر اظهري تظهر اظهار باظهار رجع رجعي رجعلي ارجاع بارجاع اعرض وريني ورني طلع show restore")
_ICONS = _f("ايقونات الايقونات ايقونه الايقونه icons")
_ON_DESKTOP = _f("سطح المكتب الديسكتوب ديسكتوب desktop في على علي من اللي الي the my on from all كل جميع")


def _way(word: str) -> str | None:
    """hide or show, also as "بإخفائها" and "أظهرها"."""
    base = _without_pronoun(word)
    forms = {word, base, base.removesuffix("ي") + "ء", base.removesuffix("ئ") + "ء", base + "ء"}
    if forms & _HIDE:
        return "hide_icons"
    return "show_icons" if forms & _SHOW else None


def _polite(f: list[str]) -> list[str]:
    """Without the words said before the verb: "قم بـ", "الآن" (0.9.10:
    "الآن أظهر أيقونات" went to the model)."""
    while len(f) > 1 and f[0] in _f("قم قومي سوي الان الحين هلا هلق دلوقتي طيب يلا now ok"):
        f = f[1:]
    return f


def icons(f: list[str]) -> str | None:
    """ "اخفي أيقونات سطح المكتب": "hide_icons", "show_icons" or None."""
    f = _polite(f)
    if not 2 <= len(f) <= 9 or not set(f[1:]) & _ICONS or not set(f[1:]) <= _ICONS | _ON_DESKTOP:
        return None
    return _way(f[0]) if f[0] == _without_pronoun(f[0]) or not _without_pronoun(f[0]) else None


def icons_again(f: list[str], last_lines) -> str | None:
    """ "أظهرها", "رجعها", "hide them" right after the icons went or came."""
    if not any(line in ("window hide_icons", "window show_icons") for line in last_lines):
        return None
    f = [x for x in _polite(f) if x not in _f("مره ثانيه ثاني كمان again back them it")]
    return _way(f[0]) if len(f) == 1 else None


_RADIO = _f("بلوتوث البلوتوث للبلوتوث bluetooth")
_ON = re.compile(r"^[وف]?ب?(?:شغل|تشغل|تشغيل|فعل|تفعل|تفعيل)(?:ي|لي)?(?:ه|ها)?$|^(?:enable|start)$")
_OFF = re.compile(
    r"^[وف]?ب?(?:طفي|تطفي|اطفي|طف|اطف|اطفاء|اغلق|تغلق|اغلاق|اقفل|تقفل|قفل|سكر|تسكر|عطل|تعطل|تعطيل|ايقاف|وقف|اوقف|توقف)(?:ي|لي)?(?:ه|ها)?$"
    r"|^(?:disable|stop)$"
)
_THERE = _f(
    "افتح افتحي وافتح الاعدادات اعدادات انتقل انتقلي وانتقل روح روحي وروح ادخل وادخل الي على علي في و ثم قم قومي وقم وقومي "
    "بعدين وبعدين لي الجهاز الكمبيوتر حق go to the settings open and then my it turn switch"
)


def bluetooth(f: list[str]) -> tuple[str, bool] | None:
    """("bluetooth_on" | "bluetooth_off", through its settings page?), when
    every word is about that: "شغل البلوتوث", "افتح الإعدادات وانتقل إلى
    البلوتوث وقم بتشغيله"."""
    if not 2 <= len(f) <= 14 or not set(f) & _RADIO:
        return None
    turn = {"turn", "switch"} & set(f)
    ways = set()
    for w in f:
        if _ON.match(w) or (turn and w == "on"):
            ways.add("bluetooth_on")
        elif _OFF.match(w) or (turn and w == "off"):
            ways.add("bluetooth_off")
        elif w not in _RADIO | _THERE:
            return None
    return (ways.pop(), bool(set(f) & _f("الاعدادات اعدادات settings"))) if len(ways) == 1 else None


_ALL_OF = _f("كل جميع all every everything")
_WINDOWS = _f(
    "الشبابيك شبابيك النوافذ نوافذ الشاشات البرامج التطبيقات النافذات الصفحات شي شيء المفتوحه windows apps the open other"
)
_BUT = _f("الا الي ماعدا عدا غير سوي except but")


def all_but(f: list[str]) -> int | None:
    """Where the name begins in "صغر كل النوافذ إلا كروم"."""
    if len(f) < 4 or f[1] not in _ALL_OF and f[1] not in _f("النوافذ البرامج"):
        return None
    i = 1
    while i < len(f) and f[i] in _ALL_OF | _WINDOWS:
        i += 1
    if i < len(f) and f[i] == "ما":  # "ما عدا"
        i += 1
    if i >= len(f) - 1 or f[i] not in _BUT:
        return None
    i += 1
    if f[i] in _f("for من") and i < len(f) - 1:
        i += 1
    return i


_NEW = _f("جديده جديد new")
_NOTE = _f("مفكره المفكره نوته ملاحظه note notepad")


def new_note(f: list[str]) -> bool:
    """ "افتح مفكرة جديدة": an empty one, whatever Notepad shows now."""
    return (
        3 <= len(f) <= 4
        and f[0] in _OPEN | _f("سوي انشئ اعمل ابدا create make")
        and (
            sorted(f[1:]) == sorted([*(set(f[1:]) & _NOTE), *(set(f[1:]) & (_NEW | _f("a لي")))])
            and bool(set(f) & _NOTE)
            and bool(set(f) & _NEW)
        )
    )


_STORE = re.compile(
    r"(?:^|\s)(?P<to>في|من|علي|ب|in|on|from)?\s*(?:the\s+)?"
    r"(?:[بل]?(?:ال)?متجر\s+(?:مايكروسوفت|ميكروسوفت|ويندوز|microsoft|windows)|(?:ب?ال|لل)متجر"
    r"|(?:microsoft|windows|app|مايكروسوفت)\s+(?:store|ستور))(?=\s|$)"
)
_LOOK = _f(
    "شوف شوفي شوفلي ابحث ابحثي ابحثلي بحث تبحث دور دوري دورلي لقي طلع طلعلي جيب هات افتح افتحي افتحلي search find look open show"
)
_ABOUT = _f(
    "عن علي لي برنامج البرنامج تطبيق التطبيق لعبه اخر احدث اصدار نسخه له لها منه منها the app program game latest "
    "newest version of for me up"
)


def in_store(folded: list[str]) -> bool:
    """Is the request about something in the Microsoft Store?"""
    return bool(_STORE.search(" ".join(folded)))


def store_search(folded: list[str], written: list[str]) -> str:
    """What to look for in the Store, "" when the request is another job
    (installing it is the planner's: a search alone would be half of it)."""
    if len(folded) != len(written) or len(folded) < 3 or folded[0] not in _LOOK:
        return ""
    text = " ".join(folded)
    m = _STORE.search(text)
    if m is None:
        return ""
    first = len(text[: m.start()].split())
    last = first + len(m.group().split())
    if first == 1 and last < len(folded):
        # "افتح متجر مايكروسوفت وابحث عن واتساب"
        first, last = last, len(folded)
        if folded[first] in _AND:
            first += 1
        if first >= last or folded[first].removeprefix("و") not in _LOOK:
            return ""
        said = range(first + 1, last)
    elif last == len(folded):
        said = range(1, first)
    else:
        return ""
    kept = [i for i in said if folded[i] not in _ABOUT and folded[i] not in _f("فيه فيها there")]
    if not kept or len(kept) > 6 or any(folded[i].removeprefix("و") in _LOOK | _f("نزل ثبت حمل install") for i in kept):
        return ""
    return " ".join(written[i] for i in kept)


_SAVE = _f("احفظ احفظي احفظلي حفظ تحفظ خزن save")
SAVE_VERBS = _SAVE
_DOC = _f(
    "المستند مستند الملف ملف الوثيقه وثيقه الورد الوورد وورد الورقه النص القصيده الرسمه it this the document file my "
    "هذا هذه هذي لي المفكره مفكره النوته نوته الملاحظه ملاحظه note notepad"
)
# "في مجلد التجربة المفتوح الآن": the folder is named, the rest only says where it shows.
_OPEN_NOW = _f("المفتوح المفتوحه مفتوح الان الحين حاليا مباشره open now directly")
# What stands between a thing and its name, everywhere a name is read.
CALLED = _f("اسمه اسمها باسم باسمه باسمها بعنوان called named")
_NAMED = CALLED | _f("سمه سمها وسمه وسمها as")
_IN_PLACE = _f("في ب داخل جوا جوه على علي in inside on to")
_BAD = re.compile(r'[\\/:*?"<>|]')


def save_as(folded: list[str], source, folder=None) -> tuple[str, str] | None:
    """(folder, name) of "احفظ المستند على سطح المكتب باسم تقرير"; None
    unless both are said. `source(i, j)`: those words as they were written."""
    f = folded
    if len(f) < 4 or not (f[0] in _SAVE or _without_pronoun(f[0]) in _SAVE):
        return None
    i = 1
    while i < len(f) and f[i] in _DOC:
        i += 1
    n = next((k for k in range(i, len(f)) if f[k] in _NAMED), None)
    if n is None:
        return None
    where = folder or (lambda a, b: _place(f[a:b]))
    end = len(f)
    while end > n + 2 and f[end - 1] in _OPEN_NOW:
        end -= 1
    if n > i:
        place, name = where(i, n), source(n + 1, end)
    else:
        # The first place said: "في مجلد الرحلة اللي على سطح المكتب" is one.
        found = ((where(k, end), k) for k in range(n + 2, end) if f[k] in _IN_PLACE)
        place, at = next((x for x in found if x[0]), ("", 0))
        name = source(n + 1, at) if at else ""
    name = name.strip()
    return (place, name) if place and name and len(name) <= 80 and not _BAD.search(name) else None


_BROWSER = re.compile(r"(?:google )?chrome|(?:microsoft )?edge|firefox|brave|opera|browser", re.I)
_LOOKS_UP = _f("ابحث ابحثي ابحثلي بحث تبحث دور دوري دورلي search google lookup")
_WEB = _f(
    "كروم جوجل قوقل ايدج فايرفوكس متصفح المتصفح بروفايل موقع الموقع صفحه الصفحه رابط الرابط لينك نت النت انترنت الانترنت ويب "
    "جيميل يوتيوب تويتر فيسبوك انستقرام تبويب تاب chrome google edge firefox brave opera browser profile site website page "
    "link web internet online url tab gmail youtube www http https com"
)


def is_browser(name: str) -> bool:
    """`open "Chrome"`, with or without a profile."""
    return bool(_BROWSER.fullmatch(name.partition(" profile ")[0].strip()))


def browser_search(text: str) -> tuple[str, str] | None:
    """`Edge search WORDS`, `Chrome profile Work search WORDS`: the browser
    and the words, as the client splits them."""
    head, found, words = text.partition(" search ")
    return (head.strip(), words.strip()) if found and words.strip() and is_browser(head) else None


def about_the_web(folded: list[str]) -> bool:
    """Does the request leave room for a browser? It names one, a site or a
    page, or asks to look something up."""
    forms = {x for w in folded for x in (w, w.removeprefix("ال"), w[1:] if w[:1] in "بلوف" else w)}
    return bool(
        forms & (_WEB | _LOOKS_UP | _f("سعر طقس الطقس اخبار حجز احجز اشتر price weather news buy book"))
    ) or any("." in w for w in folded)
