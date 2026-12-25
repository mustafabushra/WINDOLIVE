"""The voice model may stay silent for talk that is not meant for it (finding
of the 0.9.18 test: it answered a phone call beside it). A model that refuses
the setting is used without it, never lost for it."""

import asyncio
import json
from unittest.mock import patch

import pytest
from websockets.exceptions import ConnectionClosed
from websockets.frames import Close

from windolive.live.gemini import GeminiLiveBackend
from windolive.providers import gemini_live
from windolive.providers.base import ProviderError
from windolive.providers.gemini_live import LiveSessionConfig, build_setup_message

OK = json.dumps({"setupComplete": {}})
UNKNOWN = ConnectionClosed(Close(1007, 'Invalid JSON payload received. Unknown name "proactivity"'), None)
DOWN = ConnectionClosed(Close(1011, "internal"), None)
QUOTA = ConnectionClosed(Close(1008, "You exceeded your current quota"), None)
OTHER = ConnectionClosed(Close(1007, "bad voice name"), None)


class Socket:
    def __init__(self, answer):
        self.answer, self.setup = answer, None

    async def __aenter__(self):
        return self

    async def __aexit__(self, *_):
        pass

    async def send(self, raw):
        self.setup = json.loads(raw)["setup"]

    async def recv(self):
        if isinstance(self.answer, Exception):
            raise self.answer
        return self.answer


@pytest.fixture(autouse=True)
def nothing_known(monkeypatch):
    monkeypatch.setattr(gemini_live, "_ALWAYS_ANSWERS", set())


def start(*answers):
    """One conversation: what each connection asked for, and how it ended."""
    sockets = [Socket(a) for a in answers]
    error = None
    with patch("windolive.providers.gemini_live.connect", side_effect=list(sockets)):
        try:
            asyncio.run(GeminiLiveBackend(api_key="k").connect("sys", []))
        except ProviderError as e:
            error = str(e)
    return [s.setup and s.setup.get("proactivity") for s in sockets], error


def test_a_conversation_asks_for_it():
    assert start(OK) == ([{"proactiveAudio": True}], None)


def test_the_two_settings_are_apart():
    for audio, video, asked in (
        (False, False, None),
        (True, False, {"proactiveAudio": True}),
        (False, True, {"proactiveAudio": True, "proactiveVideo": True}),
    ):
        cfg = LiveSessionConfig(proactive_audio=audio, proactive_video=video)
        assert build_setup_message("m", cfg)["setup"].get("proactivity") == asked


def test_a_model_that_refuses_it_is_used_without_and_not_asked_again(capfd):
    assert start(UNKNOWN, OK) == ([{"proactiveAudio": True}, None], None)
    assert "live check: gemini-4-live cannot stay silent" in capfd.readouterr().err
    assert start(OK) == ([None], None)


@pytest.mark.parametrize("why", [DOWN, QUOTA])
def test_another_trouble_is_not_blamed_on_it(why):
    asked, error = start(why, OK)
    assert asked == [{"proactiveAudio": True}, None] and error  # the second was never opened
    assert not gemini_live._ALWAYS_ANSWERS


def test_a_refusal_that_stays_is_reported_as_it_first_was():
    asked, error = start(OTHER, DOWN)
    assert asked == [{"proactiveAudio": True}, None] and "bad voice name" in error
    assert not gemini_live._ALWAYS_ANSWERS
