"""The voice plays without a break (0.9.18: "الصوت فيه تقطيع"): the words
decide what may be heard, never when a piece of sound leaves."""

import asyncio

import pytest
from test_broker import live, words

from windolive.live import voice_out
from windolive.live.base import LiveEvent
from windolive.live.voice_out import AHEAD_S, HOLD_S, VoiceOut

PIECE_S = 0.04
PIECE = b"\x01\x01" * int(PIECE_S * voice_out.RATE)
END = LiveEvent("turn_complete")


class Loop:
    """A clock that jumps: a whole reply in no time, timers at their moment."""

    def __init__(self, monkeypatch):
        self.t, self.waiting = 0.0, []
        monkeypatch.setattr(voice_out.asyncio, "sleep", self.sleep)

    async def sleep(self, s):
        fut = asyncio.get_running_loop().create_future()
        self.waiting.append((self.t + s, fut))
        await fut

    async def settle(self):
        for _ in range(5):
            await real_sleep(0)

    async def to(self, t):
        await self.settle()
        while due := [w for w in self.waiting if w[0] <= t + 1e-9]:
            w = min(due, key=lambda w: w[0])
            self.waiting.remove(w)
            self.t = max(self.t, w[0])
            if not w[1].done():
                w[1].set_result(None)
            await self.settle()
        self.t = max(self.t, t)


real_sleep = asyncio.sleep


def reply(seconds, speed, every, late):
    """(when, what): sound in 40 ms pieces at `speed` times real time, and a
    piece of words for each `every` s of it, `late` s after that sound."""
    out = [(i * PIECE_S / speed, 1, "sound") for i in range(int(seconds / PIECE_S))]
    out += [(max(0.0, k * every / speed + late), 0, "words") for k in range(int(seconds / every))]
    return sorted(out)


def pauses(sent):
    """What the speaker does with it: silences inside the reply."""
    found, until = [], None
    for t, s in sent:
        if until is not None and t > until + 0.001:
            found.append(round(t - until, 3))
        until = max(t, until or t) + s
    return found


@pytest.mark.parametrize("speed", [1.2, 1.5, 2, 4])
@pytest.mark.parametrize("every, late", [(0.3, 0), (1.0, 0), (0.5, 0.3), (2.0, 0.3), (1.0, -9)])
@pytest.mark.parametrize("ends_late", [False, True])
def test_the_voice_never_waits_for_words_inside_a_reply(monkeypatch, speed, every, late, ends_late):
    async def run():
        clock, sent, seconds = Loop(monkeypatch), [], 6.0

        async def send(pcm):
            sent.append((clock.t, voice_out.seconds(pcm)))

        v = VoiceOut(send, lambda: clock.t)
        for t, _, what in reply(seconds, speed, every, late):
            await clock.to(t)
            await (v.push(PIECE, checked=True) if what == "sound" else v.words_came())
        await clock.to(seconds if ends_late else seconds / speed)
        line = await v.finish()
        assert pauses(sent) == []
        assert sum(s for _, s in sent) == pytest.approx(seconds)
        assert sent[0][0] <= max(0.0, late) + 1e-6  # it waits for its first words only
        assert "paused 0 times" in line and line.startswith("timing: voice:")
        v.close()

    asyncio.run(run())


def test_what_is_not_due_yet_stays_where_it_can_be_taken_back(monkeypatch):
    async def run():
        clock, sent = Loop(monkeypatch), []

        async def send(pcm):
            sent.append(pcm)

        v = VoiceOut(send, lambda: clock.t)
        await v.words_came()
        for _ in range(100):  # 4 s, all at once
            await v.push(PIECE, checked=True)
        assert AHEAD_S <= len(sent) * PIECE_S <= AHEAD_S + 2 * PIECE_S
        await clock.to(1.0)  # no event comes, and it goes on
        assert 1.0 + AHEAD_S - PIECE_S <= len(sent) * PIECE_S <= 1.0 + AHEAD_S + 2 * PIECE_S
        n = len(sent)
        v.drop()
        await clock.to(4.0)
        assert len(sent) == n
        # The next reply is on its own: it waits for its own words.
        await v.push(PIECE, checked=True)
        await clock.to(4.0 + HOLD_S - 0.1)
        assert len(sent) == n
        await clock.to(4.0 + HOLD_S + 0.1)
        assert len(sent) == n + 1  # they never came: heard all the same
        v.close()

    asyncio.run(run())


def test_the_log_tells_a_late_model_from_a_wait_of_ours(monkeypatch):
    async def run():
        clock = Loop(monkeypatch)

        async def send(pcm):
            pass

        v = VoiceOut(send, lambda: clock.t)
        await v.words_came()
        await v.push(PIECE, checked=True)
        await clock.to(1.04)  # the model says nothing for a second
        await v.push(PIECE, checked=True)
        line = await v.finish()
        assert "paused 1 times (1.00 s); the voice model was late by 1.00 s" in line
        assert v.drop() == ""  # nothing was said since
        v.close()

    asyncio.run(run())


def test_a_claim_later_in_the_reply_takes_back_what_was_not_heard():
    async def go(s, agent, heard):
        second = LiveEvent("audio_out", audio=PIECE * 25)
        agent.has_words = True
        await agent._on_event(words("لحظة، أشيك لك على الموقع، "))
        for _ in range(5):
            await agent._on_event(second)
        before = heard()
        assert before == 1
        await agent._on_event(words("تم الحجز بنجاح"))
        await agent._on_event(second)
        await agent._on_event(END)
        assert heard() == before and agent.backend.send_text.await_count == 1

    live(go)


@pytest.mark.parametrize("cut", [LiveEvent("interrupted"), "stop"])
def test_an_answer_that_was_cut_is_not_heard_later(cut):
    async def go(s, agent, heard):
        agent.has_words = True
        await agent._on_event(words("طيب "))
        for _ in range(3):
            await agent._on_event(LiveEvent("audio_out", audio=PIECE * 25))
        before = heard()
        if cut == "stop":
            s.stop = lambda **_: asyncio.sleep(0)
            await agent._spoken_stop()
        else:
            await agent._on_event(cut)
        await agent._on_event(END)
        await asyncio.sleep(0.6)
        assert heard() == before == 1
        assert agent.voice.until == voice_out.NOT_PLAYING

    live(go)


def stops_told(s):
    return [c for c in s.emit.await_args_list if c.kwargs.get("interrupted")]


def test_talking_over_a_reply_the_model_has_finished_stops_it():
    """It is made faster than it is heard. The model has nothing left to
    interrupt then, and OpenAI and Qwen send nothing about it."""

    async def go(s, agent, heard):
        agent.has_words = True
        await agent._on_event(words("طيب "))
        await agent._on_event(LiveEvent("audio_out", audio=PIECE * 25))
        talking = LiveEvent("activity", active=True)
        await agent._on_event(talking)
        assert not stops_told(s)  # the model still makes it and ends it itself
        await agent._on_event(END)
        await agent._on_event(talking)
        assert len(stops_told(s)) == 1
        assert agent.voice.until == voice_out.NOT_PLAYING

    live(go)


def test_talking_once_a_reply_is_over_stops_nothing():
    async def go(s, agent, heard):
        await agent._on_event(LiveEvent("activity", active=True))
        assert not stops_told(s)

    live(go)
