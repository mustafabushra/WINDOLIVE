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

from ..commands import FOLDER_IN_FRONT, MAX_WAIT_MS, parse_line, quote
from . import catalog, files, levels, mail, named, numbers, undo
from .matcher import (
    Match,
    Words,
    _name_key,
    _site_at,
    clean,
    find_app,
    guarded,
    key_of,
    names_profile,
    split,
)
from .text import fold, is_arabic, stem

MAX_PARTS = 8
MAX_NAME_WORDS = 3
# Not lines for the PC: the session draws or takes away the numbers itself.
NUMBERS = "numbers show"
NO_NUMBERS = "numbers hide"
NEXT = "wait 60"  # between two parts that open nothing
PAUSE = "wait 2000"  # between a step and taking it back in one request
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
    seconds: int = 0  # what the lines wait for on purpose, on top of the usual limit
    more: bool = False  # a second half runs later, on a timer: this is not all of it
    told: str = ""  # what the person has to hear with it (a receiver that was left out)
    mail: mail.New | None = None  # the new message the line opens
    request: str = ""  # an answer: the request whose question it answers, in its own words
    resume: bool = False  # an answer in the middle of a job: the planner goes on with `request`
    # ("do you mean ...?" was confirmed): these words, and the command they
    # mean. Kept as a lesson once it has worked.
    means: tuple[str, str] | None = None
    # The lines rest on the newest file of this kind (named.LATEST stands for
    # it), and the person hears which one it was.
    latest: str = ""


# ------------------------------------------------------------------ words

_MIN = _f("صغر صغري صغرلي تصغر تصغرلي اخفي خفي تخفي minimize minimise hide")
_MAX = _f("كبر كبري كبرلي تكبر تكبرلي وسع maximize maximise enlarge")
_CLOSE = _f(
    "سكر سكري سكرلي تسكر تسكرلي اقفل اقفلي تقفل قفل قفلي قفلو قفللي قفليلي سكرو اغلق اغلقي تغلق بند بندي تبند طفي اطفي close quit"
)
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
# What Windows puts on top for each sort (clients/windows/src/win/shell.rs).
_SORTED_AS = {"sort_date": "new", "sort_size": "big", "sort_name": "", "sort_type": ""}
_SORT_FIRST = {
    **dict.fromkeys(_f("احدث جديد newest latest recent"), "new"),
    **dict.fromkeys(_f("اقدم قديم oldest old earliest"), "old"),
    **dict.fromkeys(_f("اكبر كبير largest biggest"), "big"),
    **dict.fromkeys(_f("اصغر صغير smallest"), "small"),
}
_SORT_TOP = _f("فوق اول اولا الاول من الي الى first top on at to")
_SORT_LINKS = _f("ب حسب علي على by from in the my files file ملفات الملفات")
# "the window", "شاشة", "this": what is acted on, never its name.
_OBJECTS = _f(
    "نافذه النافذه نوافذ شاشه الشاشه شباك الشباك برنامج البرنامج تطبيق التطبيق مجلد المجلد موقع الموقع "
    "window folder app application program screen the my this"
)
# "كبر الشاشة حقتهم": whose window it is, said after it. Never its name.
_OWNED = _f("حقته حقتها حقتهم حقه حقها حقهم تبعه تبعها تبعهم بتاعه بتاعها بتاعهم بتاعته بتاعتها بتاعتهم")
_LINKS = _f("علي على ع ل الى الي في من to of on in at")
_OR = _f("او or ام")
_THIS = _f("هذا هذه هذي هاذي هاي ذي دي ده دا this")
# The one in front, said after the thing: "المجلد الحالي", "the current window".
_CURRENT = _f("الحالي الحاليه current")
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
        "wifi bluetooth internet dark mode bank note notes button menu شريط سطح مكتب taskbar desktop "
        # 0.9.11: "وريني التبويبات كلها", "افتح النوافذ المنبثقة كلها" were looked up as a program.
        "نوافذ تبويبات برامج تطبيقات صفحات مجلدات كلها كلهم جميعها كنترول كونترول تشغيل ار windows tabs apps programs pages folders"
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
    if len(words) > 1 and stem(words[0]) == "متصفح" and _BROWSER_LINES.get(stem(words[-1])):
        words = words[1:]  # "متصفح إيدج"
    if not words:
        return None
    if app := _APPS.get(" ".join(_stems(words))):
        return app
    # "لكروم", "بالوورد": a preposition glued to a name without an article.
    if len(words[0]) >= 5 and words[0][0] in "لب":
        return _APPS.get(" ".join(_stems([words[0][1:], *words[1:]])))
    return None


def is_app(words: list[str]) -> bool:
    """Are these folded words the name of a program or folder it knows?"""
    return _named(words) is not None


def match_all_but(w: Words, key: str) -> Plan | None:
    """ "صغر كل النوافذ إلا كروم": all of them away, then that one in front,
    opened when it was not open."""
    if not w.folded or _VERBS.get(w.folded[0]) != "minimize" or (at := files.all_but(w.folded)) is None:
        return None
    app = _named(w.folded[at:])
    if app is not None:
        t = target_of(app)
    else:
        name = _raw_name(w, at, len(w))
        t = Target(name, f"open {quote(name)}") if name else None
    if t is None or t.web:
        return None
    return Plan(
        ("window desktop", f"window front {quote(t.window)}"),
        f"تصغير كل النوافذ إلا {t.window}",
        kind="window",
        id="all_but",
        key=key,
        target=t,
        fallback=(t.open,) if t.open else (),
    )


