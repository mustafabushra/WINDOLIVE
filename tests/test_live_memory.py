"""Live memory: facts and saved ways, kept in a file the user can edit."""

import asyncio
import json

import pytest

from windolive.clock import SessionClock
from windolive.live.agent import LiveAgent
from windolive.live.memory import MAX_FACTS, Memory, MemoryError_


def test_remember_forget_and_prompt(tmp_path):
    m = Memory.in_data_dir(tmp_path)
    assert m.prompt_block() == ""
    assert m.remember("Use Chrome, not Edge") == "remembered"
    assert m.remember("  use chrome,  NOT edge ") == "already remembered"
    m.learn("weekly ads report", ['open "https://adsmanager.facebook.com"', 'click @"Reports"'])
    block = m.prompt_block()
    assert "Use Chrome, not Edge" in block and '"weekly ads report": open' in block
    assert "never overrides safety" in block
    assert m.forget("chrome") == 1 and m.forget("ads") == 1
    assert m.prompt_block() == ""


def test_caps_and_bad_input(tmp_path):
    m = Memory.in_data_dir(tmp_path)
    for i in range(MAX_FACTS + 5):
        m.remember(f"fact {i}")
    facts = m.load()["facts"]
    assert len(facts) == MAX_FACTS and facts[-1]["text"] == f"fact {MAX_FACTS + 4}"
    for bad in ["", "x" * 500, "bell\a"]:
        with pytest.raises(MemoryError_):
            m.remember(bad)
    with pytest.raises(MemoryError_):
        m.learn("x", ["rm -rf /"])
    with pytest.raises(MemoryError_):
        m.learn("x", ["click @t1"])
    with pytest.raises(MemoryError_):
        m.learn("x", [])


def test_hand_edited_or_broken_file_never_stops_live(tmp_path):
    m = Memory.in_data_dir(tmp_path)
    m.path.write_text("{not json", encoding="utf-8")
    assert m.prompt_block() == ""
    m.path.write_text(
        json.dumps(
            {"facts": ["plain string fact", {"text": 5}], "ways": [{"name": "w", "steps": ["blah", 'type "hi"']}]}
        ),
        encoding="utf-8",
    )
    data = m.load()
    assert [f["text"] for f in data["facts"]] == ["plain string fact"]
    assert data["ways"] == []  # one bad step drops that way, not the file


class _S:
    def __init__(self):
        self.said = []
        self.proven = True

    def live_worked(self):
        return self.proven

    async def emit(self, kind, **kw):
        self.said.append((kind, kw))


def test_agent_tools(tmp_path):
    a = LiveAgent.__new__(LiveAgent)
    a.s = _S()
    a.memory = Memory.in_data_dir(tmp_path)
    a.worked = ['click @"search field"', 'type "Jev"', "press enter"]

    async def go():
        assert (await a.tool_remember("My name is Sam"))["ok"]
        r = await a.tool_learn("search jev")
        assert r == {"ok": True, "saved": "search jev", "steps": 3} and a.worked == []
        assert (await a.tool_learn("nothing"))["ok"] is False  # no steps left
        assert (await a.tool_forget("sam"))["forgotten"] == 1

    asyncio.run(go())
    assert a.memory.load()["ways"][0]["steps"][-1] == "press enter"
    off = LiveAgent.__new__(LiveAgent)
    off.memory = None
    assert asyncio.run(off.tool_remember("x"))["ok"] is False


def test_cli(tmp_path, monkeypatch, capsys):
    import io

    from windolive.cli import main

    monkeypatch.setenv("WINDOLIVE_DATA_DIR", str(tmp_path))
    monkeypatch.setattr("sys.stdin", io.StringIO('["open \\"Notepad\\"", "type \\"hi\\""]'))
    assert main(["memory", "learn", "note hi"]) == 0
    assert main(["memory", "remember", "Answer in Arabic"]) == 0
    assert main(["memory"]) == 0
    out = capsys.readouterr().out
    assert "note hi" in out and "Answer in Arabic" in out and str(tmp_path) in out
    monkeypatch.setattr("sys.stdin", io.StringIO('["rm -rf /"]'))
    assert main(["memory", "learn", "bad"]) == 2


def test_auto_learn_keeps_nothing_that_is_not_known_to_have_worked(tmp_path):
    a = LiveAgent.__new__(LiveAgent)
    a.s = _S()
    a.s.proven = False
    a.memory = Memory.in_data_dir(tmp_path)
    a.request, a.worked = "ابحث عن قهوة", ['open "https://www.youtube.com"', "press enter"]
    asyncio.run(a._auto_learn())
    assert a.memory.load()["ways"] == []
    assert a.worked == [] and a.request == ""


