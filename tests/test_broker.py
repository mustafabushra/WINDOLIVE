"""The one door (server/broker.py): one record for each request, whoever made
it. The same command is known in other words, a failing one is not tried for
ever, one that was taken back never runs, a yes counts only on the screen,
and the voice says "done" only when the record says it."""

import asyncio
import json
from unittest.mock import AsyncMock

import pytest

from test_queue import play
from test_instant import send

from windolive.commands import parse_line
from windolive.config import Config
from windolive.live.agent import CONSENT_CLOSED_NOTE, CONSENT_NOTE, LiveAgent
from windolive.live.base import LiveEvent
from windolive.live.fake import FakeLiveBackend
from windolive.server import broker
from windolive.server.broker import Broker, claimed, fingerprint
from windolive.server.job import OK, Job
from windolive.server.session import Session


class Clock:
    def __init__(self):
        self.t = 100.0

    def __call__(self):
        return self.t


def ended(door, said, state=broker.DONE, command=(), did=(), source=broker.VOICE):
    r = door.add(said, source, command)
    door.run(r, r.n)
    door.end(r, state, "why it failed")
    r.did = frozenset(did)
    return r


# ------------------------------------------------------------- the same wish


def test_a_state_has_one_fingerprint_and_a_step_has_none():
    assert fingerprint(['open "Word"']) == fingerprint(['open "word"']) != ()
    assert fingerprint(["window desktop"]) and fingerprint(['window volume "30"'])
    for line in ("press volumeup", 'window volume "+10"', "window brighter", "press control+z", "scroll down 3"):
        assert fingerprint([line]) == (), line
    assert fingerprint(['open "Word"', "press volumeup"]) == ()


def test_the_same_command_in_other_words_runs_once(monkeypatch):
    """The live test: "افتح سطح المكتب", then "أظهر سطح المكتب" twice."""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح سطح المكتب")
        await pc.waiting(1)
        await pc.say("أظهر سطح المكتب")
        await pc.say("وريني سطح المكتب")
        await pc.say("open Downloads")  # the running one, in English
        await pc.quiet()
        assert len(pc.s.waiting) == 1
        await pc.answer('open "Downloads"')
        await pc.answer("window desktop")
        await pc.quiet()
        await pc.say("أظهر سطح المكتب")  # right after it was done
        await pc.pump(lambda: "تم قبل لحظات." in pc.said)
        assert pc.lines == ['open "Downloads"', "window desktop"]

    play(monkeypatch, script)