def _raw_name(w: Words, start: int, end: int) -> str:
    """A program's name as said, for the client to look up; "" when these
    words are not a program's name."""
    while start < end and w.folded[start] in _OBJECTS | _LINKS:
        start += 1
    words = w.folded[start:end]
    if not words or len(words) > MAX_NAME_WORDS:
        return ""
    if all(stem(x) in {stem(n) for n in _NTH} for x in words):
        return ""  # "سكر النافذة الثانية": a place, not a name
    if any(stem(x) in NOT_APPS or x in _LINKS | _EVERY | _OR | _CURRENT for x in words):
        return ""
    if sum(len(x) for x in words) < 3 or any(x in _VERBS or x in catalog.SEARCH_VERBS for x in words):
        return ""
    if any(_second_verb(x) for x in words[1:]):
        return ""  # "الرسام وارسم شجرة": a second job, not a longer name
    name = " ".join(w.written[start:end])
    return name if len(name) <= 40 else ""


def _second_verb(word: str) -> bool:
    """ "وارسم", "واكتب": "and" glued to a command ("ا" opens the Arabic
    imperative), where no program known by name starts that way."""
    return len(word) >= 4 and word.startswith("وا") and stem(word) not in _APPS and word not in ("واي", "واتس")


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


def match_current(w: Words, key: str) -> Plan | None:
    """ "أغلق المجلد الحالي", "صغر هذا المجلد", "close the current window":
    the window in front. For a folder only the client can tell whether one is
    in front; when none is, nothing is touched and the planner looks."""
    f = w.folded
    action = _VERBS.get(f[0]) if f else None
    if action not in ("close", "minimize", "maximize") or not 2 <= len(f) <= 5:
        return None
    rest = f[1:]
    if any(x not in _OBJECTS | _THIS | _CURRENT for x in rest) or all(x in _THIS | _CURRENT for x in rest):
        return None
    if any(x in named.FOLDER for x in rest):
        line = f"window {action} {quote(FOLDER_IN_FRONT)}"
        return Plan(
            (line,), f"{LABELS[action]} المجلد", "window", action, key, clears_target=action == "close", tries=True
        )
    if not any(x in _CURRENT for x in rest):
        return None  # "سكر النافذة": as the catalogue has it
    return Plan((f"window {action}",), LABELS[action], "window", action, key, clears_target=action == "close")


_EXPLORER = {" ".join(_stems(fold(n).split())) for n in ("مستكشف الملفات", "المستكشف", "file explorer", "explorer")}


def action_of(word: str) -> str:
    """The `window` action a folded verb stands for ("اغلق": "close"), or ""."""
    return _VERBS.get(word, "")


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
    if " ".join(_stems(x for x in rest if x not in _OBJECTS)) in _EXPLORER:
        # A folder's window, known by its kind: its title is the folder's name.
        return _window(action, Target("File Explorer", 'open "File Explorer"'), key)
    app = _named(rest)
    t = target_of(app) if app else None
    if t is None:
        return None
    if action == "front" and (t.web or (f[0] in _GO and t.window not in _BROWSERS)):
        return None  # "ودني لليوتيوب": opened, as before
    if action == "close" and t.web and app is not None and any(x in _APP_WORDS for x in rest):
        # "قفل تطبيق ChatGPT": the program of that name, said as a program.
        # (The client never takes a browser's tab for it.)
        return _window("close", Target(app.label), key, tries=True)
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

# "المفكرة المفتوحة حالياً", "الوورد اللي كان مفتوح": the one already open.
_OPEN_NOW = _f("المفتوحه المفتوح مفتوحه مفتوح الشغاله الشغال شغاله شغال open running")
_OPEN_WHEN = _f(
    "حاليا الحين الان دحين دلوقتي هسه سابقا قبل شوي قبله اللي الي التي الذي كانت كان هي هو "
    "now currently already before earlier that which is was"
)


_BRING = _f("اظهر اظهري تظهر طلع طلعي")
_BRING_WINDOW = _BRING | _f("وريني ورني جيب جيبي هات bring show")
_A_WINDOW = _f("نافذه النافذه شباك window")


def match_show_window(w: Words, key: str) -> Plan | None:
    """ "أظهر نافذة متصفح إيدج", "طلع لي كروم": that program's window in
    front; opened only when it is not open."""
    f = [x for x in w.folded if x not in _f("لي me")]
    if not 2 <= len(f) <= 6 or f[0] not in _BRING_WINDOW:
        return None
    windowed = f[1] in _A_WINDOW
    if not windowed and f[0] not in _BRING:
        return None  # "وريني الطقس" asks for something else
    app = _named(f[1 + windowed :])
    if app is None or (t := target_of(app)) is None or t.web:
        return None
    return _window("front", t, key, fallback=(t.open,) if t.open else ())


def match_open_one(w: Words, key: str) -> Plan | None:
    """ "افتح المفكرة المفتوحة حالياً": that window in front, not a new one;
    opened only when it turns out not to be open."""
    f = w.folded
    if len(f) < 3 or not (f[0] in catalog.OPEN_VERBS or f[0] in _FRONT | _GO):
        return None
    at = next((i for i in range(2, len(f)) if f[i] in _OPEN_NOW), None)
    if at is None or any(x not in _OPEN_NOW | _OPEN_WHEN for x in f[at:]):
        return None
    end = at
    while end > 2 and f[end - 1] in _OPEN_WHEN:
        end -= 1
    app = _named(f[1:end])
    if app is not None:
        t = target_of(app)
        if t is None or t.web:
            return None  # a page: which tab is the planner's to find
        return _window("front", t, key, fallback=(t.open,) if t.open else ())
    name = _raw_name(w, 1, end)
    return _window("front", Target(name), key, tries=True) if name else None


_APP_WORDS = _f("تطبيق التطبيق برنامج البرنامج app application program")


