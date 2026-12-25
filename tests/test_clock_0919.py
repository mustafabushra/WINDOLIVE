"""The time and the date come from this computer's clock, read by the code,
and are written the way they are said."""

import asyncio
import time
from datetime import datetime, timedelta

import pytest

from test_fast_flow import play
from windolive import clock, fast
from windolive.live.agent import Heard, LiveAgent
from windolive.server.broker import Broker, tells_time


@pytest.mark.parametrize(
    "text, about",
    [
        ("كم الساعة؟", "time"),
        ("كم الساعة الحين", "time"),
        ("الساعة كم", "time"),
        ("الساعة كم الحين؟", "time"),
        ("كم الوقت", "time"),
        ("ممكن تقول لي كم الساعة", None),  # goes on as today
        ("قل لي كم الساعة", "time"),
        ("what time is it?", "time"),
        ("What's the time?", "time"),
        ("tell me the time", "time"),
        ("وش التاريخ اليوم؟", "date"),
        ("كم التاريخ", "date"),
        ("ايش اليوم", "date"),
        ("what's the date today", "date"),
        ("what day is it?", "date"),
        ("كم الساعة والتاريخ", "both"),
        ("what's the time and the date", "both"),
        ("كم الساعة في لندن", None),
        ("متى الاجتماع", None),
        ("ذكرني الساعة 5", None),
        ("what time is it in New York", None),
        ("what time is the meeting", None),
        ("كم الساعة وافتح كروم", None),
        ("افتح الساعة", None),
        ("التاريخ الهجري", None),
    ],
)
def test_only_the_time_and_date_here_and_now(text, about):
    assert fast.own.asks_clock(text) == about


@pytest.fixture
def at(monkeypatch):
    def fix(*when):
        class Fixed(datetime):
            @classmethod
            def now(cls, tz=None):
                return cls(*when, tzinfo=tz)

        monkeypatch.setattr(clock, "datetime", Fixed)

    return fix


def test_now_as_it_is_said(at):
    at(2026, 12, 25, 3, 58)
    assert clock.spoken_now(True) == "الساعة 3:58 صباحاً."
    assert clock.spoken_now(True, "date") == "اليوم الجمعة 25 ديسمبر 2026."
    assert clock.spoken_now(False, "both") == "It is 3:58 AM. Today is Friday 25 December 2026."


@pytest.mark.skipif(not hasattr(time, "tzset"), reason="the zone cannot be changed in a process here")
@pytest.mark.parametrize(
    "zone, offset", [("Asia/Riyadh", "+03:00"), ("America/New_York", "-05:00"), ("Asia/Kolkata", "+05:30")]
)
def test_it_is_the_zone_of_this_computer(monkeypatch, zone, offset):
    monkeypatch.setenv("TZ", zone)
    time.tzset()
    try:
        if zone != "America/New_York":  # summer time there
            assert clock.utc_offset() == "UTC" + offset
        here = datetime.now()
        assert clock.spoken_now(False) in {
            f"It is {clock._hour(t.hour, t.minute, False)}." for t in (here, here + timedelta(minutes=1))
        }
    finally:
        monkeypatch.undo()
        time.tzset()


@pytest.mark.parametrize(
    "text, said",
    [
        ("الملف من 13:02:56", "الملف من 1:02 ظهراً"),
        ("2026-12-25 13:02:56", "2026-12-25 1:02 ظهراً"),
        ("saved at 09:05:10", "saved at 9:05 صباحاً"),
        ("الرحلة 7:50 مساء", "الرحلة 7:50 مساء"),
        ("at 10:30", "at 10:30"),  # nobody said which half of the day
        ("at 1:05 PM", "at 1:05 PM"),
        ("ratio 16:9", "ratio 16:9"),
        ("::1", "::1"),
    ],
)
def test_written_times_are_said(text, said):
    assert clock.spoken_times(text, True) == said


@pytest.mark.parametrize(
    "text, asked, held",
    [
        ("الساعة الحين 12:58", False, True),
        ("الساعة 12:58", True, True),
        ("الساعة 12:58", False, False),
        ("الساعة الآن الثانية عشرة", False, True),
        ("It's 12:58 AM", True, True),
        ("the time is 12:58", False, True),
        ("آخر لقطة اليوم 3:53", True, False),
        ("the flight is at 7:50", True, False),
        ("تم الحفظ الساعة 3", False, False),
        ("ما أعرف الساعة الحين", False, False),
        ("تبغاني أقول لك الساعة الحين؟", False, False),
        ("لحظة", True, False),
    ],
)
def test_what_counts_as_telling_the_time(text, asked, held):
    assert tells_time(text, asked) is held


def test_only_a_time_the_code_gave_is_backed():
    t = [100.0]
    door = Broker(lambda: t[0])
    assert not door.backs("clock", 0)
    door.gave_time()
    assert door.backs("clock", 0)
    t[0] += 5
    assert door.backs("clock", t[0])  # also when the user spoke again since
    t[0] += 120
    assert not door.backs("clock", 0)


def test_the_time_is_told_without_a_model_and_also_while_a_job_runs(monkeypatch):
    async def script(pc):
        out = await pc.s.ask("كم الساعة؟", heard=True)
        assert out["clock"] and out["say"].startswith("الساعة ")
        assert pc.s.broker.backs("clock", 0) and pc.s.fast_knows("كم الساعة؟")
        monkeypatch.setattr(pc.s, "turn_busy", lambda: True)
        assert (await pc.s.ask("what's the date?"))["say"].startswith("Today is ")
        assert not pc.s.waiting

    play(monkeypatch, script)


def test_a_time_the_voice_made_up_is_not_played_and_the_code_says_the_right_one():
    sent, spoken = [], []

    class Backend:
        async def send_text(self, text):
            sent.append(text)

    class S:
        broker = Broker()
        clock = clock.SessionClock()

        def tell_time(self, ar, about="time"):
            spoken.append((ar, about))
            self.broker.gave_time()
            return "الساعة 3:58 صباحاً."

    a = LiveAgent.__new__(LiveAgent)
    a.s, a.backend, a.smart, a.trace = S(), Backend(), True, []
    a.heard = Heard()
    a.user_text, a.user_spoke_t, a.corrected = "كم الساعة؟", 0.0, False
    assert not a._may_say("الساعة 12:58 صباحاً")
    a.unsaid, a.unsaid_claim = True, a._claim("الساعة 12:58 صباحاً")
    asyncio.run(a._correct())
    assert spoken == [(True, "time")] and "الساعة 3:58 صباحاً" in sent[0]
    assert a._may_say("الساعة 3:58 صباحاً")


def test_the_time_is_told_once_when_the_voice_made_one_up():
    from test_voice_path import answers, live, says

    async def go(agent, sent):
        agent.smart, agent.has_words = True, True
        await says(agent, "كم الساعة؟")
        await answers(agent, "الساعة الحين 12:58 صباحاً.")
        assert sent == [], "the same question is not run a second time"
        (note,) = [c.args[0] for c in agent.backend.send_text.call_args_list]
        assert clock.spoken_now(True)[:8] in note

    live(go, known=("كم الساعة؟",))
