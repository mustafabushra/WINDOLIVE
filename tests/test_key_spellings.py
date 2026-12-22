"""Every usual spelling of a key is that key: an unknown one drops the line
and the rest of the turn with it (0.9.6: `press volume_up`, `press prtscr`)."""

import pytest

from windolive.commands import Command, parse_line


@pytest.mark.parametrize(
    "said, keys",
    [
        ("volume_up", ["volumeup"]),
        ("Volume Down", ["volumedown"]),
        ("volume-mute", ["mute"]),
        ("media_play_pause", ["playpause"]),
        ("prtscr", ["printscreen"]),
        ("Print Screen", ["printscreen"]),
        ("win+prtscr", ["cmd", "printscreen"]),
        ("windows+shift+s", ["cmd", "shift", "s"]),
        ("page_down", ["pagedown"]),
        ("Page Down", ["pagedown"]),
        ("ArrowUp", ["up"]),
        ("left_ctrl+c", ["control", "c"]),
        ("ctrl+-", ["control", "-"]),
    ],
)
def test_spellings(said, keys):
    p = parse_line(f"press {said}")
    assert isinstance(p, Command) and p.args["keys"] == keys


@pytest.mark.parametrize("said", ["the button", "ok", "volume", "f13", "print", "ctrl+volume"])
def test_what_is_no_key_stays_refused(said):
    assert not isinstance(parse_line(f"press {said}"), Command)


@pytest.mark.parametrize(
    "line,sent",
    [
        ("press page_down", "press pagedown"),
        ("press shift+pgdn", "press shift+pagedown"),
        ("press cmd+c", "press cmd+c"),
        ("press volume_up", "press volumeup"),
        ('type "page_down"', 'type "page_down"'),
    ],
)
def test_the_client_is_sent_the_plain_key_name(line, sent):
    from windolive.commands import client_line, parse_line

    assert client_line(parse_line(line)) == sent