def match_sort(w: Words, key: str, last: Target | None) -> Plan | None:
    """ "رتب التنزيلات بالتاريخ", "رتبها بالحجم", "sort by name"."""
    f = w.folded
    it = _pronoun(f[0]) if f else None
    if not f or not (f[0] in _SORT or it in _SORT):
        return None
    how = None
    rest = []
    first = ""  # what is asked to come first
    for x in f[1:]:
        s = stem(x)
        if s in _SORT_FIRST:
            first = first or _SORT_FIRST[s]  # "من الأحدث إلى الأقدم": the first one said
        if x in _SORT_KEYS or s in _SORT_KEYS:
            if how and how != (_SORT_KEYS.get(x) or _SORT_KEYS[s]):
                return None
            how = _SORT_KEYS.get(x) or _SORT_KEYS[s]
        elif s in _SORT_FIRST or x in _SORT_TOP:
            continue
        elif x in _SORT_LINKS or x in _IT or x in _OBJECTS or s in _OBJECTS:
            continue
        else:
            rest.append(x)
    if how is None or first not in ("", _SORTED_AS[how]):
        return None  # "الأقدم فوق": the other way round has no command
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
_NEW = _f("جديد جديده فاضي فاضيه فارغ فارغه new a an empty")  # every new folder is empty
_CALLED = files.CALLED | _f("سمه سميه وسميه وسمه اسم name")
_DESKTOP = {
    tuple(fold(w) for w in x.split())
    for x in ("سطح المكتب", "المكتب", "الديسكتوب", "ديسكتوب", "desktop", "the desktop")
}
_PLACE_WORDS = _f("في ب داخل in inside علي على on")
_BAD_NAME = re.compile(r'[\\/:*?"<>|]')


def match_new_folder(w: Words, key: str) -> Plan | None:
    """ "سوي مجلد جديد في سطح المكتب اسمه تجربة", "create a folder called
    Trip in Downloads": made at once, by name, with nothing typed into
    whatever is in front. Without a place it goes on the desktop; without a
    name the planner looks."""
    f = w.folded
    if len(f) < 4 or f[0] not in _MAKE:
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
        place, name = _folder_place(f[i:n]) or named.folder(w, i, n), w.source(n + 1, len(f))
    else:
        # "... اسمه تجربة في سطح المكتب": the first "in" with a folder after it.
        found = (
            (_folder_place(f[k:]) or named.folder(w, k, len(f)), k)
            for k in range(n + 2, len(f))
            if f[k] in _PLACE_WORDS
        )
        place, at = next((x for x in found if x[0]), ("", 0))
        name = w.source(n + 1, at) if at else ""
        if not at and not any(x in _PLACE_WORDS | catalog.SEQUENCE for x in f[n + 1 :]):
            # No place said: on the desktop, where a person looks for it
            # first, and the answer says so (0.9.12: 13 s through the model).
            place, name = "Desktop", w.source(n + 1, len(f))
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


def match_level(w: Words, key: str, about: str | None = None) -> Plan | None:
    """ "خلي الصوت 50", "ارفع السطوع إلى 80": see levels.py."""
    f = w.folded
    if len(f) >= 3 and f[0] in catalog.OPEN_VERBS and levels.about_word(f[1]):
        # "تفتح الصوت تخليه 100": the second verb is the one that counts.
        f = [f[2].removeprefix("و").removeprefix("ت"), f[1], *f[3:]]
    if (found := levels.level(f, about)) is None:
        return None
    what, said = found
    return Plan((f"window {what} {quote(said)}",), levels.label(what, said), id=what, key=key)


