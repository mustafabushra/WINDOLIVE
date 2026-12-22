"""From a request to the fast lines that do it: everything `matcher.match`
cannot say on its own.

* Windows by name: "صغر شاشة التنزيلات", "سكر كروم", "put Word on the left",
  "رتب التنزيلات بالتاريخ" -> `window ACTION "Name"`.
* Follow-ups: "صغرها" right after "افتح التنزيلات" is that window.
* A browser profile said with the browser: "افتح كروم بروفايل العمل".
* A new folder: "سوي مجلد جديد في سطح المكتب اسمه تجربة".
* Two to eight commands in one sentence: "افتح التنزيلات ورتبها بالتاريخ".
  Every part must be a fast command, else the whole request goes to the
  planner: half a job is never started.
* A name the catalogue does not know ("افتح كشكول"): the client looks it up
  among the installed programs and open windows. Not there -> the planner
  takes the same task over (Plan.tries).

Pure functions of the text and the last target; no file, network or model.
"""

from __future__ import annotations

import re
from collections.abc import Callable
from dataclasses import dataclass, field
from urllib.parse import quote_plus

from ..commands import parse_line, quote
from . import catalog, numbers, undo
from .matcher import (
    Match,
    Words,
    _name_key,
    _site_at,
    clean,
    guarded,
    key_of,
    split,
)
from .text import fold, is_arabic, stem

MAX_PARTS = 8
MAX_NAME_WORDS = 3
# Not lines for the PC: the session draws or takes away the numbers itself.
NUMBERS = "numbers show"
NO_NUMBERS = "numbers hide"
NEXT = "wait 60"  # between two parts that open nothing
SETTLE = "wait 400"  # between two parts: the first one's window is drawn


def _f(words: str) -> frozenset[str]:
    return frozenset(fold(w) for w in words.split())


@dataclass(frozen=True)
class Target:
    """What the last command was about: "it" in the next one."""

    window: str  # the name `window` lines use
    open: str = ""  # the `open` line that opened it
    web: bool = False  # a page in a browser: closing "it" is not closing the browser


@dataclass(frozen=True)
class Plan:
    lines: tuple[str, ...]
    label: str
    kind: str = "action"
    id: str = ""
    key: str = ""
    scroll: int = 0
    score: float = 1.0
    target: Target | None = None
    clears_target: bool = False
    # Not in the catalogue: the name is checked by the client, and a name it
    # does not find is the planner's job, not an error.
    tries: bool = False
    fallback: tuple[str, ...] = field(default=())  # when the window is not open
    site_named: bool = True  # search: see matcher.Match


# ------------------------------------------------------------------ words

_MIN = _f("صغر صغري صغرلي تصغر تصغرلي اخفي خفي تخفي minimize minimise hide")
_MAX = _f("كبر كبري كبرلي تكبر تكبرلي وسع maximize maximise enlarge")
_CLOSE = _f("سكر سكري سكرلي تسكر تسكرلي اقفل اقفلي تقفل قفل اغلق اغلقي تغلق بند بندي تبند طفي اطفي close quit")
_RESTORE = _f("استعد restore")
_FRONT = _f("switch انتقل ارجع رجعني رجع رجعلي")
_GO = _f("روح روحي رح ودني وديني خذني خدني go")
_BROWSERS = frozenset({"Chrome", "Edge", "Firefox", "browser"})
_PUT = _f("حط حطي ضع ضعي ود ودي انقل خلي put move snap place")
_SORT = _f("رتب رتبي رتبلي ترتب sort order arrange organize")
_VERBS = {
    **dict.fromkeys(_MIN, "minimize"),
    **dict.fromkeys(_MAX, "maximize"),
    **dict.fromkeys(_CLOSE, "close"),
    **dict.fromkeys(_RESTORE, "restore"),
    **dict.fromkeys(_FRONT, "front"),
}
LABELS = {
    "minimize": "تصغير",
    "maximize": "تكبير",
    "close": "إغلاق",
    "restore": "استعادة",
    "front": "الانتقال إلى",
    "left": "وضع على اليسار:",
    "right": "وضع على اليمين:",
    "sort_date": "ترتيب بالتاريخ:",
    "sort_name": "ترتيب بالاسم:",
    "sort_size": "ترتيب بالحجم:",
    "sort_type": "ترتيب بالنوع:",
}
_RIGHT = _f("يمين ليمين right")
_LEFT = _f("يسار ليسار شمال left")
_SORT_KEYS = {
    **dict.fromkeys(_f("تاريخ احدث جديد وقت date time newest recent"), "sort_date"),
    **dict.fromkeys(_f("اسم اسماء حروف name names alphabetically"), "sort_name"),
    **dict.fromkeys(_f("حجم مساحه size"), "sort_size"),
    **dict.fromkeys(_f("نوع type kind"), "sort_type"),
}
_SORT_LINKS = _f("ب حسب علي على by from in the my files file ملفات الملفات")
# "the window", "شاشة", "this": what is acted on, never its name.
_OBJECTS = _f(
    "نافذه النافذه نوافذ شاشه الشاشه شباك الشباك برنامج البرنامج تطبيق التطبيق مجلد المجلد موقع الموقع "
    "window folder app application program screen the my this"
)
_LINKS = _f("علي على ع ل الى الي في من to of on in at")
_OR = _f("او or ام")
_THIS = _f("هذا هذه هذي هاذي هاي ذي دي ده دا this")
_EVERY = _f("كل جميع all every everything")

