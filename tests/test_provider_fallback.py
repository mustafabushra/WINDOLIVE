import asyncio

import pytest

from windolive.providers import fallback, fallbacks_for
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
    now[0] = 900
    assert run(p) == ["from b"]  # not in the middle of the same half hour
    now[0] = 1900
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
    for minute in range(0, 400, 2):
        now[0] = minute * 60.0
        asked.clear()
        assert run(p) == ["from c"]
        if "a" in asked:
            times.append(minute)
    assert times == [0, 30, 150, 330]


def test_the_switch_is_told_once_with_the_model_that_answered():
    told = []
    stubs = {"a": Stub("a", ["HTTP 429 from x"]), "b": Stub("b", ["HTTP 503 from x"]), "c": Stub("c")}
    p = FallbackProvider("a", ["b", "c"], stubs.__getitem__)

    async def on_switch(*what):
        told.append(what)

    p.on_switch = on_switch
    assert run(p) == ["from c"] and told == [("a", "c", "limit")]


class Hangs(Stub):
    async def stream(self, messages, **kw):
        await asyncio.sleep(30)
        yield "too late"


class Slow(Stub):
    """Says its first word after `after` seconds."""

    after = 0.1
    closed = False

    async def stream(self, messages, **kw):
        try:
            await asyncio.sleep(self.after)
            yield "slow"
            await asyncio.sleep(0.01)
            yield "er"
        finally:
            self.closed = True


@pytest.fixture
def quick(monkeypatch):
    monkeypatch.setattr(fallback, "ASK_ANOTHER_S", 0.05)
    monkeypatch.setattr(fallback, "ASK_ANOTHER_AGAIN_S", 0.01)


def test_a_model_that_hangs_is_overtaken_and_left_alone_longer(quick):
    """0.9.9 live test: 63 to 73 s until ReadTimeout, in the middle of a request."""
    now, told = [0.0], []
    p = FallbackProvider("a", ["b"], lambda s: Hangs(s) if s == "a" else Stub(s), clock=lambda: now[0])

    async def on_switch(*what):
        told.append(what)

    p.on_switch = on_switch
    assert p._patience(0) == 0.05
    assert run(p) == ["from b"] and p.name == "b" and told == [("a", "b", "busy")]
    now[0] = 301.0
    assert p._patience(0) == 0.01, "tried again, for less time"
    assert run(p) == ["from b"]
    now[0] = 301.0 + 400.0
    assert p._resting(0), "the second failure rests it twice as long"


def test_a_slow_model_that_answers_first_is_still_used(quick):
    slow = Slow("a")
    p = FallbackProvider("a", ["b"], lambda s: slow if s == "a" else Hangs(s))
    assert run(p) == ["slow", "er"] and p.name == "a" and not p._rest


def test_the_model_that_lost_is_closed(quick):
    lost = Slow("a")
    lost.after = 30
    p = FallbackProvider("a", ["b"], lambda s: lost if s == "a" else Stub(s))
    assert run(p) == ["from b"] and lost.closed


def test_a_backup_that_fails_does_not_end_the_wait(quick):
    p = FallbackProvider("a", ["b"], lambda s: Slow(s) if s == "a" else Stub(s, ["HTTP 429 from x"]))
    assert run(p) == ["slow", "er"] and p.name == "a"


def test_an_error_after_the_first_words_is_raised():
    class Breaks(Stub):
        async def stream(self, messages, **kw):
            yield "half"
            raise ProviderError("HTTP 503 from x")

    p = FallbackProvider("a", ["b"], lambda s: Breaks(s) if s == "a" else Stub(s))
    with pytest.raises(ProviderError):
        run(p)


def test_the_last_model_left_is_waited_for(quick):
    assert run(FallbackProvider("a", [], Slow)) == ["slow", "er"]
    p = FallbackProvider("a", ["b"], lambda s: Stub(s, ["HTTP 503 from x"]) if s == "a" else Slow(s))
    assert run(p) == ["slow", "er"]


