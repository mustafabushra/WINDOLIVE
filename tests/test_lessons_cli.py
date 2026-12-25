"""What "دروسي" in the Windows app changes, and what a lesson survives on the
way to the file. The app talks to `windolive.cli` through pipes, in UTF-8."""

import json
import os
import subprocess
import sys

import pytest

from windolive import fast
from windolive.live.memory import GONE, MAX_SHOWN, MAX_WAYS, TAKEN, Memory, MemoryError_

STEPS = ['open "Chrome"', 'click @"حفظ button"', 'type "مرحبا"']


def cli(tmp_path, *args, stdin="", encoding="cp1252"):
    """As the app runs it, on a PC whose pipes use an old code page."""
    env = {
        **os.environ,
        "PYTHONIOENCODING": encoding,
        "PYTHONUTF8": "0",
        "WINDOLIVE_DATA_DIR": str(tmp_path),
        "HOME": str(tmp_path),
        "USERPROFILE": str(tmp_path),
    }
    out = subprocess.run(
        [sys.executable, "-m", "windolive.cli", *args],
        input=stdin.encode("utf-8"),
        capture_output=True,
        env=env,
        timeout=60,
    )
    return out.returncode, out.stdout.decode("utf-8"), out.stderr.decode("utf-8")


@pytest.mark.parametrize("encoding", ["cp1252", "cp1256", "utf-8"])
def test_an_arabic_lesson_is_saved_letter_for_letter(tmp_path, encoding):
    code, _, err = cli(
        tmp_path,
        "memory",
        "learn",
        "تقرير الشهر",
        "--shown",
        stdin=json.dumps(STEPS, ensure_ascii=False),
        encoding=encoding,
    )
    assert code == 0, err
    (way,) = Memory.in_data_dir(tmp_path).load()["ways"]
    assert (way["name"], way["steps"], way["shown"]) == ("تقرير الشهر", STEPS, True)


def lessons(tmp_path, cmd, **ask):
    return cli(tmp_path, "lessons", cmd, stdin=json.dumps(ask, ensure_ascii=False))


def test_one_lesson_is_edited_and_deleted_and_no_other(tmp_path):
    m = Memory.in_data_dir(tmp_path)
    m.learn("تقرير", STEPS, shown=True)
    m.learn("تقرير المبيعات", STEPS, shown=True)
    code, _, err = lessons(tmp_path, "edit", kind="shown", old="تقرير", name="التقرير اليومي", steps=STEPS[:2])
    assert code == 0, err
    ways = m.load()["ways"]
    assert [(w["name"], len(w["steps"])) for w in ways] == [("التقرير اليومي", 2), ("تقرير المبيعات", 3)]
    # The name decides, whole: "التقرير" alone deletes nothing.
    code, _, err = lessons(tmp_path, "delete", kind="shown", old="التقرير")
    assert code == 2 and err.strip() == f"error: {GONE}"
    assert lessons(tmp_path, "delete", kind="shown", old="التقرير اليومي")[0] == 0
    assert [w["name"] for w in m.load()["ways"]] == ["تقرير المبيعات"]


def test_a_name_that_is_taken_or_a_step_that_is_none_changes_nothing(tmp_path):
    m = Memory.in_data_dir(tmp_path)
    m.learn("الشغل", STEPS, shown=True)
    m.learn("الاجتماع", STEPS, shown=True)
    before = m.load()
    for name, steps, why in (
        ("الاجتماع", STEPS, TAKEN),
        ("الشغل", [], "no steps"),
        ("الشغل", ["format the disk"], "not a command line"),
        ("", STEPS, "a name is empty"),
    ):
        with pytest.raises(MemoryError_, match=why.split(":")[0]):
            m.edit_shown("الشغل", name, steps)
    assert m.load() == before


def test_a_lesson_is_never_dropped_to_make_room(tmp_path):
    m = Memory.in_data_dir(tmp_path)
    for i in range(MAX_WAYS + 3):
        m.learn(f"lesson {i}", STEPS, shown=True)
    for i in range(MAX_WAYS + 3):
        m.learn(f"own {i}", STEPS)
    ways = m.load()["ways"]
    assert sum(w["shown"] for w in ways) == MAX_WAYS + 3
    assert [w["name"] for w in ways if not w["shown"]] == [f"own {i}" for i in range(3, MAX_WAYS + 3)]
    assert m.prompt_block().count("\n- ") == MAX_WAYS, "the prompt stays short"
    for i in range(MAX_WAYS + 3, MAX_SHOWN):
        m.learn(f"lesson {i}", STEPS, shown=True)
    with pytest.raises(MemoryError_, match="delete one first"):
        m.learn("one more", STEPS, shown=True)
    m.learn("lesson 0", STEPS[:1], shown=True)  # the same one again is fine


def test_a_lesson_said_in_words(tmp_path):
    p = fast.Phrases.in_data_dir(tmp_path)
    for said, means in (("الشغل", "افتح التنزيلات"), ("الراحة", "افتح يوتيوب")):
        assert p.teach(fast.key_of(said), said, means)
    ask = {"kind": "said", "old": "الشغل", "name": "وقت الشغل", "means": "افتح المستندات"}
    assert lessons(tmp_path, "edit", **ask)[0] == 0
    assert p.meaning(fast.key_of("وقت الشغل")) == "افتح المستندات"
    assert p.meaning(fast.key_of("الشغل")) is None
    code, _, err = lessons(tmp_path, "edit", kind="said", old="وقت الشغل", name="الراحة", means="افتح كروم")
    assert code == 2 and "taken" in err
    assert p.meaning(fast.key_of("الراحة")) == "افتح يوتيوب"
    assert lessons(tmp_path, "delete", kind="said", old="الراحة")[0] == 0
    assert [e["text"] for e in p.items()["taught"]] == ["وقت الشغل"]


def test_nonsense_on_stdin_is_a_refusal_not_a_crash(tmp_path):
    for text in ("", "[]", "{", '{"kind": "other"}'):
        code, _, err = cli(tmp_path, "lessons", "edit", stdin=text)
        assert code == 2 and err.startswith("error: ") and "Traceback" not in err
