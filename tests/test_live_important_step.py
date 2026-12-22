"""Live checks the screen after important steps only, with no model call."""

import asyncio

import pictures

from windolive.live.agent import important_step, LiveAgent
from windolive.types import Frame


def test_important_steps():
    for line in [
        "press enter",
        "press ctrl+return",
        'open "Chrome"',
        'click @"Send button"',
        'click @"زر إرسال"',
        'click @"Save"',
        'click @"Sign in"',
    ]:
        assert important_step(line), line
    for line in [
        'click @"search field"',
        'type "hello"',
        'scroll @"list" 0 5',
        "press ctrl+a",
        'click @"second result"',
        'move @"menu"',
        'click @"search box"',
        'click @"خانة البحث"',
    ]:
        assert not important_step(line), line


def _frame(color: int, t: float) -> Frame:
    return Frame(jpeg=pictures.jpeg((320, 200), (color, color, color)), width=320, height=200, t=t)


class _Ring:
    def __init__(self, after):
        self.after = after

    async def wait_for(self, pred, timeout, poll=None):
        return self.after if pred(self.after) else None


class _S:
    def __init__(self, after):
        self.ring = _Ring(after)


def _agent(after):
    a = LiveAgent.__new__(LiveAgent)
    a.s = _S(after)
    a.last_act_t = 1.0
    return a


def test_screen_changed():
    before = _frame(10, 0.5)
    assert asyncio.run(_agent(_frame(200, 2.0))._screen_changed(before)) is True
    assert asyncio.run(_agent(_frame(10, 2.0))._screen_changed(before)) is False
    assert asyncio.run(_agent(_frame(10, 1.1))._screen_changed(before)) is None  # no frame after the step
    assert asyncio.run(_agent(_frame(10, 2.0))._screen_changed(None)) is None