# After "open" or "close" these are things inside an app, or the PC itself:
# never looked up as an installed program.
NOT_APPS = frozenset(
    stem(fold(w))
    for w in (
        "ملف ملفي ملفات رساله رسائل رسايل رسالتي محادثه محادثات شات صوره صورتي فيديو مقطع اغنيه اغاني موسيقى فيلم "
        "مسلسل حلقه قران سوره رابط صفحه تبويب تاب حساب حسابي مجلد مجلدي جهاز كمبيوتر لابتوب شاشه صوت نور لمبه "
        "باب ايميل بريد فاتوره تقرير مستند جدول عرض درس محاضره كتاب خبر اخبار اول ثاني ثالث اخير اخر جديد قديم "
        "هذا هذي هذه ذاك ذي هذاك اللي الي نافذه برنامج تطبيق شي شيء كل نت واي فاي بلوتوث كيبورد ماوس طابعه "
        "حاجه لعبه ميكروفون مايك سماعه انترنت شبكه وضع اجتماع موعد مهمه ملاحظه زر قايمه "
        "file files message messages chat photo picture image video song music movie link page tab account folder "
        "computer pc laptop screen sound light door email mail invoice report document spreadsheet presentation "
        "it this that them everything all new last first latest next previous window app program meeting door "
        "wifi bluetooth internet dark mode bank note notes button menu شريط سطح مكتب taskbar desktop"
    ).split()
)

# Pronoun forms: "صغرها", "سكره", "minimize it".
_IT = _f("it that this")


def _stems(words) -> list[str]:
    return [stem(w) for w in words]


# ---------------------------------------------------------------- targets


def _spoken_places() -> tuple[tuple[str, ...], ...]:
    phrases = {tuple(split(p).folded) for p in catalog.PLACE_PHRASES}
    return tuple(sorted(phrases, key=len, reverse=True))


_PLACES = _spoken_places()


def drop_place(w: Words) -> Words:
    """ "افتح كلاود كود اللي في الشريط" -> "افتح كلاود كود": where the icon
    is does not change what is opened. Only at the end, after a name."""
    for p in _PLACES:
        n = len(p)
        if len(w) >= n + 2 and tuple(w.folded[-n:]) == p:
            return w.take(0, len(w) - n)
    return w


def _exact_apps() -> dict[str, catalog.App]:
    out: dict[str, catalog.App] = {}
    for app in catalog.APPS:
        for n in app.names:
            out.setdefault(_name_key(n), app)
    return out


_APPS = _exact_apps()


def _open_text(line: str) -> str:
    p = parse_line(line)
    return str(p.args["text"]) if p is not None and getattr(p, "verb", "") == "open" else ""


def target_of(app: catalog.App) -> Target | None:
    """The window an app or folder of the catalogue has once it is open."""
    if len(app.lines) != 1 or not (text := _open_text(app.lines[0])):
        return None
    if text.startswith(("http://", "https://")):
        # The page's title in the browser is its English name.
        name = next((n for n in app.names if n.isascii() and len(n) >= 4), "")
        return Target(name, app.lines[0], web=True) if name else None
    name = text.removesuffix(" profile ?")
    if name != "Settings" and (name.endswith((" settings", " apps")) or name in ("windows update", "about this pc")):
        name = "Settings"  # every settings page is the one Settings window
    return Target(name, app.lines[0])


