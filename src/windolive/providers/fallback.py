"""A planner that does not stop at one model: when its model is retired, or
stays rate-limited or overloaded, before it said anything, the next model of
the same company takes over for the rest of the run."""

from __future__ import annotations

import math
import re
import sys
import time
from collections.abc import AsyncIterator, Awaitable, Callable, Sequence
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
RETRY_FIRST_AFTER_S = 300.0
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


class FallbackProvider:
    def __init__(
        self,
        first: str,
        backups: Sequence[str],
        make: Callable[[str], Provider],
        clock: Callable[[], float] = time.monotonic,
    ):
        self._specs = [first, *backups]
        self._make = make
        self._clock = clock
        self._at = 0
        self._rest: dict[int, tuple[float, int]] = {}  # model -> (left alone until, failures in a row)
        self._current = make(first)
        self._made: dict[int, Provider | None] = {0: self._current}
        # The brain reads the coordinate space once: a backup must use the same.
        self._space = coordinate_space(self._current)
        # Told once per switch: (model that failed, the one that took over,
        # why). The person chose the first one; a smaller one makes more
        # mistakes, and without a word they blame the app.
        self.on_switch: Callable[[str, str, str], Awaitable[None]] | None = None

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

    def _failed(self, i: int, why: str) -> None:
        """Leave model `i` alone for a while. Asking one that is over its
        limit again costs a second or more of every few jobs, so the wait
        grows while it keeps saying so (a free daily limit lasts hours)."""
        tries = self._rest.get(i, (0.0, 0))[1] + 1
        wait = math.inf if why == "gone" else RETRY_FIRST_AFTER_S
        if why == "limit":
            wait = min(LIMIT_REST_MAX_S, RETRY_FIRST_AFTER_S * 4 ** (tries - 1))
        self._rest[i] = (self._clock() + wait, tries)

    def _next(self, tried: set[int]) -> int | None:
        """The best model not tried this turn; one that is resting only when
        nothing else is left."""
        left = [i for i in range(len(self._specs)) if i not in tried and self._rest.get(i, (0.0, 0))[0] != math.inf]
        for i in sorted(left, key=self._resting):
            if self._provider(i) is not None:
                return i
        return None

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
        tried: set[int] = set()
        switched: tuple[str, str] | None = None  # (the model that failed first, why)
        while True:
            said = False
            tried.add(self._at)
            try:
                async for text in self._current.stream(messages, images=images, tools=tools, max_tokens=max_tokens):
                    if not said:
                        said = True
                        self._rest.pop(self._at, None)
                        if switched is not None and self.on_switch is not None:
                            # Told once it answers: a second model that fails
                            # too is not the one that took over.
                            await self.on_switch(switched[0], self.name, switched[1])
                    yield text
                return
            except Exception as exc:
                if said or not should_move_on(exc):
                    raise
                failed, why = self.name, _why(exc)
                self._failed(self._at, why)
                nxt = self._next(tried)
                if nxt is None:
                    # Every model of the company failed this turn: the brain
                    # retries the turn once, from the chosen model again.
                    if len(self._specs) > 1:
                        note(f"{failed} failed too ({error_text(exc, limit=160)}); no other model left")
                        self._rest.clear()
                        self._use(0)
                    raise
                switched = switched or (failed, why)
                self._use(nxt)
                note(f"{failed} failed ({error_text(exc, limit=160)}); switching to {self.name}")
