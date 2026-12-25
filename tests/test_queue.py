"""Requests that wait their turn (server/queue_session.py).

A request made while a job runs used to be refused as busy, or to replace
the job. With the `queue` capability it waits; without it, nothing changes.
A scripted Windows client: no model, key or real input.
"""

import asyncio
import json
from contextlib import asynccontextmanager


from brain_host import as_brain_host
from test_instant import NoNetwork, ack, frame, send
from ws_test_server import APP_OWNER_TOKEN, owner_fields, socket_dir, ws_connection

from windolive.config import Config
from windolive.server import Hub, queue_session
from windolive.server.queue_session import beside, clears_rest

PROFILES = "choose_profile: Google Chrome: Work | Home | Kids"


def test_only_levels_may_run_beside_a_job():
    assert beside(['window volume "50"'])
    assert beside(["window mute", 'window brightness "+10"'])
    assert beside(["window brighter"]) and beside(["window dimmer"]) and beside(["window unmute"])
    # Anything that touches a window, a file or the keyboard waits its turn.
    for line in (
        'window close "Notepad"',
        'open "Notepad"',
        "press win+d",
        'type "x"',
        "click 10 10",
        "window empty_bin",
    ):
        assert not beside([line]), line
        assert not beside(['window volume "50"', line]), line
    assert not beside([])
    assert not beside(["not a line at all"])


def test_the_words_that_drop_what_waits():
    for said in ("امسح الطابور", "الغي الباقي", "انسى الباقي", "forget the rest", "Cancel the rest."):
        assert clears_rest(said), said
    # A stop word is not one of them (it stops the job too), nor is a request.
    for said in ("وقف", "stop", "افتح الباقي", "الغي", "امسح الملف"):
        assert not clears_rest(said), said


class PC:
    """The app: it holds each command until the test answers it, so a job
    can be kept running while more requests come in."""

    def __init__(self, ws, s):
        self.ws, self.s = ws, s
        self.held, self.lines, self.queue, self.said, self.problems, self.ended = [], [], [], [], [], []
        self.stops = []  # every `computer.stop` the brain sent, by its number

    async def say(self, text):
        await send(self.ws, "input.text.append", text=text)

    async def pump(self, done, wait=5):
        """Read events until `done()` is true."""
        async with asyncio.timeout(wait):
            while not done():
                event = json.loads(await self.ws.recv())
                kind, d = event["type"], event["data"]
                if kind == "computer.commands":
                    for c in d["cmds"]:
                        self.held.append(c)
                        self.lines.append(c["line"])
                elif kind == "computer.stop":
                    self.stops.append(d["stop_id"])
                elif kind == "queue.updated":
                    self.queue.append((d["count"], d["next"]))
                elif kind == "say":
                    self.said.append(d["text"])
                elif kind == "error":
                    self.problems.append(d["message"])
                elif kind == "task.updated" and d["state"] in ("done", "stopped"):
                    self.ended.append(d["title"])

    async def command(self, line):
        """Wait until the app is handed `line`; it stays unanswered."""
        await self.pump(lambda: any(c["line"] == line for c in self.held))
        return next(c for c in self.held if c["line"] == line)

    async def answer(self, line, error=None):
        c = await self.command(line)
        self.held.remove(c)
        await ack(self.ws, c, ok=error is None, error=error)

    async def waiting(self, count):
        await self.pump(lambda: bool(self.queue) and self.queue[-1][0] == count)

    async def fresh(self):
        """The app's next frame: after a stop nothing acts on an older one."""
        # A frame of the same clock tick as the stop is not after it, and
        # Windows ticks every 15.6 ms (Python 3.12's monotonic clock).
        after = self.s.fresh_after
        while after is not None and self.s.clock.now() <= after:
            await asyncio.sleep(0.005)
        seq = self.s.ring.seq + 1
        await self.ws.send(frame(seq, ts=1.0 + seq))
        await send(self.ws, "media.frame.meta", seq=seq, display=7)

    async def quiet(self, seconds=0.3):
        """Nothing more may come: read for a moment."""
        try:
            await self.pump(lambda: False, wait=seconds)
        except TimeoutError:
            pass


