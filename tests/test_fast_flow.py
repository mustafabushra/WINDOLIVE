"""Fast commands against a scripted Windows client: windows by name,
follow-ups, several commands in one sentence, the question about real
choices, teaching, and the planner taking over what a quick try could not do.
No model, key or real input unless the planner is meant to run."""

import asyncio
import json
import statistics
import time
from dataclasses import replace

import pytest

from brain_host import as_brain_host
from test_instant import NoNetwork, ack, client, send, until

from windolive.server.session import HEADER
from windolive.fast import teach

PROFILES = "choose_profile: Google Chrome: Work | mustafa | Kids"


class PC:
    """Answers each command line: `errors` maps a line to the client's
    refusal; every other line works."""

    def __init__(self, ws, s, errors=None):
        self.ws, self.s, self.errors = ws, s, dict(errors or {})
        self.lines, self.said, self.problems, self.confirms = [], [], [], []
        self.approve = True
        self.observed = {}  # line -> what the client saw after it ran (observed)
        self.found = {}  # `window latest_file` line -> (name, its time)
        self.recording = None  # the client's screen recording; None: a client that does not tell
        self.writing = None  # a writing program is in front; None: a client that does not tell
        self.screen, self.frame, self.table, self.asked_ax = None, None, 0, []  # the app in front's controls
        self.open = None  # the open windows, as the client names them; None: a client that does not
        self.slow, self.waits = False, []  # the app in front does not answer; how long each question may take

    def later(self):
        """A minute passes for the door: the same command is a new wish."""
        for r in self.s.broker.requests:
            r.ended_t = r.ended_t and r.ended_t - 60

    async def ask(self, text, wait=5, spoken=False):
        """One request, until its task ended: the lines it ran. `spoken`: it
        was heard (the app's own transcript), not typed."""
        start = len(self.lines)
        await send(self.ws, "input.text.append", text=text, **({"spoken": True} if spoken else {}))
        async with asyncio.timeout(wait):
            begun = False
            while True:
                event = json.loads(await self.ws.recv())
                kind, d = event["type"], event["data"]
                if kind == "computer.commands":
                    for c in d["cmds"]:
                        self.lines.append(c["line"])
                        error = self.errors.get(c["line"])
                        seen = self.observed.get(c["line"]) if error is None else None
                        if self.recording is not None and error is None and c["line"].startswith("window record_"):
                            self.recording = c["line"] == "window record_start"
                        device = {"recording": self.recording, "writing": self.writing}
                        device = {k: v for k, v in device.items() if v is not None}
                        if error is None and c["line"] in self.found:
                            name, at = self.found[c["line"]]
                            device["found"] = {"name": name, "at": at}
                        device = device or None
                        await ack(self.ws, c, ok=error is None, error=error, observed=seen, device=device)
                elif kind == "ax.query":
                    self.asked_ax.append(d.get("show"))
                    self.waits.append(d["wait_ms"])
                    if self.open is not None:
                        await send(self.ws, "ax.result", query_id=d["query_id"], elements=[], open=self.open)
                    elif self.slow:
                        await send(self.ws, "ax.result", query_id=d["query_id"], elements=[], unread=True)
                    elif self.screen is not None:
                        self.table += 1
                        els = [dict(e, n=i) for i, e in enumerate(self.screen, 1)]
                        reply = dict(table=f"t{self.table}", frame=self.frame, elements=els)
                        await send(self.ws, "ax.result", query_id=d["query_id"], **reply)
                    else:
                        await send(self.ws, "ax.result", query_id=d["query_id"], elements=[])
                elif kind == "confirm.request":
                    self.confirms.append(d)
                    await send(self.ws, "confirm.reply", confirm_id=d["confirm_id"], approved=self.approve)
                    # The client goes on sending the screen, now without the question.
                    ring = self.s.ring
                    await self.ws.send(HEADER.pack(1, 0.5, ring.seq + 1) + ring.newest().jpeg)
                elif kind == "say":
                    self.said.append(d["text"])
                elif kind == "error":
                    self.problems.append(d["message"])
                elif kind == "task.updated" and d["state"] == "active":
                    begun = True
                elif kind == "computer.label.updated" and d["label"] == "Listening" and begun:
                    break
                elif kind == "task.updated" and d["state"] in ("done", "stopped") and self.s.job.done():
                    break
        await asyncio.wait_for(asyncio.shield(self.s.job), 3)
        await asyncio.sleep(0.05)  # the phrases file is written off the loop
        return [l for l in self.lines[start:] if not l.startswith(("wait", "done", "say"))]


