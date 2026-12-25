"""Root fix, phase 6: what the person taught is never written over unread.

A store that cannot read its file (broken, or written by another version)
starts empty; its next save used to replace the file. The file is now copied
beside itself first. Every name here is invented."""

from __future__ import annotations

import json

from windolive.app_notes import keep_unread
from windolive.fast import learned, mine
from windolive.live import memory


def kept(path):
    return sorted(p for p in path.parent.iterdir() if p.name.startswith(path.name + ".kept-"))


def test_a_memory_from_another_version_is_copied_before_it_is_written_over(tmp_path):
    path = tmp_path / mine.FILE_NAME
    old = {"version": mine.VERSION + 1, "entries": [{"kind": "person", "say": "سامي", "mean": "sami@example.com"}]}
    path.write_text(json.dumps(old, ensure_ascii=False), encoding="utf-8")
    m = mine.Mine(path)
    assert m.entries() == []
    assert kept(path) == []  # reading alone writes nothing
    assert m.add({"kind": "prefer", "what": "browser", "mean": "Edge"}) == ""
    assert json.loads(path.read_text(encoding="utf-8"))["version"] == mine.VERSION
    (copy,) = kept(path)
    assert json.loads(copy.read_text(encoding="utf-8")) == old


def test_a_broken_memory_is_copied_once(tmp_path):
    path = tmp_path / mine.FILE_NAME
    path.write_text('{"version": 1, "entries": [', encoding="utf-8")
    m = mine.Mine(path)
    assert m.add({"kind": "prefer", "what": "browser", "mean": "Edge"}) == ""
    assert m.add({"kind": "person", "say": "سامي", "mean": "sami@example.com"}) == ""
    (copy,) = kept(path)
    assert copy.read_text(encoding="utf-8") == '{"version": 1, "entries": ['


def test_a_memory_this_version_reads_is_never_copied(tmp_path):
    path = tmp_path / mine.FILE_NAME
    m = mine.Mine(path)
    assert m.add({"kind": "prefer", "what": "browser", "mean": "Edge"}) == ""
    again = mine.Mine(path)
    assert again.add({"kind": "person", "say": "سامي", "mean": "sami@example.com"}) == ""
    assert kept(path) == []
    assert len(again.entries()) == 2


def test_broken_notes_are_copied_before_a_new_fact_replaces_them(tmp_path):
    notes = memory.Memory.in_data_dir(tmp_path)
    notes.path.write_text("not json at all", encoding="utf-8")
    assert notes.load() == {"facts": [], "ways": []}
    notes.remember("the reports are in the folder التقارير")
    (copy,) = kept(notes.path)
    assert copy.read_text(encoding="utf-8") == "not json at all"
    notes.remember("a second fact")
    assert len(kept(notes.path)) == 1
    assert len(notes.load()["facts"]) == 2


def test_notes_from_a_later_version_are_copied(tmp_path):
    notes = memory.Memory.in_data_dir(tmp_path)
    later = {"version": memory.VERSION + 1, "facts": [{"text": "one", "t": 1}], "moods": ["new"]}
    notes.path.write_text(json.dumps(later), encoding="utf-8")
    notes.remember("two")
    (copy,) = kept(notes.path)
    assert json.loads(copy.read_text(encoding="utf-8")) == later
    assert [f["text"] for f in notes.load()["facts"]] == ["one", "two"]


def test_learned_phrases_from_an_older_version_are_migrated_not_copied(tmp_path):
    path = tmp_path / learned.FILE_NAME
    path.write_text(json.dumps({"version": 2, "profiles": {"chrome": "Sample"}, "blocked": []}), encoding="utf-8")
    book = learned.Phrases(path)
    book.prefer("chrome", "Sample")
    assert kept(path) == []


def test_broken_learned_phrases_are_copied(tmp_path):
    path = tmp_path / learned.FILE_NAME
    path.write_text("{", encoding="utf-8")
    book = learned.Phrases(path)
    book.prefer("chrome", "Sample")
    (copy,) = kept(path)
    assert copy.read_text(encoding="utf-8") == "{"


def test_a_copy_that_cannot_be_made_stops_nothing(tmp_path):
    keep_unread(tmp_path / "missing.json")
    assert list(tmp_path.iterdir()) == []