def _named(words: list[str]) -> catalog.App | None:
    """The app or folder exactly named by `words` (no near spelling: these
    commands close and hide things)."""
    words = list(words)
    while words and words[0] in _OBJECTS | _LINKS:
        words.pop(0)
    while words and words[-1] in _OBJECTS:
        words.pop()
    if not words:
        return None
    if app := _APPS.get(" ".join(_stems(words))):
        return app
    # "لكروم", "بالوورد": a preposition glued to a name without an article.
    if len(words[0]) >= 5 and words[0][0] in "لب":
        return _APPS.get(" ".join(_stems([words[0][1:], *words[1:]])))
    return None


def _raw_name(w: Words, start: int, end: int) -> str:
    """A program's name as said, for the client to look up; "" when these
    words are not a program's name."""
    while start < end and w.folded[start] in _OBJECTS | _LINKS:
        start += 1
    words = w.folded[start:end]
    if not words or len(words) > MAX_NAME_WORDS:
        return ""
    if any(stem(x) in NOT_APPS or x in _LINKS or x in _EVERY or x in _OR for x in words):
        return ""
    if sum(len(x) for x in words) < 3 or any(x in _VERBS or x in catalog.SEARCH_VERBS for x in words):
        return ""
    name = " ".join(w.written[start:end])
    return name if len(name) <= 40 else ""


# ---------------------------------------------------------------- windows


def _window(action: str, target: Target, key: str, *, tries=False, fallback=()) -> Plan:
    return Plan(
        (f"window {action} {quote(target.window)}",),
        f"{LABELS[action]} {target.window}",
        kind="window",
        id=action,
        key=key,
        target=None if action == "close" else target,
        clears_target=action == "close",
        tries=tries,
        fallback=tuple(fallback),
    )


def match_window(w: Words, key: str) -> Plan | None:
    """`window ACTION "Name"` for a known app or folder said by name."""
    f = w.folded
    if f[-1:] == ["side"]:
        f = f[:-1]
    if len(f) < 2 or any(x in _EVERY for x in f):
        return None
    if f[0] == "نزل" and (f[-1] == "تحت" or f[1] in _f("نافذه شباك شاشه")):
        # "نزل كروم" may be "download Chrome"; "نزل كروم تحت" is not.
        app = _named([x for x in f[1:] if x != "تحت"])
        return _window("minimize", t, key) if app and (t := target_of(app)) else None
    if f[0] in _PUT and (f[-1] in _SIDES or stem(f[-1]) in _SIDES):
        end = len(f) - 1
        while end > 1 and f[end - 1] in _LINKS | _f("the جهه ناحيه"):
            end -= 1
        app = _named(f[1:end])
        side = _SIDES.get(f[-1]) or _SIDES[stem(f[-1])]
        if all(x in _OBJECTS for x in f[1:end]):
            return Plan((f"window {side}",), LABELS[side].rstrip(":"), kind="window", id=side, key=key)
        return _window(side, t, key) if app and (t := target_of(app)) else None
    action = _VERBS.get(f[0]) or ("front" if f[0] in _GO else None)
    rest = f[1:]
    if f[0] == "go" and rest[0] == "back":
        rest = rest[1:]
        if not rest or rest[0] not in _LINKS:
            return None
    if f[0] == "اطلع" and rest[0] == "من":
        action, rest = "close", rest[1:]
    if action is None:
        return None
    if len(rest) >= 2 and rest[0] in _THIS and action != "front":
        # "سكر هذي المفكرة": the one being looked at, whatever its real name
        # (Notepad++ is a notepad too): the window in front.
        thing = [x for x in rest[1:] if x not in _OBJECTS]
        if not thing or _named(thing):
            line = f"window {action}"
            return Plan((line,), LABELS[action], kind="window", id=action, key=key, clears_target=action == "close")
        return None
    if (
        action == "front"
        and f[0] not in _f("switch رجع رجعلي")
        and not (rest and (rest[0] in _LINKS or rest[0].startswith(("ل", "عال"))))
    ):
        return None  # "ارجع" alone is "back"
    app = _named(rest)
    t = target_of(app) if app else None
    if t is None:
        return None
    if action == "front" and (t.web or (f[0] in _GO and t.window not in _BROWSERS)):
        return None  # "ودني لليوتيوب": opened, as before
    if action == "close" and (
        t.web or t.window == "Settings" and "اعدادات" not in " ".join(rest) and "settings" not in rest
    ):
        return None  # a tab, or "سكر الواي فاي" (turn it off): the planner looks
    if t.window == "Settings" and action != "close" and not any("اعداد" in x or x == "settings" for x in rest):
        return None
    if app is not None and app.label in ("الصور", "الساعة") and action in ("minimize", "maximize"):
        return None  # "كبر الصور": the pictures on screen, not the Photos app
    return _window(action, t, key, fallback=(t.open,) if action == "front" and t.open else ())


