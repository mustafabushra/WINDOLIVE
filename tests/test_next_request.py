"""Each typed or push-to-talk request is a connection of its own: "it",
"undo", a correction and the answer to a question still reach the last one."""

import asyncio

from brain_host import as_brain_host
from test_fast_flow import PROFILES, PC
from test_instant import NoNetwork, frame, send, until

from ws_test_server import APP_OWNER_TOKEN, owner_fields, socket_dir, ws_connection
from windolive import fast
from windolive.config import Config
from windolive.server import Hub


def requests(monkeypatch, tmp_path, steps, *, owner=True, modes=None, **cfg):
    """Run each (text, errors) as its own session of one brain; the lines each ran."""
    as_brain_host(monkeypatch, "windows")
    for name in ("OPENAI_API_KEY", "OPENROUTER_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY"):
        monkeypatch.delenv(name, raising=False)
    NoNetwork(monkeypatch)
    # Never this computer's own memory: an answer kept from one run ("the
    # second profile", twice) would be used in the next and nothing asked.
    cfg.setdefault("memory", False)
    out = []

    async def go():
        config = Config(provider="openai:gpt-6-luna", decider="openai:gpt-6-luna", stt="fake:search", **cfg)
        hub = Hub(config, owner_token=APP_OWNER_TOKEN if owner else None)
        with socket_dir() as tmp:
            for i, (text, errors) in enumerate(steps):
                async with ws_connection(hub.websocket, f"{tmp}/ws{i}") as ws:
                    await send(
                        ws,
                        "session.create",
                        mode=(modes or {}).get(i, "drive"),
                        modes=["dry-run", "background", "drive"],
                        drive_consent=True,
                        **(owner_fields() if owner else {}),
                        displays=[dict(id=7, width_pt=64, height_pt=48, scale=2, origin=[100, 50])],
                    )
                    await until(ws, "computer.label.updated", label="Listening")
                    await ws.send(frame())
                    await send(ws, "media.frame.meta", seq=17, display=7)
                    s = next(iter(hub.sessions))
                    await s.ring.wait_first()
                    pc = PC(ws, s, errors)
                    out.append(await pc.ask(text))
                while hub.sessions:
                    await asyncio.sleep(0.01)
                await asyncio.sleep(0.02)

    asyncio.run(go())
    return out


def test_it_and_undo_reach_the_last_request(monkeypatch, tmp_path):
    ran = requests(monkeypatch, tmp_path, [("افتح التنزيلات", {}), ("صغّرها", {}), ("تراجع", {}), ("تراجع", {})])
    assert ran == [
        ['open "Downloads"'],
        ['window minimize "Downloads"'],
        ['window front "Downloads"'],
        # 0.9.11: said again, undo goes one step further back in its record
        # (the open), where it used to press Ctrl+Z into whatever was in front.
        ['window minimize "Downloads"'],
    ]


def test_the_answer_to_a_question_reaches_it(monkeypatch, tmp_path):
    asks = {'open "browser profile ?"': PROFILES}
    ran = requests(monkeypatch, tmp_path, [("افتح المتصفح", asks), ("الثاني", {})])
    assert ran == [['open "browser profile ?"'], ['open "Google Chrome profile mustafa"']]


def test_another_mode_starts_clean(monkeypatch, tmp_path):
    ran = requests(monkeypatch, tmp_path, [("افتح التنزيلات", {}), ("صغرها", {})], modes={0: "dry-run"})
    assert ran[1] == ["window minimize"]


def test_the_planner_is_told_the_question_it_asked_once():
    from test_live import local_session

    s, _ = local_session()
    s.note_question("افتح الملف", "أي ملف؟")
    hint = s.question_hint()
    assert "افتح الملف" in hint and "أي ملف؟" in hint
    assert s.question_hint() is None
    s.note_question("a", "b")
    s.open_question = (s.open_question[0] - 1000, *s.open_question[1:])
    assert s.question_hint() is None


def test_the_wrong_button_reports_and_takes_no_direct_command_away(monkeypatch, tmp_path):
    from test_fast_flow import play

    async def script(pc):
        assert await pc.ask("خذ سكرين شوت") == ["press cmd+printscreen"]
        before = len(pc.s.tasks.list())
        pc.s.last_fast = (pc.s.last_fast[0] - 300, pc.s.last_fast[1])  # pressed five minutes later
        await send(pc.ws, "input.text.append", text="", wrong=True)
        await asyncio.sleep(0.2)
        assert len(pc.s.tasks.list()) == before
        assert pc.s.last_fast is None
        # The button reports. It does not take the direct command away: on
        # 0.9.11 the owner's reports had sent "show the desktop" and ten more
        # of his requests to the model for a week.
        assert not pc.s.fast_phrases().blocked(fast.key_of("خذ سكرين شوت"))
        assert await pc.ask("خذ سكرين شوت") == ["press cmd+printscreen"]

    play(monkeypatch, script)
