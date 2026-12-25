"""Fast commands (src/windolive/fast): the common jobs run at once, without a
model, from Arabic dialects and English; everything unclear goes to the
planner. No TCP, model, key or real input."""

import asyncio
import json
import statistics
import time

import pytest

from brain_host import as_brain_host
from fast_dialects import SHOULD, SHOULD_IN_BROWSER, SHOULD_NOT
from test_instant import NoNetwork, ack, client, send, until

from windolive import fast
from windolive.commands import WINDOW_ACTIONS, Rejected, parse_line
from windolive.fast import catalog
from windolive.fast.learned import Phrases, steady_lines
from windolive.fast.matcher import key_of
from windolive.fast.text import fold, near, stem
from windolive.open_links import link_error


def run(text, browser=False, phrases=None):
    return fast.match(text, platform="windows", app_is_browser=browser, phrases=phrases)


# ------------------------------------------------------------ the test set
@pytest.mark.parametrize("text, expected", SHOULD)
def test_dialect_phrasings_run_the_right_command(text, expected):
    m, why = run(text)
    assert m is not None, f"{text!r} went to the planner: {why}"
    assert m.id == expected, f"{text!r} ran {m.id!r}, not {expected!r}"


@pytest.mark.parametrize("text, expected", SHOULD_IN_BROWSER)
def test_browser_keys_with_a_browser_in_front(text, expected):
    m, why = run(text, browser=True)
    assert m is not None and m.id == expected, (text, m, why)


@pytest.mark.parametrize("text", SHOULD_NOT)
def test_anything_unclear_goes_to_the_planner(text):
    m, why = run(text)
    assert m is None, f"{text!r} would run {m.lines} fast; it must go to the planner"
    m, _ = run(text, browser=True)
    browser_ok = {"سكر التاب", "ارجع", "حدث الصفحة", "تاب جديد", "go back"}
    assert m is None or text in browser_ok


def test_the_test_set_is_mostly_not_the_catalogue_examples():
    """The test set checks that the matcher generalizes: most of its
    phrasings are not written in the catalogue as they are."""
    examples = {key_of(e) for a in catalog.ACTIONS for e in a.examples}
    examples |= {key_of(n) for a in catalog.APPS for n in a.names}
    new = [t for t, _ in SHOULD if key_of(t) not in examples]
    assert len(new) >= len(SHOULD) / 2, len(new)
    assert len(SHOULD) + len(SHOULD_NOT) + len(SHOULD_IN_BROWSER) >= 300


@pytest.mark.parametrize("platform", ["macos", "linux"])
def test_windows_only(platform):
    assert run("show desktop")[0] is not None
    m, why = fast.match("show desktop", platform=platform)
    assert m is None and why == "not Windows"


# ------------------------------------------------------- catalogue checks
def test_every_catalogue_line_is_a_valid_command_with_an_allowed_link():
    lines = [l for a in catalog.ACTIONS for l in a.lines] + [l for a in catalog.APPS for l in a.lines]
    assert lines
    for line in lines:
        p = parse_line(line)
        assert p is not None and not isinstance(p, Rejected), line
        if p.verb == "open":
            assert link_error(p.args["text"]) is None, line
        else:
            assert p.verb == "press" or p.verb == "window" and p.args["action"] in WINDOW_ACTIONS, line


def test_nothing_that_cannot_be_undone_is_in_the_catalogue():
    """Shut down, restart, sign out, lock, delete, send, Run: never fast."""
    for a in catalog.ACTIONS:
        for line in a.lines:
            keys = set(parse_line(line).args.get("keys") or ())
            assert not keys & {"forwarddelete", "delete", "return"}, line
            assert keys not in ({"cmd", "r"}, {"cmd", "l"}, {"cmd", "x"}), line
    for word in ("اطفي الجهاز", "shut down", "restart", "sign out", "احذف", "delete", "send", "ارسل"):
        assert run(word)[0] is None, word


