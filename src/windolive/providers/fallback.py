"""A planner that does not stop at one model: when its model is retired, or
stays rate-limited or overloaded, before it said anything, the next model of
the same company takes over for the rest of the run."""

from __future__ import annotations

import asyncio
import json
import math
import re
import sys
import time
from collections.abc import AsyncIterator, Awaitable, Callable, Sequence
from pathlib import Path
from typing import Any

from ..commands import coordinate_space
from ..redact import error_text
from .base import Frame, Message, Provider, ProviderError, ToolSpec, blip_delay

# 404: the model is gone. 429 / 5xx / overloaded / a timeout or dropped
# connection: busy. Either way the next model of the same company takes
# over at once, so one busy model never stops the task. A wrong key
# (401/403) or an empty balance (402) is the person's to fix, and another
# model would fail the same way.
_GONE = re.compile(r"^HTTP 404 from ")
_BUSY = re.compile(r"^HTTP (408|429|5\d\d) from |overloaded|RESOURCE_EXHAUSTED|UNAVAILABLE", re.IGNORECASE)

# After a switch, the chosen model gets another chance this many seconds later.
# Long: each try costs the user seconds in the middle of a request, and a model
# that hung or is over its limit mostly still is a few minutes later.
RETRY_FIRST_AFTER_S = 1800.0
BUSY_REST_MAX_S = 2 * 3600.0
# A model that says nothing for this long may only be slow, or it hangs: 63 to
# 73 s of real requests until ReadTimeout (0.9.9 live test). The next model is
# asked as well then, and the first one to answer is used. A model that failed
# a while ago gets less time. With no other model that may answer, the same one
# is asked once more: one request in a few is stuck while a new one is quick.
ASK_ANOTHER_S = 6.0
ASK_ANOTHER_AGAIN_S = 2.0
# Silent for this long while another request is out: cancelled for good. Only
# one answer is ever read, so no command can run twice.
GIVE_UP_S = 10.0
# The last request of a turn in which the other models failed already, silent
# for this long: given up, so the person is told instead of waiting on a
# request that hangs (0.9.12: thirty seconds of nothing, until they pressed
# "got me wrong").
LONE_GIVE_UP_S = 12.0
MAX_RUNS = 3
LIMIT_REST_MAX_S = 3 * 3600.0  # the longest a model over its limit is left alone


def should_move_on(exc: Exception) -> bool:
    if isinstance(exc, ProviderError) and (_GONE.search(str(exc)) or _BUSY.search(str(exc))):
        return True
    return blip_delay(exc) is not None


def _why(exc: Exception) -> str:
    """gone, limit (too many requests, or the free daily limit) or busy."""
    text = str(exc)
    if _GONE.search(text):
        return "gone"
    return "limit" if text.startswith("HTTP 429") or "RESOURCE_EXHAUSTED" in text else "busy"


def note(text: str) -> None:
    """A line for the app's log (the app copies the brain's stderr)."""
    print(f"planner: {text}", file=sys.stderr, flush=True)


class _Run:
    """One model's answer, read in a task of its own from start to end, so
    another model can be asked while this one has not said anything."""

    def __init__(self, at: int, words: AsyncIterator[str]):
        self.at = at
        self.since = time.monotonic()
        self.pieces: asyncio.Queue[tuple[str, Any]] = asyncio.Queue()
        self.task = asyncio.create_task(self._read(words))
        self.first = asyncio.create_task(self.pieces.get())

    async def _read(self, words: AsyncIterator[str]) -> None:
        try:
            async for text in words:
                self.pieces.put_nowait(("text", text))
        except Exception as exc:  # noqa: BLE001 - raised again where the answer is read
            self.pieces.put_nowait(("error", exc))
        else:
            self.pieces.put_nowait(("end", None))

    async def close(self) -> None:
        for t in (self.first, self.task):
            t.cancel()
        await asyncio.gather(self.first, self.task, return_exceptions=True)


