"""What the 0.9.9 live test showed, for 0.9.10: the user's own folders by
name, recordings, lessons that are really saved, and "done" only after it is."""

import asyncio
import json

import pytest

from test_fast_flow import play
from windolive import fast
from windolive.fast.learned import Phrases, means_it


def lines(text):
    plan, _ = fast.plan(text, platform="windows")
    return plan.lines if plan else None


@pytest.mark.parametrize(
    "said, line",
    [
        ("انقل ملف الميزانية من سطح المكتب إلى مجلد الرحلة", 'window move_files "Desktop/الميزانية > Files/الرحلة"'),
        ("انقل ملف الميزانية إلى مجلد الرحلة", 'window move_files "Files/الميزانية > Files/الرحلة"'),
        ("انقل ملف التقرير للتنزيلات", 'window move_files "Files/التقرير > Downloads"'),
        ("copy budget.xlsx from Downloads to Documents", 'window copy_files "Downloads/budget.xlsx > Documents"'),
        ("move the file budget to the folder Work", 'window move_files "Files/budget > Files/Work"'),
        ("افتح مجلد الرحلة", 'open "Files/الرحلة"'),
        ("افتح آخر تسجيل", 'open "last recording"'),
        ("شغل الفيديو اللي سجلته", 'open "last recording"'),
        ("افتح لي بالضبط سكرين ريكوردر", 'open "Snipping Tool"'),
        ("سجل الشاشة", "window record_start"),
        ("وقف التسجيل", "window record_stop"),
    ],
)
def test_one_line_does_it(said, line):
    assert lines(said) == (line,)


@pytest.mark.parametrize(
    "said",
    [
        "افتح ملف التقرير ولخصه",  # two jobs: the second needs a model
        "انقل ملف التقرير لأحمد",  # a person, not a folder
        "انقل الموعد لبكرة",
        "احذف الرحلة وفرغ السلة",  # 0.9.13: one named folder is a native delete; two jobs are not
    ],
)
def test_what_is_not_only_a_file_job_is_left_to_the_model(said):
    assert lines(said) is None


def test_it_is_the_thing_that_was_named_never_the_selection():
    opened = ('open "Files/الرحلة"',)
    moved = 'window move_files "Files/الرحلة > Documents"'
    assert lines("افتح مجلد الرحلة وانقله للمستندات")[-1] == moved
    assert fast.again("انقله للمستندات", None, opened).lines == (moved,)
    assert lines("انقل ملف التقرير لمجلد الرحلة وانسخه للتنزيلات")[-1] == (
        'window copy_files "Files/الرحلة/التقرير > Downloads"'
    )


@pytest.mark.parametrize(
    "said, ends",
    [
        ("انقل ملف التقرير اللي قدامي إلى التنزيلات", True),
        ("انقل ملف التقرير وملف الميزانية اللي قدامي إلى التنزيلات", False),
        ("انقل كل الملفات اللي قدامي للتنزيلات", False),
    ],
)
def test_one_checked_move_is_the_whole_job(said, ends):
    assert fast.finishes(said, "move_files") is ends


def test_record_ten_seconds_then_stop_needs_nobody():
    got = lines("سجل الشاشة 10 ثواني ووقف التسجيل")
    assert got == ("window record_start", "wait 10000", "window record_stop")


def test_after_a_recording_it_is_the_video():
    ended = ("window record_stop",)
    assert fast.again("وينه؟", None, ended).lines == ("window show_moved",)
    assert fast.again("افتحه", None, ended).lines == ('open "last recording"',)
    assert fast.again("افتحه", None, ('open "Chrome"',)) is None


@pytest.mark.parametrize(
    "said, ran, kept",
    [
        ("افتح الرحلة", ['open "الرحلة"'], True),
        ("افتح كلاود كود", ['open "Claude"'], False),  # another program
        ("اظهر ايقونات سطح المكتب", ["press cmd+d"], False),
        ("علي الصوت خليه 100", ["press volumeup"], False),
        ("ممكن تسجل الشاشة فيديو", ["press cmd+option+r", "press cmd+option+r"], False),
        ("الآن قم بإخفائها", ['window minimize "Chrome"'], False),
        ("افتح الرحلة", ['open "الميزانية"'], False),
    ],
)
def test_only_what_the_request_names_is_learned(said, ran, kept):
    assert bool(means_it(said, ran)) is kept