@pytest.mark.parametrize("action", catalog.ACTIONS, ids=lambda a: a.id)
def test_each_action_matches_its_own_examples(action):
    for e in action.examples:
        m, why = run(e, browser=True)
        assert m is not None and m.id == action.id, (e, m and m.id, why)


@pytest.mark.parametrize("app", catalog.APPS, ids=lambda a: a.label)
def test_each_app_opens_by_each_of_its_names_after_an_open_verb(app):
    for name in app.names:
        for verb in ("افتح", "open"):
            m, why = run(f"{verb} {name}")
            assert m is not None and m.lines == app.lines, (verb, name, m, why)


def test_search_builds_an_encoded_link_on_the_named_site():
    m, _ = run("ابحث عن عمرو دياب في يوتيوب")
    assert m.lines == (
        'open "https://www.youtube.com/results?search_query=%D8%B9%D9%85%D8%B1%D9%88+%D8%AF%D9%8A%D8%A7%D8%A8"',
    )
    m, _ = run("google weather & news")
    assert m.lines == ('open "https://www.google.com/search?q=weather+%26+news"',)
    m, _ = run("search for c++ tutorials")  # signs between and after words are part of the query
    assert m.lines == ('open "https://www.google.com/search?q=c%2B%2B+tutorials"',)
    for line in m.lines:
        assert link_error(parse_line(line).args["text"]) is None
    # The query keeps the user's own spelling (hamza, ة), not the folded one.
    m, _ = run("ابحث عن مكتبة أطفال")
    assert "%D8%A9" in m.lines[0] and "%D8%A3" in m.lines[0]


def test_two_commands_that_fit_as_well_are_never_guessed():
    m, why = run("خلي الصوت")
    assert m is None and why.startswith("ambiguous")


def test_spelling_folds_and_near_words():
    assert fold("أَظْهِرْ سطحَ المكتبة") == "اظهر سطح المكتبه"
    assert fold("افتحححح") == "افتح"
    assert stem("للديسكتوب") == "ديسكتوب" and stem("باليوتيوب") == "يوتيوب" and stem("الي") == "الي"
    assert near("يتيوب", "يوتيوب")
    assert not near("ارجع", "ارفع")  # short words must be exact
    assert not near("محاسبه", "حاسبه")  # first letters differ: accounting is not calculator


def test_matching_is_fast():
    phrases = [t for t, _ in SHOULD] + SHOULD_NOT
    times = []
    for _ in range(3):
        for t in phrases:
            t0 = time.perf_counter()
            run(t)
            times.append((time.perf_counter() - t0) * 1000)
    assert statistics.median(times) < 5, statistics.median(times)
    assert max(times) < 100, max(times)
    long = "افتح " + "كلمة " * 2000
    t0 = time.perf_counter()
    assert run(long)[0] is None
    assert time.perf_counter() - t0 < 0.05


# ---------------------------------------------------------------- learning
def test_only_steady_lines_are_learned():
    assert steady_lines(["press cmd+d"]) == ("press cmd+d",)
    assert steady_lines(['open "https://www.youtube.com"', 'say "done"', 'done "opened"']) == (
        'open "https://www.youtube.com"',
    )
    assert steady_lines(["press volumeup", "press volumeup"]) == ("press volumeup", "press volumeup")
    for bad in (
        ["click 10 20"],
        ['type "hello"'],
        ["press return"],
        ["press down"],
        ["press #3"],
        ['open "javascript:alert(1)"'],
        ['open "x"'] * 4,
        [],
        ['say "hi"'],
    ):
        assert steady_lines(bad) is None, bad


