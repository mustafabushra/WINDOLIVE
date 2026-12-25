"""What a confirmation asks, in the user's own language.

The gate asks about a line ("click 1560 79 left"), which means nothing to
the person who has to answer. This writes the question they can answer:
what will be done, on what, in which app, and why it is asked at all.

    أضغط زر «إرسال» في واتساب؟
    هذا يرسل شي لغيرك.
    طلبك: «رد على أحمد وقل له تمام»

Names of buttons and windows come from other programs: they are cut short,
cleaned of control marks and always quoted, so a page cannot write the
question itself.
"""

from __future__ import annotations

import re
import unicodedata

from ..commands import Command, element_text

SEND = "send"
DELETE = "delete"
PAY = "pay"
SIGN_IN = "sign_in"
CLOSE = "close"
PC = "pc"
FILES = "files"
GONE = "gone"
BIN = "bin"
ENTER = "enter"

_KINDS = (
    (
        PAY,
        re.compile(
            r"\b(pay|payment|buy|purchase|order|checkout|transfer|subscribe)\b|ادفع|دفع|اشتر|شراء|حوال|تحويل|اطلب|الطلب",
            re.I,
        ),
    ),
    (
        DELETE,
        re.compile(
            r"\b(delet\w*|remov\w*|eras\w*|trash|uninstall\w*|format|empty|unsubscribe)\b"
            r"|احذف|حذف|امسح|إزال|ازال|إفراغ|افراغ|تفريغ|المحذوفات|(?:إلغاء|الغاء) (?:ال)?(?:تثبيت|اشتراك)",
            re.I,
        ),
    ),
    (
        SEND,
        re.compile(
            r"\b(send\w*|sent|submit\w*|repl(?:y|ies)|post|publish|forward|tweet|share)\b"
            r"|رسل|رسال|انشر|نشر|شارك|مشارك|ابعث|ابعت|\bرد\b",
            re.I,
        ),
    ),
    (
        SIGN_IN,
        re.compile(
            r"\b(sign[\s-]*in|log[\s-]*in|login|password|passcode|credentials?|api key)\b|تسجيل الدخول|كلم[ةه] (?:السر|المرور)",
            re.I,
        ),
    ),
)

_WHY = {
    SEND: ("هذا يرسل شي لغيرك.", "This sends something to someone else."),
    DELETE: ("هذا يحذف، وممكن ما يرجع.", "This deletes something, and it may not come back."),
    PAY: ("هذا فيه دفع أو شراء.", "This pays or buys something."),
    SIGN_IN: ("هذا فيه تسجيل دخول أو كلمة سر.", "This signs in or uses a password."),
    GONE: ("كل اللي فيها ينحذف وما يرجع.", "Everything in it is deleted for good."),
    BIN: (
        "يروح لسلة المحذوفات، وتقدر ترجّعه منها.",
        "It goes to the Recycle Bin, and you can bring it back from there.",
    ),
    FILES: ("ممكن يكون تغيير سويته أنت قبل.", "It may be a change you made yourself earlier."),
    ENTER: ("إذا هذي محادثة، راح ينرسل.", "If this is a chat, it will be sent."),
    PC: ("أي شي ما انحفظ ممكن يضيع.", "Anything not saved may be lost."),
    CLOSE: ("أي شي ما انحفظ فيه ممكن يضيع.", "Anything not saved there may be lost."),
}
_PLACES_AR = {
    "desktop": "سطح المكتب",
    "downloads": "التنزيلات",
    "documents": "المستندات",
    "pictures": "الصور",
    "music": "الموسيقى",
    "videos": "الفيديوهات",
}
_ROLES_AR = {
    "button": "زر",
    "link": "رابط",
    "menuitem": "خيار",
    "listitem": "عنصر",
    "checkbox": "خانة",
    "tab": "تبويب",
    "tabitem": "تبويب",
    "radiobutton": "خيار",
}
_TARGET = re.compile(r'^(?P<role>[\w ]+?)(?P<within> in)? "(?P<name>(?:[^"\\]|\\.)*)"')
_KEYS_AR = {"return": "Enter", "forwarddelete": "Delete", "delete": "Backspace", "space": "Space", "cmd": "Win"}


def clean(text: object, most: int = 60) -> str:
    """Untrusted text for one line of the question: no control or direction
    marks, no quote marks of ours, single spaces, cut at `most`."""
    out = "".join(
        " " if unicodedata.category(ch) in ("Cc", "Zl", "Zp") else "" if unicodedata.category(ch) == "Cf" else ch
        for ch in str(text)
    )
    out = " ".join(out.translate({ord("«"): "'", ord("»"): "'", ord("“"): "'", ord("”"): "'"}).split())
    return out if len(out) <= most else out[: most - 1].rstrip() + "…"


def arabic(text: str) -> bool:
    return any("\u0600" <= ch <= "\u06ff" for ch in text)


