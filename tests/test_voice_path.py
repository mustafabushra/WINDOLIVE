"""Root fix, phase 5: the person's own words are run when the voice model
answered them and sent nothing (his choice on the card, 2026-12-24: "the code
runs it if the voice did not send it"; the voice goes first).

0.9.14 on a real PC: "وقف التسجيل" was answered "ما فيه أي تسجيل شغال" and no
task was sent, while the recording ran. The rule is per heard utterance, not
per text: a command said twice on purpose runs twice, a model that sends the
same request late does not start it a second time."""

from __future__ import annotations

import asyncio
from unittest.mock import AsyncMock

import pytest

from windolive.config import Config
from windolive.live.agent import Heard, LiveAgent
from windolive.live.base import LiveEvent
from windolive.live.fake import FakeLiveBackend
from windolive.server.session import Session


def live(go, known=("وقف التسجيل", "علي الصوت")):
    async def run():
        s = Session(Config(provider="fake:scripted", decider="local", grounder=""), ws=AsyncMock())
        agent = LiveAgent(s, FakeLiveBackend(), None, None)
        s.fast_knows = lambda text: text in known
        sent: list[str] = []

        async def task(op="status", text=""):
            sent.append(f"{op}:{text}")
            return {"ok": True, "task_id": len(sent), "state": "done", "note": f"Done: {text}"}

        agent._task = task
        agent.backend.send_text = AsyncMock()
        try:
            await go(agent, sent)
        finally:
            await agent.close()

    asyncio.run(run())


async def says(agent, text):
    await agent._on_event(LiveEvent("activity", active=True))
    await agent._on_event(LiveEvent("activity", active=False))
    await agent._on_event(LiveEvent("transcript_in", text=text, final=True))


async def answers(agent, words="ما فيه أي تسجيل شغال"):
    await agent._on_event(LiveEvent("transcript_out", text=words))
    await agent._on_event(LiveEvent("turn_complete"))


def test_a_known_command_the_voice_only_talked_about_is_run():
    async def go(agent, sent):
        await says(agent, "وقف التسجيل")
        assert sent == [], "the voice goes first"
        await answers(agent)
        assert sent == ["delegate:وقف التسجيل"]
        note = agent.backend.send_text.await_args.args[0]
        assert "Done: وقف التسجيل" in note, "the voice gets the result from the run, to say it"

    live(go)


def test_words_that_arrive_after_the_reply_are_still_run():
    async def go(agent, sent):
        await agent._on_event(LiveEvent("activity", active=True))
        await agent._on_event(LiveEvent("activity", active=False))
        await answers(agent)
        assert sent == []
        await agent._on_event(LiveEvent("transcript_in", text="وقف التسجيل", final=True))
        assert sent == ["delegate:وقف التسجيل"]

    live(go)


@pytest.mark.parametrize("op", ["delegate", "change", "add"])
def test_what_the_voice_sent_is_not_sent_again(op):
    async def go(agent, sent):
        await says(agent, "وقف التسجيل")
        await agent._tool(LiveEvent("tool_call", call_id="c1", name="task", args={"op": op, "text": "stop recording"}))
        await answers(agent, "تمام")
        assert sent == [f"{op}:stop recording"]

    live(go)


@pytest.mark.parametrize("op", ["status", "stop", "wrong"])
def test_a_call_that_only_looks_or_stops_leaves_the_request_unsent(op):
    async def go(agent, sent):
        await says(agent, "وقف التسجيل")
        await agent._tool(LiveEvent("tool_call", call_id="c1", name="task", args={"op": op}))
        await answers(agent)
        assert sent[-1] == "delegate:وقف التسجيل" and len([x for x in sent if x.startswith("delegate")]) == 1

    live(go)


def test_the_same_command_said_twice_runs_twice():
    async def go(agent, sent):
        for _ in range(2):
            await says(agent, "علي الصوت")
            await answers(agent, "أبشر")
        assert sent == ["delegate:علي الصوت"] * 2

    live(go)


