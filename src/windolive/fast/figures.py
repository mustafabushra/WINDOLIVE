"""Numbers as a page wrote them, and as a line repeats them.

A model that reads a price or a time off the picture gets digits wrong, and
the answer sounds as sure as a right one (0.9.17 live test). The text of the
page is exact, so a number that is said or written down is compared with it.
"""

from __future__ import annotations

import re
from fractions import Fraction

from .numbers import _number
from .text import fold

_LATIN = str.maketrans("٠١٢٣٤٥٦٧٨٩۰۱۲۳۴۵۶۷۸۹٫", "01234567890123456789.")
_NUMBER = re.compile(r"\d+(?:[,٬]\d{3})*(?:\.\d+)?")


def numbers(text: str) -> set[str]:
    """Every number in `text`: Latin digits, no thousands separators, no
    zeros that change nothing ("07" is 7, "1,250.00" is 1250)."""
    out = set()
    for m in _NUMBER.findall(text.translate(_LATIN)):
        whole, _, part = m.replace(",", "").replace("٬", "").partition(".")
        part = part.rstrip("0")
        out.add((whole.lstrip("0") or "0") + (f".{part}" if part else ""))
    return out


def unread(text: str, known: set[str]) -> list[str]:
    """The numbers of two digits or more in `text` that `known` lacks. A
    price said without its fraction is the page's price."""
    whole = known | {n.partition(".")[0] for n in known}
    return sorted(n for n in numbers(text) if len(n) >= 2 and n not in whole)


# ------------------------------------------------------------- a sum
# What a sum is written with, as keys of the calculator.
_SIGNS = {"×": "*", "x": "*", "X": "*", "*": "*", "÷": "/", "/": "/", "+": "+", "-": "-", "−": "-", "–": "-"}
_SPOKEN = {
    "ضرب": "*", "في": "*", "مضروب": "*", "مضروبه": "*", "times": "*", "multiplied": "*",
    "زائد": "+", "زايد": "+", "جمع": "+", "plus": "+",
    "ناقص": "-", "طرح": "-", "minus": "-",
    "تقسيم": "/", "قسمه": "/", "مقسوم": "/", "مقسومه": "/", "على": "/", "علي": "/", "divided": "/", "over": "/",
}  # fmt: skip
_JOINS = frozenset({"في", "على", "علي", "by"})  # the second word of "مقسوم على", "divided by"
_SUM_TOKEN = re.compile(r"\d+(?:[,٬]\d{3})*(?:\.\d+)?|[×÷*/+−–-]|[^\W\d_]+")
_KEYS = re.compile(r"\d+(?:\.\d+)?(?:[-+*/]\d+(?:\.\d+)?)+")
# Around the sum, and nothing more to do than the sum itself.
_ABOUT_A_SUM = frozenset(
    fold(w)
    for w in "افتح افتحي افتحلي شغل ال اله الاله الة الآلة الحاسبة حاسبة احسب احسبي احسبلي امسح امسحي واكتب اكتب اكتبي "
    "فيها عليها ثم بعدين و يساوي تساوي كم الناتج النتيجة الجواب ناتج نتيجة قل قول لي عطني اعطني وش ايش هو هي من فضلك لو سمحت "
    "open the calculator calculate compute clear and then type write in on it what is equals equal how much result tell "
    "me please answer".split()
)


def _sums(text: str) -> tuple[list[str], list[str]]:
    """(the sums in `text` as calculator keys, the words outside them)."""
    tokens = [fold(t) or t for t in _SUM_TOKEN.findall(text.translate(_LATIN))]
    sums, rest = [], []
    run: list[str] = []  # number, sign, number, ...
    i = 0

    def close() -> None:
        nonlocal run
        if len(run) >= 3:
            sums.append("".join(run[: len(run) - (len(run) + 1) % 2]))
        run = []

    while i < len(tokens):
        t = tokens[i]
        if len(run) % 2 == 0:  # a number is due
            n, value = 0, ""
            if t[0].isdigit():
                n, value = 1, t.replace(",", "").replace("٬", "")
            else:
                longest = min(4, len(tokens) - i)
                said = next(((k, v) for k in range(longest, 0, -1) if (v := _number(tokens[i : i + k]))), None)
                if said is not None:
                    n, value = said[0], str(said[1])
            if n:
                run.append(value)
                i += n
                continue
        elif (sign := _SIGNS.get(t) or _SPOKEN.get(t)) is not None:
            run.append(sign)
            i += 2 if t not in _JOINS and i + 1 < len(tokens) and tokens[i + 1] in _JOINS else 1
            continue
        if run:
            close()
            continue  # this word again, outside the sum
        rest.append(t)
        i += 1
    close()
    return sums, rest


def asked_sum(text: str) -> tuple[str, bool] | None:
    """The one sum a request holds, as the calculator's keys ("12*7"), and
    whether it is all of the request. None without one, and with several."""
    sums, rest = _sums(text)
    if len(sums) != 1:
        return None
    return sums[0], all(w in _ABOUT_A_SUM or w.removeprefix("و") in _ABOUT_A_SUM for w in rest)


def keys_of(typed: str) -> str | None:
    """The sum in a line typed into the calculator, without its "=" and its
    spaces; None for anything else."""
    keys = "".join(typed.translate(_LATIN).split()).rstrip("=\n")
    keys = "".join(_SIGNS.get(c, c) for c in keys.replace(",", ""))
    return keys if _KEYS.fullmatch(keys) else None


def worked_out(keys: str) -> Fraction | None:
    """What `keys` come to; None when nothing does (a division by zero)."""
    parts = re.split(r"([-+*/])", keys)
    terms = [Fraction(parts[0])]
    for sign, number in zip(parts[1::2], parts[2::2]):
        n = Fraction(number)
        if sign == "*":
            terms[-1] *= n
        elif sign == "/":
            if not n:
                return None
            terms[-1] /= n
        else:
            terms.append(n if sign == "+" else -n)
    return sum(terms, Fraction(0))


_BELOW_ZERO = re.compile(r"(?:[-−–]|minus|negative|ناقص|سالب)\s*$", re.I)
_POWER = re.compile(r"\d\s*[eE^]")


def shown(display: str) -> Fraction | None:
    """The one number the calculator's display names ("Display is 1,234.5")."""
    text = "".join(c for c in display.translate(_LATIN) if c.isprintable())
    found = list(_NUMBER.finditer(text))
    if len(found) != 1 or _POWER.search(text):
        return None
    n = Fraction(found[0].group().replace(",", "").replace("٬", ""))
    return -n if _BELOW_ZERO.search(text[: found[0].start()]) else n


def same(display: Fraction, result: Fraction) -> bool:
    """Is the display this result, as far as a display has room for it?"""
    return display == result or abs(display - result) <= abs(result) * Fraction(1, 10**12)


def plain(n: Fraction) -> str:
    """`n` as a person writes it: 84, 2.5, 3.333333."""
    return f"{float(n):.6f}".rstrip("0").rstrip(".") if n.denominator != 1 else str(n.numerator)