def kind_of(text: str) -> str | None:
    """What a name or a request is about: sending, deleting, paying..."""
    return next((kind for kind, rx in _KINDS if rx.search(text)), None)


def _keys(cmd: Command) -> list[str]:
    keys = cmd.args.get("keys") if cmd.verb == "press" else [cmd.args.get("key")]
    names = {"control": "Ctrl", "option": "Alt", "shift": "Shift", **_KEYS_AR}
    return [names.get(str(k), str(k).upper() if len(str(k)) == 1 else str(k).capitalize()) for k in keys or [] if k]


def _where(cmd: Command, size: tuple[int, int] | None, ar: bool) -> str:
    """The part of the screen a click with no known target lands on."""
    if not size or not all(size):
        return "على الشاشة" if ar else "on the screen"
    x, y = cmd.args.get("x", cmd.args.get("x1", 0)) / size[0], cmd.args.get("y", cmd.args.get("y1", 0)) / size[1]
    col = 0 if x < 1 / 3 else 2 if x > 2 / 3 else 1
    row = 0 if y < 1 / 3 else 2 if y > 2 / 3 else 1
    if ar:
        rows, cols = ("فوق", "", "تحت"), ("يسار", "", "يمين")
        at = " ".join(w for w in (rows[row], cols[col]) if w) or "النص"
        return f"{at} الشاشة" if at != "النص" else "في نص الشاشة"
    at = " ".join(w for w in (("top", "", "bottom")[row], ("left", "", "right")[col]) if w) or "middle"
    return f"{'in' if at == 'middle' else 'at'} the {at} of the screen"


def rewrite_question(request: str) -> str:
    """One question for "clear it and write ...": the whole wish in the
    user's own words, and what it costs."""
    said = clean(request, 160)
    if arabic(request):
        return f"أسوي طلبك كله: «{said}»؟ اللي مكتوب الحين بينمسح."
    return f"Do all of it: “{said}”? What is written there now is cleared."


def close_all_question(names: list[str], request: str) -> str:
    """One question for several windows, each by its name."""
    each = "، " if arabic(request) else ", "
    said = each.join(f"«{clean(n, 60)}»" if arabic(request) else f"“{clean(n, 60)}”" for n in names)
    if arabic(request):
        return f"أقفل هذي النوافذ كلها ({len(names)}): {said}؟"
    return f"Close all {len(names)} of these windows: {said}?"