def match_pc(w: Words, key: str) -> Plan | None:
    """The selected files, the Recycle Bin, a recording: see files.py."""
    if (asked := named.latest(w)) is not None and not files.last_recording(w.folded):
        do, what, to = asked
        lines = [f"window latest_file {quote(what)}"]
        if do == "open":
            lines.append(f'open "{named.LATEST}"')
        elif do:
            lines.append(f'window {do} "{named.LATEST}{f" > {to}" if to else ""}"')
        verb = {"open": "فتح ", "select_file": "تحديد ", "delete_files": "حذف ", "copy_files": "نسخ ", "": ""}
        said = f"{verb.get(do, 'نقل ')}{named.latest_label(what, True)}"
        return Plan(tuple(lines), said, kind="files", id=do or "latest_file", key=key, latest=what)
    if to := named.screenshot_to(w):
        shot = next(a for a in catalog.ACTIONS if a.id == "screenshot")
        move = f'window move_files "{named.LATEST} > {to}"'
        lines = (*shot.lines, 'window latest_file "Files/screenshot"', move)
        return Plan(lines, f"لقطة شاشة في {to}", kind="files", id="screenshot_to", key=key)
    if (put := files.place_files(w.folded)) is not None:
        action, place = put
        said = ("نسخ" if action == "copy_files" else "نقل") + f" الملف المحدد إلى {place}"
        return Plan((f"window {action} {quote(place)}",), said, kind="files", id=action, key=key)
    if (put := named.moves(w)) is not None:
        action, line = put
        what, _, place = line.rpartition(" > ")
        what = f"«{what.rpartition('/')[2]}»" if what else "الملف المحدد"
        said = f"{'نسخ' if action == 'copy_files' else 'نقل'} {what} إلى {place.removeprefix('Files/')}"
        return Plan((f"window {action} {quote(line)}",), said, kind="files", id=action, key=key)
    if line := named.renames(w):
        what, _, new = line.rpartition(" > ")
        what = f"«{what.rpartition('/')[2]}»" if what else "الملف المحدد"
        said = f"تغيير اسم {what} إلى «{new}»"
        return Plan((f"window rename_file {quote(line)}",), said, kind="files", id="rename_file", key=key)
    if what := named.deletes(w):
        said = f"حذف «{what.rpartition('/')[2]}» (إلى سلة المحذوفات)"
        return Plan((f"window delete_files {quote(what)}",), said, kind="files", id="delete_files", key=key)
    if (radio := files.bluetooth(w.folded)) is not None:
        action, there = radio
        lines = ('open "bluetooth settings"', SETTLE) if there else ()
        said = "تشغيل البلوتوث" if action == "bluetooth_on" else "إيقاف البلوتوث"
        return Plan((*lines, f"window {action}"), said, id=action, key=key)
    if words := named.note_text(w):
        line = 'open "Notepad"'
        note = Target("Notepad", line)
        lines = (line, SETTLE, "press control+n", SETTLE, f"type {quote(words)}")
        return Plan(lines, "كتابة ملاحظة في المفكرة", kind="open", id="note", key=key, target=note)
    if files.recordings_folder(w.folded):
        line = 'open "recordings folder"'
        return Plan((line,), "مجلد تسجيلات الشاشة", kind="open", id="recordings folder", key=key)
    if files.last_recording(w.folded):
        return _recording(key)
    if files.new_note(w.folded):
        line = 'open "Notepad"'
        note = Target("Notepad", line)
        return Plan((line, SETTLE, "press control+n"), "مفكرة جديدة", kind="open", id="note", key=key, target=note)
    if files.empties_bin(w.folded):
        return Plan(("window empty_bin",), "تفريغ سلة المحذوفات", kind="files", id="empty_bin", key=key)
    if (action := files.icons(w.folded)) is not None:
        return _icons(action, key)
    if words := files.store_search(w.folded, w.written):
        line = f"open {quote(f'Microsoft Store search {words}')}"
        target = Target("Microsoft Store", 'open "Microsoft Store"')
        return Plan((line,), f"بحث في متجر مايكروسوفت: {words}", kind="search", id="store", key=key, target=target)
    if (saved := files.save_as(w.folded, w.source, lambda i, j: named.folder(w, i, j, loose=True))) is not None:
        line = f"window save_as {quote('/'.join(saved))}"
        return Plan((line,), f"حفظ «{saved[1]}» في {saved[0]}", kind="files", id="save_as", key=key)
    if (browser := _refreshed(w.folded)) is not None:
        lines = (f"window front {quote(browser)}", SETTLE, "press f5")
        return Plan(lines, f"تحديث صفحة {browser}", id="refresh", key=key, target=Target(browser))
    if _screen_up(w.folded):
        return Plan(("window brighter",), "رفع السطوع", id="brighter", key=key)
    if (secs := named.records_for(w.folded, files.records)) is not None:
        rest, waits = secs * 1000, []
        while rest > 0:
            waits.append(f"wait {min(rest, MAX_WAIT_MS)}")
            rest -= MAX_WAIT_MS
        lines = ("window record_start", *waits, "window record_stop")
        return Plan(lines, f"تسجيل الشاشة {secs} ثانية", id="record_for", key=key, seconds=secs)
    if (action := files.records(w.folded)) is not None:
        label = "بدء تسجيل الشاشة" if action == "record_start" else "إيقاف تسجيل الشاشة"
        return Plan((f"window {action}",), label, id=action, key=key)
    return None


def match_named(w: Words, key: str) -> Plan | None:
    """ "افتح مجلد الرحلة": that folder of the user's, wherever it is. One the
    client does not find is the planner's job."""
    if _named(w.folded[1:]) is not None or not (what := named.opens(w)):
        return None
    line, name = f"open {quote(what)}", what.rpartition("/")[2]
    return Plan((line,), f"فتح {name}", kind="open", id=what, key=key, target=Target(name, line), tries=True)


def _recording(key: str) -> Plan:
    line = 'open "last recording"'
    return Plan((line,), "آخر تسجيل للشاشة", kind="open", id="last recording", key=key)


def _icons(action: str, key: str) -> Plan:
    label = "إخفاء أيقونات سطح المكتب" if action == "hide_icons" else "إظهار أيقونات سطح المكتب"
    return Plan((f"window {action}",), label, id=action, key=key)


_REFRESH = _f("حدث حدثي تحديث بتحديث رفرش ريفرش refresh reload")
_PAGE = _f("صفحه الصفحه هذه هذي هذا الحاليه الموقع موقع في the page this in on tab")


def _refreshed(f: list[str]) -> str | None:
    """ "حدث صفحة كروم": which browser's page to load again."""
    f = f[1:] if f[:1] == ["قم"] else f
    if not 2 <= len(f) <= 6 or f[0] not in _REFRESH or not set(f[1:]) & _PAGE:
        return None  # "حدث كروم" is updating the program
    named = {_BROWSER_LINES.get(stem(x), "") for x in f[1:] if x not in _PAGE}
    return named.pop() if len(named) == 1 and named <= {"Chrome", "Edge"} else None


_SCREEN = _f("الشاشه شاشه شاشتي screen")
_BIT = _f("شوي شويه شوية كمان اكثر اكتر")


def _screen_up(f: list[str]) -> bool:
    """ "علي الشاشة": brighter. "كبر الشاشة" is about the window."""
    return 2 <= len(f) <= 3 and f[0] in _f("علي عل زيد زود زيدي") and f[1] in _SCREEN and set(f[2:]) <= _BIT


_AGAIN = _f("ثاني ثانيه تاني كمان again مره")


def match_desktop_again(w: Words, key: str) -> Plan | None:
    """ "أظهر سطح المكتب ثاني": once more, not a second desktop."""
    f = list(w.folded)
    while f and f[-1] in _AGAIN:
        f.pop()
    if len(f) == len(w.folded) or len(f) < 2 or tuple(f[1:]) not in _DESKTOP or f[0] not in _GO | _SHOW:
        return None
    return Plan(("window desktop",), "سطح المكتب", id="desktop", key=key, clears_target=True)


_SHOW = catalog.OPEN_VERBS | _f("اظهر اظهري تظهر وريني ورني show")

_START = _f("ابدا ستارت start")
_START_WORDS = _START | _f("قائمه القائمه قايمه شاشه الشاشه زر menu the screen")


