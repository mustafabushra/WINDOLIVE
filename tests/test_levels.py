"""The sound at a level the user says (0.9.8: "خلي الصوت 50" pressed
volumedown 32 times and said "تم" before the first press)."""

import asyncio

import pytest

from brain_host import as_brain_host
from test_brain import _live, _screen_moves_after_each_action
from test_fast_flow import play
from windolive.brain.loop import says_done
from windolive.commands import Rejected, parse_line
from windolive.fast import again


@pytest.mark.parametrize("level", ["50", "0", "100", "+10", "-10", "up 80", "down 20", "back"])
def test_a_level_is_a_line_of_its_own(level):
    assert parse_line(f'window volume "{level}"').raw == f'window volume "{level}"'
    assert parse_line(f'window brightness "{level}"').args == {"action": "brightness", "text": level}


@pytest.mark.parametrize("level", ['""', '"101"', '"loud"', '"-"', '"٥٠"', ""])
def test_anything_else_is_refused_with_the_right_form(level):
    p = parse_line(f"window volume {level}")
    assert isinstance(p, Rejected) and 'window volume "50"' in p.reason


def test_a_percent_sign_is_understood():
    assert parse_line('window volume "50%"').raw == 'window volume "50"'


def test_the_level_is_set_in_one_step_and_taken_back(monkeypatch):
    async def script(pc):
        assert await pc.ask("خلي الصوت 50") == ['window volume "50"']
        assert await pc.ask("خليه 30") == ['window volume "30"']
        assert await pc.ask("تراجع") == ['window volume "back"']
        assert await pc.ask("خلي السطوع 40") == ['window brightness "40"']
        assert await pc.ask("زوده 10") == ['window brightness "+10"']
        assert pc.problems == []

    play(monkeypatch, script)


def test_it_still_means_the_window_after_the_sound_changed(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات")
        await pc.ask("خلي الصوت 50")
        assert await pc.ask("صغرها") == ['window minimize "Downloads"']

    play(monkeypatch, script)


def test_no_sound_output_is_said_and_not_called_done(monkeypatch):
    async def script(pc):
        await pc.ask("خلي الصوت 50")
        said = " ".join(pc.said + pc.problems)
        assert "ضبط الصوت على 50%" in said and "سماعة" in said

    play(monkeypatch, script, {'window volume "50"': "volume: this PC has no sound output"})


def test_it_needs_a_command_about_the_sound_before():
    assert again("خليه 50", None) is None
    assert again("خليه يمين", "volume") is None
    assert again("ارفع 5", "volume") is None


def _presses(brain, line):
    return brain.confirmed.count(f"{line} (ok)")


def test_a_volume_key_is_not_pressed_without_end(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    brain, provider, _, _ = _live(
        ["press volumedown\n" * n for n in (5, 3, 6, 6, 6, 6)], platform="windows", max_turns=6
    )
    _screen_moves_after_each_action(brain)
    result = asyncio.run(brain.run("set the volume to 50"))
    assert _presses(brain, "press volumedown") == 10
    assert result.status == "stuck" and result.turns == 4
    assert 'window volume "50"' in provider.calls[3]["messages"][1].content


def test_a_panel_is_not_opened_and_closed_without_end(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    brain, provider, _, _ = _live(["press win+a\n"], platform="windows", max_turns=10)
    _screen_moves_after_each_action(brain)
    result = asyncio.run(brain.run("set the volume to 50"))
    assert _presses(brain, "press win+a") == 3
    assert result.status == "stuck" and result.turns == 5


def test_after_being_told_the_model_may_go_on_another_way(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    scripts = ["press volumedown\n" * 10, "press volumedown\n", 'window volume "50"\n', 'done "volume at 50"\n']
    brain, _, _, _ = _live(scripts, platform="windows", max_turns=5)
    _screen_moves_after_each_action(brain)
    result = asyncio.run(brain.run("set the volume to 50"))
    assert _presses(brain, "press volumedown") == 10 and result.status != "stuck"


@pytest.mark.parametrize("text", ["تم خفض الصوت", "تم ضبط الصوت", "خلاص، تم", "Done", "I've set the volume to 50"])
def test_words_that_claim_it_is_done(text):
    assert says_done(text)


@pytest.mark.parametrize("text", ["تمام، بفتحه الحين", "تمرين جديد", "أي بروفايل؟", "Working on it", "Donetsk"])
def test_words_that_do_not(text):
    assert not says_done(text)


def test_done_is_not_said_in_the_same_reply_as_the_steps(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    scripts = ['press ctrl+s\nsay "تم الحفظ"\n', 'done "saved"\n']
    brain, provider, _, _ = _live(scripts, platform="windows", early_done_threshold=None)
    asyncio.run(brain.run("احفظ الملف"))
    assert brain.said == []
    assert "before the result was on the screen" in provider.calls[1]["messages"][1].content