def test_phrases_learn_block_forget_and_survive_a_restart(tmp_path):
    p = Phrases.in_data_dir(tmp_path)
    key = key_of("افتح حسابي في نتفليكس")
    assert p.learn(key, "افتح حسابي في نتفليكس", ['open "https://www.netflix.com/browse"'])
    assert not p.learn(key_of("x"), "x", ["click 1 1"])
    again = Phrases.in_data_dir(tmp_path)  # a new brain reads the file
    assert again.lookup(key) == ('open "https://www.netflix.com/browse"',)
    m, _ = run("إفتح حسابي في نتفليكس", phrases=again)  # another spelling, same key
    assert m.kind == "learned" and m.lines == ('open "https://www.netflix.com/browse"',)
    again.block(key)
    assert again.lookup(key) is None
    m, why = run("افتح حسابي في نتفليكس", phrases=again)
    assert m is None and "corrected" in why
    assert not again.learn(key, "افتح حسابي في نتفليكس", ['open "https://www.netflix.com"'])
    # A corrected built-in phrase goes to the planner too.
    again.block(key_of("ارفع الصوت"))
    assert run("ارفع الصوت", phrases=again)[0] is None
    assert run("ارفع الصوت")[0] is not None
    assert again.forget("") == 2
    assert run("ارفع الصوت", phrases=again)[0] is not None


def test_a_broken_or_hand_edited_file_never_stops_matching(tmp_path):
    f = tmp_path / "fast-phrases.json"
    f.write_text("{not json", encoding="utf-8")
    p = Phrases(f)
    assert run("ارفع الصوت", phrases=p)[0] is not None
    f.write_text(
        json.dumps(
            {
                "version": 2,
                "learned": [
                    {"key": "a", "text": "افتح الرحلة", "lines": ["click 1 1"]},
                    {"key": "b", "text": "افتح الرحلة", "lines": ['open "الرحلة"']},
                    {"key": "c", "text": "اخفي الأيقونات", "lines": ["press cmd+d"]},
                    7,
                ],
            }
        ),
        encoding="utf-8",
    )
    import os

    os.utime(f, (1, 1))  # a new mtime
    assert p.lookup("a") is None and p.lookup("c") is None and p.lookup("b") == ('open "الرحلة"',)


def test_memory_off_keeps_phrases_in_this_session_only(tmp_path):
    p = Phrases(None)
    assert p.learn("k", "open Trip", ['open "Trip"']) and p.lookup("k") == ('open "Trip"',)
    p.block("k")
    assert p.blocked("k")
    assert list(tmp_path.iterdir()) == []


@pytest.mark.parametrize("text", ["لا غلط", "لأ مو هذا", "غلط", "مش ده", "no, not that", "wrong", "that's wrong"])
def test_corrections(text):
    assert fast.is_correction(text)


@pytest.mark.parametrize("text", ["ارفع الصوت", "افتح يوتيوب", "now open chrome", "لابتوب"])
def test_not_corrections(text):
    assert not fast.is_correction(text)