class FallbackProvider:
    def __init__(
        self,
        first: str,
        backups: Sequence[str],
        make: Callable[[str], Provider],
        clock: Callable[[], float] = time.monotonic,
        rest_file: Path | None = None,
    ):
        self._specs = [first, *backups]
        self._make = make
        self._clock = clock
        self._at = 0
        self._rest: dict[int, tuple[float, int]] = {}  # model -> (left alone until, failures in a row)
        # A model over its limit stays so when the app is started again: the
        # file keeps until when (wall clock), so the first request of a new
        # start does not spend seconds asking it once more (0.9.10 log).
        self._rest_file = rest_file
        self._limited: dict[str, tuple[float, int]] = {}
        self._recall()
        self._current = make(first)
        self._made: dict[int, Provider | None] = {0: self._current}
        # The brain reads the coordinate space once: a backup must use the same.
        self._space = coordinate_space(self._current)
        # Told once per switch: (model that failed, the one that took over,
        # why). The person chose the first one; a smaller one makes more
        # mistakes, and without a word they blame the app.
        self.on_switch: Callable[[str, str, str], Awaitable[None]] | None = None
        if self._resting(0) and (nxt := self._next({0})) is not None and not self._resting(nxt):
            self._use(nxt)  # recalled: start on the one that answered last time

    @property
    def name(self) -> str:
        return self._current.name

    def __getattr__(self, attr: str) -> Any:
        return getattr(self._current, attr)

    def _provider(self, i: int) -> Provider | None:
        """Model `i` of the list, None when it cannot be used here."""
        if i not in self._made:
            try:
                p = self._make(self._specs[i])
            except Exception as exc:  # noqa: BLE001 - no key, unknown vendor: try the next
                note(f"backup {self._specs[i]} unavailable: {exc}")
                p = None
            self._made[i] = p if p is not None and coordinate_space(p) == self._space else None
        return self._made[i]

    def _resting(self, i: int) -> bool:
        return self._clock() < self._rest.get(i, (0.0, 0))[0]

    def _recall(self) -> None:
        if self._rest_file is None:
            return
        try:
            kept = json.loads(self._rest_file.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        now = time.time()
        for i, spec in enumerate(self._specs):
            entry = kept.get(spec) if isinstance(kept, dict) else None
            try:
                until, tries = float(entry[0]), int(entry[1])
            except (TypeError, ValueError, IndexError):
                continue
            left = min(until - now, LIMIT_REST_MAX_S)  # a clock set back never rests it longer
            if left > 0 and tries > 0:
                self._rest[i] = (self._clock() + left, tries)
                self._limited[spec] = (until, tries)
        if self._rest:
            note("over its limit when the app last ran, left alone: " + ", ".join(self._specs[i] for i in self._rest))

    def _remember(self) -> None:
        if self._rest_file is None:
            return
        try:
            if self._limited:
                self._rest_file.parent.mkdir(parents=True, exist_ok=True)
                tmp = self._rest_file.with_suffix(".tmp")
                tmp.write_text(json.dumps({k: list(v) for k, v in self._limited.items()}), encoding="utf-8")
                tmp.replace(self._rest_file)
            else:
                self._rest_file.unlink(missing_ok=True)
        except OSError as exc:
            note(f"model rests not saved: {exc}")

    def _works(self, i: int | None = None) -> None:
        """Model `i` answered (None: the first one did, and all rests ended)."""
        before = dict(self._limited)
        if i is None:
            self._limited.clear()
        else:
            self._limited.pop(self._specs[i], None)
        if before != self._limited:
            self._remember()

    def _failed(self, i: int, why: str) -> None:
        """Leave model `i` alone for a while. Asking one that is over its
        limit again costs a second or more of every few jobs, so the wait
        grows while it keeps saying so (a free daily limit lasts hours)."""
        tries = self._rest.get(i, (0.0, 0))[1] + 1
        wait = math.inf if why == "gone" else min(BUSY_REST_MAX_S, RETRY_FIRST_AFTER_S * 2 ** (tries - 1))
        if why == "limit":
            wait = min(LIMIT_REST_MAX_S, RETRY_FIRST_AFTER_S * 4 ** (tries - 1))
        self._rest[i] = (self._clock() + wait, tries)
        if why == "limit":
            self._limited[self._specs[i]] = (time.time() + wait, tries)
            self._remember()

    def _next(self, tried: set[int]) -> int | None:
        """The best model not tried this turn; one that is resting only when
        nothing else is left."""
        left = [i for i in range(len(self._specs)) if i not in tried and self._rest.get(i, (0.0, 0))[0] != math.inf]
        for i in sorted(left, key=self._resting):
            if self._provider(i) is not None:
                return i
        return None

    def _patience(self, i: int) -> float:
        """How long model `i` may stay silent before another is asked too."""
        return ASK_ANOTHER_AGAIN_S if i in self._rest else ASK_ANOTHER_S

    def _awake(self, tried: set[int]) -> bool:
        """Is there another model that may answer now?"""
        return any(
            i not in tried and not self._resting(i) and self._made.get(i, True) is not None
            for i in range(len(self._specs))
        )

    def _use(self, i: int) -> None:
        self._at, self._current = i, self._made[i]

    async def stream(
        self,
        messages: list[Message],
        *,
        images: Sequence[Frame] = (),
        tools: Sequence[ToolSpec] = (),
        max_tokens: int = 800,
    ) -> AsyncIterator[str]:
        back = next((i for i in range(self._at) if not self._resting(i) and self._provider(i) is not None), None)
        if back is not None:
            self._use(back)
            note(f"trying {self.name} again")
        chosen = self._at
        tried: set[int] = {chosen}
        failed: list[tuple[int, str]] = []  # (model, why), in the order they failed
        ask = {"images": images, "tools": tools, "max_tokens": max_tokens}
        runs = [_Run(chosen, self._made[chosen].stream(messages, **ask))]
        twice: set[int] = set()  # models that were asked a second time
        last_error: Exception | None = None
        try:
            while True:
                # (A model that was not needed yet is not built just to ask.)
                last = runs[-1]
                others = self._awake(tried)
                more = len(runs) < MAX_RUNS and (others or (len(self._specs) > 1 and last.at not in twice))
                patience = self._patience(last.at)
                ask_at = last.since + patience if more else math.inf
                stop_at = runs[0].since + GIVE_UP_S if len(runs) > 1 else math.inf
                if len(runs) == 1 and not more and (failed or twice):
                    stop_at = runs[0].since + LONE_GIVE_UP_S
                until = min(ask_at, stop_at)
                done, _ = await asyncio.wait(
                    [r.first for r in runs],
                    timeout=None if until == math.inf else max(0.0, until - time.monotonic()),
                    return_when=asyncio.FIRST_COMPLETED,
                )
                if not done and stop_at <= ask_at:
                    late = runs.pop(0)
                    await late.close()
                    note(f"{self._made[late.at].name} said nothing for {GIVE_UP_S:.0f} s; its request is cancelled")
                    if all(r.at != late.at for r in runs):
                        failed.append((late.at, "busy"))
                        self._failed(late.at, "busy")
                    if not runs:
                        note(f"no model answered within {LONE_GIVE_UP_S:.0f} s; the turn is given up")
                        raise last_error or ProviderError("HTTP 503 from the AI service: no model answered in time")
                    continue
                if not done:
                    backup = self._next(tried) if others else last.at
                    if backup is None:
                        tried.update(range(len(self._specs)))
                        continue
                    if not others:
                        twice.add(backup)
                    # It may only be slow: whichever answers first is used.
                    note(
                        f"{self._made[last.at].name} is silent for {patience:.0f} s; asking {self._made[backup].name} "
                        f"{'too' if others else 'once more'}"
                    )
                    tried.add(backup)
                    runs.append(_Run(backup, self._made[backup].stream(messages, **ask)))
                    continue
                # The better model when both answered at once.
                run = next(r for r in runs if r.first in done)
                kind, what = run.first.result()
                if kind == "error":
                    runs.remove(run)
                    await run.close()
                    if not should_move_on(what):
                        self._use(run.at)
                        raise what
                    why = _why(what)
                    last_error = what
                    failed.append((run.at, why))
                    self._failed(run.at, why)
                    name = self._made[run.at].name
                    if runs:
                        note(
                            f"{name} failed ({error_text(what, limit=160)}); waiting for {self._made[runs[0].at].name}"
                        )
                        continue
                    nxt = self._next(tried)
                    if nxt is None:
                        # Every model of the company failed this turn: the brain
                        # retries the turn once, from the chosen model again.
                        if len(self._specs) > 1:
                            note(f"{name} failed too ({error_text(what, limit=160)}); no other model left")
                            self._rest.clear()
                            self._works()
                            self._use(0)
                        raise what
                    tried.add(nxt)
                    self._use(nxt)
                    note(f"{name} failed ({error_text(what, limit=160)}); switching to {self.name}")
                    runs.append(_Run(nxt, self._made[nxt].stream(messages, **ask)))
                    continue
                # This one answers. A model it overtook is left alone for a while.
                for other in runs:
                    if other is not run:
                        if other.at < run.at and not self._resting(other.at):
                            failed.append((other.at, "busy"))
                            self._failed(other.at, "busy")
                        await other.close()
                runs = [run]
                self._rest.pop(run.at, None)
                self._works(run.at)
                self._use(run.at)
                if failed and run.at != chosen and self.on_switch is not None:
                    # Told once it answers: a second model that fails too is
                    # not the one that took over.
                    first = next((f for f in failed if f[0] == chosen), failed[0])
                    await self.on_switch(self._made[first[0]].name, self.name, first[1])
                while kind == "text":
                    yield what
                    kind, what = await run.pieces.get()
                if kind == "error":
                    raise what
                return
        finally:
            for r in runs:
                await r.close()
