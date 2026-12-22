"""What did not work, in the user's own language and in plain words.

"تعذر تنفيذ هذا الأمر" told a user nothing about which part of a longer
request failed. Here one command line becomes a few words ("فتح «يوتيوب»"),
and a client's refusal the reason a person needs.
"""

from __future__ import annotations

from ..commands import Command, parse_line
from ..safety.plain import clean

_WINDOW = {
    "minimize": ("تصغير", "minimize"),
    "maximize": ("تكبير", "maximize"),
    "restore": ("إرجاع حجم", "restore"),
    "close": ("إغلاق", "close"),
    "front": ("إظهار", "show"),
    "left": ("وضع على اليسار", "move to the left"),
    "right": ("وضع على اليمين", "move to the right"),
    "sort_name": ("ترتيب بالاسم", "sort by name"),
    "sort_date": ("ترتيب بالتاريخ", "sort by date"),
    "sort_size": ("ترتيب بالحجم", "sort by size"),
    "sort_type": ("ترتيب بالنوع", "sort by type"),
}
_WHOLE = {
    "desktop": ("إظهار سطح المكتب", "show the desktop"),
    "restore_all": ("إرجاع النوافذ", "bring the windows back"),
    "brighter": ("رفع السطوع", "make the screen brighter"),
    "dimmer": ("خفض السطوع", "make the screen dimmer"),
    "undo_files": ("التراجع في الملفات", "undo the last file change"),
}
_PRESS = {
    "volumeup": ("رفع الصوت", "turn the volume up"),
    "volumedown": ("خفض الصوت", "turn the volume down"),
    "mute": ("كتم الصوت", "mute the sound"),
    "printscreen": ("أخذ لقطة الشاشة", "take the screenshot"),
    "playpause": ("تشغيل أو إيقاف المقطع", "play or pause"),
    "nexttrack": ("المقطع التالي", "go to the next track"),
    "prevtrack": ("المقطع السابق", "go to the previous track"),
}
_VERBS = {
    "type": ("كتابة النص", "type the text"),
    "el_type": ("كتابة النص", "type the text"),
    "scroll": ("النزول أو الصعود في الصفحة", "scroll"),
    "drag": ("السحب", "drag"),
    "copy": ("النسخ", "copy"),
    "numbers": ("ترقيم الأزرار", "number the buttons"),
}

# The client's code -> why, for a person.
_WHY = {
    "open_not_found": ("ما لقيت برنامج أو مجلد بهذا الاسم", "no app or folder has that name"),
    "open_scheme_refused": ("ما أفتح هذا النوع من الروابط", "that kind of link is not supported"),
    "open_invalid_url": ("الرابط فيه غلط", "check the link or mail address"),
    "window_not_found": ("ما فيه نافذة مفتوحة بهذا الاسم", "no open window has that name"),
    "window_unchanged": (
        "النافذة ما تغيّرت، يمكن تسألك عن شي مثل حفظ الملف",
        "the window did not change; it may be asking you something, such as whether to save",
    ),
    "brightness": (
        "هذه الشاشة ما تخلي ويندوز يغيّر سطوعها، غيّره من أزرار الشاشة نفسها",
        "this screen does not let Windows change its brightness; use the buttons on the screen itself",
    ),
    "folder_exists": ("فيه مجلد أو ملف بنفس الاسم من قبل", "something with that name is already there"),
    "folder_name": ("ويندوز ما يقبل هذا الاسم", "Windows does not take that name"),
    "folder_failed": ("ويندوز ما سمح بإنشاء المجلد هناك", "Windows did not allow a folder there"),
    "files_undo": (
        "قدامك الملفات، والتراجع هنا ممكن يرجّع نقل أو حذف قديم",
        "your files are in front, and undo there may take back an old move or delete",
    ),
    "taskbar_click": ("ما أضغط على أيقونات الشريط بالتخمين", "taskbar icons are never clicked by a guess"),
    "off_target_app": ("هذه الجلسة تشتغل في برنامج واحد بس", "this session only acts in its target app"),
    "stale_target": ("الشاشة تغيّرت، جرّب مرة ثانية", "the screen changed; try again"),
    "mode_unavailable": ("هذا الوضع غير متوفر", "that mode is not available"),
    "guide_mode": (
        "وضع الإرشاد ما ينفّذ شي",
        "Guide mode never acts; switch to Background or Drive to run it",
    ),
}
_REFUSED = ("ما وافقت عليه", "you did not allow it")
_NO_ANSWER = ("ما جاني رد على السؤال", "nobody answered the question on the screen")
_BLOCKED = ("هذا ممنوع عشان سلامة جهازك", "it is blocked to keep your PC safe")
_OTHER = ("ويندوز ما نفّذها", "Windows did not do it")


def step(line: str | Command, ar: bool) -> str:
    """A command line in a few words. Text to type is never repeated."""
    i = 0 if ar else 1
    if line == "numbers show" or line == "numbers hide":
        return _VERBS["numbers"][i]
    p = parse_line(line) if isinstance(line, str) else line
    verb = getattr(p, "verb", "")
    if verb == "open":
        text = str(p.args["text"])
        place, made, name = text.partition(" new folder ")
        if made:
            return f"إنشاء مجلد «{clean(name)}»" if ar else f"make the folder “{clean(name)}”"
        name = clean(text.partition(" profile ")[0].removeprefix("https://").removeprefix("www."))
        return f"فتح «{name}»" if ar else f"open “{name}”"
    if verb == "window":
        action, name = p.args["action"], clean(p.args["text"])
        if action in _WHOLE:
            return _WHOLE[action][i]
        what = _WINDOW.get(action, ("تغيير", "change"))[i]
        if ar:
            return f"{what} «{name}»" if name else f"{what} النافذة"
        return f"{what} “{name}”" if name else f"{what} the window"
    if verb == "press":
        keys = [str(k) for k in p.args.get("keys") or ()]
        if "printscreen" in keys:
            keys = ["printscreen"]
        if len(keys) == 1 and keys[0] in _PRESS:
            return _PRESS[keys[0]][i]
        return "ضغط أزرار الكيبورد" if ar else "press the keys"
    if verb in _VERBS:
        return _VERBS[verb][i]
    return "الضغط على الشاشة" if ar else "click on the screen"


def why(error: str, reason: str, ar: bool) -> str:
    """`error`: the client's refusal; `reason`: the gate's, for a denied line."""
    i = 0 if ar else 1
    if error:
        return _WHY.get(str(error).split(":")[0].strip(), _OTHER)[i]
    if "nobody answered" in reason:
        return _NO_ANSWER[i]
    return _REFUSED[i] if "not confirmed" in reason else _BLOCKED[i]


def failed(line: str | Command, error: str, reason: str, ar: bool, done=()) -> str:
    """ "ما قدرت على فتح «X»: ما لقيت ..." and what had worked before it."""
    text = (
        f"ما تم {step(line, ar)}: {why(error, reason, ar)}."
        if ar
        else (f"Could not {step(line, ar)}: {why(error, reason, ar)}.")
    )
    before = list(dict.fromkeys(step(x, ar) for x in done if not str(x).startswith("wait ")))[:4]
    if before:
        text += f" اللي قبلها تم: {'، '.join(before)}." if ar else f" Done before that: {', '.join(before)}."
    return text[:300]