_SIDES = {**dict.fromkeys(_RIGHT, "right"), **dict.fromkeys(_LEFT, "left")}


def match_sort(w: Words, key: str, last: Target | None) -> Plan | None:
    """ "رتب التنزيلات بالتاريخ", "رتبها بالحجم", "sort by name"."""
    f = w.folded
    it = _pronoun(f[0]) if f else None
    if not f or not (f[0] in _SORT or it in _SORT):
        return None
    how = None
    rest = []
    for x in f[1:]:
        s = stem(x)
        if x in _SORT_KEYS or s in _SORT_KEYS:
            if how and how != (_SORT_KEYS.get(x) or _SORT_KEYS[s]):
                return None
            how = _SORT_KEYS.get(x) or _SORT_KEYS[s]
        elif x in _SORT_LINKS or x in _IT or x in _OBJECTS or s in _OBJECTS:
            continue
        else:
            rest.append(x)
    if how is None:
        return None
    if rest:
        app = _named(rest)
        t = target_of(app) if app else None
        if t is None or t.web or t.window not in _FOLDERS:
            return None
        return Plan(
            (t.open, SETTLE, f"window {how} {quote(t.window)}"),
            f"{LABELS[how]} {t.window}",
            kind="window",
            id=how,
            key=key,
            target=t,
        )
    if last is not None and last.window in _FOLDERS:
        return _window(how, last, key)
    return Plan((f"window {how}",), LABELS[how].rstrip(":"), kind="window", id=how, key=key)


_FOLDERS = frozenset({"Downloads", "Documents", "Pictures", "Videos", "Music", "Desktop", "Recycle Bin"})


_ALL_FILES = frozenset(
    stem(fold(x))
    for x in "الملفات ملفاتي الجهاز جهازي الكمبيوتر كمبيوتري اللابتوب لابتوبي files computer pc laptop".split()
)
_IN = _f("في ب داخل in inside")


def match_file_search(w: Words, key: str) -> Plan | None:
    """ "ابحث عن السيرة الذاتية في التنزيلات": File Explorer's own search,
    in the folder said."""
    f = w.folded
    if len(f) < 4 or f[0] not in catalog.SEARCH_VERBS | _f("دور لقي find search"):
        return None
    about = [i for i, x in enumerate(f) if x in _f("عن علي for")]
    if f[1] in _IN and about and about[0] > 2:
        # "ابحث في التنزيلات عن الفاتورة"
        i = about[0]
        return _file_search(_place(f[2:i]), w.source(i + 1, len(f)), key)
    at = max((i for i, x in enumerate(f) if x in _IN), default=0)
    start = 1
    while start < at and f[start] in catalog.SEARCH_LINKS | _f("لي the my"):
        start += 1
    if not start < at:
        return None
    if start < at and f[start] in _f("ملف file") and at - start > 1:
        start += 1  # "دور على ملف السيرة": the word "file" is not in its name
    return _file_search(_place(f[at + 1 :]), w.source(start, at), key)


def _place(words: list[str]) -> str:
    """The folder to look in: "Files" is all of the user's; "" is no folder."""
    words = [x for x in words if x not in _f("مجلد my the folder")]
    app = _named(words) if words else None
    t = target_of(app) if app else None
    if t is not None and t.window in _FOLDERS - {"Recycle Bin"}:
        return t.window
    return "Files" if len(words) == 1 and stem(words[0]) in _ALL_FILES else ""


def _file_search(place: str, said: str, key: str) -> Plan | None:
    if not place or not said or len(said) > 80:
        return None
    line = f"open {quote(f'{place} search {said}')}"
    return Plan((line,), f"بحث في {place}: {said}", kind="search", id=place, key=key, clears_target=True)