def test_an_update_drops_old_mistakes_and_keeps_what_was_taught(tmp_path):
    f = tmp_path / "fast-phrases.json"
    old = {
        "version": 1,
        "learned": [{"key": "k", "text": "افتح الرحلة", "lines": ['open "الرحلة"']}],
        "blocked": [{"key": "b", "t": 9e12}],
        "taught": [{"key": "الشغل", "text": "الشغل", "means": "افتح كروم"}],
        "profiles": {"chrome": "Work"},
    }
    f.write_text(json.dumps(old), encoding="utf-8")
    p = Phrases(f)
    assert p.lookup("k") is None and not p.items()["blocked"]
    assert p.meaning("الشغل") == "افتح كروم" and p.profiles() == {"chrome": "Work"}


def test_one_phrase_is_forgotten_by_name(tmp_path):
    p = Phrases(tmp_path / "fast-phrases.json")
    for name in ("الشغل", "شغل البيت", "شغل المكتب"):
        assert p.teach(fast.key_of(name), name, "افتح كروم")
    assert len(p.drop("شغل")) >= 1
    assert p.drop("شغل البيت") == ["شغل البيت"]
    assert p.meaning(fast.key_of("شغل البيت")) is None
    assert p.meaning(fast.key_of("شغل المكتب"))
    assert p.drop("ما له وجود") == []


def test_what_it_learned_is_told_from_the_file(monkeypatch):
    async def script(pc):
        await pc.ask("إذا قلت الشغل، افتح التنزيلات")
        assert await pc.ask("وش تعلمت مني؟") == []
        assert "الشغل" in pc.said[-1] and "افتح التنزيلات" in pc.said[-1]
        assert await pc.ask("انسى أمر الشغل") == []
        assert pc.said[-1] == "نسيت «الشغل»."
        assert await pc.ask("وش تعلمت مني؟") == []
        assert pc.said[-1] == "ما تعلمت شي للحين."

    play(monkeypatch, script, planner=[])


def test_a_move_that_failed_is_not_done(monkeypatch):
    """0.9.9: files_same became "it is in the folder", and the job ended as done."""
    move = 'window move_files "Desktop/التقرير > Files/الرحلة"'
    planner = [f'{move}\ndone "نقلته"\n'] * 4

    async def script(pc):
        await pc.ask("لو سمحت شوف لي ملف التقرير اللي في سطح المكتب وانقله إلى مجلد الرحلة حق السفر", wait=20)
        assert not any("نقلته" in x for x in pc.said), pc.said

    play(monkeypatch, script, {move: "files_folder: no folder named"}, planner=planner)


def test_a_checked_move_ends_the_job_without_another_turn(monkeypatch):
    async def script(pc):
        got = await pc.ask("انقل ملف التقرير اللي قدامي إلى التنزيلات", wait=20)
        assert got == ['window move_files "Downloads"'], got

    built = play(monkeypatch, script, planner=['window move_files "Downloads"\n', 'done "x"\n'])
    assert len(built) == 1


def test_a_model_that_hangs_is_replaced_silently_and_the_command_runs_once(monkeypatch):
    """The whole way: the first model hangs, the second one's line runs on the
    PC once, the first one's late answer never does, and nobody is told."""
    from windolive.providers import fallback

    monkeypatch.setattr(fallback, "ASK_ANOTHER_S", 0.05)
    closed = []

    class Model:
        timing = None

        def __init__(self, name):
            self.name = name

        async def stream(self, messages, **kw):
            try:
                if self.name.endswith("strong"):
                    await asyncio.sleep(0.4)  # answers after it was overtaken
                yield 'open "Calculator"\n'
                yield 'done "ok"\n'
            finally:
                closed.append(self.name)

    async def script(pc):
        got = await pc.ask("أحتاج أحسب ميزانية السفر جهز لي اللي أحتاجه", wait=20)
        await asyncio.sleep(0.6)
        assert got == ['open "Calculator"'] and pc.lines.count('open "Calculator"') == 1
        assert not any("strong" in x or "small" in x for x in pc.said), pc.said

    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    real = fallback.FallbackProvider("fake:strong", ["fake:small"], Model)
    play(monkeypatch, script, planner="", provider_under_test=real)
    assert "fake:strong" in closed and real.name == "fake:small"
