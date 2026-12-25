"""«ذاكرتي» (fast/mine.py): the person's own words, read as what they said
they mean before the built-in catalogue is asked, and never past a guard."""

import json

from test_fast_flow import play

from windolive.fast import mine


def test_a_meaning_is_put_in_place_of_the_word_once():
    m = mine.Mine(None)
    assert m.add({"kind": "means", "say": "شغلي", "mean": "مجلد المشاريع"}) == ""
    assert m.add({"kind": "prefer", "what": "browser", "mean": "Edge"}) == ""
    assert m.add({"kind": "means", "say": "المفكرة", "mean": "Notepad++"}) == ""
    assert m.apply("افتح شغلي")[0] == "افتح مجلد المشاريع"
    assert m.apply("افتح المتصفح")[0] == "افتح Edge"
    assert m.apply("ابحث بالمتصفح عن الطقس")[0] == "ابحث في Edge عن الطقس"
    assert m.apply("افتح المفكرة، لو سمحت")[0] == "افتح Notepad++، لو سمحت"
    assert m.apply("سكّر مفكرة")[0] == "سكّر Notepad++"
    assert m.apply("علي الصوت") == ("علي الصوت", [])
    # A meaning that holds another word of theirs is not read again.
    assert m.add({"kind": "means", "say": "البيت", "mean": "شغلي القديم"}) == ""
    assert m.apply("افتح البيت")[0] == "افتح شغلي القديم"


def test_what_is_refused_and_why():
    m = mine.Mine(None)
    assert m.add({"kind": "means", "say": "", "mean": "x"}) == mine.BAD
    assert m.add({"kind": "means", "say": "الشغل", "mean": ""}) == mine.BAD
    assert m.add({"kind": "means", "say": "الشغل", "mean": "شغل"}) == mine.BAD  # means itself
    assert m.add({"kind": "prefer", "what": "games", "mean": "x"}) == mine.BAD
    for word in ("وقف", "لا", "stop"):
        assert m.add({"kind": "means", "say": word, "mean": "افتح كروم"}) == mine.RESERVED, word
    assert m.add({"kind": "means", "say": "الشغل", "mean": "Projects"}) == ""
    assert m.add({"kind": "means", "say": "شغل", "mean": "Other"}) == mine.TAKEN
    assert m.edit({"kind": "means", "say": "الشغل"}, {"kind": "means", "say": "الشغل", "mean": "Other"}) == ""
    assert m.apply("افتح الشغل")[0] == "افتح Other"
    assert m.delete({"kind": "means", "say": "الشغل"}) == ""
    assert m.delete({"kind": "means", "say": "الشغل"}) == mine.GONE
    assert m.entries() == []


def test_the_file_is_kept_and_a_broken_one_stops_nothing(tmp_path):
    m = mine.Mine.in_data_dir(tmp_path)
    assert m.add({"kind": "prefer", "what": "browser", "mean": "Edge"}) == ""
    again = mine.Mine.in_data_dir(tmp_path)
    assert [e["mean"] for e in again.entries()] == ["Edge"]
    again.used(again.entries())
    kept = json.loads((tmp_path / mine.FILE_NAME).read_text(encoding="utf-8"))
    assert kept["entries"][0]["uses"] == 1 and kept["entries"][0]["last"] > 0
    (tmp_path / mine.FILE_NAME).write_text("{ not json", encoding="utf-8")
    assert mine.Mine.in_data_dir(tmp_path).apply("افتح المتصفح") == ("افتح المتصفح", [])


def test_the_sentences_that_teach_a_meaning():
    assert mine.told("لما أقول الشغل أقصد مجلد Projects") == {"kind": "means", "say": "الشغل", "mean": "مجلد Projects"}
    assert mine.told("متصفحي المفضل ايدج") == {"kind": "prefer", "what": "browser", "mean": "ايدج"}
    assert mine.told("when I say work I mean the Projects folder") == {
        "kind": "means",
        "say": "work",
        "mean": "the Projects folder",
    }
    assert mine.told("my browser is Edge") == {"kind": "prefer", "what": "browser", "mean": "Edge"}
    # A lesson that names a command stays a lesson (fast/teach.py).
    assert mine.told("لما اقول الشغل، افتح التنزيلات") is None
    assert mine.told("افتح المتصفح") is None


def test_his_word_wins_over_the_built_in_meaning(monkeypatch, tmp_path):
    async def script(pc):
        # Without his word, the catalogue's own program.
        assert await pc.ask("افتح المفكرة") == ['open "Notepad"']
        await pc.ask("لما أقول المفكرة أقصد Notepad++")
        assert "ذاكرتي" in pc.said[-1]
        assert await pc.ask("افتح المفكرة") == ['open "Notepad++"']
        assert await pc.ask("سكر المفكرة") == ['window close "Notepad++"']
        await pc.ask("متصفحي المفضل ايدج")
        assert await pc.ask("ابحث في المتصفح عن الطقس") == ['open "Edge search الطقس"']
        assert not pc.problems

    play(monkeypatch, script, data_dir=str(tmp_path), memory=True)
    kept = json.loads((tmp_path / mine.FILE_NAME).read_text(encoding="utf-8"))["entries"]
    assert {e.get("say") or e["what"]: e["uses"] for e in kept} == {"المفكرة": 2, "browser": 1}


def test_a_guarded_request_never_runs_a_memory_entry(monkeypatch, tmp_path):
    """The architect's case: "لا تفتح كروم، افتح فايرفوكس" with a meaning
    kept for كروم. Nothing of the memory runs; the model plans the words as
    they were said, and is told the meaning."""
    seen = []

    async def script(pc):
        await pc.ask("لما أقول كروم أقصد Chrome Beta")
        assert await pc.ask("افتح كروم") == ['open "Chrome Beta"']
        ran = await pc.ask("لا تفتح كروم، افتح فايرفوكس", wait=20)
        assert not any("Chrome Beta" in line for line in ran), ran
        assert await pc.ask("هل كروم مفتوح؟", wait=20) == []
        seen.extend(pc.lines)

    play(monkeypatch, script, planner='done "ok"\n', decider="local", data_dir=str(tmp_path), memory=True)
    assert seen.count('open "Chrome Beta"') == 1


def test_a_lesson_with_the_same_words_stays_the_lesson(monkeypatch, tmp_path):
    async def script(pc):
        await pc.ask("لما أقول الشغل أقصد Notepad++")
        await pc.ask("لما أقول افتح الشغل، افتح التنزيلات")
        ran = await pc.ask("افتح الشغل")
        assert ran and "Notepad++" not in str(ran), ran

    play(monkeypatch, script, data_dir=str(tmp_path), memory=True)


def test_a_drawing_request_tells_the_planner_how_and_never_to_hand_it_back():
    from windolive.server.fast_session import freehand_hint

    for said in ("اكتب مصطفى بالقلم في برنامج الرسام", "ارسم شجرة في الرسام", "draw a tree in Paint"):
        assert "never ask the user" in freehand_hint(said), said
    for said in ("افتح الرسام", "اكتب مرحبا في المفكرة", "open Paint"):
        assert freehand_hint(said) is None, said