_MAKE = _f("سوي سويلي اعمل اعملي اعمللي انشئ انشي انشيء حط ضيف اضف افتح create make add")
_FOLDER = _f("مجلد فولدر مجلدا folder directory")
_NEW = _f("جديد جديده new a")
_CALLED = _f("اسمه اسمها باسم سمه سميه وسميه وسمه اسم بعنوان called named name")
_DESKTOP = {
    tuple(fold(w) for w in x.split())
    for x in ("سطح المكتب", "المكتب", "الديسكتوب", "ديسكتوب", "desktop", "the desktop")
}
_PLACE_WORDS = _f("في ب داخل in inside علي على on")
_BAD_NAME = re.compile(r'[\\/:*?"<>|]')


def match_new_folder(w: Words, key: str) -> Plan | None:
    """ "سوي مجلد جديد في سطح المكتب اسمه تجربة", "create a folder called
    Trip in Downloads": made at once, by name, with nothing typed into
    whatever is in front. Without a place or a name the planner looks."""
    f = w.folded
    if len(f) < 5 or f[0] not in _MAKE:
        return None
    i = 1
    while i < len(f) and f[i] in _NEW | _f("لي me"):
        i += 1
    if i >= len(f) or f[i] not in _FOLDER:
        return None
    i += 1
    while i < len(f) and f[i] in _NEW:
        i += 1
    n = next((k for k in range(i, len(f)) if f[k] in _CALLED), None)
    if n is None:
        return None
    if n > i:
        # "... في سطح المكتب اسمه تجربة": the place, then the name.
        place, name = _folder_place(f[i:n]), w.source(n + 1, len(f))
    else:
        # "... اسمه تجربة في سطح المكتب": the last "in" is about the place.
        at = max((k for k in range(n + 2, len(f)) if f[k] in _PLACE_WORDS), default=0)
        place, name = (_folder_place(f[at:]), w.source(n + 1, at)) if at else ("", "")
    if not place or not name or len(name) > 60 or _BAD_NAME.search(name):
        return None
    return Plan(
        (f"open {quote(f'{place} new folder {name}')}",),
        f"مجلد جديد في {place}: {name}",
        kind="new_folder",
        id=place,
        key=key,
        target=Target(place, f"open {quote(place)}"),
    )


def _folder_place(words: list[str]) -> str:
    said = tuple(x for x in words if x not in _PLACE_WORDS)
    if said in _DESKTOP or (said and (said[0][1:], *said[1:]) in _DESKTOP and said[0][0] in "بع"):
        return "Desktop"
    place = _place(list(said))
    if not place and words and words[0].startswith("ب"):
        place = _place([words[0][1:], *words[1:]])  # "بالتنزيلات"
    return "" if place == "Files" else place


# -------------------------------------------------------------- follow-ups


def _pronoun(word: str) -> str | None:
    """ "صغرها" -> "صغر", "افتحه" -> "افتح"; None for any other word."""
    for end in ("ها", "هم", "ه"):
        base = word[: -len(end)]
        if is_arabic(word) and word.endswith(end) and (len(base) >= 3 or base in _PUT):
            return base
    return None


def match_it(w: Words, key: str, last: Target | None) -> Plan | None:
    """ "صغرها", "افتحها مرة ثانية", "close it": the last target. None without
    one (the catalogue then acts on the window in front)."""
    f = [x for x in w.folded if x not in _f("مره ثانيه ثاني كمان again back")]
    if last is None or not f or len(f) > 6:
        return None
    verb, rest = _pronoun(f[0]), f[1:]
    if verb is None:
        if len(f) < 2 or f[1] not in _IT or f[0] not in _VERBS.keys() | _PUT | {"open"}:
            return None
        verb, rest = f[0], f[2:]
    rest = [x for x in rest if x not in _LINKS and x != "the"]
    if verb in _PUT or stem(verb) in _PUT:
        side = _SIDES.get(rest[0]) or _SIDES.get(stem(rest[0])) if len(rest) == 1 else None
        return _window(side, last, key) if side else None
    if rest:
        return None
    if verb == "نزل":
        verb = "صغر"
    if verb in ("افتح", "رجع", "open", "restore", "اظهر", "طلع"):
        return _window("front", last, key, fallback=(last.open,) if last.open else ())
    action = _VERBS.get(verb)
    if action is None or (action == "close" and last.web):
        return None
    return _window(action, last, key)


