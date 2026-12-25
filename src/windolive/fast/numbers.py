"""Numbers on the buttons of the app in front, and picking one by saying it.

"ورني الأرقام" draws a number on every button and field that can be used now;
"اضغط 5", "رقم خمسة" or just "5" then presses that one. It is the way to
reach a button whose name nobody knows, with no guess: the number belongs to
one control, which is read again and must still be there before it is pressed.
"""

from __future__ import annotations

from .text import words

SHOWN_S = 75.0  # the client draws them for 60 s (clients/windows/src/marks.rs)


def _f(text: str) -> frozenset[str]:
    return frozenset(words(text))


_SHOW = _f(
    "ورني وريني وريلي ورينا اظهر اظهري اعرض اعرضي حط حطي حطلي ضع ابي ابغى ابغا بدي عاوز عايز طلع show display put"
)
_HIDE = _f("اخفي خفي شيل شل شيلي ازل امسح امسحي بطل hide remove clear")
_NUMBERS = _f("ارقام الارقام أرقام numbers")
_NUMBER_VERB = _f("رقم رقملي رقمي number")
_BUTTONS = _f("الازرار ازرار الأزرار الزراير زراير buttons controls")
_FILLER = _f(
    "لي على عال فوق ال الشاشه عالشاشه كل كلها الحين الان لو سمحت من فضلك بليز me the on over all of please now screen"
)
_PRESS = _f(
    "اضغط اضغطي اضغطلي اضغطها دوس دوسي كبس اكبس انقر انقري اختار اختر اختاري خذ press click tap choose pick select"
)
_PICK_FILLER = _f("على علي رقم الرقم نمره الزر زر هذا لي لو سمحت please number the button on")

_ONES = {
    "واحد": 1, "وحده": 1, "واحده": 1, "الاول": 1,
    "اثنين": 2, "اتنين": 2, "ثنين": 2, "تنين": 2, "اثنان": 2, "ثنتين": 2, "تنتين": 2,
    "ثلاثه": 3, "تلاته": 3, "ثلاث": 3, "تلات": 3, "تلاثه": 3,
    "اربعه": 4, "اربع": 4,
    "خمسه": 5, "خمس": 5,
    "سته": 6, "ست": 6,
    "سبعه": 7, "سبع": 7,
    "ثمانيه": 8, "تمانيه": 8, "ثمان": 8, "تمنيه": 8, "ثمنيه": 8,
    "تسعه": 9, "تسع": 9,
    "one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6, "seven": 7, "eight": 8, "nine": 9,
}  # fmt: skip
_TEENS = {
    "عشره": 10, "عشر": 10,
    "احدعش": 11, "احداش": 11, "حداشر": 11, "حدعش": 11, "احدعشر": 11,
    "اثنعش": 12, "اطنعش": 12, "اتناشر": 12, "اثناعشر": 12, "طنعش": 12, "اثنعشر": 12,
    "ثلاثطعش": 13, "تلتاشر": 13, "ثلطعش": 13, "تلطعش": 13, "ثلاثتعش": 13,
    "اربعطعش": 14, "اربعتاشر": 14, "اربعتعش": 14,
    "خمسطعش": 15, "خمستاشر": 15, "خمستعش": 15,
    "ستطعش": 16, "ستاشر": 16, "سطعش": 16, "ستعش": 16,
    "سبعطعش": 17, "سبعتاشر": 17, "سبعتعش": 17,
    "ثمنطعش": 18, "تمنتاشر": 18, "ثمنتعش": 18, "تمنطعش": 18,
    "تسعطعش": 19, "تسعتاشر": 19, "تسعتعش": 19,
    "ten": 10, "eleven": 11, "twelve": 12, "thirteen": 13, "fourteen": 14, "fifteen": 15, "sixteen": 16,
    "seventeen": 17, "eighteen": 18, "nineteen": 19,
}  # fmt: skip
_TENS = {
    "عشرين": 20, "عشرون": 20, "ثلاثين": 30, "تلاتين": 30, "اربعين": 40, "خمسين": 50, "ستين": 60,
    "سبعين": 70, "ثمانين": 80, "تمانين": 80, "تسعين": 90,
    "twenty": 20, "thirty": 30, "forty": 40, "fifty": 50, "sixty": 60, "seventy": 70, "eighty": 80, "ninety": 90,
}  # fmt: skip
_HUNDRED = {"ميه": 100, "مايه": 100, "مييه": 100, "hundred": 100}
_VALUES = _ONES | _TEENS | _TENS | _HUNDRED