def play(monkeypatch, script, errors=None, planner=None, provider_under_test=None, **cfg):
    as_brain_host(monkeypatch, "windows")
    built = []
    if planner is None:
        for name in ("OPENAI_API_KEY", "OPENROUTER_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY"):
            monkeypatch.delenv(name, raising=False)
        NoNetwork(monkeypatch)
    else:

        class Planner:
            name = "fake:test"
            timing = None

            async def stream(self, messages, **kw):
                built.append(messages)
                yield planner if isinstance(planner, str) else planner[min(len(built), len(planner)) - 1]

        monkeypatch.setattr("windolive.server.session.get_provider", lambda *a, **k: provider_under_test or Planner())
        monkeypatch.setenv("OPENAI_API_KEY", "test-key")
        cfg.setdefault("decider", "fake")

    cfg.setdefault("memory", False)  # never this computer's own phrases file

    async def go():
        async with client("drive", **cfg) as (ws, s):
            await script(PC(ws, s, errors))

    asyncio.run(go())
    return built


def test_it_is_the_window_of_the_last_command(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح التنزيلات") == ['open "Downloads"']
        assert await pc.ask("صغّرها") == ['window minimize "Downloads"']
        assert await pc.ask("كبّرها") == ['window maximize "Downloads"']
        assert await pc.ask("رتبها بالتاريخ") == ['window sort_date "Downloads"']
        assert await pc.ask("افتح الوورد") == ['open "Word"']
        assert await pc.ask("حطه يمين") == ['window right "Word"']
        assert await pc.ask("روح لسطح المكتب") == ["window desktop"]
        # Nothing is "it" any more: the window in front.
        assert await pc.ask("كبرها") == ["window maximize"]

    play(monkeypatch, script)


def test_it_is_forgotten_after_a_while(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات")
        pc.s.fast_target = (pc.s.fast_target[0] - 1000, pc.s.fast_target[1])
        assert await pc.ask("صغرها") == ["window minimize"]

    play(monkeypatch, script)


def test_undo_takes_the_last_command_back_and_is_ctrl_z_otherwise(monkeypatch):
    async def script(pc):
        assert await pc.ask("تراجع") == ["press control+z"]
        await pc.ask("صغر كروم")
        assert await pc.ask("تراجع") == ['window front "Chrome"']
        assert await pc.ask("تراجع") == ["press control+z"]  # nothing of ours is left to take back
        await pc.ask("اكتم الصوت")
        pc.s.fast_done = (pc.s.fast_done[0] - 60, pc.s.fast_done[1])
        assert await pc.ask("رجع زي ما كان") == ["window unmute"]
        await pc.ask("سكر الوورد")
        assert await pc.ask("undo that") == ['open "Word"']
        await pc.ask("افتح التنزيلات وحطها يمين")
        assert await pc.ask("تراجع") == ['window minimize "Downloads"']  # never closed
        await pc.ask("اكتم الصوت")
        pc.s.fast_done = (pc.s.fast_done[0] - 60, pc.s.fast_done[1])
        assert await pc.ask("تراجع") == ["press control+z"]  # a minute later it is the app's undo

    play(monkeypatch, script)


def test_two_commands_run_in_order_and_stop_at_the_first_that_fails(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح التنزيلات ورتبها بالتاريخ") == ['open "Downloads"', 'window sort_date "Downloads"']
        pc.errors['open "Word"'] = "focus_lost"
        assert await pc.ask("افتح الوورد وكبره") == ['open "Word"']
        assert pc.problems

    play(monkeypatch, script)


def test_the_browser_asks_which_profile_and_the_answer_opens_it(monkeypatch):
    async def script(pc):
        for answer, name in [
            ("الثاني", "mustafa"),
            ("Work", "Work"),
            ("رقم 3", "Kids"),
            ("بروفايل mustafa", "mustafa"),
        ]:
            assert await pc.ask("افتح المتصفح") == ['open "browser profile ?"']
            assert pc.said[-1] == "أي بروفايل تبغى في Google Chrome؟ 1) Work، 2) mustafa، 3) Kids"
            assert await pc.ask(answer) == [f'open "Google Chrome profile {name}"']
        assert pc.problems == []

    play(monkeypatch, script, {'open "browser profile ?"': PROFILES})


def test_a_name_said_in_arabic_is_matched_by_the_client(monkeypatch):
    async def script(pc):
        await pc.ask("افتح كروم")
        assert await pc.ask("مصطفى") == ['open "Google Chrome profile مصطفى"']

    play(monkeypatch, script, {'open "Chrome profile ?"': PROFILES})


def test_the_rest_of_the_sentence_runs_after_the_answer(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح كروم والتنزيلات") == ['open "Chrome profile ?"']
        assert await pc.ask("الأول") == ['open "Google Chrome profile Work"', 'open "Downloads"']

    play(monkeypatch, script, {'open "Chrome profile ?"': PROFILES})


def test_another_request_instead_of_an_answer_is_just_that_request(monkeypatch):
    async def script(pc):
        await pc.ask("افتح كروم")
        assert await pc.ask("افتح التنزيلات") == ['open "Downloads"']
        await pc.ask("افتح كروم")
        assert await pc.ask("خلاص") == []
        assert pc.said[-1].startswith("تمام")
        await pc.ask("افتح كروم")
        pc.s.fast_choice = replace(pc.s.fast_choice, t=-1000.0)
        assert await pc.ask("ارفع الصوت") == ["press volumeup"] * 5

    play(monkeypatch, script, {'open "Chrome profile ?"': PROFILES})


def test_always_saves_the_profile_and_asking_again_forgets_it(monkeypatch, tmp_path):
    async def script(pc):
        await pc.ask("افتح المتصفح")
        assert await pc.ask("دايم mustafa") == ['open "Google Chrome profile mustafa"']
        assert await pc.ask("افتح المتصفح") == ['open "browser profile mustafa"']
        assert await pc.ask("افتح كروم") == ['open "Chrome profile mustafa"']
        assert await pc.ask("اسألني عن البروفايل كل مرة") == []
        assert await pc.ask("افتح المتصفح") == ['open "browser profile ?"']

    play(monkeypatch, script, {'open "browser profile ?"': PROFILES}, data_dir=str(tmp_path), memory=True)
    assert json.loads((tmp_path / "fast-phrases.json").read_text(encoding="utf-8"))["profiles"] == {}


def test_teaching_a_phrase_by_saying_it(monkeypatch, tmp_path):
    async def script(pc):
        assert await pc.ask("إذا قلت الشغل افتح التنزيلات وافتح الوورد") == []
        assert "الشغل" in pc.said[-1]
        assert await pc.ask("الشغل") == ['open "Downloads"', 'open "Word"']

    async def after_a_restart(pc):
        assert await pc.ask("الشغل لو سمحت") == ['open "Downloads"', 'open "Word"']

    play(monkeypatch, script, data_dir=str(tmp_path), memory=True)
    play(monkeypatch, after_a_restart, data_dir=str(tmp_path), memory=True)


def test_an_unknown_name_is_tried_then_the_planner_takes_the_same_task(monkeypatch):
    async def script(pc):
        lines = await pc.ask("افتح كشكول")
        assert lines == ['open "كشكول"', 'open "OneNote"']
        assert pc.problems == []

    built = play(
        monkeypatch,
        script,
        {'open "كشكول"': 'open_not_found: no app or folder named "كشكول"'},
        planner='open "OneNote"\ndone "opened"\n',
    )
    assert built and "open_not_found" in str(built[0])


def test_what_already_ran_is_told_to_the_planner(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات وسكر كروم")

    built = play(
        monkeypatch, script, {'window close "Chrome"': "window_not_found: x"}, planner='done "Chrome is not open"\n'
    )
    assert "do not repeat" in str(built[0]) and "Downloads" in str(built[0])


def test_with_no_key_a_missing_app_is_said_plainly(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح كشكول") == ['open "كشكول"']
        assert pc.problems[-1] == "ما تم فتح «كشكول»: ما لقيت برنامج أو مجلد بهذا الاسم."

    play(monkeypatch, script, {'open "كشكول"': "open_not_found: x"})


def test_going_to_a_browser_that_is_not_open_opens_it(monkeypatch):
    async def script(pc):
        assert await pc.ask("ارجع لكروم") == ['window front "Chrome"', 'open "Chrome profile ?"']
        assert pc.said[-1].startswith("أي بروفايل"), pc.problems

    play(monkeypatch, script, {'window front "Chrome"': "window_not_found: x", 'open "Chrome profile ?"': PROFILES})


def test_a_simple_command_is_done_well_under_a_second(monkeypatch):
    took = []

    async def script(pc):
        for text in ("افتح التنزيلات", "صغرها", "روح لسطح المكتب", "ارفع الصوت", "سكر الوورد", "افتح كلاود كود") * 3:
            t0 = time.perf_counter()
            await send(pc.ws, "input.text.append", text=text)
            c = (await until(pc.ws, "computer.commands"))["cmds"][0]
            took.append((time.perf_counter() - t0) * 1000)
            await ack(pc.ws, c)
            while not pc.s.job.done():
                try:
                    async with asyncio.timeout(0.05):
                        event = json.loads(await pc.ws.recv())
                except TimeoutError:
                    continue
                if event["type"] == "computer.commands":
                    for c in event["data"]["cmds"]:
                        await ack(pc.ws, c)

    async def confirmed(self, cmd, verdict):
        return True

    monkeypatch.setattr("windolive.server.dispatch.WireGate.ask", confirmed)
    play(monkeypatch, script)
    print(f"\nrequest to first command: median {statistics.median(took):.0f} ms, slowest {max(took):.0f} ms")
    assert statistics.median(took) < 200, took


@pytest.mark.parametrize(
    "text, expected",
    [
        ("إذا قلت الشغل افتح التنزيلات", ("الشغل", "افتح التنزيلات")),
        ("لما أقول لك شغلي يعني افتح كروم بروفايل العمل", ("شغلي", "افتح كروم بروفايل العمل")),
        ('اذا قلت "افتح الشغل" سكر كروم', ("افتح الشغل", "سكر كروم")),
        ("when I say work open chrome", ("work", "open chrome")),
        ("لو فتحت اليوتيوب سكره", None),
        ("إذا قلت لأحمد يجي؟", None),
        ("افتح التنزيلات", None),
    ],
)
def test_teaching_sentences(text, expected):
    assert teach.parse(text) == expected
