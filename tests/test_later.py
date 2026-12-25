"""A command with a time in it: the first half runs now, the second on a
timer, and nothing in between is claimed. From 0.9.10 on his laptop: "شغل
البلوتوث وخليه شغال لمدة دقيقتين ثم قفله" was planned by a model, which
switched it on, off three seconds later, and said it would go off in two
minutes."""

from __future__ import annotations

import pytest
from test_queue import play

from windolive.fast import later


@pytest.mark.parametrize(
    "said, now, seconds, then",
    [
        ("شغل البلوتوث، وخليه شغال لمدة دقيقتين، ثم قفله.", "شغل البلوتوث", 120, ""),
        ("شغل البلوتوث وخليه دقيقتين ثم قفله", "شغل البلوتوث", 120, ""),
        ("اكتم الصوت لمدة خمس دقايق", "اكتم الصوت", 300, ""),
        ("اكتم الصوت لمدة دقيقة ثم رجعه", "اكتم الصوت", 60, ""),
        ("سكر كروم بعد عشر دقايق", "", 600, "سكر كروم"),
        ("بعد ساعة ونص اقفل الوورد", "", 5400, "اقفل الوورد"),
        ("خلي الصوت 50 بعد ربع ساعة", "", 900, "خلي الصوت 50"),
        ("turn bluetooth on for 2 minutes then turn it off", "turn bluetooth on", 120, ""),
        ("mute for half an hour", "mute", 1800, ""),
    ],
)
def test_the_two_halves(said, now, seconds, then):
    t = later.split(said)
    assert t is not None and (t.now, t.seconds, t.then) == (now, seconds, then)


@pytest.mark.parametrize(
    "said",
    [
        "افتح كروم",
        "الاغنية اللي بعدها",
        "ابحث عن فنادق لمدة 3 ليالي",
        "علي السطوع بعد ثانيتين",  # shorter than a timer is worth
        "اكتم الصوت لمدة يومين",  # not a time read for sure
        "ليش الصوت واطي بعد دقيقتين؟",
    ],
)
def test_not_a_timed_command(said):
    assert later.split(said) is None


def test_the_time_said_back():
    assert later.spoken(120, True) == "دقيقتين"
    assert later.spoken(60, True) == "دقيقة"
    assert later.spoken(300, True) == "5 دقايق"
    assert later.spoken(3600, True) == "ساعة"
    assert later.spoken(90, True) == "90 ثانية"
    assert later.spoken(120, False) == "2 minutes"


def test_what_ends_what():
    assert later.opposite(["window bluetooth_on"]) == ("window bluetooth_off",)
    assert later.opposite(["window mute"]) == ("window unmute",)
    assert later.opposite(['open "Notepad"']) is None


def test_bluetooth_for_a_while_goes_off_when_the_time_has_passed(monkeypatch):
    monkeypatch.setattr(later, "MIN_S", 0)
    monkeypatch.setitem(later._DUAL, "دقيقتين", 0.4)

    async def script(pc):
        await pc.say("شغل البلوتوث، وخليه شغال لمدة دقيقتين، ثم قفله.")
        await pc.answer("window bluetooth_on")
        await pc.quiet(0.15)
        assert pc.lines == ["window bluetooth_on"]  # off is not sent early
        assert pc.s.later_count() == 1
        await pc.answer("window bluetooth_off")
        assert pc.lines == ["window bluetooth_on", "window bluetooth_off"]
        assert pc.s.later_count() == 0

    play(monkeypatch, script)


def test_stop_forgets_what_was_kept_for_later(monkeypatch):
    monkeypatch.setattr(later, "MIN_S", 0)
    monkeypatch.setitem(later._DUAL, "دقيقتين", 0.4)

    async def script(pc):
        await pc.say("اكتم الصوت لمدة دقيقتين")
        await pc.answer("window mute")
        await pc.pump(lambda: bool(pc.ended))
        assert pc.s.later_count() == 1
        await pc.s.stop(why="test")
        assert pc.s.later_count() == 0
        await pc.quiet(0.6)
        assert pc.lines == ["window mute"]

    play(monkeypatch, script)


def test_a_command_for_later_only_answers_now(monkeypatch):
    monkeypatch.setattr(later, "MIN_S", 0)
    monkeypatch.setitem(later._DUAL, "دقيقتين", 0.3)

    async def script(pc):
        await pc.say("اكتم الصوت بعد دقيقتين")
        await pc.pump(lambda: bool(pc.ended))
        assert pc.lines == []
        await pc.answer("window mute")

    play(monkeypatch, script)


def test_a_timed_request_this_path_cannot_do_is_not_cut_up(monkeypatch):
    async def script(pc):
        await pc.say("شغل البلوتوث")  # a plain one works
        await pc.answer("window bluetooth_on")
        assert pc.s._timed(later.split("ارسم شجرة لمدة دقيقتين"), None) is None
        assert pc.s.later_count() == 0

    play(monkeypatch, script)