def _number(tokens: list[str]) -> int | None:
    """`5`, `خمسة وعشرين`, `twenty five`: one whole number, or None."""
    if len(tokens) == 1 and tokens[0].isascii() and tokens[0].isdigit():
        return int(tokens[0]) if len(tokens[0]) <= 3 else None
    total, seen = 0, set()
    for i, word in enumerate(tokens):
        if i and word not in _VALUES and word.startswith("و"):
            word = word[1:]
        if word == "one" and tokens[i + 1 : i + 2] == ["hundred"]:
            continue
        value = _VALUES.get(word)
        if value is None:
            return None
        kind = 3 if value >= 100 else 2 if value >= 20 else 1
        if kind in seen:
            return None  # "خمسه سته": two numbers, not one
        seen.add(kind)
        total += value
    if len(tokens) > 1 and 2 in seen and any(t.removeprefix("و") in _TEENS for t in tokens):
        return None
    return total or None


def asked(text: str) -> bool:
    """Whether `text` asks for the numbers, and for nothing else ("وريني
    أرقام المبيعات" is about a file)."""
    w = words(text)
    if not 2 <= len(w) <= 8:
        return False
    rest = [t for t in w[1:] if t not in _FILLER]
    if w[0] in _SHOW and rest and rest[0] in _NUMBERS:
        return all(t in _BUTTONS for t in rest[1:])
    return w[0] in _NUMBER_VERB and bool(rest) and all(t in _BUTTONS for t in rest)


def hide(text: str) -> bool:
    w = words(text)
    if not 2 <= len(w) <= 6 or w[0] not in _HIDE:
        return False
    rest = [t for t in w[1:] if t not in _FILLER]
    return bool(rest) and rest[0] in _NUMBERS and all(t in _BUTTONS for t in rest[1:])


def chosen(text: str) -> int | None:
    """The number `text` picks, and nothing else in it. Only asked while the
    numbers are up."""
    w = words(text)
    if w and w[0] in _PRESS:
        w = w[1:]
    while w and w[0] in _PICK_FILLER:
        w = w[1:]
    while w and w[-1] in _PICK_FILLER:
        w = w[:-1]
    return _number(w) if 1 <= len(w) <= 4 else None


_HUNDREDS = {
    "ميتين": 200, "مئتين": 200, "ميتان": 200, "مايتين": 200, "ثلاثميه": 300, "تلتميه": 300, "ثلثميه": 300,
    "ثلاثمايه": 300, "اربعميه": 400, "ربعميه": 400, "اربعمايه": 400, "خمسميه": 500, "خمسمايه": 500, "ستميه": 600,
    "ستمايه": 600, "سبعميه": 700, "سبعمايه": 700, "ثمانميه": 800, "ثمنميه": 800, "ثمانمايه": 800, "تسعميه": 900,
    "تسعمايه": 900,
}  # fmt: skip
_SCALES = {
    "الف": 1000, "الاف": 1000, "thousand": 1000, "k": 1000,
    "مليون": 10**6, "ملايين": 10**6, "million": 10**6,
}  # fmt: skip
_TWO = {"الفين": 2000, "مليونين": 2 * 10**6}
# "يومين", "ساعتين": the number two is inside the word.
_PAIRS = _f("يومين ساعتين اسبوعين شهرين سنتين دقيقتين مرتين شخصين نسختين ريالين الاثنين اثنينا both couple twice")


def said(tokens: list[str]) -> set[int]:
    """Every whole number written in words among folded `tokens`:
    "ألف وخمسمية" is 1500, "خمسة وعشرين" is 25. The parts of a longer number
    are in the set as well: it is for asking whether a number was said."""

    def value(run: list[str]) -> int | None:
        if len(run) == 1 and run[0] in _HUNDREDS:
            return _HUNDREDS[run[0]]
        if len(run) > 1 and run[0] in _HUNDREDS and (rest := _number([run[1].removeprefix("و"), *run[2:]])):
            return _HUNDREDS[run[0]] + rest if rest < 100 else None
        return None if any(t.isdigit() for t in run) and len(run) > 1 else _number(run)

    out: set[int] = set()
    total, i = 0, 0  # `total`: thousands so far, for what is added to them
    while i < len(tokens):
        t = tokens[i]
        bare = t[1:] if len(t) > 3 and t.startswith("و") and t not in _VALUES else t
        if bare in _PAIRS:
            out.add(2)
        got = next(((n, v) for n in (4, 3, 2, 1) if (v := value([bare, *tokens[i + 1 : i + n]])) is not None), None)
        if bare in _TWO or bare in _SCALES:
            total += _TWO.get(bare) or _SCALES[bare]
            i += 1
        elif got is not None:
            n, v = got
            i += n
            if i < len(tokens) and tokens[i] in _SCALES:
                total += v * _SCALES[tokens[i]]
                i += 1
            elif bare.isdigit():
                total = 0  # digits speak for themselves (fast/figures.py)
                continue
            else:
                out.add(v)
                if total:
                    out.add(total + v)
                total = 0
                continue
        else:
            total, i = 0, i + 1
            continue
        out.add(total)
    return out
