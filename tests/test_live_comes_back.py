"""The spoken conversation does not end because a connection dropped (0.9.7:
"Live mode stopped" in the middle of a test)."""

import asyncio
import json
from unittest.mock import AsyncMock, patch

import pytest
from websockets.exceptions import ConnectionClosedError
from websockets.frames import Close

from windolive.live.base import LiveEvent
from windolive.providers import gemini_live
from windolive.providers.base import ProviderError
from windolive.providers.gemini_live import GeminiLiveProvider

from test_live import local_session


def socket(*messages, then=None):
    cm = AsyncMock()
    left = [json.dumps({"setupComplete": {}}), *map(json.dumps, messages)]

    async def recv():
        if left:
            return left.pop(0)
        if then is not None:
            raise then
        await asyncio.Future()

    cm.__aenter__.return_value.recv.side_effect = recv
    return cm


DROP = ConnectionClosedError(None, None)
HANDLE = {"sessionResumptionUpdate": {"newHandle": "h1", "resumable": True}}


def listen(sockets, n):
    """The next `n` messages of a conversation over `sockets`."""

    async def go():
        with patch("windolive.providers.gemini_live.connect", side_effect=sockets) as made:
            async with GeminiLiveProvider(api_key="k").open_session() as s:
                return [await asyncio.wait_for(s.recv_message(), 3) for _ in range(n)], made.call_count

    return asyncio.run(go())


@pytest.fixture(autouse=True)
def quick(monkeypatch):
    monkeypatch.setattr(gemini_live, "REVIVE_DELAYS_S", (0.0, 0.01, 0.01, 0.01))


@pytest.mark.parametrize("handle", [[HANDLE], []], ids=["resumed", "no handle yet"])
def test_a_dropped_line_is_opened_again_even_when_the_first_tries_fail(handle):
    said = {"serverContent": {"turnComplete": True}}
    got, made = listen(
        [socket(*handle, then=DROP), OSError("no network"), OSError("no network"), socket(said)], len(handle) + 1
    )
    assert got[-1] == said and made == 4


def test_an_old_handle_starts_a_fresh_conversation():
    refused = AsyncMock()
    refused.__aenter__.return_value.recv.return_value = json.dumps({"error": {"status": "INVALID_ARGUMENT"}})
    said = {"serverContent": {"turnComplete": True}}
    got, _ = listen([socket(HANDLE, then=DROP), refused, socket(said)], 2)
    assert got[-1] == said


def test_a_used_up_limit_is_not_tried_again():
    over = ConnectionClosedError(Close(1011, "You exceeded your current quota"), None)
    with pytest.raises(ProviderError, match="quota"):
        listen([socket(then=over), socket()], 1)


def test_a_line_that_drops_at_once_every_time_ends():
    with pytest.raises(ProviderError):
        listen([socket(then=DROP) for _ in range(20)], 1)


def live(script):
    async def run():
        s, _ = local_session()
        s.emit = AsyncMock()
        await s.live_start()
        try:
            await script(s)
            return [c.kwargs for c in s.emit.await_args_list if c.args[0] == "live.state"]
        finally:
            await s.live_stop()

    return asyncio.run(run())


async def drop(s, why="Gemini Live WebSocket closed (code=1006)"):
    old = s.live
    old.backend.comes_back = True
    await old.backend.q.put(LiveEvent("error", text=why))
    await old.backend.q.put(LiveEvent("closed"))
    await asyncio.wait_for(old.loops[0], 2)
    return old


def test_a_conversation_that_ended_by_itself_starts_again():
    async def script(s):
        for _ in range(2):
            old = await drop(s)
            assert s.live is not None and s.live is not old
        await drop(s)  # a third time in a few minutes: say so
        assert s.live is None

    states = live(script)
    assert [d["on"] for d in states] == [True, True, True, False]
    assert states[-1]["error"] == "live session closed (Gemini Live WebSocket closed (code=1006))"


def test_a_conversation_the_user_ended_stays_ended():
    async def script(s):
        s.live.backend.comes_back = True
        await s.live_stop()
        assert s.live is None

    assert [d["on"] for d in live(script)] == [True, False]