@asynccontextmanager
async def app(capabilities=("queue",)):
    config = Config(provider="openai:gpt-6-luna", decider="openai:gpt-6-luna", stt="fake:search", memory=False)
    hub = Hub(config, owner_token=APP_OWNER_TOKEN)
    with socket_dir() as tmp:
        async with ws_connection(hub.websocket, tmp + "/ws") as ws:
            await send(
                ws,
                "session.create",
                mode="drive",
                modes=["dry-run", "background", "drive"],
                drive_consent=True,
                capabilities=list(capabilities),
                **owner_fields(),
                displays=[dict(id=7, width_pt=64, height_pt=48, scale=2, origin=[100, 50])],
            )
            s = None
            async with asyncio.timeout(3):
                while json.loads(await ws.recv())["data"].get("label") != "Listening":
                    pass
            await ws.send(frame())
            await send(ws, "media.frame.meta", seq=17, display=7)
            s = next(iter(hub.sessions))
            await s.ring.wait_first()
            yield PC(ws, s)


def play(monkeypatch, script, **kw):
    as_brain_host(monkeypatch, "windows")
    for name in ("OPENAI_API_KEY", "OPENROUTER_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY"):
        monkeypatch.delenv(name, raising=False)
    NoNetwork(monkeypatch)

    async def go():
        async with app(**kw) as pc:
            await script(pc)

    asyncio.run(go())


def test_requests_wait_and_run_in_the_order_they_were_made(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')  # running: the app has not answered yet
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await pc.say("افتح الآلة الحاسبة")
        await pc.waiting(2)
        assert pc.queue == [(1, "افتح الوورد"), (2, "افتح الوورد")]
        assert pc.lines == ['open "Downloads"']  # nothing else started
        await pc.answer('open "Downloads"')
        await pc.answer('open "Word"')
        await pc.answer('open "Calculator"')
        await pc.waiting(0)
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'open "Word"', 'open "Calculator"']
        assert pc.queue[-2:] == [(1, "افتح الآلة الحاسبة"), (0, "")]
        assert not pc.problems

    play(monkeypatch, script)


def test_the_same_words_are_not_added_twice(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح التنزيلات")  # the running one, said again
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await pc.say("افتح الوورد")  # the waiting one, said again
        await pc.quiet()
        assert len(pc.s.waiting) == 1
        await pc.answer('open "Downloads"')
        await pc.answer('open "Word"')
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'open "Word"']

    play(monkeypatch, script)


def test_stop_ends_the_job_and_empties_the_queue(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.say("افتح الآلة الحاسبة")
        await pc.waiting(2)
        await send(pc.ws, "computer.input.nack", scope="escape")  # Esc twice
        await pc.waiting(0)
        await pc.fresh()
        await pc.quiet()
        assert pc.lines == ['open "Downloads"']  # neither waiting request ever ran
        assert not pc.s.waiting and not pc.s.turn_busy()
        # And the session is not stuck: the next request runs at once.
        await pc.say("افتح الوورد")
        await pc.answer('open "Word"')

    play(monkeypatch, script)


def test_undo_stops_only_the_running_job(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await pc.say("تراجع")
        # The stop is said once the brain made it: a frame sent before that
        # is older than the stop, and nothing acts on it.
        await pc.pump(lambda: any("وقفت" in said for said in pc.said))
        await pc.fresh()
        # The running job is stopped; nothing is "taken back" by guessing.
        await pc.answer('open "Word"')
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'open "Word"']
        assert not any("control+z" in line for line in pc.lines)
        assert any("وقفت" in said for said in pc.said)

    play(monkeypatch, script)


def test_the_order_of_priority_in_one_place(monkeypatch):
    """One job runs and two requests wait. In the order the rules give:
    a level is set at once and disturbs nobody; "تراجع" stops the running
    job and leaves what waits; "وقف" beats everything and empties the queue."""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.say("افتح الآلة الحاسبة")
        await pc.waiting(2)
        # 3rd in rank: the volume, beside the job; the queue is as it was.
        await pc.say("خلي الصوت 30")
        await pc.answer('window volume "30"')
        await pc.pump(lambda: any("تم" in said for said in pc.said))
        assert pc.s.turn_busy() and len(pc.s.waiting) == 2
        # 2nd: undo stops the running job only; the next one takes its turn.
        await pc.say("تراجع")
        # The stop is said once the brain made it: a frame sent before that
        # is older than the stop, and nothing acts on it.
        await pc.pump(lambda: any("وقفت" in said for said in pc.said))
        await pc.fresh()
        await pc.command('open "Word"')
        assert len(pc.s.waiting) == 1
        # 1st: stop ends the job and drops what waits.
        await pc.say("وقف")
        await pc.waiting(0)
        await pc.fresh()
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'window volume "30"', 'open "Word"']
        assert not pc.s.waiting and not pc.s.turn_busy()

    play(monkeypatch, script)


