import asyncio

import pytest

from windolive.providers import fallbacks_for
from windolive.providers.base import ProviderError
from windolive.providers.fallback import FallbackProvider, should_move_on


class Stub:
    supports_images = True
    supports_audio_in = False

    def __init__(self, name, errors=(), space="pixels"):
        self.name = name
        self.errors = list(errors)
        self.coordinate_space = space

    async def stream(self, messages, *, images=(), tools=(), max_tokens=800):
        if self.errors:
            raise ProviderError(self.errors.pop(0))
        yield f"from {self.name}"


def run(p):
    async def go():
        return [t async for t in p.stream([])]

    return asyncio.run(go())


def test_a_retired_model_switches_at_once_and_stays_switched():
    made = {}

    def make(spec):
        made[spec] = Stub(spec, ["HTTP 404 from x: gone"] if spec == "a" else [])
        return made[spec]

    p = FallbackProvider("a", ["b", "c"], make)
    assert run(p) == ["from b"]
    assert run(p) == ["from b"] and p.name == "b" and "c" not in made
    assert p.supports_images is True


def test_busy_switches_at_once_and_a_busy_backup_moves_on_too():
    # His 0.9.2 log: carbon busy -> 3.8 Flash, then 3.8 Flash busy (503)
    # ended the task although Flash-Lite was left.
    stubs = {
        "a": Stub("a", ["HTTP 503 from x: busy"]),
        "b": Stub("b", ["HTTP 503 from x: high demand"]),
        "c": Stub("c"),
    }
    p = FallbackProvider("a", ["b", "c"], stubs.__getitem__)
    assert run(p) == ["from c"] and p.name == "c"


def test_a_timeout_counts_as_busy():
    import httpx

    class Slow(Stub):
        async def stream(self, messages, **kw):
            raise httpx.ReadTimeout("read timed out")
            yield ""

    p = FallbackProvider("a", ["b"], lambda s: Slow(s) if s == "a" else Stub(s))
    assert run(p) == ["from b"]


def test_all_busy_raises_and_the_retry_starts_from_the_chosen_model():
    stubs = {"a": Stub("a", ["HTTP 503 from x"]), "b": Stub("b", ["HTTP 503 from x"])}
    p = FallbackProvider("a", ["b"], stubs.__getitem__)
    with pytest.raises(ProviderError):
        run(p)
    assert p.name == "a" and run(p) == ["from a"]


def test_the_chosen_model_gets_another_chance_later():
    now = [0.0]
    stubs = {"a": Stub("a", ["HTTP 503 from x"]), "b": Stub("b")}
    p = FallbackProvider("a", ["b"], stubs.__getitem__, clock=lambda: now[0])
    assert run(p) == ["from b"]
    now[0] = 100
    assert run(p) == ["from b"]
    now[0] = 400
    assert run(p) == ["from a"]


def test_a_backup_with_another_coordinate_space_is_skipped():
    p = FallbackProvider("a", ["b"], lambda s: Stub(s, ["HTTP 404 from x"]) if s == "a" else Stub(s, space="norm1000"))
    with pytest.raises(ProviderError):
        run(p)


def test_key_problems_are_not_hidden():
    p = FallbackProvider("a", ["b"], lambda s: Stub(s, ["HTTP 402 from x: empty balance"]))
    with pytest.raises(ProviderError, match="402"):
        run(p)
    assert should_move_on(ProviderError("HTTP 429 from x: quota"))
    assert not should_move_on(ProviderError("HTTP 401 from x: bad key"))


def test_backups_never_switch_company():
    listed = "openrouter:anthropic/claude-haiku-5.5,openrouter:google/gemini-3.8-flash"
    assert fallbacks_for("openrouter:anthropic/claude-sonnet-5.5", listed) == ["openrouter:anthropic/claude-haiku-5.5"]
    assert fallbacks_for("gemini:gemini-4-carbon", "gemini:gemini-3.8-flash,openai:gpt-6-luna") == [
        "gemini:gemini-3.8-flash"
    ]


def test_the_session_keeps_its_planner_so_a_failed_model_stays_switched_off(monkeypatch):
    """0.9.4 test log: every request waited 60 s on the busy model again and
    hit the out-of-quota backup again, because each task built a new planner.
    The session now keeps a planner with backups, so the next task starts on
    the model that worked."""
    from types import SimpleNamespace

    from windolive.server import session as sess

    built = []
    stubs = {"a": Stub("a", ["HTTP 503 from x: busy"]), "b": Stub("b", ["HTTP 429 from x: quota"]), "c": Stub("c")}

    def fake_get_provider(spec, cfg):
        built.append(spec)
        return FallbackProvider(spec, ["b", "c"], stubs.__getitem__)

    monkeypatch.setattr(sess, "get_provider", fake_get_provider)
    me = SimpleNamespace(_planners={}, cfg=None, tell_switch=None)
    first = sess.Session.planner_provider(me, "a")
    assert run(first) == ["from c"]
    again = sess.Session.planner_provider(me, "a")
    assert again is first and built == ["a"]
    # The next task goes straight to the model that worked: a and b are not asked again.
    stubs["a"].errors, stubs["b"].errors = ["HTTP 503 from x: busy"], ["HTTP 429 from x: quota"]
    assert run(again) == ["from c"]
    assert stubs["a"].errors and stubs["b"].errors, "neither failed model was called again"


def test_a_planner_without_backups_is_built_per_task(monkeypatch):
    from types import SimpleNamespace

    from windolive.server import session as sess

    built = []
    monkeypatch.setattr(sess, "get_provider", lambda spec, cfg: built.append(spec) or Stub(spec))
    me = SimpleNamespace(_planners={}, cfg=None, tell_switch=None)
    sess.Session.planner_provider(me, "x")
    sess.Session.planner_provider(me, "x")
    assert built == ["x", "x"] and me._planners == {}


def test_a_model_over_its_limit_is_left_alone_longer_each_time():
    """0.9.7 log: two models out of their daily limit were asked again every
    five minutes, 1.4 to 3 s of a job each time."""
    now, asked = [0.0], []

    class Counted(Stub):
        async def stream(self, messages, **kw):
            asked.append(self.name)
            async for t in super().stream(messages, **kw):
                yield t

    stubs = {"a": Counted("a", ["HTTP 429 from x: quota"] * 9), "b": Counted("b", ["HTTP 429 from x"] * 9)}
    stubs["c"] = Counted("c")
    p = FallbackProvider("a", ["b", "c"], stubs.__getitem__, clock=lambda: now[0])
    times = []
    for minute in range(0, 120, 2):
        now[0] = minute * 60.0
        asked.clear()
        assert run(p) == ["from c"]
        if "a" in asked:
            times.append(minute)
    assert times == [0, 6, 26, 106]


def test_the_switch_is_told_once_with_the_model_that_answered():
    told = []
    stubs = {"a": Stub("a", ["HTTP 429 from x"]), "b": Stub("b", ["HTTP 503 from x"]), "c": Stub("c")}
    p = FallbackProvider("a", ["b", "c"], stubs.__getitem__)

    async def on_switch(*what):
        told.append(what)

    p.on_switch = on_switch
    assert run(p) == ["from c"] and told == [("a", "c", "limit")]