def test_a_silent_model_is_cancelled_at_the_limit_even_with_no_answer_yet(monkeypatch):
    monkeypatch.setattr(fallback, "ASK_ANOTHER_S", 0.02)
    monkeypatch.setattr(fallback, "GIVE_UP_S", 0.06)
    stuck, slow = Slow("a"), Slow("b")
    stuck.after, slow.after = 0.12, 0.2  # "a" would have answered first, after the limit
    p = FallbackProvider("a", ["b"], {"a": stuck, "b": slow}.__getitem__)
    assert run(p) == ["slow", "er"] and p.name == "b" and stuck.closed and p._resting(0)


def test_with_no_other_model_the_same_one_is_asked_once_more(quick):
    asked = []

    class StuckOnce(Stub):
        async def stream(self, messages, **kw):
            asked.append(1)
            if len(asked) == 1:
                await asyncio.sleep(30)
            yield "second try"

    p = FallbackProvider("a", ["b"], lambda s: StuckOnce(s) if s == "b" else Stub(s, ["HTTP 429 from x"]))
    assert run(p) == ["second try"] and len(asked) == 2


def test_a_local_model_with_no_backup_is_never_asked_twice(quick):
    asked = []

    class Once(Slow):
        async def stream(self, messages, **kw):
            asked.append(1)
            async for t in super().stream(messages, **kw):
                yield t

    assert run(FallbackProvider("a", [], Once)) == ["slow", "er"] and len(asked) == 1


# ------------------------------------- a model over its limit, after a restart


def test_a_model_over_its_limit_is_not_asked_again_after_a_restart(tmp_path):
    import json

    rests = tmp_path / "model-rest.json"
    asked = []

    def make(spec, errors=("HTTP 429 from x: quota",)):
        stub = Stub(spec, list(errors) if spec == "a" else [])
        real = stub.stream

        async def stream(messages, **kw):
            asked.append(spec)
            async for t in real(messages, **kw):
                yield t

        stub.stream = stream
        return stub

    first = FallbackProvider("a", ["b"], make, rest_file=rests)
    assert run(first) == ["from b"] and asked == ["a", "b"]
    assert list(json.loads(rests.read_text(encoding="utf-8"))) == ["a"]

    # The app is started again: `a` would answer now, but it is over its
    # limit for a while yet, so the request goes straight to `b`.
    asked.clear()
    again = FallbackProvider("a", ["b"], lambda s: make(s, ()), rest_file=rests)
    assert run(again) == ["from b"] and asked == ["b"]


def test_a_rest_that_is_over_or_unreadable_is_forgotten(tmp_path):
    import json
    import time

    rests = tmp_path / "model-rest.json"
    rests.write_text(json.dumps({"a": [time.time() - 5, 1]}), encoding="utf-8")
    assert run(FallbackProvider("a", ["b"], lambda s: Stub(s), rest_file=rests)) == ["from a"]
    rests.write_text("not json", encoding="utf-8")
    assert run(FallbackProvider("a", ["b"], lambda s: Stub(s), rest_file=rests)) == ["from a"]
    # A clock that was set forward when it was written never rests it for days.
    rests.write_text(json.dumps({"a": [time.time() + 30 * 86400, 1]}), encoding="utf-8")
    p = FallbackProvider("a", ["b"], lambda s: Stub(s), rest_file=rests)
    assert p._rest[0][0] - p._clock() <= fallback.LIMIT_REST_MAX_S + 1


def test_the_file_goes_when_the_model_answers_again(tmp_path):
    rests = tmp_path / "model-rest.json"
    now = [0.0]
    errors = {"a": ["HTTP 429 from x: quota"]}
    p = FallbackProvider("a", ["b"], lambda s: Stub(s, errors.get(s, [])), clock=lambda: now[0], rest_file=rests)
    assert run(p) == ["from b"] and rests.exists()
    now[0] += fallback.LIMIT_REST_MAX_S + 1
    assert run(p) == ["from a"]
    assert not rests.exists()