def match_start_closed(w: Words, key: str) -> Plan | None:
    """ "اخفي شاشة ابدأ", "قفل قائمة ابدأ". Every word is known and Start is
    named: "قفل الشاشة" is another thing. Never the Win key, which is a
    switch and would open Start when it was closed."""
    f = w.folded
    if not 2 <= len(f) <= 4 or f[0] not in _CLOSE | _MIN | _f("شيل شيلي") or f[0] in _f("طفي اطفي"):
        return None
    rest = set(f[1:])
    if not rest <= _START_WORDS or not rest & _START:
        return None
    return Plan(('window close "Start"',), "إغلاق قائمة ابدأ", kind="window", id="start_close", key=key)


def again(text: str, about: str | None, last_lines: tuple[str, ...] = ()) -> Plan | None:
    """ "خليه 50" right after a command about the sound or the brightness,
    "أظهرها" right after the desktop icons were hidden."""
    w = clean(text)
    if (action := files.icons_again(w.folded, last_lines)) is not None:
        return _icons(action, key_of(text))
    if last_lines and set(w.folded[:1]) and (put := _moves_what_was_opened(text, tuple(last_lines))) is not None:
        first = w.folded[0]
        if _pronoun(first) is not None:  # "انقله للمستندات", not "انقل الملف المحدد"
            return put
    if files.last_recording(w.folded, last_lines):
        return _recording(key_of(text))
    if files.where_is_it(split(text).folded, last_lines):
        return Plan(("window show_moved",), "وين راح الملف", kind="files", id="show_moved", key=key_of(text))
    f = w.folded
    if about == "brightness" and 2 <= len(f) <= 3 and f[1] in _SCREEN and set(f[2:]) <= _BIT:
        if f[0] in _f("وطي نزل خفض خفف قلل نقص"):
            return Plan(("window dimmer",), "خفض السطوع", id="dimmer", key=key_of(text))
    return None if about is None or guarded(text, w) else match_level(w, key_of(text), about)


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


# ------------------------------------------- a search in a browser by name

_IN = _f("في ب على in on using with")
_ENTER = _f("ادخل ادخلي روح روحي use")


def _browser_at(f: list[str], i: int) -> tuple[str, int]:
    """The browser named at f[i:] ("في متصفح ايدج", "مايكروسوفت ايدج") and the
    words it takes; ("", 0) for anything else."""
    j = i + 1 if i < len(f) and f[i] in _IN else i
    for n in (3, 2, 1):
        said = f[j : j + n]
        if len(said) < n or n == 1 and stem(said[0]) not in _BROWSER_LINES:
            continue
        app = find_app(said)
        name = target_of(app).window if app is not None and target_of(app) else ""
        if name in ("Chrome", "Edge", "browser"):
            return name, j + n - i
    return "", 0


def match_browser_search(w: Words, key: str) -> Plan | None:
    """ "افتح في متصفح إيدج وابحث عن الطقس", "ابحث في كروم عن قطط", "ابحث عن
    قطط في إيدج": looked up in that browser, in one line. The words after
    "ابحث عن" are the search, whole."""
    f = w.folded
    if len(f) < 4 or "?" in w.text or "؟" in w.text or any(x in catalog.NEGATIONS for x in f):
        return None
    name = ""
    at = 0
    if f[0] in catalog.OPEN_VERBS | _ENTER:
        name, n = _browser_at(f, 1)
        if not name and f[1] not in catalog.SEARCH_VERBS:
            return None
        at = 1 + n  # "افتحي ابحثي عن ... في ايدج": corrected while speaking
        while at < len(f) and f[at] in _f("و ثم بعدين وبعدين and then"):
            at += 1
    if at >= len(f):
        return None
    verb = f[at].removeprefix("و") if at and is_arabic(f[at]) else f[at]
    if verb not in catalog.SEARCH_VERBS or verb == "look":
        return None
    start, end = at + 1, len(f)
    if not name:
        name, n = _browser_at(f, start)
        start += n
    if start < end and f[start] in catalog.SEARCH_LINKS:
        start += 1
    if not name:
        for k in range(max(start + 1, end - 4), end):
            if f[k] in _IN and k + (found := _browser_at(f, k))[1] == end and found[0]:
                name, end = found[0], k
                break
    query = w.source(start, end)
    # A second job after the search is the planner's: it needs the page.
    if not name or not query or len(query) > 120 or any(q in query for q in '"“”«»\n') or len(parts(query)) > 1:
        return None
    if _site_at(f, start)[0] is not None and f[start] in _IN:
        return None  # "ابحث في يوتيوب ..." inside that browser
    if any(stem(x) in catalog.LOCAL_WORDS for x in f[start:end]):
        return None
    if names_profile(f[start:end]):
        return None  # "... باستخدام بروفايل سامي": which profile is not words to search for
    line = f"open {quote(f'{name} search {query}')}"
    return Plan((line,), f"بحث في {name}: {query}", kind="search", id="browser", key=key, target=Target(name))


# -------------------------------------------------- windows by their place

_WINDOW_WORD = _f("نافذه النافذه شباك الشباك window")
_PICK = _f(
    "اختار اختاري اختر افتح افتحي روح روحي انتقل حول بدل وريني ورني اظهر رجعني ارجع choose pick select open go switch show"
)
_NTH = {
    word: i
    for i, words in enumerate(
        (
            "اول الاولى الاولي first",
            "ثاني الثانيه تاني التانيه second",
            "ثالث الثالثه تالت التالته third",
            "رابع الرابعه fourth",
            "خامس الخامسه fifth",
            "سادس السادسه sixth",
        ),
        1,
    )  # fmt: skip
    for word in _f(words)
}
_BACK = _f("ارجع ارجعي رجعني رجعيني رجع روح go switch back")
_SAME = _f("نفس السابقه الماضيه previous last قبل")
_WAS = _f("back كنت كنا فاتحها فاتحه فاتحتها مفتوحه فيها عليها انا اللي الي هي قبل شوي قبلها i was in on")