def test_auto_learn_saves_each_request_without_being_asked(tmp_path):
    a = LiveAgent.__new__(LiveAgent)
    a.s = _S()
    a.memory = Memory.in_data_dir(tmp_path)
    a.request = "ابحث في يوتيوب عن قهوة"
    a.worked = ['open "https://www.youtube.com"', 'open "https://www.youtube.com"', 'type "قهوة"', "press enter"]
    asyncio.run(a._auto_learn())
    ways = a.memory.load()["ways"]
    assert ways[0]["name"] == "ابحث في يوتيوب عن قهوة"
    assert len(ways[0]["steps"]) == 3  # repeats folded
    assert a.worked == [] and a.request == ""
    # One step, or no request, is not a way.
    a.request, a.worked = "افتح كروم", ['open "Chrome"']
    asyncio.run(a._auto_learn())
    a.request, a.worked = "", ['open "Chrome"', "press enter"]
    asyncio.run(a._auto_learn())
    assert len(a.memory.load()["ways"]) == 1


def test_smart_mode_hands_every_job_to_the_operator(tmp_path):
    from windolive.live.agent import SMART_PROMPT, SMART_TOOLS

    names = {t.name for t in SMART_TOOLS}
    assert "act" not in names and "find" not in names and "task" in names
    assert "delegate" in SMART_PROMPT

    started = []

    class S:
        job = None
        clock = SessionClock()

        async def ask(self, text, user=False, context="", learn=None, **when):
            started.append((text, context))
            assert learn is True  # the user's spoken job may become a fast phrase
            return {"task_id": 1, "state": "running"}

    a = LiveAgent.__new__(LiveAgent)
    a.s = S()
    a.smart = True
    a.tasks = set()
    a.memory = Memory.in_data_dir(tmp_path)
    a.memory.remember("My browser is Chrome")

    async def go():
        r = await a.tool_task("delegate", "open Google Sketch")
        for t in list(a.tasks):
            t.cancel()
        return r

    assert asyncio.run(go())["ok"]
    # The preferences go to the planner, not into the title on the bar.
    assert started[0][0] == "open Google Sketch" and "My browser is Chrome" in started[0][1]


def test_a_broken_planner_model_is_explained_and_not_retried():
    from windolive.live.agent import model_trouble

    note = "Model call failed (gemini:gemini-4-argon): HTTP 404 from generativelanguage.googleapis.com: no longer available"
    assert "no longer exists" in model_trouble(note) and "Do not retry" in model_trouble(note)
    assert "key" in model_trouble("Model call failed (x): HTTP 401 from api")
    assert "credit" in model_trouble("Model call failed (x): HTTP 402 from api")
    assert model_trouble("done: opened Gmail") is None
    # His 0.9.2 log: a busy Google model made the voice suggest Claude, for
    # which he has no key. No model is named; busy and offline just wait.
    busy = "Model call failed (gemini:gemini-3.8-flash): HTTP 503 from generativelanguage.googleapis.com: high demand"
    offline = "Model call failed (gemini:gemini-3.8-flash): Check your connection (ReadTimeout (generativelanguage))"
    for n in (note, busy, offline):
        assert "Claude" not in model_trouble(n) and "Sonnet" not in model_trouble(n)
    assert "try again in a minute" in model_trouble(busy) and "internet" in model_trouble(offline)
    from windolive.live.agent import MODEL_BUSY_S, trouble_block_s

    assert trouble_block_s(busy) == trouble_block_s(offline) == MODEL_BUSY_S
    assert trouble_block_s(note) > MODEL_BUSY_S

    class Clock:
        def now(self):
            return 10.0

    class S:
        clock = Clock()

    a = LiveAgent.__new__(LiveAgent)
    a.s = S()
    a.smart = True
    a.memory = None
    a.model_broken = (5.0, "the AI model chosen in Settings no longer exists")
    r = asyncio.run(a.tool_task("delegate", "open my mail"))
    assert not r["ok"] and "no longer exists" in r["error"]


def test_a_preview_job_is_never_reported_as_done():
    """Real control off (dry-run): the voice model is told nothing happened
    and how to turn it on, so it never says "done" for a job it only showed."""
    from windolive.live.agent import delegate_note

    shown = delegate_note(3, "done", 'done "showed the desktop"', "dry-run")
    assert shown.startswith("[Windolive note] Delegated task #3 ended (done): ")
    assert "PREVIEW ONLY" in shown and "nothing was clicked" in shown
    assert "Let Windolive click and type for me" in shown and "Do not say it is done" in shown
    real = delegate_note(3, "done", 'done "showed the desktop"', "drive")
    assert "PREVIEW" not in real and real.endswith('done "showed the desktop"')
    # A long note is cut, the preview warning never is.
    long = delegate_note(3, "done", "x" * 2000, "dry-run")
    assert long.endswith("(or 'Real control (mouse and keyboard)' in the menu of the icon next to the clock).")
