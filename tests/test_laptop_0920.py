"""What the 0.9.19 test on the owner's laptop showed (25 December 2026)."""

from __future__ import annotations

import pytest
from test_broker import live, words
from test_fast_flow import play
from test_numbers import ready

from windolive import fast
from windolive.fast import files
from windolive.fast.plan import finishes, link
from windolive.live.base import LiveEvent
from windolive.server import broker

CHANGE = "غير الوجهة إلى تبوك"  # no direct command: the model writes the lines


def box(value="جدة", role="combobox", h=40, **more):
    more = {"value": value, **more} if value else more
    return dict(role=role, label="الوجهة", x=10, y=10, w=80, h=h, **more)


def run(monkeypatch, planner, screen, asked=CHANGE, app="Google Chrome", **pc_has):
    out = {}

    async def script(pc):
        pc.s.state["frontmost_app"] = app
        ready(pc)
        pc.frame, pc.screen = [128, 96], screen
        for name, value in pc_has.items():
            setattr(pc, name, value)
        out["ran"] = await pc.ask(asked, wait=30)
        out["pc"] = pc

    out["asked"] = play(monkeypatch, script, planner=planner, decider="local")
    return out


# ------------------------------------------------------- a box that has text already


@pytest.mark.parametrize("first", ["press #1", "click 40 30 left"])
def test_text_is_not_written_beside_what_the_box_holds(monkeypatch, first):
    out = run(
        monkeypatch,
        [f'{first}\ntype "تبوك"\n', 'press ctrl+a\ntype "تبوك"\n', 'say "كتبتها"\ndone "ok"\n'],
        [box()],
    )
    assert out["ran"] == [first, "press ctrl+a", 'type "تبوك"'], out["ran"]
    told = str(out["asked"][1])
    assert "other text in it" in told and "جدة" in told and "press ctrl+a" in told


def test_a_box_that_holds_the_text_is_not_written_again(monkeypatch):
    out = run(monkeypatch, ['press #1\ntype "تبوك"\n', 'say "هي تبوك من أول"\ndone "ok"\n'], [box("تبوك")])
    assert out["ran"] == ["press #1"]
    assert "holds exactly this text already" in str(out["asked"][1])


@pytest.mark.parametrize(
    ("screen", "asked"),
    [
        ([box("")], CHANGE),  # empty
        ([box("الوجهة")], CHANGE),  # it shows its own name
        ([box("مرحبا", role="field", h=120)], CHANGE),  # a message is written on
        ([box()], "زيد تبوك في خانة الوجهة لو سمحت"),  # he asks to add
        ([dict(box("https://example.com", role="field"), label="Address and search bar")], CHANGE),
    ],
)
def test_other_boxes_are_written_in_as_before(monkeypatch, screen, asked):
    out = run(monkeypatch, ['press #1\ntype "تبوك"\n', 'say "كتبتها"\ndone "ok"\n'], screen, asked)
    assert out["ran"] == ["press #1", 'type "تبوك"'], out["ran"]


# ------------------------------------------------------------- the video, not the window


@pytest.mark.parametrize("line", ["window maximize", "press f11"])
def test_a_videos_full_screen_is_the_players_own_button(monkeypatch, line):
    button = dict(role="button", title="ملء الشاشة", x=10, y=10, w=20, h=20)
    out = run(
        monkeypatch,
        [f"{line}\n", "press #1\n", 'say "كبرته"\ndone "ok"\n'],
        [button],
        "قم بتكبير الشاشة حقت الفيديو",
    )
    assert out["ran"] == ["press #1"], out["ran"]
    assert "full screen button" in str(out["asked"][1])


def test_the_voice_cannot_link_a_video_to_the_window():
    for command in ("fullscreen", "maximize"):
        assert link("كبر شاشة الفيديو", command, True) == (None, files.VIDEO_SCREEN)
        assert link("كبر الشاشة", command, True)[0] is not None


# ------------------------------------------------------------- "done" and nothing done


def test_done_with_no_step_is_sent_back_once(monkeypatch):
    out = run(monkeypatch, ['done "ok"\n', "press #1\n", 'say "تم"\ndone "ok"\n'], [box("")])
    assert out["ran"] == ["press #1"]
    assert "no step was taken" in str(out["asked"][1])


def test_an_answer_in_words_needs_no_step(monkeypatch):
    out = run(monkeypatch, 'say "الوجهة تبوك"\ndone "ok"\n', [box("تبوك")], "وش الوجهة المكتوبة قدامي هنا")
    assert out["ran"] == [] and len(out["asked"]) == 1


# ------------------------------------------------------------------- the Recycle Bin


@pytest.mark.parametrize("said", ["فرغ مجلدات سلة المهملات.", "فرغ سلة المهملات", "empty the recycle bin"])
def test_an_emptied_bin_ends_the_request(monkeypatch, said):
    assert finishes(said, "empty_bin")
    out = run(monkeypatch, ["window empty_bin\n", 'window close "Google Chrome"\n'], [], said)
    assert out["ran"] == ["window empty_bin"], out["ran"]


def test_more_than_the_bin_goes_on():
    assert not finishes("فرغ سلة المهملات وافتح التنزيلات", "empty_bin")
    assert not finishes("امسح ملف التقرير", "empty_bin")


# --------------------------------------------------- "still working" after it had ended


@pytest.mark.parametrize("said", ["لسه أشتغل عليه، ما خلص.", "أشتغل عليه الحين", "I'm still working on it"])
def test_still_working_is_a_claim_like_working(said):
    assert broker.claimed(said) == "busy"


@pytest.mark.parametrize("said", ["ما أشتغل عليه", "لسه ما جهزته لك", "لسه ما خلصت"])
def test_a_denial_is_still_no_claim(said):
    assert broker.claimed(said) is None


def test_still_working_is_not_heard_once_the_request_ended():
    """The note was right when it was given and the request ended while the
    voice was saying it: what is heard is how it ended."""

    async def go(s, agent, heard):
        agent.heard.text = "ادخل عليه"
        r = s.broker.add("ادخل عليه", broker.VOICE)
        s.broker.run(r, 1)
        await agent._on_event(words("تم فتح المجلد"))
        await agent._on_event(LiveEvent("turn_complete"))
        assert "لسه أشتغل عليه" in agent.backend.send_text.await_args.args[0]
        s.broker.end(r, broker.UNCHECKED)
        s.emit.reset_mock()
        await agent._on_event(words("لسه أشتغل عليه، ما خلص."))
        await agent._on_event(LiveEvent("turn_complete"))
        said = [c.kwargs["text"] for c in s.emit.await_args_list if c.args[0] == "say"]
        assert said == [s.broker.standing(True)] and "لسه أشتغل" not in said[0]

    live(go)


def test_the_words_of_the_laptop_are_requests():
    assert fast.asks_for_something("قم بتكبير الشاشة حقت الفيديو")