def question(
    cmd: Command,
    reason: str = "",
    target: str = "",
    *,
    app: str = "",
    request: str = "",
    typed: str = "",
    size: tuple[int, int] | None = None,
) -> str:
    """The question for one line the gate wants approved.

    `target`: the element it lands on, as the gate describes it (`button
    "Send"`); `typed`: what was typed since the last Return; `size`: the
    frame the coordinates are in."""
    ar = arabic(request) or (not request and arabic(typed))
    target = target or element_text(cmd)
    m = _TARGET.match(target)
    name = clean(m["name"].replace('\\"', '"')) if m else ""
    app = clean(app, 40)
    inside = (f" في {app}" if ar else f" in {app}") if app else ""
    typed = clean(typed, 120)
    kind = kind_of(name)
    verb = cmd.verb

    def say(a: str, e: str) -> str:
        return a if ar else e

    if verb in ("type", "el_type"):
        text = clean(cmd.args.get("text", ""), 120)
        into = (say(f" في خانة «{name}»", f" into “{name}”") if name else "") + inside
        ask = say(f"أكتب «{text}»{into}؟", f"Type “{text}”{into}?")
        if "presses Return" in reason:
            kind = SEND
    elif verb == "open":
        what = clean(cmd.args.get("text", ""), 90)
        ask = say(f"أفتح «{what}»؟", f"Open “{what}”?")
    elif verb == "window" and cmd.args.get("action") == "undo_files":
        ask = say(
            "أرجّع آخر تغيير صار في ملفاتك (نقل أو نسخ أو تسمية أو حذف)؟",
            "Undo the last change to your files (a move, copy, rename or delete)?",
        )
        kind = FILES
    elif verb == "window" and cmd.args.get("action") == "delete_files":
        at, _, what = clean(cmd.args.get("text", ""), 90).rpartition("/")
        where = _PLACES_AR.get(at.lower(), at) if at.lower() != "files" else ""
        ask = say(
            f"أحذف «{what}»" + (f" من {where}؟" if where else "؟"),
            f"Delete “{what}”" + (f" from {at}?" if where else "?"),
        )
        kind = BIN
    elif verb == "window" and cmd.args.get("action") == "empty_bin":
        ask = say("أفرّغ سلة المحذوفات كلها؟", "Empty the whole Recycle Bin?")
        kind = GONE
    elif verb == "window":
        what = clean(cmd.args.get("text", ""))
        ask = say(f"أقفل نافذة «{what}»؟", f"Close the “{what}” window?") if what else ""
        ask = ask or say("أقفل النافذة اللي قدامك؟", "Close the window in front?")
        kind = CLOSE
    elif verb in ("press", "hold"):
        combo = "+".join(_keys(cmd))
        if reason.startswith("deletes"):
            ask, kind = say(f"أحذف الشي المحدد{inside}؟", f"Delete what is selected{inside}?"), DELETE
        elif reason.startswith("quits or closes"):
            what = app or say("البرنامج اللي قدامك", "the app in front")
            ask, kind = say(f"أقفل {what}؟", f"Close {what}?"), CLOSE
        elif reason.startswith("opens Run or locks"):
            ask, kind = (
                say(f"أضغط {combo}؟ يفتح «تشغيل» أو يقفل الجهاز.", f"Press {combo}? It opens Run or locks the PC."),
                PC,
            )
        elif reason.startswith("turns the PC off"):
            ask = say(
                f"أضغط {combo} في قائمة ويندوز؟ ممكن يطفي الجهاز أو ينوّمه أو يسجّل خروجك.",
                f"Press {combo} in the Windows menu? It may turn the PC off, put it to sleep or sign you out.",
            )
            kind = PC
        elif typed and "Enter" in combo:
            if kind_of(request) == SEND or reason.startswith("sends"):
                ask, kind = say(f"أرسل «{typed}»{inside}؟", f"Send “{typed}”{inside}?"), None
            else:
                # The field is not known: a chat sends it, a name box keeps it.
                ask = say(f"أضغط Enter بعد «{typed}»{inside}؟", f"Press Enter after “{typed}”{inside}?")
                kind = ENTER
        elif reason.startswith("sends"):
            ask, kind = say(f"أرسل اللي مكتوب{inside}؟", f"Send what is written{inside}?"), SEND
        elif name:
            ask = say(f"أضغط «{name}»{inside}؟", f"Press “{name}”{inside}?")
        else:
            ask = say(f"أضغط {combo}{inside}؟", f"Press {combo}{inside}?")
    elif reason.startswith("turns the PC off"):
        ask = say(f"أضغط «{name}»؟ هذا يوقف شغل الجهاز.", f"Press “{name}”? It ends what the PC is doing.")
        kind = PC
    elif name:
        role = m["role"].strip() if m else ""
        word = _ROLES_AR.get(role, "") if ar else {"menuitem": "item"}.get(role, role)
        if m["within"]:
            ask = say(f"أضغط زر بدون اسم داخل «{name}»{inside}؟", f"Click an unnamed {word} in “{name}”{inside}?")
        else:
            ask = say(
                f"أضغط {word + ' ' if word else ''}«{name}»{inside}؟",
                f"Click {'the ' if word else ''}“{name}” {word}".rstrip() + f"{inside}?",
            )
    elif verb == "drag":
        ask = say(
            f"أسحب بالماوس {_where(cmd, size, ar)}{inside}؟", f"Drag with the mouse {_where(cmd, size, ar)}{inside}?"
        )
    elif "x" in cmd.args:
        ask = say(
            f"أضغط {_where(cmd, size, ar)}{inside}؟ (الزر ما له اسم أقدر أقراه)",
            f"Click {_where(cmd, size, ar)}{inside}? (that button has no name I can read)",
        )
    else:
        ask = say("أكمّل الخطوة الجاية؟", "Do the next step?")

    dialog = re.search(r'in dialog "((?:[^"\\]|\\.)*)', reason or target)
    lines = [ask]
    if dialog:
        text = clean(dialog[1], 90)
        lines.append(say(f"النافذة تقول: «{text}»", f"The window says: “{text}”"))
        kind = kind or kind_of(text)
    if "Defender" in reason:
        lines.append(say("هذا الأمر يغيّر حماية ويندوز.", "This command changes Windows' protection."))
    elif "starts another Windolive" in reason:
        lines.append(say("هذا يشغّل وكيل ثاني يتحكم بالجهاز.", "This starts another agent that controls the PC."))
    elif "escape codes" in reason:
        lines.append(say("النص فيه رموز ممكن تخفي أمر.", "The text has codes that can hide a command."))
    elif kind in _WHY:
        lines.append(_WHY[kind][0 if ar else 1])
    elif kind is None and not typed and (about := kind_of(request)) in (SEND, DELETE, PAY, SIGN_IN):
        lines.append(
            say("أسألك لأن طلبك ", "I ask because your request ")
            + {
                SEND: say("فيه إرسال.", "sends something."),
                DELETE: say("فيه حذف.", "deletes something."),
                PAY: say("فيه دفع أو شراء.", "pays or buys."),
                SIGN_IN: say("فيه تسجيل دخول.", "signs in."),
            }[about]
        )
    if request.strip():
        lines.append(say(f"طلبك: «{clean(request, 100)}»", f"You asked: “{clean(request, 100)}”"))
    return "\n".join(lines)