def match_place(w: Words, key: str) -> Plan | None:
    """ "اختار ثاني نافذة", "النافذة الثالثة": that one, counted as Task View
    shows them. "نافذة ثانية" is another window, not the second."""
    f = [x for x in w.folded if x not in _LINKS and x != "the"]
    f = [x[1:] if x.startswith("لل") else x for x in f]
    f = ["ال" + x[1:] if x.startswith("لن") else x for x in f]  # "للنافذه"
    if f and f[0] in _PICK:
        f = f[1:]
    if len(f) != 2:
        return None
    before = f[0] in _NTH and f[1] in _WINDOW_WORD and not f[0].startswith("ال") and not f[1].startswith("ال")
    after = f[0] in _f("النافذه الشباك") and f[1] in _NTH and f[1].startswith("ال")
    if not (before or after):
        return None
    n = _NTH[f[0] if before else f[1]]
    line = f'window front "#{n}"'
    return Plan((line,), f"النافذة رقم {n}", kind="window", id="front", key=key, clears_target=True)


def match_previous(w: Words, key: str) -> Plan | None:
    """ "رجعني لنفس النافذة كنت فاتحها": the window before this one; with a
    name after it ("اللي هي كلاود كود"), that program's."""
    f = w.folded
    if len(f) < 3 or f[0] not in _BACK:
        return None
    window = [i for i, x in enumerate(f) if x.removeprefix("ل").removeprefix("ل") in ("نافذه", "النافذه", "window")]
    if len(window) != 1 or not any(x.removeprefix("ل") in _SAME for x in f):
        return None
    left = [
        x for i, x in enumerate(f) if i and i not in window and x not in _WAS | _LINKS | _f("the my")
        and x.removeprefix("ل") not in _SAME
    ]  # fmt: skip
    if not left:
        return Plan(("press alt+tab",), "الرجوع للنافذة السابقة", id="switch_window", key=key, clears_target=True)
    app = _named(left)
    t = target_of(app) if app else None
    return _window("front", t, key, fallback=(t.open,) if t.open else ()) if t is not None and not t.web else None


def named_browser(folded: list[str]) -> str:
    """Chrome or Edge, when the request names one of them and not the other."""
    named = {_BROWSER_LINES.get(stem(x[1:] if x[:1] in "لب" and len(x) >= 5 else x), "") for x in folded}
    named &= {"Chrome", "Edge"}
    return named.pop() if len(named) == 1 else ""


def closes_as_said(text: str, name: str) -> bool:
    """Did the user themselves ask to close `name`, by that name? Then the
    model's `window close "Name"` is no surprise and is not asked about."""
    for piece in [text, *parts(split(text).text)]:
        w = drop_place(clean(piece))
        if "?" in piece or "؟" in piece or guarded(piece, w) is not None:
            continue
        p = match_window(w, "")
        if p is not None and p.id == "close" and p.target is None and p.lines:
            said = parse_line(p.lines[0]).args["text"]
            if said and said.lower() == re.sub(r"^(microsoft|google)\s+", "", name.strip().lower()):
                return True
    return False


_A_WINDOW = _f("نافذه النافذه نوافذ النوافذ شباك برنامج البرنامج تطبيق التطبيق window windows app program")
# Something inside a window: a page's own message, a tab. Its cross is pressed.
_IN_A_WINDOW = _f(
    "تبويب التبويب تاب صفحه الصفحه اعلان الاعلان الاعلانات منبثقه المنبثقه رساله الرساله اشعار الاشعار تنبيه التنبيه "
    "tab page ad ads popup pop dialog message banner notification"
)


def closes_a_window(text: str) -> bool:
    """Does the request, or a part of it, close a window or a program?"""
    for piece in parts(split(text).text):
        w = drop_place(clean(piece))
        if not w.folded or set(w.folded) & _IN_A_WINDOW or guarded(piece, w) is not None:
            continue
        if action_of(w.folded[0]) == "close":
            known = match_window(w, "")
            if set(w.folded) & _A_WINDOW or known is not None and known.id == "close":
                return True
    return False


def longer_name(folded: list[str], opened: str) -> str | None:
    """The user said "كلاود كود" and the line names "Claude": the program they
    said, when its name only starts with the one in the line."""
    name = opened.partition(" profile ")[0].strip().lower()
    if not name:
        return None
    said = _stems([x[1:] if x[:1] in "لب" and len(x) >= 5 else x for x in folded])
    plain = _stems(folded)
    for names, app in _APPS.items():
        t = target_of(app)
        if t is None or not t.window.lower().startswith(name + " "):
            continue
        words = names.split()
        for among in (plain, said):
            if any(list(among[i : i + len(words)]) == words for i in range(len(among))):
                return t.window
    return None


def names_it(words: list[str], opened: str) -> bool:
    """Do the words of a request name what an `open` or `window` line names:
    its own words, a name the catalogue has for it, or a link's site?"""
    plain = _stems(words)
    name = opened.partition(" profile ")[0].rpartition("/")[2] if "://" not in opened else ""
    if "://" in opened:
        host = opened.partition("://")[2].partition("/")[0].lower().removeprefix("www.")
        if any(x == part for x in plain for part in host.split(".")[:-1] if len(part) > 3):
            return True
    elif (own := _stems(split(name).folded)) and all(x in plain for x in own):
        return True
    for i in range(len(words)):
        for j in range(i + 1, min(len(words), i + 4) + 1):
            app = _APPS.get(_name_key(" ".join(words[i:j])))
            if app is None or len(app.lines) != 1:
                continue
            said = _open_text(app.lines[0]).removesuffix(" profile ?")
            if "://" in said and "://" in opened:
                if said.partition("://")[2].partition("/")[0] == opened.partition("://")[2].partition("/")[0]:
                    return True
            elif said and said.lower() == name.lower():
                return True
    return False