def match_open_side(w: Words, key: str) -> Plan | None:
    """ "افتح الوورد على اليمين": opened, then put there."""
    f = w.folded
    if len(f) < 3 or f[0] not in catalog.OPEN_VERBS:
        return None
    side = _SIDES.get(f[-1]) or _SIDES.get(stem(f[-1]))
    end = len(f) - 1
    while end > 1 and f[end - 1] in _LINKS | _f("the جهه ناحيه"):
        end -= 1
    app = _named(f[1:end]) if side else None
    t = target_of(app) if app else None
    if t is None or t.web:
        return None
    lines = (t.open, SETTLE, f"window {side} {quote(t.window)}")
    return Plan(lines, f"فتح {t.window} ({LABELS[side].rstrip(':')})", kind="window", id=side, key=key, target=t)


_ON_SITE = _f("على علي عن ل for on")
_ITS = _f("فيديو فيديوهات مقطع مقاطع قناه اغنيه اغاني video videos channel")
_NOT_A_SEARCH = frozenset(
    _stems(
        _f(
            "شاشه الشاشه كبيره يمين يسار كروم ايدج فايرفوكس متصفح المتصفح بروفايل بروفيل حساب حسابي نافذه تاب تبويب "
            "صفحه جديد جديده الرئيسيه تلفزيون جوال full screen right left chrome edge firefox browser profile account "
            "window tab new home tv phone this هذا هذي اخر last"
        )
    )
)


def match_site_on(w: Words, key: str) -> Plan | None:
    """ "افتح يوتيوب على فيديو مشاري العفاسي", "open youtube for lofi beats":
    that site, with the search already done."""
    f = w.folded
    if len(f) < 4 or f[0] not in catalog.OPEN_VERBS:
        return None
    site, n = _site_at(f, 1)
    i = 1 + n
    if site is None or site is not catalog.SITES[0] or i >= len(f) or f[i] not in _ON_SITE:
        return None
    i += 1
    while i < len(f) and f[i] in _ITS:
        i += 1
    said = f[i:]
    if not said or len(said) > 8 or any(x in _NOT_A_SEARCH for x in _stems(said)):
        return None
    query = w.source(i, len(f))
    line = f"open {quote(site.url + quote_plus(query))}"
    return Plan((line,), f"بحث {site.label}: {query}", kind="search", id=site.label, key=key, clears_target=True)


# --------------------------------------------------------- browser profiles

_PROFILE = _f("ببروفايل بالبروفايل بروفايل البروفايل بروفيل بروفايلي حساب profile")
_BROWSER_LINES = {
    stem(fold(n)): name
    for name, names in {
        "Chrome": ("كروم", "chrome"),
        "Edge": ("ايدج", "edge"),
        "browser": ("متصفح", "المتصفح", "browser"),
    }.items()
    for n in names
}


def match_profile(w: Words, key: str) -> Plan | None:
    """ "افتح كروم بروفايل العمل", "افتح بروفايل مصطفى في كروم", "open chrome
    with the work profile": that profile, by the name said (the client finds
    it among the real ones, or says which there are)."""
    f = w.folded
    if len(f) < 3 or f[0] not in catalog.OPEN_VERBS:
        return None
    at = [i for i, x in enumerate(f) if x in _PROFILE]
    where = [i for i, x in enumerate(f) if i and stem(x) in _BROWSER_LINES]
    if len(at) != 1 or len(where) > 1:
        return None
    if f[at[0]] == "حساب" and not where:
        return None
    skip = _LINKS | _f(
        "الان الحين now please باستعمال with using the my باستخدام بحساب ب باسم اسمه named called جوجل قوقل google متصفح المتصفح"
    )
    said = [i for i in range(1, len(f)) if i not in at and i not in where and f[i] not in skip]
    if not said or len(said) > 3 or said[-1] - said[0] != len(said) - 1:
        return None
    browser = _BROWSER_LINES[stem(f[where[0]])] if where else "browser"
    name = " ".join(w.written[i] for i in said)
    line = f"open {quote(f'{browser} profile {name}')}"
    return Plan((line,), f"فتح {browser}: {name}", kind="open", id=browser, key=key, target=Target(browser, line))


# ---------------------------------------------------------------- one part