def test_forget_the_rest_keeps_the_running_job(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await pc.say("الغي الباقي")
        await pc.waiting(0)
        assert pc.s.turn_busy()  # the first one is still running
        await pc.answer('open "Downloads"')
        await pc.quiet()
        assert pc.lines == ['open "Downloads"']

    play(monkeypatch, script)


def test_the_volume_is_set_at_once_beside_the_job(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        first = await pc.command('open "Downloads"')
        await pc.say("خلي الصوت 30")
        level = await pc.command('window volume "30"')
        # Its own id: the job's command is still the one the brain waits on.
        assert level["cmd_id"].startswith("q_") and level["cmd_id"] != first["cmd_id"]
        assert not pc.s.waiting
        await pc.answer('window volume "30"')
        await pc.pump(lambda: any("تم" in said for said in pc.said))
        assert pc.s.turn_busy()  # the job was not disturbed
        await pc.answer('open "Downloads"')
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'window volume "30"']
        assert not pc.problems

    play(monkeypatch, script)


def test_a_level_that_fails_beside_the_job_says_so(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("خلي الصوت 30")
        await pc.answer('window volume "30"', error="volume: no sound output")
        await pc.pump(lambda: bool(pc.problems))
        assert not any("تم" in said for said in pc.said)
        await pc.answer('open "Downloads"')

    play(monkeypatch, script)


def test_a_question_holds_the_queue_for_its_answer(monkeypatch):
    async def script(pc):
        await pc.say("افتح كروم")
        await pc.command('open "Chrome profile ?"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await pc.answer('open "Chrome profile ?"', error=PROFILES)  # it asks which profile
        await pc.pump(lambda: any("Work" in said for said in pc.said))
        await pc.quiet()
        assert pc.lines == ['open "Chrome profile ?"']  # Word waits for the answer
        await pc.say("Home")
        await pc.answer('open "Google Chrome profile Home"')
        await pc.answer('open "Word"')

    play(monkeypatch, script)


def test_a_question_nobody_answers_does_not_hold_it_for_ever(monkeypatch):
    monkeypatch.setattr(queue_session, "ANSWER_S", 0.2)

    async def script(pc):
        await pc.say("افتح كروم")
        await pc.command('open "Chrome profile ?"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await pc.answer('open "Chrome profile ?"', error=PROFILES)
        await pc.answer('open "Word"')

    play(monkeypatch, script)


def test_a_full_queue_refuses_one_more(monkeypatch):
    monkeypatch.setattr(queue_session, "MAX_WAITING", 2)

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.say("افتح الآلة الحاسبة")
        await pc.waiting(2)
        await pc.say("افتح الرسام")
        await pc.pump(lambda: bool(pc.problems))
        assert len(pc.s.waiting) == 2

    play(monkeypatch, script)


def test_without_the_capability_nothing_changes(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.pump(lambda: bool(pc.problems))  # refused as busy, as before
        assert not pc.queue and not pc.s.waiting
        await pc.answer('open "Downloads"')
        await pc.quiet()
        assert pc.lines == ['open "Downloads"']

    play(monkeypatch, script, capabilities=())


# ------------------------------------------------------- the voice assistant
def voice(answer):
    """A voice assistant whose session answers `ask` with `answer`."""
    from windolive.clock import SessionClock
    from windolive.live.agent import LiveAgent

    asked, watched = [], []

    class S:
        job = None
        current = 4
        clock = SessionClock()

        async def ask(self, text, **kw):
            asked.append((text, kw))
            return answer

        async def stop(self, **kw):
            asked.append(("stop", kw))
            return 2

        async def replace_request(self, text):
            asked.append(("replace", text))

    a = LiveAgent.__new__(LiveAgent)
    a.s, a.smart, a.memory, a.tasks, a.last_delegate = S(), True, None, set(), None
    a._watch = watched.append
    return a, asked, watched


def test_the_voice_is_told_that_a_request_waits():
    a, asked, watched = voice({"queued": 2, "count": 2})
    out = asyncio.run(a.tool_task("delegate", "افتح الوورد"))
    assert out["ok"] and out["state"] == "queued" and out["position"] == 2
    assert "NOT started" in out["note"] and "1 more" in out["note"]
    assert not watched and a.last_delegate[2] is None  # nothing runs yet
    # When its turn comes it is followed to its end like any delegated job.
    asked[0][1]["started"]({"task_id": 9, "state": "active"})
    assert watched == [9] and a.last_delegate[2] == 9


def test_the_voice_does_not_send_a_waiting_request_again():
    a, _, _ = voice({"queued": 1, "count": 1, "same": True})
    out = asyncio.run(a.tool_task("delegate", "افتح الوورد"))
    assert out["state"] == "queued" and "waiting its turn already" in out["note"]
    a, _, _ = voice({"queued": 0, "count": 1, "same": True})
    assert "running now" in asyncio.run(a.tool_task("delegate", "افتح الوورد"))["note"]


def test_the_voice_hears_a_level_set_at_once_and_one_that_failed():
    a, _, _ = voice({"beside": True, "say": "تم: الصوت 30."})
    out = asyncio.run(a.tool_task("delegate", "خلي الصوت 30"))
    assert out["state"] == "done" and "still running" in out["note"]
    a, _, _ = voice({"beside": False, "say": "ما تم ضبط الصوت."})
    out = asyncio.run(a.tool_task("delegate", "خلي الصوت 30"))
    assert out == {"ok": False, "error": "ما تم ضبط الصوت."}


def test_undo_by_voice_is_told_as_a_stop_not_as_done():
    a, _, _ = voice({"stopped": True, "say": "وقفت."})
    out = asyncio.run(a.tool_task("delegate", "تراجع"))
    assert out["state"] == "stopped" and "NOT finished" in out["note"]


def test_a_changed_request_keeps_what_waits_and_stop_says_what_was_dropped():
    a, asked, _ = voice({"queued": 1, "count": 1})
    asyncio.run(a.tool_task("change", "افتح الوورد وكبره"))
    # Which one it replaces, the running or a waiting one, is the session's to find.
    assert asked[0] == ("replace", "افتح الوورد وكبره") and asked[1][0] == "افتح الوورد وكبره"
    a, asked, _ = voice({})
    out = asyncio.run(a.tool_task("stop"))
    assert "2 request(s) that waited were dropped" in out["note"]


# ------------------------------------------------ what waits keeps its meaning
def test_a_request_about_it_keeps_the_window_it_meant():
    from windolive.server.queue_session import _in_front

    assert _in_front("window minimize", "Notepad") == 'window minimize "Notepad"'
    assert _in_front('window minimize "Word"', "Notepad") == 'window minimize "Word"'
    assert _in_front("window minimize", None) == "window minimize"
    assert _in_front('window volume "50"', "Notepad") == 'window volume "50"'
    assert _in_front("press cmd+d", "Notepad") == "press cmd+d"


# ------------------------------------------------------ a stop the app confirms


def test_a_stop_is_sent_to_the_app_and_the_next_command_waits_for_its_answer(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await send(pc.ws, "computer.input.nack", scope="escape")
        await pc.pump(lambda: bool(pc.stops))
        stop = pc.stops[-1]
        assert not pc.s.stop_confirmed.is_set()
        await pc.fresh()
        await pc.say("افتح الوورد")
        await pc.quiet(0.4)
        # The app has not said that it stopped: nothing new is handed to it.
        assert pc.lines == ['open "Downloads"'], pc.lines
        await send(pc.ws, "computer.stopped", stop_id=stop, cmd_ids=[pc.held[0]["cmd_id"]], released=[])
        await pc.answer('open "Word"')
        assert pc.s.stop_confirmed.is_set()

    play(monkeypatch, script, capabilities=("queue", "stop"))


def test_an_answer_to_an_older_stop_confirms_nothing(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await send(pc.ws, "computer.input.nack", scope="escape")
        await pc.pump(lambda: bool(pc.stops))
        await send(pc.ws, "computer.stopped", stop_id=pc.stops[-1] - 1, cmd_ids=[], released=[])
        await pc.quiet(0.2)
        assert not pc.s.stop_confirmed.is_set()

    play(monkeypatch, script, capabilities=("queue", "stop"))


def test_an_app_that_does_not_confirm_leaves_the_stop_pending_and_nothing_new_starts(monkeypatch):
    monkeypatch.setattr("windolive.server.session.STOP_CONFIRM_S", 0.3)

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await send(pc.ws, "computer.input.nack", scope="escape")
        await pc.pump(lambda: bool(pc.stops))
        await pc.fresh()
        await pc.say("افتح الوورد")
        await pc.pump(lambda: any("not confirmed" in p for p in pc.problems))
        await pc.quiet(0.4)
        assert pc.s.stop_pending
        assert pc.lines == ['open "Downloads"'], pc.lines  # Word was never handed over
        assert sum("not confirmed" in p for p in pc.problems) == 1  # said once
        # The app answers late: the stop holds, and the next request runs.
        await send(pc.ws, "computer.stopped", stop_id=pc.stops[-1], cmd_ids=[], released=[])
        await pc.quiet(0.2)
        assert not pc.s.stop_pending
        await pc.fresh()
        await pc.say("افتح الآلة الحاسبة")
        await pc.answer('open "Calculator"')

    play(monkeypatch, script, capabilities=("queue", "stop"))


def test_the_result_of_a_stopped_command_starts_nothing(monkeypatch):
    """The app answers the command it was running when the stop came. That
    answer is late: the job is gone, and it may not move anything on."""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        late = await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await send(pc.ws, "computer.input.nack", scope="escape")
        await pc.waiting(0)
        await send(pc.ws, "computer.stopped", stop_id=pc.stops[-1], cmd_ids=[late["cmd_id"]], released=[])
        await ack(pc.ws, late, ok=False, error="bad_command: stopped")
        await pc.fresh()
        await pc.quiet()
        assert pc.lines == ['open "Downloads"'], pc.lines
        assert not pc.s.turn_busy() and not pc.problems

    play(monkeypatch, script, capabilities=("queue", "stop"))


def test_without_the_stop_capability_no_stop_is_sent(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await send(pc.ws, "computer.input.nack", scope="escape")
        await pc.waiting(0) if pc.queue else await pc.quiet()
        await pc.fresh()
        await pc.say("افتح الوورد")
        await pc.answer('open "Word"')
        assert pc.stops == []

    play(monkeypatch, script)
