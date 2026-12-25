"""When the chosen model reaches its limit and another takes over, the user is
told, once, in their language."""

from __future__ import annotations

import asyncio

from windolive.config import Config
from windolive.providers.base import ProviderError
from windolive.providers.fallback import FallbackProvider
from windolive.server.session import SWITCH_AGAIN_S, Session, switch_text


class Model:
    def __init__(self, name, error=None):
        self.name, self.error = name, error

    async def stream(self, *_args, **_kwargs):
        if self.error:
            raise ProviderError(self.error)
        yield 'done "ok"'


def planner(error):
    models = {"a": Model("gemini:strong", error), "b": Model("gemini:small")}
    return FallbackProvider("a", ["b"], models.__getitem__)


async def ask(p):
    return "".join([t async for t in p.stream([])])


def session(monkeypatch, make):
    s = Session(Config(provider="fake", decider="fake"))
    said = []

    async def emit(kind, **data):
        if kind == "say":
            said.append(data["text"])

    s.emit = emit
    monkeypatch.setattr("windolive.server.session.get_provider", lambda spec, cfg: make())
    return s, said


def test_the_user_is_told_once_that_another_model_took_over(monkeypatch):
    async def main():
        s, said = session(monkeypatch, lambda: planner("HTTP 429 from gemini: quota"))
        s.planning = type("Brain", (), {"task": "افتح التقرير وعدله"})()
        p = s.planner_provider("x")
        assert await ask(p) == 'done "ok"'
        await ask(p)
        assert len(said) == 1
        assert "strong" in said[0] and "small" in said[0] and "حد الاستخدام" in said[0]
        # The same thing a little later is not news; much later it is.
        t = s.clock.now()
        await s.tell_switch("gemini:strong", "gemini:small", "limit")
        assert len(said) == 1
        s.switch_told = (t - SWITCH_AGAIN_S - 1,)
        s.planning = type("Brain", (), {"task": "open the report"})()
        await s.tell_switch("gemini:strong", "gemini:small", "limit")
        assert said[1].startswith("strong reached its usage limit")

    asyncio.run(main())


def test_a_model_that_was_only_slow_is_replaced_without_a_word(monkeypatch):
    async def main():
        s, said = session(monkeypatch, lambda: planner("HTTP 503 from gemini: overloaded"))
        assert await ask(s.planner_provider("x")) == 'done "ok"'
        assert said == []

    asyncio.run(main())


def test_nothing_is_said_while_the_chosen_model_answers(monkeypatch):
    async def main():
        s, said = session(monkeypatch, lambda: planner(None))
        await ask(s.planner_provider("x"))
        assert said == []

    asyncio.run(main())


def test_every_reason_reads_well_in_both_languages():
    for why in ("gone", "limit", "busy"):
        ar, en = switch_text("g:one", "g:two", why, True), switch_text("g:one", "g:two", why, False)
        assert "one" in ar and "two" in ar and "الإعدادات" in ar
        assert "one" in en and "two" in en and "Settings" in en