def finishes(text: str, action: str) -> bool:
    """Is `text` one request that this one `window` line, done and checked by
    the client, does in full? Then no model has to look at it again."""
    w = clean(text)
    if not w.folded or len(parts(split(text).text)) > 1 and named.moves(w) is None:
        return False
    if action in ("move_files", "copy_files"):
        if (put := named.moves(w) or files.place_files(w.folded)) is not None:
            return put[0] == action
        # One file, said another way. "أ وب" are two, and so is "الملفات".
        one_job = not any(x.startswith("و") for x in w.folded) and not set(w.folded) & (named._SEVERAL | _EVERY)
        return one_job and files.moves_files(w.folded) and guarded(text, w) is None
    if (asked := named.latest(w)) is not None:
        return asked[0] == action
    if action == "delete_files":
        return bool(named.deletes(w))
    if action == "rename_file":
        return bool(named.renames(w))
    if action in ("record_start", "record_stop"):
        return files.records(w.folded) == action
    if action == "empty_bin":
        return files.empties_bin(w.folded)
    return len(w) <= 5 and _VERBS.get(w.folded[0]) == action and guarded(text, w) is None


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
    if len(where) == 2 and len(named_ones := [i for i in where if _BROWSER_LINES[stem(f[i])] != "browser"]) == 1:
        where = named_ones  # "متصفح كروم": the word "browser" beside its name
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