def test_a_step_repeats_as_often_as_it_is_asked(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.answer('open "Downloads"')
        for _ in range(2):
            await pc.say("كبر السطوع")
            await pc.answer("window brighter")
            await pc.quiet(0.1)
        assert pc.lines[1:] == ["window brighter"] * 2

    play(monkeypatch, script)


def test_what_came_between_makes_it_a_new_wish():
    clock = Clock()
    door, desktop, word = Broker(clock), ("window desktop",), ('open "word"',)
    ended(door, "افتح سطح المكتب", command=desktop)
    assert door.twin("اظهر سطح المكتب", desktop) is not None
    assert door.twin("اظهر سطح المكتب", desktop, broker.TYPED) is None  # typed after it was heard: a correction
    ended(door, "افتح الوورد", command=word)
    assert door.twin("اظهر سطح المكتب", desktop) is None
    clock.t += broker.JUST_S + 1
    assert door.twin("افتح الوورد", word) is None


# ------------------------------------------------------- it does not try forever


def test_a_request_that_failed_three_times_stops_and_says_why(monkeypatch):
    async def script(pc):
        for _ in range(3):
            await pc.say("افتح الوورد")
            await pc.answer('open "Word"', error="not_found: Word")
            await pc.quiet(0.15)
        await pc.say("شغل الوورد")  # other words, the same command
        await pc.pump(lambda: any("جربته 3 مرات" in s for s in pc.said))
        assert "السبب:" in pc.said[-1]
        assert pc.lines == ['open "Word"'] * 3

    play(monkeypatch, script)


def test_the_count_starts_again_after_a_success_or_a_while():
    clock = Clock()
    door, word = Broker(clock), ('open "word"',)
    for _ in range(3):
        ended(door, "x", broker.FAILED, word)
    assert door.worn_out("y", word) is not None
    clock.t += broker.TRIES_S + 1
    assert door.worn_out("y", word) is None
    for state in (broker.FAILED, broker.FAILED, broker.DONE, broker.FAILED):
        ended(door, "x", state, word)
    assert door.worn_out("y", word) is None


# --------------------------------------------------------- taken back, replaced


def test_a_waiting_request_that_was_taken_back_never_runs(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.say("افتح الآلة الحاسبة")
        await pc.waiting(2)
        await pc.say("الغي الوورد")
        await pc.pump(lambda: any("شلت «افتح الوورد»" in s for s in pc.said))
        assert len(pc.s.waiting) == 1
        await pc.answer('open "Downloads"')
        await pc.answer('open "Calculator"')
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'open "Calculator"']
        states = {r.said: r.state for r in pc.s.broker.requests}
        assert states["افتح الوورد"] == broker.WITHDRAWN

    play(monkeypatch, script)


def test_a_changed_request_replaces_the_one_it_is_about(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        # About the waiting one: the running job is left alone.
        await pc.s.replace_request("افتح الوورد وكبره")
        await pc.waiting(0)
        assert not pc.stops and pc.s.turn_busy()
        # About the running one: that is stopped, and what waits stays.
        await pc.say("افتح الآلة الحاسبة")
        await pc.waiting(1)
        await pc.s.replace_request("افتح التنزيلات ورتبها")
        await pc.fresh()
        await pc.answer('open "Calculator"')
        assert pc.lines == ['open "Downloads"', 'open "Calculator"']

    play(monkeypatch, script)


# ------------------------------------------------------------ a yes on the screen


def test_a_yes_in_words_does_not_answer_the_window(monkeypatch):
    async def script(pc):
        asked = []
        seen = pc.pump

        await pc.say("فرغ سلة المحذوفات")
        async with asyncio.timeout(5):
            while not asked:
                event = json.loads(await pc.ws.recv())
                if event["type"] == "confirm.request":
                    asked.append(event["data"])
        assert pc.s.broker.consent is not None
        for yes in ("نعم", "yes"):
            await pc.say(yes)
        await seen(lambda: len(pc.said) >= 2)
        assert "بالزر فقط" in pc.said[-2] and "Only a click" in pc.said[-1]
        assert not pc.s.waiting and pc.lines == [], "nothing ran and nothing waits"
        await send(pc.ws, "confirm.reply", confirm_id=asked[0]["confirm_id"], approved=True)
        await pc.answer("window empty_bin")
        await pc.quiet()
        assert pc.s.broker.consent is None

    play(monkeypatch, script)


# ------------------------------------------------------------- another program


def test_another_program_comes_through_the_same_door(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        with pytest.raises(ValueError, match="busy"):
            await pc.s.call("run_task", text="open Calculator")
        await pc.answer('open "Downloads"')
        await pc.answer('open "Word"')
        await pc.quiet()
        out = await pc.s.call("run_task", text="open Calculator")
        await pc.answer('open "Calculator"')
        await pc.quiet()
        r = pc.s.broker.of_task(out["task_id"])
        assert r.source == broker.MCP and r.state in (broker.DONE, broker.UNCHECKED)
        assert pc.lines == ['open "Downloads"', 'open "Word"', 'open "Calculator"']

    play(monkeypatch, script)


def test_what_the_app_keeps_by_itself_is_known_without_its_content():
    clock = Clock()
    door = Broker(clock)
    for kind in broker.ENTRIES:
        door.entry(kind)
    door.entry("teach_start")
    assert door.teaching
    clock.t += broker.TEACH_MAX_S + 1  # the app died while teaching
    assert not door.teaching
    door.entry("teach_start")
    door.entry("teach_end")
    assert not door.teaching
    with pytest.raises(ValueError):
        door.entry("key sk-123")


# --------------------------------------------------- a connection that drops


def test_a_job_cut_by_the_connection_is_told_once_and_not_repeated(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات وافتح الوورد")
        await pc.answer('open "Downloads"')
        await pc.answer("wait 400")
        await pc.command('open "Word"')
        door = pc.s.broker
        await pc.s.close()
        assert "انقطع الاتصال بالبرنامج" in door.unsaid and "ما أعيده من نفسي" in door.unsaid
        assert pc.s.say_unsaid() and pc.s.say_unsaid() == ""

    play(monkeypatch, script)


# ------------------------------------------------------- what the voice may say


@pytest.mark.parametrize(
    "said, claim",
    [
        ("تم الحجز بنجاح", "any"),
        ("تم حفظ الملف", "save"),
        ("فتحت لك الوورد", "open"),
        ("أرسلت الرسالة", "send"),
        ("All done!", "any"),
        ("I've saved it", "save"),
        ("لحظة", None),
        ("ما تم الحفظ", None),
        ("لسه ما خلصت", None),
        ("هل تم الحجز؟", None),
        ("It is not done yet", None),
        ("إذا خلصت أقول لك", None),
        ("بفتح الوورد", None),
    ],
)
def test_what_counts_as_a_claim(said, claim):
    assert claimed(said) == claim


def test_only_a_record_backs_a_claim():
    door = Broker(Clock())
    assert not door.backs("any", 0)  # "تم الحجز" with no job at all
    ended(door, "افتح الوورد", did=["open"])
    assert door.backs("any", 0) and door.backs("open", 0)
    assert not door.backs("save", 0) and not door.backs("send", 0)
    ended(door, "احفظ", broker.UNCHECKED, did=["save_as"])
    assert not door.backs("any", 0) and not door.backs("save", 0)
    r = door.add("شي ثاني", broker.VOICE)
    door.run(r, 99)
    assert not door.backs("any", 0)


VOICE = LiveEvent("audio_out", audio=b"\x01\x02" * 8)


def words(text):
    return LiveEvent("transcript_out", text=text)


def live(go, smart=True):
    async def run():
        s = Session(Config(provider="fake:scripted", decider="local", grounder=""), ws=AsyncMock())
        agent = LiveAgent(s, FakeLiveBackend(), None, None, smart=smart)
        agent.speak = True
        agent.backend.send_text = AsyncMock()
        media = s.emit_media = AsyncMock()
        s.emit = AsyncMock()
        try:
            await go(s, agent, lambda: media.await_count)
        finally:
            await agent.close()

    asyncio.run(run())


def test_a_done_that_nobody_recorded_is_not_heard():
    async def go(s, agent, heard):
        agent.has_words = True
        await agent._on_event(VOICE)
        await agent._on_event(words("تم الحجز بنجاح"))
        await agent._on_event(VOICE)
        assert heard() == 0
        await agent._on_event(LiveEvent("turn_complete"))
        note = agent.backend.send_text.await_args.args[0]
        assert "NOT played" in note and s.broker.standing(True) in note or s.broker.standing(False) in note
        # It insists: the app says what is known, and there is no third round.
        await agent._on_event(words("تم الحجز"))
        await agent._on_event(LiveEvent("turn_complete"))
        assert heard() == 0 and agent.backend.send_text.await_count == 1
        assert s.emit.await_args.args[0] == "say" or any(c.args[0] == "say" for c in s.emit.await_args_list)
        # An honest sentence is heard.
        await agent._on_event(VOICE)
        await agent._on_event(words("ما قدرت أحجز"))
        assert heard() == 1

    live(go)


ENDS = [
    broker.DONE,
    broker.UNCHECKED,
    broker.FAILED,
    broker.ASKED,
    broker.STOPPED,
    broker.WITHDRAWN,
    broker.PREVIEW,
]


@pytest.mark.parametrize("ar", [True, False])
@pytest.mark.parametrize("state", ENDS)
def test_work_that_ended_is_never_called_undone(state, ar):
    nothing = Broker(Clock()).standing(ar)
    clock = Clock()
    door = Broker(clock)
    ended(door, "افتح الوورد", state, did=["open"])
    known = door.standing(ar, since=0)
    assert known != nothing and nothing not in known and door.stand(0) == state
    # He spoke again and nothing began since: both are said.
    clock.t += 1
    later = door.standing(ar, since=clock.t)
    assert known in later and later != known and nothing not in later
    assert door.stand(clock.t) == f"before {state}"


def test_every_end_has_its_own_sentence():
    said = set()
    for state in ENDS:
        door = Broker(Clock())
        ended(door, "x", state)
        said.add(door.standing(True))
    assert len(said) == len(ENDS)


def test_a_finished_request_is_told_with_its_steps():
    door = Broker(Clock())
    job = Job()
    job.add(parse_line('open "Word"'), OK, "", by=0)
    r = door.add("افتح الوورد", broker.VOICE)
    door.run(r, 1)
    door.end(r, broker.DONE, job=job)
    assert door.standing(True) == "الطلب خلص: فتح «Word»."
    assert "open" in door.standing(False)


CLAIMS = {
    "busy": "جاري البحث",
    "save": "تم حفظ الملف",
    "write": "كتبته لك",
    "close": "تم إغلاق النافذة",
    "open": "تم فتح المجلد",
    "delete": "تم حذف الملف",
    "send": "تم الإرسال",
    "any": "تم الحجز",
}


@pytest.mark.parametrize("state", ENDS)
@pytest.mark.parametrize("claim", CLAIMS)
def test_a_held_sentence_is_answered_with_how_the_request_ended(capfd, claim, state):
    """Finding 38 of the 0.9.18 test: after a finished search, "جاري البحث"
    was held and the voice was told that nothing was done."""

    async def go(s, agent, heard):
        agent.heard.text = "ابحث عن الطقس"
        r = s.broker.add("ابحث عن الطقس", broker.VOICE)
        s.broker.run(r, 1)
        s.broker.end(r, state)
        await agent._on_event(words(CLAIMS[claim]))
        await agent._on_event(LiveEvent("turn_complete"))
        if state == broker.DONE and claim == "any":
            assert agent.backend.send_text.await_count == 0  # it is true
            return
        note = agent.backend.send_text.await_args.args[0]
        assert s.broker.standing(False) in note or s.broker.standing(True) in note
        assert "ما سويت شي" not in note and "Nothing was done" not in note
        out = "".join(capfd.readouterr())
        assert f"voice check: a sentence was not played (claim: {claim}; record: {state})" in out
        assert CLAIMS[claim] not in out

    live(go)


def test_a_done_with_a_record_is_heard():
    async def go(s, agent, heard):
        r = s.broker.add("افتح الوورد", broker.VOICE)
        s.broker.run(r, 1)
        s.broker.end(r, broker.DONE)
        await agent._on_event(words("تم"))
        await agent._on_event(VOICE)
        await agent._on_event(LiveEvent("turn_complete"))
        assert heard() == 1 and agent.backend.send_text.await_count == 0

    live(go)


def test_a_voice_without_words_is_not_held_for_ever():
    async def go(s, agent, heard):
        await agent._on_event(VOICE)  # no words were ever sent by this model
        assert heard() == 1
        await agent._on_event(LiveEvent("turn_complete"))
        agent.has_words = True
        await agent._on_event(VOICE)
        assert heard() == 1
        await agent._on_event(LiveEvent("turn_complete"))
        assert heard() == 2

    live(go)


def test_the_voice_is_told_that_a_window_waits_for_a_click():
    async def go(s, agent, heard):
        r = s.broker.add("فرغ السلة", broker.VOICE)
        s.broker.run(r, 1)
        s.current, s.live = 1, agent
        with s.consent_open("أفرغ السلة؟"):
            await asyncio.gather(*list(agent.notes))
            assert agent.backend.send_text.await_args.args[0] == CONSENT_NOTE.format("أفرغ السلة؟")
            assert r.state == broker.CONSENT
        assert r.state == broker.RUNNING
        s.live = None

    live(go)


def test_press_yes_is_not_said_after_the_answer():
    """Finding 43 of the 0.9.18 test."""

    async def go(s, agent, heard):
        r = s.broker.add("فرغ السلة", broker.VOICE)
        s.broker.run(r, 1)
        s.current, s.live, agent.working_on = 1, agent, 1
        sent = agent.backend.send_text
        # Answered while the voice was still talking: the note never goes out.
        agent.replying = True
        with s.consent_open("أفرغ السلة؟"):
            await asyncio.sleep(0.1)
        agent.replying = False
        await asyncio.gather(*list(agent.notes), return_exceptions=True)
        assert sent.await_count == 0
        # Answered before the voice said a word of it: it is not heard, and
        # the model is told that the window is gone.
        with s.consent_open("أفرغ السلة؟"):
            await asyncio.gather(*list(agent.notes))
        await agent._on_event(words("اضغط نعم على الشاشة"))
        await agent._on_event(VOICE)
        assert heard() == 0
        await agent._on_event(LiveEvent("turn_complete"))
        await asyncio.gather(*list(agent.notes))
        assert sent.await_args.args[0] == CONSENT_CLOSED_NOTE
        # What the user says next is answered aloud.
        await agent._on_event(LiveEvent("activity", active=True))
        await agent._on_event(LiveEvent("activity", active=False))
        await agent._on_event(words("أبشر"))
        await agent._on_event(VOICE)
        assert heard() == 1
        s.live = None

    live(go)


def test_a_second_question_right_after_the_first_is_told():
    async def go(s, agent, heard):
        r = s.broker.add("فرغ السلة", broker.VOICE)
        s.broker.run(r, 1)
        s.current, s.live, agent.working_on = 1, agent, 1
        with s.consent_open("واحد؟"):
            await asyncio.gather(*list(agent.notes))
        with s.consent_open("اثنين؟"):
            await asyncio.gather(*list(agent.notes))
            assert agent.backend.send_text.await_args.args[0] == CONSENT_NOTE.format("اثنين؟")
            assert not agent.hush
            assert CONSENT_CLOSED_NOTE not in [c.args[0] for c in agent.backend.send_text.await_args_list]
        s.live = None

    live(go)


# ------------------------------------------------------------------- the log


def test_the_log_says_how_long_and_what_had_no_proof(capfd):
    clock = Clock()
    door = Broker(clock)
    r = door.add("open word", broker.TYPED, known=True)
    door.run(r, 1)
    clock.t += 1.4
    door.end(r, broker.DONE)
    out = "".join(capfd.readouterr())
    assert "done in 1.4 s SLOW" in out and "open word" not in out


def test_the_app_tells_the_door_and_other_programs_wait_for_the_lesson():
    from windolive.server import Hub

    async def call(hub, **req):
        reader = asyncio.StreamReader()
        reader.feed_data(json.dumps(req).encode() + b"\n")
        out = []

        class Writer:
            def write(self, data):
                out.append(json.loads(data))

            async def drain(self):
                pass

            def close(self):
                pass

        await hub.control(reader, Writer(), token="t")
        return out[0]

    async def run():
        hub = Hub(Config(provider="fake:scripted", decider="local", grounder=""))
        assert await call(hub, op="entry", kind="teach_start", token="wrong") == {"error": "unauthorized"}
        assert not hub.broker.teaching
        assert await call(hub, op="entry", kind="teach_start", token="t") == {"value": True}
        for op in ("run_task", "act"):
            assert "showing Windolive a job" in (await call(hub, op=op, token="t"))["error"]
        assert await call(hub, op="entry", kind="teach_end", token="t") == {"value": True}
        assert await call(hub, op="run_task", token="t") == {"offline": True}
        assert "error" in await call(hub, op="entry", kind="a secret", token="t")

    asyncio.run(run())
