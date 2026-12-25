"""Is this the button the user asked for?

"اضغط على زر الإرسال" once pressed "Talk to Claude": the box was empty, so
the app showed its voice button where Send had been. The planner's choice is
compared with the words of the request before it is pressed.
"""

from __future__ import annotations

import re

from .text import fold

_SAME = tuple(
    (frozenset(fold(w) for w in ar.split("|")), re.compile(rf"\b(?:{en})\b|{ar_name}", re.I))
    for ar, en, ar_name in (
        ("ارسال|الارسال|ارسل|send|submit", "send|submit|post|reply", "إرسال|ارسال|أرسل|ارسل"),
        ("حفظ|الحفظ|save", "save", "حفظ"),
        ("الغاء|الالغاء|cancel", "cancel", "إلغاء|الغاء"),
        ("موافق|الموافقه|ok|okay", "ok|okay|yes|accept|agree|allow", "موافق|نعم|قبول|سماح"),
        ("التالي|next", "next|continue", "التالي|متابعة"),
        ("متابعه|المتابعه|استمرار|continue", "continue|next|proceed", "متابعة|استمرار|التالي"),
        ("بحث|البحث|search", "search|find|go", "بحث"),
        ("تحميل|التحميل|تنزيل|التنزيل|download", "download", "تحميل|تنزيل"),
        ("حذف|الحذف|delete", "delete|remove|trash", "حذف|إزالة"),
        ("نسخ|النسخ|copy", "copy", "نسخ"),
        ("مشاركه|المشاركه|share", "share", "مشاركة"),
        ("ارفاق|الارفاق|المرفقات|attach", "attach|attachment|upload|add files?", "إرفاق|ارفاق|رفع"),
    )
)
PRESS = frozenset(map(fold, "اضغط اضغطي تضغط انقر كبس اكبس دوس press click hit tap".split()))
_ASK_VOICE = re.compile(
    r"صوت|ميكروفون|مايك|كلم|تكلم|اتصل|اتصال|مكالم|\b(?:voice|talk|mic|microphone|call|dictat\w*)\b", re.I
)
_VOICE = re.compile(r"\b(?:talk to|voice|microphone|mic|dictat\w+|audio|call)\b|ميكروفون|صوت|اتصال|تحدث", re.I)
_SENDS = re.compile(r"(?:^|\s)[وف]?(?:ا?رسل|ابعث|ابعت|ارسال|الارسال|send)(?:ها|ه|لي)?(?=\s|$)", re.I)


def wrong(folded: list[str], names: list[str]) -> bool:
    """Is a button with these `names` surely not the one that was asked for?"""
    names = [n for n in names if n.strip()]
    if not names:
        return False
    if len(folded) <= 7 and folded and folded[0] in PRESS:
        for words, same in _SAME:
            if any(w in words for w in folded[1:]):
                return not any(same.search(n) for n in names)
    text = " ".join(folded)
    return bool(_SENDS.search(text)) and not _ASK_VOICE.search(text) and all(_VOICE.search(n) for n in names)


def only_a_press(folded: list[str]) -> bool:
    """Is pressing something all that was asked ("اضغط على موافق")?"""
    return bool(folded) and folded[0] in PRESS


def right(folded: list[str], elements: dict[int, list[str]]) -> int | None:
    """The one button in `elements` that has the name asked for."""
    for words, same in _SAME:
        if any(w in words for w in folded):
            fits = [n for n, names in elements.items() if any(same.search(x) for x in names)]
            return fits[0] if len(fits) == 1 else None
    return None
