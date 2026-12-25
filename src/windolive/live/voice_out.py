"""The agent's voice on its way to the speaker, with its words checked ahead.

The voice model sends sound and words on clocks of their own. The words decide
whether a sentence may be heard at all (a claim that nothing backs is not,
LiveAgent._may_say), but never when a piece of sound leaves: in 0.9.18 each
piece waited for the next words, so the voice stopped inside sentences.

A reply waits once, before its first sound, for its first words (`HOLD_S` at
most). From then on it plays without a break: the client always has the next
`AHEAD_S` of it, and what the model sent beyond that stays here, where a claim
found in the words can still take it back.
"""

from __future__ import annotations

import asyncio
from collections import deque
from collections.abc import Awaitable, Callable

RATE = 24_000  # PCM16 mono, to the client
HOLD_S = 1.5  # a reply waits at most this long for its first words
AHEAD_S = 0.6  # sound the client has in hand: covers a busy moment of the brain or the PC
NOT_PLAYING = float("-inf")


def seconds(pcm: bytes) -> float:
    return len(pcm) / 2 / RATE


class VoiceOut:
    def __init__(self, send: Callable[[bytes], Awaitable[None]], now: Callable[[], float]):
        self._send, self._now = send, now
        self._held: deque[bytes] = deque()
        self._one = asyncio.Lock()  # pieces leave in order, whoever sends them
        self._timer: asyncio.Task | None = None
        self.until = NOT_PLAYING  # estimated end of the sound sent
        self._new_reply()

    def _new_reply(self) -> None:
        self._first_t: float | None = None  # when the reply's first sound came
        self._start_t: float | None = None  # when it was let out
        self._cleared = False  # its first words came, or it waited long enough
        self._came_until = NOT_PLAYING  # where the sound would end if nothing were held here
        self._sound_s = self._pause_s = self._late_s = 0.0
        self._pauses = 0

    async def push(self, pcm: bytes, *, checked: bool) -> None:
        """A piece from the model. `checked`: its words are looked at, so it
        may be held; False sends it on at once."""
        now = self._now()
        if self._first_t is None:
            self._first_t = now
        elif now > self._came_until:
            self._late_s += now - self._came_until
        self._came_until = max(now, self._came_until) + seconds(pcm)
        self._held.append(pcm)
        await self._release(everything=not checked)
        if self._held and (self._timer is None or self._timer.done()):
            self._timer = asyncio.create_task(self._keep_on())

    async def words_came(self) -> None:
        """Words of this reply came and may be heard."""
        self._cleared = True
        await self._release()

    async def finish(self) -> str:
        """The reply is over and all its words are known: the rest leaves.
        How it went, for the log ("" when there was no sound)."""
        await self._release(everything=True)
        return self._end()

    def drop(self) -> str:
        """Nothing of this reply that is still here is heard."""
        self._held.clear()
        return self._end()

    def silenced(self) -> str:
        """`drop`, and the client was told to stop what it plays."""
        self.until = NOT_PLAYING
        return self.drop()

    def close(self) -> None:
        self._held.clear()
        if self._timer is not None:
            self._timer.cancel()

    def _due_in(self) -> float:
        """Seconds until the next held piece has to leave."""
        now = self._now()
        if not self._cleared and self._first_t is not None:
            wait = self._first_t + HOLD_S - now
            if wait > 0:
                return wait
            self._cleared = True
        return self.until - AHEAD_S - now

    async def _release(self, everything: bool = False) -> None:
        async with self._one:
            while self._held and (everything or self._due_in() <= 0):
                pcm, now = self._held.popleft(), self._now()
                if self._start_t is None:
                    self._start_t = now
                elif now > self.until:
                    self._pauses += 1
                    self._pause_s += now - self.until
                self.until = max(now, self.until) + seconds(pcm)
                self._sound_s += seconds(pcm)
                await self._send(pcm)

    async def _keep_on(self) -> None:
        """Sends each piece when it is due: no event has to come for it."""
        while self._held:
            await asyncio.sleep(max(0.005, self._due_in()))
            await self._release()

    def _end(self) -> str:
        first, start = self._first_t, self._start_t
        line = ""
        if first is not None and start is not None:
            line = (
                f"timing: voice: {self._sound_s:.2f} s of sound, began {start - first:.2f} s after it came, "
                f"paused {self._pauses} times ({self._pause_s:.2f} s); the voice model was late by {self._late_s:.2f} s"
            )
        self._new_reply()
        return line