def test_one_utterance_is_run_once_however_many_replies_end():
    async def go(agent, sent):
        await says(agent, "علي الصوت")
        await answers(agent, "أبشر")
        await answers(agent, "تم")
        await agent._on_event(LiveEvent("turn_complete"))
        assert sent == ["delegate:علي الصوت"]

    live(go)


def test_the_voice_sending_it_late_does_not_start_it_again():
    async def go(agent, sent):
        await says(agent, "وقف التسجيل")
        await answers(agent)
        late = await agent.tool_task("delegate", "stop the screen recording")
        assert sent == ["delegate:وقف التسجيل"]
        assert late["ok"] and "already ran" in late["note"]
        # The person speaks again: what the voice sends now is a new request.
        await says(agent, "شي ثاني")
        await agent.tool_task("delegate", "something else")
        assert sent[-1] == "delegate:something else"

    live(go)


@pytest.mark.parametrize("text", ["وش الوقت الحين", "وقف", "لا توقف التسجيل", ""])
def test_what_the_code_does_not_know_for_sure_is_left_to_the_voice(text):
    async def go(agent, sent):
        await says(agent, text)
        await answers(agent, "تمام")
        assert sent == []

    live(go)


def test_a_reply_that_ended_while_the_person_was_talking_does_not_count():
    async def go(agent, sent):
        await agent._on_event(LiveEvent("activity", active=True))
        await agent._on_event(LiveEvent("turn_complete"))  # the end of an older reply
        await agent._on_event(LiveEvent("activity", active=False))
        await agent._on_event(LiveEvent("transcript_in", text="وقف التسجيل", final=True))
        assert sent == [], "the voice has not answered these words yet"
        await answers(agent)
        assert sent == ["delegate:وقف التسجيل"]

    live(go)


def test_a_model_that_does_not_say_when_the_person_speaks():
    async def go(agent, sent):
        await agent._on_event(LiveEvent("transcript_in", text="وقف ", final=False))
        await agent._on_event(LiveEvent("transcript_in", text="وقف التسجيل", final=True))
        await answers(agent)
        assert sent == ["delegate:وقف التسجيل"]

    live(go)


def test_heard_waits_only_for_whole_unanswered_words():
    h = Heard()
    assert not h.waits()
    h.voice(True)
    h.voice(False)
    h.piece("افتح المفكرة", True)
    assert not h.waits(), "no reply yet"
    h.answer()
    assert h.waits()
    h.send()
    assert not h.waits(), "sent after the words began"


def test_order_does_not_depend_on_the_clock(monkeypatch):
    """Windows CI: every event of a test carried the same time, and the
    second utterance was taken for the first."""

    async def go(agent, sent):
        agent.s.clock.now = lambda: 5.0
        for _ in range(2):
            await says(agent, "علي الصوت")
            await answers(agent, "أبشر")
        assert sent == ["delegate:علي الصوت"] * 2
        await agent._on_event(LiveEvent("activity", active=True))
        await agent._on_event(LiveEvent("turn_complete"))
        await agent._on_event(LiveEvent("activity", active=False))
        await agent._on_event(LiveEvent("transcript_in", text="وقف التسجيل", final=True))
        assert len(sent) == 2

    live(go)


def test_the_session_says_what_it_knows_for_sure(monkeypatch):
    from test_fast_flow import play

    async def script(pc):
        knows = pc.s.fast_knows
        assert knows("افتح المفكرة") and knows("علي الصوت")
        assert knows("وش الوقت الحين"), "0.9.19: read from the PC's own clock, by the code"
        assert not knows("وش أخبار الطقس") and not knows("") and not knows("لا تفتح المفكرة")
        assert not knows("خلاص وقف التسجيل"), "no recording is known to run"
        pc.recording = True
        await pc.ask("افتح المفكرة")
        assert pc.s.recording is True and knows("خلاص وقف التسجيل")
        pc.s.note_question("افتح المتصفح", "أي بروفايل؟")
        assert not knows("افتح المفكرة"), "an open question is answered first, never run over"
        assert pc.lines.count('open "Notepad"') == 1, "asking what is known runs nothing"

    play(monkeypatch, script)