# ------------------------------------------------- in a real brain session
def test_spoken_arabic_runs_at_once_with_no_model_and_no_network(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    for name in ("OPENAI_API_KEY", "OPENROUTER_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY"):
        monkeypatch.delenv(name, raising=False)
    net = NoNetwork(monkeypatch)
    took = []

    async def go():
        async with client("drive") as (ws, s):
            for text, lines in [
                ("ورّيني سطح المكتب", ["window desktop"]),
                ("افتح اليوتيوب لو سمحت", ['open "https://www.youtube.com"']),
                ("ارفع الصوت", ["press volumeup"] * 5),
            ]:
                t0 = time.perf_counter()
                await send(ws, "input.text.append", text=text)
                got = []
                while len(got) < len(lines):
                    cmds = (await until(ws, "computer.commands"))["cmds"]
                    for c in cmds:
                        got.append(c["line"])
                        await ack(ws, c)
                took.append((time.perf_counter() - t0) * 1000)
                assert got == lines
                done = await until(ws, "task.updated", state="done")
                assert done["title"] == text
                await asyncio.wait_for(s.job, 2)
                assert "fast command" in s.describe(s.tasks.get(done["task_id"]))["notes"][-1]

    asyncio.run(go())
    assert net.calls == []
    assert statistics.median(took) < 200, took


def test_unclear_requests_still_go_to_the_planner(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    built = []

    class Planner:
        name = "fake:test"
        timing = None

        async def stream(self, *a, **kw):
            yield 'done "ok"\n'

    def provider(*args, **kwargs):
        built.append(args[0])
        return Planner()

    monkeypatch.setattr("windolive.server.session.get_provider", provider)
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")

    async def go():
        async with client("dry-run", decider="fake") as (ws, s):
            for text in ("افتح الوورد واكتب تقرير", "لا تسكر البرنامج", "الصوت"):
                await send(ws, "input.text.append", text=text)
                await until(ws, "computer.label.updated", label="Thinking")
                await ack(ws, (await until(ws, "computer.commands"))["cmds"][0])
                await asyncio.wait_for(s.job, 3)

    asyncio.run(go())
    assert len(built) == 3


def test_a_correction_right_after_sends_that_phrase_to_the_planner(monkeypatch, tmp_path):
    as_brain_host(monkeypatch, "windows")
    built = []

    class Planner:
        name = "fake:test"
        timing = None

        async def stream(self, *a, **kw):
            yield 'done "ok"\n'

    def provider(*args, **kwargs):
        built.append(args[0])
        return Planner()

    monkeypatch.setattr("windolive.server.session.get_provider", provider)
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")

    async def go():
        async with client("dry-run", decider="fake", data_dir=str(tmp_path)) as (ws, s):
            await send(ws, "input.text.append", text="خذ سكرين شوت")
            c = (await until(ws, "computer.commands"))["cmds"][0]
            assert c["line"] == "press cmd+printscreen"
            await ack(ws, c)
            await asyncio.wait_for(s.job, 2)
            # The user says it was wrong: that phrase goes to the planner now.
            await send(ws, "input.text.append", text="لا غلط")
            await until(ws, "computer.label.updated", label="Thinking")
            await ack(ws, (await until(ws, "computer.commands"))["cmds"][0])
            await asyncio.wait_for(s.job, 3)
            await asyncio.sleep(0.1)  # the blocked phrase is written off the event loop
            await send(ws, "input.text.append", text="خذ سكرين شوت")
            await until(ws, "computer.label.updated", label="Thinking")
            await ack(ws, (await until(ws, "computer.commands"))["cmds"][0])
            await asyncio.wait_for(s.job, 3)

    asyncio.run(go())
    assert len(built) == 2
    saved = json.loads((tmp_path / "fast-phrases.json").read_text(encoding="utf-8"))
    assert [b["key"] for b in saved["blocked"]] == [key_of("خذ سكرين شوت")]


def test_a_planner_job_that_worked_becomes_fast_next_time(monkeypatch, tmp_path):
    as_brain_host(monkeypatch, "windows")
    built = []

    class Planner:
        name = "fake:test"
        timing = None

        async def stream(self, *a, **kw):
            yield 'open "https://www.netflix.com/browse"\ndone "opened"\n'

    def provider(*args, **kwargs):
        built.append(args[0])
        return Planner()

    monkeypatch.setattr("windolive.server.session.get_provider", provider)
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")

    async def go():
        async with client("drive", decider="fake", data_dir=str(tmp_path)) as (ws, s):
            await send(ws, "input.text.append", text="افتح قائمتي في نتفليكس")
            await until(ws, "computer.label.updated", label="Thinking")
            while not s.job.done():
                try:
                    async with asyncio.timeout(0.5):
                        msg = json.loads(await ws.recv())
                except TimeoutError:
                    continue
                if msg["type"] == "computer.commands":
                    for c in msg["data"]["cmds"]:
                        await ack(ws, c)
            await asyncio.wait_for(s.job, 3)
            # Next time: no planner, the same line at once.
            await send(ws, "input.text.append", text="إفتح قائمتي في نتفليكس")
            c = (await until(ws, "computer.commands"))["cmds"][0]
            assert c["line"] == 'open "https://www.netflix.com/browse"'
            await ack(ws, c)
            await asyncio.wait_for(s.job, 2)

    asyncio.run(go())
    assert len(built) == 1


def test_live_task_wrong_blocks_the_fast_command_that_just_ran(monkeypatch, tmp_path):
    """Live: the voice model calls task op "wrong" when the user says what
    was just done was wrong; that request then goes to the planner."""
    as_brain_host(monkeypatch, "windows")
    NoNetwork(monkeypatch)

    async def go():
        async with client("dry-run", data_dir=str(tmp_path)) as (ws, s):
            assert s.fast_wrong() is None  # nothing ran yet: nothing to correct
            await send(ws, "input.text.append", text="افتح الحاسبة")
            await ack(ws, (await until(ws, "computer.commands"))["cmds"][0])
            await asyncio.wait_for(s.job, 2)
            assert s.fast_wrong() == key_of("افتح الحاسبة")
            assert s.fast_wrong() is None  # once
            await asyncio.sleep(0.1)
            assert s.fast_phrases().blocked(key_of("افتح الحاسبة"))

    asyncio.run(go())


@pytest.mark.parametrize("front", ["Spotify", "OUTLOOK.EXE", "Discord", "WINWORD.EXE"])
def test_a_search_naming_no_site_stays_in_the_app_in_front(front):
    """ "ابحث عن عمرو دياب" in Spotify means Spotify's own search: the planner
    takes it. Naming the site, or being in a browser or on the desktop, is a
    web search."""
    assert fast.match("ابحث عن عمرو دياب", platform="windows", front_app=front)[0] is None
    assert fast.match("search for lofi", platform="windows", front_app=front)[0] is None
    m, _ = fast.match("ابحث عن عمرو دياب في يوتيوب", platform="windows", front_app=front)
    assert m is not None and m.id == "يوتيوب"
    for here in ("chrome.exe", "Microsoft Edge", "explorer.exe", None):
        assert fast.match("ابحث عن عمرو دياب", platform="windows", front_app=here)[0] is not None, here


def test_browser_keys_follow_the_app_in_front():
    assert fast.match("حدث الصفحة", platform="windows", front_app="chrome.exe")[0].id == "refresh"
    assert fast.match("حدث الصفحة", platform="windows", front_app="Notepad")[0] is None


def test_first_request_is_as_fast_as_the_rest():
    """The tables are built at import: no first-request pause (a pause there
    let an extra screen frame in before the first planner turn)."""
    t0 = time.perf_counter()
    fast.match("وريني الاعدادات السريعه", platform="windows")
    assert time.perf_counter() - t0 < 0.005


def test_no_fast_commands_in_a_session_bound_to_one_app(monkeypatch):
    """Private capture: "search for Jev" is about the target app."""
    from windolive.server.session import MissingKey

    as_brain_host(monkeypatch, "windows")
    NoNetwork(monkeypatch)
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)

    async def go():
        async with client("dry-run") as (ws, s):
            s.target_app = "FixtureApp"
            with pytest.raises(MissingKey):  # it needs the planner, and no key is set here
                await s.start("ابحث عن قطط في يوتيوب", user=True)
            assert s.job is None or s.job.done()

    asyncio.run(go())


def test_blocks_of_older_versions_are_not_read_and_a_block_lasts_an_hour(tmp_path):
    """0.9.11, the owner's file: eleven of his requests blocked for a week by
    the report button. What he taught and what was learned stay."""
    import json
    import time

    from windolive.fast import learned

    path = tmp_path / learned.FILE_NAME
    old = {
        "version": 2,
        "learned": [
            {"key": "افتح مفكره قديمه", "text": "افتح المفكرة القديمة", "lines": ['open "Notepad"'], "t": time.time()}
        ],
        "blocked": [{"key": "اظهر سطح مكتب", "t": time.time()}, {"key": "شغل بلوتوث", "t": time.time()}],
        "taught": [],
        "profiles": {},
    }
    path.write_text(json.dumps(old, ensure_ascii=False), encoding="utf-8")
    p = learned.Phrases(path)
    assert not p.blocked("اظهر سطح مكتب") and not p.blocked("شغل بلوتوث")
    assert p.lookup("افتح مفكره قديمه") == ('open "Notepad"',), "a learned phrase of version 2 is kept"
    p.block("اظهر سطح مكتب")
    assert p.blocked("اظهر سطح مكتب")
    assert learned.BLOCKED_S <= 3600
