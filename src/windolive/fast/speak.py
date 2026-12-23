"""What did not work, in the user's own language and in plain words.

"تعذر تنفيذ هذا الأمر" told a user nothing about which part of a longer
request failed. Here one command line becomes a few words ("فتح «يوتيوب»"),
and a client's refusal the reason a person needs.
"""

from __future__ import annotations

from ..commands import LEVEL_ACTIONS, Command, parse_line
from ..safety.plain import clean
from .files import browser_search
from .mail import is_compose

_WINDOW = {
    "minimize": ("تصغير", "minimize"),
    "maximize": ("تكبير", "maximize"),
    "restore": ("إرجاع حجم", "restore"),
    "close": ("إغلاق", "close"),
    "front": ("إظهار", "show"),
    "left": ("وضع على اليسار", "move to the left"),
    "right": ("وضع على اليمين", "move to the right"),
    "move_files": ("نقل الملف إلى", "move the file to"),
    "copy_files": ("نسخ الملف إلى", "copy the file to"),
    "save_as": ("حفظ الملف باسم", "save the file as"),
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
    "mute": ("كتم الصوت", "mute the sound"),
    "unmute": ("إرجاع الصوت", "turn the sound back on"),
    "volume": ("ضبط الصوت", "set the volume"),
    "brightness": ("ضبط السطوع", "set the brightness"),
    "undo_files": ("التراجع في الملفات", "undo the last file change"),
    "empty_bin": ("تفريغ سلة المحذوفات", "empty the Recycle Bin"),
    "hide_icons": ("إخفاء أيقونات سطح المكتب", "hide the desktop icons"),
    "show_icons": ("إظهار أيقونات سطح المكتب", "show the desktop icons"),
    "bluetooth_on": ("تشغيل البلوتوث", "turn Bluetooth on"),
    "bluetooth_off": ("إيقاف البلوتوث", "turn Bluetooth off"),
    "teach": ("وضع التعليم", "teach mode"),
    "lessons": ("فتح دروسي", "open My lessons"),
    "settings": ("فتح إعدادات Windolive", "open Windolive's settings"),
    "memory": ("فتح ذاكرتي", "open My memory"),
    "problems": ("فتح آخر المشاكل", "open Latest problems"),
    "show_moved": ("عرض مكان الملف", "show where the file went"),
    "record_start": ("بدء تسجيل الشاشة", "start recording the screen"),
    "record_stop": ("إيقاف تسجيل الشاشة", "stop recording the screen"),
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
    "brightness_same": (
        "ويندوز قبل التغيير بس الشاشة ما تحركت. جرب مرة ثانية",
        "Windows took the change but the screen did not move; try once more",
    ),
    "brightness_short": (
        "السطوع تغيّر بس ما وصل للرقم اللي طلبته",
        "the brightness changed but did not reach the level you asked for",
    ),
    "volume": (
        "ويندوز ما لقى سماعة يقدر يضبط صوتها",
        "Windows found no sound output it can set",
    ),
    "files_none": (
        "ما فيه ملف محدد. اضغط على الملف مرة وحدة وقل لي من جديد",
        "no file is selected; click the file once and tell me again",
    ),
    "files_look": (
        "ما قدرت أعرف أي ملف محدد. اضغط عليه مرة وحدة وقل لي من جديد",
        "I could not see which file is selected; click it once and tell me again",
    ),
    "files_missing": (
        "ما لقيت شي بهذا الاسم هناك، وما لمست غيره",
        "nothing there has that name, and nothing else was touched",
    ),
    "files_kept": (
        "هذا واحد من مجلداتك الأساسية، وما أحذفه",
        "that is one of your main folders, and I never delete those",
    ),
    "files_choose": (
        "فيه أكثر من واحد بهذا الاسم. قل الاسم كامل مع نوعه",
        "several have that name; say the whole name with its ending",
    ),
    "files_same": ("الملف موجود هناك من قبل", "it is in that folder already"),
    "files_failed": (
        "ويندوز ما كمّلها، يمكن الملف مفتوح أو كبير أو محمي",
        "Windows did not finish it; the file may be open, large or protected",
    ),
    "files_place": (
        "ما فهمت أي مجلد. قل اسمه، مثل: مجلد الرحلة اللي على سطح المكتب",
        "I did not understand which folder; say its name, like: the folder Trip on the desktop",
    ),
    "files_folder": ("ما لقيت مجلد بهذا الاسم في مجلداتك", "none of your folders has that name"),
    "recording_other": (
        "أداة القصاصة مفتوحة، وتسجيلها يوقف من زر الإيقاف اللي فيها بس. أنا ما وقفت شي",
        "the Snipping Tool is open, and only its own Stop button ends its recording; I stopped nothing",
    ),
    "recording_failed": ("التسجيل ما ضبط، وما فيه فيديو", "the recording did not work, and there is no video"),
    "radio_none": ("ما لقيت بلوتوث في هذا الجهاز", "this PC has no Bluetooth"),
    "radio": ("ويندوز ما غيّر البلوتوث", "Windows did not switch Bluetooth"),
    "bin": ("ويندوز ما فرّغ السلة", "Windows did not empty the Recycle Bin"),
    "recording_unseen": (
        "ضغطت اختصار التسجيل مرة وحدة وما قدرت أتأكد. شوف مربع التسجيل على الشاشة؛ ويندوز ما يسجل سطح المكتب نفسه، "
        "لازم يكون قدامك برنامج",
        "the recording shortcut was pressed once and I could not confirm it. Look for the recording box; Windows "
        "records an app, not the desktop itself",
    ),
    "recording_pick": (
        "فتحت لك أداة التسجيل: حدد الجزء اللي تبيه من الشاشة واضغط بدء",
        "the recorder is open: mark the part of the screen you want, then press Start",
    ),
    "icons": ("ويندوز ما غيّر أيقونات سطح المكتب", "Windows did not change the desktop icons"),
    "save_app": (
        "ما أعرف حفظ باسم في هذا البرنامج. خلي المستند قدامك وقل لي من جديد",
        "I do not know this program's Save as; bring the document to the front and tell me again",
    ),
    "save_exists": ("فيه ملف بنفس الاسم هناك، وما استبدلته", "a file with that name is there already; it was kept"),
    "save_unseen": ("البرنامج ما فتح نافذة الحفظ", "the program did not open its Save window"),
    "save_asks": (
        "الملف لسه ما ظهر هناك، شوف إذا البرنامج يسألك عن شي",
        "the file is not there yet; look whether the program is asking you something",
    ),
    "type_app_busy": (
        "البرنامج اللي قدامك علّق وما يقرأ الكتابة، فما كملت الكتابة. شوف اللي انكتب وقل لي من جديد",
        "the program in front stopped reading the keyboard, so the typing was not finished; look at what is there",
    ),
    "recording_none": ("ما فيه تسجيل شغال الحين", "nothing is being recorded now"),
    "folder_exists": ("فيه مجلد أو ملف بنفس الاسم من قبل", "something with that name is already there"),
    "folder_name": ("ويندوز ما يقبل هذا الاسم", "Windows does not take that name"),
    "folder_failed": ("ويندوز ما سمح بإنشاء المجلد هناك", "Windows did not allow a folder there"),
    "files_undo": (
        "قدامك الملفات، والتراجع هنا ممكن يرجّع نقل أو حذف قديم",
        "your files are in front, and undo there may take back an old move or delete",
    ),
    "denied": (
        "ما أفتح نوافذ الأوامر مثل CMD وباور شيل، عشان سلامة جهازك",
        "I do not open command windows such as CMD or PowerShell; that keeps your PC safe",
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
        if is_compose(text):
            return "فتح رسالة جديدة" if ar else "open a new message"
        if found := browser_search(text):
            words = clean(found[1])
            return f"البحث عن «{words}»" if ar else f"search for “{words}”"
        name = clean(text.partition(" profile ")[0].removeprefix("https://").removeprefix("www."))
        if name.startswith(("Files/", "Desktop/", "Downloads/", "Documents/", "Pictures/", "Music/", "Videos/")):
            name = name.rpartition("/")[2]
        return f"فتح «{name}»" if ar else f"open “{name}”"
    if verb == "window":
        action, name = p.args["action"], clean(p.args["text"])
        if action in LEVEL_ACTIONS and name.isdigit():
            return f"{_WHOLE[action][i]} على {name}%" if ar else f"{_WHOLE[action][i]} to {name}%"
        if action in _WHOLE:
            return _WHOLE[action][i]
        if action in ("move_files", "copy_files", "save_as"):
            name = name.replace("Files/", "")
        if action in ("move_files", "copy_files") and " > " in name:
            what, _, place = name.rpartition(" > ")
            what = what.rpartition("/")[2]
            verb = ("نقل", "move") if action == "move_files" else ("نسخ", "copy")
            return f"{verb[0]} «{what}» إلى {place}" if ar else f"{verb[1]} “{what}” to {place}"
        if action == "undelete":
            what = clean(str(p.args["text"]))
            return f"استرجاع «{what}» من سلة المحذوفات" if ar else f"bring “{what}” back from the Recycle Bin"
        if action == "delete_files":
            what = clean(str(p.args["text"]).rpartition("/")[2])
            return f"حذف «{what}» (إلى سلة المحذوفات)" if ar else f"delete “{what}” (to the Recycle Bin)"
        if action == "save_as":
            name = clean(str(p.args["text"]).rpartition("/")[2])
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


# Said after a direct command whose result nothing could check.
UNPROVEN = {
    "differs": (
        "كتبت النص، بس اللي ظهر مو نفس اللي كتبته: فيه حروف غلط أو ناقصة. شوفه.",
        "I typed the text, but what is there now is not what I typed: letters are wrong or missing. Have a look.",
    ),
    "not_copied": ("ما انتسخ شي: ما فيه شي محدد.", "Nothing was copied: nothing is selected."),
    "unread": (
        "كتبت النص، وما قدرت أتأكد إنه طلع صح.",
        "I typed the text, and could not check that it came out right.",
    ),
    "unseen": ("سويت الخطوات، وما قدرت أتأكد من النتيجة.", "I did the steps, and could not check the result."),
}


def why(error: str, reason: str, ar: bool) -> str:
    """`error`: the client's refusal; `reason`: the gate's, for a denied line."""
    i = 0 if ar else 1
    if str(error).startswith("files_same: it is in "):
        place = clean(str(error).removeprefix("files_same: it is in ").removesuffix(" already"))
        return f"موجود في {place} من قبل، وما نقلت شي" if ar else f"it is in {place} already, so nothing was moved"
    said = str(error).partition("the program says: ")[2].strip()
    if str(error).startswith("save_asks") and said:
        # The program's own words: the reason, never a guess.
        said = clean(said)[:160]
        return (
            f"الملف ما انحفظ، والبرنامج يقول: «{said}»" if ar else f"the file was not saved; the program says: “{said}”"
        )
    if error:
        return _WHY.get(str(error).split(":")[0].strip(), _OTHER)[i]
    if "nobody answered" in reason:
        return _NO_ANSWER[i]
    return _REFUSED[i] if "not confirmed" in reason else _BLOCKED[i]


def _steps(lines, ar: bool) -> list[str]:
    out = []
    for x in lines:
        if str(x).startswith(("wait ", "done", "say ")):
            continue
        try:
            out.append(step(x, ar))
        except Exception:  # noqa: BLE001 - a line nobody can put in words is left out of a sentence
            continue
    return list(dict.fromkeys(out))[:4]


def steps(lines, ar: bool) -> list[str]:
    """The lines that ran, in the words the bar shows for them."""
    return _steps(lines, ar)


def so_far(done, left, ar: bool, rest_unknown: bool = False) -> str:
    """What a job that stopped half way had done, and what it had not: the
    person is never left to guess where it stopped. `rest_unknown`: the
    steps after the stop were never planned (a model's job)."""
    before, after = _steps(done, ar), _steps(left, ar)
    text = ""
    if before:
        text += f" اللي قبلها تم: {'، '.join(before)}." if ar else f" Done before that: {', '.join(before)}."
    elif rest_unknown or after:
        text += " ما تم شي قبلها." if ar else " Nothing was done before that."
    if after:
        text += f" والباقي ما سويته: {'، '.join(after)}." if ar else f" Not done after it: {', '.join(after)}."
    elif rest_unknown:
        text += " وقفت هنا، وباقي الطلب ما انسوى." if ar else " I stopped there: the rest of the request was not done."
    return text


def failed(line: str | Command, error: str, reason: str, ar: bool, done=(), left=(), rest_unknown=False) -> str:
    """ "ما قدرت على فتح «X»: ما لقيت ...", what had worked before it and
    what was left undone after it."""
    text = (
        f"ما تم {step(line, ar)}: {why(error, reason, ar)}."
        if ar
        else (f"Could not {step(line, ar)}: {why(error, reason, ar)}.")
    )
    if done or left or rest_unknown:
        text += so_far(done, left, ar, rest_unknown)
    return text[:400]
