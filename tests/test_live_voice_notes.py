"""The agent's voice is never cut by Windolive itself: text sent to a live
model while it talks interrupts it ("the voice cuts out when it runs a
command", 0.9.6), so a result waits for the end of the sentence, and a fast
command's result is the tool's own answer."""

import asyncio

from windolive.live.base import LiveEvent

from test_live import local_session


def notes(agent):
    sent = []

    async def send_text(text):
        sent.append((agent.replying, text))

    agent.backend.send_text = send_text
    return sent


async def talk(agent, text="حاضر"):
    await agent._on_event(LiveEvent("transcript_out", text=text))


def test_a_result_waits_for_the_end_of_the_sentence():
    async def run():
        s, _ = local_session()
        await s.live_start()
        a = s.live
        sent = notes(a)
        try:
            t = s.tasks.add("draft notes")
            s.job = asyncio.create_task(asyncio.sleep(0))
            await talk(a)
            w = asyncio.create_task(a._watch_delegate(t.id))
            await asyncio.sleep(0.3)
            assert sent == []  # still talking
            await a._on_event(LiveEvent("turn_complete"))
            await asyncio.wait_for(w, 2)
            assert len(sent) == 1 and sent[0][0] is False
            # The user's own words are not talked over either.
            await a._on_event(LiveEvent("activity", active=True))
            w = asyncio.create_task(a._watch_delegate(t.id))
            await asyncio.sleep(0.2)
            assert len(sent) == 1
            await a._on_event(LiveEvent("activity", active=False))
            await asyncio.wait_for(w, 2)
            assert len(sent) == 2
        finally:
            await s.live_stop()

    asyncio.run(run())


def test_a_voice_that_never_ends_does_not_hold_the_result(monkeypatch):
    monkeypatch.setattr("windolive.live.agent.QUIET_WAIT_S", 0.2)

    async def run():
        s, _ = local_session()
        await s.live_start()
        sent = notes(s.live)
        try:
            t = s.tasks.add("draft notes")
            await talk(s.live)
            await asyncio.wait_for(s.live._watch_delegate(t.id), 2)
            assert len(sent) == 1
        finally:
            await s.live_stop()

    asyncio.run(run())


def test_a_fast_command_answers_in_the_tool_reply_and_sends_no_note():
    async def run():
        s, _ = local_session()
        await s.live_start()
        a = s.live
        sent = notes(a)
        try:
            t = s.tasks.add("افتح التنزيلات")

            async def start(text, **_):
                async def job():
                    await asyncio.sleep(0.05)
                    s.tasks.done(t.id)

                s.quick_task = t.id
                s.job = asyncio.create_task(job())
                return s.describe(t)

            s.start = start
            out = await a.tool_task("delegate", "افتح التنزيلات")
            assert out["ok"] and out["state"] == "done" and "ended (done)" in out["note"]
            # An answer the user must hear whole (a list, a question) is not cut short.
            assert "two or three words" not in out["note"]
            await asyncio.sleep(0.1)
            assert sent == [] and not a.tasks
            # A direct command that ran and was checked: "تم", not a sentence.
            a.last_delegate = None
            s.plain_done.add(t.id)
            out = await a.tool_task("delegate", "افتح التنزيلات")
            assert out["state"] == "done" and "two or three words" in out["note"]
        finally:
            await s.live_stop()

    asyncio.run(run())
