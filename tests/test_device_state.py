"""What the device is doing comes from the device (root fix, phase 2).

0.9.14 on a real laptop: a recording ran, and the answer to "stop the
recording" was "no recording is running". Nothing in the brain knew: the
only thing it had was the sentence. Every command result now says whether
the client's recording runs, and that, not the wording, decides."""

from __future__ import annotations

import asyncio

import pytest
from test_fast_flow import play

from windolive import fast
from windolive.live.agent import STILL_RECORDING, LiveAgent

STOP = "window record_stop"


def test_the_session_knows_nothing_until_the_client_says(monkeypatch):
    async def script(pc):
        assert pc.s.recording is None
        await pc.ask("افتح المفكرة")
        assert pc.s.recording is None, "a client that does not tell leaves it unknown"
        pc.recording = False
        await pc.ask("صغر المفكرة")
        assert pc.s.recording is False
        assert await pc.ask("سجل الشاشة") == ["window record_start"]
        assert pc.s.recording is True
        await pc.ask("افتح المفكرة")
        assert pc.s.recording is True, "a line about something else does not change it"
        assert await pc.ask("وقف التسجيل") == [STOP]
        assert pc.s.recording is False

    play(monkeypatch, script)


def test_a_failed_line_still_tells_the_state(monkeypatch):
    async def script(pc):
        pc.recording = True
        await pc.ask("افتح التقارير")
        assert pc.s.recording is True

    play(monkeypatch, script, errors={'open "التقارير"': "open_not_found"}, planner='done "no"')


@pytest.mark.parametrize(
    "said",
    ["خلاص وقف التسجيل", "كفاية تسجيل", "كفاية تسجيل الشاشة لو سمحت", "enough recording", "بس وقف التسجيل الحين"],
)
def test_a_running_recording_is_ended_however_it_is_said(monkeypatch, said):
    assert fast.plan(said, platform="windows")[0] is None, "the words alone were not a command"

    async def script(pc):
        pc.recording = False
        assert await pc.ask("سجل الشاشة") == ["window record_start"]
        assert await pc.ask(said) == [STOP]
        assert pc.s.recording is False and pc.s.jobs.get(pc.s.tasks.recent(1)[0].id).outcome == "done"

    play(monkeypatch, script)


@pytest.mark.parametrize("said", ["خلاص وقف التسجيل", "كفاية تسجيل"])
@pytest.mark.parametrize("state", [None, False])
def test_without_a_running_recording_the_same_words_are_read_as_before(said, state):
    assert fast.plan(said, platform="windows", recording=state)[0] is None


@pytest.mark.parametrize(
    "said",
    [
        "وقف",  # the bare word ends the job and the voice, never the recording
        "بس خلاص",
        "لا توقف التسجيل",
        "هل التسجيل شغال",
        "التسجيل وقف",
        "كمل التسجيل",
        "وقف تسجيل الصوت",
        "خلاص سجل الشاشة",
    ],
)
def test_a_running_recording_is_not_ended_by_other_words(said):
    plan = fast.plan(said, platform="windows", recording=True)[0]
    assert plan is None or STOP not in plan.lines


@pytest.mark.parametrize("said", ["افتح اخر تسجيل", "سجل الشاشة", "وقف الموسيقى", "وقف التسجيل", "افتح المفكرة"])
def test_what_was_a_command_is_the_same_command_while_recording(said):
    assert fast.plan(said, platform="windows", recording=True)[0] == fast.plan(said, platform="windows")[0]


def voice(recording, current=None):
    class S:
        def __init__(self):
            self.recording, self.current = recording, current

        async def stop(self, **kw):
            self.current = None
            return 0

        def describe(self, t):
            return t

        class tasks:
            @staticmethod
            def recent(n):
                return []

    a = LiveAgent.__new__(LiveAgent)
    a.s, a.smart, a.memory, a.tasks, a.last_delegate = S(), True, None, set(), None
    return a


def test_the_voice_is_told_the_recording_still_runs_when_it_calls_stop():
    note = asyncio.run(voice(True).tool_task("stop"))["note"]
    assert "Nothing was running" not in note and STILL_RECORDING.strip() in note
    note = asyncio.run(voice(True, current=object()).tool_task("stop"))["note"]
    assert note.startswith("Stopped.") and STILL_RECORDING.strip() in note


@pytest.mark.parametrize("state", [None, False])
def test_the_stop_note_is_as_before_when_no_recording_runs(state):
    assert asyncio.run(voice(state).tool_task("stop"))["note"] == "Nothing was running. Say only that."
    assert "recording" not in asyncio.run(voice(state, current=object()).tool_task("stop"))["note"]


def test_status_carries_the_state_the_client_gave():
    assert asyncio.run(voice(True).tool_task("status"))["screen_recording"] == "on"
    assert asyncio.run(voice(False).tool_task("status"))["screen_recording"] == "off"
    assert "screen_recording" not in asyncio.run(voice(None).tool_task("status"))