def _from_match(m: Match) -> Plan:
    target = None
    if m.kind == "open":
        app = next((a for a in catalog.APPS if a.label == m.id), None)
        text = _open_text(m.lines[0]) if m.lines else ""
        target = target_of(app) if app else (Target(text, m.lines[0]) if text and "://" not in text else None)
    return Plan(
        m.lines,
        m.label,
        kind=m.kind,
        id=m.id,
        key=m.key,
        scroll=m.scroll,
        score=m.score,
        target=target,
        site_named=m.site_named,
        clears_target=m.id in ("desktop", "close_window", "switch_window") or m.kind in ("search", "learned"),
    )


Matcher = Callable[[str], "tuple[Match | None, str]"]


def _rewritten(w: Words) -> bool:
    return any(w.text[a:b] != x for x, (a, b) in zip(w.written, w.spans, strict=True))


def one(text: str, find: Matcher, last: Target | None) -> tuple[Plan | None, str]:
    """The fast plan of a request that is one command."""
    w = clean(text)
    raw = split(text)
    if len(raw) >= 3 and raw.folded[0] == "ودي" and (raw.folded[-1] in _SIDES or stem(raw.folded[-1]) in _SIDES):
        w = raw  # "ودي الوورد يمين" is "put", not the polite "ودي" (I'd like)
    whole, w = w, drop_place(w)
    if why := guarded(text, w):
        # "افتح يوتيوب وابحث عن قطط" is one search: matcher reads it whole.
        m, _ = find(text)
        return (_from_match(m), "ok") if m is not None else (None, why)
    key = key_of(text)
    for p in (
        match_new_folder(whole, key),  # "على سطح المكتب" is where it goes
        match_file_search(w, key),
        match_it(w, key, last),
        match_sort(w, key, last),
        match_profile(w, key),
        match_window(w, key),
        match_open_side(w, key),
        match_site_on(w, key),
    ):
        if p is not None:
            return p, "ok"
    # The words as cleaned: "قم بفتح" is read as "افتح".
    m, why = find(" ".join(w.written) if _rewritten(w) else w.source(0, len(w)))
    if m is not None:
        return _from_match(m), "ok"
    return None, why


def attempt(text: str) -> Plan | None:
    """A program or window the catalogue does not know, by name: the client
    looks it up. None when the words are not a program's name."""
    w = drop_place(clean(text))
    if guarded(text, w) or len(w) < 2 or any(q in text for q in '"“”«»'):
        return None
    f, key = w.folded, key_of(text)
    if f[0] in catalog.OPEN_VERBS and f[0] not in _f("show take bring go اعرض جيب هات روح رح"):
        if name := _raw_name(w, 1, len(w)):
            line = f"open {quote(name)}"
            return Plan((line,), f"فتح {name}", kind="open", id=name, key=key, target=Target(name, line), tries=True)
    action = _VERBS.get(f[0])
    if _named(f[1:]) is not None:
        return None  # known, and match_window had its reason to leave it
    if action in ("minimize", "maximize", "close") and f[0] not in _f("طفي اطفي"):
        if name := _raw_name(w, 1, len(w)):
            return _window(action, Target(name), key, tries=True)
    return None


# --------------------------------------------------------------- the whole

_JOIN = re.compile(
    r"\s+(?:and\s+then|and|then|ثم|وبعدين|بعدين|وبعدها|بعدها|و)\s+"
    r"|\s*(?:[,،;؛]\s*|\.\s+)(?:(?:and\s+then|and|then|ثم|بعدين|وبعدين|و)\s+)?",
    re.I,
)
_GLUED = re.compile(r"(?:^|\s+)و(?=[^\W\d_]{2,})")
_JOB_VERBS = (
    frozenset(_VERBS)
    | catalog.OPEN_VERBS
    | _PUT
    | _SORT
    | catalog.SEARCH_VERBS
    | _f(
        "خذ خد خود اخذ صور take سوي انشئ اعمل وريني ورني اظهر اخفي شيل شل تراجع كبر وطي ارفع نزل اكتم undo show hide mute"
    )
)


def parts(text: str) -> list[str]:
    """The commands of a sentence, cut where a new one starts."""
    out: list[str] = []
    for piece in _JOIN.split(text.strip()):
        start = 0
        for m in _GLUED.finditer(piece):
            first = split(piece[m.end() :]).folded[:1]
            if not first:
                continue
            word = first[0]
            if not word.startswith("ال") and stem("و" + word) in _APPS:
                continue  # "وورد", "واتساب": the و is the name's own
            if (
                word in _JOB_VERBS
                or _pronoun(word) in _JOB_VERBS
                or any(word.startswith(s) for s in catalog.ACTION_STEMS)
            ):
                out.append(piece[start : m.start()])
                start = m.end()
            elif stem(word) in _APPS or fold(word).startswith("ال"):
                # "افتح كروم والتنزيلات": the same verb again.
                out.append(piece[start : m.start()])
                start = m.end()
        out.append(piece[start:])
    return [p.strip() for p in out if p.strip()]