def one(
    text: str,
    find: Matcher,
    last: Target | None,
    people: mail.People | None = None,
    draft: tuple[str, str] | None = None,
) -> tuple[Plan | None, str]:
    """The fast plan of a request that is one command. `draft`: the subject
    and the text of a message opened a moment ago without a receiver."""
    if (new := mail.new(text, people)) is not None:
        if draft is not None and not (new.subject or new.body):
            # "أرسل الإيميل إلى سامي" after "اكتب إيميل عنوانه .. ونصه ..":
            # the same message, now with whom it is for (0.9.13 opened a
            # second one with only "To").
            new = mail.with_draft(new, *draft)
        label = "رسالة جديدة" + (f" إلى {new.address}" if new.address else " بدون مستلم") + " في جيميل"
        label += " (أنت اللي ترسلها)"
        told = mail.told(new, is_arabic(text))
        plan = Plan(
            (f"open {quote(new.link)}",), label, kind="open", id="compose", key=key_of(text), told=told, mail=new
        )
        return plan, "ok"
    w = clean(text)
    raw = split(text)
    if len(raw) >= 3 and raw.folded[0] == "ودي" and (raw.folded[-1] in _SIDES or stem(raw.folded[-1]) in _SIDES):
        w = raw  # "ودي الوورد يمين" is "put", not the polite "ودي" (I'd like)
    if len(w) >= 3 and w.folded[-1] in _OWNED and w.folded[-2] in _OBJECTS:
        w = w.take(0, len(w) - 1)
    whole, w = w, drop_place(w)
    key = key_of(text)
    asks = ("?" in text or "؟" in text) and guarded(text, w) == "question"
    if (not asks or (named.latest(whole) or ("open",))[0] == "") and (p := match_pc(whole, key)):
        return p, "ok"  # "قص الملف وحطه على سطح المكتب" is one job
    if p := match_browser_search(whole, key):
        return p, "ok"
    if p := match_named(whole, key):
        return p, "ok"  # a name may hold "لا" or "من"
    if why := guarded(text, w):
        # "افتح يوتيوب وابحث عن قطط" is one search: matcher reads it whole.
        m, _ = find(text)
        return (_from_match(m), "ok") if m is not None else (None, why)
    for p in (
        match_level(whole, key),
        match_desktop_again(whole, key),
        match_start_closed(whole, key),
        match_new_folder(whole, key),  # "على سطح المكتب" is where it goes
        match_file_search(w, key),
        match_place(w, key),
        match_previous(w, key),
        match_all_but(whole, key),
        match_open_one(w, key),
        match_show_window(w, key),
        match_it(w, key, last),
        match_sort(w, key, last),
        match_profile(w, key),
        match_current(w, key),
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


RUN, ASK, PART = "run", "ask", "part"  # what comes of a link


def link(text: str, command: str, sure: bool, app_is_browser: bool = False) -> tuple[catalog.Action | None, str]:
    """A model says that `text` means the fixed command `command`. It only
    proposes; what comes of it is decided here:

    (action, RUN)   it is sure, and nothing in the words speaks against it
    (action, ASK)   "do you mean ...?" first: not sure, one word, a question, a "do not"
    (action, PART)  the words hold more jobs than this one
    (None, why)     not linked: no such command, or the words name something else"""
    action = next((a for a in catalog.ACTIONS if a.id == command), None)
    if action is None:
        return None, "there is no command with that id"
    if action.browser_only and not app_is_browser:
        return None, "it works only in a web browser, and none is in front"
    w = clean(text)
    if action.id == "screenshot" and any(f in files.LATEST or stem(f) in files.LATEST for f in w.folded):
        return None, "the user means a screenshot that exists, and this takes a new one"
    if action.id in ("fullscreen", "maximize") and files.about_a_video(w.folded):
        return None, files.VIDEO_SCREEN
    named_one = attempt(text)
    if named_one is not None and named_one.kind == "window":
        return None, "the user named a window, and this is about the one in front"
    why = guarded(text, w)
    if why in ("sequence", "two jobs"):
        return action, PART
    return action, RUN if sure and why is None and len(w) >= 2 else ASK


# --------------------------------------------------------------- the whole

_JOIN = re.compile(
    r"\s+(?:and\s+then|and|then|ثم|وبعدين|بعدين|وبعدها|بعدها|و)\s+"
    r"|\s*(?:[,،;؛]\s*|\.\s+)(?:(?:and\s+then|and|then|ثم|بعدين|وبعدين|و)\s+)?",
    re.I,
)
_GLUED = re.compile(r"(?:^|\s+)و(?=[^\W\d_]{2,})")
JOB_VERBS = (
    frozenset(_VERBS)
    | catalog.OPEN_VERBS
    | _PUT
    | _SORT
    | catalog.SEARCH_VERBS
    | _f(
        "خذ خد خود اخذ صور take سوي انشئ اعمل وريني ورني اظهر اخفي شيل شل تراجع كبر وطي ارفع نزل اكتم فرغ افرغ انقل انسخ قص سجل احفظ حدث save empty record undo show hide mute"
    )
)


def starts_a_job(words: list[str]) -> bool:
    """Do these folded words begin with a command's own verb ("افتح",
    "سكرها", "قل لي")?"""
    first = (words or [""])[0]
    return (
        first in JOB_VERBS
        or _pronoun(first) in JOB_VERBS
        or first in catalog.TELL
        or any(first.startswith(s) for s in catalog.ACTION_STEMS)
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
            if starts_a_job([word]):
                out.append(piece[start : m.start()])
                start = m.end()
            elif stem(word) in _APPS or fold(word).startswith("ال"):
                # "افتح كروم والتنزيلات": the same verb again.
                out.append(piece[start : m.start()])
                start = m.end()
        out.append(piece[start:])
    return [p.strip() for p in out if p.strip()]


_THE_FOLDER = _f("المجلد مجلد الفولدر folder the it و")
_BACK_IT = _f("رجعه رجعها ارجعه ارجعها رجعيه رجعيها رجعهم")


def _special(piece: str, before: tuple[str, ...]) -> Plan | None:
    """The parts of a sentence that are not commands of their own: the numbers
    on the buttons, and "تراجع" about the part said just before it."""
    if numbers.asked(piece):
        return Plan((NUMBERS,), "أرقام الأزرار", kind="numbers", id="show")
    if numbers.hide(piece):
        return Plan((NO_NUMBERS,), "إخفاء الأرقام", kind="numbers", id="hide")
    again = clean(piece).folded
    if before and len(again) == 1 and again[0] in _BACK_IT and (back := undo.reverse(before)) is not None:
        # Long enough to notice: "اكتم الصوت وبعدها رجعه".
        return Plan((PAUSE, *back), "إرجاعه", kind="undo", id="undo")
    if any(x.startswith(("window move_files", "window copy_files")) for x in before) and len(again) > 1:
        if again[0] in catalog.OPEN_VERBS and set(again[1:]) <= _THE_FOLDER:
            return Plan(("window show_moved",), "عرض مكان الملف", kind="files", id="show_moved")
    if before and (put := _moves_what_was_opened(piece, before)) is not None:
        return put
    if before and before[0] == 'open "Notepad"' and (words := named.written_next(clean(piece))):
        # "افتحي مفكرة جديدة واكتبي عليها ... واحفظيها باسم ...": always on a
        # page of its own, never over a note that Notepad brought back.
        fresh = () if "press control+n" in before else ("press control+n", SETTLE)
        note = Target("Notepad", before[0])
        return Plan((*fresh, f"type {quote(words)}"), "كتابة في المفكرة", kind="open", id="note", target=note)
    if before and undo.bare(piece) and (back := undo.reverse(before)) is not None:
        return Plan(back, "تراجع", kind="undo", id="undo")
    return None


def _moves_what_was_opened(piece: str, before: tuple[str, ...]) -> Plan | None:
    """ "افتح مجلد الرحلة وانقله للمستندات": the thing the part before named,
    never whatever happens to be selected."""
    p = parse_line(before[-1])
    verb, item = getattr(p, "verb", ""), str(p.args.get("text") or "") if hasattr(p, "args") else ""
    if verb == "window" and p.args["action"] in ("move_files", "copy_files") and " > " in item:
        what, _, to = item.rpartition(" > ")  # it is there now
        item = f"{to}/{what.rpartition('/')[2]}"
    elif verb != "open":
        return None
    if "/" not in item or ":" in item:
        return None
    w = clean(piece)
    if len(w.folded) < 2 or (put := files.place_files(w.folded) or named.moves(w)) is None or ">" in put[1]:
        return None
    line = f"window {put[0]} {quote(f'{item} > {put[1]}')}"
    said = (
        f"{'نسخ' if put[0] == 'copy_files' else 'نقل'} «{item.rpartition('/')[2]}» إلى {put[1].removeprefix('Files/')}"
    )
    return Plan((line,), said, kind="files", id=put[0])


def jobs(text: str) -> list[str]:
    """The separate commands of a request that goes to the planner, [] when it
    is one: only parts that each start with a command's own verb count, so a
    list of things to buy or words to write is never cut up."""
    if any(q in text for q in '"“”«»'):
        return []
    out = parts(split(text).text)
    return out if 2 <= len(out) <= 12 and all(starts_a_job(clean(p).folded) for p in out) else []


def plan(
    text: str,
    find: Matcher,
    last: Target | None = None,
    people: mail.People | None = None,
    draft: tuple[str, str] | None = None,
) -> tuple[Plan | None, str]:
    """The lines for `text`, or (None, why) for the planner."""
    whole, why = one(text, find, last, people, draft)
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
        elif (
            verb
            and first
            and not (
                _pronoun(first[0])
                or first[0] in JOB_VERBS
                or first[0] in catalog.TELL
                or first[0] in files.SAVE_VERBS  # "واحفظي ..." is a job of its own
                or named.written_next(clean(piece))
            )
        ):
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


__all__ = [
    "NO_NUMBERS",
    "NUMBERS",
    "Plan",
    "Target",
    "again",
    "attempt",
    "closes_as_said",
    "jobs",
    "longer_name",
    "named_browser",
    "parts",
    "plan",
]