def _special(piece: str, before: tuple[str, ...]) -> Plan | None:
    """The parts of a sentence that are not commands of their own: the numbers
    on the buttons, and "تراجع" about the part said just before it."""
    if numbers.asked(piece):
        return Plan((NUMBERS,), "أرقام الأزرار", kind="numbers", id="show")
    if numbers.hide(piece):
        return Plan((NO_NUMBERS,), "إخفاء الأرقام", kind="numbers", id="hide")
    if before and undo.bare(piece) and (back := undo.reverse(before)) is not None:
        return Plan(back, "تراجع", kind="undo", id="undo")
    return None


def jobs(text: str) -> list[str]:
    """The separate commands of a request that goes to the planner, [] when it
    is one: only parts that each start with a command's own verb count, so a
    list of things to buy or words to write is never cut up."""
    if any(q in text for q in '"“”«»'):
        return []
    out = parts(split(text).text)

    def starts(piece: str) -> bool:
        first = (clean(piece).folded or [""])[0]
        verbs = _JOB_VERBS
        return first in verbs or _pronoun(first) in verbs or any(first.startswith(s) for s in catalog.ACTION_STEMS)

    return out if 2 <= len(out) <= 12 and all(starts(p) for p in out) else []


def plan(text: str, find: Matcher, last: Target | None = None) -> tuple[Plan | None, str]:
    """The lines for `text`, or (None, why) for the planner."""
    whole, why = one(text, find, last)
    if whole is not None:
        return whole, "ok"
    if any(q in text for q in '"“”«»'):
        return None, why
    pieces = parts(split(text).text)  # without harakat: "وكبّره"
    if not 2 <= len(pieces) <= MAX_PARTS:
        return None, why
    lines: list[str] = []
    labels: list[str] = []
    verb = ""
    browser = False
    web_site = ""
    target = last
    before: tuple[str, ...] = ()  # the lines of the last part that did something
    for piece in pieces:
        first = clean(piece).folded[:1]
        if first and (first[0] in catalog.OPEN_VERBS or first[0] in _VERBS):
            verb = clean(piece).written[0]
        elif verb and first and not (_pronoun(first[0]) or first[0] in _JOB_VERBS):
            piece = f"{verb} {piece}"
        special = _special(piece, before)
        p, reason = (special, "ok") if special is not None else one(piece, find, target)
        if p is None or p.scroll or p.kind == "learned" or p.fallback:
            return None, f"two jobs, and one is not a fast command ({reason})"
        if p.kind == "search" and lines:
            # "افتح يوتيوب ثم ابحث عن قطط": that site's own search. After any
            # other app the words may mean its search box: look first.
            site = p if p.site_named else None
            if site is None and web_site and len(labels) == 1:
                site, _ = one(f"{piece} في {web_site}", find, None)
                lines, labels = [], []
            if site is None or site.kind != "search":
                return None, "a search inside what was just opened"
            p = site
        web_site = p.id if p.kind == "open" and "://" in p.lines[0] else ""
        web = p.kind == "search" or any("://" in l for l in p.lines)
        if web and browser:
            return None, "a page inside a browser that was just opened"  # which profile, which window: look
        browser = browser or (p.target is not None and p.target.window in _BROWSERS)
        if lines:
            # Only a window that was just opened is still being drawn.
            opened = lines[-1].startswith(("open ", "window front"))
            lines.append(SETTLE if opened else NEXT)
        lines += p.lines
        labels.append(p.label)
        if p.kind != "numbers":
            before = () if p.kind == "undo" else p.lines
        target = p.target or (None if p.clears_target else target)
    return Plan(
        tuple(lines),
        " ثم ".join(labels),
        kind="several",
        id="+".join(labels),
        key=key_of(text),
        target=target,
        clears_target=target is None,
    ), "ok"


__all__ = ["NO_NUMBERS", "NUMBERS", "Plan", "Target", "attempt", "jobs", "parts", "plan"]
